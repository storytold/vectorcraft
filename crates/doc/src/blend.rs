//! Live blends: interpolating key objects and laying the steps out along the spine.
//!
//! - **Paths** are matched anchor by anchor ([`PathPair`]): subpaths paired in order (a missing
//!   one grows out of a point), resampled to equal anchor counts, closed ones turned to the same
//!   winding and to the start points that keep them from twisting, or to the anchors the Blend
//!   tool clicked. Two closed subpaths with different anchor counts are each split where the other
//!   has an anchor at the same position round it ([`contours`]). An open subpath paired with a closed one runs along itself and back as a
//!   closed one; a key that is a single point takes the other key's open or closed state. The
//!   sharp corners an open subpath's ends open into are beveled where their miters would be long,
//!   and width profiles and pen recordings follow the anchors between an open key and a closed
//!   key with one subpath each.
//! - **Paint**: colours, gradients (stops resampled to a common set when their counts differ),
//!   opacity, stroke weight, dashes, miter limit, width profiles and the pen pressure, tilt,
//!   bearing, rotation and wheel that brushes read interpolate; what can't
//!   (caps, joins, brushes, fonts, symbols, text content) switches halfway. A fill with a color or
//!   gradient against no fill keeps its paint at every step. A front key's stroke against a back
//!   key's stroke with no paint is drawn at every step as it is, its weight growing from 0; a back
//!   key's stroke against a front key's stroke with no paint is not drawn. With [`BlendSpec::rings`],
//!   a closed key with only a fill against a closed key with only a stroke steps as inside strokes
//!   that go from filling the step to the stroke key's stroke ([`Lerp::with_rings`]). Stroke alignment
//!   switches halfway too; with [`BlendSpec::stroke_edges`], the inner and outer edges of two closed
//!   keys' strokes of different alignments interpolate instead ([`Lerp::with_stroke_edges`]).
//!   Between two paths or compound paths of which one is a single point, the point takes the other key's fills and
//!   strokes, keeping its own painted ones where both keys paint, and the steps are plain paths.
//!   Gradients move with the steps: a placed one keeps its place relative to the step, and its
//!   angle turns the shorter way round. Two freeform gradients with the same number of points
//!   interpolate point by point. A solid against a freeform gradient is sampled at its points,
//!   as is a linear, radial, conic or diamond gradient against a freeform one when neither
//!   gradient has linked stops or plates. When exactly one gradient is freeform, the pair switches
//!   halfway if either has linked stops or plates, preserving their inks. Other pairs of gradient
//!   kinds also switch halfway.
//! - **Groups** pair their children in stacking order ([`member_pairing`]); the children that one
//!   group has more of pair with the other group's children in turn, from its first; one whose
//!   turn falls on a group or a live object such as a blend, an envelope or a repeat grows out of
//!   the other group's center instead. Only paths, compound paths, text, images, symbol instances,
//!   placed documents and meshes can be shared, and only paths and compound paths can be shared
//!   with an opacity mask. A group that does not clip, blended to a path, compound path or live
//!   shape, pairs every child with that shape, which stands in for a group of one. The original
//!   shapes of a Shaper group and the hidden source image of an Image Trace object take no part,
//!   and a group with no other children does not pair with a shape. Steps draw what they make from
//!   hidden children. A pair whose kinds cannot interpolate, such as text and a
//!   path, is a scaled copy of the nearer child. Clipping groups pair only with clipping groups of
//!   as many children. Compound paths stay compound paths unless one key is a single point; a step
//!   of one subpath is a plain path.
//! - **Text, symbols and images** interpolate their transforms (rotation, scale, shear and
//!   position separately); text interpolates its colours and sizes run by run.
//! - **Spine** ([`blend_spine`]): the straight lines between the key centres until it is edited
//!   or replaced; then a path whose anchors the keys sit on (`key_anchors`). Steps follow it by
//!   arc length; Align to Path turns them to its direction.

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::PI;
use std::sync::Arc;

use craft_geom::kurbo::{CubicBez, Line, ParamCurve, ParamCurveArclen, ParamCurveDeriv, ParamCurveNearest, PathSeg};
use craft_geom::shapes::CornerKind;
use craft_geom::{Affine, Anchor, BezPath, FillRule, PathData, Point, Rect, SubPath, Vec2};
use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, Paint};

use crate::appearance::{
    AngleProfile, Appearance, AppearanceItem, Dash, LineCap, LineJoin, PressureProfile, StrokeAlign, StrokeGradientMode, StrokeLayer, WidthProfile,
    stroke_paint_bounds,
};
use crate::live::{BlendFold, BlendMatch, BlendOrientation, BlendPairMatches, BlendSpacing, BlendSpec};
use crate::node::{LiveShape, Node, NodeExtras, NodeId, NodeKind};
use crate::text::TextObject;

mod contours;
mod keys;

pub use keys::rekeyed_spec;

// =====================================================================================
// Colour / paint interpolation
// =====================================================================================

/// Interpolate two colours in their shared model (display RGB when the models differ).
pub fn lerp_color(a: &Color, b: &Color, t: f32) -> Color {
    a.lerp_keep_model(b, t)
}

fn lerp_f32(x: f32, y: f32, t: f32) -> f32 {
    x + (y - x) * t
}

fn lerp_f64(x: f64, y: f64, t: f64) -> f64 {
    x + (y - x) * t
}

/// The process plates between two stops linked to one spot swatch: each of C, M, Y and K in turn,
/// a stop without plates counting as none of each. The ends keep their own plates.
fn lerp_plates(a: Option<[f32; 4]>, b: Option<[f32; 4]>, t: f32) -> Option<[f32; 4]> {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    if a.is_none() && b.is_none() {
        return None;
    }
    let (a, b) = (a.unwrap_or_default(), b.unwrap_or_default());
    Some(std::array::from_fn(|i| lerp_f32(a[i], b[i], t)))
}

/// `like` with every stop painting `c`, linked as the solid is (`swatch` at `tint`), with no
/// process plates (a solid has none).
fn solid_gradient(c: Color, swatch: Option<&str>, tint: f32, like: &Gradient) -> Gradient {
    let mut g = like.clone();
    for s in &mut g.stops {
        s.color = c;
        s.opacity = 1.0;
        s.swatch = swatch.map(str::to_string);
        s.tint = tint;
        s.plates = None;
    }
    g
}

/// The swatch, tint and process plates `g` paints at `t`: a stop's own link, or the shared swatch
/// of the two stops around `t` at the tint and plates between theirs (unlinked when they differ),
/// as [`Gradient::sample_with`] walks.
fn link_at(g: &Gradient, t: f32) -> (Option<String>, f32, Option<[f32; 4]>) {
    link_in(&g.stops, t)
}

/// [`link_at`] of a gradient's `stops`.
fn link_in(stops: &[GradientStop], t: f32) -> (Option<String>, f32, Option<[f32; 4]>) {
    let link = |s: &GradientStop| (s.swatch.clone(), s.tint, s.plates);
    let Some(first) = stops.first() else { return (None, 1.0, None) };
    if t <= first.offset {
        return link(first);
    }
    for w in stops.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if t <= b.offset {
            let span = (b.offset - a.offset).max(1e-6);
            let u = (t - a.offset) / span;
            let m = a.half_mix();
            let v = if u < m { 0.5 * u / m } else { 0.5 + 0.5 * (u - m) / (1.0 - m) };
            return match (&a.swatch, &b.swatch) {
                _ if v <= 0.0 => link(a),
                _ if v >= 1.0 => link(b),
                (Some(x), Some(y)) if x == y => (Some(x.clone()), lerp_f32(a.tint, b.tint, v), lerp_plates(a.plates, b.plates, v)),
                _ => (None, 1.0, None),
            };
        }
    }
    stops.last().map_or((None, 1.0, None), link)
}

/// How close two places a gradient changes are for [`common_stops`] to give them one stop (two
/// where either gradient steps there: two of its stops at the same offset).
const STEP: f32 = 1e-4;

/// `g` with its stops at `offsets`, each painting what `g` paints there (midpoints centred). An
/// offset given twice is a step: the second stop paints what `g` steps to there (the last of its
/// stops at one offset within [`STEP`] of it), or what it paints there when it does not step.
fn resample_stops(g: &Gradient, offsets: &[f32]) -> Gradient {
    let mut out = g.clone();
    out.stops = offsets
        .iter()
        .enumerate()
        .map(|(i, &o)| {
            let after = i.checked_sub(1).and_then(|j| offsets.get(j)) == Some(&o);
            let stepped =
                if after { g.stops.windows(2).rfind(|w| w[0].offset == w[1].offset && (w[0].offset - o).abs() < STEP).map(|w| &w[1]) } else { None };
            match stepped {
                Some(s) => {
                    GradientStop { opacity: s.opacity, swatch: s.swatch.clone(), tint: s.tint, plates: s.plates, ..GradientStop::new(o, s.color) }
                }
                None => {
                    let (color, opacity) = g.sample_keep_model(o);
                    let (swatch, tint, plates) = link_at(g, o);
                    GradientStop { opacity, swatch, tint, plates, ..GradientStop::new(o, color) }
                }
            }
        })
        .collect();
    out
}

/// Where a gradient changes: its stop offsets and its off-centre midpoints.
fn gradient_breaks(g: &Gradient, out: &mut Vec<f32>) {
    for (i, s) in g.stops.iter().enumerate() {
        out.push(s.offset);
        if let Some(n) = g.stops.get(i + 1)
            && (s.midpoint - 0.5).abs() > 1e-3
        {
            out.push(s.half_mix_offset(n));
        }
    }
}

/// Two gradients of one kind with the same number of stops: as they are when the counts match,
/// else both resampled at every place either changes, with two stops where either steps.
fn common_stops(a: &Gradient, b: &Gradient) -> Option<(Gradient, Gradient)> {
    if a.kind != b.kind {
        return None;
    }
    if a.stops.len() == b.stops.len() {
        return Some((a.clone(), b.clone()));
    }
    if a.stops.is_empty() || b.stops.is_empty() {
        return None;
    }
    let mut offs = Vec::with_capacity(2 * (a.stops.len() + b.stops.len()));
    gradient_breaks(a, &mut offs);
    gradient_breaks(b, &mut offs);
    offs.retain(|o| o.is_finite());
    offs.sort_by(f32::total_cmp);
    offs.dedup_by(|x, y| (*x - *y).abs() < STEP);
    let mut steps: Vec<f32> =
        [a, b].into_iter().flat_map(|g| g.stops.windows(2).filter(|w| w[1].offset == w[0].offset).map(|w| w[0].offset)).collect();
    steps.sort_by(f32::total_cmp);
    let mut at = Vec::with_capacity(offs.len() + steps.len());
    let mut k = 0;
    for o in offs {
        at.push(o);
        while steps.get(k).is_some_and(|&s| s <= o - STEP) {
            k += 1;
        }
        if steps.get(k).is_some_and(|&s| (s - o).abs() < STEP) {
            at.push(o);
        }
    }
    Some((resample_stops(a, &at), resample_stops(b, &at)))
}

/// The boxes the gradients of a pair of keys and of the step between them fit, in the space the
/// gradients are placed in, and where the step's shape is between the keys (`t`).
#[derive(Clone, Copy, Debug)]
struct StepBoxes {
    a: Rect,
    b: Rect,
    step: Rect,
    t: f64,
    /// Whether each key's linear, radial, conic or diamond gradient is painted across its box, not
    /// along or across its stroke.
    in_box: (bool, bool),
}

impl StepBoxes {
    /// The boxes of strokes of these weights on the same objects.
    fn strokes(&self, a: f64, b: f64, step: f64) -> Self {
        Self { a: stroke_paint_bounds(self.a, a), b: stroke_paint_bounds(self.b, b), step: stroke_paint_bounds(self.step, step), ..*self }
    }

    /// The box of the key on `side`.
    fn key(&self, side: Side) -> Rect {
        if side == Side::A { self.a } else { self.b }
    }

    /// `g`, painted on the key on `side`, at the same place relative to the key's center about the
    /// step's center; an unplaced one is fitted to the key first.
    fn centered(&self, g: &GradientPaint, side: Side) -> GradientPaint {
        let (key, mut g) = (self.key(side), g.clone());
        g.pin(key);
        g.transform(Affine::translate(self.step.center() - key.center()));
        g
    }
}

/// Move gradient paint `p`, copied from the key on `side`, onto the step
/// ([`GradientPaint::refit`]).
fn move_paint(p: &mut Paint, boxes: Option<&StepBoxes>, side: Side) {
    if let (Paint::Gradient(g), Some(boxes)) = (p, boxes) {
        g.refit(boxes.key(side), boxes.step);
    }
}

/// The nearer of two paints, a gradient moved onto the step.
fn nearer_paint(a: &Paint, b: &Paint, t: f32, boxes: Option<&StepBoxes>) -> Paint {
    let side = if t < 0.5 { Side::A } else { Side::B };
    let mut p = (if side == Side::A { a } else { b }).clone();
    move_paint(&mut p, boxes, side);
    p
}

/// Whether the steps need boxes ([`StepBoxes`]) to interpolate this paint: it is a gradient, whose
/// placement follows the step's shape.
fn needs_boxes(p: &Paint) -> bool {
    matches!(p, Paint::Gradient(_))
}

/// `free`, a freeform gradient on box `from`, as a gradient `of` another kind on box `on` paints:
/// its points at the same places relative to `on`, each in the color `of` has there. `None` when
/// `of` has no color at a place ([`GradientPaint::colors_at`]).
fn freeform_like(of: &GradientPaint, on: Rect, free: &GradientPaint, from: Rect) -> Option<GradientPaint> {
    let mut out = free.clone();
    out.refit(from, on);
    out.swatch = None;
    let mut points = out.freeform.take()?;
    let places: Vec<Point> = points.points.iter().map(|p| p.at).collect();
    for (p, (color, opacity)) in points.points.iter_mut().zip(of.colors_at(on, &places)?) {
        (p.color, p.opacity) = (color, opacity);
    }
    out.set_freeform(points);
    Some(out)
}

/// Interpolate the points of two freeform gradients with the same number of them, the lines
/// through them switching halfway.
fn lerp_freeform(a: &Freeform, b: &Freeform, t: f64, tc: f32) -> Option<Freeform> {
    if a.points.len() != b.points.len() {
        return None;
    }
    let near = if tc < 0.5 { a } else { b };
    let points = a.points.iter().zip(&b.points).map(|(x, y)| FreeformPoint {
        at: x.at.lerp(y.at, t),
        color: lerp_color(&x.color, &y.color, tc),
        opacity: lerp_f32(x.opacity, y.opacity, tc),
        spread: lerp_f32(x.spread, y.spread, tc),
    });
    Some(Freeform { points: points.collect(), lines: near.lines.clone(), mode: near.mode })
}

/// Unplaced gradient angle `a` (degrees) turned toward `b` by `t`, the shorter way round.
fn lerp_degrees(a: f64, b: f64, t: f64) -> f64 {
    if (b - a).abs() <= 180.0 {
        return lerp_f64(a, b, t);
    }
    let turn = (b - a + 180.0).rem_euclid(360.0) - 180.0;
    (a + turn * t + 180.0).rem_euclid(360.0) - 180.0
}

/// Whether any stop carries a swatch link or plates that freeform points cannot carry.
fn has_ink_stops(g: &Gradient) -> bool {
    g.stops.iter().any(|s| s.swatch.is_some() || s.plates.is_some())
}

/// Interpolate two gradients: their colors at `tc` and, with `boxes`, their placement at the
/// step's shape position. `None` when they don't interpolate: they differ in kind and neither is
/// freeform, exactly one is a contour gradient, one is freeform and the other runs along or across
/// its stroke, exactly one is freeform and either has a stop with a swatch link or plates, or
/// their freeform points differ in number when either key has its own points. With `boxes`, two
/// freeform gradients without points interpolate their automatic key points if the counts agree
/// and no stop has a swatch link or plates; otherwise the colors interpolate and the points fit
/// each step automatically.
/// Without `boxes`, gradients are placed in one space, and one that fits its object takes the
/// other's place.
fn lerp_gradient(a: &GradientPaint, b: &GradientPaint, tc: f32, boxes: Option<&StepBoxes>) -> Option<GradientPaint> {
    let free = |g: &GradientPaint| g.gradient.kind == GradientKind::Freeform;
    if let Some(boxes) = boxes {
        if free(a) != free(b) {
            let side = if free(a) { Side::A } else { Side::B };
            // A gradient along or across a stroke has no color at a point of the box.
            if !(if side == Side::A { boxes.in_box.1 } else { boxes.in_box.0 }) {
                return None;
            }
            if has_ink_stops(&a.gradient) || has_ink_stops(&b.gradient) {
                return None;
            }
            let mut own = (if side == Side::A { a } else { b }).clone();
            own.pin(boxes.key(side));
            let like = match side {
                Side::A => freeform_like(b, boxes.b, &own, boxes.a)?,
                Side::B => freeform_like(a, boxes.a, &own, boxes.b)?,
            };
            let (a, b) = if side == Side::A { (&own, &like) } else { (&like, &own) };
            return lerp_placed_gradient(&boxes.centered(a, Side::A), &boxes.centered(b, Side::B), tc, boxes.t);
        }
        if a.is_positioned() || b.is_positioned() {
            return lerp_placed_gradient(&boxes.centered(a, Side::A), &boxes.centered(b, Side::B), tc, boxes.t);
        }
        if free(a)
            && free(b)
            && !has_ink_stops(&a.gradient)
            && !has_ink_stops(&b.gradient)
            && let Some(g) = lerp_placed_gradient(&boxes.centered(a, Side::A), &boxes.centered(b, Side::B), tc, boxes.t)
        {
            return Some(g);
        }
    }
    lerp_placed_gradient(a, b, tc, boxes.map_or(f64::from(tc), |boxes| boxes.t))
}

/// [`lerp_gradient`] of gradients placed in one space: the colors at `t` and the placement at
/// `place`.
fn lerp_placed_gradient(a: &GradientPaint, b: &GradientPaint, t: f32, place: f64) -> Option<GradientPaint> {
    let mut out = if t < 0.5 { a.clone() } else { b.clone() };
    out.angle = lerp_degrees(a.angle, b.angle, place);
    out.geom = match (a.geom, b.geom) {
        (Some(x), Some(y)) => Some(x.lerp(&y, out.gradient.kind, place)),
        (x, y) => x.or(y),
    };
    if let Some(g) = out.geom.filter(|g| g.length() > 1e-9) {
        out.angle = g.angle_deg();
    }
    // One gradient on both keys keeps its swatch link; only its placement interpolates.
    let same = a.gradient == b.gradient;
    if !(same && a.swatch == b.swatch) {
        out.swatch = None;
    }
    if a.gradient.kind == GradientKind::Freeform && a.gradient.kind == b.gradient.kind && (a.has_freeform_points() || b.has_freeform_points()) {
        // Its points color it. The stops follow them.
        let points = lerp_freeform(a.freeform.as_ref()?, b.freeform.as_ref()?, place, t)?;
        if same {
            out.freeform = Some(points);
        } else {
            out.set_freeform(points);
        }
        return Some(out);
    }
    if same {
        return Some(out);
    }
    let (ga, gb) = common_stops(&a.gradient, &b.gradient)?;
    out.gradient.stops = ga
        .stops
        .iter()
        .zip(&gb.stops)
        .map(|(sa, sb)| {
            // Stops on two tints of one swatch stay linked to it, as solids do (#3234), and keep
            // the process plates printed with it.
            let (swatch, tint, plates) = match (&sa.swatch, &sb.swatch) {
                (Some(x), Some(y)) if x == y => (Some(x.clone()), lerp_f32(sa.tint, sb.tint, t), lerp_plates(sa.plates, sb.plates, t)),
                _ => (None, 1.0, None),
            };
            GradientStop {
                opacity: lerp_f32(sa.opacity, sb.opacity, t),
                midpoint: lerp_f32(sa.midpoint, sb.midpoint, t),
                swatch,
                tint,
                plates,
                ..GradientStop::new(lerp_f32(sa.offset, sb.offset, t), lerp_color(&sa.color, &sb.color, t))
            }
        })
        .collect();
    // Two gradients that repeat (or reflect) step their count from one to the other; a spread
    // that differs switches halfway, as the method does.
    if a.gradient.is_spread() && a.gradient.spread == b.gradient.spread {
        out.gradient.repeats = lerp_f32(a.gradient.repeat_count() as f32, b.gradient.repeat_count() as f32, t).round() as u32;
    }
    Some(out)
}

/// `g` with every color replaced by the solid `color` (linked to `swatch` at `tint`), its freeform
/// points included.
fn solid_like(color: Color, swatch: Option<&str>, tint: f32, g: &GradientPaint) -> GradientPaint {
    let mut out = GradientPaint { gradient: solid_gradient(color, swatch, tint, &g.gradient), swatch: None, ..g.clone() };
    for p in out.freeform.iter_mut().flat_map(|f| &mut f.points) {
        (p.color, p.opacity) = (color, 1.0);
    }
    out
}

/// Interpolate paints: solid↔solid, gradients of one kind (stops resampled to a common set),
/// solid↔gradient; otherwise switch halfway. Gradients are placed in one space: a blend's steps
/// also move them with the step ([`Lerp`]), and interpolate a freeform gradient with one of another
/// kind. Blend steps keep a color or gradient against no paint before they get here
/// ([`lerp_appearance`]).
pub fn lerp_paint(a: &Paint, b: &Paint, t: f32) -> Paint {
    lerp_paint_on(a, b, t, None)
}

/// [`lerp_paint`] of the paints of two keys, their gradients placed on the step in `boxes`.
fn lerp_paint_on(a: &Paint, b: &Paint, t: f32, boxes: Option<&StepBoxes>) -> Paint {
    let against_solid = |color: &Color, swatch: &Option<String>, tint: f32, g: &GradientPaint, side: Side| {
        let mut g = g.clone();
        if let Some(boxes) = boxes {
            g.refit(boxes.key(side), boxes.step);
        }
        let solid = solid_like(*color, swatch.as_deref(), tint, &g);
        let (x, y) = if side == Side::A { (&g, &solid) } else { (&solid, &g) };
        Paint::Gradient(Box::new(lerp_gradient(x, y, t, None).unwrap_or_else(|| g.clone())))
    };
    match (a, b) {
        // Two tints of one swatch blend into tints of that swatch (a spot stays a spot on export).
        (Paint::Solid { color: x, swatch: Some(sa), tint: ta }, Paint::Solid { color: y, swatch: Some(sb), tint: tb }) if sa == sb => {
            Paint::Solid { color: lerp_color(x, y, t), swatch: Some(sa.clone()), tint: lerp_f32(*ta, *tb, t) }
        }
        (Paint::Solid { color: x, .. }, Paint::Solid { color: y, .. }) => Paint::solid(lerp_color(x, y, t)),
        // Two keys with one gradient (a point key that took the other key's) keep it, swatch link included.
        // Placed gradients and automatic freeform points still move with the step.
        (Paint::Gradient(ga), Paint::Gradient(gb))
            if ga == gb && (boxes.is_none() || (!ga.is_positioned() && ga.gradient.kind != GradientKind::Freeform)) =>
        {
            a.clone()
        }
        (Paint::Gradient(ga), Paint::Gradient(gb)) => match lerp_gradient(ga, gb, t, boxes) {
            Some(g) => Paint::Gradient(Box::new(g)),
            None => nearer_paint(a, b, t, boxes),
        },
        (Paint::Solid { color, swatch, tint }, Paint::Gradient(g)) => against_solid(color, swatch, *tint, g, Side::B),
        (Paint::Gradient(g), Paint::Solid { color, swatch, tint }) => against_solid(color, swatch, *tint, g, Side::A),
        _ => nearer_paint(a, b, t, boxes),
    }
}

/// For a step at `t` strictly between the keys, the side of a pair of paints that draws a color or
/// gradient while the other side has no paint: `Some(Side::A)` or `Some(Side::B)`. `None` at the
/// keys themselves (`t` of 0 or 1), when both or neither paint, or when the painted side is a
/// pattern, which [`lerp_paint`] still switches halfway.
fn painted_against_none(a: &Paint, b: &Paint, t: f64) -> Option<Side> {
    let draws = |p: &Paint| matches!(p, Paint::Solid { .. } | Paint::Gradient(_));
    if !(t > 0.0 && t < 1.0) {
        return None;
    }
    match (a, b) {
        (Paint::None, y) if draws(y) => Some(Side::B),
        (x, Paint::None) if draws(x) => Some(Side::A),
        _ => None,
    }
}

/// One of the two keys of a pair: `A` is the back key and `B` the front key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    A,
    B,
}

/// Interpolate dash patterns. A solid stroke counts as the other's pattern with its gaps closed,
/// so dashes open out of a solid line; patterns of different lengths repeat to a common one.
fn lerp_dash(x: Option<&Dash>, y: Option<&Dash>, t: f64) -> Option<Dash> {
    let solid_like = |d: &Dash| Dash {
        // An odd pattern repeats twice per period, so pair up the doubled one to keep every gap closed.
        pattern: if d.pattern.len() % 2 == 1 { d.pattern.repeat(2) } else { d.pattern.clone() }
            .chunks(2)
            .flat_map(|c| [c.iter().sum::<f64>(), 0.0])
            .collect(),
        offset: d.offset,
        align_corners: d.align_corners,
    };
    let (x, y) = match (x.filter(|d| d.is_dashed()), y.filter(|d| d.is_dashed())) {
        (None, None) => return None,
        (Some(d), None) => (d.clone(), solid_like(d)),
        (None, Some(d)) => (solid_like(d), d.clone()),
        (Some(a), Some(b)) if a.pattern == b.pattern => {
            return Some(Dash {
                pattern: a.pattern.clone(),
                offset: lerp_f64(a.offset, b.offset, t),
                align_corners: if t < 0.5 { a.align_corners } else { b.align_corners },
            });
        }
        (Some(a), Some(b)) => (a.clone(), b.clone()),
    };
    // An odd pattern repeats twice per period (dash, gap, dash / gap, dash, gap).
    let even = |p: &[f64]| if p.len() % 2 == 1 { p.repeat(2) } else { p.to_vec() };
    let (pa, pb) = (even(&x.pattern), even(&y.pattern));
    let n = if pa.is_empty() || pb.is_empty() { 0 } else { lcm(pa.len(), pb.len()).min(12) };
    let at = |p: &[f64], i: usize| p.get(i % p.len().max(1)).copied().unwrap_or(0.0);
    Some(Dash {
        pattern: (0..n).map(|i| lerp_f64(at(&pa, i), at(&pb, i), t)).collect(),
        offset: lerp_f64(x.offset, y.offset, t),
        align_corners: if t < 0.5 { x.align_corners } else { y.align_corners },
    })
}

fn lcm(a: usize, b: usize) -> usize {
    let (mut x, mut y) = (a, b);
    while y != 0 {
        (x, y) = (y, x % y);
    }
    a.checked_div(x).map_or(0, |q| q * b)
}

const MAX_BLEND_PROFILE_POINTS: usize = 512;

#[derive(Clone, Debug)]
struct ProfileSample {
    p: f64,
    a: (f64, f64),
    b: (f64, f64),
}

/// Fixed sample table between two width profiles, computed once so blending many steps only
/// linearly interpolates tuples.
#[derive(Clone, Debug)]
struct PreparedProfile {
    samples: Vec<ProfileSample>,
    /// Both profiles run on across the start ([`WidthProfile::smooth_seam`]; an even width does
    /// too), so every step between them does.
    smooth: bool,
}

/// Thin sorted profile sample positions `at` down to `max_len` entries using chord width error
/// on both sides of both profiles, keeping endpoints, real width steps, and isolated peaks.
fn thin_profile_positions(at: &mut Vec<f64>, x: &WidthProfile, y: &WidthProfile, max_len: usize) {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let n = at.len();
    if n <= max_len {
        return;
    }
    let vals: Vec<((f64, f64), (f64, f64))> = at.iter().map(|&p| (eval_source_at(x, p).0, eval_source_at(y, p).0)).collect();
    let must: Vec<bool> = (0..n).map(|k| k == 0 || k + 1 == n || must_keep_at(x, at[k]) || must_keep_at(y, at[k])).collect();
    let must_count = must.iter().filter(|&&m| m).count();
    let target = max_len.max(must_count);
    let mut prev: Vec<usize> = (0..n).map(|i| i.saturating_sub(1)).collect();
    let mut next: Vec<usize> = (0..n).map(|i| (i + 1).min(n - 1)).collect();
    let mut alive = vec![true; n];
    let mut err_bits = vec![0u64; n];
    let mut heap = BinaryHeap::with_capacity(n);

    let chord_err = |a: usize, k: usize, b: usize| -> u64 {
        let span = at[b] - at[a];
        let u = if span > 1e-12 { ((at[k] - at[a]) / span).clamp(0.0, 1.0) } else { 0.5 };
        let ((xl_a, xr_a), (yl_a, yr_a)) = vals[a];
        let ((xl_k, xr_k), (yl_k, yr_k)) = vals[k];
        let ((xl_b, xr_b), (yl_b, yr_b)) = vals[b];
        let err = (xl_k - lerp_f64(xl_a, xl_b, u))
            .abs()
            .max((xr_k - lerp_f64(xr_a, xr_b, u)).abs())
            .max((yl_k - lerp_f64(yl_a, yl_b, u)).abs())
            .max((yr_k - lerp_f64(yr_a, yr_b, u)).abs());
        if err.is_finite() { err.max(0.0).to_bits() } else { f64::MAX.to_bits() }
    };

    for k in 1..n.saturating_sub(1) {
        if !must[k] {
            let eb = chord_err(prev[k], k, next[k]);
            err_bits[k] = eb;
            heap.push(Reverse((eb, k)));
        }
    }

    let mut remaining = n;
    while remaining > target {
        let Some(Reverse((eb, k))) = heap.pop() else { break };
        if !alive[k] || eb != err_bits[k] {
            continue;
        }
        alive[k] = false;
        remaining -= 1;
        let (a, b) = (prev[k], next[k]);
        next[a] = b;
        prev[b] = a;
        for nbr in [a, b] {
            if !must[nbr] && alive[nbr] {
                let neb = chord_err(prev[nbr], nbr, next[nbr]);
                err_bits[nbr] = neb;
                heap.push(Reverse((neb, nbr)));
            }
        }
    }

    *at = (0..n).filter(|&k| alive[k]).map(|k| at[k]).collect();
}

/// The width profile a stroke without one is interpolated as.
fn uniform_profile() -> WidthProfile {
    WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] }
}

/// Whether two width profiles have points at the same positions and read them the same way: both
/// with a smooth seam, or neither.
fn same_profile_positions(x: &WidthProfile, y: &WidthProfile) -> bool {
    x.smooth_seam() == y.smooth_seam() && x.points.len() == y.points.len() && x.points.iter().zip(&y.points).all(|(p, q)| (p.0 - q.0).abs() <= 1e-12)
}

/// How many samples [`PreparedProfile::new`] takes from each of `positions` places to the next,
/// the place itself included: 1 for two profiles at the same positions, and as many as fit
/// `max_points` (4096 without it), 8 at most, for others.
fn profile_samples_per_span(max_points: Option<usize>, positions: usize, same_positions: bool) -> usize {
    if same_positions { 1 } else { (max_points.unwrap_or(4096) / positions.max(1)).clamp(1, 8) }
}

/// The places between profile position `p` and the `next` one where samples are added, for
/// `per_span` samples from each to the next ([`profile_samples_per_span`]). None in a gap of 1e-9
/// or less, and with a `smooth` seam none at the seam pair.
fn added_profile_places(p: f64, next: Option<f64>, per_span: usize, smooth: bool) -> impl Iterator<Item = f64> {
    let span = next.map(|q| q - p).filter(|d| *d > 1e-9);
    let places = span.into_iter().flat_map(move |d| (1..per_span).map(move |j| p + d * j as f64 / per_span as f64));
    places.filter(move |f| !smooth || off_seam_places(*f))
}

/// How many samples [`PreparedProfile::new`] makes of two profiles without a limit on the places
/// they are read at.
fn unlimited_profile_samples(x: &WidthProfile, y: &WidthProfile) -> usize {
    let (at, smooth) = merged_profile_positions(x, y);
    let per_span = profile_samples_per_span(None, at.len(), same_profile_positions(x, y));
    let samples = |(k, &p): (usize, &f64)| {
        let step = (steps_at(x, p) || steps_at(y, p)) && (!smooth || off_seam_places(p));
        1 + usize::from(step) + added_profile_places(p, at.get(k + 1).copied(), per_span, smooth).count()
    };
    at.iter().enumerate().map(samples).sum()
}

/// Whether profile position `p` is farther from 0 and 1 than a point sharing their place is
/// ([`WidthProfile::seam`]).
fn off_seam_places(p: f64) -> bool {
    p.abs() > 1e-6 && (p - 1.0).abs() > 1e-6
}

/// The positions two width profiles are interpolated at, in order: every place either has a point.
/// Also whether both run on across the start ([`PreparedProfile::smooth`]); only the seam pair is
/// then at the start and the end, as a point of an even width beside it adds nothing.
fn merged_profile_positions(x: &WidthProfile, y: &WidthProfile) -> (Vec<f64>, bool) {
    let mut at: Vec<f64> = x.points.iter().chain(&y.points).map(|p| p.0).filter(|p| p.is_finite()).collect();
    at.sort_by(f64::total_cmp);
    // Merge only truly coincident positions (same step), keeping nearby shifted steps (e.g.
    // offsets differing by ~3e-8) at their own distinct positions.
    at.dedup_by(|a, b| (*a - *b).abs() <= 1e-12);
    let smooth = (x.smooth_seam() || y.smooth_seam()) && [x, y].iter().all(|w| w.smooth_seam() || w.is_even());
    if smooth {
        at.retain(|p| off_seam_places(*p));
        at.insert(0, 0.0);
        at.push(1.0);
    }
    (at, smooth)
}

impl PreparedProfile {
    fn new(x: Option<&WidthProfile>, y: Option<&WidthProfile>, max_points: Option<usize>) -> Self {
        Self::sampled(x, y, max_points, false)
    }

    /// [`Self::new`], where `between` takes samples between the positions of two profiles that have
    /// points at the same positions too.
    fn sampled(x: Option<&WidthProfile>, y: Option<&WidthProfile>, max_points: Option<usize>, between: bool) -> Self {
        let uniform = uniform_profile();
        let (x, y) = (x.unwrap_or(&uniform), y.unwrap_or(&uniform));
        let (mut at, smooth) = merged_profile_positions(x, y);
        // Each profile is a smooth curve through its own points: samples between the positions keep
        // both curves' shapes where the other profile's points and steps change the tangents. Two
        // profiles with points at the same positions and the same wrapping behavior need none
        // (so a preset on both keys stays it).
        let same_positions = !between && same_profile_positions(x, y);
        if let Some(limit) = max_points
            && !same_positions
            && at.len() > limit
        {
            thin_profile_positions(&mut at, x, y, limit);
        }
        let per_span = profile_samples_per_span(max_points, at.len(), same_positions);
        let mut samples = Vec::with_capacity(at.len() * per_span + 2);
        for (k, &p) in at.iter().enumerate() {
            let (xb, xa, x_step) = eval_source_at(x, p);
            let (yb, ya, y_step) = eval_source_at(y, p);
            samples.push(ProfileSample { p, a: xb, b: yb });
            // A discontinuous point ends the curve on each side even where both widths match.
            if (x_step || y_step) && (!smooth || off_seam_places(p)) {
                samples.push(ProfileSample { p, a: xa, b: ya });
            }
            let added = added_profile_places(p, at.get(k + 1).copied(), per_span, smooth);
            samples.extend(added.map(|f| ProfileSample { p: f, a: x.at(f), b: y.at(f) }));
        }
        Self { samples, smooth }
    }

    fn at(&self, t: f64) -> WidthProfile {
        let mut points: Vec<_> = self.samples.iter().map(|s| (s.p, lerp_f64(s.a.0, s.b.0, t), lerp_f64(s.a.1, s.b.1, t))).collect();
        if self.smooth {
            WidthProfile::snap_seam(&mut points);
        }
        WidthProfile { points }
    }
}

/// Interpolate width profiles (none is uniform) at every position either has a width point,
/// keeping their discontinuous points (a position where either steps gives two points).
fn lerp_profile(x: Option<&WidthProfile>, y: Option<&WidthProfile>, t: f64) -> Option<WidthProfile> {
    if x.is_none() && y.is_none() {
        return None;
    }
    Some(PreparedProfile::new(x, y, None).at(t))
}

/// If width profile `w` has two or more knots coincident at `p` (within `1e-12`), return its
/// `(before, after)` factors there. Nearby interior steps further than `1e-12` away do not
/// trigger a step at `p`.
fn exact_step_around(w: &WidthProfile, p: f64) -> Option<((f64, f64), (f64, f64))> {
    let i = w.points.partition_point(|q| q.0 < p - 1e-12);
    let j = w.points[i..].partition_point(|q| q.0 <= p + 1e-12);
    (j > 1).then(|| {
        let a = w.points[i];
        let b = w.points[i + j - 1];
        ((a.1, a.2), (b.1, b.2))
    })
}

/// Evaluate source profile `w` at `p`, reading exact knot values (`<= 1e-12`) without hitting
/// `WidthProfile::at`'s `1e-9` denominator floor on close authored pairs, plus step limits.
fn eval_source_at(w: &WidthProfile, p: f64) -> ((f64, f64), (f64, f64), bool) {
    if let Some((b, a)) = exact_step_around(w, p) {
        return (b, a, true);
    }
    let i = w.points.partition_point(|q| q.0 < p - 1e-12);
    if let Some(q) = w.points.get(i).filter(|q| (q.0 - p).abs() <= 1e-12) {
        let v = (q.1, q.2);
        return (v, v, false);
    }
    let v = w.at(p);
    (v, v, false)
}

/// Whether `p` is a coincident step or either knot of an authored close step pair (`<= 1e-9`) in `w`.
fn must_keep_at(w: &WidthProfile, p: f64) -> bool {
    let i = w.points.partition_point(|q| q.0 < p - 1e-12);
    let end = i + w.points[i..].partition_point(|q| q.0 <= p + 1e-12);
    (end.saturating_sub(i) > 1)
        || (i..end).any(|k| {
            k.checked_sub(1).and_then(|j| w.points.get(j)).is_some_and(|prev| (w.points[k].0 - prev.0).abs() <= 1e-9)
                || w.points.get(k + 1).is_some_and(|next| (next.0 - w.points[k].0).abs() <= 1e-9)
        })
}

/// Whether width profile `w` has a discontinuous step right at `p` (within `1e-12`).
fn steps_at(w: &WidthProfile, p: f64) -> bool {
    exact_step_around(w, p).is_some()
}

/// The positions along the stroke where either of two pen recordings has a sample, in order.
fn sample_positions(x: Option<&[(f64, f64)]>, y: Option<&[(f64, f64)]>) -> Vec<f64> {
    let mut at: Vec<f64> = x.unwrap_or_default().iter().chain(y.unwrap_or_default()).map(|p| p.0).filter(|p| p.is_finite()).collect();
    at.sort_by(f64::total_cmp);
    // Within the distance `step_after` reads a step at, so a sample near a step keeps the step.
    at.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
    if at.is_empty() {
        at = vec![0.0, 1.0];
    }
    at
}

/// The value pen recording `p` steps to at position `f`, where two or more of its samples share
/// that position (reading at `f` gives the first of them); None where it doesn't step.
fn step_after(p: Option<&[(f64, f64)]>, f: f64) -> Option<f64> {
    let p = p?;
    let i = p.partition_point(|q| q.0 < f - 1e-9);
    let j = p.partition_point(|q| q.0 <= f + 1e-9).checked_sub(1)?;
    (j > i && (p.get(i)?.0 - f).abs() <= 1e-9).then(|| p.get(j).map(|q| q.1)).flatten()
}

/// Two pen recordings read at every position either has a sample, as (position, x's value, y's
/// value): `read_x` and `read_y` read them, and `clean` makes a stepped sample's value one they
/// would read. A position where either steps gives two, before and after the step.
fn paired_samples(
    x: Option<&[(f64, f64)]>,
    y: Option<&[(f64, f64)]>,
    read_x: impl Fn(f64) -> f64,
    read_y: impl Fn(f64) -> f64,
    clean: impl Fn(f64) -> f64,
) -> Vec<(f64, f64, f64)> {
    let mut out = Vec::new();
    for f in sample_positions(x, y) {
        let (a, b) = (read_x(f), read_y(f));
        out.push((f, a, b));
        let (sa, sb) = (step_after(x, f), step_after(y, f));
        if sa.is_some() || sb.is_some() {
            out.push((f, sa.map_or(a, &clean), sb.map_or(b, &clean)));
        }
    }
    out
}

/// Interpolate pressure, tilt or wheel readings at every sample position in either recording,
/// keeping discontinuities. Move positions to the step before simplification. Missing recordings
/// read as [`PressureProfile::MID`]. Return None when both are missing.
fn lerp_pressure(x: Option<&PressureProfile>, y: Option<&PressureProfile>, t: f64, fractions: Option<FractionMap<'_>>) -> Option<PressureProfile> {
    if x.is_none() && y.is_none() {
        return None;
    }
    let read = |p: Option<&PressureProfile>, f: f64| p.map_or(PressureProfile::MID, |p| p.at(f));
    let clean = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { PressureProfile::MID };
    let samples = paired_samples(x.map(|p| p.points.as_slice()), y.map(|p| p.points.as_slice()), |f| read(x, f), |f| read(y, f), clean);
    PressureProfile::from_samples(samples.into_iter().map(|(f, a, b)| (fit_fraction(f, fractions), lerp_f64(a, b, t))))
}

/// Interpolate pen angle recordings (bearing or barrel rotation) at every position either has a
/// sample: the steps turn from one key's angle to the other's the shorter way round at the
/// stroke's start, and keep the whole turns each recording makes along the stroke. Sample
/// positions move to the step before simplification. Missing recordings read as 0°.
/// Return None when both are missing.
fn lerp_angle(x: Option<&AngleProfile>, y: Option<&AngleProfile>, t: f64, fractions: Option<FractionMap<'_>>) -> Option<AngleProfile> {
    if x.is_none() && y.is_none() {
        return None;
    }
    let read = |p: Option<&AngleProfile>, f: f64| p.map_or(0.0, |p| p.unwrapped_at(f));
    let clean = |v: f64| if v.is_finite() { v } else { 0.0 };
    let pairs = paired_samples(x.map(|p| p.points.as_slice()), y.map(|p| p.points.as_slice()), |f| read(x, f), |f| read(y, f), clean);
    // Whole turns that bring the two angles within half a turn of each other at the first position.
    let d0 = pairs.first().map_or(0.0, |&(_, a, b)| b - a);
    let turns = craft_geom::normalize_deg(d0) - d0;
    let value = |a: f64, b: f64| a + (b - a + turns) * t;
    // Both curves are straight between two positions; samples are added where the steps turn
    // through 90° or more between them, since `AngleProfile::from_samples` joins neighbours the
    // shorter way round. A document's recordings can be long, so the added samples are limited.
    let mut budget = 4 * PressureProfile::MAX_POINTS;
    let mut samples = Vec::with_capacity(pairs.len());
    let mut prev: Option<(f64, f64)> = None;
    for (f, a, b) in pairs {
        let v = value(a, b);
        if let Some((pf, pv)) = prev.filter(|p| f - p.0 > 1e-9) {
            let parts = ((v - pv).abs() / 90.0).ceil().min((budget + 1) as f64) as usize;
            for k in 1..parts {
                let g = pf + (f - pf) * k as f64 / parts as f64;
                samples.push((g, value(read(x, g), read(y, g))));
            }
            budget -= parts.saturating_sub(1).min(budget);
        }
        samples.push((f, v));
        prev = Some((f, v));
    }
    AngleProfile::from_samples(samples.into_iter().map(|(f, v)| (fit_fraction(f, fractions), v)))
}

/// How closed a key's stroke is, so open keys ignore dormant `profile_start` offsets and mixed
/// keys preserve active offsets on their closed subpaths without rotating open subpaths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StrokeClosure {
    Open,
    Mixed,
    Closed,
}

impl StrokeClosure {
    fn of(node: &Node) -> Self {
        let mut any = false;
        let mut all = true;
        let mut saw = false;
        fn walk(node: &Node, saw: &mut bool, any: &mut bool, all: &mut bool) {
            match &node.kind {
                NodeKind::Path { path, .. } => {
                    for sp in &path.subpaths {
                        *saw = true;
                        *any |= sp.closed;
                        *all &= sp.closed;
                    }
                }
                NodeKind::Compound { children, .. } | NodeKind::Group { children, .. } => {
                    for c in children {
                        walk(c, saw, any, all);
                    }
                }
                _ => {
                    *saw = true;
                    *any = true;
                }
            }
        }
        walk(node, &mut saw, &mut any, &mut all);
        if !saw {
            return if matches!(node.kind, NodeKind::Path { .. }) { Self::Open } else { Self::Closed };
        }
        match (any, all) {
            (false, _) => Self::Open,
            (true, false) => Self::Mixed,
            (true, true) => Self::Closed,
        }
    }
}

fn prepare_stroke_profile(x: &StrokeLayer, y: &StrokeLayer, closure: (StrokeClosure, StrokeClosure)) -> Option<PreparedProfile> {
    if (x.profile.is_none() && y.profile.is_none()) || closure.0 == StrokeClosure::Mixed || closure.1 == StrokeClosure::Mixed {
        return None;
    }
    let xs = if closure.0 == StrokeClosure::Open { 0.0 } else { x.profile_start_norm() };
    let ys = if closure.1 == StrokeClosure::Open { 0.0 } else { y.profile_start_norm() };
    if (xs - ys).abs() <= 1e-12 {
        return None;
    }
    let xp = x.profile.as_ref().map(|p| p.shifted_by(xs));
    let yp = y.profile.as_ref().map(|p| p.shifted_by(ys));
    Some(PreparedProfile::new(xp.as_ref(), yp.as_ref(), Some(MAX_BLEND_PROFILE_POINTS)))
}

fn appearance_stacks_match(a: &Appearance, b: &Appearance) -> bool {
    a.items.len() == b.items.len()
        && a.items.iter().zip(&b.items).all(|(x, y)| {
            matches!((x, y), (AppearanceItem::Fill(_), AppearanceItem::Fill(_)) | (AppearanceItem::Stroke(_), AppearanceItem::Stroke(_)))
        })
}

/// Prepare profiles by row for matching stacks and for the top stroke pair otherwise.
/// The callback receives the strokes' rows in `a` and `b`.
fn prepare_appearance_profiles(
    a: &Appearance,
    b: &Appearance,
    prepare: impl Fn(&StrokeLayer, &StrokeLayer, (usize, usize)) -> Option<PreparedProfile>,
) -> Vec<Option<PreparedProfile>> {
    if appearance_stacks_match(a, b) {
        a.items
            .iter()
            .zip(&b.items)
            .enumerate()
            .map(|(i, (x, y))| match (x, y) {
                (AppearanceItem::Stroke(x), AppearanceItem::Stroke(y)) => prepare(x, y, (i, i)),
                _ => None,
            })
            .collect()
    } else {
        let top = |appearance: &Appearance| appearance.items.iter().rposition(|item| matches!(item, AppearanceItem::Stroke(_)));
        match (top(a), top(b)) {
            (Some(i), Some(j)) => vec![a.stroke_at(Some(i)).zip(b.stroke_at(Some(j))).and_then(|(x, y)| prepare(x, y, (i, j)))],
            _ => vec![],
        }
    }
}

/// [`lerp_paint_on`] of two strokes' paints. The placement interpolates with the step's shape, and
/// is then fitted to `width`, the width of the step's stroke, which follows the colors.
fn lerp_stroke_paint(a: &Paint, b: &Paint, t: f32, boxes: Option<&StepBoxes>, widths: (f64, f64), width: f64) -> Paint {
    let strokes = boxes.map(|boxes| boxes.strokes(widths.0, widths.1, lerp_f64(widths.0, widths.1, boxes.t)));
    let mut paint = lerp_paint_on(a, b, t, strokes.as_ref());
    if let (Paint::Gradient(g), Some(boxes), Some(strokes)) = (&mut paint, boxes, strokes) {
        let actual = stroke_paint_bounds(boxes.step, width);
        if strokes.step != actual {
            g.refit(strokes.step, actual);
        }
    }
    paint
}

/// Interpolate a stroke's paint, opacity, miter limit, dashes, arrowhead scale, width profile and
/// the pen pressure, tilt, bearing, rotation and wheel its brush reads into `o` (a copy of the
/// nearer stroke, so caps, joins, alignment, arrowheads and brushes switch halfway), whose width
/// the caller has set to the step's. `closure` reports whether each key's stroke runs on open,
/// mixed, or closed subpaths.
fn lerp_stroke(
    o: &mut StrokeLayer,
    x: &StrokeLayer,
    y: &StrokeLayer,
    t: f64,
    closure: (StrokeClosure, StrokeClosure),
    (prepared, fractions): (Option<&PreparedProfile>, Option<FractionMap<'_>>),
    boxes: Option<&StepBoxes>,
) {
    let tf = t as f32;
    let in_box = |s: &StrokeLayer| s.gradient_mode == StrokeGradientMode::Within;
    let boxes = boxes.map(|boxes| StepBoxes { in_box: (in_box(x), in_box(y)), ..*boxes });
    let widths = (x.width, y.width);
    o.paint = lerp_stroke_paint(&x.paint, &y.paint, tf, boxes.as_ref(), widths, o.width);
    o.plate_source = if x.plate_source.is_some() || y.plate_source.is_some() {
        let a = x.plate_source.as_deref().unwrap_or(&x.paint);
        let b = y.plate_source.as_deref().unwrap_or(&y.paint);
        Some(Box::new(lerp_stroke_paint(a, b, tf, boxes.as_ref(), widths, o.width)))
    } else {
        None
    };
    o.opacity = lerp_f32(x.opacity, y.opacity, tf);
    o.miter_limit = lerp_f64(x.miter_limit, y.miter_limit, t);
    o.dash = lerp_dash(x.dash.as_ref(), y.dash.as_ref(), t);
    o.arrow_scale = (lerp_f64(x.arrow_scale.0, y.arrow_scale.0, t), lerp_f64(x.arrow_scale.1, y.arrow_scale.1, t));
    let xs = if closure.0 == StrokeClosure::Open { 0.0 } else { x.profile_start_norm() };
    let ys = if closure.1 == StrokeClosure::Open { 0.0 } else { y.profile_start_norm() };
    if let Some(prep) = prepared {
        o.profile = Some(prep.at(t));
        o.profile_start = 0.0;
    } else if (xs - ys).abs() <= 1e-12 {
        o.profile = lerp_profile(x.profile.as_ref(), y.profile.as_ref(), t);
        o.profile_start = xs;
    } else if closure.0 == StrokeClosure::Mixed || closure.1 == StrokeClosure::Mixed {
        // Mixed paths share one profile across open and closed subpaths: keep the profile unshifted
        // for open subpaths and interpolate the cyclic offset along the shorter arc.
        o.profile = lerp_profile(x.profile.as_ref(), y.profile.as_ref(), t);
        o.profile_start = lerp_profile_start(xs, ys, t);
    } else {
        o.profile = prepare_stroke_profile(x, y, closure).map(|p| p.at(t));
        o.profile_start = 0.0;
    }
    // A brushed key without a width profile counts as an even one beside a key whose brush follows
    // its profile, so the brush widens gradually over the steps. One with pen samples doesn't, as its
    // brush can take its size from them.
    let keys = [x, y];
    let sampled = |s: &StrokeLayer| s.pressure.is_some() || s.tilt.is_some() || s.bearing.is_some() || s.rotation.is_some() || s.wheel.is_some();
    let even = |s: &StrokeLayer| s.profile.is_none() && !sampled(s);
    if keys.iter().all(|s| s.brush.is_some() && (s.brush_uses_width_profile || even(s))) {
        o.brush_uses_width_profile = o.profile.is_some() && keys.iter().any(|s| s.brush_uses_width_profile);
    }
    o.pressure = lerp_pressure(x.pressure.as_ref(), y.pressure.as_ref(), t, fractions);
    o.tilt = lerp_pressure(x.tilt.as_ref(), y.tilt.as_ref(), t, fractions);
    o.bearing = lerp_angle(x.bearing.as_ref(), y.bearing.as_ref(), t, fractions);
    o.rotation = lerp_angle(x.rotation.as_ref(), y.rotation.as_ref(), t, fractions);
    o.wheel = lerp_pressure(x.wheel.as_ref(), y.wheel.as_ref(), t, fractions);
}

/// The paint a stroke was given: its `plate_source` when a separation plate replaced its paint
/// (an overprinting ink that the plate does not print has no paint there), else its paint.
fn source_paint(s: &StrokeLayer) -> &Paint {
    s.plate_source.as_deref().unwrap_or(&s.paint)
}

/// The paint a fill was given: its `plate_source` when a separation plate cleared its paint, else
/// its paint.
fn fill_source(f: &crate::appearance::FillLayer) -> &Paint {
    f.plate_source.as_deref().unwrap_or(&f.paint)
}

/// The paint an appearance item was given ([`fill_source`], [`source_paint`]).
fn item_source(i: &AppearanceItem) -> &Paint {
    match i {
        AppearanceItem::Fill(f) => fill_source(f),
        AppearanceItem::Stroke(s) => source_paint(s),
    }
}

/// The paint of `ap`'s top stroke as [`source_paint`] reads it, or no paint without a stroke.
fn top_stroke_source(ap: &Appearance) -> Paint {
    ap.stroke().map_or(Paint::None, |s| source_paint(s).clone())
}

/// The paint of `ap`'s top fill as [`fill_source`] reads it, or no paint without a fill.
fn top_fill_source(ap: &Appearance) -> Paint {
    ap.fill().map_or(Paint::None, |f| fill_source(f).clone())
}

/// Put each fill or stroke that step `out` at `t` copies from one key ([`lerp_appearance`]) on
/// the side of the contents it has on that key. The other rows stay on their side, and the rows
/// of each side keep their order. When the keys' stacks differ, a moved fill goes right above the
/// top fill of its side (under every row without one) and a moved stroke over every row.
fn keep_contents_sides(out: &mut Appearance, a: &Appearance, b: &Appearance, t: f64) {
    // Each row's place: whether it is above the contents, then its order on that side. Row `i` is
    // at `2 * i + 1`, so a moved row can go right above it or under every row.
    let at = out.contents_at();
    let start: Vec<(bool, usize)> = (0..out.items.len()).map(|i| (i >= at, 2 * i + 1)).collect();
    let mut places = start.clone();
    // A back key's stroke is hidden instead of copied.
    let stroke_side = |x: &Paint, y: &Paint| painted_against_none(x, y, t).filter(|side| *side == Side::B);
    if appearance_stacks_match(a, b) {
        for (i, (place, (x, y))) in places.iter_mut().zip(a.items.iter().zip(&b.items)).enumerate() {
            let side = match (x, y) {
                (AppearanceItem::Fill(x), AppearanceItem::Fill(y)) => painted_against_none(fill_source(x), fill_source(y), t),
                (AppearanceItem::Stroke(x), AppearanceItem::Stroke(y)) => stroke_side(source_paint(x), source_paint(y)),
                _ => None,
            };
            match side {
                Some(Side::A) => place.0 = i >= a.contents_at(),
                Some(Side::B) => place.0 = i >= b.contents_at(),
                None => {}
            }
        }
    } else {
        let sides = [
            (true, painted_against_none(&top_fill_source(a), &top_fill_source(b), t)),
            (false, stroke_side(&top_stroke_source(a), &top_stroke_source(b))),
        ];
        for (is_fill, side) in sides {
            let Some(side) = side else { continue };
            let source = if side == Side::A { a } else { b };
            let top = |ap: &Appearance| ap.items.iter().rposition(|item| item.is_fill() == is_fill);
            if let (Some(row), Some(from)) = (top(out), top(source))
                && let Some(place) = places.get_mut(row)
                && place.0 != (from >= source.contents_at())
            {
                // The top fill stays over the other fills, under the strokes above them, and the
                // top stroke goes over every row.
                let above = !place.0;
                let fill_below = start.iter().zip(&out.items).rfind(|(other, item)| other.0 == above && item.is_fill());
                *place = (above, if is_fill { fill_below.map_or(0, |(other, _)| other.1 + 1) } else { usize::MAX });
            }
        }
    }
    if places == start {
        return;
    }
    let mut rows: Vec<_> = places.into_iter().zip(std::mem::take(&mut out.items)).collect();
    rows.sort_by_key(|(place, _)| *place);
    let count = rows.iter().filter(|((above, _), _)| !above).count();
    out.items = rows.into_iter().map(|(_, item)| item).collect();
    out.set_contents_at(count);
}

/// Set `o` to the front key's stroke `y` against a back key's stroke with no paint: every step
/// draws `y` (paint, caps, joins, dashes, arrowheads, brush and profile) at `t` of its weight.
/// `closure` is whether `y`'s key runs on open, mixed or closed subpaths.
fn grow_stroke(o: &mut StrokeLayer, y: &StrokeLayer, t: f64, closure: StrokeClosure, boxes: Option<&StepBoxes>) {
    *o = y.clone();
    o.width = y.width * t;
    let boxes = boxes.map(|boxes| boxes.strokes(y.width, y.width, o.width));
    for paint in std::iter::once(&mut o.paint).chain(o.plate_source.as_deref_mut()) {
        move_paint(paint, boxes.as_ref(), Side::B);
    }
    // An open key's strokes ignore their `profile_start` (see `lerp_appearance_prepared`).
    if closure == StrokeClosure::Open {
        o.profile_start = 0.0;
    }
}

/// The key that every fill and stroke of the steps comes from, when the other key's are all hidden,
/// have no paint, or are strokes of the back key `a` that its steps leave out
/// ([`painted_against_none`]).
fn only_painter(a: &Appearance, b: &Appearance) -> Option<Side> {
    let shows = |i: &AppearanceItem| i.visible() && !item_source(i).is_none();
    // Strokes pair row by row in stacks that match, and only the top ones in others.
    let matching = appearance_stacks_match(a, b);
    let top = |ap: &Appearance| ap.items.iter().rposition(|i| !i.is_fill());
    let (top_a, top_b) = (top(a), top(b));
    let left_out = |row: usize, stroke: &AppearanceItem| {
        let against = if matching { Some(row) } else { top_b }.and_then(|i| b.items.get(i));
        (matching || top_a == Some(row)) && painted_against_none(item_source(stroke), against.map_or(&Paint::None, item_source), 0.5) == Some(Side::A)
    };
    let from_a = a.items.iter().enumerate().any(|(row, i)| shows(i) && (i.is_fill() || !left_out(row, i)));
    match (from_a, b.items.iter().any(shows)) {
        (true, false) => Some(Side::A),
        (false, true) => Some(Side::B),
        _ => None,
    }
}

/// Whether appearance row `item` draws in the composite: it is visible, above 0% opacity and has
/// a source paint, and a stroke has a weight.
fn row_draws(item: &AppearanceItem) -> bool {
    item.visible()
        && item.opacity() > 0.0
        && match item {
            AppearanceItem::Fill(f) => !fill_source(f).is_none(),
            AppearanceItem::Stroke(s) => !source_paint(s).is_none() && s.width > 0.0,
        }
}

/// The index of the one row of `ap` that draws, if exactly one does.
fn only_drawn_row(ap: &Appearance) -> Option<usize> {
    let mut drawn = ap.items.iter().enumerate().filter(|(_, item)| row_draws(item)).map(|(i, _)| i);
    let first = drawn.next()?;
    drawn.next().is_none().then_some(first)
}

/// The side of the key whose only drawn row is a fill when the other key's only drawn row is a
/// stroke, as [`Lerp::with_rings`] takes them: solid or non-contour gradient source paints, no row
/// or object-level effects on either key, and a stroke with no brush, dashes, or width profile.
/// A stroke gradient laid along or across the path is refused.
fn ring_fill_side(a: &Appearance, b: &Appearance) -> Option<Side> {
    if !a.effects.is_empty() || !b.effects.is_empty() {
        return None;
    }
    let paints = |p: &Paint| match p {
        Paint::Solid { .. } => true,
        Paint::Gradient(g) => g.gradient.kind != GradientKind::Contour,
        _ => false,
    };
    let fill = |ap: &Appearance| match only_drawn_row(ap).and_then(|i| ap.items.get(i)) {
        Some(AppearanceItem::Fill(f)) => paints(fill_source(f)) && f.effects.is_empty(),
        _ => false,
    };
    let stroke = |ap: &Appearance| match only_drawn_row(ap).and_then(|i| ap.items.get(i)) {
        Some(AppearanceItem::Stroke(s)) => {
            paints(source_paint(s))
                && s.effects.is_empty()
                && s.brush.is_none()
                && s.width > 0.0
                && !lays_gradient_on_path(s)
                && s.profile.is_none()
                && !s.dash.as_ref().is_some_and(Dash::is_dashed)
        }
        _ => false,
    };
    if fill(a) && stroke(b) {
        Some(Side::A)
    } else if fill(b) && stroke(a) {
        Some(Side::B)
    } else {
        None
    }
}

/// The fill side of a ring pair, with both keys closed paths or compound paths and neither a point.
fn ring_key_fill_side(a: &Node, b: &Node, closure: (StrokeClosure, StrokeClosure)) -> Option<Side> {
    if closure != (StrokeClosure::Closed, StrokeClosure::Closed) || !supplies_point_paint(a) || !supplies_point_paint(b) {
        return None;
    }
    ring_fill_side(&a.appearance, &b.appearance).filter(|_| !is_point_key(a) && !is_point_key(b))
}

/// The least distance between parallel lines enclosing the path's anchors and handles in any
/// direction, or 0 for a point or a segment.
fn smallest_width(path: &PathData) -> f64 {
    let points = path.subpaths.iter().flat_map(|sp| &sp.anchors).flat_map(|a| [a.p, a.h_in, a.h_out]).collect();
    let hull = craft_geom::shapes::convex_hull(points);
    let n = hull.len();
    if n < 3 {
        return 0.0;
    }
    let mut width = f64::INFINITY;
    let mut far = 1;
    for (i, &start) in hull.iter().enumerate() {
        let edge = hull[(i + 1) % n] - start;
        let unit_edge = edge / edge.hypot();
        let height = |j: usize| unit_edge.cross(hull[j % n] - start).abs();
        // The farthest corner advances around the hull as the edge turns.
        while far < i + n - 1 && height(far + 1) >= height(far) {
            far += 1;
        }
        width = width.min(height(far));
    }
    width
}

/// The width of a ring step: its smallest width ([`smallest_width`]) when `hull` is true, else
/// the narrower side of its box, or 0 when it has no box.
fn ring_width(path: &PathData, hull: bool) -> f64 {
    if hull { smallest_width(path) } else { path.bounds().map_or(0.0, |b| b.width().min(b.height())) }
}

/// Most work the ring measurements of one blend expansion take, counting each key's charge and the
/// distances its search measures, shared equally between key pairs that make steps, between the
/// members a group pair matches, and between the two keys of each pair.
const RING_WORK: usize = 1 << 23;

/// The part of a pair's share of [`RING_WORK`], one in this many, that it may take on top of the
/// share to compare contours only one key has with the matched ones ([`PathPair::turn_extras`]).
const RING_TURN_SHARE: usize = 32;

/// Work charged for each anchor of a ring key before its search, on top of the square of its
/// anchor count.
const RING_ANCHOR_WORK: usize = 64;

/// Width (pt) the step at a ring key is scaled to before the key's largest circle is measured.
const RING_MEASURE_WIDTH: f64 = 10.0;

/// Most step anchors measured across convex hulls ([`smallest_width`]) in one blend expansion,
/// counted over every step and shared equally between key pairs that make steps and between the
/// members a group pair matches. A pair whose share does not cover its steps measures them and
/// its keys' ratios across their boxes.
const RING_HULL_WORK: usize = 1 << 18;

/// The radius of the largest circle inside the key's filled area divided by half `step_width`,
/// the width of the step at that key ([`Lerp::ring_step_width`]) in the pair's measure, clamped
/// to 0..=1.
/// The circle is measured on a copy moved to the origin and scaled so that `step_width` becomes
/// `RING_MEASURE_WIDTH`. Returns 1 when the key has no path or no box, when `work` does not cover
/// the key's charge (checked before calling `step_width`), when the width is not positive and
/// finite, or when the search fails within the remaining work.
fn ring_fill_ratio(key: &Node, step_width: impl FnOnce() -> f64, work: usize) -> f64 {
    #[cfg(test)]
    MEASURED_RING_KEYS.with(|keys| keys.set(keys.get() + 1));
    let Some((path, rule, _)) = node_path(key) else { return 1.0 };
    let anchors = path.subpaths.iter().try_fold(0usize, |n, sp| n.checked_add(sp.anchors.len()));
    let charge = anchors.and_then(|n| n.checked_add(RING_ANCHOR_WORK)?.checked_mul(n));
    let Some(mut rest) = charge.and_then(|cost| work.checked_sub(cost)) else { return 1.0 };
    let width = step_width();
    if !(width > 0.0 && width.is_finite()) {
        return 1.0;
    }
    let Some(bounds) = path.bounds() else { return 1.0 };
    let center = bounds.center();
    let scaled = path.transformed(Affine::translate(-center.to_vec2())).transformed(Affine::scale(RING_MEASURE_WIDTH / width));
    match craft_pathops::addons::pathtools::inscribed_circle_within(&scaled, rule, &mut rest) {
        Ok(circle) => (circle.radius / (RING_MEASURE_WIDTH / 2.0)).clamp(0.0, 1.0),
        Err(_) => 1.0,
    }
}

/// Whether [`Lerp::with_stroke_edges`] interpolates the edges of strokes `x` and `y` of closed keys:
/// their alignments differ, both have a paint other than a contour gradient, and neither has a
/// brush or effects of its own. When either has a gradient that can be laid along or across the path
/// (not a freeform one), neither has a mode that lays it so: a step takes its mode from the nearer
/// key, even from a solid stroke. The mode that a pattern or freeform stroke keeps does not count:
/// a pattern's steps take paint and mode from one key, and so do a freeform gradient's, unless they
/// are freeform, which no mode lays along or across the path.
fn blends_edges(x: &StrokeLayer, y: &StrokeLayer) -> bool {
    let plain = |s: &StrokeLayer| {
        let painted = match source_paint(s) {
            Paint::None => false,
            Paint::Gradient(g) => g.gradient.kind != GradientKind::Contour,
            _ => true,
        };
        painted && s.brush.is_none() && s.effects.is_empty()
    };
    let freeform = |g: &GradientPaint| g.gradient.kind == GradientKind::Freeform;
    let gradient = [x, y].iter().any(|s| matches!(source_paint(s), Paint::Gradient(g) if !freeform(g)));
    let on_path = [x, y].iter().any(|s| {
        s.gradient_mode != StrokeGradientMode::Within
            && match source_paint(s) {
                Paint::Pattern { .. } => false,
                Paint::Gradient(g) => !freeform(g),
                _ => true,
            }
    });
    x.align != y.align && plain(x) && plain(y) && !(gradient && on_path)
}

/// Whether `ap` or a fill or stroke of it has effects. Those of an object or a fill can read the
/// object's top stroke, which would be only part of a stroke that a step draws as two. The ones that
/// Don't Fill Open Paths gives a fill ([`crate::open_fills::is_part_effect`]) read no stroke.
fn has_effects(ap: &Appearance) -> bool {
    let reads = |e: &crate::Effect| !crate::open_fills::is_part_effect(&e.id);
    !ap.effects.is_empty() || ap.items.iter().any(|item| item.effects().iter().any(reads))
}

/// How far stroke `s` of a closed path reaches inside and outside the path, before its width
/// profile.
fn stroke_reaches(s: &StrokeLayer) -> (f64, f64) {
    match s.align {
        StrokeAlign::Center => (s.width / 2.0, s.width / 2.0),
        StrokeAlign::Inside => (s.width, 0.0),
        StrokeAlign::Outside => (0.0, s.width),
    }
}

/// Make stroke `s` of a closed path reach `inner` inside and `outer` outside the path, and return
/// the second stroke that takes, if any, to draw right above it.
///
/// An inside or outside stroke covers the farther reach and a centered one the nearer reach on both
/// sides of the path, so that the first is clipped to its side as the keys' strokes are and no gap
/// shows along the path. Where the overlap would show ([`hides_overlap`]), an inside and an outside
/// stroke meet at the path instead. An unplaced gradient, which would fit each stroke's own weight,
/// is placed as it fits `s` on a shape with the box `step`.
fn split_reaches(s: &mut StrokeLayer, (inner, outer): (f64, f64), step: Rect) -> Option<StrokeLayer> {
    let grown = step.inflate(s.width / 2.0, s.width / 2.0);
    for paint in std::iter::once(&mut s.paint).chain(s.plate_source.as_deref_mut()) {
        if let Paint::Gradient(g) = paint {
            g.pin(grown);
        }
    }
    let (far, near) = (inner.max(outer), inner.min(outer));
    if far - near <= far * 1e-9 {
        (s.align, s.width) = (StrokeAlign::Center, far + near);
        return None;
    }
    let (side, other) = if inner > outer { (StrokeAlign::Inside, StrokeAlign::Outside) } else { (StrokeAlign::Outside, StrokeAlign::Inside) };
    (s.align, s.width) = (side, far);
    (near > 0.0).then(|| {
        let mut shared = s.clone();
        (shared.align, shared.width) = if hides_overlap(s) { (StrokeAlign::Center, 2.0 * near) } else { (other, near) };
        shared
    })
}

/// Whether drawing stroke `s` twice looks the same as drawing it once: it is opaque, in Normal
/// mode, with a solid color or a gradient whose colors are all opaque. A pattern may not be.
fn hides_overlap(s: &StrokeLayer) -> bool {
    s.opacity >= 1.0
        && s.blend == vectorcraft_color::BlendMode::Normal
        && match source_paint(s) {
            Paint::Solid { .. } => true,
            Paint::Gradient(g) => {
                g.gradient.stops.iter().all(|stop| stop.opacity >= 1.0) && g.freeform.iter().flat_map(|f| &f.points).all(|point| point.opacity >= 1.0)
            }
            Paint::None | Paint::Pattern { .. } => false,
        }
}

/// The fills and strokes of a ring step at color position `tc` (strictly between the keys) whose
/// shape has the geometric box `step`, between keys `a` and `b` of which `fill_side` has only a
/// fill and the other only a stroke ([`ring_fill_side`]). The step takes the stroke key's rows,
/// with its drawn stroke aligned inside. Its weight goes from `full`, half the step's width
/// ([`ring_width`]) scaled by the keys' fill ratios interpolated at the step's shape position
/// (each ratio measured against the width of the step at that key in the same measure), to the
/// part of the stroke key's stroke inside its path (half its weight when centered, all of it
/// inside, none outside). Its paint and opacity go from the fill's to the stroke's. The blend
/// mode and overprint come from the nearer row in the color transition, with key `b` used at
/// halfway. The ring's gradient is pinned to the step's box grown on each side by half the
/// placement weight, which goes from zero at the fill end to the stroke key's weight at the
/// stroke end.
fn ring_appearance(a: &Appearance, b: &Appearance, fill_side: Side, full: f64, tc: f64, step: Rect, boxes: Option<&StepBoxes>) -> Appearance {
    let (filled, stroked) = if fill_side == Side::A { (a, b) } else { (b, a) };
    let mut out = stroked.clone();
    let fill = only_drawn_row(filled).and_then(|i| match filled.items.get(i) {
        Some(AppearanceItem::Fill(f)) => Some(f),
        _ => None,
    });
    let row = only_drawn_row(&out);
    if let (Some(fill), Some(i)) = (fill, row)
        && let Some(AppearanceItem::Stroke(o)) = out.items.get_mut(i)
    {
        let own = o.clone();
        // The ring ends at the part of the key's stroke inside its path, so its hole meets the key's.
        let inward = match own.body(true) {
            (_, Some(false)) => 0.0,
            (_, Some(true)) => own.width,
            (half, None) => half,
        };
        let tf = tc as f32;
        // A gradient's placement goes from the fill's box to the stroke's paint box with the
        // colors, apart from the ring's own weight.
        let (width, opacity, placed) = if fill_side == Side::A {
            (lerp_f64(full, inward, tc), lerp_f32(fill.opacity, own.opacity, tf), own.width * tc)
        } else {
            (lerp_f64(inward, full, tc), lerp_f32(own.opacity, fill.opacity, tf), own.width * (1.0 - tc))
        };
        let paint_on_ring = |fill: &Paint, stroke: &Paint| {
            let mut paint = if fill_side == Side::A {
                lerp_stroke_paint(fill, stroke, tf, boxes, (0.0, own.width), placed)
            } else {
                lerp_stroke_paint(stroke, fill, tf, boxes, (own.width, 0.0), placed)
            };
            // An unplaced gradient would be fitted to the ring's weight when drawn.
            if let Paint::Gradient(g) = &mut paint {
                g.pin(stroke_paint_bounds(step, placed));
            }
            paint
        };
        o.width = width;
        o.paint = paint_on_ring(&fill.paint, &own.paint);
        o.plate_source =
            (fill.plate_source.is_some() || own.plate_source.is_some()).then(|| Box::new(paint_on_ring(fill_source(fill), source_paint(&own))));
        o.opacity = opacity;
        o.align = StrokeAlign::Inside;
        o.gradient_mode = StrokeGradientMode::Within;
        let near = if tc < 0.5 { Side::A } else { Side::B };
        if near == fill_side {
            o.blend = fill.blend;
            (o.overprint, o.darkened) = (fill.overprint, fill.darkened);
        }
    }
    out
}

/// Clear the paint of a step's stroke `o` whose front key's stroke has no paint: the back key's
/// painted stroke is not drawn on the steps.
fn hide_stroke(o: &mut StrokeLayer) {
    o.paint = Paint::None;
    o.plate_source = None;
}

/// Whether step stroke `s` (appearance item `item`) draws in the composite: [`paints`], with the
/// paint a separation plate cleared ([`source_paint`]), so arrowheads keep their contours on
/// every plate.
fn draws_in_composite(item: &AppearanceItem, s: &StrokeLayer) -> bool {
    item.visible() && !source_paint(s).is_none() && item.opacity() > 0.0 && s.width > 0.0
}

/// Whether stroke `s` draws differently on a contour that starts elsewhere or runs the other way:
/// it is dashed, or has a width profile, a brush, a gradient laid on its path, an arrowhead, pen
/// data or an effect.
pub fn depends_on_start(s: &StrokeLayer) -> bool {
    s.dash.as_ref().is_some_and(Dash::is_dashed)
        || s.profile.is_some()
        || s.brush.is_some()
        || lays_gradient_on_path(s)
        || s.start_arrow.is_some()
        || s.end_arrow.is_some()
        || s.pressure.is_some()
        || s.tilt.is_some()
        || s.bearing.is_some()
        || s.rotation.is_some()
        || s.wheel.is_some()
        || !s.effects.is_empty()
}

/// Whether stroke `s` lays its gradient along or across its path ([`StrokeLayer::path_gradient`]),
/// with the paint a separation plate cleared ([`source_paint`]).
fn lays_gradient_on_path(s: &StrokeLayer) -> bool {
    matches!(source_paint(s), Paint::Gradient(g)
        if s.gradient_mode != StrokeGradientMode::Within && !matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour))
}

/// The key that supplies a step's arrowhead, with that key's stroke's `end_arrow_subpath`.
type HeadSource = (Side, Option<usize>);

/// The keys that supply a step's strokes and their arrowheads.
#[derive(Default)]
struct StrokeSources {
    /// The key that supplies the drawn strokes that depend on where their contours start
    /// ([`depends_on_start`]): the nearer one, if it supplies any.
    stroke: Option<Side>,
    /// The start and the end head that place the step's contours, which all its strokes share.
    start: Option<HeadSource>,
    end: Option<HeadSource>,
    /// The end head of each stroke that has one, drawn or not, with the stroke's index in the stack.
    ends: Vec<(usize, HeadSource)>,
}

/// Find the key that supplies the drawn strokes and each drawn arrowhead end. When both keys supply
/// the same end, use the key nearer in the color transition (`tc`) because all strokes share one
/// contour order.
fn stroke_sources(a: &Appearance, b: &Appearance, out: &Appearance, tc: f64) -> StrokeSources {
    let near = if tc < 0.5 { Side::A } else { Side::B };
    let mut heads = StrokeSources::default();
    // `both`: the strokes of the two keys that this one lies between, if it copies neither.
    let mut add = |i: usize, item: &AppearanceItem, stroke: &StrokeLayer, side, both: Option<(&StrokeLayer, &StrokeLayer)>| {
        let source = (side, stroke.end_arrow_subpath);
        let drawn = draws_in_composite(item, stroke);
        if drawn && depends_on_start(stroke) {
            // Dashes that open out of a solid stroke, or fade in from one that does not draw, are
            // the other key's.
            let supplies = |s: &StrokeLayer| depends_on_start(s) && s.visible && s.opacity > 0.0 && s.width > 0.0;
            let side = match both.map(|(x, y)| (supplies(x), supplies(y))) {
                Some((true, false)) => Side::A,
                Some((false, true)) => Side::B,
                _ => side,
            };
            if heads.stroke.is_none() || side == near {
                heads.stroke = Some(side);
            }
        }
        if drawn && stroke.start_arrow.is_some() && (heads.start.is_none() || side == near) {
            heads.start = Some(source);
        }
        if stroke.end_arrow.is_some() {
            if drawn && (heads.end.is_none() || side == near) {
                heads.end = Some(source);
            }
            heads.ends.push((i, source));
        }
    };
    if appearance_stacks_match(a, b) {
        for (i, ((item, x), y)) in out.items.iter().zip(&a.items).zip(&b.items).enumerate() {
            if let (AppearanceItem::Stroke(stroke), AppearanceItem::Stroke(x), AppearanceItem::Stroke(y)) = (item, x, y) {
                let side = painted_against_none(source_paint(x), source_paint(y), tc);
                add(i, item, stroke, if side == Some(Side::B) { Side::B } else { near }, side.is_none().then_some((x, y)));
            }
        }
    } else {
        let side = painted_against_none(&top_stroke_source(a), &top_stroke_source(b), tc);
        let top = out.items.iter().rposition(|item| !item.is_fill());
        for (i, item) in out.items.iter().enumerate() {
            if let AppearanceItem::Stroke(stroke) = item {
                let both = a.stroke().zip(b.stroke()).filter(|_| Some(i) == top && side.is_none());
                add(i, item, stroke, if Some(i) == top && side == Some(Side::B) { Side::B } else { near }, both);
            }
        }
    }
    heads
}

/// Interpolate appearance stacks: item by item when their structure matches, else the top fill
/// and stroke only (on the structure of the nearer key). A fill with a color or gradient against
/// no fill is kept as it is. A front key's painted stroke against no stroke paint is kept with its
/// weight growing from 0, and a back key's painted stroke against no paint is not drawn.
pub fn lerp_appearance(a: &Appearance, b: &Appearance, t: f64) -> Appearance {
    lerp_appearance_with_closure(a, b, t, (StrokeClosure::Closed, StrokeClosure::Closed))
}

fn clear_profile_start(ap: &mut Appearance) {
    for it in &mut ap.items {
        if let AppearanceItem::Stroke(s) = it {
            s.profile_start = 0.0;
        }
    }
}

/// Forget the contours that `ap`'s strokes name for their end arrowheads: they count another
/// path's contours.
fn clear_end_arrow_subpath(ap: &mut Appearance) {
    for it in &mut ap.items {
        if let AppearanceItem::Stroke(s) = it {
            s.end_arrow_subpath = None;
        }
    }
}

/// Interpolate a cyclic `[0, 1)` profile start along the shorter arc (`d in (-0.5, 0.5]`).
fn lerp_profile_start(a: f64, b: f64, t: f64) -> f64 {
    let mut d = (b - a).rem_euclid(1.0);
    if d > 0.5 {
        d -= 1.0;
    }
    crate::normalize_profile_start(a + d * t)
}

fn lerp_appearance_with_closure(a: &Appearance, b: &Appearance, t: f64, closure: (StrokeClosure, StrokeClosure)) -> Appearance {
    let mut out = lerp_appearance_prepared(a, b, t, closure, &[], None, None);
    keep_contents_sides(&mut out, a, b, t);
    out
}

/// [`lerp_appearance`] with the keys' prepared `profiles` and the `boxes` their gradients move
/// between, before [`keep_contents_sides`] moves any row: matching stacks keep their row order.
fn lerp_appearance_prepared(
    a: &Appearance,
    b: &Appearance,
    t: f64,
    closure: (StrokeClosure, StrokeClosure),
    profiles: &[Option<PreparedProfile>],
    boxes: Option<&StepBoxes>,
    fractions: Option<FractionMap<'_>>,
) -> Appearance {
    let tf = t as f32;
    let near = if t < 0.5 { Side::A } else { Side::B };
    let mut out = if t < 0.5 { a.clone() } else { b.clone() };
    // An open key's strokes ignore their `profile_start`; a copy of them must not carry that
    // dormant offset onto steps whose contours close.
    if (if t < 0.5 { closure.0 } else { closure.1 }) == StrokeClosure::Open {
        clear_profile_start(&mut out);
    }
    if appearance_stacks_match(a, b) {
        for (idx, ((it, x), y)) in out.items.iter_mut().zip(&a.items).zip(&b.items).enumerate() {
            let prep = profiles.get(idx).and_then(|p| p.as_ref());
            match (it, x, y) {
                (AppearanceItem::Fill(o), AppearanceItem::Fill(x), AppearanceItem::Fill(y)) => {
                    match painted_against_none(fill_source(x), fill_source(y), t) {
                        Some(side) => {
                            *o = (if side == Side::A { x } else { y }).clone();
                            move_paint(&mut o.paint, boxes, side);
                            if let Some(source) = o.plate_source.as_deref_mut() {
                                move_paint(source, boxes, side);
                            }
                        }
                        None => {
                            o.paint = lerp_paint_on(&x.paint, &y.paint, tf, boxes);
                            o.opacity = lerp_f32(x.opacity, y.opacity, tf);
                            if let Some(source) = o.plate_source.as_deref_mut() {
                                move_paint(source, boxes, near);
                            }
                        }
                    }
                }
                (AppearanceItem::Stroke(o), AppearanceItem::Stroke(x), AppearanceItem::Stroke(y)) => {
                    match painted_against_none(source_paint(x), source_paint(y), t) {
                        Some(Side::B) => {
                            grow_stroke(o, y, t, closure.1, boxes);
                            fit_copied_pen_samples(o, fractions);
                        }
                        Some(Side::A) => {
                            hide_stroke(o);
                            fit_copied_pen_samples(o, fractions);
                        }
                        None => {
                            o.width = lerp_f64(x.width, y.width, t);
                            lerp_stroke(o, x, y, t, closure, (prep, fractions), boxes);
                        }
                    }
                }
                _ => {}
            }
        }
        return out;
    }
    // Refit all the nearer key's rows, including the top fill's source if it is kept.
    if let Some(boxes) = boxes {
        out.refit_gradients(boxes.key(near), boxes.step);
    }
    let (fa, fb) = (a.fill_paint(), b.fill_paint());
    match painted_against_none(&top_fill_source(a), &top_fill_source(b), t) {
        Some(side) => {
            let painted = if side == Side::A { a } else { b };
            if let Some(mut src) = painted.fill().cloned() {
                move_paint(&mut src.paint, boxes, side);
                if let Some(source) = src.plate_source.as_deref_mut() {
                    move_paint(source, boxes, side);
                }
                match out.fill_mut() {
                    Some(f) => *f = src,
                    None => {
                        let source_index = painted.items.iter().rposition(|item| matches!(item, AppearanceItem::Fill(_)));
                        let k = out.contents_at();
                        // The fill goes under the strokes of its side.
                        if source_index.is_some_and(|i| i < painted.contents_at()) {
                            out.items.insert(0, AppearanceItem::Fill(src));
                            out.set_contents_at(k + 1);
                        } else {
                            out.items.insert(k, AppearanceItem::Fill(src));
                        }
                    }
                }
            }
        }
        None if !(fa.is_none() && fb.is_none()) => {
            out.set_fill(lerp_paint_on(&fa, &fb, tf, boxes));
            // The top fills' opacities change as in stacks that match.
            if let (Some(f), Some(x), Some(y)) = (out.fill_mut(), a.fill(), b.fill()) {
                f.opacity = lerp_f32(x.opacity, y.opacity, tf);
            }
        }
        None => {}
    }
    let profile = profiles.first().and_then(|p| p.as_ref());
    let top_interpolated = lerp_unmatched_stroke(&mut out, (a, b), t, closure, profile, boxes, fractions);
    if fractions.is_some() {
        let strokes = out.items.iter_mut().rev().filter_map(|item| match item {
            AppearanceItem::Stroke(s) => Some(s),
            _ => None,
        });
        for s in strokes.skip(usize::from(top_interpolated)) {
            fit_copied_pen_samples(s, fractions);
        }
    }
    out
}

/// Blend the top strokes of unmatched stacks. Return whether the top row's pen samples were interpolated.
fn lerp_unmatched_stroke(
    out: &mut Appearance,
    (a, b): (&Appearance, &Appearance),
    t: f64,
    closure: (StrokeClosure, StrokeClosure),
    profile: Option<&PreparedProfile>,
    boxes: Option<&StepBoxes>,
    fractions: Option<FractionMap<'_>>,
) -> bool {
    let tf = t as f32;
    let (sa, sb) = (a.stroke_paint(), b.stroke_paint());
    match painted_against_none(&top_stroke_source(a), &top_stroke_source(b), t) {
        Some(Side::B) => {
            if let Some(src) = b.stroke() {
                match out.stroke_mut() {
                    Some(s) => grow_stroke(s, src, t, closure.1, boxes),
                    None => {
                        let mut s = src.clone();
                        grow_stroke(&mut s, src, t, closure.1, boxes);
                        let source_index = b.items.iter().rposition(|item| matches!(item, AppearanceItem::Stroke(_)));
                        if source_index.is_some_and(|i| i < b.contents_at()) {
                            let k = out.contents_at();
                            out.items.insert(k, AppearanceItem::Stroke(s));
                            out.set_contents_at(k + 1);
                        } else {
                            out.items.push(AppearanceItem::Stroke(s));
                        }
                    }
                }
            }
            return false;
        }
        Some(Side::A) => {
            if let Some(s) = out.stroke_mut() {
                hide_stroke(s);
            }
            return false;
        }
        None => {}
    }
    if !(sa.is_none() && sb.is_none()) {
        let widths = (a.stroke_width(), b.stroke_width());
        let w = lerp_f64(widths.0, widths.1, t);
        if let (Some(s), Some(x), Some(y)) = (out.stroke_mut(), a.stroke(), b.stroke()) {
            s.width = w;
            lerp_stroke(s, x, y, t, closure, (profile, fractions), boxes);
            return true;
        } else {
            out.set_stroke(lerp_stroke_paint(&sa, &sb, tf, boxes, widths, w));
            if let Some(s) = out.stroke_mut() {
                s.width = w;
            }
        }
    }
    false
}

#[cfg(test)]
#[test]
fn blend_retains_interpolated_brush_plate_paint() {
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let make = |paint, source: Option<Paint>| {
        let mut style = StrokeLayer::new(paint, 1.0);
        style.brush = Some("Pen".into());
        style.plate_source = source.map(Box::new);
        Appearance { items: vec![AppearanceItem::Stroke(style)], ..Default::default() }
    };
    let a = make(Paint::solid(Color::BLACK), Some(cyan.clone()));
    let mut b = make(magenta.clone(), None);
    let source_at = |a: &Appearance, b: &Appearance| lerp_appearance(a, b, 0.25).stroke().unwrap().plate_source.as_deref().cloned();
    let expected = Some(lerp_paint(&cyan, &magenta, 0.25));
    assert_eq!(source_at(&a, &b), expected, "an unretained endpoint supplies its paint");
    b.stroke_mut().unwrap().plate_source = Some(Box::new(magenta.clone()));
    b.set_fill(Paint::solid(Color::BLACK));
    assert_eq!(source_at(&a, &b), expected, "the top stroke blends even when the stacks differ");
    let ordinary = make(magenta, None);
    assert!(source_at(&ordinary, &ordinary).is_none());
    // Against a key with no stroke, a front key's stroke is copied with its plate source, and a
    // back key's stroke is not drawn.
    let unpaired = Appearance::default();
    assert_eq!(source_at(&unpaired, &a).as_ref(), Some(&cyan));
    let hidden = lerp_appearance(&a, &unpaired, 0.25);
    assert!(hidden.stroke_paint().is_none() && hidden.stroke().is_some_and(|s| s.plate_source.is_none()));
}

// =====================================================================================
// Transforms
// =====================================================================================

/// An affine split into translation, rotation, x scale, shear and y scale (`R · [sx sh; 0 sy]`).
fn decompose(m: Affine) -> [f64; 6] {
    let [a, b, c, d, e, f] = m.as_coeffs();
    let sx = a.hypot(b);
    let ang = if sx > 1e-12 { b.atan2(a) } else { 0.0 };
    let (s, co) = ang.sin_cos();
    [e, f, ang, sx, co * c + s * d, -s * c + co * d]
}

fn compose([e, f, ang, sx, sh, sy]: [f64; 6]) -> Affine {
    let (s, co) = ang.sin_cos();
    Affine::new([co * sx, s * sx, co * sh - s * sy, s * sh + co * sy, e, f])
}

/// Interpolate two transforms by their parts: the rotation takes the shorter way round.
pub fn lerp_affine(x: Affine, y: Affine, t: f64) -> Affine {
    let (p, mut q) = (decompose(x), decompose(y));
    let turn = q[2] - p[2];
    q[2] = p[2] + (turn + PI).rem_euclid(2.0 * PI) - PI;
    let mut out = [0.0; 6];
    for (o, (a, b)) in out.iter_mut().zip(p.iter().zip(&q)) {
        *o = lerp_f64(*a, *b, t);
    }
    compose(out)
}

// =====================================================================================
// Path interpolation
// =====================================================================================

/// How much two lengths or costs may differ, relative to the larger, and still count as equal in
/// [`grow_by`] and [`best_rotation`]. Measuring a curve's length, or the anchors of a scaled copy,
/// gives values that differ in their last digits, and those must not decide which segment or
/// start wins.
const NEAR_TIE: f64 = 1e-6;

/// Whether `x` is larger than `y` by more than [`NEAR_TIE`].
fn clearly_above(x: f64, y: f64) -> bool {
    x > y + NEAR_TIE * x.abs().max(y.abs())
}

/// The index of the first of `values` within [`NEAR_TIE`] of the least, or of the first equal to
/// the least when that is infinite. NaN values are skipped; `None` when no other value remains.
fn first_near_least(values: &[f64]) -> Option<usize> {
    let least = values.iter().copied().filter(|v| !v.is_nan()).min_by(f64::total_cmp)?;
    if !least.is_finite() {
        return values.iter().position(|&v| v == least);
    }
    values.iter().position(|&v| v.is_finite() && !clearly_above(v, least))
}

/// The accuracy [`grow_by`] measures segment `c`'s length to: a fixed fraction of its control
/// polygon's length, so a scaled copy measures in proportion. A segment too short or too long
/// for that to be a normal number is measured to 1e-4 pt.
fn arclen_accuracy(c: CubicBez) -> f64 {
    let acc = (c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3)) * 1e-8;
    if acc.is_normal() { acc } else { 1e-4 }
}

/// Segment `c`'s length, measured to [`arclen_accuracy`].
fn segment_length(c: CubicBez) -> f64 {
    c.arclen(arclen_accuracy(c))
}

/// [`grow_by`] with no parts given.
#[cfg(test)]
fn grow(sp: &mut SubPath, n: usize) {
    grow_by(sp, n, None);
}

/// Grow a subpath to `n` anchors (at most 20,000 more) by splitting its segments into parts of
/// equal length, each new anchor going to the segment whose parts are longest, so they spread
/// evenly along it. Segments whose parts are equally long, within [`NEAR_TIE`], take new anchors
/// in order, the first one first, so a scaled copy grows the same way. When `given` lists one
/// count of at least 1 per segment and those counts add the anchors needed, each segment is split
/// into that many parts instead. Returns the parts each segment was split into, or nothing when no
/// segment was split.
fn grow_by(sp: &mut SubPath, n: usize, given: Option<&[u32]>) -> Vec<u32> {
    let n = n.min(sp.anchors.len() + 20_000);
    if sp.anchors.len() >= n {
        return vec![];
    }
    let Some(last) = sp.anchors.last().copied() else { return vec![] };
    if sp.segment_count() == 0 {
        while sp.anchors.len() < n {
            sp.anchors.push(Anchor::corner(last.p));
        }
        return vec![];
    }
    // A segment whose length overflows counts as length 0: it takes new anchors only when every
    // segment does, and then it is cut at equal parameter steps without measuring it again.
    let lens: Vec<f64> = (0..sp.segment_count())
        .map(|i| {
            let length = segment_length(sp.segment(i));
            if length.is_finite() { length } else { 0.0 }
        })
        .collect();
    let added = n - sp.anchors.len();
    let fits = |given: &[u32]| {
        given.len() == lens.len()
            && given.iter().all(|&k| k >= 1)
            && given.iter().map(|&k| k as usize - 1).fold(0usize, usize::saturating_add) == added
    };
    let parts: Vec<usize> = match given.filter(|g| fits(g)) {
        Some(given) => given.iter().map(|&k| k as usize).collect(),
        None => {
            let mut parts = vec![1usize; lens.len()];
            // Each segment's part length, negated so the longest is the least.
            let mut longest = Vec::with_capacity(lens.len());
            for _ in 0..added {
                longest.clear();
                longest.extend(lens.iter().zip(&parts).map(|(l, &k)| -(l / k as f64)));
                let seg = first_near_least(&longest).unwrap_or(0);
                if let Some(k) = parts.get_mut(seg) {
                    *k += 1;
                }
            }
            parts
        }
    };
    // Split from the last segment back, so the segments before keep their indices. Each split
    // cuts the first of `left` equal lengths off what remains of the segment.
    for (seg, &k) in parts.iter().enumerate().rev() {
        for left in (2..=k).rev() {
            let at = seg + k - left;
            let mut t = 1.0 / left as f64;
            if lens[seg] > 0.0 {
                let c = sp.segment(at);
                let acc = arclen_accuracy(c);
                let cut = c.inv_arclen(c.arclen(acc) / left as f64, acc);
                if cut.is_finite() && cut > 0.0 && cut < 1.0 {
                    t = cut;
                }
            }
            sp.insert_anchor(at, t);
        }
    }
    parts.into_iter().map(|k| u32::try_from(k).unwrap_or(u32::MAX)).collect()
}

/// Run open subpath `open` from its end nearer the start of `closed`, each measured within its
/// own box scaled to unit size (as [`best_rotation`] compares them). When both ends are equally
/// near, it runs from the end with the smaller x (then the smaller y). `o` turns with it.
fn face_start(open: &mut SubPath, o: &mut Orient, closed: &SubPath) {
    let (q, c) = (normalised(open), normalised(closed));
    if let (Some(&first), Some(&last), Some(&start)) = (q.first(), q.last(), c.first()) {
        let (to_last, to_first) = ((last - start).hypot2(), (first - start).hypot2());
        let flip = if (to_last - to_first).abs() <= 1e-9 { (last.x, last.y) < (first.x, first.y) } else { to_last < to_first };
        if flip {
            open.reverse();
            o.reverse();
        }
    }
}

/// Pad a subpath to `n` anchors with anchors on its last one, joined to it by segments of no
/// length, so that its shape stays as it is (the last anchor's out handle moves to the last pad).
fn pad(sp: &mut SubPath, n: usize) {
    let len = sp.anchors.len();
    let Some(last) = sp.anchors.last_mut().filter(|_| len < n) else { return };
    let h_out = std::mem::replace(&mut last.h_out, last.p);
    let fill = Anchor::corner(last.p);
    sp.anchors.extend(std::iter::repeat_n(fill, n - len));
    if let Some(l) = sp.anchors.last_mut() {
        l.h_out = h_out;
    }
}

/// Turn an open subpath into a closed one that runs along it and back again, so that it pairs
/// with a closed subpath: every step between them stays closed and can start where they match.
fn out_and_back(sp: &mut SubPath) {
    let n = sp.anchors.len();
    if sp.closed || n < 2 {
        return;
    }
    let back: Vec<Anchor> = sp.anchors.get_range(1..n - 1).unwrap_or_default().iter().rev().map(|a| a.reversed()).collect();
    if let Some(l) = sp.anchors.last_mut() {
        l.h_out = l.h_in;
    }
    if let Some(f) = sp.anchors.first_mut() {
        f.h_in = f.h_out;
    }
    sp.anchors.extend(back);
    sp.closed = true;
}

/// Where `sp` sits when everything it draws is one point (a one-click path), or `None` when it
/// draws more. A one-anchor path has no segments, open or closed, so none of its handles count; an
/// open path's first incoming and last outgoing handles draw nothing and are not counted either. A
/// path with no anchors is a point at the origin.
fn point_of(sp: &SubPath) -> Option<Point> {
    let Some(f) = sp.anchors.first() else {
        return Some(Point::ZERO);
    };
    if sp.segment_count() == 0 {
        return Some(f.p);
    }
    let last = sp.anchors.len() - 1;
    let drawn = |i: usize, a: &Anchor| a.p == f.p && (a.h_in == f.p || (!sp.closed && i == 0)) && (a.h_out == f.p || (!sp.closed && i == last));
    sp.anchors.iter().enumerate().all(|(i, a)| drawn(i, a)).then_some(f.p)
}

/// Put every anchor of `sp`, handles included, at `p`.
fn collapse_to(sp: &mut SubPath, p: Point) {
    for a in &mut sp.anchors {
        (a.p, a.h_in, a.h_out) = (p, p, p);
    }
}

fn lerp_anchor(x: &Anchor, y: &Anchor, t: f64) -> Anchor {
    Anchor { p: x.p.lerp(y.p, t), h_in: x.h_in.lerp(y.h_in, t), h_out: x.h_out.lerp(y.h_out, t), kind: if t < 0.5 { x.kind } else { y.kind } }
}

/// Start `sp` at anchor `i`: a closed subpath turns round to it, an open one clicked at its last
/// anchor runs the other way (a click on any other anchor of an open path is ignored).
fn start_at(sp: &mut SubPath, i: usize) {
    let n = sp.anchors.len();
    if i >= n {
        return;
    }
    if sp.closed {
        sp.anchors.rotate_left(i);
    } else if i + 1 == n && n > 1 {
        sp.reverse();
    }
}

/// Reverse a closed subpath keeping its start anchor first.
fn reverse_closed(sp: &mut SubPath) {
    sp.reverse();
    sp.anchors.rotate_right(1);
}

fn picked_open_end(path: &PathData, at: Option<(usize, usize)>) -> Option<bool> {
    let (subpath, anchor) = at?;
    let sp = path.subpaths.get(subpath)?;
    let last = sp.anchors.len().checked_sub(1)?;
    (!sp.closed && last > 0 && (anchor == 0 || anchor == last) && point_of(sp).is_none()).then_some(anchor == last)
}

/// Choose one direction for each entirely open key, so its contours keep their relative winding
/// and one oriented stroke still fits them all. A picked end sets that key's direction.
fn open_key_turns(a: &PathData, b: &PathData, la: Option<(usize, usize)>, lb: Option<(usize, usize)>) -> Option<(bool, bool)> {
    if a.subpaths.iter().chain(&b.subpaths).any(|sp| sp.closed) {
        return None;
    }
    let (pa, pb) = (picked_open_end(a, la), picked_open_end(b, lb));
    let (mut ta, mut tb) = (pa.unwrap_or(false), pb.unwrap_or(false));
    if pa.is_none() || pb.is_none() {
        // For endpoint pairs the dot product compares the summed squared distances. It also
        // distinguishes separated collinear paths whose ordinary distance sums tie.
        let chord = |sp: &SubPath| match (sp.anchors.first(), sp.anchors.last()) {
            (Some(start), Some(end)) => end.p - start.p,
            _ => Vec2::ZERO,
        };
        let dot: f64 = a.subpaths.iter().zip(&b.subpaths).map(|(a, b)| chord(a).dot(chord(b))).sum();
        let aligned_dot = if ta == tb { dot } else { -dot };
        if aligned_dot < 0.0 {
            if pb.is_some() {
                ta = !ta;
            } else {
                tb = !tb;
            }
        }
    }
    Some((ta, tb))
}

/// How a key's subpaths were turned for its blend, so that its stroke's profiles, pen
/// recordings and arrowheads turn with it: position `u` along the turned subpath is position
/// `start + u` (`start - u` when `reversed`) along the key's own, wrapping round a closed one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Orient {
    start: f64,
    reversed: bool,
    closed: bool,
    /// An open subpath turned (as above) and then run along itself and back ([`out_and_back`]):
    /// where that closed path now starts, as a fraction of its length.
    fold: Option<f64>,
}

impl Orient {
    fn of(sp: &SubPath) -> Self {
        Self { closed: sp.closed, ..Self::default() }
    }

    /// The subpath now starts at the fraction `f` of its length.
    fn rotate(&mut self, f: f64) {
        match &mut self.fold {
            Some(s) => *s = (*s + f).rem_euclid(1.0),
            None => self.start += if self.reversed { -f } else { f },
        }
    }

    /// The subpath now runs the other way.
    fn reverse(&mut self) {
        self.start += if self.reversed { -1.0 } else { 1.0 };
        self.reversed = !self.reversed;
    }

    /// As [`start_at`] turns `sp` (call it before).
    fn start_at(&mut self, sp: &SubPath, i: usize) {
        let n = sp.anchors.len();
        if i >= n {
            return;
        }
        if sp.closed {
            self.rotate(arc_fraction(sp, i));
        } else if i + 1 == n && n > 1 {
            self.reverse();
        }
    }

    /// Where a closed subpath now starts, as a fraction of its length; 0 for an open one.
    fn seam(&self) -> f64 {
        let s = if self.closed { self.start.rem_euclid(1.0) } else { 0.0 };
        if s > 1e-12 && s < 1.0 - 1e-12 { s } else { 0.0 }
    }

    fn is_identity(&self) -> bool {
        !self.reversed && self.seam() == 0.0 && self.fold.is_none()
    }

    /// Whether two subpaths share direction, seam, and fold state, ignoring closure.
    fn same_direction(&self, o: &Self) -> bool {
        let fold = match (self.fold, o.fold) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-9,
            (a, b) => a.is_none() && b.is_none(),
        };
        self.reversed == o.reversed && (self.seam() - o.seam()).abs() < 1e-9 && fold
    }
}

/// How far along `sp` its anchor `i` sits, as a fraction of its length.
fn arc_fraction(sp: &SubPath, i: usize) -> f64 {
    let pos = sp.anchor_arc_positions();
    match (pos.get(i), pos.last()) {
        (Some(&at), Some(&total)) if total.is_finite() && total > 1e-12 => (at / total).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// How far along `sp` each of its anchors sits, as fractions of its length, and the end of its
/// closing segment (1) when it is closed. None when it has no length.
fn anchor_fractions(sp: &SubPath) -> Option<Vec<f64>> {
    let mut at = sp.anchor_arc_positions();
    let total = at.last().copied().filter(|total| total.is_finite() && *total > 1e-12)?;
    at.iter_mut().for_each(|p| *p /= total);
    Some(at)
}

/// Whether stroke `s` has a width profile or a pen recording, whose samples are placed by length.
fn has_placed_samples(s: &StrokeLayer) -> bool {
    s.profile.is_some() || s.pressure.is_some() || s.tilt.is_some() || s.wheel.is_some() || s.bearing.is_some() || s.rotation.is_some()
}

/// The source and destination anchor fractions of a sample's contour.
type FractionMap<'a> = (&'a [f64], &'a [f64]);

fn fit_fraction(p: f64, fractions: Option<FractionMap<'_>>) -> f64 {
    fractions.map_or(p, |(from, to)| moved_fraction(p, from, to))
}

/// Move the width points between corresponding anchors and preserve a smooth seam.
fn move_width_samples(s: &mut StrokeLayer, move_fraction: impl Fn(f64) -> f64) {
    if let Some(p) = &mut s.profile {
        move_profile_samples(p.smooth_seam(), p, move_fraction);
    }
}

fn move_profile_samples(smooth: bool, p: &mut WidthProfile, move_fraction: impl Fn(f64) -> f64) {
    p.points.iter_mut().for_each(|q| q.0 = move_fraction(q.0));
    if smooth {
        WidthProfile::snap_seam(&mut p.points);
    }
}

// Half the pre-simplification thinning limit used by the profile constructors.
const MAX_PEN_SAMPLES_WITH_ANCHORS: usize = (16 * PressureProfile::MAX_POINTS) / 2;

/// Add readings at interior anchors while keeping the original samples in order. Add them only
/// if the original sample count plus the interior anchor count is at most half the limit at which
/// the profile constructors thin by index, so two recordings within that budget can merge.
fn pen_samples_at_anchors(points: &[(f64, f64)], anchors: &[f64], read: impl Fn(f64) -> f64) -> Option<Vec<(f64, f64)>> {
    let interior = anchors.iter().copied().filter(|&at| at > 0.0 && at < 1.0);
    let count = points.len().saturating_add(interior.clone().count());
    if points.is_empty() || count > MAX_PEN_SAMPLES_WITH_ANCHORS {
        return None;
    }
    let mut pending = points.iter().copied().peekable();
    let mut out = Vec::with_capacity(count);
    for at in interior {
        while let Some(point) = pending.next_if(|p| p.0 < at) {
            out.push(point);
        }
        let near = |p: &(f64, f64)| (p.0 - at).abs() <= 1e-9;
        if !out.last().is_some_and(near) && !pending.peek().is_some_and(near) {
            out.push((at, read(at)));
        }
    }
    out.extend(pending);
    Some(out)
}

/// A width curve in the key's coordinates before its knots move into the fold.
struct FoldWidthSource {
    profile: WidthProfile,
    start: f64,
}

impl FoldWidthSource {
    fn at(&self, path_at: f64) -> (f64, f64) {
        let at = if self.start == 0.0 { path_at } else { (path_at - self.start).rem_euclid(1.0) };
        self.profile.at(if self.start > 0.0 && at >= 1.0 - 1e-12 { 0.0 } else { at })
    }
}

/// Whether the curve through the `prepared` knots can differ from the key's `source` curve: knots
/// were added or moved, or the key's contour has its anchors at other fractions than the fold.
/// Differences within the `1e-12` of [`same_profile_positions`] do not count.
fn fold_changes_curve(prepared: Option<&WidthProfile>, source: Option<&FoldWidthSource>, (from, to): FractionMap<'_>) -> bool {
    let same_anchors = || from.len() == to.len() && from.iter().zip(to).all(|(p, q)| (p - q).abs() <= 1e-12);
    let unchanged = |prepared: &WidthProfile, source: &FoldWidthSource| {
        prepared.is_even() || (source.start == 0.0 && same_anchors() && same_profile_positions(prepared, &source.profile))
    };
    prepared.zip(source).is_some_and(|(prepared, source)| !unchanged(prepared, source))
}

/// Prepare a blended row from the moved knots, reading between each key's knots on its source curve.
/// Keys with knots at the same positions are read between them too where preparing the fold changed
/// either curve.
fn prepare_fold_profile(
    open: &StrokeLayer,
    closed: &StrokeLayer,
    sources: (Option<&FoldWidthSource>, Option<&FoldWidthSource>),
    closed_side: Side,
    (from, to): FractionMap<'_>,
) -> Option<PreparedProfile> {
    if (open.profile.is_none() && closed.profile.is_none()) || painted_against_none(source_paint(open), source_paint(closed), 0.5).is_some() {
        return None;
    }
    let (open, closed) = (open.profile.as_ref(), closed.profile.as_ref());
    let (a, b, open_side) = if closed_side == Side::B { (open, closed, Side::A) } else { (closed, open, Side::B) };
    let between = fold_changes_curve(open, sources.0, (to, to)) || fold_changes_curve(closed, sources.1, (from, to));
    let mut profile = PreparedProfile::sampled(a, b, None, between);
    read_fold_widths(&mut profile.samples, open, sources.0, open_side, (to, to));
    read_fold_widths(&mut profile.samples, closed, sources.1, closed_side, (to, from));
    Some(profile)
}

/// Read the widths of `side`'s key at every sample that is not at one of its `prepared` knots from
/// its `source` curve, whose contour has its anchors at the second fractions of the map.
fn read_fold_widths(
    samples: &mut [ProfileSample],
    prepared: Option<&WidthProfile>,
    source: Option<&FoldWidthSource>,
    side: Side,
    (from, to): FractionMap<'_>,
) {
    if let (Some(prepared), Some(source)) = (prepared, source) {
        for sample in samples {
            let p = sample.p;
            let i = prepared.points.partition_point(|q| q.0 < p - 1e-12);
            if prepared.points.get(i).is_some_and(|q| q.0 <= p + 1e-12) {
                continue;
            }
            let at = if off_seam_places(p) { map_fraction(undo_fraction_inset(p), from, to) } else { p };
            match side {
                Side::A => sample.a = source.at(at),
                Side::B => sample.b = source.at(at),
            }
        }
    }
}

/// Add missing anchor widths from the source curve, then move the knots and preserve a smooth seam.
fn prepare_fold_width(s: &mut StrokeLayer, (from, to): FractionMap<'_>, closed: bool) -> Option<FoldWidthSource> {
    let start = if closed { s.profile_start_norm() } else { 0.0 };
    s.profile_start = 0.0;
    let source = FoldWidthSource { profile: s.profile.take()?, start };
    let mut profile = source.profile.shifted_by(start);
    let smooth = profile.smooth_seam();
    let anchors = from.iter().copied().filter(|&at| at > 0.0 && at < 1.0);
    if profile.points.len().saturating_add(anchors.clone().count()) <= MAX_BLEND_PROFILE_POINTS {
        for at in anchors.filter(|&at| off_seam_places(at)) {
            let i = profile.points.partition_point(|q| q.0 < at - 1e-9);
            if !profile.points.get(i).is_some_and(|q| q.0 <= at + 1e-9) {
                let (left, right) = source.at(at);
                profile.points.insert(i, (at, left, right));
            }
        }
    }
    move_profile_samples(smooth, &mut profile, |at| prepare_fraction(at, from, to));
    s.profile = Some(profile);
    Some(source)
}

/// Move width knots and pen recordings into folded coordinates with their anchor readings.
/// Retain the key's source curves by appearance row.
fn prepare_fold_samples(appearance: &mut Appearance, from: &[f64], to: &[f64], closed: bool) -> Vec<Option<FoldWidthSource>> {
    let prepare = |p| prepare_fraction(p, from, to);
    appearance
        .items
        .iter_mut()
        .map(|item| {
            let AppearanceItem::Stroke(s) = item else { return None };
            let source = prepare_fold_width(s, (from, to), closed);
            for p in [&mut s.pressure, &mut s.tilt, &mut s.wheel].into_iter().flatten() {
                if let Some(points) = pen_samples_at_anchors(&p.points, from, |f| p.at(f)) {
                    p.points = points;
                }
                p.points.iter_mut().for_each(|q| q.0 = prepare(q.0));
            }
            for p in [&mut s.bearing, &mut s.rotation].into_iter().flatten() {
                if let Some(points) = pen_samples_at_anchors(&p.points, from, |f| p.unwrapped_at(f)) {
                    p.points = points;
                }
                p.points.iter_mut().for_each(|q| q.0 = prepare(q.0));
            }
            source
        })
        .collect()
}

/// Move copied pen recordings to the step, then simplify them in step coordinates.
fn fit_copied_pen_samples(s: &mut StrokeLayer, fractions: Option<FractionMap<'_>>) {
    let Some((from, to)) = fractions else { return };
    let move_at = |p| moved_fraction(p, from, to);
    for p in [&mut s.pressure, &mut s.tilt, &mut s.wheel] {
        if let Some(recording) = p.take() {
            *p = PressureProfile::from_samples(recording.points.into_iter().map(|(at, value)| (move_at(at), value)));
        }
    }
    for p in [&mut s.bearing, &mut s.rotation] {
        if let Some(recording) = p.take() {
            *p = AngleProfile::from_unwrapped_samples(recording.points.into_iter().map(|(at, value)| (move_at(at), value)));
        }
    }
}

/// Keep an interior fraction outside the seam's tolerance.
fn inset_fraction(p: f64) -> f64 {
    if p < 2e-6 {
        1e-6 + p / 2.0
    } else if p > 1.0 - 2e-6 {
        1.0 - (1e-6 + (1.0 - p) / 2.0)
    } else {
        p
    }
}

/// Recover the raw interior fraction before looking up its source segment.
fn undo_fraction_inset(p: f64) -> f64 {
    if p < 2e-6 {
        2.0 * (p - 1e-6)
    } else if p > 1.0 - 2e-6 {
        1.0 - 2.0 * ((1.0 - p) - 1e-6)
    } else {
        p
    }
}

/// Map a key's raw fraction into the folded contour and inset interior positions. Points
/// sharing the start or end stay there, preserving the profile's seam pair ([`WidthProfile::seam`]).
fn prepare_fraction(p: f64, from: &[f64], to: &[f64]) -> f64 {
    if off_seam_places(p) { inset_fraction(map_fraction(p, from, to)) } else { p }
}

/// Recover the source fraction, map it into the step and inset the result.
fn moved_fraction(p: f64, from: &[f64], to: &[f64]) -> f64 {
    if off_seam_places(p) { inset_fraction(map_fraction(undo_fraction_inset(p), from, to)) } else { p }
}

/// Map a raw fraction between corresponding anchors. If the nearest anchor is within 1e-9 and
/// belongs to a coincident run, use the middle anchor of that run. Ties favor the lower fraction.
fn map_fraction(at: f64, from: &[f64], to: &[f64]) -> f64 {
    if std::ptr::eq(from, to) {
        return at;
    }
    let i = from.partition_point(|f| *f <= at);
    let span = |at: &[f64]| Some((*at.get(i.checked_sub(1)?)?, *at.get(i)?));
    let (Some((a, b)), Some((c, d))) = (span(from), span(to)) else { return at };
    let nearest = if at - a <= b - at { a } else { b };
    let middle = if (at - nearest).abs() <= 1e-9 {
        let lo = from.partition_point(|f| *f < nearest);
        let hi = from.partition_point(|f| *f <= nearest);
        (hi > lo + 1).then(|| (lo + hi - 1) / 2)
    } else {
        None
    };
    if let Some(middle) = middle {
        to.get(middle).copied().unwrap_or(at)
    } else if (a, b) == (c, d) {
        at
    } else {
        // The segment contains `at` in [a, b), so its length is positive.
        (c + (d - c) * ((at - a) / (b - a))).min(d)
    }
}

/// How long the miter at each anchor of `sp` is against the stroke's width: 1 where the path runs
/// straight on, more at a sharper corner. None at the ends of an open subpath and where the path
/// turns right back. Segments of no length are passed over, as a stroke's joins pass over them, so
/// the anchors at their ends share one corner.
fn miter_ratios(sp: &SubPath) -> Vec<Option<f64>> {
    let n = sp.anchors.len();
    let toward = |at: Point, points: [Point; 3]| points.into_iter().map(|q| q - at).find(|v| v.hypot() > 1e-9);
    // The way back along the segment before each anchor and on along the one after it.
    let (mut back, mut ahead) = (vec![None; n], vec![None; n]);
    let segments = if sp.closed { n } else { n.saturating_sub(1) };
    for (i, from) in sp.anchors.iter().enumerate().take(segments) {
        let next = (i + 1) % n;
        let to = &sp.anchors[next];
        ahead[i] = toward(from.p, [from.h_out, to.h_in, to.p]);
        back[next] = toward(to.p, [to.h_in, from.h_out, from.p]);
    }
    // Twice round, so that a closed subpath carries them across its start.
    let (mut last_back, mut last_ahead) = (None, None);
    for k in 0..2 * n {
        let (i, j) = (k % n, n - 1 - k % n);
        if !sp.closed && k % n == 0 {
            (last_back, last_ahead) = (None, None);
        }
        last_back = back[i].or(last_back);
        last_ahead = ahead[j].or(last_ahead);
        (back[i], ahead[j]) = (last_back, last_ahead);
    }
    let ratio = |(back, ahead): (Option<Vec2>, Option<Vec2>)| {
        let (back, ahead) = (back?, ahead?);
        // The sine of half the angle between the two sides.
        let sine = ((1.0 - back.dot(ahead) / (back.hypot() * ahead.hypot())) / 2.0).max(0.0).sqrt();
        (sine > 1e-9).then_some(1.0 / sine)
    };
    back.into_iter().zip(ahead).map(ratio).collect()
}

/// Samples (position, value) along a key's subpath, read along the subpath turned as `o` says.
/// A closed subpath starting elsewhere starts the samples there too: the ones before it move
/// past the seam (`wrap` applied), which keeps any step the seam makes, and a value between
/// samples is read with `at`. A reversed subpath then reads them backwards (`flip` applied).
fn reoriented<V: Copy>(points: &[(f64, V)], o: Orient, at: impl Fn(f64) -> V, wrap: impl Fn(V) -> V, flip: impl Fn(V) -> V) -> Vec<(f64, V)> {
    let s = o.seam();
    let mut out = points.to_vec();
    if s > 0.0
        && let (Some(&(_, first)), Some(&(_, last))) = (points.first(), points.last())
    {
        let i = points.partition_point(|q| q.0 < s - 1e-12);
        let j = points.partition_point(|q| q.0 <= s + 1e-12).max(i);
        let (before, after) = match points.get(i..j) {
            Some([p, .., q]) => (p.1, q.1),
            Some([p]) => (p.1, p.1),
            _ => (at(s), at(s)),
        };
        out = Vec::with_capacity(points.len() + 4);
        out.push((0.0, after));
        out.extend(points.get(j..).unwrap_or_default().iter().map(|&(t, v)| (t - s, v)));
        out.push((1.0 - s, last));
        out.push((1.0 - s, wrap(first)));
        out.extend(points.get(..i).unwrap_or_default().iter().map(|&(t, v)| (t + 1.0 - s, wrap(v))));
        out.push((1.0, wrap(before)));
    }
    if o.reversed {
        out = out.into_iter().rev().map(|(t, v)| (1.0 - t, flip(v))).collect();
    }
    out
}

/// Gradient `g` laid along a closed subpath that now starts at fraction `s` of its length: the
/// part from `s` on runs first, then the part before it, stepping where the old start now falls.
/// The stops follow its colors as [`Gradient::span`] reads them, mixed linearly, and run once.
/// One of `g`'s own stops keeps its swatch link (each stop of a step its own), and a stop between
/// two of them the link [`link_at`] reads there.
fn gradient_from(g: &Gradient, s: f32) -> Gradient {
    // A hue gradient that reflects unrolls through its curve, whose stops have no links: the links
    // come from its own stops unrolled as a Classic gradient's, which keep them.
    let hue_reflect = g.is_spread() && g.spread == GradientSpread::Reflect && g.method.is_hue();
    let classic = hue_reflect.then(|| Gradient { method: GradientMethod::Classic, ..g.clone() });
    let g = g.unrolled();
    let mut own = classic.as_ref().map_or_else(|| g.stops.clone(), |c| c.unrolled().stops.clone());
    own.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    let mut stops = Vec::new();
    // The part from `s` to the end runs first, then the part up to `s`.
    for (from, to, at) in [(s, 1.0, 0.0), (0.0, s, 1.0 - s)] {
        // The first of `own` not yet matched: the parts' stops run in order, so the links are
        // found in one pass.
        let mut j = 0;
        for (k, st) in g.span(from, to).stops.into_iter().enumerate() {
            let p = from + (to - from) * st.offset;
            while own.get(j).is_some_and(|o| o.offset <= p - STEP) {
                j += 1;
            }
            let same = |i: usize| own.get(i).is_some_and(|o| o.color == st.color && o.opacity == st.opacity);
            let near = (j..own.len()).take_while(|&i| own.get(i).is_some_and(|o| o.offset < p + STEP));
            let mut hit = near.clone().find(|&i| same(i));
            // A part starting on a step starts with the color after it, so its first stop takes
            // the link of the step's last stop of that color.
            if k == 0
                && let Some(at) = hit.and_then(|i| own.get(i)).map(|o| o.offset)
            {
                hit = near.filter(|&i| own.get(i).is_some_and(|o| o.offset == at) && same(i)).last().or(hit);
            }
            let (swatch, tint, plates) = match hit.and_then(|i| own.get(i).map(|o| (i, o))) {
                Some((i, o)) => {
                    j = i + 1;
                    (o.swatch.clone(), o.tint, o.plates)
                }
                None => link_in(own.get(j.saturating_sub(1)..(j + 1).min(own.len())).unwrap_or_default(), p),
            };
            stops.push(GradientStop { offset: at + (to - from) * st.offset, swatch, tint, plates, ..st });
        }
    }
    Gradient { stops, method: GradientMethod::Classic, spread: GradientSpread::Pad, repeats: 1, ..g.into_owned() }
}

fn dash_phases_agree(values: &[f64], period: f64) -> bool {
    values.first().is_some_and(|&a| {
        values.iter().all(|&b| {
            let r = (b - a).rem_euclid(period);
            r.is_finite() && r.min(period - r) <= 1e-6
        })
    })
}

fn dash_period(d: &Dash) -> f64 {
    let entries = d.pattern.len() * if d.pattern.len() % 2 == 1 { 2 } else { 1 };
    d.pattern.iter().cycle().take(entries).sum()
}

fn exact_dashes_allow_turn(node: &Node, path: &PathData) -> bool {
    let mut lengths: Option<Vec<f64>> = None;
    node.appearance.items.iter().all(|item| {
        let AppearanceItem::Stroke(stroke) = item else { return true };
        let Some(dash) = stroke.dash.as_ref().filter(|d| d.is_dashed() && d.offset.is_finite() && !d.align_corners) else { return true };
        let period = dash_period(dash);
        if !period.is_finite() {
            return true;
        }
        let lengths = lengths.get_or_insert_with(|| path.subpaths.iter().map(|sp| PathData::new(vec![sp.clone()]).length()).collect());
        let offsets = dash_offsets(dash, Orient { start: 1.0, reversed: true, ..Orient::default() }, lengths);
        dash_phases_agree(lengths, period) && dash_phases_agree(&offsets, period)
    })
}

/// Whether every exact dash pattern of `node` can be read along its contours turned as `o` says.
fn dashes_turn(node: &Node, o: Orient) -> bool {
    let Some((path, ..)) = node_path(node) else { return true };
    let mut lengths: Option<Vec<f64>> = None;
    node.appearance.items.iter().all(|item| {
        let AppearanceItem::Stroke(stroke) = item else { return true };
        let Some(dash) = stroke.dash.as_ref().filter(|d| d.is_dashed() && d.offset.is_finite() && !d.align_corners) else { return true };
        let lengths = lengths.get_or_insert_with(|| path.subpaths.iter().map(|sp| PathData::new(vec![sp.clone()]).length()).collect());
        let period = dash_period(dash);
        !period.is_finite() || dash_phases_agree(&dash_offsets(dash, o, lengths), period)
    })
}

/// Whether `path`, drawn the other way, can keep `node`'s end arrowheads, which become start
/// arrowheads: those go on the first contour, so all of them must be on one contour now.
fn end_arrowheads_allow_turn(node: &Node, path: &PathData) -> bool {
    let lines = path.subpaths.iter().filter(|sp| crate::arrow::has_line(sp)).count();
    let mut ends = node.appearance.items.iter().filter_map(|item| match item {
        AppearanceItem::Stroke(stroke) if stroke.end_arrow.is_some() => Some(stroke.end_arrow_index(lines)),
        _ => None,
    });
    ends.next().is_none_or(|first| ends.all(|end| end == first))
}

/// Required dash offsets, using the same arithmetic for the guard and the stroke transform.
fn dash_offsets(d: &Dash, o: Orient, lens: &[f64]) -> Vec<f64> {
    // Where along the key's own subpath the turned one starts (a closed one wraps round). A
    // closed one reversed from its own start runs back from its end.
    let at = match (o.closed, o.seam()) {
        (true, s) if s == 0.0 && o.reversed => 1.0,
        (true, s) => s,
        (false, _) => o.start,
    };
    let first = d.pattern.first().copied().unwrap_or(0.0);
    let offset = |len: f64| if o.reversed { first - at * len - d.offset } else { d.offset + at * len };
    lens.iter().map(|&len| offset(len)).collect()
}

/// Dash pattern `d` read along subpaths of lengths `lens` turned as `o` says. Reversed, the
/// pattern runs backwards: from the start of a dash, that is the dash and then the other entries
/// in reverse order. Exact dashes also start where the turned subpaths now start. The pattern
/// restarts on every subpath at the one offset, so the offset moves only when every subpath needs
/// the same one (as subpaths whose lengths differ by whole periods do); dashes fitted to corners
/// ignore the offset, which stays as it is. A dash pattern starts once per subpath, so on a closed
/// subpath started elsewhere the dashes match the key's as far as its own start, and past it run
/// on without restarting there.
fn reorient_dash(d: &mut Dash, o: Orient, lens: &[f64]) {
    if !d.is_dashed() || !d.offset.is_finite() {
        return;
    }
    let mut pat = d.pattern.clone();
    // An odd pattern repeats twice per period (dash, gap, dash / gap, dash, gap).
    if pat.len() % 2 == 1 {
        pat.extend_from_within(..);
    }
    let period = dash_period(d);
    let offsets = dash_offsets(d, o, lens);
    let agree = dash_phases_agree(&offsets, period);
    if o.reversed {
        if let Some(rest) = pat.get_mut(1..) {
            rest.reverse();
        }
        d.pattern = pat;
    }
    if let Some(&off) = offsets.first().filter(|_| agree && !d.align_corners) {
        d.offset = off;
    }
}

/// Samples of width profile `p` reoriented along `o`. When `o.seam() > 0.0`, the span cut by
/// `seam` gets `CUT_SAMPLES` interior samples (independent of total knot count) so cutting a span
/// keeps its curve shape, while extra samples on remaining spans stay within a small total budget.
/// A profile with a smooth seam turns without samples and stays smooth ([`WidthProfile::shifted_by`]).
fn reorient_profile_points(p: &WidthProfile, o: Orient) -> WidthProfile {
    const CUT_SAMPLES: usize = 32;
    let seam = o.seam();
    if seam > 0.0 && p.smooth_seam() {
        let turned = p.shifted_by(1.0 - seam);
        return if o.reversed { reorient_profile_points(&turned, Orient { start: 0.0, ..o }) } else { turned };
    }
    let other_spans = if seam > 0.0 {
        p.points.windows(2).filter(|w| w[1].0 - w[0].0 > 1e-9 && !(w[0].0 < seam - 1e-12 && w[1].0 > seam + 1e-12)).count()
    } else {
        0
    };
    let other_budget = 256_usize.saturating_sub(p.points.len());
    let other_samples = 1 + other_budget.checked_div(other_spans).unwrap_or(0).min(7);
    let mut pts: Vec<(f64, (f64, f64))> = Vec::with_capacity(p.points.len() + if seam > 0.0 { CUT_SAMPLES + other_budget } else { 0 });
    for (idx, &(t, l, r)) in p.points.iter().enumerate() {
        pts.push((t, (l, r)));
        if seam > 0.0
            && let Some(&(next_t, _, _)) = p.points.get(idx + 1)
            && next_t - t > 1e-9
        {
            let is_cut = t < seam - 1e-12 && next_t > seam + 1e-12;
            let samples = if is_cut { CUT_SAMPLES } else { other_samples };
            for k in 1..samples {
                let f = t + (next_t - t) * k as f64 / samples as f64;
                pts.push((f, p.at(f)));
            }
        }
    }
    let out = reoriented(&pts, o, |f| p.at(f), |v| v, |(l, r)| (r, l));
    WidthProfile { points: out.into_iter().map(|(t, (l, r))| (t, l, r)).collect() }
}

/// A key's stroke read along its subpaths turned as `o` says (`lens`: their lengths): its width
/// profile (whose sides swap when reversed), pen pressure, tilt, bearing, rotation and wheel, its
/// dashes, a gradient along the path or across it (whose sides swap when reversed). Its arrowheads
/// stay as they are.
fn reorient_stroke(s: &mut StrokeLayer, o: Orient, lens: &[f64]) {
    if o.is_identity() {
        return;
    }
    if let Some(d) = &mut s.dash {
        reorient_dash(d, o, lens);
    }
    let along = s.gradient_mode == StrokeGradientMode::Along;
    if s.path_gradient().is_some()
        && let Paint::Gradient(g) = &mut s.paint
    {
        let start = along && o.seam() > 0.0;
        if start {
            g.gradient = gradient_from(&g.gradient, o.seam() as f32);
        }
        // Stops that reflect an even number of times read the same either way.
        let (spread, runs) = g.gradient.painted_spread();
        let reverse = o.reversed && !(spread == GradientSpread::Reflect && runs % 2 == 0);
        if reverse {
            g.gradient.reverse();
        }
        if start || reverse {
            // The turned gradient is no longer the swatch's.
            g.swatch = None;
        }
    }
    let same = |v: f64| v;
    let ps = if o.closed { s.profile_start_norm() } else { 0.0 };
    if let Some(p) = &mut s.profile {
        if o.closed && o.fold.is_none() && ps > 0.0 {
            let s_o = o.seam();
            let raw = if o.reversed { s_o - ps } else { ps - s_o }.rem_euclid(1.0);
            *p = reorient_profile_points(p, Orient { reversed: o.reversed, closed: true, ..Orient::default() });
            s.profile_start = if raw >= 1.0 - 1e-12 || raw <= 1e-12 { 0.0 } else { raw };
        } else {
            *p = reorient_profile_points(p, o);
            if ps > 0.0 {
                s.profile_start = 0.0;
            }
        }
    }
    for p in [&mut s.pressure, &mut s.tilt, &mut s.wheel].into_iter().flatten() {
        let out = reoriented(&p.points, o, |f| p.at(f), same, same);
        p.points = out;
    }
    for p in [&mut s.bearing, &mut s.rotation].into_iter().flatten() {
        // The samples moved past the seam carry the whole turns the recording makes along the
        // stroke, so the angle does not jump by them there.
        let turns = match (p.points.first(), p.points.last()) {
            (Some(a), Some(b)) if (b.1 - a.1).is_finite() => ((b.1 - a.1) / 360.0).round() * 360.0,
            _ => 0.0,
        };
        let out = reoriented(&p.points, o, |f| p.unwrapped_at(f), |v| v + turns, same);
        p.points = out;
    }
    if let Some(seam) = o.fold {
        if !o.closed {
            s.profile_start = 0.0;
        }
        fold_stroke(s);
        let doubled: Vec<f64> = lens.iter().map(|l| 2.0 * l).collect();
        reorient_stroke(s, Orient { start: seam, closed: true, ..Orient::default() }, &doubled);
    }
}

/// Samples along a subpath read along it and back again ([`out_and_back`]): the first half runs
/// them at half the spacing, the second half runs them backwards (`flip` applied). Samples at the
/// subpath's ends (read with `at` where there are none) keep the values held past the first and
/// last samples, and the step `flip` makes where the subpath turns back.
fn folded<V: Copy>(points: &[(f64, V)], at: impl Fn(f64) -> V, flip: impl Fn(V) -> V) -> Vec<(f64, V)> {
    if points.is_empty() {
        return Vec::new();
    }
    // An added end sample comes with a copy of the sample next to it, so the held value runs on its
    // own and does not change the curve through the samples.
    let mut pts = Vec::with_capacity(points.len() + 4);
    if let Some(&first) = points.first().filter(|p| p.0 > 0.0) {
        pts.extend([(0.0, at(0.0)), first]);
    }
    pts.extend_from_slice(points);
    if let Some(&last) = points.last().filter(|p| p.0 < 1.0) {
        pts.extend([last, (1.0, at(1.0))]);
    }
    let out = pts.iter().map(|&(t, v)| (t / 2.0, v));
    let back = pts.iter().rev().map(|&(t, v)| (1.0 - t / 2.0, flip(v)));
    out.chain(back).collect()
}

/// A stroke read along its open subpath and back again, as [`out_and_back`] runs the subpath:
/// its width profile (sides swapped on the way back), pen recordings and a gradient along the path
/// run out and back. Its dashes run on along the doubled length.
fn fold_stroke(s: &mut StrokeLayer) {
    if s.path_gradient().is_some()
        && s.gradient_mode == StrokeGradientMode::Along
        && let Paint::Gradient(g) = &mut s.paint
    {
        g.gradient = Gradient { spread: GradientSpread::Reflect, repeats: 2, ..g.gradient.unrolled().into_owned() };
        g.swatch = None;
    }
    if let Some(p) = &mut s.profile {
        let pts: Vec<(f64, (f64, f64))> = p.points.iter().map(|&(t, l, r)| (t, (l, r))).collect();
        p.points = folded(&pts, |f| p.at(f), |(l, r)| (r, l)).into_iter().map(|(t, (l, r))| (t, l, r)).collect();
    }
    for p in [&mut s.pressure, &mut s.tilt, &mut s.wheel].into_iter().flatten() {
        p.points = folded(&p.points, |f| p.at(f), |v| v);
    }
    for p in [&mut s.bearing, &mut s.rotation].into_iter().flatten() {
        p.points = folded(&p.points, |f| p.unwrapped_at(f), |v| v);
    }
}

fn reverse_closed_offset(s: &mut StrokeLayer, seam: f64, orig_start: f64) {
    if orig_start > 0.0 && s.profile.is_some() {
        let new_start = (seam - orig_start).rem_euclid(1.0);
        s.profile_start = if new_start >= 1.0 - 1e-12 || new_start <= 1e-12 { 0.0 } else { new_start };
    }
}

/// `n` with every stroke read along its subpaths turned as `o` says, and on a reversed open path
/// its arrowheads swapped.
fn reorient_strokes(n: &mut Node, o: Orient) {
    if o.is_identity() {
        return;
    }
    let (lens, has_closed) = node_path(n)
        .map(|(p, ..)| {
            let lens: Vec<f64> = p.subpaths.iter().map(|sp| PathData::new(vec![sp.clone()]).length()).collect();
            let has_closed = p.subpaths.iter().any(|sp| sp.closed);
            (lens, has_closed)
        })
        .unwrap_or_default();
    for it in n.appearance.items.iter_mut() {
        if let AppearanceItem::Stroke(s) = it {
            let ps = s.profile_start_norm();
            reorient_stroke(s, o, &lens);
            if !o.closed && has_closed && o.reversed && o.fold.is_none() {
                reverse_closed_offset(s, o.seam(), ps);
            }
            if o.reversed && !o.closed {
                std::mem::swap(&mut s.start_arrow, &mut s.end_arrow);
                s.arrow_scale = (s.arrow_scale.1, s.arrow_scale.0);
            }
        }
    }
}

/// Turn the strokes of path or compound path `n` for Reverse Path Direction, before its subpaths
/// flagged in `reversed` are reversed with [`SubPath::reverse`] (a closed one then starts at its
/// last anchor): each stroke's width profile (sides swapped), pen pressure, tilt, bearing,
/// rotation and wheel then run the new way, so the stroke draws as it did. A compound path's subpaths are
/// its members' subpaths in order. A stroke reads one profile along every subpath, so it turns
/// only when all of them turn alike. Arrowheads stay at the path's start and end.
pub fn reverse_stroke_records(n: &mut Node, reversed: &[bool]) {
    let subpaths: Vec<&SubPath> = match &n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().collect(),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).flat_map(|pd| &pd.subpaths).collect(),
        _ => return,
    };
    let turns: Vec<Orient> = subpaths
        .into_iter()
        .enumerate()
        .map(|(i, sp)| {
            let mut o = Orient::of(sp);
            if reversed.get(i).copied().unwrap_or(false) {
                if sp.closed {
                    o.start_at(sp, sp.anchors.len().saturating_sub(1));
                }
                o.reverse();
            }
            o
        })
        .collect();
    let Some(&o) = turns.first() else { return };
    if o.is_identity() || !turns[1..].iter().all(|t| t.same_direction(&o)) {
        return;
    }
    let all_closed = turns.iter().all(|t| t.closed);
    let orient = Orient { closed: all_closed, ..o };
    let lens: Vec<f64> =
        node_path(n).map(|(p, ..)| p.subpaths.iter().map(|sp| PathData::new(vec![sp.clone()]).length()).collect()).unwrap_or_default();
    for it in n.appearance.items.iter_mut() {
        if let AppearanceItem::Stroke(s) = it {
            if all_closed && orient.reversed && orient.fold.is_none() && s.profile.is_some() && s.profile_start_norm() > 0.0 {
                let ps = s.profile_start_norm();
                let new_start = crate::normalize_profile_start(orient.seam() - ps);
                // Reorient dashes/recordings normally via `orient`, while preserving `profile` shape in-place with shifted `profile_start`.
                let prof = s.profile.take();
                reorient_stroke(s, orient, &lens);
                if let Some(p) = prof {
                    let flip = Orient { reversed: true, closed: true, ..Orient::default() };
                    s.profile = Some(reorient_profile_points(&p, flip));
                    s.profile_start = new_start;
                }
            } else {
                let ps = s.profile_start_norm();
                reorient_stroke(s, orient, &lens);
                if orient.reversed && orient.fold.is_none() && turns.iter().any(|t| t.closed) {
                    reverse_closed_offset(s, orient.seam(), ps);
                }
            }
        }
    }
}

/// Anchor positions of a subpath relative to its box, scaled to unit size.
fn normalised(sp: &SubPath) -> Vec<Vec2> {
    let pts = sp.anchors.iter().map(|a| a.p);
    let (mut lo, mut hi) = (Point::new(f64::MAX, f64::MAX), Point::new(f64::MIN, f64::MIN));
    for p in pts.clone() {
        lo = Point::new(lo.x.min(p.x), lo.y.min(p.y));
        hi = Point::new(hi.x.max(p.x), hi.y.max(p.y));
    }
    let c = lo.midpoint(hi);
    let s = (hi.x - lo.x).max(hi.y - lo.y).max(1e-9);
    pts.map(|p| (p - c) / s).collect()
}

/// Match `b`'s start to `a`'s by the sum of squared distances between corresponding anchors,
/// with each shape centered and scaled to unit size. For short subpaths, return the first
/// rotation in order whose cost is within [`NEAR_TIE`] of the least. For long subpaths, score
/// every few rotations, then try the windows around the first four coarse rotations within
/// [`NEAR_TIE`] of the coarse least, in order. Each window tries its coarse rotation first,
/// then its neighbors in order, wrapping around and skipping repeats. Return the first rotation
/// tried in those windows whose cost is within [`NEAR_TIE`] of their least. If no rotation
/// qualifies, return 0.
fn best_rotation(a: &SubPath, b: &SubPath) -> usize {
    let (qa, qb) = (normalised(a), normalised(b));
    let m = qa.len().min(qb.len());
    if m < 2 {
        return 0;
    }
    let cost = |s: usize| -> f64 { (0..m).map(|j| (qa[j] - qb[(j + s) % m]).hypot2()).sum() };
    let least = |tries: &[usize], costs: &[f64]| first_near_least(costs).and_then(|i| tries.get(i).copied()).unwrap_or(0);
    let stride = m.div_ceil(512);
    let coarse: Vec<usize> = (0..m).step_by(stride).collect();
    let coarse_costs: Vec<f64> = coarse.iter().map(|&s| cost(s)).collect();
    if stride == 1 {
        return least(&coarse, &coarse_costs);
    }
    let Some(minimum) = coarse_costs.iter().copied().filter(|v| !v.is_nan()).min_by(f64::total_cmp) else {
        return 0;
    };
    let mut seen = std::collections::HashSet::new();
    let tries: Vec<usize> = coarse
        .iter()
        .zip(&coarse_costs)
        .filter(|&(_, &v)| !v.is_nan() && !clearly_above(v, minimum))
        .take(4)
        .flat_map(|(&s, _)| std::iter::once(s).chain((s + m - stride..=s + m + stride).map(|t| t % m)))
        .filter(|&s| seen.insert(s))
        .collect();
    let costs: Vec<f64> = tries.iter().map(|&s| if s.is_multiple_of(stride) { coarse_costs[s / stride] } else { cost(s) }).collect();
    least(&tries, &costs)
}

/// How the closed contours of two keys are matched, in the order the contours pair: as a stored
/// match ([`BlendSpec::matches`]) says while its picked starts, anchor counts, drawn winding,
/// normalization, and fold hold, else by [`contours::match_contours`] when neither was folded,
/// and by [`grow_by`] and [`best_rotation`] otherwise. Every match used is recorded in `used`.
#[derive(Debug, Default)]
struct Matcher<'a> {
    stored: BTreeMap<u32, &'a BlendMatch>,
    used: Vec<BlendMatch>,
    /// The drawn anchor counts of every contour pair visited.
    layout: Vec<[u32; 2]>,
    /// The path member IDs for the same traversal when pairing groups.
    members: Vec<[Option<NodeId>; 2]>,
}

/// Anchor counts as a [`BlendMatch`] records them.
fn match_counts(drawn: [usize; 2]) -> [u32; 2] {
    drawn.map(|n| u32::try_from(n).unwrap_or(u32::MAX))
}

impl<'a> Matcher<'a> {
    /// Indexes stored matches by contour, keeping the first entry for duplicates.
    fn with_stored(contours: &'a [BlendMatch]) -> Self {
        let mut matcher = Self::default();
        for contour in contours {
            matcher.stored.entry(contour.contour).or_insert(contour);
        }
        matcher
    }

    /// Records the next pair of contours, matched or not, and returns its place.
    fn begin(&mut self, drawn: [usize; 2], members: Option<[Option<NodeId>; 2]>) -> u32 {
        let at = u32::try_from(self.layout.len()).unwrap_or(u32::MAX);
        self.layout.push(match_counts(drawn));
        self.members.extend(members);
        at
    }

    /// The stored match for contour pair `at` with the same picked starts, counts, winding,
    /// normalization, and fold.
    fn next(
        &self,
        at: u32,
        picked: [Option<u32>; 2],
        anchors: [u32; 2],
        winding: [i8; 2],
        reversed: bool,
        fold: Option<BlendFold>,
    ) -> Option<&'a BlendMatch> {
        self.stored.get(&at).copied().filter(|m| {
            m.picked == picked && m.anchors == anchors && m.winding.is_none_or(|old| old == winding) && m.reversed == reversed && m.fold == fold
        })
    }
}

/// Two paths prepared for interpolation: subpaths paired in order, with equal anchor counts,
/// closed ones with the same winding, and matching start points.
#[derive(Clone, Debug)]
pub struct PathPair {
    a: Vec<SubPath>,
    b: Vec<SubPath>,
    /// How each path's subpaths were turned, where all of them turned alike (else unturned).
    orient: (Orient, Orient),
    /// How many subpaths each path has of its own, before the shorter one is padded.
    counts: (usize, usize),
    /// The subpaths of each path that its arrowheads are placed among ([`crate::arrow::has_line`]).
    lines: (Box<[usize]>, Box<[usize]>),
    /// Original anchor starts for equal-count contours that gained positional splits.
    split_endpoints: Vec<SplitEndpoint>,
    /// Where each prepared contour starts in each key as drawn. `None` where the key has no such
    /// contour, or a single point.
    own_starts: Vec<[Option<OwnStart>; 2]>,
    /// Which prepared contours that only one key has run the other way in the ring steps nearer
    /// the other key ([`Self::turn_extras`]). Empty for a pair that does not step as rings.
    extras_turned: Vec<bool>,
    /// Where each prepared contour turns back at the ends of an open key's line ([`out_and_back`]).
    folds: Vec<Option<FoldEnds>>,
    /// Whether a key's stroke stays as drawn on contours that turned ([`Self::keep_dashes`]).
    dashes_kept: bool,
    /// How far along the folded contour each of its anchors sits, as fractions of its length: what
    /// both keys' strokes are read by when they follow the anchors ([`Self::align_fold`]).
    fold_fractions: Option<Vec<f64>>,
}

/// The ends of an open key's contour that runs out and back.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FoldEnds {
    /// The key with the open contour.
    side: Side,
    /// The prepared anchors at the two ends of its line.
    anchors: [usize; 2],
    /// The miter ratios of the closed key's contour at those anchors ([`miter_ratios`]).
    closed_miters: [Option<f64>; 2],
}

/// A step contour's miter ratios and its anchors at fold ends.
struct FoldMiters {
    ratios: Vec<Option<f64>>,
    ends: Option<(FoldEnds, Vec<Option<usize>>)>,
}

impl FoldEnds {
    /// The ends of the contour that `fold` just ran out and back, `a` or `b`. Its far end is half
    /// way round its anchors.
    fn of(fold: BlendFold, a: &SubPath, b: &SubPath) -> Self {
        let (side, folded) = match fold {
            BlendFold::First(_) => (Side::A, a),
            BlendFold::Second(_) => (Side::B, b),
        };
        Self { side, anchors: [0, folded.anchors.len() / 2], closed_miters: [None; 2] }
    }

    /// The same ends once the contours have the anchors that `parts` lists ([`grow_by`]).
    fn grown(mut self, parts: &(Vec<u32>, Vec<u32>)) -> Self {
        let own = if self.side == Side::A { parts.0.as_slice() } else { parts.1.as_slice() };
        own_after_growth(&mut self.anchors, None, [own, own]);
        self
    }

    /// The same ends once the front key's contour, of `n` anchors, starts at its anchor `r`.
    fn front_started_at(mut self, r: usize, n: usize) -> Self {
        if self.side == Side::B {
            self.anchors = self.anchors.map(|i| (i + n - r) % n);
        }
        self
    }

    /// The same ends with the miter ratios of the closed one of the prepared contours `a` and `b`.
    fn with_closed_miters(mut self, a: &SubPath, b: &SubPath) -> Self {
        let ratios = miter_ratios(if self.side == Side::A { b } else { a });
        self.closed_miters = self.anchors.map(|i| ratios.get(i).copied().flatten());
        self
    }

    /// Mark the corners at the two fold ends and the anchors connected to them by zero-length segments.
    fn corners(&self, sp: &SubPath) -> Vec<Option<usize>> {
        let n = sp.anchors.len();
        let mut corners = vec![None; n];
        for (end, anchor) in self.anchors.into_iter().enumerate().filter(|&(_, i)| i < n) {
            if corners[anchor].is_some() {
                continue;
            }
            corners[anchor] = Some(end);
            for forward in [true, false] {
                let mut i = anchor;
                loop {
                    if !sp.closed && (if forward { i + 1 == n } else { i == 0 }) {
                        break;
                    }
                    let j = if forward { (i + 1) % n } else { (i + n - 1) % n };
                    let (a, b) = if forward { (i, j) } else { (j, i) };
                    let (a, b) = (&sp.anchors[a], &sp.anchors[b]);
                    let zero = [a.h_out, b.h_in, b.p].iter().all(|p| a.p.distance(*p) <= 1e-9);
                    if corners[j].is_some() || !zero {
                        break;
                    }
                    corners[j] = Some(end);
                    i = j;
                }
            }
        }
        corners
    }
}

/// Where a key's own contour starts among the anchors it was prepared with.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OwnStart {
    /// The prepared anchor that is the contour's own first one.
    anchor: usize,
    /// Whether the prepared contour runs the other way.
    reversed: bool,
}

/// One contour of a key, for finding which contours of the key lie inside which.
struct KeyOutline {
    path: BezPath,
    bounds: Rect,
    /// A thousandth of the sum of the box's width and height.
    flatness: f64,
    /// What [`Self::lines`] returns, once it was asked for.
    lines: OnceCell<Vec<Line>>,
}

impl KeyOutline {
    fn of(sp: &SubPath) -> Self {
        let data = PathData::new(vec![sp.clone()]);
        let path = data.to_bezpath();
        let bounds = data.bounds().unwrap_or_default();
        let flatness = (bounds.width() + bounds.height()) * 1e-3;
        Self { path, bounds, flatness, lines: OnceCell::new() }
    }

    /// The contour as straight lines that stay within its flatness of it, none for a contour
    /// without a size.
    fn lines(&self) -> &[Line] {
        self.lines.get_or_init(|| {
            let mut flat = BezPath::new();
            if self.flatness > 0.0 {
                craft_geom::kurbo::flatten(self.path.iter(), self.flatness, |el| flat.push(el));
            }
            let drawn = |segment| match segment {
                PathSeg::Line(line) if line.p0 != line.p1 => Some(line),
                _ => None,
            };
            flat.segments().filter_map(drawn).collect()
        })
    }

    /// Whether all of `other` is inside this contour or on it, up to `other`'s flatness, or none
    /// when `work` does not cover the comparison. Each line of `other` is cut where this contour
    /// meets it, so the middle of each piece tells which side the whole piece is on. A piece
    /// outside has to run along this contour ([`Self::runs_near`]).
    fn holds(&self, other: &Self, work: &mut usize) -> Option<bool> {
        use craft_geom::kurbo::Shape as _;
        *work = work.checked_sub(1)?;
        let rounding = (self.bounds.width() + self.bounds.height()) * 1e-6;
        if !self.bounds.inflate(rounding, rounding).contains_rect(other.bounds) {
            return Some(false);
        }
        let near = other.flatness + rounding;
        let elements = self.path.elements().len();
        *work = work.checked_sub(other.path.elements().len())?;
        for line in other.lines() {
            *work = work.checked_sub(elements)?;
            // `intersect_line` skips two lines whose cross product is below a fixed 1e-9, so both
            // are enlarged until `line` is at least 1000 long. The place along the line stays the same.
            let scale = Affine::scale((1e3 / line.p0.distance(line.p1)).max(1.0));
            let probe = scale * *line;
            let mut cuts = vec![0.0, 1.0];
            cuts.extend(self.path.segments().flat_map(|segment| (scale * segment).intersect_line(probe)).map(|hit| hit.line_t));
            cuts.sort_by(f64::total_cmp);
            for piece in cuts.windows(2).filter(|piece| piece[1] - piece[0] > 1e-9) {
                *work = work.checked_sub(elements)?;
                if self.path.winding(line.eval(piece[0].midpoint(piece[1]))) == 0
                    && !self.runs_near(line.subsegment(piece[0]..piece[1]), near, work)?
                {
                    return Some(false);
                }
            }
        }
        Some(!other.lines().is_empty())
    }

    /// Whether all of `piece` is on this contour, within `near` at points at most `near` apart, or
    /// none when `work` does not cover the check. Points between two that are near one straight
    /// segment are near it too.
    fn runs_near(&self, piece: Line, near: f64, work: &mut usize) -> Option<bool> {
        let elements = self.path.elements().len();
        // The accuracy is of the place along the segment (0 to 1), not a distance.
        let close = |segment: &PathSeg, p: Point| segment.nearest(p, 1e-7).distance_sq <= near * near;
        *work = work.checked_sub(elements)?;
        if self.path.segments().any(|segment| matches!(segment, PathSeg::Line(_)) && close(&segment, piece.p0) && close(&segment, piece.p1)) {
            return Some(true);
        }
        let steps = (piece.p0.distance(piece.p1) / near).ceil().max(2.0);
        let mut step = 0.0;
        #[allow(clippy::while_float, reason = "each pass takes from `work`, which ends the loop")]
        while step <= steps {
            *work = work.checked_sub(elements)?;
            let p = piece.eval(step / steps);
            if !self.path.segments().any(|segment| close(&segment, p)) {
                return Some(false);
            }
            step += 1.0;
        }
        Some(true)
    }
}

impl OwnStart {
    /// The start of a key's `drawn` contour at prepared anchor `anchor`, or none where the key
    /// has no such contour or it is a single `point`. A folded contour runs both ways, so its own
    /// direction follows its own start.
    fn of(drawn: Option<&SubPath>, point: Option<Point>, o: &Orient, anchor: usize) -> Option<Self> {
        (drawn.is_some() && point.is_none()).then_some(Self { anchor, reversed: o.reversed && o.fold.is_none() })
    }
}

/// The prepared anchor of a closed contour's own first one after its start moves to picked anchor
/// `k`.
fn own_after_pick(sp: &SubPath, k: Option<usize>) -> usize {
    let n = sp.anchors.len();
    k.filter(|&k| sp.closed && k < n).map_or(0, |k| (n - k) % n)
}

/// The anchor of open contour `sp`, turned as `o` says, that is its own first one before it is
/// folded out and back: a reversed contour runs from its far end, the way back runs as it was
/// drawn.
fn own_before_fold(sp: &SubPath, o: &Orient) -> usize {
    if o.reversed { sp.anchors.len().saturating_sub(1) } else { 0 }
}

/// Move each contour's own first anchor `own` past the anchors that `splits` and growth `parts`
/// add before it.
fn own_after_growth(own: &mut [usize; 2], splits: Option<&[Vec<crate::live::BlendSplit>; 2]>, parts: [&[u32]; 2]) {
    for (i, own) in own.iter_mut().enumerate() {
        if let Some(splits) = splits {
            *own += splits[i].iter().take_while(|split| (split.segment as usize) < *own).count();
        }
        *own += parts[i].iter().take(*own).map(|&k| (k as usize).saturating_sub(1)).sum::<usize>();
    }
}

/// How to recover an equal-count contour before its interpolation splits, using the caller's
/// original path. The second contour may start inside an original segment.
#[derive(Clone, Debug)]
struct SplitEndpoint {
    contour: usize,
    picked: [usize; 2],
    reversed: bool,
    rotation: usize,
    split_seam: bool,
    /// How this contour of each key was turned. The keys' strokes turn with it only where this
    /// agrees with [`PathPair::orient`].
    turned: (Orient, Orient),
}

impl PathPair {
    /// `starts`: the anchor of each path its blend starts from (the Blend tool's clicks), counted
    /// through its subpaths in order. Subpaths with neither start, when closed, start where they
    /// twist least. A closed subpath paired with a point keeps its start and direction unless a
    /// start is picked. Between entirely open keys, a picked end sets its key's direction and
    /// the other key matches it unless its end was picked too. Each turned key reverses as a whole.
    pub fn new(a: &PathData, b: &PathData, starts: (Option<usize>, Option<usize>)) -> Self {
        let (la, lb) = (starts.0.and_then(|s| locate(a, s)), starts.1.and_then(|s| locate(b, s)));
        Self::with_open_turns(a, b, starts, open_key_turns(a, b, la, lb), None, &mut Matcher::default())
    }

    /// Prepare the contours with the chosen open directions and any group member IDs.
    fn with_open_turns(
        a: &PathData,
        b: &PathData,
        starts: (Option<usize>, Option<usize>),
        open_turns: Option<(bool, bool)>,
        members: Option<[Vec<NodeId>; 2]>,
        matcher: &mut Matcher<'_>,
    ) -> Self {
        let (la, lb) = (starts.0.and_then(|s| locate(a, s)), starts.1.and_then(|s| locate(b, s)));
        let n = a.subpaths.len().max(b.subpaths.len());
        let ca = a.bounds().map(|r| r.center()).unwrap_or_default();
        let cb = b.bounds().map(|r| r.center()).unwrap_or_default();
        let degenerate = |like: &SubPath, c: Point| SubPath::new(vec![Anchor::corner(c); like.anchors.len().max(1)], like.closed);
        let (mut va, mut vb) = (Vec::with_capacity(n), Vec::with_capacity(n));
        let mut orient = (Orient::default(), Orient::default());
        let mut split_endpoints = Vec::new();
        let mut own_starts = Vec::with_capacity(n);
        let mut folds = Vec::with_capacity(n);
        for i in 0..n {
            let (a_contour, b_contour) = (a.subpaths.get(i), b.subpaths.get(i));
            let drawn = [a_contour, b_contour].map(|p| p.map_or(0, |p| p.anchors.len()));
            let at = matcher.begin(drawn, members.as_ref().map(|ids| ids.each_ref().map(|side| side.get(i).copied())));
            let (mut sa, mut sb) = match (a_contour, b_contour) {
                (Some(x), Some(y)) => (x.clone(), y.clone()),
                (Some(x), None) => (x.clone(), degenerate(x, cb)),
                (None, Some(y)) => (degenerate(y, ca), y.clone()),
                (None, None) => continue,
            };
            // Classified before `grow`, whose splits of a zero-length segment can land a rounding
            // error away from the point.
            let points = (point_of(&sa), point_of(&sb));
            let can_align = points.0.is_none() && points.1.is_none();
            let (mut oa, mut ob) = (Orient::of(&sa), Orient::of(&sb));
            let (ka, kb) = (la.filter(|l| l.0 == i).map(|l| l.1), lb.filter(|l| l.0 == i).map(|l| l.1));
            let explicit = ka.is_some() || kb.is_some();
            // Where each contour's own first anchor is, followed through the changes below.
            let mut own = [own_after_pick(&sa, ka), own_after_pick(&sb, kb)];
            if let Some((ta, tb)) = open_turns {
                if ta {
                    oa.reverse();
                    sa.reverse();
                }
                if tb {
                    ob.reverse();
                    sb.reverse();
                }
            } else {
                if let Some(s) = ka {
                    oa.start_at(&sa, s);
                    start_at(&mut sa, s);
                }
                if let Some(s) = kb {
                    ob.start_at(&sb, s);
                    start_at(&mut sb, s);
                }
            }
            // A closed subpath paired with an open one: the open one becomes a closed path that runs
            // along it and back, so every step keeps its closing segment and the closed one starts
            // where the two match best. That path has no area, so the winding check is skipped. The
            // open key's strokes run out and back with it. Unless the Blend tool clicked it, the open
            // one first runs from its end nearer the closed one's start, so its direction does not
            // change the steps. A key that is a single point is not folded: it takes the other key's
            // segments below.
            let folded = can_align && sa.closed != sb.closed && sa.anchors.len() > 1 && sb.anchors.len() > 1;
            let fold = if folded {
                if !sa.closed {
                    if ka.is_none() {
                        face_start(&mut sa, &mut oa, &sb);
                    }
                    own[0] = own_before_fold(&sa, &oa);
                    out_and_back(&mut sa);
                    oa.fold = Some(0.0);
                    Some(BlendFold::First(oa.reversed))
                } else {
                    if kb.is_none() {
                        face_start(&mut sb, &mut ob, &sa);
                    }
                    own[1] = own_before_fold(&sb, &ob);
                    out_and_back(&mut sb);
                    ob.fold = Some(0.0);
                    Some(BlendFold::Second(ob.reversed))
                }
            } else {
                None
            };
            let mut ends = fold.map(|f| FoldEnds::of(f, &sa, &sb));
            // A point supplies neither a winding nor a start for the other contour to match.
            // A contour of two anchors is aligned only where it can be matched by position. Two such
            // contours keep their starts and directions.
            let (fewer, more) = (sa.anchors.len().min(sb.anchors.len()), sa.anchors.len().max(sb.anchors.len()));
            let turns = fewer > 2 || (fewer == 2 && more > 2 && more <= contours::MAX_ANCHORS);
            let align_closed = can_align && sa.closed && sb.closed && (folded || turns);
            let area = |p: &SubPath, folded_side: bool| if align_closed && !folded_side { p.area() } else { 0.0 };
            let areas = [area(&sa, matches!(fold, Some(BlendFold::First(_)))), area(&sb, matches!(fold, Some(BlendFold::Second(_))))];
            let winding = areas.map(|a| (a > 0.0) as i8 - (a < 0.0) as i8);
            let reversed = (areas[0] * areas[1]) < 0.0;
            if reversed {
                ob.reverse();
                reverse_closed(&mut sb);
                own[1] = (sb.anchors.len() - own[1]) % sb.anchors.len();
            }
            let drawn = [sa.anchors.len(), sb.anchors.len()];
            let m = drawn[0].max(drawn[1]);
            // Closed contours gain anchors as their stored match says, and the splits or parts go
            // with the match. A picked start stays first, so only its splits or parts are stored.
            let matched = align_closed && !explicit;
            let anchors = match_counts(drawn);
            let picked = [ka, kb].map(|k| k.map(|k| u32::try_from(k).unwrap_or(u32::MAX)));
            let stored = if align_closed { matcher.next(at, picked, anchors, winding, reversed, fold) } else { None };
            // Closed contours are matched by position, even with equal counts. Each is split
            // where the other has an unmatched anchor. Legacy equal-count rotations still fit
            // without splits, and are kept. Growth parts belong to the fallback matcher.
            let by_position = (align_closed && fold.is_none())
                .then(|| {
                    stored
                        .filter(|s| s.parts.is_empty() && contours::fits(&s.splits, s.start as usize, drawn) && (matched || s.start == 0))
                        .map(|s| contours::ContourMatch { splits: s.splits.clone(), start: s.start as usize })
                        .or_else(|| contours::match_contours(&sa, &sb, explicit).filter(|m| contours::fits(&m.splits, m.start, drawn)))
                })
                .flatten();
            let given = stored.map(|s| s.parts.as_slice());
            if let Some(m) = &by_position {
                contours::split_contour(&mut sa, &m.splits[0]);
                contours::split_contour(&mut sb, &m.splits[1]);
            }
            let m = if by_position.is_some() { sa.anchors.len() } else { m };
            let parts = (grow_by(&mut sa, m, given.filter(|_| drawn[0] < drawn[1])), grow_by(&mut sb, m, given.filter(|_| drawn[1] < drawn[0])));
            own_after_growth(&mut own, by_position.as_ref().map(|m| &m.splits), [&parts.0, &parts.1]);
            ends = ends.map(|e| e.grown(&parts));
            // `grow` adds at most 20,000 anchors: a side still short then gets anchors of no
            // length at its end, so that pairing the anchors drops none of the other side's.
            pad(&mut sa, m);
            pad(&mut sb, m);
            // A key that is a single point has no segments to keep open or closed, so it takes the
            // other key's: every step of a closed path blended to a point keeps its closing segment.
            // Its anchors and handles all go to the point, so a handle that drew nothing on the
            // point does not bend the closing segment. When both keys are points, each
            // goes to its own point, so no step grows a curve out of a handle that drew nothing.
            match points {
                (Some(p), Some(q)) => {
                    collapse_to(&mut sa, p);
                    collapse_to(&mut sb, q);
                }
                (Some(p), None) => {
                    collapse_to(&mut sa, p);
                    sa.closed = sb.closed;
                }
                (None, Some(p)) => {
                    collapse_to(&mut sb, p);
                    sb.closed = sa.closed;
                }
                (None, None) => {}
            }
            let parts = if drawn[0] < drawn[1] { parts.0 } else { parts.1 };
            if matched || by_position.is_some() || (align_closed && !parts.is_empty()) {
                // A stored start indexes the anchors after its stored splits.
                let unsplit = |m: &BlendMatch| m.splits.iter().all(Vec::is_empty);
                let stored = stored.filter(|m| matched && m.parts == parts && unsplit(m) && (drawn[0] == drawn[1] || !parts.is_empty()));
                let r = if let Some(m) = &by_position {
                    m.start
                } else if matched {
                    stored.map(|m| m.start as usize).filter(|&s| s < sb.anchors.len()).unwrap_or_else(|| best_rotation(&sa, &sb))
                } else {
                    0
                };
                if r != 0 && (ob.closed || ob.fold.is_some()) {
                    ob.rotate(arc_fraction(&sb, r));
                }
                if drawn[0] == drawn[1]
                    && let Some(m) = &by_position
                    && !m.splits[0].is_empty()
                {
                    // Map the prepared second start back to its original segment. A split
                    // start lies between original anchors; use the preceding anchor when
                    // the endpoint has no stroke that depends on that seam.
                    let before = m.splits[1].iter().enumerate().take_while(|(index, split)| split.segment as usize + index + 1 < r).count();
                    let split_seam = m.splits[1].get(before).is_some_and(|split| split.segment as usize + before + 1 == r);
                    let rotation = r - before - usize::from(split_seam);
                    let picked = [ka.unwrap_or(0), kb.unwrap_or(0)];
                    split_endpoints.push(SplitEndpoint { contour: i, picked, reversed, rotation, split_seam, turned: (oa, ob) });
                }
                matcher.used.push(BlendMatch {
                    contour: at,
                    picked,
                    anchors,
                    start: u32::try_from(r).unwrap_or(0),
                    reversed,
                    winding: Some(winding),
                    fold,
                    parts,
                    splits: by_position.map(|m| m.splits).unwrap_or_default(),
                });
                sb.anchors.rotate_left(r);
                own[1] = (own[1] + sb.anchors.len() - r) % sb.anchors.len();
                ends = ends.map(|e| e.front_started_at(r, sb.anchors.len()));
            }
            folds.push(ends.map(|e| e.with_closed_miters(&sa, &sb)));
            own_starts.push([OwnStart::of(a_contour, points.0, &oa, own[0]), OwnStart::of(b_contour, points.1, &ob, own[1])]);
            // One stroke runs along every subpath of a key, each reading it by its own length, so
            // it turns only when all of the key's subpaths turned alike.
            if i == 0 {
                orient = (oa, ob);
            }
            if i < a.subpaths.len() {
                if orient.0.same_direction(&oa) {
                    orient.0.closed &= oa.closed;
                } else {
                    orient.0 = Orient::default();
                }
            }
            if i < b.subpaths.len() {
                if orient.1.same_direction(&ob) {
                    orient.1.closed &= ob.closed;
                } else {
                    orient.1 = Orient::default();
                }
            }
            va.push(sa);
            vb.push(sb);
        }
        let lines = |p: &PathData| p.subpaths.iter().enumerate().filter(|(_, sp)| crate::arrow::has_line(sp)).map(|(i, _)| i).collect();
        Self {
            a: va,
            b: vb,
            orient,
            counts: (a.subpaths.len(), b.subpaths.len()),
            lines: (lines(a), lines(b)),
            split_endpoints,
            own_starts,
            extras_turned: Vec::new(),
            folds,
            dashes_kept: false,
            fold_fractions: None,
        }
    }

    /// Keep a key's stroke as it is where its dashes cannot turn with the key's closed contours:
    /// a dash pattern has one offset, and contours of different lengths that start the same
    /// fraction along need different ones.
    fn keep_dashes(&mut self, a: &Node, b: &Node) {
        for (o, key) in [(&mut self.orient.0, a), (&mut self.orient.1, b)] {
            if o.closed && o.fold.is_none() && !o.is_identity() && !dashes_turn(key, *o) {
                *o = Orient::default();
                self.dashes_kept = true;
            }
        }
    }

    /// Prepare the keys' strokes, turned with their contours, to follow the anchors of an open
    /// contour paired with a closed one. Samples of a width profile or a pen recording are placed by
    /// length, and matching anchors sit at different fractions of the two contours' lengths. The
    /// closed key's samples are therefore placed by the folded contour's fractions here, and each
    /// step moves both keys' samples to its own fractions, so that a line's wide end stays
    /// at the corner it opens into. Width profiles and pen recordings pick up readings at the
    /// anchors before their samples move. One stroke runs along every contour of a key, so only keys of
    /// one contour each are prepared. Samples stay placed by length when a stroke stays as drawn
    /// ([`Self::keep_dashes`]), or when the closed key has samples and a segment takes up less than
    /// 0.01% of the folded contour and a smaller share than in the closed contour. This keeps
    /// samples spread out where a side nearly collapses in the fold. Blended width rows return
    /// tables with both keys' source readings.
    fn align_fold(&mut self, a: &mut Node, b: &mut Node) -> Option<Vec<Option<PreparedProfile>>> {
        let ([Some(ends)], false) = (self.folds.as_slice(), self.dashes_kept) else { return None };
        let placed = |n: &Node| n.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(s) if has_placed_samples(s)));
        if !placed(a) && !placed(b) {
            return None;
        }
        let (folded, closed, open_key, closed_key) = if ends.side == Side::A { (&self.a, &self.b, a, b) } else { (&self.b, &self.a, b, a) };
        let fractions = |sps: &[SubPath]| sps.first().and_then(anchor_fractions);
        let (Some(to), Some(from)) = (fractions(folded), fractions(closed)) else { return None };
        let closed_placed = placed(closed_key);
        let mut spans = from.windows(2).zip(to.windows(2)).map(|(from, to)| (from[1] - from[0], to[1] - to[0]));
        if closed_placed && spans.any(|(from, to)| from > 0.0 && to < from.min(1e-4)) {
            return None;
        }
        let open_sources = prepare_fold_samples(&mut open_key.appearance, &to, &to, false);
        let closed_side = if ends.side == Side::A { Side::B } else { Side::A };
        let closed_sources = prepare_fold_samples(&mut closed_key.appearance, &from, &to, true);
        let profiles = prepare_appearance_profiles(&open_key.appearance, &closed_key.appearance, |open, closed, (i, j)| {
            prepare_fold_profile(open, closed, (open_sources[i].as_ref(), closed_sources[j].as_ref()), closed_side, (&from, &to))
        });
        self.fold_fractions = Some(to);
        Some(profiles)
    }

    /// Fit the step's width profiles and limit miters at the ends of its folded contours.
    fn fit_fold(&self, appearance: &mut Appearance, path: &PathData, t: f64, keys: (&Appearance, &Appearance), fractions: Option<FractionMap<'_>>) {
        if self.folds.iter().all(Option::is_none) {
            return;
        }
        let matched = appearance_stacks_match(keys.0, keys.1);
        let top = appearance.items.iter().rposition(|item| matches!(item, AppearanceItem::Stroke(_)));
        let mut miters = None;
        for (i, item) in appearance.items.iter_mut().enumerate() {
            let AppearanceItem::Stroke(s) = item else { continue };
            if s.join == LineJoin::Miter {
                let miters = miters.get_or_insert_with(|| self.fold_miters(path));
                let key_limits = [keys.0, keys.1].map(|key| {
                    let stroke = if matched {
                        key.stroke_at(Some(i))
                    } else if top == Some(i) {
                        key.stroke()
                    } else {
                        Some(&*s)
                    };
                    stroke.filter(|s| s.join == LineJoin::Miter).map(|s| s.miter_limit)
                });
                s.miter_limit = Self::fold_miter_limit(miters, t, s.miter_limit, key_limits);
            }
            if let Some((from, to)) = fractions {
                move_width_samples(s, |p| moved_fraction(p, from, to));
            }
        }
    }

    /// Collect each step contour's miter ratios and identify its fold-end anchors.
    fn fold_miters(&self, path: &PathData) -> Vec<FoldMiters> {
        path.subpaths
            .iter()
            .zip(&self.folds)
            .map(|(sp, ends)| FoldMiters { ratios: miter_ratios(sp), ends: ends.map(|e| (e, e.corners(sp))) })
            .collect()
    }

    /// The miter limit of the step at `t`, whose contours have the given `miters` and whose stroke
    /// has miter limit `limit`. A line has no join at its ends, but the narrow steps beside it have
    /// very sharp corners there. The allowed miter ratio (miter length divided by stroke width)
    /// is at most 1 plus the closed key's miter ratio at that corner times the step's distance
    /// from the open key (0 to 1). The closed key contributes only if it has a miter join and
    /// its limit allows the ratio. Lower the step's limit to bevel corners above the allowance while
    /// keeping it at or above the miters of the step's other corners
    /// that `limit` allows. A stroke has one limit, so those corners keep their joins, and a corner
    /// at an end whose miter is no longer than theirs keeps its own too.
    fn fold_miter_limit(miters: &[FoldMiters], t: f64, limit: f64, key_limits: [Option<f64>; 2]) -> f64 {
        let mut kept = 1.0_f64;
        let mut bevel_ratios = Vec::new();
        for FoldMiters { ratios, ends } in miters {
            let most = ends.as_ref().map(|(e, corners)| {
                let (opened, closed_limit) = if e.side == Side::A { (t, key_limits[1]) } else { (1.0 - t, key_limits[0]) };
                let allowances = e.closed_miters.map(|r| 1.0 + r.filter(|r| closed_limit.is_some_and(|limit| *r <= limit)).unwrap_or(0.0) * opened);
                (corners, allowances)
            });
            for (i, ratio) in ratios.iter().enumerate() {
                let Some(ratio) = ratio.filter(|ratio| *ratio <= limit) else { continue };
                let most = most.as_ref().and_then(|(corners, allowances)| Some(allowances[corners[i]?])).unwrap_or(limit);
                if ratio > most {
                    bevel_ratios.push(ratio);
                } else {
                    kept = kept.max(ratio);
                }
            }
        }
        let cut = bevel_ratios.into_iter().filter(|&ratio| ratio > kept).reduce(f64::min);
        let Some(cut) = cut else {
            return limit;
        };
        // Leave room for rounding between the kept and cut ratios when they are close.
        let with_margin = (kept * 1.001).min(limit);
        if cut <= with_margin { kept.midpoint(cut).min(cut.next_down()) } else { with_margin }
    }

    /// Start the contours of a step where the own ones of `side`'s key do, and with `directions` run
    /// them its way, where that key's stroke did not turn with them. A contour only the other key
    /// has follows that key.
    fn start_as_drawn(&self, path: &mut PathData, side: Side, directions: bool) {
        let turned = [!self.orient.0.is_identity(), !self.orient.1.is_identity()];
        let key = usize::from(side == Side::B);
        for (sp, own) in path.subpaths.iter_mut().zip(&self.own_starts) {
            let side = if own[key].is_some() { key } else { 1 - key };
            let Some(own) = own[side].filter(|_| !turned[side]) else { continue };
            if sp.closed {
                sp.anchors.rotate_left(own.anchor.min(sp.anchors.len()));
                if directions && own.reversed {
                    reverse_closed(sp);
                }
            } else if directions && own.reversed {
                sp.reverse();
            }
        }
    }

    /// Choose which contours that only one key has run the other way in the ring steps nearer the
    /// other key, so that each keeps its direction relative to one contour both keys have. Such a
    /// contour turns when matching turned that reference contour in one key only, because those
    /// steps run the reference as the other key does. Matching does not turn a contour that has no
    /// counterpart.
    ///
    /// The reference is picked from the shape of the key that has the extra contour: the matched
    /// contour with the smallest box that holds it ([`KeyOutline::holds`]), else the one with the
    /// largest box that it holds, else the one with the largest box in that key. The last one is
    /// also the reference once `work` runs out. No shapes are compared when matching turned all or
    /// none of the matched contours.
    fn turn_extras(&mut self, mut work: usize) {
        let mut extras_turned = vec![false; self.own_starts.len()];
        let matched: Vec<(usize, bool)> = self
            .own_starts
            .iter()
            .enumerate()
            .filter_map(|(i, own)| match own {
                [Some(a), Some(b)] => Some((i, a.reversed != b.reversed)),
                _ => None,
            })
            .collect();
        let turned = matched.iter().filter(|m| m.1).count();
        for (side, contours) in [&self.a, &self.b].into_iter().enumerate() {
            let extras: Vec<usize> =
                self.own_starts.iter().enumerate().filter(|(_, own)| own[side].is_some() && own[1 - side].is_none()).map(|(i, _)| i).collect();
            if turned == 0 || extras.is_empty() {
                continue;
            }
            if turned == matched.len() {
                for i in extras {
                    extras_turned[i] = true;
                }
                continue;
            }
            let mut outlines: Vec<(KeyOutline, bool)> = matched.iter().map(|&(i, turned)| (KeyOutline::of(&contours[i]), turned)).collect();
            outlines.sort_by(|(x, _), (y, _)| x.bounds.area().total_cmp(&y.bounds.area()));
            let largest = outlines.last().is_some_and(|o| o.1);
            for i in extras {
                let extra = KeyOutline::of(&contours[i]);
                let mut reference = || {
                    for (outline, turned) in &outlines {
                        if outline.holds(&extra, &mut work)? {
                            return Some(*turned);
                        }
                    }
                    for (outline, turned) in outlines.iter().rev() {
                        if extra.holds(outline, &mut work)? {
                            return Some(*turned);
                        }
                    }
                    None
                };
                extras_turned[i] = reference().unwrap_or(largest);
            }
        }
        self.extras_turned = extras_turned;
    }

    /// Start and run the contours of the step at `t` as in the `source` key of its strokes
    /// ([`Self::start_as_drawn`]), and at an exact key with no other key's stroke, give contours
    /// that gained splits their original anchors. `base` is the nearer key, which supplies the
    /// fill `rule`. Under the nonzero rule, a fill covers what the contours' directions say, so
    /// with the other key's stroke a filled step runs them as `base` does. So does every step of a
    /// pair that steps as rings (`ringed`), whose inside stroke is clipped to that area. There, a
    /// contour `base` does not have runs as [`Self::turn_extras`] chose.
    #[allow(clippy::too_many_arguments)]
    fn place_contours(
        &self,
        path: &mut PathData,
        source: Option<Side>,
        base: &Node,
        t: f64,
        rule: FillRule,
        appearance: &Appearance,
        keep_seam: bool,
        ringed: bool,
    ) {
        let near = if t < 0.5 { Side::A } else { Side::B };
        let filled = |item: &AppearanceItem| matches!(item, AppearanceItem::Fill(f) if f.visible && f.opacity > 0.0 && !fill_source(f).is_none());
        let others_stroke = source.is_some_and(|side| side != near) && appearance.items.iter().any(filled);
        let exact = t == 0.0 || t == 1.0;
        // The direction of a lone contour does not change the area it covers.
        let ring = ringed && rule == FillRule::NonZero && path.subpaths.len() > 1;
        let keep_winding = (rule == FillRule::NonZero && others_stroke) || (ring && exact);
        if let Some(side) = source {
            self.start_as_drawn(path, side, !(keep_winding || ring));
        }
        if ring {
            // Turn back the contours that matching turned: the net area of a step's contour can
            // change sign without its direction changing.
            let key = usize::from(near == Side::B);
            for (i, (sp, own)) in path.subpaths.iter_mut().zip(&self.own_starts).enumerate() {
                let turned = match own[key] {
                    Some(own) => own.reversed,
                    None => self.extras_turned.get(i).copied().unwrap_or(false),
                };
                if sp.closed && turned {
                    reverse_closed(sp);
                }
            }
        }
        // With the other key's stroke, an exact key keeps that key's starts.
        if exact
            && source.is_none_or(|side| side == near)
            && !self.split_endpoints.is_empty()
            && let Some((key, ..)) = node_path(base)
        {
            self.restore_endpoint(path, &key, t, keep_seam);
        }
        if keep_winding
            && let Some((key, ..)) = node_path(base)
            && key.subpaths.len() == path.subpaths.len()
        {
            for (sp, own) in path.subpaths.iter_mut().zip(&key.subpaths) {
                if sp.closed && own.closed && sp.area() * own.area() < 0.0 {
                    reverse_closed(sp);
                }
            }
        }
    }

    /// How many contours `side`'s key has, and whether its stroke runs along them the other way
    /// (its arrowheads swapped, see [`reorient_strokes`]).
    fn own_contours(&self, side: Side) -> (usize, bool) {
        let (orient, count) = match side {
            Side::A => (self.orient.0, self.counts.0),
            Side::B => (self.orient.1, self.counts.1),
        };
        (count.min(self.len()), orient.reversed && !orient.closed && orient.fold.is_none())
    }

    /// The contour the start (`end == false`) or end arrowhead of the step is on: the one it is
    /// drawn on in the key that supplies it.
    fn head_contour(&self, (side, end_subpath): HeadSource, end: bool) -> Option<usize> {
        let lines = if side == Side::A { &self.lines.0 } else { &self.lines.1 };
        if end == self.own_contours(side).1 {
            return lines.first().copied();
        }
        end_subpath.and_then(|i| lines.get(i)).or(lines.last()).copied()
    }

    /// Where the contour with the end arrowhead of `end` is among the lines of a step, its contours
    /// listed in `order` and `drawn` telling which of them are lines: what its strokes'
    /// `end_arrow_subpath` is, `None` for the last one.
    fn end_arrow_subpath(&self, end: HeadSource, order: Option<&[usize]>, drawn: &[bool]) -> Option<usize> {
        let contour = self.head_contour(end, true)?;
        let is_line = |i: &usize| drawn.get(*i).copied().unwrap_or(false);
        let listed: Vec<usize> = match order {
            Some(order) => order.iter().copied().filter(is_line).collect(),
            None => (0..drawn.len()).filter(is_line).collect(),
        };
        listed.iter().position(|&i| i == contour).filter(|i| i + 1 < listed.len())
    }

    /// Reorder the step's subpaths to put each arrowhead on its source key's contour.
    /// When both ends need the same contour, the start takes priority: that contour goes first, and
    /// the step's strokes name it for their end head ([`StrokeLayer::end_arrow_subpath`]).
    fn step_order(&self, start: Option<HeadSource>, end: Option<HeadSource>) -> Option<Vec<usize>> {
        let source = start.or(end)?;
        let n = self.len();
        let (own, reversed) = self.own_contours(source.0);
        let mut order: Vec<usize> = if reversed { (0..own).rev().collect() } else { (0..own).collect() };
        order.extend(own..n);
        if let Some(first) = start.and_then(|s| self.head_contour(s, false))
            && let Some(index) = order.iter().position(|&i| i == first)
        {
            order[..=index].rotate_right(1);
        }
        if let Some(last) = end.and_then(|e| self.head_contour(e, true))
            && let Some(index) = order.iter().position(|&i| i == last)
            && !(start.is_some() && index == 0)
        {
            order[index..].rotate_left(1);
        }
        order.iter().copied().ne(0..n).then_some(order)
    }

    /// The prepared path at `t` (0 = `a`, 1 = `b`), including interpolation anchors.
    pub fn at(&self, t: f64) -> PathData {
        let subs = self
            .a
            .iter()
            .zip(&self.b)
            .map(|(sa, sb)| {
                let anchors = sa.anchors.iter().zip(&sb.anchors).map(|(x, y)| lerp_anchor(x, y, t)).collect();
                SubPath::new(anchors, if t < 0.5 { sa.closed } else { sb.closed })
            })
            .collect();
        PathData::new(subs)
    }

    /// Restore the drawn anchors at an exact key of an equal-count positional match. Keep
    /// the prepared direction and original-anchor start. With `keep_seam`, the step's stroke
    /// depends on where its contours start: a prepared contour stays where the stroke turned with
    /// it to a generated seam. Where the stroke did not turn with one of these contours, all of
    /// the key's contours are its own, so they keep their directions against each other too.
    /// Other contour preparation is left alone.
    fn restore_endpoint(&self, path: &mut PathData, key: &PathData, t: f64, keep_seam: bool) {
        let turned_with =
            |e: &SplitEndpoint| if t == 0.0 { self.orient.0.same_direction(&e.turned.0) } else { self.orient.1.same_direction(&e.turned.1) };
        if keep_seam && !self.split_endpoints.iter().all(turned_with) {
            for (sp, own) in path.subpaths.iter_mut().zip(&key.subpaths) {
                sp.clone_from(own);
            }
            return;
        }
        for endpoint in &self.split_endpoints {
            let i = endpoint.contour;
            if t == 1.0 && endpoint.split_seam && keep_seam {
                path.subpaths[i] = self.b[i].clone();
                continue;
            }
            let mut sp = key.subpaths[i].clone();
            if t == 0.0 {
                start_at(&mut sp, endpoint.picked[0]);
            } else {
                start_at(&mut sp, endpoint.picked[1]);
                if endpoint.reversed {
                    reverse_closed(&mut sp);
                }
                sp.anchors.rotate_left(endpoint.rotation);
            }
            path.subpaths[i] = sp;
        }
    }

    /// Subpaths at `t`, in order (see [`Self::at`]).
    fn len(&self) -> usize {
        self.a.len()
    }
}

/// Interpolate two paths anchor-by-anchor (see [`PathPair`]). At an exact key, equal-count
/// contours that gained interpolation splits use their original anchors.
pub fn lerp_path(a: &PathData, b: &PathData, t: f64) -> PathData {
    let pair = PathPair::new(a, b, (None, None));
    let mut path = pair.at(t);
    if t == 0.0 || t == 1.0 {
        pair.restore_endpoint(&mut path, if t == 0.0 { a } else { b }, t, false);
    }
    path
}

/// Path data of a path or compound path node (compound children concatenated), its fill rule and
/// the number of subpaths each compound member holds.
pub(crate) fn node_path(n: &Node) -> Option<(PathData, FillRule, Option<Vec<usize>>)> {
    match &n.kind {
        NodeKind::Path { path, rule, .. } => Some((path.clone(), *rule, None)),
        NodeKind::Compound { children, rule } => {
            let members: Vec<&PathData> = children.iter().filter_map(|c| c.path_data()).collect();
            let counts = members.iter().map(|p| p.subpaths.len()).collect();
            let subs = members.iter().flat_map(|p| p.subpaths.iter().cloned()).collect();
            Some((PathData::new(subs), *rule, Some(counts)))
        }
        _ => None,
    }
}

/// The subpath of `p` holding its anchor `s` (counted through the subpaths in order), and the
/// anchor's index in it.
fn locate(p: &PathData, mut s: usize) -> Option<(usize, usize)> {
    for (k, sp) in p.subpaths.iter().enumerate() {
        if s < sp.anchors.len() {
            return Some((k, s));
        }
        s -= sp.anchors.len();
    }
    None
}

/// The paths a key object's start anchor ([`BlendSpec::starts`]) is counted through, in order: a
/// path, a compound path's members, and the paths and compound paths in a group or clipping group
/// (its children in stacking order, depth first). Each comes with whether it shows (it and every
/// group around it are visible). Other objects, blends among them, hold none.
pub fn start_paths(n: &Node) -> Vec<(&PathData, bool)> {
    fn walk<'a>(n: &'a Node, shown: bool, out: &mut Vec<(&'a PathData, bool)>) {
        let shown = shown && n.visible;
        match &n.kind {
            NodeKind::Path { path, .. } => out.push((path, shown)),
            NodeKind::Compound { children, .. } => out.extend(children.iter().filter_map(|c| c.path_data().map(|p| (p, shown && c.visible)))),
            NodeKind::Group { children, .. } => children.iter().for_each(|c| walk(c, shown, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    walk(n, true, &mut out);
    out
}

/// Pickable start anchors in stored coordinates, paired with their original start indices.
/// Hidden or locked paths, open interior anchors and anchors outside clipping regions are
/// excluded; effective mask boundaries count. `outline`
/// selects the plain clipping geometry instead of the region with live effects applied.
/// `scope` makes retained source visibility follow isolation, as in hit testing.
/// `candidate` limits points before testing masks, for example by displayed picking tolerance.
pub fn pickable_start_points(n: &Node, outline: bool, scope: Option<NodeId>, candidate: impl Fn(Point) -> bool) -> Vec<(usize, Point)> {
    placed_start_points(n, crate::hit::HitOptions { outline, scope, ..Default::default() }, Affine::IDENTITY, candidate)
}

/// Pick start anchors with masks evaluated after `placement`, matching displayed live effects.
/// Returned points and indices remain in the key's stored coordinates. Locked paths and open
/// paths' interior anchors cannot supply starts. Skipped anchors still count toward indices.
pub fn placed_start_points(n: &Node, opt: crate::hit::HitOptions, placement: Affine, candidate: impl Fn(Point) -> bool) -> Vec<(usize, Point)> {
    fn walk(
        n: &Node,
        opt: crate::hit::HitOptions,
        placement: Affine,
        candidate: &impl Fn(Point) -> bool,
        index: &mut usize,
        out: &mut Vec<(usize, Point)>,
    ) {
        if !n.visible || n.locked || (opt.skip_guides && matches!(n.kind, NodeKind::Path { guide: true, .. })) {
            *index += start_anchor_count(n);
            return;
        }
        match &n.kind {
            NodeKind::Path { path, .. } => {
                for (sp, i, a) in path.subpaths.iter().flat_map(|sp| sp.anchors.iter().enumerate().map(move |(i, a)| (sp, i, a))) {
                    if (sp.closed || i == 0 || i + 1 == sp.anchors.len()) && candidate(a.p) {
                        out.push((*index, a.p));
                    }
                    *index += 1;
                }
            }
            NodeKind::Compound { children, .. } => {
                for child in children.iter().filter(|c| c.path_data().is_some()) {
                    walk(child, opt, placement, candidate, index, out);
                }
            }
            NodeKind::Group { children, clip } => {
                // Walk the mask itself without applying its own clipping region. All remaining
                // children share one prepared region, and only nearby candidates reach it.
                let mut begin = out.len();
                for (i, child) in children.iter().enumerate() {
                    if crate::hit::shaper_hides(n, i, opt.scope) {
                        *index += start_anchor_count(child);
                    } else {
                        walk(child, opt, placement, candidate, index, out);
                    }
                    if i == 0 {
                        begin = out.len();
                    }
                }
                if *clip && out.len() > begin {
                    let mut placed = (*children[0]).clone();
                    if placement != Affine::IDENTITY {
                        placed.transform(placement, false);
                    }
                    let mask = crate::hit::PreparedClip::new(&placed, opt.outline);
                    let mut tail = out.split_off(begin);
                    tail.retain(|(_, p)| mask.contains_inclusive(placement * *p));
                    out.extend(tail);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    walk(n, opt, placement, &candidate, &mut 0, &mut out);
    out
}

/// How many anchors key object `n` has for a start to name (see [`start_paths`]).
pub fn start_anchor_count(n: &Node) -> usize {
    start_paths(n).iter().flat_map(|(p, _)| &p.subpaths).map(|s| s.anchors.len()).sum()
}

/// Whether a stored start index names a closed anchor or an open endpoint.
pub fn usable_start(n: &Node, mut index: usize) -> bool {
    for sp in start_paths(n).iter().flat_map(|(p, _)| &p.subpaths) {
        if index < sp.anchors.len() {
            return sp.closed || index == 0 || index + 1 == sp.anchors.len();
        }
        index -= sp.anchors.len();
    }
    false
}

/// Where key object `n`'s start anchor `s` is (see [`start_paths`]).
pub fn start_point(n: &Node, s: usize) -> Option<Point> {
    start_paths(n).iter().flat_map(|(p, _)| &p.subpaths).flat_map(|sp| &sp.anchors).nth(s).map(|a| a.p)
}

/// The child of `children` that start `s` of their group falls in, and the start counted in it.
fn child_start(children: &[Arc<Node>], s: Option<usize>) -> Option<(usize, usize)> {
    let mut s = s?;
    for (i, c) in children.iter().enumerate() {
        let k = start_anchor_count(c);
        if s < k {
            return Some((i, s));
        }
        s -= k;
    }
    None
}

// =====================================================================================
// Object interpolation
// =====================================================================================

/// How two key objects interpolate.
#[derive(Clone, Debug)]
enum Shape {
    /// Groups of one kind: children paired in stacking order.
    Group { children: Vec<Lerp>, clip: bool },
    /// Gradient meshes with the same grid.
    Mesh,
    /// Paths and compound paths; `members`: the subpath count of each member when both keys are
    /// compound paths.
    Path { pair: Box<PathPair>, rules: (FillRule, FillRule), members: Option<(Vec<usize>, Vec<usize>)> },
    /// Two live rectangles: each step is a live rectangle whose size, transform and corner radii
    /// lie between the keys', so their rounded corners stay circular arcs.
    LiveRect(Box<(LiveRectParts, LiveRectParts)>),
    /// Text, symbols and images: their transforms interpolate.
    Placed,
    /// Anything else: a copy of the nearer key moved and scaled into the interpolated box.
    Other,
}

/// Two key objects prepared for interpolation, so each step of a blend only interpolates.
#[derive(Clone, Debug)]
pub struct Lerp {
    a: Node,
    b: Node,
    closure: (StrokeClosure, StrokeClosure),
    shape: Shape,
    /// Use this key's contours for both arrowhead ends when the other key is a single point.
    heads_from: Option<Side>,
    /// The key that all the fills and strokes of path steps come from, if only one gives them any
    /// ([`only_painter`]); a single point gives those of its own that [`paint_like`] keeps.
    painted_by: Option<Side>,
    profiles: Vec<Option<PreparedProfile>>,
    /// The keys' boxes, when either has a gradient ([`needs_boxes`]).
    boxes: Option<(Rect, Rect)>,
    /// The fill side, key ratios and width measure for ring steps ([`Self::with_rings`]).
    rings: Option<RingSteps>,
    /// Whether the edges of strokes with different alignments interpolate
    /// ([`Self::with_stroke_edges`]).
    stroke_edges: bool,
}

/// What the ring steps of a pair of keys are drawn from ([`Lerp::with_rings`]).
#[derive(Clone, Copy, Debug)]
struct RingSteps {
    /// The key whose only drawn row is a fill.
    fill_side: Side,
    /// The fill ratios of keys `a` and `b` ([`ring_fill_ratio`]).
    ratios: (f64, f64),
    /// Whether the pair's steps and its keys' ratios are measured across convex hulls
    /// ([`ring_width`]).
    hull: bool,
}

/// A live rectangle's size, transform, corner kinds and corner radii in document units.
#[derive(Clone, Debug)]
struct LiveRectParts {
    w: f64,
    h: f64,
    radii: [f64; 4],
    kinds: [CornerKind; 4],
    xf: Affine,
}

/// The parts of `s` when it is a live rectangle, with its radii as the lengths it draws.
fn live_rect(s: &LiveShape) -> Option<LiveRectParts> {
    let LiveShape::Rectangle { w, h, radii, kinds, radii_relative, xf } = s else { return None };
    let base = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, *w, *h));
    let resolved = crate::corners::resolve_stored_radii(&base, radii, *radii_relative);
    let corners = craft_geom::corners::path_corners(&base);
    let mut drawn = [0.0; 4];
    for (c, r) in corners.iter().zip(craft_geom::corners::fitted_radii(&corners, &resolved)) {
        if let Some(d) = drawn.get_mut(c.index) {
            *d = r;
        }
    }
    Some(LiveRectParts { w: *w, h: *h, radii: drawn, kinds: *kinds, xf: *xf })
}

/// The parts of `a` and `b` when steps between them can be live rectangles: both are live
/// rectangles with the same corner kinds, turned and reflected alike, and with no scale or shear
/// left in their transforms, so each step only moves and resizes and its corners stay circular.
fn live_rect_pair(a: &LiveShape, b: &LiveShape) -> Option<(LiveRectParts, LiveRectParts)> {
    let (x, y) = (live_rect(a)?, live_rect(b)?);
    let (p, q) = (x.xf.as_coeffs(), y.xf.as_coeffs());
    // A rotation or a reflection: unit columns at right angles.
    let rigid =
        |c: [f64; 6]| (c[0].hypot(c[1]) - 1.0).abs() < 1e-9 && (c[2].hypot(c[3]) - 1.0).abs() < 1e-9 && (c[0] * c[2] + c[1] * c[3]).abs() < 1e-9;
    (x.kinds == y.kinds && rigid(p) && rigid(q) && p[..4].iter().zip(&q[..4]).all(|(a, b)| (a - b).abs() < 1e-9)).then_some((x, y))
}

/// The live rectangle of the step at `t`: its size and corner radii between the keys', and the
/// transform of key `a` with its translation between the keys'.
fn live_rect_at(parts: &(LiveRectParts, LiveRectParts), t: f64) -> LiveShape {
    let (x, y) = parts;
    let (p, q) = (x.xf.as_coeffs(), y.xf.as_coeffs());
    LiveShape::Rectangle {
        w: lerp_f64(x.w, y.w, t),
        h: lerp_f64(x.h, y.h, t),
        radii: std::array::from_fn(|i| lerp_f64(x.radii[i], y.radii[i], t)),
        kinds: x.kinds,
        radii_relative: false,
        xf: Affine::new([p[0], p[1], p[2], p[3], lerp_f64(p[4], q[4], t), lerp_f64(p[5], q[5], t)]),
    }
}

/// `n` shrunk to a point at `c`: the counterpart of an object only one of two groups has.
fn collapsed(n: &Node, c: Point) -> Node {
    let mut x = n.clone();
    if let Some(b) = n.geometric_bounds() {
        x.transform(Affine::translate(c.to_vec2()) * Affine::scale(1e-6) * Affine::translate(-b.center().to_vec2()), false);
    }
    x
}

/// Whether `lone` blends to `group` as a group of one member: `lone` is a path, compound path or
/// live shape and `group` is a group with members to pair ([`paired_members`]) that does not clip.
fn stands_in_for_group(lone: &Node, group: &Node) -> bool {
    matches!(lone.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && matches!(&group.kind, NodeKind::Group { clip: false, .. })
        && !paired_members(group).is_empty()
}

/// The indexes of the members of key `n` that a [`member_pairing`] pairs, in stacking order. The
/// steps draw what they make from a hidden member, as they do from a hidden key, so the first
/// member of a group that does not clip is left out when it is art the group keeps to be made
/// again: the original shapes of a Shaper group, or the hidden source image of an Image Trace
/// object, whose view is for the screen only.
fn paired_members(n: &Node) -> Vec<usize> {
    let source = match &n.kind {
        NodeKind::Group { children, clip: false } => {
            let image = |c: &Arc<Node>| !c.visible && matches!(c.kind, NodeKind::Image(_));
            n.extras().shaper.is_some() || (n.extras().trace.is_some() && children.first().is_some_and(image))
        }
        _ => false,
    };
    (usize::from(source)..members_of(n)).collect()
}

/// `n` as the only member of a group with no appearance of its own ([`stands_in_for_group`]).
fn member_group(n: &Node) -> Node {
    Node::group(NodeId(0), vec![Arc::new(n.clone())])
}

/// The members of key `n` in a [`member_pairing`]: its children when it is a group, else `n`.
fn members_of(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Group { children, .. } => children.len(),
        _ => 1,
    }
}

/// Member `i` of key `n` in a [`member_pairing`]: its child `i` when it is a group, else `n`.
fn member_of(n: &Arc<Node>, i: usize) -> Option<&Arc<Node>> {
    match &n.kind {
        NodeKind::Group { children, .. } => children.get(i),
        _ => (i == 0).then_some(n),
    }
}

/// Member `i` of key `n` in a [`member_pairing`], as [`member_of`] finds it.
fn member_node(n: &Node, i: usize) -> Option<&Node> {
    match &n.kind {
        NodeKind::Group { children, .. } => children.get(i).map(Arc::as_ref),
        _ => (i == 0).then_some(n),
    }
}

/// The appearance a step's group takes from key `n` in a [`member_pairing`]: a group's own, or none
/// for a key that stands in for a group of one, whose fills and strokes stay on its member.
fn group_appearance(n: &Node) -> &Appearance {
    static NONE: std::sync::LazyLock<Appearance> = std::sync::LazyLock::new(Appearance::default);
    match &n.kind {
        NodeKind::Group { .. } => &n.appearance,
        _ => &NONE,
    }
}

/// The opacity of the group that holds a key's members: a group's own, and 1 for a path that
/// stands in for a group of one ([`member_group`] wraps it in an opaque group).
fn group_opacity(n: &Node) -> f32 {
    match &n.kind {
        NodeKind::Group { .. } => n.opacity,
        _ => 1.0,
    }
}

/// Pairs of member indexes of two keys, `None` standing for a member that has no counterpart.
type MemberPairs = Vec<(Option<usize>, Option<usize>)>;

/// Whether a member is eligible to pair with several others, subject to the shared weight limit.
/// Paths and compound paths qualify even with a mask. Fallback steps can retain descendants.
/// Text, images, symbol instances, placed documents and meshes qualify only without a mask.
/// Groups and all other kinds are ineligible.
fn is_shareable(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) | NodeKind::Mesh(_) => {
            n.extras().mask.is_none()
        }
        _ => false,
    }
}

/// How keys `a` and `b` blend member by member ([`Shape::Group`]), or `None` when they don't.
/// Two groups that both clip or both don't pair, and clipping groups only with as many children,
/// since each clips its content with its first. A group that does not clip also pairs with a
/// path, compound path or live shape ([`stands_in_for_group`]). Returns whether the steps clip and
/// the pairs of member indexes ([`member_pairs`]).
///
/// A member that is a group or a live object such as a blend, an envelope or a repeat is not
/// shared. Only members allowed by [`is_shareable`] can pair with several others, repeating their
/// geometry in every step. When that would make a step too large or too slow to prepare
/// ([`sharing_fits`]), a path standing in for a group does not pair (the steps are copies
/// of the nearer key), and the members one group has more of grow out of the other group's center
/// instead.
fn member_pairing(a: &Node, b: &Node) -> Option<(bool, MemberPairs)> {
    let (clip, lone) = match (&a.kind, &b.kind) {
        (NodeKind::Group { children: ca, clip: k1 }, NodeKind::Group { children: cb, clip: k2 }) if k1 == k2 && !(*k1 && ca.len() != cb.len()) => {
            (*k1, false)
        }
        _ if stands_in_for_group(a, b) || stands_in_for_group(b, a) => (false, true),
        _ => return None,
    };
    let shared = |n: &Node, i: usize| member_node(n, i).is_some_and(is_shareable);
    let (ma, mb) = (paired_members(a), paired_members(b));
    // Pair the members by their place among those that take part, then name them by their index in
    // their key, which picked starts count through.
    let paired = |share: bool| -> MemberPairs {
        let shares = |n: &Node, m: &[usize], i: usize| share && m.get(i).is_some_and(|&i| shared(n, i));
        member_pairs((ma.len(), mb.len()), |i| shares(a, &ma, i), |j| shares(b, &mb, j))
            .into_iter()
            .map(|(i, j)| (i.and_then(|i| ma.get(i).copied()), j.and_then(|j| mb.get(j).copied())))
            .collect()
    };
    let pairs = paired(true);
    if (ma.len() == mb.len() && !lone) || sharing_fits(a, b, &pairs) {
        Some((clip, pairs))
    } else if lone {
        None
    } else {
        Some((clip, paired(false)))
    }
}

/// The member pairs of two keys as nodes, or `None` when they do not pair member by member. Each
/// step between the keys draws one member for each pair.
pub fn member_pairs_of<'a>(a: &'a Node, b: &'a Node) -> Option<Vec<(Option<&'a Node>, Option<&'a Node>)>> {
    let (_, pairs) = member_pairing(a, b)?;
    Some(pairs.into_iter().map(|(i, j)| (i.and_then(|i| member_node(a, i)), j.and_then(|j| member_node(b, j)))).collect())
}

/// How many times the weight of two keys together ([`weight`]) a step may weigh when members are
/// shared among several pairs ([`member_pairing`]), past [`SMALL_STEP_WEIGHT`].
const MAX_SHARED_WEIGHT: usize = 4;

/// The step weight ([`step_weight`]) that is always small enough to share members, however light
/// the keys are, so a few simple shapes still morph into one path of many anchors. Each pair of
/// keys or nested groups has its own limit, independent of the enclosing group's step weight.
const SMALL_STEP_WEIGHT: usize = 10_000;

/// The step weight limit for sharing members of keys `a` and `b`. Each pair of keys or nested
/// groups is considered on its own, independent of the enclosing group's step weight.
fn shared_weight_limit(a: &Node, b: &Node) -> usize {
    weight(a).saturating_add(weight(b)).saturating_mul(MAX_SHARED_WEIGHT).max(SMALL_STEP_WEIGHT)
}

/// The gradient stops, freeform points, lines, indices and names copied with a paint.
fn paint_weight(p: &Paint) -> usize {
    match p {
        Paint::Gradient(g) => {
            let stops = g
                .gradient
                .stops
                .iter()
                .map(|s| s.swatch.as_ref().map_or(0, String::len))
                .fold(g.gradient.stops.len().saturating_add(g.swatch.as_ref().map_or(0, String::len)), usize::saturating_add);
            g.freeform.as_ref().map_or(stops, |f| {
                f.lines.iter().map(Vec::len).fold(stops.saturating_add(f.points.len()).saturating_add(f.lines.len()), usize::saturating_add)
            })
        }
        Paint::Solid { swatch, .. } => swatch.as_ref().map_or(0, String::len),
        Paint::Pattern { pattern, .. } => pattern.len(),
        Paint::None => 0,
    }
}

/// The variable-length data copied with effect parameters, brush options and trace settings.
fn json_weight(v: &serde_json::Value) -> usize {
    match v {
        serde_json::Value::Array(a) => a.iter().map(json_weight).fold(a.len(), usize::saturating_add),
        serde_json::Value::Object(m) => m.iter().map(|(k, v)| k.len().saturating_add(json_weight(v))).fold(m.len(), usize::saturating_add),
        serde_json::Value::String(s) => s.len(),
        _ => 0,
    }
}

/// The effect rows and their parameter data copied with an appearance.
fn effects_weight(effects: &[crate::Effect]) -> usize {
    effects.iter().map(|e| e.id.len().saturating_add(json_weight(&e.params))).fold(effects.len(), usize::saturating_add)
}

/// The appearance rows and their owned lists copied or interpolated for each member pair.
fn appearance_weight(a: &Appearance) -> usize {
    a.items
        .iter()
        .map(|item| {
            let own = paint_weight(item.paint()).saturating_add(effects_weight(item.effects()));
            match item {
                AppearanceItem::Fill(f) => own.saturating_add(f.plate_source.as_deref().map_or(0, paint_weight)),
                AppearanceItem::Stroke(s) => [
                    own,
                    s.plate_source.as_deref().map_or(0, paint_weight),
                    s.dash.as_ref().map_or(0, |d| d.pattern.len()),
                    s.profile.as_ref().map_or(0, |p| p.points.len()),
                    s.pressure.as_ref().map_or(0, |p| p.points.len()),
                    s.tilt.as_ref().map_or(0, |p| p.points.len()),
                    s.bearing.as_ref().map_or(0, |p| p.points.len()),
                    s.rotation.as_ref().map_or(0, |p| p.points.len()),
                    s.wheel.as_ref().map_or(0, |p| p.points.len()),
                    s.brush.as_ref().map_or(0, String::len),
                    s.brush_options.iter().map(|(k, v)| k.len().saturating_add(json_weight(v))).fold(s.brush_options.len(), usize::saturating_add),
                ]
                .into_iter()
                .fold(0, usize::saturating_add),
            }
        })
        .fold(a.items.len().saturating_add(effects_weight(&a.effects)), usize::saturating_add)
}

/// The variable-length extras copied with a member pair. Group-only graph, shaper, flare,
/// dimension, live paint gaps, objects on path and generated data are excluded because a group or
/// a live object such as a blend, an envelope or a repeat is never shared. Members that copy mask
/// art are also excluded from sharing when masked. Mask art is counted by `weight`. Text wrap
/// has fixed-size options, and mesh ink sources and mounted artwork are shared by Arc.
fn extras_weight(e: &NodeExtras) -> usize {
    let anchors = |p: &PathData| p.subpaths.iter().map(|s| s.anchors.len()).fold(p.subpaths.len(), usize::saturating_add);
    let overrides = e
        .symbol_overrides
        .iter()
        .map(|o| o.path.len().saturating_add(o.fill.as_ref().map_or(0, paint_weight)).saturating_add(o.stroke.as_ref().map_or(0, paint_weight)))
        .fold(e.symbol_overrides.len(), usize::saturating_add);
    let attrs = e.attrs.as_deref().map_or(0, |a| {
        let pairs = |v: &[(String, String)]| v.iter().map(|(k, v)| k.len().saturating_add(v.len())).fold(v.len(), usize::saturating_add);
        [
            a.url.len(),
            a.note.len(),
            pairs(&a.data),
            pairs(&a.events),
            a.classes.iter().map(String::len).fold(a.classes.len(), usize::saturating_add),
            a.svg_id.as_ref().map_or(0, String::len),
            a.foreign
                .iter()
                .map(|f| f.ns.len().saturating_add(f.prefix.len()).saturating_add(f.name.len()).saturating_add(f.value.len()))
                .fold(a.foreign.len(), usize::saturating_add),
            a.tags.iter().map(|t| t.name.len().saturating_add(t.value.len())).fold(a.tags.len(), usize::saturating_add),
        ]
        .into_iter()
        .fold(0, usize::saturating_add)
    });
    [
        overrides,
        e.intertwine.as_deref().map_or(0, anchors),
        e.intertwine_tiers.iter().map(anchors).fold(e.intertwine_tiers.len(), usize::saturating_add),
        e.trace.as_deref().map_or(0, json_weight),
        attrs,
        e.slice.as_deref().map_or(0, |s| {
            [s.name.len(), s.url.len(), s.target.len(), s.message.len(), s.alt.len(), s.text.len(), s.background.len()]
                .into_iter()
                .fold(0, usize::saturating_add)
        }),
        e.perspective.as_deref().map_or(0, |p| p.plane.len()),
        e.colorize.as_deref().map_or(0, paint_weight),
        e.repeater_color.as_deref().map_or(0, paint_weight),
        e.plate_override_strokes.as_deref().map_or(0, |s| s.iter().flatten().map(paint_weight).fold(s.len(), usize::saturating_add)),
        e.plate_stain.as_deref().map_or(0, paint_weight),
        e.plate_repeater_color.as_deref().map_or(0, paint_weight),
        e.color_mask.as_deref().map_or(0, |m| m.key.len().saturating_add(m.from.len()).saturating_add(m.colors.len())),
    ]
    .into_iter()
    .fold(0, usize::saturating_add)
}

/// The owned strings, paint and lists copied with a character style.
fn char_style_weight(s: &crate::text::CharStyle) -> usize {
    [
        paint_weight(&s.fill),
        paint_weight(&s.stroke),
        s.fill_plate_source.as_deref().map_or(0, paint_weight),
        s.stroke_plate_source.as_deref().map_or(0, paint_weight),
        s.stroke_dash.as_ref().map_or(0, |d| d.pattern.len()),
        s.font_family.len(),
        s.font_style.len(),
        s.font_version.as_ref().map_or(0, String::len),
        s.font_postscript.as_ref().map_or(0, String::len),
        s.style_name.as_ref().map_or(0, String::len),
        s.language.as_ref().map_or(0, String::len),
        s.glyph_alternate.as_ref().map_or(0, |g| g.font.len().saturating_add(g.version.len())),
        s.features.iter().map(String::len).fold(s.features.len(), usize::saturating_add),
        s.font_axes.keys().map(String::len).fold(s.font_axes.len(), usize::saturating_add),
    ]
    .into_iter()
    .fold(0, usize::saturating_add)
}

/// The tab stops and owned strings copied with a paragraph style.
fn para_style_weight(s: &crate::text::ParaStyle) -> usize {
    s.tabs.iter().map(|t| t.leader.len()).fold(s.tabs.len().saturating_add(s.style_name.as_ref().map_or(0, String::len)), usize::saturating_add)
}

/// The owned paths, hashes and plate names copied with a file link.
fn link_weight(link: &crate::LinkInfo) -> usize {
    [
        link.path.len(),
        link.relative.as_ref().map_or(0, String::len),
        link.hash.as_ref().map_or(0, String::len),
        link.plate_names.iter().map(|(k, v)| k.len().saturating_add(v.len())).fold(link.plate_names.len(), usize::saturating_add),
        link.absent_plates.iter().map(String::len).fold(link.absent_plates.len(), usize::saturating_add),
    ]
    .into_iter()
    .fold(0, usize::saturating_add)
}

/// The geometry, appearance and extras data `n` holds: objects, path anchors, mesh points, text
/// runs and bytes, including member and opacity mask art, text frames and wrap paths, blend spines
/// and envelope geometry.
fn weight(n: &Node) -> usize {
    let anchors = |p: &PathData| p.subpaths.iter().map(|s| s.anchors.len()).fold(p.subpaths.len(), usize::saturating_add);
    let own = match &n.kind {
        NodeKind::Path { path, live, .. } => anchors(path).saturating_add(live.as_deref().map_or(0, |live| match live {
            LiveShape::Polygon { radii, kinds, .. } | LiveShape::Star { radii, kinds, .. } => radii.len().saturating_add(kinds.len()),
            LiveShape::Path { base, radii, kinds, .. } => anchors(base).saturating_add(radii.len()).saturating_add(kinds.len()),
            _ => 0,
        })),
        NodeKind::Mesh(m) => m.points.iter().map(|p| p.swatch.as_ref().map_or(0, String::len)).fold(m.points.len(), usize::saturating_add),
        NodeKind::SymbolInstance { symbol, .. } => symbol.len(),
        NodeKind::Image(i) => i.key.len().saturating_add(i.link.as_ref().map_or(0, link_weight)),
        NodeKind::PlacedDocument(p) => p.key.len().saturating_add(link_weight(&p.link)),
        NodeKind::Text(t) => {
            let frame = match &t.kind {
                crate::TextKind::Area { frame } | crate::TextKind::OnPath { path: frame, .. } => anchors(frame),
                crate::TextKind::Point => 0,
            };
            let runs = t
                .runs
                .iter()
                .map(|r| r.text.len().saturating_add(char_style_weight(&r.style)).saturating_add(r.inline.as_ref().map_or(0, |a| a.symbol.len())))
                .fold(t.runs.len(), usize::saturating_add);
            let ruby = t.ruby.iter().map(|r| 1usize.saturating_add(r.text.len())).fold(0usize, usize::saturating_add);
            let paras = t.paras.iter().map(para_style_weight).fold(t.paras.len().saturating_add(para_style_weight(&t.para)), usize::saturating_add);
            let own = [
                frame,
                runs,
                ruby,
                paras,
                t.type_path_paint.as_deref().map_or(0, appearance_weight),
                t.list_level_counts.len(),
                t.cached_baselines.len(),
                // FileFonts keeps its runtime resource bindings private.
                t.file_fonts.as_ref().map_or(0, |f| {
                    f.fonts
                        .iter()
                        .map(|f| f.family.len().saturating_add(f.style.len()).saturating_add(f.key.len()))
                        .fold(f.fonts.len(), usize::saturating_add)
                }),
            ]
            .into_iter()
            .fold(0, usize::saturating_add);
            t.wrap.iter().map(|w| anchors(&w.path).saturating_add(w.member_ends.len())).fold(own.saturating_add(t.wrap.len()), usize::saturating_add)
        }
        NodeKind::Blend { spec, .. } => {
            spec.spine.as_ref().map_or(0, anchors).saturating_add(spec.key_anchors.len()).saturating_add(spec.starts.len())
        }
        NodeKind::Repeat(spec) => match &spec.kind {
            crate::RepeatKind::Repeater(grid) => {
                let template =
                    grid.template.as_ref().map_or(0, |t| t.areas().iter().map(|a| a.name.len()).fold(t.areas().len(), usize::saturating_add));
                template.saturating_add(
                    grid.boundary_distortion
                        .as_ref()
                        .map_or(0, |d| effects_weight(&d.effects).saturating_add(d.outline.as_ref().map_or(0, |(p, _)| anchors(p)))),
                )
            }
            _ => 0,
        },
        NodeKind::Envelope { kind, .. } => match &**kind {
            crate::EnvelopeKind::Mesh { points, handles, .. } => points.len().saturating_add(handles.len()),
            crate::EnvelopeKind::TopObject { path, .. } => anchors(path),
            crate::EnvelopeKind::Warp { style, .. } => style.len(),
        },
        _ => 0,
    };
    let mask = n.extras().mask.as_ref().map_or(0, |m| weight(&m.art));
    let own = own
        .saturating_add(mask)
        .saturating_add(appearance_weight(&n.appearance))
        .saturating_add(extras_weight(n.extras()))
        .saturating_add(n.name.as_ref().map_or(0, String::len))
        .saturating_add(1);
    n.children().into_iter().flatten().map(|c| weight(c)).fold(own, usize::saturating_add)
}

/// The pairs a path makes with `n` when it stands in for a group ([`stands_in_for_group`]): one
/// for each member that takes part, at every depth of groups that pair the same way, and one for
/// anything else.
fn fan_out(n: &Node) -> usize {
    let members = paired_members(n);
    match &n.kind {
        NodeKind::Group { clip: false, .. } if !members.is_empty() => {
            members.into_iter().filter_map(|i| member_node(n, i)).map(fan_out).fold(0, usize::saturating_add)
        }
        _ => 1,
    }
}

/// How many segments [`grow_by`] may compare to prepare the shared members of two keys, besides those
/// of the pair that compares the most, which a blend of those two objects alone compares too.
const MAX_SHARED_GROWTH: usize = 50_000_000;

/// Whether the steps between keys `a` and `b`, paired as `pairs` says, are small enough to share
/// members: a step weighs no more than [`shared_weight_limit`], counting the anchors its paths gain
/// ([`PairGrowth`]), and preparing the paths compares no more segments than [`MAX_SHARED_GROWTH`].
fn sharing_fits(a: &Node, b: &Node, pairs: &MemberPairs) -> bool {
    let (weight, limit) = (step_weight(a, b, pairs), shared_weight_limit(a, b));
    if weight > limit {
        return false;
    }
    // Each contour counted here is part of `weight`, so this takes no longer than the limit allows.
    let mut growth = PairGrowth::default();
    for &(i, j) in pairs {
        if let (Some(x), Some(y)) = (i.and_then(|i| member_node(a, i)), j.and_then(|j| member_node(b, j))) {
            growth.add(x, y);
        }
    }
    weight.saturating_add(growth.anchors) <= limit && growth.work.saturating_sub(growth.largest) <= MAX_SHARED_GROWTH
}

/// What [`PathPair`] adds to the paths of members that blend to each other.
#[derive(Default)]
struct PairGrowth {
    /// Anchors the steps hold beyond those of the two members, as when an open contour runs out
    /// and back to pair with a closed one.
    anchors: usize,
    /// Segments [`grow_by`] compares to give paired contours as many anchors as each other: every
    /// segment of the shorter one for each anchor it gains.
    work: usize,
    /// The largest share of `work` from one pair.
    largest: usize,
}

impl PairGrowth {
    /// Count the paths that members `x` and `y` pair, at every depth where one of them stands in
    /// for a group ([`stands_in_for_group`]).
    fn add(&mut self, x: &Node, y: &Node) {
        if stands_in_for_group(y, x) {
            paired_members(x).into_iter().filter_map(|i| member_node(x, i)).for_each(|m| self.add(m, y));
        } else if stands_in_for_group(x, y) {
            paired_members(y).into_iter().filter_map(|j| member_node(y, j)).for_each(|m| self.add(x, m));
        } else {
            let (mut ps, mut qs) = match (&x.kind, &y.kind) {
                // The frames of two area type members blend as paths ([`lerp_text`]).
                (NodeKind::Text(p), NodeKind::Text(q)) => match (&p.kind, &q.kind) {
                    (crate::TextKind::Area { frame: p }, crate::TextKind::Area { frame: q }) => {
                        (p.subpaths.iter().collect(), q.subpaths.iter().collect())
                    }
                    _ => return,
                },
                _ => (contours(x), contours(y)),
            };
            // A key that is a single point pairs with one contour, as [`Lerp::new`] keeps it.
            match (is_point_key(x), is_point_key(y)) {
                (true, false) => ps.truncate(1),
                (false, true) => qs.truncate(1),
                _ => {}
            }
            let mut work = 0usize;
            for (p, q) in ps.into_iter().zip(qs) {
                let folds = p.closed != q.closed && [p, q].iter().all(|c| c.anchors.len() > 1 && point_of(c).is_none());
                // A contour's anchors and segments once it is folded ([`out_and_back`]).
                let sizes = |c: &SubPath| {
                    let n = c.anchors.len();
                    if folds && !c.closed { (2 * n - 2, 2 * n - 2) } else { (n, c.segment_count()) }
                };
                let (p_size, q_size) = (sizes(p), sizes(q));
                let (short, long) = if p_size.0 < q_size.0 { (p_size, q_size) } else { (q_size, p_size) };
                self.anchors = self.anchors.saturating_add(long.0.saturating_sub(p.anchors.len().saturating_add(q.anchors.len())));
                // `grow_by` adds at most 20,000 anchors.
                work = work.saturating_add(short.1.saturating_mul((long.0 - short.0).min(20_000)));
            }
            self.work = self.work.saturating_add(work);
            self.largest = self.largest.max(work);
        }
    }
}

/// The contours of path or compound path `n` in the order [`node_path`] lists them; none for
/// anything else.
fn contours(n: &Node) -> Vec<&SubPath> {
    match &n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().collect(),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).flat_map(|p| &p.subpaths).collect(),
        _ => Vec::new(),
    }
}

/// Measurements cached for each member before estimating the weight of its pairs.
struct MemberMeasure {
    /// The member's owned data weight.
    weight: usize,
    /// The number of pairs it makes with a path standing in for a group.
    fan_out: usize,
    /// For text members, the run count and largest character style weight.
    text: Option<(usize, usize)>,
}

/// The combined weight of two members, allowing every run of either text to copy styles from
/// both keys ([`lerp_text`]).
fn pair_weight(x: &MemberMeasure, y: &MemberMeasure) -> usize {
    let base = x.weight.saturating_add(y.weight);
    match (x.text, y.text) {
        (Some((nx, sx)), Some((ny, sy))) => base.saturating_add(nx.saturating_add(ny).saturating_mul(sx.saturating_add(sy))),
        _ => base,
    }
}

/// An estimate of what one step between keys `a` and `b`, paired as `pairs` says, weighs
/// ([`weight`]): the fills and strokes of both keys' groups, both members of each pair, a path
/// standing in for a group once for each pair it makes there ([`fan_out`]), repeated text styles
/// ([`pair_weight`]), and a member with no counterpart once.
fn step_weight(a: &Node, b: &Node, pairs: &MemberPairs) -> usize {
    // Each member is measured once, however many pairs it is in.
    let measure = |n: &Node| -> Vec<MemberMeasure> {
        (0..members_of(n))
            .filter_map(|i| member_node(n, i))
            .map(|m| MemberMeasure {
                weight: weight(m),
                fan_out: fan_out(m),
                text: match &m.kind {
                    NodeKind::Text(t) => Some((t.runs.len(), t.runs.iter().map(|r| char_style_weight(&r.style)).max().unwrap_or(0))),
                    _ => None,
                },
            })
            .collect()
    };
    let (ma, mb) = (measure(a), measure(b));
    let rows = |n: &Node| appearance_weight(group_appearance(n));
    pairs
        .iter()
        .map(|&(i, j)| match (i.and_then(|i| Some((member_node(a, i)?, ma.get(i)?))), j.and_then(|j| Some((member_node(b, j)?, mb.get(j)?)))) {
            (Some((x, mx)), Some((y, my))) => {
                if stands_in_for_group(y, x) {
                    mx.fan_out.saturating_mul(my.weight).saturating_add(mx.weight)
                } else if stands_in_for_group(x, y) {
                    my.fan_out.saturating_mul(mx.weight).saturating_add(my.weight)
                } else {
                    pair_weight(mx, my)
                }
            }
            (Some((_, m)), None) | (None, Some((_, m))) => m.weight,
            (None, None) => 0,
        })
        .fold(1usize.saturating_add(rows(a)).saturating_add(rows(b)), usize::saturating_add)
}

/// The pairs of member indexes that steps between keys of `counts` members interpolate, in the
/// stacking order of the longer key. Members at the same index pair. The members only the longer
/// key has pair with the shorter key's members in turn from its first (member `i` with member `i`
/// modulo the shorter count), so each morphs into one of them. A group or a live object such as a
/// blend, an envelope or a repeat is not shared that way, since pairing it with several members
/// would repeat its own members in every step. When `shared_a` or `shared_b` disallows sharing,
/// the member whose turn falls on such an object pairs with `None`, as it does when the shorter
/// key has no members. Position and size take no part, so a moved or scaled key pairs the same way.
fn member_pairs(counts: (usize, usize), shared_a: impl Fn(usize) -> bool, shared_b: impl Fn(usize) -> bool) -> MemberPairs {
    let (na, nb) = counts;
    let turn = |i: usize, n: usize, shared: &dyn Fn(usize) -> bool| i.checked_rem(n).filter(|&j| shared(j));
    (0..na.max(nb)).map(|i| (if i < na { Some(i) } else { turn(i, na, &shared_a) }, if i < nb { Some(i) } else { turn(i, nb, &shared_b) })).collect()
}

/// Whether path or compound path `n` draws one point: it has a subpath, and every subpath sits at
/// the same point ([`point_of`]), as a one-click path does.
fn is_point_key(n: &Node) -> bool {
    let mut points = contours(n).into_iter().map(point_of);
    match points.next() {
        Some(Some(first)) => points.all(|p| p == Some(first)),
        _ => false,
    }
}

/// Whether a non-point key supplies the appearance stack for a point key via [`paint_like`].
fn supplies_point_paint(shape: &Node) -> bool {
    matches!(shape.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
}

/// A conservative box for the reach of steps near single point keys ([`is_point_key`]).
/// Keys that blend member by member pair as [`member_pairing`] pairs them, a path that stands in
/// for a group of one adding no strokes of its own at the group level. Each member pair inherits the sum of the reaches of the strokes that
/// the steps of the enclosing paired groups draw ([`step_stroke_reach`]), since a group's strokes
/// can paint around a member's own painted box. Clipping paths are measured unclipped; content
/// pairs count only inside the box of the two clipping paths. Every step of a pair lies inside the
/// box of the two objects' geometric boxes, so when exactly one object is a point, that box grows
/// by the inherited reach plus the reach of the strokes the steps draw. For a path or compound
/// path paired with the point, those are the other key's strokes, interpolated with the point's
/// painted strokes that [`paint_like`] pairs with them. For any other kind paired with the point,
/// the step reach adds the interpolated reach of the two roots' own strokes to the widest stroke
/// outset in either subtree, including text strokes and, when `symbols` is supplied, symbol art.
/// A copied group's own strokes can paint around a member's already stroked visual box. When both
/// objects are points, the box grows by the inherited reach plus the reach of the strokes their
/// steps draw, or the pair contributes nothing when that reach is zero. When neither object is a
/// point, the pair counts only when its interpolated strokes, or those of an enclosing group, can
/// reach past both keys' own, as a narrow stroke against a wide one with a thin width profile does
/// halfway.
pub(crate) fn point_pair_reach(a: &Arc<Node>, b: &Arc<Node>, symbols: Option<&crate::SymbolBoxes>) -> Option<Rect> {
    point_pair_reach_with(a, b, symbols, (0.0, false), &Node::geometric_bounds).0
}

/// How far a stroke interpolated between `x` and `y` by [`lerp_stroke`] can paint from its path,
/// at any step: the weight, width profile, miter limit and arrowhead scale each interpolate on
/// their own and the join, cap, alignment and arrowheads come from either stroke, so the reach is
/// that of the widest weight, the widest profile, the largest miter limit and the largest
/// arrowhead scale together, with the join, cap, alignment and arrowheads of each stroke in turn.
/// The largest scale of either end applies to both ends, since a key turned to run the other way
/// swaps its arrowheads and their scales ([`reorient_strokes`]). Two equal strokes with the same
/// scale at both ends reach as far as either ([`StrokeLayer::reach`]).
fn lerp_stroke_reach(x: &StrokeLayer, y: &StrokeLayer) -> f64 {
    let scale = x.arrow_scale.0.max(x.arrow_scale.1).max(y.arrow_scale.0).max(y.arrow_scale.1);
    let widest = |own: &StrokeLayer| {
        let mut s = own.clone();
        s.width = x.width.max(y.width);
        s.miter_limit = x.miter_limit.max(y.miter_limit);
        s.arrow_scale = (scale, scale);
        s.profile = if x.profile_max() >= y.profile_max() { x.profile.clone() } else { y.profile.clone() };
        s.join = if x.join == LineJoin::Miter || y.join == LineJoin::Miter { LineJoin::Miter } else { own.join };
        s.cap = if x.cap == LineCap::Square || y.cap == LineCap::Square { LineCap::Square } else { own.cap };
        s.reach()
    };
    widest(x).max(widest(y))
}

/// How far the strokes of the steps between appearances `a` and `b` ([`lerp_appearance`]) can
/// paint from their paths. Stacks of the same structure interpolate row by row, so each pair of
/// stroke rows reaches as far as [`lerp_stroke_reach`] says; a pair of rows that no step paints
/// ([`never_paints`]) adds nothing. Other stacks keep the nearer key's rows and interpolate only
/// the top stroke. Two top strokes can extend the reach beyond either key's painted rows. A top
/// stroke against no stroke paint is either drawn as it is at a reduced weight or not drawn at all,
/// so its own reach is enough.
fn step_stroke_reach(a: &Appearance, b: &Appearance) -> f64 {
    let same = a.items.len() == b.items.len()
        && a.items.iter().zip(&b.items).all(|(x, y)| {
            matches!((x, y), (AppearanceItem::Fill(_), AppearanceItem::Fill(_)) | (AppearanceItem::Stroke(_), AppearanceItem::Stroke(_)))
        });
    if same {
        return a
            .items
            .iter()
            .zip(&b.items)
            .filter_map(|(x, y)| match (x, y) {
                (AppearanceItem::Stroke(sx), AppearanceItem::Stroke(sy)) if !never_paints(sx, sy) => Some(lerp_stroke_reach(sx, sy)),
                _ => None,
            })
            .fold(0.0, f64::max);
    }
    // The steps keep the nearer key's other rows as they are, so only the rows that paint count.
    let own = painted_stroke_reach(a).max(painted_stroke_reach(b));
    if a.stroke_paint().is_none() && b.stroke_paint().is_none() {
        return own;
    }
    let top = match (a.stroke(), b.stroke()) {
        (Some(x), Some(y)) if !never_paints(x, y) => lerp_stroke_reach(x, y),
        _ => 0.0,
    };
    own.max(top)
}

/// How far the strokes of appearance `ap` that paint reach from their path.
fn painted_stroke_reach(ap: &Appearance) -> f64 {
    ap.items.iter().filter(|i| paints(i)).filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.reach()) } else { None }).fold(0.0, f64::max)
}

/// Whether no stroke interpolated between `x` and `y` ([`lerp_stroke`]) paints: both are hidden
/// (a step copies the nearer key's visibility), both have no paint, or both have no weight or no
/// opacity, so the interpolated value has none either.
fn never_paints(x: &StrokeLayer, y: &StrokeLayer) -> bool {
    (!x.visible && !y.visible)
        || (x.paint.is_none() && y.paint.is_none())
        || (x.width <= 0.0 && y.width <= 0.0)
        || (x.opacity <= 0.0 && y.opacity <= 0.0)
}

/// The widest a step of a pair with a single point key ([`is_point_key`]), or of one whose strokes
/// reach past both keys' own, paints past its shape, at any depth of paired groups: the largest
/// amount by which [`point_pair_reach`] grows a box. Content whose reach misses the clipping masks'
/// bounds contributes no padding. 0 when there is no such pair.
pub(crate) fn point_pair_pad(a: &Arc<Node>, b: &Arc<Node>, symbols: Option<&crate::SymbolBoxes>) -> f64 {
    point_pair_reach_with(a, b, symbols, (0.0, false), &Node::geometric_bounds).1
}

/// Combine measured keys, interpolated point strokes, and a spine in the same measuring frame. The paint
/// of the keys reaches `outset` past them there.
pub(crate) fn visual_bounds(
    keys: &[Arc<Node>],
    spine: Option<Rect>,
    bounds: Option<Rect>,
    mut outset: f64,
    symbols: Option<&crate::SymbolBoxes>,
    measure: impl Fn(&Node) -> Option<Rect>,
) -> Option<Rect> {
    let bounds = keys.windows(2).fold(bounds, |acc, pair| {
        let (reach, pad) = point_pair_reach_with(&pair[0], &pair[1], symbols, (0.0, false), &measure);
        outset = outset.max(pad);
        craft_geom::union_opt(acc, reach)
    });
    craft_geom::union_opt(bounds, spine.map(|r| r.inflate(outset, outset)))
}

/// For a pair whose enclosing paired groups' strokes reach `extra`, return the step bounds and the
/// largest amount it grows a box by ([`point_pair_pad`]). `outgrown` says whether the strokes of
/// one of those groups reach past both its keys' own, or paint steps of a hidden member
/// or a guide.
fn point_pair_reach_with(
    a: &Arc<Node>,
    b: &Arc<Node>,
    symbols: Option<&crate::SymbolBoxes>,
    (extra, outgrown): (f64, bool),
    measure: &impl Fn(&Node) -> Option<Rect>,
) -> (Option<Rect>, f64) {
    // Whether the strokes of steps between `x` and `y`, which reach `step`, reach past both their own.
    let outgrows = |step: f64, x: &Appearance, y: &Appearance| {
        // An inside stroke may reach as far as an open stroke in the conservative
        // estimate, but its closed key's measured bounds have no outside stroke.
        // A step with the other key's alignment can therefore exceed both key boxes.
        let strokes = || x.painted_strokes().chain(y.painted_strokes());
        step > painted_stroke_reach(x).max(painted_stroke_reach(y))
            || (strokes().any(|s| s.align == crate::StrokeAlign::Inside) && strokes().any(|s| s.align != crate::StrokeAlign::Inside))
    };
    match member_pairing(a, b) {
        Some((clip, pairs)) => {
            let (ga, gb) = (group_appearance(a), group_appearance(b));
            let step = step_stroke_reach(ga, gb);
            let extra = (extra + step, outgrown || outgrows(step, ga, gb));
            let reach = |skip: usize| {
                pairs.iter().skip(skip).fold((None, 0.0f64), |(acc, pad), pair| {
                    let (Some(x), Some(y)) = (pair.0.and_then(|i| member_of(a, i)), pair.1.and_then(|i| member_of(b, i))) else {
                        return (acc, pad);
                    };
                    // The strokes of these groups paint the steps of a hidden member or a guide, not
                    // the member.
                    let shown = extra.0 > 0.0 && [x, y].iter().any(|n| !n.visible || n.is_guide());
                    let (r, p) = point_pair_reach_with(x, y, symbols, (extra.0, extra.1 || shown), measure);
                    (craft_geom::union_opt(acc, r), pad.max(p))
                })
            };
            if !clip {
                return reach(0);
            }
            let (Some(ma), Some(mb)) = (member_of(a, 0), member_of(b, 0)) else { return (None, 0.0) };
            let masks = craft_geom::union_opt(measure(ma), measure(mb));
            let (content, content_pad) = reach(1);
            let content = content.zip(masks).map(|(r, m)| Rect::new(r.x0.max(m.x0), r.y0.max(m.y0), r.x1.min(m.x1), r.y1.min(m.y1)));
            let content = content.filter(|r| r.x0 <= r.x1 && r.y0 <= r.y1);
            let (mask, mask_pad) = point_pair_reach_with(ma, mb, symbols, extra, measure);
            (craft_geom::union_opt(mask, content), content.map_or(mask_pad, |_| mask_pad.max(content_pad)))
        }
        _ => {
            let reach = |point: &Node, shape: &Node| {
                if supplies_point_paint(shape) {
                    let mut painted = (*point.appearance).clone();
                    paint_like(&mut painted, &shape.appearance, None);
                    step_stroke_reach(&painted, &shape.appearance)
                } else {
                    let own = step_stroke_reach(&point.appearance, &shape.appearance);
                    own + crate::live::max_outset(&[a.clone(), b.clone()], symbols)
                }
            };
            let both = || craft_geom::union_opt(measure(a), measure(b));
            match (is_point_key(a), is_point_key(b)) {
                (true, false) => {
                    let o = extra + reach(a, b);
                    (both().map(|r| r.inflate(o, o)), o)
                }
                (false, true) => {
                    let o = extra + reach(b, a);
                    (both().map(|r| r.inflate(o, o)), o)
                }
                (true, true) => {
                    let o = extra + step_stroke_reach(&a.appearance, &b.appearance);
                    (both().filter(|_| o > 0.0).map(|r| r.inflate(o, o)), o)
                }
                (false, false) => {
                    let step = step_stroke_reach(&a.appearance, &b.appearance);
                    if !outgrown && !outgrows(step, &a.appearance, &b.appearance) {
                        return (None, 0.0);
                    }
                    let paths = supplies_point_paint(a) && supplies_point_paint(b);
                    let inner = if paths { 0.0 } else { crate::live::max_outset(&[a.clone(), b.clone()], symbols) };
                    let o = extra + step + inner;
                    (both().map(|r| r.inflate(o, o)), o)
                }
            }
        }
    }
}

/// Whether appearance item `i` draws: shown, with a paint other than none and an opacity above 0,
/// and for a stroke a weight above 0 (as [`Appearance::has_drawn_fill`] and
/// [`Appearance::has_drawn_stroke`] count them).
fn paints(i: &AppearanceItem) -> bool {
    draws_with(i, i.paint())
}

/// [`paints`] by the paint the item was given ([`item_source`]): the items that draw in the
/// composite, those a separation plate cleared included.
fn paints_in_composite(i: &AppearanceItem) -> bool {
    draws_with(i, item_source(i))
}

/// Whether appearance item `i` would draw with `paint` as its paint ([`paints`]).
fn draws_with(i: &AppearanceItem, paint: &Paint) -> bool {
    i.visible()
        && !paint.is_none()
        && i.opacity() > 0.0
        && match i {
            AppearanceItem::Stroke(s) => s.width > 0.0,
            _ => true,
        }
}

/// Pairs of `(shape slot, point item)` indexes for the rows `painted` accepts ([`paints`], or
/// [`paints_in_composite`]), matching fills and strokes in order.
fn point_paint_pairs(point: &Appearance, shape: &Appearance, painted: fn(&AppearanceItem) -> bool) -> impl Iterator<Item = (usize, usize)> {
    let painted_point_items = point.items.iter().enumerate().filter(move |(_, item)| painted(item));
    let mut fills = painted_point_items.clone().filter(|(_, item)| item.is_fill());
    let mut strokes = painted_point_items.filter(|(_, item)| !item.is_fill());
    shape.items.iter().enumerate().filter(move |(_, item)| painted(item)).filter_map(move |(slot, item)| {
        let (index, _) = if item.is_fill() { fills.next() } else { strokes.next() }?;
        Some((slot, index))
    })
}

/// The appearance of a key that is a single point (`point`) made to show what the other key
/// (`shape`) shows: `point` takes `shape`'s fills and strokes, so a stroked shape blends to a point
/// in stroked steps and none of them gains the point's fill. Where both keys paint fills (or
/// strokes), the point's painted ones replace `shape`'s painted ones in order (its first painted
/// stroke the first painted stroke of `shape`, and so on), so their colors and weights still
/// interpolate. A replaced stroke's end arrowhead goes on the subpath that `shape`'s stroke names,
/// because the steps have `shape`'s contours. With the `boxes` of the shape and of the point, the
/// gradients `point` takes are moved onto it.
fn paint_like(point: &mut Appearance, shape: &Appearance, boxes: Option<(Rect, Rect)>) {
    let mut taken = shape.clone();
    if let Some((from, to)) = boxes {
        taken.refit_gradients(from, to);
    }
    for (slot, index) in point_paint_pairs(point, shape, paints) {
        taken.items[slot] = point.items[index].clone();
        if let (AppearanceItem::Stroke(own), AppearanceItem::Stroke(replaced)) = (&mut taken.items[slot], &shape.items[slot]) {
            own.end_arrow_subpath = replaced.end_arrow_subpath;
        }
    }
    point.items = taken.items;
}

/// Whether a fill or stroke of `ap` needs the steps' boxes ([`needs_boxes`]).
fn appearance_needs_boxes(ap: &Appearance) -> bool {
    ap.items.iter().any(|item| {
        needs_boxes(item.paint())
            || match item {
                AppearanceItem::Fill(f) => f.plate_source.as_deref().is_some_and(needs_boxes),
                AppearanceItem::Stroke(s) => s.plate_source.as_deref().is_some_and(needs_boxes),
            }
    })
}

fn center_of(n: &Node) -> Point {
    n.geometric_bounds().map(|b| b.center()).unwrap_or_default()
}

/// One path member ID per contour, in the order [`node_path`] flattens them.
fn contour_members(n: &Node) -> Vec<NodeId> {
    match &n.kind {
        NodeKind::Path { path, .. } => vec![n.id; path.subpaths.len()],
        NodeKind::Compound { children, .. } => children
            .iter()
            .filter_map(|c| c.path_data().map(|path| (c.id, path.subpaths.len())))
            .flat_map(|(id, count)| std::iter::repeat_n(id, count))
            .collect(),
        _ => vec![],
    }
}

impl Lerp {
    /// How much this prepared pair holds: the [`weight`] of its keys, a group's members as they were
    /// prepared, and the anchors and width samples matched between them, with 64 for the rest
    /// of each pair of objects in it.
    fn held_points(&self) -> usize {
        let (keys, shape) = match &self.shape {
            Shape::Group { children, .. } => {
                let members = |n: &Node| n.children().into_iter().flatten().map(|c| weight(c)).fold(0, usize::saturating_add);
                let own = |n: &Node| weight(n).saturating_sub(members(n));
                ([&self.a, &self.b].map(own), children.iter().map(Self::held_points).fold(0, usize::saturating_add))
            }
            Shape::Path { pair, .. } => ([&self.a, &self.b].map(weight), pair.a.iter().chain(&pair.b).map(|sp| sp.anchors.len()).sum()),
            _ => ([&self.a, &self.b].map(weight), 0),
        };
        let samples = self.profiles.iter().flatten().map(|p| p.samples.len()).sum::<usize>();
        keys.into_iter().chain([shape, samples]).fold(64, usize::saturating_add)
    }

    /// Objects a generated step carries from the nearer key, including descendant masks, and its
    /// anchors where the placement budget counts them ([`crate::live::placement_counts_anchors`]).
    fn step_objects(&self, first: bool) -> usize {
        let base = if first { &self.a } else { &self.b };
        let counts_anchors = crate::live::placement_counts_anchors();
        match &self.shape {
            Shape::Group { children, .. } => children.iter().fold(1usize, |n, c| n.saturating_add(c.step_objects(first))),
            Shape::Path { pair, members, .. } => {
                let compound = members.as_ref().filter(|_| pair.len() > 1).map_or(0, |(a, b)| {
                    let counts = if first { a } else { b };
                    if compound_counts_fit(counts, pair.len()) { counts.len() } else { pair.len() }
                });
                let anchors = if counts_anchors { pair.a.iter().map(|sp| sp.anchors.len()).sum() } else { 0 };
                1 + compound + anchors
            }
            // A rectangle has two anchors at each corner at most.
            Shape::LiveRect(_) if counts_anchors => 1 + 8,
            // Each step is a copy of the nearer key. Area type takes a frame matched between both.
            Shape::Placed | Shape::Mesh if counts_anchors => {
                let own = base.own_anchors().saturating_add(1);
                let frame = |n: &Node| match &n.kind {
                    NodeKind::Text(t) => match &t.kind {
                        crate::TextKind::Area { frame } => Some(frame.clone()),
                        _ => None,
                    },
                    _ => None,
                };
                match (frame(&self.a), frame(&self.b), frame(base)) {
                    (Some(a), Some(b), Some(kept)) => {
                        let matched = PathPair::new(&a, &b, (None, None)).a.iter().map(|sp| sp.anchors.len()).fold(0, usize::saturating_add);
                        own.saturating_sub(kept.anchor_count()).saturating_add(matched)
                    }
                    _ => own,
                }
            }
            Shape::Other => {
                let mask = base.extras().mask.as_ref().map_or(0, |m| crate::live::placement_size(&m.art));
                // A step of a path does not keep the uncut outline of its live corners.
                let uncut = match &base.kind {
                    NodeKind::Path { live: Some(live), .. } if counts_anchors => match &**live {
                        LiveShape::Path { base, .. } => base.anchor_count(),
                        _ => 0,
                    },
                    _ => 0,
                };
                crate::live::placement_size(base) - mask - uncut
            }
            _ => 1,
        }
    }

    /// Prepare `a` → `b`; `starts` as in [`PathPair::new`].
    pub fn new(a: &Node, b: &Node, starts: (Option<usize>, Option<usize>)) -> Self {
        Self::matched(a, b, starts, false, &mut Matcher::default())
    }

    /// [`Self::new`], with the closed contours' starts from `matcher`. Inside a group, record
    /// which path members were paired so a reorder invalidates the layout.
    fn matched(a: &Node, b: &Node, starts: (Option<usize>, Option<usize>), in_group: bool, matcher: &mut Matcher<'_>) -> Self {
        // A path blended to a group is the only member of a group with no paint of its own, so the
        // steps are groups whose members morph into it.
        let pairing = member_pairing(a, b);
        if pairing.is_some() && stands_in_for_group(b, a) {
            return Self::matched(a, &member_group(b), starts, in_group, matcher);
        }
        if pairing.is_some() && stands_in_for_group(a, b) {
            return Self::matched(&member_group(a), b, starts, in_group, matcher);
        }
        let mut shape = match (&a.kind, &b.kind, pairing) {
            (NodeKind::Group { children: ca, .. }, NodeKind::Group { children: cb, .. }, Some((clip, pairs))) => {
                let (oa, ob) = (center_of(a), center_of(b));
                // A start goes to the child holding it, counted in that child.
                let (sa, sb) = (child_start(ca, starts.0), child_start(cb, starts.1));
                let at = |s: Option<(usize, usize)>, i: usize| s.filter(|s| s.0 == i).map(|s| s.1);
                let children = pairs
                    .into_iter()
                    .filter_map(|pair| match (pair.0.and_then(|i| ca.get(i).map(|x| (i, x))), pair.1.and_then(|j| cb.get(j).map(|y| (j, y)))) {
                        (Some((i, x)), Some((j, y))) => Some(Lerp::matched(x, y, (at(sa, i), at(sb, j)), true, matcher)),
                        // No member of the other group is left to pair with.
                        (Some((i, x)), None) => Some(Lerp::matched(x, &collapsed(x, ob), (at(sa, i), at(sa, i)), true, matcher)),
                        (None, Some((j, y))) => Some(Lerp::matched(&collapsed(y, oa), y, (at(sb, j), at(sb, j)), true, matcher)),
                        (None, None) => None,
                    })
                    .collect();
                Shape::Group { children, clip }
            }
            (NodeKind::Mesh(ma), NodeKind::Mesh(mb), _) if ma.rows == mb.rows && ma.cols == mb.cols && ma.points.len() == mb.points.len() => {
                Shape::Mesh
            }
            (NodeKind::Text(_), NodeKind::Text(_), _)
            | (NodeKind::SymbolInstance { .. }, NodeKind::SymbolInstance { .. }, _)
            | (NodeKind::Image(_), NodeKind::Image(_), _)
            | (NodeKind::PlacedDocument(_), NodeKind::PlacedDocument(_), _) => Shape::Placed,
            // A clicked start point asks for anchors to be paired, and a point key blended to a key
            // that is not one takes that key's paint; the path route does both.
            (NodeKind::Path { live: Some(la), .. }, NodeKind::Path { live: Some(lb), .. }, _)
                if starts == (None, None)
                    && is_point_key(a) == is_point_key(b)
                    && let Some(parts) = live_rect_pair(la, lb) =>
            {
                Shape::LiveRect(Box::new(parts))
            }
            _ => match (node_path(a), node_path(b)) {
                (Some((mut pa, ra, ma)), Some((mut pb, rb, mb))) => {
                    // A key that is a single point, blended to one that is not, keeps one of its
                    // contours, so the steps hold the other key's contours and no extra collapsed ones.
                    match (is_point_key(a), is_point_key(b)) {
                        (true, false) => pa.subpaths.truncate(1),
                        (false, true) => pb.subpaths.truncate(1),
                        _ => {}
                    }
                    let total = pa.subpaths.len().max(pb.subpaths.len());
                    let compatible = |node: &Node, own: usize| {
                        let heads = node
                            .appearance
                            .items
                            .iter()
                            .filter_map(|item| match item {
                                AppearanceItem::Stroke(stroke) => Some(stroke),
                                _ => None,
                            })
                            .fold((false, false), |(start, end), stroke| (start || stroke.start_arrow.is_some(), end || stroke.end_arrow.is_some()));
                        if !heads.0 || !heads.1 || own >= total {
                            return true;
                        }
                        let grouped_together = ma.is_some()
                            && mb.is_some()
                            && [ma.as_ref(), mb.as_ref()]
                                .into_iter()
                                .flatten()
                                .any(|counts| counts.len() > 1 && counts.iter().sum::<usize>() == total && !counts.contains(&0) && counts[0] >= own);
                        own > 1 && !grouped_together
                    };
                    let (la, lb) = (starts.0.and_then(|s| locate(&pa, s)), starts.1.and_then(|s| locate(&pb, s)));
                    let open_turns = open_key_turns(&pa, &pb, la, lb).map(|(ta, tb)| {
                        // Only an automatically reversed key needs these guards. An explicit
                        // endpoint pick sets its own key's direction, never the other's safety.
                        let allow = |turn: bool, node: &Node, path: &PathData, pick| {
                            turn && (picked_open_end(path, pick).is_some()
                                || (compatible(node, path.subpaths.len())
                                    && end_arrowheads_allow_turn(node, path)
                                    && exact_dashes_allow_turn(node, path)))
                        };
                        (allow(ta, a, &pa, la), allow(tb, b, &pb, lb))
                    });
                    // Members of groups and compound paths can be reordered without changing the
                    // layout, so the contours record which member they came from.
                    let compound = |n: &Node| matches!(n.kind, NodeKind::Compound { .. });
                    let contour_members = (in_group || compound(a) || compound(b)).then(|| {
                        let mut ids = [contour_members(a), contour_members(b)];
                        ids[0].truncate(pa.subpaths.len());
                        ids[1].truncate(pb.subpaths.len());
                        ids
                    });
                    Shape::Path {
                        pair: Box::new(PathPair::with_open_turns(&pa, &pb, starts, open_turns, contour_members, matcher)),
                        rules: (ra, rb),
                        members: ma.zip(mb),
                    }
                }
                _ => Shape::Other,
            },
        };
        let (mut a, mut b) = (a.clone(), b.clone());
        if matches!(shape, Shape::Other) {
            // Fallback steps transform a key copy and draw it without its root mask.
            a.extras_mut().mask = None;
            b.extras_mut().mask = None;
        }
        let boxes = (appearance_needs_boxes(&a.appearance) || appearance_needs_boxes(&b.appearance))
            .then(|| a.flat_geometric_bounds().zip(b.flat_geometric_bounds()))
            .flatten();
        let mut closure = (StrokeClosure::of(&a), StrokeClosure::of(&b));
        let mut heads_from = None;
        let mut painted_by = only_painter(&a.appearance, &b.appearance);
        let mut fold_profiles = None;
        if let Shape::Path { pair, rules, members } = &mut shape {
            pair.keep_dashes(&a, &b);
            reorient_strokes(&mut a, pair.orient.0);
            reorient_strokes(&mut b, pair.orient.1);
            fold_profiles = pair.align_fold(&mut a, &mut b);
            // A key that is a single point has no area or contours of its own: the steps are plain
            // paths that show the other key's fills and strokes with its fill rule, and their
            // arrowheads go on that key's contours.
            let points = (is_point_key(&a), is_point_key(&b));
            if points.0 || points.1 {
                *members = None;
            }
            heads_from = match points {
                (true, false) => {
                    if closure.0 == StrokeClosure::Open {
                        clear_profile_start(&mut a.appearance);
                    }
                    painted_by = point_paint_pairs(&a.appearance, &b.appearance, paints_in_composite).next().is_none().then_some(Side::B);
                    paint_like(&mut a.appearance, &b.appearance, boxes.map(|(a, b)| (b, a)));
                    closure.0 = closure.1;
                    rules.0 = rules.1;
                    Some(Side::B)
                }
                (false, true) => {
                    if closure.1 == StrokeClosure::Open {
                        clear_profile_start(&mut b.appearance);
                    }
                    painted_by = point_paint_pairs(&b.appearance, &a.appearance, paints_in_composite).next().is_none().then_some(Side::A);
                    paint_like(&mut b.appearance, &a.appearance, boxes);
                    closure.1 = closure.0;
                    rules.1 = rules.0;
                    Some(Side::A)
                }
                _ => None,
            };
        }
        let profiles = fold_profiles
            .unwrap_or_else(|| prepare_appearance_profiles(&a.appearance, &b.appearance, |x, y, _| prepare_stroke_profile(x, y, closure)));
        Self { a, b, closure, shape, heads_from, painted_by, profiles, boxes, rings: None, stroke_edges: false }
    }

    /// With `on`, a stroke of a step between two closed paths or compound paths whose strokes have
    /// different alignments reaches from its path as far inside as lies evenly between the two
    /// keys' reaches inside, and as far outside as lies evenly between their reaches outside
    /// ([`split_reaches`] draws it, and [`blends_edges`] lists what the two strokes need). Strokes
    /// pair as in [`lerp_appearance`]. Other strokes, and every stroke with `on` false, take the
    /// nearer key's alignment. So do the strokes of a pair with an open contour, of a pair with
    /// effects on a key or on one of its rows, of a pair whose width profiles are long enough to
    /// count toward the step limit ([`profile_weight`]), and of a pair that steps as rings
    /// ([`Self::with_rings`]). Members of groups follow the same rule pair by pair.
    pub fn with_stroke_edges(mut self, on: bool) -> Self {
        self.set_stroke_edges(on);
        self
    }

    fn set_stroke_edges(&mut self, on: bool) {
        // A group's effects can read its members' top strokes too.
        let on = on && !has_effects(&self.a.appearance) && !has_effects(&self.b.appearance);
        if let Shape::Group { children, .. } = &mut self.shape {
            for child in children {
                child.set_stroke_edges(on);
            }
        }
        // The step limits charge for one copy of a long width profile, and a split stroke has two.
        self.stroke_edges = on
            && matches!(self.shape, Shape::Path { .. } | Shape::LiveRect(_))
            && self.closure == (StrokeClosure::Closed, StrokeClosure::Closed)
            && profile_weight(&self.a.appearance, &self.b.appearance, self.closure, false, &self.profiles) == 0;
    }

    /// Draw the strokes of the `appearance` that `step` gets at color position `t` with their edges
    /// between the keys', when the pair takes that option ([`Self::with_stroke_edges`]) and `step`
    /// has a geometric box.
    fn place_stroke_edges(&self, appearance: &mut Appearance, t: f64, step: &Node) {
        if !self.stroke_edges || self.rings.is_some() {
            return;
        }
        let Some(step) = step.flat_geometric_bounds() else { return };
        let (a, b) = (&self.a.appearance, &self.b.appearance);
        let reaches = |x: &StrokeLayer, y: &StrokeLayer| {
            let (p, q) = (stroke_reaches(x), stroke_reaches(y));
            blends_edges(x, y).then(|| (lerp_f64(p.0, q.0, t), lerp_f64(p.1, q.1, t)))
        };
        let rows: Vec<(usize, (f64, f64))> = if appearance_stacks_match(a, b) {
            let pairs = a.items.iter().zip(&b.items).enumerate();
            pairs
                .filter_map(|(i, items)| match items {
                    (AppearanceItem::Stroke(x), AppearanceItem::Stroke(y)) => Some((i, reaches(x, y)?)),
                    _ => None,
                })
                .collect()
        } else {
            let top = appearance.items.iter().rposition(|item| !item.is_fill());
            top.zip(a.stroke().zip(b.stroke()).and_then(|(x, y)| reaches(x, y))).into_iter().collect()
        };
        // From the top down, so that the rows still to come keep their places.
        for (row, reach) in rows.into_iter().rev() {
            let Some(AppearanceItem::Stroke(stroke)) = appearance.items.get_mut(row) else { continue };
            if let Some(shared) = split_reaches(stroke, reach, step) {
                let contents = appearance.contents_at();
                appearance.items.insert(row + 1, AppearanceItem::Stroke(shared));
                if row < contents {
                    appearance.set_contents_at(contents + 1);
                }
            }
        }
    }

    /// With `on`, the steps between a closed key whose only drawn row is a solid or gradient fill
    /// and a closed key whose only drawn row is a solid or gradient stroke ([`ring_fill_side`]
    /// lists what else it needs) draw no fill and the stroke key's stroke aligned inside. Its
    /// weight goes from half the step's width ([`ring_width`]) scaled by the keys' fill ratios
    /// ([`ring_fill_ratio`]) interpolated at the step's shape position, to the part of the stroke
    /// key's stroke inside its path. Each ratio is measured against the width of the step at that
    /// key in the same measure as the steps. The ring's paint and opacity go from the fill's to
    /// the stroke's. Members of groups follow the same rule pair by pair. Measuring the keys
    /// takes at most `RING_WORK` work, and at most `RING_HULL_WORK` anchors per step are measured
    /// across convex hulls.
    /// Other pairs, and every pair with `on` false, keep [`lerp_appearance`]'s rule.
    pub fn with_rings(self, on: bool) -> Self {
        self.with_rings_sharing(on, RING_WORK, RING_HULL_WORK)
    }

    /// Set the ring option with `work` for the key searches and up to `hull` anchors in each step
    /// for widths measured across convex hulls. A group pair splits both shares equally between
    /// its members, and a pair of shapes splits the search work equally between its keys. Each
    /// key's ratio uses the pair's width measure at that key.
    pub(crate) fn with_rings_sharing(mut self, on: bool, work: usize, hull: usize) -> Self {
        self.set_rings(on, work, hull);
        self
    }

    fn set_rings(&mut self, on: bool, work: usize, hull: usize) {
        if let Shape::Group { children, .. } = &mut self.shape {
            let members = children.len().max(1);
            for child in children {
                child.set_rings(on, work / members, hull / members);
            }
        }
        let shaped = matches!(self.shape, Shape::Path { .. } | Shape::LiveRect(_));
        self.rings = if on && shaped && self.heads_from.is_none() {
            ring_key_fill_side(&self.a, &self.b, self.closure).map(|fill_side| {
                let anchors: usize = match &self.shape {
                    Shape::Path { pair, .. } => pair.a.iter().map(|sp| sp.anchors.len()).sum(),
                    // Each of a live rectangle's four corners is at most two anchors.
                    Shape::LiveRect(_) => 8,
                    _ => 0,
                };
                let across_hull = anchors <= hull;
                let a = ring_fill_ratio(&self.a, || self.ring_step_width(0.0, across_hull), work / 2);
                let b = ring_fill_ratio(&self.b, || self.ring_step_width(1.0, across_hull), work / 2);
                RingSteps { fill_side, ratios: (a, b), hull: across_hull }
            })
        } else {
            None
        };
        if self.rings.is_some()
            && let Shape::Path { pair, rules, .. } = &mut self.shape
            && (rules.0 == FillRule::NonZero || rules.1 == FillRule::NonZero)
        {
            pair.turn_extras(work / RING_TURN_SHARE);
        }
    }

    /// The width of the step's contours at `t` before placement, using the pair's measure
    /// `hull` ([`ring_width`]).
    fn ring_step_width(&self, t: f64, hull: bool) -> f64 {
        match &self.shape {
            Shape::Path { pair, .. } => ring_width(&pair.at(t), hull),
            Shape::LiveRect(parts) => ring_width(&live_rect_at(parts, t).to_path(), hull),
            _ => 0.0,
        }
    }

    /// The fills and strokes of the step whose shape is at `t` and whose colors are at `tc`, its
    /// gradients placed using the box `step` gives (asked for when a key has a gradient or the
    /// step is a ring). A ring's full weight is half the step's width ([`ring_width`]), given by
    /// `width` in the pair's measure only for a ring step, scaled by the keys' fill ratios
    /// interpolated at `t`. Each ratio is measured against the width of the step at that key.
    fn appearance_on(
        &self,
        t: f64,
        tc: f64,
        step: impl FnOnce() -> Option<Rect>,
        width: impl FnOnce(bool) -> f64,
        fractions: Option<FractionMap<'_>>,
    ) -> Appearance {
        let step = if self.boxes.is_some() || self.rings.is_some() { step() } else { None };
        let boxes = self.boxes.zip(step).map(|((a, b), step)| StepBoxes { a, b, step, t, in_box: (true, true) });
        if let (Some(RingSteps { fill_side, ratios: (a_ratio, b_ratio), hull }), Some(step)) = (self.rings, step)
            && tc > 0.0
            && tc < 1.0
        {
            let full = lerp_f64(a_ratio, b_ratio, t) * width(hull) / 2.0;
            return ring_appearance(&self.a.appearance, &self.b.appearance, fill_side, full, tc, step, boxes.as_ref());
        }
        lerp_appearance_prepared(&self.a.appearance, &self.b.appearance, tc, self.closure, &self.profiles, boxes.as_ref(), fractions)
    }

    /// The object at `t` (0 = `a`, 1 = `b`), with id 0.
    pub fn at(&self, t: f64) -> Node {
        self.at_eased(t, t)
    }

    /// The object whose shape is at `t` and whose colours (fills, strokes, opacity, mesh and text
    /// colours) are at `tc`: a blend with its colours eased apart from its spacing.
    pub fn at_eased(&self, t: f64, tc: f64) -> Node {
        self.step(t, tc, false)
    }

    /// The key whose isolation and knockout settings the step at `t` and `tc` has. A path or live
    /// rectangle isolates its own fills and strokes, so it has the settings of the only key that
    /// paints the steps, or else of the key nearer in color. Other steps have the settings of the
    /// key nearer in shape.
    fn settings_key(&self, t: f64, tc: f64) -> &Node {
        let side = match (&self.shape, self.painted_by) {
            // A ring has the blend mode of the key nearer in color, whichever key has the fill.
            (Shape::Path { .. } | Shape::LiveRect(_), Some(side)) if self.rings.is_none() => side,
            (Shape::Path { .. } | Shape::LiveRect(_), _) if tc < 0.5 => Side::A,
            (Shape::Path { .. } | Shape::LiveRect(_), _) => Side::B,
            _ if t < 0.5 => Side::A,
            _ => Side::B,
        };
        if side == Side::A { &self.a } else { &self.b }
    }

    /// The object of [`Self::at_eased`], with its ids 0 or, with `keep_ids`, with the ids of the
    /// objects of the keys it is made from: of the nearer one where two are paired.
    fn step(&self, t: f64, tc: f64, keep_ids: bool) -> Node {
        let (a, b) = (&self.a, &self.b);
        let base = if t < 0.5 { a } else { b };
        // Made before the step's contours, whose order it decides, or else from the step.
        let mut made = None;
        let mut n = match &self.shape {
            Shape::Group { children, clip } => {
                let children = children.iter().map(|c| Arc::new(c.step(t, tc, keep_ids))).collect();
                Node::new(NodeId(0), NodeKind::Group { children, clip: *clip })
            }
            Shape::Mesh => {
                let mut n = base.clone();
                if let (NodeKind::Mesh(m), NodeKind::Mesh(ma), NodeKind::Mesh(mb)) = (&mut n.kind, &a.kind, &b.kind) {
                    for ((p, x), y) in m.points.iter_mut().zip(&ma.points).zip(&mb.points) {
                        p.p = x.p.lerp(y.p, t);
                        p.set_paint(&lerp_paint(&x.paint(), &y.paint(), tc as f32));
                        p.opacity = lerp_f32(x.opacity, y.opacity, tc as f32);
                        for h in 0..4 {
                            p.handles[h] = x.handles[h].lerp(y.handles[h], t);
                        }
                    }
                }
                n.extras_mut().mask = None;
                n
            }
            Shape::Path { pair, rules, members } => {
                let mut path = pair.at(t);
                let from = pair.fold_fractions.as_deref();
                let to = from.and_then(|_| anchor_fractions(path.subpaths.first()?));
                let fractions = from.zip(to.as_deref());
                let mut appearance = self.appearance_on(t, tc, || path.bounds(), |hull| ring_width(&path, hull), fractions);
                pair.fit_fold(&mut appearance, &path, t, (&a.appearance, &b.appearance), fractions);
                // The appearance is still interpolated at tc, including its prepared
                // stroke direction. Path-dependent strokes need the start they were turned to.
                let keep_seam = appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(s) if depends_on_start(s)));
                let sources = stroke_sources(&a.appearance, &b.appearance, &appearance, tc);
                // The contours start and run as in the key the strokes come from, the one with the
                // arrowheads if they have any.
                let source = sources.start.or(sources.end).map(|head| head.0).or(sources.stroke).map(|side| self.heads_from.unwrap_or(side));
                let rule = if t < 0.5 { rules.0 } else { rules.1 };
                pair.place_contours(&mut path, source, base, t, rule, &appearance, keep_seam, self.rings.is_some());
                let drawn: Vec<bool> = path.subpaths.iter().map(crate::arrow::has_line).collect();
                let heads = (sources.start.is_some(), sources.end.is_some());
                let from = |(side, sub): HeadSource| (self.heads_from.unwrap_or(side), sub);
                let mut order = pair.step_order(sources.start.map(from), sources.end.map(from));
                // A step of one subpath is a plain path, even between compound paths of one member.
                let n = match members {
                    Some((ma, mb)) if pair.len() > 1 => compound(path, rule, if t < 0.5 { ma } else { mb }, pair.len(), &mut order, heads),
                    _ => {
                        if let Some(order) = &order {
                            path.subpaths = reordered(std::mem::take(&mut path.subpaths), order);
                        }
                        let mut n = Node::path(NodeId(0), path, Appearance::default());
                        if let NodeKind::Path { rule: r, .. } = &mut n.kind {
                            *r = rule;
                        }
                        n
                    }
                };
                // Each stroke names its end head's contour where the step could not list it last.
                clear_end_arrow_subpath(&mut appearance);
                for (i, source) in sources.ends {
                    if let Some(AppearanceItem::Stroke(stroke)) = appearance.items.get_mut(i) {
                        stroke.end_arrow_subpath = pair.end_arrow_subpath(from(source), order.as_deref(), &drawn);
                    }
                }
                made = Some(appearance);
                n
            }
            Shape::LiveRect(parts) => {
                let live = live_rect_at(parts, t);
                let rule = match &base.kind {
                    NodeKind::Path { rule, .. } => *rule,
                    _ => FillRule::default(),
                };
                let mut n = Node::path(NodeId(0), live.to_path(), Appearance::default());
                if let NodeKind::Path { rule: r, live: l, .. } = &mut n.kind {
                    *r = rule;
                    *l = Some(Box::new(live));
                }
                n
            }
            Shape::Placed => {
                let mut n = base.clone();
                match (&mut n.kind, &a.kind, &b.kind) {
                    (NodeKind::Text(o), NodeKind::Text(x), NodeKind::Text(y)) => {
                        // Point type has no frame to measure, and a step of another size no layout.
                        let local = (self.boxes.is_some() && matches!(o.kind, crate::text::TextKind::Point)).then(|| text_step_box(o, x, y, t));
                        lerp_text(o, x, y, t, tc);
                        made = Some(self.appearance_on(t, tc, || local.map(|b| o.xf.transform_rect_bbox(b)).or_else(|| o.bounds()), |_| 0.0, None));
                    }
                    (NodeKind::SymbolInstance { xf: o, .. }, NodeKind::SymbolInstance { xf: x, .. }, NodeKind::SymbolInstance { xf: y, .. }) => {
                        *o = lerp_affine(*x, *y, t)
                    }
                    (NodeKind::Image(o), NodeKind::Image(x), NodeKind::Image(y)) => o.xf = lerp_affine(x.xf, y.xf, t),
                    (NodeKind::PlacedDocument(o), NodeKind::PlacedDocument(x), NodeKind::PlacedDocument(y)) => o.xf = lerp_affine(x.xf, y.xf, t),
                    _ => {}
                }
                // Between distorted images, each step's corners lie between the keys' corners. A
                // step whose corners would fold keeps the nearer key's.
                if (a.is_distorted_image() || b.is_distorted_image())
                    && let (Some(qa), Some(qb)) = (a.image_corners(), b.image_corners())
                {
                    let near = if t < 0.5 { qa } else { qb };
                    if n.set_image_corners([0, 1, 2, 3].map(|i| qa[i].lerp(qb[i], t))).is_err() && n.set_image_corners(near).is_err() {
                        // Corners from a transform that collapses the image fail the check too: the
                        // step is then placed as the nearer key is.
                        if let (NodeKind::Image(o), NodeKind::Image(k)) = (&mut n.kind, &base.kind) {
                            o.xf = k.xf;
                        }
                        if n.extras().image_quad != base.extras().image_quad {
                            n.extras_mut().image_quad = base.extras().image_quad.clone();
                        }
                    }
                }
                n.extras_mut().mask = None;
                n
            }
            Shape::Other => {
                // Different structure: move/scale a copy of the nearer key into the interpolated box.
                let mut n = base.clone();
                if let (Some(ba), Some(bb), Some(bn)) = (a.geometric_bounds(), b.geometric_bounds(), base.geometric_bounds()) {
                    let w = ba.width() + (bb.width() - ba.width()) * t;
                    let h = ba.height() + (bb.height() - ba.height()) * t;
                    let c = ba.center().lerp(bb.center(), t);
                    let sx = if bn.width() > 1e-9 { w / bn.width() } else { 1.0 };
                    let sy = if bn.height() > 1e-9 { h / bn.height() } else { 1.0 };
                    n.transform(
                        Affine::translate(c.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-bn.center().to_vec2()),
                        false,
                    );
                }
                if let NodeKind::Path { live, .. } = &mut n.kind {
                    *live = None;
                }
                // A copy's members are new objects too.
                if !keep_ids {
                    zero_ids(&mut n);
                }
                n
            }
        };
        n.id = if keep_ids { base.id } else { NodeId(0) };
        let mut appearance = made.unwrap_or_else(|| {
            self.appearance_on(t, tc, || n.flat_geometric_bounds(), |hull| n.path_data().map_or(0.0, |path| ring_width(path, hull)), None)
        });
        // The rows of a step with no contents row (a path) stay in order.
        if n.contents_label().is_some() {
            keep_contents_sides(&mut appearance, &a.appearance, &b.appearance, tc);
        }
        self.place_stroke_edges(&mut appearance, tc, &n);
        crate::open_fills::settle_step(&mut appearance, &n);
        n.appearance = appearance.into();
        n.opacity = lerp_f32(a.opacity, b.opacity, tc as f32);
        n.blend = base.blend;
        let key = self.settings_key(t, tc);
        (n.isolate, n.knockout, n.knockout_shape) = (key.isolate, key.knockout, key.knockout_shape);
        n.visible = true;
        n.locked = false;
        n.name = None;
        n
    }
}

/// `n` and its descendants with id 0 (generated objects).
fn zero_ids(n: &mut Node) {
    n.resolve_blend_matches();
    n.id = NodeId(0);
    for c in n.children_mut().into_iter().flatten() {
        zero_ids(Arc::make_mut(c));
    }
}

/// `subs` listed in `order` (indices into `subs`; an index out of range or repeated is skipped).
fn reordered(subs: Vec<SubPath>, order: &[usize]) -> Vec<SubPath> {
    let mut slots: Vec<Option<SubPath>> = subs.into_iter().map(Some).collect();
    order.iter().filter_map(|&i| slots.get_mut(i).and_then(Option::take)).collect()
}

/// A compound path of `path`'s subpaths, split into members as `counts` says (one member per
/// subpath when the counts don't add up to `total`). With an `order` ([`PathPair::step_order`],
/// for a stroke with the start and end arrowheads `heads`), each member keeps its own subpaths,
/// listed in that order, and the members are listed by the first of their subpaths in it, except
/// that the member holding the first subpath of `order` goes first when there is a start head
/// and the one holding its last goes last when there is an end head. `order` then lists the
/// subpaths as the members do.
fn compound(path: PathData, rule: FillRule, counts: &[usize], total: usize, order: &mut Option<Vec<usize>>, heads: (bool, bool)) -> Node {
    let counts: Vec<usize> = if compound_counts_fit(counts, total) { counts.to_vec() } else { vec![1; total] };
    let mut subs = path.subpaths.into_iter();
    let mut members: Vec<Vec<SubPath>> = counts.iter().map(|&c| subs.by_ref().take(c).collect()).collect();
    if let Some(order) = order {
        // Where each subpath comes in `order`, by its index in `path`.
        let mut rank = vec![usize::MAX; total];
        for (r, &i) in order.iter().enumerate() {
            if let Some(slot) = rank.get_mut(i) {
                *slot = r;
            }
        }
        let mut index = 0;
        /// A member's subpaths, each with its place in `order`.
        type Placed = Vec<(usize, SubPath)>;
        let mut ranked: Vec<((u8, usize), Placed)> = members
            .into_iter()
            .map(|member| {
                let mut own: Vec<(usize, SubPath)> = member
                    .into_iter()
                    .map(|sp| {
                        let r = rank.get(index).copied().unwrap_or(usize::MAX);
                        index += 1;
                        (r, sp)
                    })
                    .collect();
                own.sort_by_key(|s| s.0);
                let (first, last) = (own.first().map_or(usize::MAX, |s| s.0), own.last().map_or(usize::MAX, |s| s.0));
                // The member holding the subpath that carries the start head goes first, then
                // the one holding the end head's goes last; the start head wins when one member
                // holds both.
                let place = if heads.0 && first == 0 {
                    0
                } else if heads.1 && last + 1 == order.len() {
                    2
                } else {
                    1
                };
                ((place, first), own)
            })
            .collect();
        ranked.sort_by_key(|m| m.0);
        *order = ranked.iter().flat_map(|m| &m.1).filter_map(|s| order.get(s.0).copied()).collect();
        members = ranked.into_iter().map(|m| m.1.into_iter().map(|s| s.1).collect()).collect();
    }
    let children = members.into_iter().map(|own| Arc::new(Node::path(NodeId(0), PathData::new(own), Appearance::default()))).collect();
    Node::new(NodeId(0), NodeKind::Compound { children, rule })
}

fn compound_counts_fit(counts: &[usize], total: usize) -> bool {
    counts.iter().sum::<usize>() == total && !counts.contains(&0)
}

/// Interpolate text `x` → `y` into `o` (a copy of the nearer): the transform by its parts, an
/// area frame anchor by anchor, and each run's colours, stroke weight and size from the runs at
/// the same place (by character) of both.
/// The run of `of` at fraction `u` of its characters.
fn run_at(of: &TextObject, u: f64) -> Option<&crate::text::TextRun> {
    let total: usize = of.runs.iter().map(|r| r.text.chars().count()).sum();
    let target = (u * total as f64) as usize;
    let mut seen = 0;
    for r in &of.runs {
        seen += r.text.chars().count();
        if seen > target {
            return Some(r);
        }
    }
    of.runs.last()
}

/// The fraction of the characters of `runs` at the middle of each run. Runs that only the record of
/// what they were made with keeps apart ([`crate::text::TextRun::split_by_new_type`]) count as one.
fn run_middles(runs: &[crate::text::TextRun]) -> Vec<f64> {
    let chars = |runs: &[crate::text::TextRun]| runs.iter().map(|r| r.text.chars().count()).sum::<usize>();
    let total = chars(runs).max(1);
    let mut start = 0usize;
    let mut middles = Vec::with_capacity(runs.len());
    for same in runs.chunk_by(|before, r| r.split_by_new_type(before)) {
        let len = chars(same);
        middles.extend(same.iter().map(|_| (start as f64 + len as f64 / 2.0) / total as f64));
        start += len;
    }
    middles
}

/// Whether two point-type keys differ only in placement, layout caches, run sizes or paint.
/// Their run boundaries and all other type attributes must match to interpolate measured boxes.
fn same_point_type(x: &TextObject, y: &TextObject) -> bool {
    let bytes = |text: &TextObject| text.runs.iter().map(|r| r.text.len()).sum::<usize>();
    let font = |text: &TextObject| text.runs.first().map(|r| (r.style.font_family.clone(), r.style.font_style.clone()));
    if bytes(x) != bytes(y) || x.vertical != y.vertical || x.para != y.para || x.paras != y.paras || font(x) != font(y) {
        return false;
    }
    let normalized = |mut text: TextObject| {
        text.xf = Affine::IDENTITY;
        text.cached_bounds = None;
        text.cached_baselines.clear();
        text.cached_ink = None;
        text.cached_fit = None;
        for run in &mut text.runs {
            let s = &mut run.style;
            s.size = 0.0;
            s.fill = Paint::None;
            s.stroke = Paint::None;
            s.fill_plate_source = None;
            s.stroke_plate_source = None;
            s.fill_source_inks = Default::default();
            s.stroke_source_inks = Default::default();
            s.stroke_width = 0.0;
            s.overprint_fill = false;
            s.overprint_stroke = false;
            s.stroke_cap = Default::default();
            s.stroke_join = Default::default();
            s.stroke_miter_limit = 0.0;
            s.stroke_dash = None;
            s.stroke_align = Default::default();
        }
        text
    };
    // Runs that look the same can still line up with runs of two sizes in the other key.
    let aligned = |text: &TextObject| normalized(text.without_new_type_joining(crate::text::TextRun::split_by_new_type));
    aligned(x) == aligned(y) || normalized(x.without_new_type()) == normalized(y.without_new_type())
}

/// The box, in text space, of the step at `t` between text objects `x` and `y`, whose type is that
/// of the nearer key `near`: interpolate the keys' boxes for area type or matching point type
/// with only run sizes, paint, placement or caches differing. For other point type, map
/// `near`'s box between estimates using the character-weighted mean font sizes of the nearer
/// key and the step, keeping its box if no sizes change.
fn text_step_box(near: &TextObject, x: &TextObject, y: &TextObject, t: f64) -> Rect {
    use crate::text::TextKind;
    let b = near.local_bounds();
    if matches!((&near.kind, &x.kind, &y.kind), (TextKind::Area { .. }, TextKind::Area { .. }, TextKind::Area { .. }))
        || (matches!((&near.kind, &x.kind, &y.kind), (TextKind::Point, TextKind::Point, TextKind::Point)) && same_point_type(x, y))
    {
        let (p, q) = (x.local_bounds(), y.local_bounds());
        return Rect::new(lerp_f64(p.x0, q.x0, t), lerp_f64(p.y0, q.y0, t), lerp_f64(p.x1, q.x1, t), lerp_f64(p.y1, q.y1, t));
    }
    match (&near.kind, &x.kind, &y.kind) {
        (TextKind::Point, ..) => {
            let mut count = 0;
            let (mut before_size, mut after_size) = (0.0, 0.0);
            let mut resized = false;
            for (r, u) in near.runs.iter().zip(run_middles(&near.runs)) {
                let size = match (run_at(x, u), run_at(y, u)) {
                    (Some(rx), Some(ry)) => lerp_f64(rx.style.size, ry.style.size, t),
                    _ => r.style.size,
                };
                let size = if size.is_finite() { size } else { r.style.size };
                let len = r.text.chars().count();
                count += len;
                before_size += r.style.size * len as f64;
                after_size += size * len as f64;
                resized |= size != r.style.size;
            }
            if !resized || count == 0 {
                return b;
            }
            // The estimate uses the first style's size and leading. Retain the leading and use
            // the mean size to account for all the runs.
            let mut estimated = near.clone();
            estimated.runs[0].style.size = before_size / count as f64;
            let before = estimated.estimate_bounds();
            estimated.runs[0].style.size = after_size / count as f64;
            let after = estimated.estimate_bounds();
            if near.cached_bounds.is_none() {
                return after;
            }
            let scale = |from: f64, to: f64| {
                let ratio = to / from;
                if from.is_finite() && from > 0.0 && to.is_finite() && to > 0.0 && ratio.is_finite() { ratio } else { 1.0 }
            };
            let (sx, sy) = (scale(before.width(), after.width()), scale(before.height(), after.height()));
            Rect::new(
                after.x0 + (b.x0 - before.x0) * sx,
                after.y0 + (b.y0 - before.y0) * sy,
                after.x0 + (b.x1 - before.x0) * sx,
                after.y0 + (b.y1 - before.y0) * sy,
            )
        }
        _ => b,
    }
}

fn lerp_text(o: &mut TextObject, x: &TextObject, y: &TextObject, t: f64, tc: f64) {
    let painted = |s: &crate::text::CharStyle| {
        needs_boxes(&s.fill)
            || needs_boxes(&s.stroke)
            || s.fill_plate_source.as_deref().is_some_and(needs_boxes)
            || s.stroke_plate_source.as_deref().is_some_and(needs_boxes)
    };
    let boxes = x.runs.iter().chain(&y.runs).any(|r| painted(&r.style)).then(|| StepBoxes {
        a: x.local_bounds(),
        b: y.local_bounds(),
        step: text_step_box(o, x, y, t),
        t,
        in_box: (true, true),
    });
    // The nearer key's type path fills and strokes are copied; their gradients move with the path.
    let frame = |o: &TextObject| o.type_path_outline().and_then(|p| p.bounds());
    let from = if o.type_path_paint.as_deref().is_some_and(appearance_needs_boxes) { frame(o) } else { None };
    o.xf = lerp_affine(x.xf, y.xf, t);
    if let (crate::text::TextKind::Area { frame: f }, crate::text::TextKind::Area { frame: fx }, crate::text::TextKind::Area { frame: fy }) =
        (&mut o.kind, &x.kind, &y.kind)
    {
        *f = lerp_path(fx, fy, t);
        // The type is laid out anew in another frame, where Shrink Text to Fit draws it at another size.
        if fx != fy {
            o.cached_bounds = None;
            o.cached_baselines.clear();
            o.cached_ink = None;
            o.cached_fit = None;
        }
    }
    if let Some(from) = from
        && let Some(to) = frame(o)
        && let Some(ap) = o.type_path_paint.as_deref_mut()
    {
        ap.refit_gradients(from, to);
    }
    let tf = tc as f32;
    let near = if t < 0.5 { Side::A } else { Side::B };
    let mut resized = false;
    let middles = run_middles(&o.runs);
    for (r, u) in o.runs.iter_mut().zip(middles) {
        let (Some(rx), Some(ry)) = (run_at(x, u), run_at(y, u)) else { continue };
        let (sx, sy) = (&rx.style, &ry.style);
        // A fill or stroke against no paint follows `lerp_appearance`'s rule: the fill is kept,
        // the front key's stroke grows from no weight, and the back key's stroke is not drawn.
        match painted_against_none(sx.fill_plate_source.as_deref().unwrap_or(&sx.fill), sy.fill_plate_source.as_deref().unwrap_or(&sy.fill), tc) {
            Some(side) => {
                let from = if side == Side::A { sx } else { sy };
                r.style.fill = from.fill.clone();
                move_paint(&mut r.style.fill, boxes.as_ref(), side);
                r.style.fill_plate_source = from.fill_plate_source.clone();
                if let Some(source) = r.style.fill_plate_source.as_deref_mut() {
                    move_paint(source, boxes.as_ref(), side);
                }
                r.style.overprint_fill = from.overprint_fill;
                r.style.fill_source_inks = from.fill_source_inks.clone();
            }
            None => {
                r.style.fill = lerp_paint_on(&sx.fill, &sy.fill, tf, boxes.as_ref());
                if let Some(source) = r.style.fill_plate_source.as_deref_mut() {
                    move_paint(source, boxes.as_ref(), near);
                }
            }
        }
        match painted_against_none(
            sx.stroke_plate_source.as_deref().unwrap_or(&sx.stroke),
            sy.stroke_plate_source.as_deref().unwrap_or(&sy.stroke),
            tc,
        ) {
            Some(Side::B) => {
                r.style.stroke = sy.stroke.clone();
                r.style.stroke_plate_source = sy.stroke_plate_source.clone();
                r.style.stroke_width = sy.stroke_width * t;
                let boxes = boxes.map(|boxes| boxes.strokes(sy.stroke_width, sy.stroke_width, r.style.stroke_width));
                for paint in std::iter::once(&mut r.style.stroke).chain(r.style.stroke_plate_source.as_deref_mut()) {
                    move_paint(paint, boxes.as_ref(), Side::B);
                }
                r.style.stroke_cap = sy.stroke_cap;
                r.style.stroke_join = sy.stroke_join;
                r.style.stroke_miter_limit = sy.stroke_miter_limit;
                r.style.stroke_dash = sy.stroke_dash.clone();
                r.style.stroke_align = sy.stroke_align;
                r.style.overprint_stroke = sy.overprint_stroke;
                r.style.stroke_source_inks = sy.stroke_source_inks.clone();
            }
            Some(Side::A) => {
                r.style.stroke = Paint::None;
                r.style.stroke_plate_source = None;
                r.style.stroke_width = lerp_f64(sx.stroke_width, sy.stroke_width, t);
                r.style.stroke_source_inks = Default::default();
            }
            None => {
                r.style.stroke_width = lerp_f64(sx.stroke_width, sy.stroke_width, t);
                let boxes = boxes.map(|boxes| boxes.strokes(sx.stroke_width, sy.stroke_width, r.style.stroke_width));
                r.style.stroke = lerp_paint_on(&sx.stroke, &sy.stroke, tf, boxes.as_ref());
                if let Some(source) = r.style.stroke_plate_source.as_deref_mut() {
                    move_paint(source, boxes.as_ref(), near);
                }
            }
        }
        let size = lerp_f64(sx.size, sy.size, t);
        resized |= size != r.style.size;
        r.style.size = size;
    }
    if resized {
        o.cached_bounds = None;
        o.cached_baselines.clear();
        o.cached_ink = None;
        o.cached_fit = None;
    }
}

/// Interpolate two objects at `t` (0 = `a`, 1 = `b`). A blend prepares each pair once with
/// [`Lerp`] instead.
pub fn lerp_node(a: &Node, b: &Node, t: f64) -> Node {
    Lerp::new(a, b, (None, None)).at(t)
}

// =====================================================================================
// Step counts
// =====================================================================================

/// Largest channel difference between two solid colors, as a fraction of the channel's range: two
/// tints of the same swatch by their tints, RGB by its 0 to 255 values over 256, CMYK and gray by
/// their percentages, and colors in different spaces (or Lab) by the difference of their RGB
/// values over 255. A solid paint against no paint, or anything that isn't solid, differs by 0:
/// the steps keep a solid paint against no paint as it is ([`lerp_appearance`]), and
/// [`lerp_paint`] switches other such pairs halfway rather than mixing them.
fn paint_difference(x: &Paint, y: &Paint) -> f64 {
    let (Paint::Solid { color: p, swatch: sp, tint: tp }, Paint::Solid { color: q, swatch: sq, tint: tq }) = (x, y) else {
        return 0.0;
    };
    if sp.is_some() && sp == sq && tp != tq {
        return f64::from((tp - tq).abs());
    }
    let most = |a: &[f32], b: &[f32]| a.iter().zip(b).fold(0.0f64, |m, (u, v)| m.max(f64::from((u - v).abs())));
    match (p, q) {
        (Color::Rgb { r, g, b }, Color::Rgb { r: r2, g: g2, b: b2 }) => most(&[*r, *g, *b], &[*r2, *g2, *b2]) * 255.0 / 256.0,
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => most(&[*c, *m, *y, *k], &[*c2, *m2, *y2, *k2]),
        (Color::Gray { k }, Color::Gray { k: k2 }) => most(&[*k], &[*k2]),
        _ => most(&p.to_rgb(), &q.to_rgb()),
    }
}

/// Whether `p` is a gradient or a pattern, so Smooth Color counts steps by distance.
fn is_gradient_or_pattern(p: &Paint) -> bool {
    matches!(p, Paint::Gradient(_) | Paint::Pattern { .. })
}

/// Largest difference (see [`paint_difference`]) between pairs of fills and strokes, or `None`
/// when any of them is a gradient or a pattern.
fn paints_difference(pairs: &[(&Paint, &Paint)]) -> Option<f64> {
    let mut d = 0.0f64;
    for (x, y) in pairs {
        if is_gradient_or_pattern(x) || is_gradient_or_pattern(y) {
            return None;
        }
        d = d.max(paint_difference(x, y));
    }
    Some(d)
}

/// [`color_distance`] of a ring pair ([`ring_key_fill_side`]) whose fill key is on `side`: the
/// drawn fill's color against the drawn stroke's, or the difference between the opacities of these
/// two rows when that is larger. Compare their plate source paints when both rows have one, and
/// their current paints otherwise. `None` when either row was given a gradient.
fn ring_color_distance(a: &Node, b: &Node, side: Side) -> Option<f64> {
    let (filled, stroked) = if side == Side::A { (&a.appearance, &b.appearance) } else { (&b.appearance, &a.appearance) };
    let fill = filled.items.get(only_drawn_row(filled)?)?;
    let stroke = stroked.items.get(only_drawn_row(stroked)?)?;
    match (fill, stroke) {
        (AppearanceItem::Fill(f), AppearanceItem::Stroke(s)) => {
            if is_gradient_or_pattern(fill_source(f)) || is_gradient_or_pattern(source_paint(s)) {
                return None;
            }
            let pair = f.plate_source.as_deref().zip(s.plate_source.as_deref()).unwrap_or((&f.paint, &s.paint));
            Some(paints_difference(&[pair])?.max(opacity_difference(f.opacity, s.opacity)))
        }
        _ => None,
    }
}

/// Difference between two opacities (0..1), each clamped to 0..1.
fn opacity_difference(x: f32, y: f32) -> f64 {
    f64::from((x.clamp(0.0, 1.0) - y.clamp(0.0, 1.0)).abs())
}

/// Largest opacity difference between the top fills and between the top strokes of two
/// appearances. Count a pair only when both rows were given paint ([`fill_source`],
/// [`source_paint`]) and at least one is visible, so a separation plate that clears a row counts
/// the same opacity change as the composite. Skip stroke pairs with no weight on either key.
/// `None` when any of the rows was given a gradient or a pattern.
fn layers_opacity_difference(a: &Appearance, b: &Appearance) -> Option<f64> {
    let given = [a.fill().map(fill_source), b.fill().map(fill_source), a.stroke().map(source_paint), b.stroke().map(source_paint)];
    if given.into_iter().flatten().any(is_gradient_or_pattern) {
        return None;
    }
    let counts = |x: &Paint, y: &Paint, shown: bool| shown && !x.is_none() && !y.is_none();
    let fills = a.fill().zip(b.fill()).filter(|(x, y)| counts(fill_source(x), fill_source(y), x.visible || y.visible));
    let strokes = a.stroke().zip(b.stroke()).filter(|(x, y)| {
        let weight = x.width > 0.0 || y.width > 0.0;
        weight && counts(source_paint(x), source_paint(y), x.visible || y.visible)
    });
    let fills = fills.map_or(0.0, |(x, y)| opacity_difference(x.opacity, y.opacity));
    Some(fills.max(strokes.map_or(0.0, |(x, y)| opacity_difference(x.opacity, y.opacity))))
}

/// Largest channel difference (0..1, see [`paint_difference`]) between the solid colors of two
/// keys, or the largest difference between their opacities when that is larger: their top fill
/// and stroke, the runs of two text objects paired as [`lerp_text`] pairs them, and the members of
/// keys that blend member by member as [`member_pairing`] pairs them (a path that stands in for a
/// group of one has no group paint of its own). With `rings`, a pair that steps as rings
/// ([`ring_key_fill_side`]) compares its drawn fill with its drawn stroke
/// ([`ring_color_distance`]). When a point is paired with a shape, compare the
/// rows the point's own fills and strokes replace in the composite via [`paint_like`], those a
/// separation plate cleared included. The opacities compared are
/// the keys' object opacities and those of the fills and strokes compared that have a paint on both
/// keys and show on at least one ([`layers_opacity_difference`]), so a fade from a color to the
/// same color at 0% opacity counts like a full color change.
/// `None` when any compared paint is a gradient or pattern, or was before a separation plate
/// cleared it, so Smooth Color counts steps by distance.
fn color_distance(a: &Node, b: &Node, rings: bool) -> Option<f64> {
    if let Some((_, pairs)) = member_pairing(a, b) {
        // The steps' groups take the groups' own paint and opacity (a path that stands in for a
        // group of one is wrapped in an opaque group and keeps its opacity as the member), and
        // their members pair one by one.
        let (ga, gb) = (group_appearance(a), group_appearance(b));
        let mut d = paints_difference(&[(&ga.fill_paint(), &gb.fill_paint()), (&ga.stroke_paint(), &gb.stroke_paint())])?;
        d = d.max(opacity_difference(group_opacity(a), group_opacity(b))).max(layers_opacity_difference(ga, gb)?);
        for (i, j) in pairs {
            if let (Some(x), Some(y)) = (i.and_then(|i| member_node(a, i)), j.and_then(|j| member_node(b, j))) {
                d = d.max(color_distance(x, y, rings)?);
            }
        }
        return d.is_finite().then_some(d);
    }
    let point_pair = match (is_point_key(a), is_point_key(b)) {
        (true, false) if supplies_point_paint(b) => Some((a, b)),
        (false, true) if supplies_point_paint(a) => Some((b, a)),
        _ => None,
    };
    let ring = if rings { ring_key_fill_side(a, b, (StrokeClosure::of(a), StrokeClosure::of(b))) } else { None };
    let mut d = if let Some(side) = ring {
        ring_color_distance(a, b, side)?
    } else if let Some((point, shape)) = point_pair {
        let rows = |painted: fn(&AppearanceItem) -> bool| {
            let pairs = point_paint_pairs(&point.appearance, &shape.appearance, painted);
            pairs.map(|(slot, index)| (&point.appearance.items[index], &shape.appearance.items[slot]))
        };
        // Gradients and opacities pair as in the composite, rows a separation plate cleared
        // included. Colors pair as the steps on the plate mix them.
        let mut d = 0.0f64;
        for (x, y) in rows(paints_in_composite) {
            if is_gradient_or_pattern(item_source(x)) || is_gradient_or_pattern(item_source(y)) {
                return None;
            }
            d = d.max(opacity_difference(x.opacity(), y.opacity()));
        }
        rows(paints).fold(d, |d, (x, y)| d.max(paint_difference(x.paint(), y.paint())))
    } else {
        paints_difference(&[(&a.appearance.fill_paint(), &b.appearance.fill_paint()), (&a.appearance.stroke_paint(), &b.appearance.stroke_paint())])?
            .max(layers_opacity_difference(&a.appearance, &b.appearance)?)
    };
    d = d.max(opacity_difference(a.opacity, b.opacity));
    if let (NodeKind::Text(x), NodeKind::Text(y)) = (&a.kind, &b.kind) {
        // The runs `lerp_text` pairs: those of `x` and of `y` at the middle of each run of either.
        for u in run_middles(&x.runs).into_iter().chain(run_middles(&y.runs)) {
            let (Some(rx), Some(ry)) = (run_at(x, u), run_at(y, u)) else { continue };
            let sources = [&rx.style, &ry.style].into_iter().flat_map(|s| [&s.fill_plate_source, &s.stroke_plate_source]);
            if sources.filter_map(|p| p.as_deref()).any(is_gradient_or_pattern) {
                return None;
            }
            d = d.max(paints_difference(&[(&rx.style.fill, &ry.style.fill), (&rx.style.stroke, &ry.style.stroke)])?);
        }
    }
    d.is_finite().then_some(d)
}

/// The visible bounds Smooth Color counts a key's steps from: [`Node::visual_bounds`] with the
/// paints that a separation plate cleared put back, so a stroke the plate does not print takes up
/// the same room as in the composite.
fn counted_bounds(n: &Node) -> Option<Rect> {
    with_cleared_paints(n).as_ref().unwrap_or(n).visual_bounds()
}

/// `n` with the paints that a separation plate cleared in its subtree put back, or `None` when
/// the plate cleared none there. Members without a cleared paint stay shared with `n`.
fn with_cleared_paints(n: &Node) -> Option<Node> {
    let members = n.children().into_iter().flatten().enumerate();
    let restored: Vec<_> = members.filter_map(|(i, c)| Some((i, Arc::new(with_cleared_paints(c)?)))).collect();
    let own = has_cleared_paint(n);
    if !own && restored.is_empty() {
        return None;
    }
    let mut given = n.clone();
    if own {
        restore_cleared_paints(&mut given);
    }
    if let Some(slots) = given.children_mut() {
        for (i, c) in restored {
            if let Some(slot) = slots.get_mut(i) {
                *slot = c;
            }
        }
    }
    Some(given)
}

/// Whether a separation plate cleared a paint of `n` itself.
fn has_cleared_paint(n: &Node) -> bool {
    let cleared = |ap: &Appearance| ap.items.iter().any(|i| i.paint().is_none() && !item_source(i).is_none());
    let cleared_style = |s: &crate::CharStyle| {
        let fill = s.fill.is_none() && s.fill_plate_source.is_some();
        fill || (s.stroke.is_none() && s.stroke_plate_source.is_some())
    };
    let in_text = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref().is_some_and(cleared) || t.runs.iter().any(|r| cleared_style(&r.style)),
        _ => false,
    };
    in_text || cleared(&n.appearance)
}

/// Give the rows and text runs of `n` itself back the paints a separation plate cleared.
fn restore_cleared_paints(n: &mut Node) {
    let restore = |paint: &mut Paint, source: Option<&Paint>| {
        if paint.is_none()
            && let Some(source) = source
        {
            *paint = source.clone();
        }
    };
    let restore_rows = |ap: &mut Appearance| {
        for item in &mut ap.items {
            match item {
                AppearanceItem::Fill(f) => restore(&mut f.paint, f.plate_source.as_deref()),
                AppearanceItem::Stroke(s) => restore(&mut s.paint, s.plate_source.as_deref()),
            }
        }
    };
    restore_rows(&mut n.appearance);
    if let NodeKind::Text(t) = &mut n.kind {
        t.type_path_paint.as_deref_mut().into_iter().for_each(restore_rows);
        for run in &mut t.runs {
            let style = &mut run.style;
            restore(&mut style.fill, style.fill_plate_source.as_deref());
            restore(&mut style.stroke, style.stroke_plate_source.as_deref());
        }
    }
}

/// Smooth Color's steps between two keys by distance: the largest distance between their
/// corresponding visible bounding-box edges, in mean key widths (left and right edges) or heights
/// (top and bottom), rounded, less one, from 1 to 1000. Keys with no width are measured in their
/// mean height across as well, keys with no height in their mean width, and keys with neither in
/// points.
fn spatial_steps(ba: Rect, bb: Rect) -> usize {
    let (w, h) = ((ba.width() + bb.width()) / 2.0, (ba.height() + bb.height()) / 2.0);
    let size = |s: f64, other: f64| {
        if s > 1e-9 {
            s
        } else if other > 1e-9 {
            other
        } else {
            1.0
        }
    };
    let (w, h) = (size(w, h), size(h, w));
    let q = ((ba.x0 - bb.x0).abs().max((ba.x1 - bb.x1).abs()) / w).max((ba.y0 - bb.y0).abs().max((ba.y1 - bb.y1).abs()) / h);
    if !q.is_finite() {
        return 1;
    }
    ((q + 0.5).floor() - 1.0).clamp(1.0, 1000.0) as usize
}

/// `255 × d` steps for a color or opacity difference `d` (see [`color_distance`]), a half step rounding down,
/// from 1 to 254.
fn level_steps(d: f64) -> f64 {
    // The tolerance keeps a difference that lands on a half step (128 of 256 RGB values gives
    // 127.5), stored as an `f32`, from rounding up.
    (255.0 * d - 0.5 - 1e-4).ceil().clamp(1.0, 254.0)
}

/// Smooth Color's steps between two keys whose colors or opacities differ by `d` (see [`color_distance`]):
/// [`level_steps`], and at most eight per point of the largest of the keys' widths and heights
/// and the distance between their centers along either axis.
fn color_steps(d: f64, ba: Rect, bb: Rect) -> usize {
    let by_color = level_steps(d);
    let (ca, cb) = (ba.center(), bb.center());
    let reach = [(ca.x - cb.x).abs(), (ca.y - cb.y).abs(), ba.width(), ba.height(), bb.width(), bb.height()].into_iter().fold(0.0f64, f64::max);
    let by_density = (8.0 * reach + 0.5).floor().clamp(1.0, 254.0);
    if !by_density.is_finite() {
        return by_color as usize;
    }
    by_color.min(by_density) as usize
}

/// Number of intermediate steps between two keys. Specified Distance counts along the spine, `len`
/// long between them. Smooth Color counts from the keys' colors, opacities, and visible bounds,
/// whatever the spine: keys whose colors or opacities differ make [`color_steps`] ([`level_steps`]
/// when either key has no bounds), and others make [`spatial_steps`] (1 when either key has no bounds).
pub fn blend_step_count(a: &Node, b: &Node, spacing: BlendSpacing, len: f64) -> usize {
    blend_step_count_with_rings(a, b, spacing, len, false)
}

fn blend_step_count_with_rings(a: &Node, b: &Node, spacing: BlendSpacing, len: f64, rings: bool) -> usize {
    match spacing {
        BlendSpacing::Steps(n) => n.clamp(1, 1000) as usize,
        BlendSpacing::Distance(d) => {
            let d = d.max(0.01);
            ((len / d).round() as i64 - 1).clamp(0, 1000) as usize
        }
        BlendSpacing::SmoothColor => smooth_steps(a, b, color_distance(a, b, rings)),
    }
}

/// Smooth Color's steps between two keys whose colors or opacities differ by `distance`
/// ([`color_distance`]).
fn smooth_steps(a: &Node, b: &Node, distance: Option<f64>) -> usize {
    let bounds = counted_bounds(a).zip(counted_bounds(b));
    match (distance, bounds) {
        // Color or opacity differences below a thousandth of a step count as zero.
        (Some(d), Some((ba, bb))) if d * 255.0 > 1e-3 => color_steps(d, ba, bb),
        (Some(d), None) if d * 255.0 > 1e-3 => level_steps(d) as usize,
        // Same colors and opacities, gradients and patterns: the distance between the objects.
        (_, Some((ba, bb))) => spatial_steps(ba, bb),
        (_, None) => 1,
    }
}

// =====================================================================================
// Spine
// =====================================================================================

#[cfg(any(test, feature = "spine-count"))]
thread_local! {
    /// How many times [`Spine::new`] has run on this thread, for tests that count how often a path
    /// is flattened.
    pub(crate) static SPINES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times [`Spine::new`] has run on this thread, for other crates' tests that count how
/// often a path is flattened (the `spine-count` feature, dev-dependencies only).
#[cfg(any(test, feature = "spine-count"))]
#[doc(hidden)]
pub fn spines_built() -> usize {
    SPINES_BUILT.with(|n| n.get())
}

/// A spine (the first subpath of a path) flattened to a polyline, with cumulative lengths and the
/// arc length at each of its anchors.
pub struct Spine {
    pts: Vec<Point>,
    cum: Vec<f64>,
    anchors: Vec<f64>,
    closed: bool,
    /// The subpath the spine was flattened from, kept so [`Spine::at_length`] can read the
    /// original curves' tangents. Only the first subpath is stored: the others never affect a
    /// spine.
    subpath: SubPath,
}

impl Spine {
    /// Build a spine from the first subpath of `path`: flatten it to a polyline, record cumulative
    /// arc lengths, and the arc length at each anchor. `None` when `path` has no subpath, or when
    /// the first one flattens to fewer than two points (so it has no length to walk).
    pub fn new(path: &PathData) -> Option<Self> {
        #[cfg(any(test, feature = "spine-count"))]
        SPINES_BUILT.with(|n| n.set(n.get() + 1));
        let sp = path.subpaths.first()?;
        let mut pts: Vec<Point> = Vec::new();
        let mut cum: Vec<f64> = Vec::new();
        let mut anchors = Vec::with_capacity(sp.anchors.len());
        for i in 0..sp.segment_count() {
            anchors.push(cum.last().copied().unwrap_or(0.0));
            let c = sp.segment(i);
            let mut bp = BezPath::new();
            bp.move_to(c.p0);
            if sp.segment_is_line(i) {
                bp.line_to(c.p3);
            } else {
                bp.curve_to(c.p1, c.p2, c.p3);
            }
            craft_geom::kurbo::flatten(bp.iter(), 0.1, |el| {
                if let craft_geom::PathEl::MoveTo(p) | craft_geom::PathEl::LineTo(p) = el
                    && p.x.is_finite()
                    && p.y.is_finite()
                    && pts.last().is_none_or(|q| q.distance(p) > 1e-9)
                {
                    let s = match (pts.last(), cum.last()) {
                        (Some(q), Some(l)) => l + q.distance(p),
                        _ => 0.0,
                    };
                    pts.push(p);
                    cum.push(s);
                }
            });
        }
        if !sp.closed {
            anchors.push(cum.last().copied().unwrap_or(0.0));
        }
        if pts.len() < 2 {
            return None;
        }
        Some(Self { pts, cum, anchors, closed: sp.closed, subpath: sp.clone() })
    }
    /// Whether [`Spine::new`] builds a spine from `path`, flattening its first subpath only as far
    /// as the first segment that gives it a length.
    pub fn has_length(path: &PathData) -> bool {
        let Some(sp) = path.subpaths.first() else { return false };
        let mut lengths = SpreadLengths { pts: Vec::new(), flat: Vec::new(), marks: Vec::new() };
        let mut measured = Measured::START;
        (0..sp.segment_count()).any(|i| {
            lengths.pts.clear();
            lengths.flatten(sp, i);
            measured = measured.then(&lengths.pts);
            measured.kept >= 2
        })
    }
    /// The spine's flattened length in arc length.
    pub fn length(&self) -> f64 {
        *self.cum.last().unwrap_or(&0.0)
    }
    /// Arc length at anchor `i`.
    pub fn anchor_length(&self, i: usize) -> Option<f64> {
        self.anchors.get(i).copied()
    }
    /// Arc length of the point of the spine nearest `p`. An open spine's end segments run on past
    /// its ends as lines, so the result is below 0 before the start and above [`Spine::length`]
    /// beyond the end. With `from`, the arc length of an earlier point a drag followed, each point
    /// counts as farther by half its distance along the spine from there, so a pointer passing
    /// near another part of the spine stays on the part it follows. Where two points count as
    /// near as each other, the one earlier along the spine counts.
    pub fn length_near(&self, p: Point, from: Option<f64>) -> f64 {
        self.nearest(p, from).map_or(0.0, |(_, s)| s)
    }
    /// [`Spine::length_near`] with how near the point counts: its distance from `p`, plus half its
    /// distance along the spine from `from`. `None` for a point that is not finite.
    pub fn nearest(&self, p: Point, from: Option<f64>) -> Option<(f64, f64)> {
        if !p.x.is_finite() || !p.y.is_finite() {
            return None;
        }
        let last = self.pts.len().saturating_sub(2);
        let mut best: Option<(f64, f64)> = None;
        for (i, (w, c)) in self.pts.windows(2).zip(&self.cum).enumerate() {
            let [a, b] = [w[0], w[1]];
            let d = b - a;
            let l2 = d.dot(d);
            if !l2.is_finite() || l2 <= 0.0 {
                continue;
            }
            let t = (p - a).dot(d) / l2;
            let t = match (self.closed, i == 0, i == last) {
                (false, true, true) => t,
                (false, true, false) => t.min(1.0),
                (false, false, true) => t.max(0.0),
                _ => t.clamp(0.0, 1.0),
            };
            let s = c + t * l2.sqrt();
            let dist = p.distance(a + d * t) + from.filter(|f| f.is_finite()).map_or(0.0, |f| self.apart(s, f) / 2.0);
            if dist.is_finite() && best.is_none_or(|(b, _)| dist < b) {
                best = Some((dist, s));
            }
        }
        best
    }
    /// How far apart arc lengths `s` and `f` are along the spine: the shorter way round a closed
    /// spine, across its first anchor.
    pub fn apart(&self, s: f64, f: f64) -> f64 {
        let len = self.length();
        let d = (s - f).abs();
        if self.closed && len > 0.0 { d.rem_euclid(len).min(len - d.rem_euclid(len)) } else { d }
    }
    /// Point and tangent angle (radians) at arc-length fraction `f` (0..1).
    pub fn at(&self, f: f64) -> (Point, f64) {
        self.at_length(f.clamp(0.0, 1.0) * self.length())
    }
    /// Point and tangent angle (radians) at arc length `s` (clamped to the spine). The point and
    /// tangent come from the original curve at that arc length, not from the flattened polyline: a
    /// flattened chord's direction is piecewise constant, so steps oriented to a curved spine with
    /// `Align to Path` jump between chords instead of following the curve smoothly.
    pub fn at_length(&self, s: f64) -> (Point, f64) {
        let s = if s.is_finite() { s.clamp(0.0, self.length()) } else { 0.0 };
        let sp = &self.subpath;
        let n = sp.segment_count();
        if n == 0 {
            return (self.pts.first().copied().unwrap_or_default(), 0.0);
        }
        let i = segment_at(&self.anchors, n, s, || {});
        self.on_segment(i, s)
    }

    /// Arc length at the start and at the end of segment `i`.
    fn segment_span(&self, i: usize) -> (f64, f64) {
        let start = if i == 0 { 0.0 } else { self.anchor_length(i).unwrap_or(0.0) };
        (start, self.anchor_length(i + 1).unwrap_or(self.length()))
    }

    /// Point and tangent angle of segment `i` at arc length `s`, which is clamped to the segment.
    fn on_segment(&self, i: usize, s: f64) -> (Point, f64) {
        let c = self.subpath.segment(i);
        let (start, end) = self.segment_span(i);
        let local_s = (s - start).max(0.0) / (end - start).max(1e-12) * c.arclen(1e-9);
        let t = c.inv_arclen(local_s, 1e-9).clamp(0.0, 1.0);
        let e = c.eval(t);
        let tv = c.deriv().eval(t).to_vec2();
        // Where a handle sits on its anchor the derivative vanishes there: take the
        // direction between points a little before and after instead.
        let tv = if tv.hypot2() < 1e-24 { c.eval((t + 1e-3).min(1.0)) - c.eval((t - 1e-3).max(0.0)) } else { tv };
        (Point::new(e.x, e.y), tv.y.atan2(tv.x))
    }

    /// Tangent angle (radians) at arc length `s` of the segment that leaves it: the first one that
    /// ends past `s`, or the last one when none does. Where [`Spine::at_length`] takes the
    /// direction a spine arrives at an anchor with, this takes the one it goes on with.
    pub fn leaving_angle(&self, s: f64) -> f64 {
        let s = if s.is_finite() { s.clamp(0.0, self.length()) } else { 0.0 };
        let n = self.subpath.segment_count();
        if n == 0 {
            return 0.0;
        }
        let ends = self.anchors.get(1..n.min(self.anchors.len())).unwrap_or_default();
        let i = ends.partition_point(|&end| end <= s).min(n - 1);
        self.on_segment(i, s).1
    }
}

/// The segment of a spine with `n` segments (`n > 0`) that holds arc length `s`: the first one whose
/// end is at or past `s`, or the last one when none is. `anchors` holds the arc length at each
/// anchor, so segment `i` ends at `anchors[i + 1]`, and the last segment of a closed spine, which has
/// no entry for its end, ends at the spine's length. The lengths never decrease (each is a sum of
/// distances that are not negative, at most `+inf` and never NaN), so a binary search finds the
/// segment in about `log2(n)` comparisons. `probe` is called once for each comparison.
fn segment_at(anchors: &[f64], n: usize, s: f64, mut probe: impl FnMut()) -> usize {
    let ends = anchors.get(1..n.min(anchors.len())).unwrap_or_default();
    ends.partition_point(|&end| {
        probe();
        end < s
    })
    .min(n.saturating_sub(1))
}

/// The anchor of the first subpath each key sits on, when they are all valid for `n` anchors.
fn pinned(spec: &BlendSpec, keys: usize, n: usize) -> Option<Vec<usize>> {
    (spec.key_anchors.len() == keys && keys >= 2 && spec.key_anchors.iter().all(|a| (*a as usize) < n))
        .then(|| spec.key_anchors.iter().map(|a| *a as usize).collect())
}

/// The spine of a blend of `keys` and the anchor of it each key sits on:
/// - without a stored spine: the straight lines between the key centres;
/// - a pinned spine (`key_anchors`): the stored spine's first subpath with each key's anchor (and
///   its handles) moved onto the key's centre, so moving a key moves its end of the spine;
/// - a spine from Replace Spine: its first subpath, `None` for the anchors (the keys spread
///   evenly along it by arc length) while the keys sit there; once one is moved off, pinned as
///   above at the anchors where they were spread.
///
/// `None` for a blend made without a spine ([`BlendSpec::no_spine`]).
pub fn blend_spine(keys: &[Arc<Node>], spec: &BlendSpec) -> Option<(PathData, Option<Vec<usize>>)> {
    if spec.no_spine {
        return None;
    }
    layout_spine(keys, spec)
}

/// The line the steps of a blend of `keys` are placed along: [`blend_spine`]'s path for a blend
/// with a spine, and the straight lines between the key centers, in key order, for a blend made
/// without one ([`BlendSpec::no_spine`]). For a blend without a spine the line places the steps
/// only; it is not a spine and is not drawn as one. `None` with fewer than two keys.
pub fn blend_layout_line(keys: &[Arc<Node>], spec: &BlendSpec) -> Option<PathData> {
    layout_spine(keys, spec).map(|(path, _)| path)
}

/// The spine `spec` stores, unless the blend was made without one.
fn stored_spine(spec: &BlendSpec) -> Option<&PathData> {
    spec.spine.as_ref().filter(|_| !spec.no_spine)
}

/// [`blend_spine`] for placing the steps: a blend made without a spine still places them on the
/// straight lines between its key centers.
fn layout_spine(keys: &[Arc<Node>], spec: &BlendSpec) -> Option<(PathData, Option<Vec<usize>>)> {
    if keys.len() < 2 {
        return None;
    }
    let Some(stored) = stored_spine(spec) else {
        let centers: Vec<Point> = keys.iter().map(|k| center_of(k)).collect();
        return Some((PathData::single(SubPath::polyline(&centers, false)), Some((0..keys.len()).collect())));
    };
    let mut first = stored.subpaths.first()?.clone();
    let Some(ka) = pinned(spec, keys.len(), first.anchors.len()) else {
        let mut path = PathData::single(first);
        // A key moved off where Replace Spine spread it takes its point of the spine along, as
        // on a pinned spine; otherwise the steps would put it back on the spine (#6809).
        if Spine::new(&path).is_none_or(|sp| keys_spread_along(keys, &sp)) {
            return Some((path, None));
        }
        let Some(mut ka) = spread_anchors(&mut path, keys.len()) else { return Some((path, None)) };
        let mut first = path.subpaths.into_iter().next()?;
        open_at_start(&mut first, &mut ka);
        for (k, &ai) in keys.iter().zip(&ka) {
            if let Some(a) = first.anchors.get_mut(ai) {
                let d = center_of(k) - a.p;
                a.translate(d);
            }
        }
        return Some((PathData::single(first), Some(ka)));
    };
    for (k, &ai) in keys.iter().zip(&ka) {
        let c = center_of(k);
        if let Some(a) = first.anchors.get_mut(ai) {
            let d = c - a.p;
            a.translate(d);
        }
    }
    Some((PathData::single(first), Some(ka)))
}

/// [`blend_spine`] with every key on an anchor: a spine from Replace Spine gets anchors where its
/// keys sit (by arc length), so editing it keeps them in place.
pub fn pin_spine(keys: &[Arc<Node>], spec: &BlendSpec) -> Option<(PathData, Vec<usize>)> {
    // A spine from Replace Spine is pinned as stored, even with a key moved off it (where
    // [`blend_spine`] moves that key's point along): the layout is the same.
    if keys.len() >= 2
        && let Some(first) = stored_spine(spec).and_then(|s| s.subpaths.first())
        && pinned(spec, keys.len(), first.anchors.len()).is_none()
    {
        let mut path = PathData::single(first.clone());
        let mut out = spread_anchors(&mut path, keys.len())?;
        // A closed spine's end keys get points of their own, so that once pinned each still
        // moves only its own end.
        let mut sp = path.subpaths.into_iter().next()?;
        open_at_start(&mut sp, &mut out);
        return Some((PathData::single(sp), out));
    }
    let (path, anchors) = blend_spine(keys, spec)?;
    Some((path, anchors?))
}

/// Where an original displayed anchor sits after pinning inserts new anchors.
pub fn pinned_anchor(mut index: usize, splits: &[(usize, f64, bool)]) -> usize {
    for &(inserted, _, _) in splits {
        if index >= inserted {
            index = index.saturating_add(1);
        }
    }
    index
}

/// A pinned spine and the index changes from the displayed outline.
pub struct EditableSpine {
    pub path: PathData,
    pub anchors: Vec<usize>,
    /// Inserted anchor index, parameter on the current segment and whether it was a line, in insertion order.
    pub splits: Vec<(usize, f64, bool)>,
    /// The outline as it is displayed, before the splits.
    pub displayed: SubPath,
}

/// The spine used by an edit, with ordered splits of the displayed segments. A blend whose
/// displayed spine is already pinned has no splits, even if its saved spine differs.
pub fn pin_spine_for_edit(keys: &[Arc<Node>], spec: &BlendSpec) -> Option<EditableSpine> {
    let (displayed, pinned) = blend_spine(keys, spec)?;
    let mut path = displayed;
    let displayed = path.subpaths.first()?.clone();
    let mut splits = Vec::new();
    let anchors = match pinned {
        Some(anchors) => anchors,
        None => {
            let mut anchors = spread_anchors_recording(&mut path, keys.len(), |_| {}, &mut |i, t, line| splits.push((i, t, line)))?;
            open_at_start(path.subpaths.first_mut()?, &mut anchors);
            anchors
        }
    };
    Some(EditableSpine { path, anchors, splits, displayed })
}

/// Do `keys` sit where a spine from Replace Spine spreads them: evenly along `spine` by arc length
/// (within a hundredth of a point, as [`SpreadLengths::anchor_at_length`] matches anchors)?
fn keys_spread_along(keys: &[Arc<Node>], spine: &Spine) -> bool {
    let k = keys.len();
    keys.iter().enumerate().all(|(i, key)| {
        let f = if k > 1 { i as f64 / (k - 1) as f64 } else { 0.0 };
        center_of(key).distance(spine.at(f).0) < 0.01
    })
}

/// Open closed spine `sp` at its first anchor when the last key sits there with the first (as
/// [`spread_anchors`] puts them): a copy of that anchor at the end takes the closing segment and
/// the last key, so the two end keys move their ends of the spine apart.
fn open_at_start(sp: &mut SubPath, ka: &mut [usize]) {
    let Some(&start) = sp.anchors.first() else { return };
    if !sp.closed || ka.len() < 2 {
        return;
    }
    if let Some(last) = ka.last_mut().filter(|a| **a == 0) {
        *last = sp.anchors.len();
        sp.anchors.push(start);
        sp.closed = false;
    }
}

/// The anchors of `path`'s first subpath that `k` keys spread evenly along it by arc length sit
/// on, splitting segments where none is. `None`, leaving `path` as it was, when the subpath has no
/// length to spread along, when its length is not finite (a path so large its length overflows),
/// or when an arc length it would split at is not finite.
fn spread_anchors(path: &mut PathData, k: usize) -> Option<Vec<usize>> {
    spread_anchors_with(path, k, |_| {})
}

/// [`spread_anchors`], calling `work` for each step of work it does.
fn spread_anchors_with(path: &mut PathData, k: usize, work: impl FnMut(SpreadWork)) -> Option<Vec<usize>> {
    spread_anchors_recording(path, k, work, &mut |_, _, _| {})
}

fn spread_anchors_recording(
    path: &mut PathData,
    k: usize,
    mut work: impl FnMut(SpreadWork),
    split_at: &mut impl FnMut(usize, f64, bool),
) -> Option<Vec<usize>> {
    let sp = path.subpaths.first_mut()?;
    let lengths = SpreadLengths::new(sp, &mut work);
    let total = lengths.total().filter(|t| t.is_finite())?;
    let targets = (1..k.saturating_sub(1)).map(|i| total * i as f64 / (k - 1) as f64);
    let mut out = vec![0usize];
    out.extend(anchors_at_lengths(sp, lengths, targets, &mut work, split_at)?);
    out.push(if sp.closed { 0 } else { sp.anchors.len().saturating_sub(1) });
    Some(out)
}

/// The anchors of `sp` at each arc length in `targets`, in order, splitting segments where none is
/// (see [`SpreadLengths::anchor_at_length`]); `lengths` measures `sp`. The splits are made on a copy
/// of `sp`, which replaces it only when every target has its anchor: `None` leaves `sp` as it was.
fn anchors_at_lengths(
    sp: &mut SubPath,
    mut lengths: SpreadLengths,
    targets: impl IntoIterator<Item = f64>,
    work: &mut impl FnMut(SpreadWork),
    split_at: &mut impl FnMut(usize, f64, bool),
) -> Option<Vec<usize>> {
    let mut split = sp.clone();
    let mut out = Vec::new();
    for s in targets {
        out.push(lengths.anchor_at_length(&mut split, s, work, split_at)?);
    }
    *sp = split;
    Some(out)
}

/// A step of the work [`spread_anchors_with`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpreadWork {
    /// Flattening every segment of the subpath.
    WholePath,
    /// Flattening one segment after a split.
    Segment,
    /// Adding one segment's flattened points to the arc lengths.
    Measure,
    /// Comparing an anchor's arc length with the one looked for.
    Compare,
}

/// Where the measurement of a subpath's flattened points stands at the start of a segment: the last
/// point kept, the arc length there (0 before any point), and how many points were kept.
#[derive(Clone, Copy)]
struct Measured {
    last: Option<Point>,
    len: f64,
    kept: usize,
}

impl Measured {
    const START: Self = Self { last: None, len: 0.0, kept: 0 };

    /// The measurement after `pts`, keeping each point more than 1e-9 from the last one kept, as
    /// [`Spine::new`] does.
    fn then(mut self, pts: &[Point]) -> Self {
        for &p in pts {
            if self.last.is_none_or(|q| q.distance(p) > 1e-9) {
                self.len = match self.last {
                    Some(q) => self.len + q.distance(p),
                    None => 0.0,
                };
                self.last = Some(p);
                self.kept += 1;
            }
        }
        self
    }
}

/// The arc lengths of a subpath's anchors, as [`Spine::new`] measures them, kept up to date while
/// [`spread_anchors`] splits its segments. Each segment is flattened once, and again only when it
/// is split. A split leaves the arc lengths of the anchors before it as they are; those after it
/// are measured again, in order from the split, only as far as the next arc length looked for, so
/// the sums are the same as [`Spine::new`]'s on the split subpath.
struct SpreadLengths {
    /// The finite points the segments flatten to, each segment's in one run.
    pts: Vec<Point>,
    /// Where each segment's run is in `pts`. A split segment's halves get runs at the end, and its
    /// old run is not used again.
    flat: Vec<std::ops::Range<usize>>,
    /// The measurement at the start of each segment, up to the first one not measured since the
    /// last split; after the last segment too once every segment is measured.
    marks: Vec<Measured>,
}

impl SpreadLengths {
    /// Flatten and measure every segment of `sp`.
    fn new(sp: &SubPath, work: &mut impl FnMut(SpreadWork)) -> Self {
        work(SpreadWork::WholePath);
        let n = sp.segment_count();
        let mut lengths = Self { pts: Vec::new(), flat: Vec::with_capacity(n), marks: Vec::with_capacity(n + 1) };
        for i in 0..n {
            let run = lengths.flatten(sp, i);
            lengths.flat.push(run);
        }
        lengths.marks.push(Measured::START);
        lengths.measure_to(f64::INFINITY, work);
        lengths
    }

    /// Flatten segment `i` of `sp` as [`Spine::new`] does, adding its finite points to `pts`, and
    /// return where they are.
    fn flatten(&mut self, sp: &SubPath, i: usize) -> std::ops::Range<usize> {
        let start = self.pts.len();
        let c = sp.segment(i);
        let mut bp = BezPath::new();
        bp.move_to(c.p0);
        if sp.segment_is_line(i) {
            bp.line_to(c.p3);
        } else {
            bp.curve_to(c.p1, c.p2, c.p3);
        }
        craft_geom::kurbo::flatten(bp.iter(), 0.1, |el| {
            if let craft_geom::PathEl::MoveTo(p) | craft_geom::PathEl::LineTo(p) = el
                && p.x.is_finite()
                && p.y.is_finite()
            {
                self.pts.push(p);
            }
        });
        start..self.pts.len()
    }

    /// The subpath's flattened length, `None` when it flattens to fewer than two points.
    fn total(&self) -> Option<f64> {
        self.marks.last().filter(|m| self.marks.len() > self.flat.len() && m.kept >= 2).map(|m| m.len)
    }

    /// Measure the segments that are not measured, from the first, until one starts past `s` (with
    /// two points kept before it) or every one is measured.
    fn measure_to(&mut self, s: f64, work: &mut impl FnMut(SpreadWork)) {
        while let Some(run) = self.flat.get(self.marks.len() - 1) {
            let Some(&m) = self.marks.last() else { return };
            if self.marks.len() >= 2 && m.kept >= 2 && m.len > s {
                return;
            }
            work(SpreadWork::Measure);
            self.marks.push(m.then(self.pts.get(run.clone()).unwrap_or_default()));
        }
    }

    /// The anchor of `sp` at arc length `s`: an existing one within a hundredth of a point, else a
    /// new one splitting the segment there. The segment is the last one starting at or before `s`
    /// (the first one when none does), found by a binary search. `None`, leaving `sp` as it was,
    /// when `s` or the arc length at the end of the segment is not finite, or when `sp` flattens
    /// to fewer than two points.
    fn anchor_at_length(
        &mut self,
        sp: &mut SubPath,
        s: f64,
        work: &mut impl FnMut(SpreadWork),
        split_at: &mut impl FnMut(usize, f64, bool),
    ) -> Option<usize> {
        if !s.is_finite() {
            return None;
        }
        self.measure_to(s, work);
        let n = self.flat.len();
        if self.marks.last().is_none_or(|m| m.kept < 2) {
            return None;
        }
        let starts = &self.marks[..self.marks.len().min(n)];
        let seg = starts
            .partition_point(|m| {
                work(SpreadWork::Compare);
                m.len <= s
            })
            .saturating_sub(1);
        let from = self.marks.get(seg)?.len;
        let to = self.marks.get(seg + 1)?.len;
        if s - from < 0.01 {
            return Some(seg);
        }
        if to - s < 0.01 {
            return Some((seg + 1) % sp.anchors.len().max(1));
        }
        if !from.is_finite() || !to.is_finite() {
            return None;
        }
        let c = sp.segment(seg);
        // The flattened length and the curve's own differ slightly: scale into the curve's.
        let arc = c.arclen(1e-4).max(1e-12);
        let t = c.inv_arclen((s - from) / (to - from).max(1e-12) * arc, 1e-4).clamp(1e-4, 1.0 - 1e-4);
        if !t.is_finite() {
            return None;
        }
        let line = sp.segment_is_line(seg);
        let at = sp.insert_anchor(seg, t);
        split_at(at, t, line);
        work(SpreadWork::Segment);
        work(SpreadWork::Segment);
        let halves = [self.flatten(sp, seg), self.flatten(sp, seg + 1)];
        self.flat.splice(seg..=seg, halves);
        self.marks.truncate(seg + 1);
        Some(at)
    }
}

/// Where a blend's keys and steps go along its spine (see [`blend_spine`]).
struct Rail {
    spine: Spine,
    /// Arc length of each key.
    stops: Vec<f64>,
    centers: Vec<Point>,
    /// With Align to Path, where the direction of the objects between keys `i` and `i + 1` comes
    /// from; empty with Align to Page.
    spans: Vec<SpanAngle>,
    /// With Align to Path, the spine's direction at the key nearest its start (the first key,
    /// unless the keys sit on its anchors in another order): each object turns by how far the
    /// spine's direction where it sits has turned from this one, so that key, and every object on a
    /// straight spine, keeps its drawn orientation. `None` when the objects do not turn: Align to
    /// Page, or no two neighboring keys are [`MIN_TURN_SPAN`] apart along the spine.
    reference: Option<f64>,
}

/// Where the direction of the objects between two neighboring keys comes from, with Align to Path.
#[derive(Clone, Copy)]
enum SpanAngle {
    /// The spine's direction where each object sits: the keys are at least [`MIN_TURN_SPAN`] apart.
    Own,
    /// Every object between keys less than [`MIN_TURN_SPAN`] apart takes the direction at the
    /// shared key of the only neighboring long span when there is just one. Otherwise, of the
    /// nearest long spans on either side in key order, the one whose shared key is earlier along
    /// the spine supplies the direction. Ties favor the preceding span in key order.
    Fixed(f64),
    /// No direction: no two neighboring keys are [`MIN_TURN_SPAN`] apart.
    Flat,
}

impl SpanAngle {
    /// The direction of an object where the spine's own direction is `own`.
    fn of(self, own: impl FnOnce() -> f64) -> Option<f64> {
        match self {
            SpanAngle::Own => Some(own()),
            SpanAngle::Fixed(a) => Some(a),
            SpanAngle::Flat => None,
        }
    }
}

/// Angle `a` the short way round: from -π to π, so a full turn counts as none.
fn short_turn(a: f64) -> f64 {
    (a + PI).rem_euclid(2.0 * PI) - PI
}

/// Shortest arc length, in points, between two neighboring keys whose spine direction turns the
/// objects between them with Align to Path. The direction of a shorter stretch, such as the line
/// between the centers of two keys drawn round one center, turns right round when one of them
/// moves a fraction of a point.
const MIN_TURN_SPAN: f64 = 0.5;

impl Rail {
    /// `None` when nothing moves: no stored spine and the steps keep the page's orientation.
    fn new(keys: &[Arc<Node>], spec: &BlendSpec) -> Option<Self> {
        let rotate = spec.orientation == BlendOrientation::AlignToPath;
        if stored_spine(spec).is_none() && !rotate {
            return None;
        }
        let (path, anchors) = layout_spine(keys, spec)?;
        let spine = Spine::new(&path)?;
        let total = spine.length();
        let k = keys.len();
        let stops = match anchors {
            Some(ka) => {
                let mut v: Vec<f64> = Vec::with_capacity(k);
                let mut used = HashSet::new();
                for a in ka {
                    let mut s = spine.anchor_length(a).unwrap_or(0.0);
                    let back = !used.insert(a);
                    // On a closed spine the key back at the start sits at its far end. One on an
                    // anchor of its own in the same place sits there with the key before it.
                    if spine.closed
                        && let Some(prev) = v.last()
                        && s <= *prev + 1e-9
                        && (back || s < *prev - 1e-9)
                    {
                        s += total;
                    }
                    v.push(s);
                }
                v
            }
            None => (0..k)
                .map(|i| {
                    // The last key must land exactly at the end of a lap on a closed spine.
                    if k >= 2 && i == k - 1 { total } else { total * i as f64 / (k - 1).max(1) as f64 }
                })
                .collect(),
        };
        let spans = if rotate { span_angles(&spine, &stops) } else { Vec::new() };
        let mut rail = Self { spine, stops, centers: keys.iter().map(|k| center_of(k)).collect(), spans, reference: None };
        let nearest_start = (0..rail.stops.len()).min_by(|&a, &b| rail.stops[a].total_cmp(&rail.stops[b]));
        rail.reference = nearest_start.and_then(|i| {
            let raw = rail.stops[i];
            let s = Self::on_spine(&rail.spine, raw);
            rail.angle(i, 0.0, s, Self::arriving(&rail.spine, raw))
        });
        Some(rail)
    }

    /// The direction the spine arrives at arc length `s` with. At the end of a lap round a closed
    /// spine that is the closing segment's direction, not the first segment's.
    fn arriving(spine: &Spine, s: f64) -> f64 {
        let on = Self::on_spine(spine, s);
        spine.at_length(if Self::is_lap_end(spine, s, on) { spine.length() } else { on }).1
    }

    /// A positive arc length `raw` ends a lap on a closed spine when `wrapped` is exactly zero.
    fn is_lap_end(spine: &Spine, raw: f64, wrapped: f64) -> bool {
        spine.closed && raw > 0.0 && wrapped <= 0.0
    }

    /// With Align to Path, the direction of the object at `t` between keys `i` and `i + 1`, at arc
    /// length `s` where the spine arrives with direction `arriving` ([`Spine::at_length`]'s). A key
    /// (`t` = 0) takes the direction of the span between it and its neighbor nearer the spine's
    /// start, as the spine arrives at it; a key with no such neighbor takes the direction of the
    /// span to its nearer neighbor, as the spine leaves it. So a key's direction depends on where
    /// the keys sit along the spine, not on their order. `None` with Align to Page, or when the
    /// spine gives no direction ([`SpanAngle::Flat`]).
    fn angle(&self, i: usize, t: f64, s: f64, arriving: f64) -> Option<f64> {
        let last = self.spans.len().checked_sub(1)?;
        if t > 0.0 {
            return self.spans.get(i.min(last))?.of(|| arriving);
        }
        let here = *self.stops.get(i)?;
        // Each neighbor as the span between it and the key, and its arc length.
        let prev = i.checked_sub(1).and_then(|j| self.stops.get(j).map(|&o| (j, o)));
        let next = self.stops.get(i + 1).map(|&o| (i, o));
        let neighbors = || [prev, next].into_iter().flatten();
        let earlier = neighbors().filter(|&(_, o)| o < here).max_by(|a, b| a.1.total_cmp(&b.1));
        let (span, leaving) = match earlier {
            Some((span, _)) => (span, false),
            None => (neighbors().min_by(|a, b| a.1.total_cmp(&b.1))?.0, true),
        };
        self.spans.get(span.min(last))?.of(|| if leaving { self.spine.leaving_angle(s) } else { arriving })
    }

    /// Arc length `s` brought onto `spine`: round a closed spine, as many times as it is long.
    fn on_spine(spine: &Spine, s: f64) -> f64 {
        if spine.closed { s.rem_euclid(spine.length().max(1e-12)) } else { s }
    }

    /// Arc length between keys `i` and `i + 1`.
    fn len(&self, i: usize) -> f64 {
        match (self.stops.get(i), self.stops.get(i + 1)) {
            (Some(a), Some(b)) => (b - a).abs(),
            _ => 0.0,
        }
    }

    /// Move `n`, the object at `t` between keys `i` and `i + 1` (a key at `t` = 0), onto the
    /// spine: by how far the spine there is from the straight line between the key centres (so
    /// steps keep their own interpolated position on a straight spine), turned with Align to Path
    /// by how far the spine's direction there has turned from its direction at the key nearest its
    /// start ([`Rail::reference`]).
    fn place(&self, n: &mut Node, i: usize, t: f64) {
        let m = self.transform(n, i, t);
        if m != Affine::IDENTITY {
            n.transform(m, false);
        }
    }

    fn transform(&self, n: &Node, i: usize, t: f64) -> Affine {
        let (Some(&s0), Some(&c0)) = (self.stops.get(i), self.centers.get(i)) else { return Affine::IDENTITY };
        let (raw, base) = match (self.stops.get(i + 1), self.centers.get(i + 1)) {
            (Some(&s1), Some(&c1)) if t > 0.0 => (lerp_f64(s0, s1, t), c0.lerp(c1, t)),
            _ => (s0, c0),
        };
        let s = Self::on_spine(&self.spine, raw);
        let (p, arriving) = self.spine.at_length(s);
        let off = p - base;
        let mut m = if off.hypot() > 1e-9 { Affine::translate(off) } else { Affine::IDENTITY };
        let ang = self
            .reference
            .and_then(|r| {
                let arriving = if Self::is_lap_end(&self.spine, raw, s) { self.spine.at_length(self.spine.length()).1 } else { arriving };
                Some(short_turn(self.angle(i, t, s, arriving)? - r))
            })
            .unwrap_or(0.0);
        if ang.abs() > 1e-12 {
            let c = (center_of(n) + off).to_vec2();
            m = Affine::translate(c) * Affine::rotate(ang) * Affine::translate(-c) * m;
        }
        m
    }
}

#[cfg(test)]
thread_local! {
    /// How many times blend key transforms were computed on this thread.
    pub(crate) static PLACED_EVALUATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Returns where the objects between neighboring keys at arc lengths `stops` along `spine` get
/// their directions. Each run of consecutive short spans borrows one direction from its bordering
/// long spans. If both exist, the run uses the direction at the shared key earlier along the
/// spine. Ties favor the preceding span in key order. If only one donor exists, it supplies the
/// direction. If neither exists, the run stays flat.
fn span_angles(spine: &Spine, stops: &[f64]) -> Vec<SpanAngle> {
    let spans = stops.len().saturating_sub(1);
    let long = |j: usize| matches!((stops.get(j), stops.get(j + 1)), (Some(a), Some(b)) if (b - a).abs() >= MIN_TURN_SPAN);
    // Use the leaving direction at `s` if the donor's other key is farther along the spine.
    // Use the arriving direction otherwise.
    let at = |s: f64, other: f64| {
        if s < other { spine.leaving_angle(Rail::on_spine(spine, s)) } else { Rail::arriving(spine, s) }
    };
    let mut out: Vec<SpanAngle> = (0..spans).map(|j| if long(j) { SpanAngle::Own } else { SpanAngle::Flat }).collect();
    if out.iter().all(|a| matches!(a, SpanAngle::Own)) {
        return out;
    }
    let mut next_start = 0;
    for run in out.split_mut(|angle| matches!(angle, SpanAngle::Own)) {
        let start = next_start;
        let end = start + run.len();
        next_start = end + 1;
        if run.is_empty() {
            continue;
        }

        let before = start.checked_sub(1).and_then(|j| stops.get(start).zip(stops.get(j)));
        let after = stops.get(end).zip(stops.get(end + 1));
        let donor = match (before, after) {
            (Some((shared, _)), Some((next_shared, _))) if next_shared < shared => after,
            (Some(_), _) => before,
            (None, _) => after,
        };
        if let Some((&shared, &other)) = donor {
            run.fill(SpanAngle::Fixed(at(shared, other)));
        }
    }
    out
}

/// Each transform maps a key's stored coordinates to its displayed position. The transforms follow key order.
pub fn blend_key_transforms(keys: &[Arc<Node>], spec: &BlendSpec) -> Vec<Affine> {
    #[cfg(test)]
    PLACED_EVALUATED.with(|c| c.set(c.get() + 1));
    let rail = (keys.len() >= 2).then(|| Rail::new(keys, spec)).flatten();
    keys.iter().enumerate().map(|(i, key)| rail.as_ref().map_or(Affine::IDENTITY, |rail| rail.transform(key, i, 0.0))).collect()
}

/// A box round everything a blend of `keys` can paint once [`Rail::place`] puts its keys and steps
/// on its spine, turned to it with Align to Path: the spine's box grown by three times the sum of
/// the farthest any key paints from its centre and the farthest a step next to a single point key
/// paints past its shape ([`point_pair_pad`]). A step's shape lies within that distance of the point on the
/// spine it is moved to, and so does its own centre, which it turns about. `None` when nothing
/// moves.
pub(crate) fn rail_reach(keys: &[Arc<Node>], spec: &BlendSpec, symbols: Option<&crate::SymbolBoxes>) -> Option<Rect> {
    if stored_spine(spec).is_none() && spec.orientation != BlendOrientation::AlignToPath {
        return None;
    }
    let spine = layout_spine(keys, spec)?.0.bounds()?;
    let radius = keys
        .iter()
        .filter_map(|k| {
            let (c, b) = (center_of(k), k.visual(symbols)?);
            let corners = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x0, b.y1), Point::new(b.x1, b.y1)];
            Some(corners.into_iter().map(|q| (q - c).hypot()).fold(0.0, f64::max))
        })
        .fold(0.0, f64::max);
    // Steps next to a key that is a single point can paint farther than either key.
    let pad = keys
        .windows(2)
        .map(|w| match w {
            [x, y] => point_pair_pad(x, y, symbols),
            _ => 0.0,
        })
        .fold(0.0, f64::max);
    let radius = radius + pad;
    Some(spine.inflate(3.0 * radius, 3.0 * radius))
}

// =====================================================================================
// Blend evaluation
// =====================================================================================

/// Whether `n`, every part of it, paints opaquely with Normal blending and no opacity mask or
/// effect: knocking such objects out of each other changes nothing.
fn paints_opaquely(n: &Node) -> bool {
    let paint = |p: &Paint| match p {
        Paint::Gradient(g) => g.gradient.stops.iter().all(|s| s.opacity >= 1.0),
        Paint::Pattern { .. } => false,
        _ => true,
    };
    n.opacity >= 1.0
        && n.blend == vectorcraft_color::BlendMode::Normal
        && n.extras().mask.is_none()
        && n.appearance.effects.is_empty()
        && n.appearance
            .items
            .iter()
            .all(|i| i.opacity() >= 1.0 && i.blend() == vectorcraft_color::BlendMode::Normal && i.effects().is_empty() && paint(i.paint()))
        && n.children().is_none_or(|c| c.iter().all(|c| paints_opaquely(c)))
}

/// Whether knocking out the children of `n` (a blend's evaluated steps) shows: some step is
/// translucent or blends.
pub fn knockout_shows(n: &Node) -> bool {
    n.children().is_some_and(|c| !c.iter().all(|c| paints_opaquely(c)))
}

/// [`knockout_shows`] for evaluated steps.
pub fn steps_knockout_shows(steps: &[Arc<Node>]) -> bool {
    !steps.iter().all(|c| paints_opaquely(c))
}

/// Most steps a blend makes in all, the steps of the blends inside its keys and steps included.
/// Each step of a blend whose keys are blends is a copy of one of them, which makes its own steps
/// when drawn, so nesting multiplies the step counts capped pair by pair: five levels of 15 steps
/// are 1.3 million steps from a 23 KB file, 3.4 GB to draw (#3579). Past it, a blend makes
/// proportionally fewer steps between each pair of keys ([`fit_steps`]).
pub const MAX_BLEND_STEPS: usize = 100_000;

/// The steps between each pair of keys, as the blend's spacing asks for them.
fn requested_steps(keys: &[Arc<Node>], spec: &BlendSpec, rail: Option<&Rail>) -> Vec<usize> {
    keys.windows(2)
        .enumerate()
        .map(|(i, w)| match w {
            [a, b] => match spec.plate_color_distances.get(i) {
                Some(distance) if matches!(spec.spacing, BlendSpacing::SmoothColor) => {
                    let (source_a, source_b) = spec.plate_source_keys.get(i).zip(spec.plate_source_keys.get(i + 1)).unwrap_or((a, b));
                    smooth_steps(source_a, source_b, *distance)
                }
                _ => {
                    let len = rail.map_or_else(|| center_of(a).distance(center_of(b)), |r| r.len(i));
                    blend_step_count_with_rings(a, b, spec.spacing, len, spec.rings)
                }
            },
            _ => 0,
        })
        .collect()
}

/// Retain the composite keys and Smooth Color's color or opacity differences before turning the keys into plate grays.
pub fn retain_plate_sources(keys: &[Arc<Node>], spec: &mut BlendSpec) {
    if matches!(spec.spacing, BlendSpacing::SmoothColor) {
        spec.plate_color_distances = keys.iter().zip(keys.iter().skip(1)).map(|(a, b)| color_distance(a, b, spec.rings)).collect();
        spec.plate_source_keys = keys.to_vec();
    }
}

/// Most steps `spacing` makes between keys `a` and `b`, whatever their size and distance
/// ([`blend_step_count`]'s clamps). A copy of a blend keeps its colors and opacities
/// ([`Shape::Other`]), so when Smooth Color counts by color or opacity, it makes no more steps
/// than that difference asks for at any scale or rotation. A copy turned by Align to Path can
/// measure its edges differently, so it counts as up to 1000. `rings` is [`BlendSpec::rings`].
/// `retained` is the composite difference a separation plate kept ([`retain_plate_sources`]).
fn most_steps(a: &Node, b: &Node, spacing: BlendSpacing, rings: bool, retained: Option<Option<f64>>) -> usize {
    match spacing {
        BlendSpacing::Steps(n) => n.clamp(1, 1000) as usize,
        BlendSpacing::Distance(_) => 1000,
        BlendSpacing::SmoothColor => match retained.unwrap_or_else(|| color_distance(a, b, rings)) {
            Some(d) if d * 255.0 > 1e-3 => level_steps(d) as usize,
            _ => 1000,
        },
    }
}

/// `want` steps between each pair of keys, fewer where they would make more than
/// [`MAX_BLEND_STEPS`] in all with `keys` steps already made by the keys and `each[i]` made by
/// one step of pair `i` (itself and what the blends in it make): every pair keeps the same share
/// of its steps, rounded down, and none when the keys alone fill the budget.
fn fit_steps(want: &[usize], each: &[usize], keys: usize) -> Vec<usize> {
    let room = MAX_BLEND_STEPS.saturating_sub(keys) as u128;
    let demand = want.iter().zip(each).map(|(&n, &c)| n as u128 * c as u128).fold(0u128, u128::saturating_add);
    if demand <= room {
        return want.to_vec();
    }
    // `demand` is more than `room`, so it isn't 0, and each share is below `n`.
    want.iter().map(|&n| usize::try_from(n as u128 * room / demand).unwrap_or(0)).collect()
}

/// Step weight charged for retained width-profile tuples beyond `2 * MAX_BLEND_PROFILE_POINTS`,
/// so blends between keys with thousands of mandatory steps stay bounded without discarding steps.
fn profile_tuple_weight(tuples: usize) -> usize {
    tuples.saturating_sub(2 * MAX_BLEND_PROFILE_POINTS) / 32
}

/// Mandatory step-knot tuple count for `p` when shifted/thinned, matching `must_keep_at` (both
/// coincident steps `<= 1e-12` and close step pairs `<= 1e-9`).
fn profile_step_tuples(p: &WidthProfile) -> usize {
    let pts = &p.points;
    let mut n = 0usize;
    let mut i = 0;
    while i < pts.len() {
        let mut end = i;
        while end + 1 < pts.len() && (pts[end + 1].0 - pts[end].0).abs() <= 1e-9 {
            end += 1;
        }
        if end > i {
            // Count each distinct position (`<= 1e-12`) in the cluster, emitting 2 tuples where
            // knots are coincident at the same position.
            let mut k = i;
            while k <= end {
                let t = pts[k].0;
                let mut m = k + 1;
                while m <= end && (pts[m].0 - t).abs() <= 1e-12 {
                    m += 1;
                }
                n += if m - k > 1 { 2 } else { 1 };
                k = m;
            }
        }
        i = end + 1;
    }
    n
}

/// Whether two width profiles of `points` points together are too short to pass the free tuples,
/// even with 8 samples from each place to the next and a place at either end for a key without a
/// profile.
fn profiles_cost_nothing(points: usize) -> bool {
    points.saturating_add(2).saturating_mul(8) <= 2 * MAX_BLEND_PROFILE_POINTS
}

/// Step weight of the width profiles in a step between keys drawn as `a` and `b`, read as the keys
/// store them.
fn appearance_profile_weight(a: &Appearance, b: &Appearance, closure: (StrokeClosure, StrokeClosure)) -> usize {
    profile_weight(a, b, closure, closure.1 == StrokeClosure::Open && closure.0 != StrokeClosure::Open, &[])
}

/// [`appearance_profile_weight`], where `folds` says whether an open front key's profile is still
/// to run out and back against a closed back key. It already does in a pair prepared for its steps,
/// whose sample tables are `prepared` ([`prepare_appearance_profiles`]).
fn profile_weight(
    a: &Appearance,
    b: &Appearance,
    closure: (StrokeClosure, StrokeClosure),
    folds: bool,
    prepared: &[Option<PreparedProfile>],
) -> usize {
    // Short and thinned profiles count at most the free tuples, so `alone` they cost nothing.
    let stroke_tuples = |x: &StrokeLayer, y: &StrokeLayer, row: usize, alone: bool| {
        let nx = x.profile.as_ref().map_or(0, |p| p.points.len());
        let ny = y.profile.as_ref().map_or(0, |p| p.points.len());
        // A stroke against a stroke with no paint is not interpolated: the front key's stroke is
        // copied whole into every step, and a back key's stroke is hidden in the nearer key's row.
        match painted_against_none(source_paint(x), source_paint(y), 0.5) {
            // An open front key blended with a closed one runs its stroke out and back, doubling it.
            Some(Side::B) => return if folds { ny.saturating_mul(2) } else { ny },
            Some(Side::A) => return nx.max(ny),
            None => {}
        }
        let sum = nx.saturating_add(ny);
        let sampled = sum.saturating_add(2).saturating_mul(8);
        if sum == 0 || (alone && profiles_cost_nothing(sum)) {
            return 0;
        }
        let xs = if closure.0 == StrokeClosure::Open { 0.0 } else { x.profile_start_norm() };
        let ys = if closure.1 == StrokeClosure::Open { 0.0 } else { y.profile_start_norm() };
        let thinned = (xs - ys).abs() > 1e-12 && closure.0 != StrokeClosure::Mixed && closure.1 != StrokeClosure::Mixed;
        // Thinned profiles get added samples only while they fit MAX_BLEND_PROFILE_POINTS.
        if !thinned {
            if let Some(profile) = prepared.get(row).and_then(Option::as_ref) {
                return profile.samples.len();
            }
            let uniform = uniform_profile();
            return unlimited_profile_samples(x.profile.as_ref().unwrap_or(&uniform), y.profile.as_ref().unwrap_or(&uniform));
        }
        let mandatory = x.profile.as_ref().map_or(0, profile_step_tuples) + y.profile.as_ref().map_or(0, profile_step_tuples);
        let most = mandatory.saturating_add(MAX_BLEND_PROFILE_POINTS);
        if sum <= 2 * MAX_BLEND_PROFILE_POINTS { most.min(sampled).min(2 * MAX_BLEND_PROFILE_POINTS) } else { most.min(sum.saturating_mul(2)) }
    };
    if appearance_stacks_match(a, b) {
        a.items
            .iter()
            .zip(&b.items)
            .enumerate()
            .map(|(row, (x, y))| match (x, y) {
                (AppearanceItem::Stroke(x), AppearanceItem::Stroke(y)) => profile_tuple_weight(stroke_tuples(x, y, row, true)),
                _ => 0,
            })
            .sum()
    } else {
        // Beside the top stroke, a step keeps the nearer key's lower ones.
        let back = lower_profiles(a, profile_points);
        let front = lower_profiles(b, |s| if folds { profile_points(s).saturating_mul(2) } else { profile_points(s) });
        let lower = back.max(front);
        // A front key's stroke against a back key with no stroke row is not interpolated: it is
        // copied whole (out and back when an open key blends with a closed one) or switched in
        // halfway.
        let top = match (a.stroke(), b.stroke()) {
            (Some(x), Some(y)) => stroke_tuples(x, y, 0, lower == 0),
            (None, Some(y)) => {
                let ny = profile_points(y);
                if folds { ny.saturating_mul(2) } else { ny }
            }
            (Some(x), None) => profile_points(x),
            (None, None) => 0,
        };
        profile_tuple_weight(top.saturating_add(lower))
    }
}

fn profile_points(s: &StrokeLayer) -> usize {
    s.profile.as_ref().map_or(0, |p| p.points.len())
}

/// What `points` gives for the strokes of `ap` below its top one, together.
fn lower_profiles(ap: &Appearance, points: impl Fn(&StrokeLayer) -> usize) -> usize {
    let strokes = ap.items.iter().rev().filter_map(|it| if let AppearanceItem::Stroke(s) = it { Some(s) } else { None });
    strokes.skip(1).map(points).fold(0, usize::saturating_add)
}

fn node_profile_weight(n: &Node) -> usize {
    copied_profile_weight(&n.appearance)
}

/// The step weight of the width profiles a step copies with the rows of appearance `ap`, whether or
/// not the rows paint.
fn copied_profile_weight(ap: &Appearance) -> usize {
    let tuples: usize = ap
        .items
        .iter()
        .filter_map(|it| match it {
            AppearanceItem::Stroke(s) => s.profile.as_ref().map(|p| p.points.len()),
            _ => None,
        })
        .sum();
    profile_tuple_weight(tuples)
}

/// The most interior anchors a width profile can sample when two single contours fold together.
fn fold_profile_anchor_bound(a: &Node, b: &Node) -> usize {
    let (a, b) = (contours(a), contours(b));
    let ([a], [b]) = (a.as_slice(), b.as_slice()) else { return 0 };
    if a.closed == b.closed {
        return 0;
    }
    let (open, closed) = if a.closed { (b, a) } else { (a, b) };
    let folded = open.anchors.len().saturating_mul(2).saturating_sub(2);
    folded.max(closed.anchors.len()).saturating_sub(1).min(MAX_BLEND_PROFILE_POINTS)
}

/// Whether keys `a` and `b` can hold a width profile that costs a step more or less once its stroke
/// is turned along the pair's contours ([`reorient_strokes`]), so their steps are counted from the
/// prepared pair. Only strokes of paths turn. Starting a closed contour elsewhere makes at most 8
/// points of each point and 32 more for each key ([`reorient_profile_points`]). An open contour
/// against a closed one first runs out and back ([`fold_stroke`]), so it makes at most 16 and 64.
/// Folded profiles can also gain anchor readings. Reversing an open contour only moves its points.
/// False for profiles that stay too short to cost anything, as the width presets do between closed keys.
fn turning_can_cost(a: &Node, b: &Node) -> bool {
    let contours = |n: &Node| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    match (&a.kind, &b.kind) {
        (NodeKind::Group { .. }, _) | (_, NodeKind::Group { .. }) => member_pairs_of(a, b).is_some_and(|pairs| {
            pairs.into_iter().any(|pair| match pair {
                (Some(x), Some(y)) => turning_can_cost(x, y),
                (Some(x), None) | (None, Some(x)) => turning_can_cost(x, x),
                (None, None) => false,
            })
        }),
        _ if contours(a) && contours(b) => {
            let keys = [a, b].map(|n| {
                let strokes = n.appearance.items.iter().filter_map(|it| match it {
                    AppearanceItem::Stroke(s) => s.profile.as_ref(),
                    _ => None,
                });
                (strokes.fold(0usize, |n, p| n.saturating_add(p.points.len())), StrokeClosure::of(n))
            });
            let open = keys.iter().all(|k| k.1 == StrokeClosure::Open);
            let turned = keys.map(|(points, closure)| match closure {
                _ if open || points == 0 => points,
                StrokeClosure::Closed => points.saturating_mul(8).saturating_add(32),
                StrokeClosure::Open | StrokeClosure::Mixed => points.saturating_mul(16).saturating_add(64),
            });
            let points = turned[0].saturating_add(turned[1]);
            !profiles_cost_nothing(points) || (points > 0 && !profiles_cost_nothing(points.saturating_add(2 * fold_profile_anchor_bound(a, b))))
        }
        _ => false,
    }
}

/// Whether a closed contour of key `a`, and of key `b`, can start elsewhere in some copy of the pair
/// ([`PathPair`]): the first key's only where an anchor of it is picked, and the second's also
/// where it is matched again at each scale. Two keys of one contour each with a pick or a stored
/// match keep their starts.
fn can_start_elsewhere(a: &Node, b: &Node, starts: (Option<usize>, Option<usize>), stored: Option<&BlendPairMatches>) -> (bool, bool) {
    let picked = |s: Option<usize>| s.is_some_and(|s| s > 0);
    let one = |n: &Node| n.path_data().filter(|p| p.subpaths.len() == 1).and_then(|p| p.subpaths.first().cloned());
    let kept = one(a).zip(one(b)).is_some_and(|(x, y)| {
        let counts = match_counts([x.anchors.len(), y.anchors.len()]);
        let winding = [&x, &y].map(|p| (p.area() > 0.0) as i8 - (p.area() < 0.0) as i8);
        let explicit = [(starts.0, &x), (starts.1, &y)].iter().any(|(s, p)| s.is_some_and(|s| s < p.anchors.len()));
        explicit
            || stored.is_some_and(|pair| {
                pair.layout == [counts]
                    && pair.members.is_empty()
                    && matches!(pair.contours.as_slice(), [m] if m.contour == 0
                        && m.start == 0
                        && m.picked == [None; 2]
                        && m.anchors == counts
                        && counts[0] == counts[1]
                        && m.winding == Some(winding)
                        && m.reversed == (winding[0] * winding[1] < 0)
                        && m.fold.is_none()
                        && m.parts.is_empty())
            })
    });
    (picked(starts.0), picked(starts.1) || !kept)
}

/// The most the width profiles in a step between copies of keys `a` and `b` can weigh, at any scale.
/// A copy scaled unevenly starts its contours at other places along them, so its turned profiles
/// can need samples that the keys' own do not. `cut`: the keys whose closed contours can start
/// elsewhere ([`can_start_elsewhere`]).
fn scaled_profile_weight(a: &Node, b: &Node, cut: (bool, bool)) -> usize {
    let closure = (StrokeClosure::of(a), StrokeClosure::of(b));
    let own = appearance_profile_weight(&a.appearance, &b.appearance, closure);
    let contours = |n: &Node| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    if !contours(a) || !contours(b) || !turning_can_cost(a, b) {
        return own;
    }
    let closed = closure == (StrokeClosure::Closed, StrokeClosure::Closed);
    if closure == (StrokeClosure::Open, StrokeClosure::Open) || (closed && cut == (false, false)) {
        // Contours that keep their starts can only run the other way, which moves the points of a
        // profile.
        let mut reversed = a.appearance.clone();
        for item in &mut reversed.items {
            if let AppearanceItem::Stroke(s) = item {
                s.dash = None;
                reorient_stroke(s, Orient { reversed: true, closed, ..Orient::default() }, &[]);
            }
        }
        return own.max(appearance_profile_weight(&reversed, &b.appearance, closure));
    }
    // Turning samples a profile at up to 8 points for each of its own and up to 256 in all, or keeps
    // a longer one's own, and adds fewer than 40 where it is cut ([`reorient_profile_points`]).
    let cut_points = |points: usize| points.max(256.min(points.saturating_mul(8))).saturating_add(40);
    let anchors = fold_profile_anchor_bound(a, b);
    let turned = |s: Option<&StrokeLayer>, closure: StrokeClosure, cut: bool| {
        let Some((s, profile)) = s.and_then(|s| s.profile.as_ref().map(|p| (s, p))) else { return 2 };
        let points = profile.points.len();
        let moved = match closure {
            StrokeClosure::Closed if cut || (anchors > 0 && s.profile_start_norm() > 0.0) => cut_points(points),
            StrokeClosure::Closed => points,
            _ => cut_points(points.saturating_add(1).saturating_mul(2)),
        };
        moved.max(moved.saturating_add(anchors).min(MAX_BLEND_PROFILE_POINTS))
    };
    let sampled = |x: Option<&StrokeLayer>, y: Option<&StrokeLayer>| {
        let points = turned(x, closure.0, cut.0).saturating_add(turned(y, closure.1, cut.1));
        // At most 8 samples from each place to the next, as many as fit 4096, and a second one at
        // each step ([`unlimited_profile_samples`]).
        points.saturating_mul(8).min(points.max(4096).saturating_add(points / 2))
    };
    let turned = if appearance_stacks_match(&a.appearance, &b.appearance) {
        let rows = a.appearance.items.iter().zip(&b.appearance.items);
        rows.map(|row| match row {
            (AppearanceItem::Stroke(x), AppearanceItem::Stroke(y)) if x.profile.is_some() || y.profile.is_some() => {
                profile_tuple_weight(sampled(Some(x), Some(y)))
            }
            _ => 0,
        })
        .fold(0, usize::saturating_add)
    } else {
        // Beside the top stroke, a step keeps the nearer key's lower ones, also turned.
        let lower = |n: &Node, closure: StrokeClosure, cut: bool| {
            lower_profiles(&n.appearance, |s| if s.profile.is_some() { turned(Some(s), closure, cut) } else { 0 })
        };
        let top = sampled(a.appearance.stroke(), b.appearance.stroke());
        profile_tuple_weight(top.saturating_add(lower(a, closure.0, cut.0).max(lower(b, closure.1, cut.1))))
    };
    own.max(turned)
}

/// Which strokes [`StepCount::step`] weighs.
#[derive(Clone, Copy)]
enum StepStrokes<'a> {
    /// The keys' own, where turning them costs nothing.
    Own,
    /// Those of the pair prepared for its steps, turned as the steps read them.
    Turned(&'a Lerp),
    /// The most a copy of the keys can draw at any scale ([`scaled_profile_weight`]), and the keys
    /// whose closed contours can start elsewhere in it.
    Scaled((bool, bool)),
}

/// Counts the steps blends make in all ([`MAX_BLEND_STEPS`]), each object counted once by its
/// address while the count runs.
#[derive(Default)]
struct StepCount {
    known: std::collections::HashMap<(usize, bool), usize>,
}

impl StepCount {
    /// Steps the blends in `n` make in all when drawn, each keeping to [`MAX_BLEND_STEPS`].
    /// `copy`: `n` is part of a blend's step, a copy moved and scaled into place. A blend spaced
    /// by distance, or by Smooth Color, can make more steps scaled up, so a copy counts the most
    /// its spacing can make between each pair ([`most_steps`]), an upper bound for any scale.
    fn node(&mut self, n: &Node, copy: bool) -> usize {
        let at = (std::ptr::from_ref(n) as usize, copy);
        if let Some(&known) = self.known.get(&at) {
            return known;
        }
        let count = match &n.kind {
            NodeKind::Blend { children, spec } if copy => self.most(children, spec),
            NodeKind::Blend { children, spec } => self.blend(children, spec, Rail::new(children, spec).as_ref(), |_, _| ()).1,
            // Each instance draws the source again.
            NodeKind::Repeat(r) => r.instances(None).saturating_mul(self.nodes(&r.source, copy)),
            _ => {
                let inner = self.nodes(n.children().map_or(&[], Vec::as_slice), copy);
                if copy { inner.saturating_add(node_profile_weight(n)) } else { inner }
            }
        };
        self.known.insert(at, count);
        count
    }

    fn nodes(&mut self, nodes: &[Arc<Node>], copy: bool) -> usize {
        nodes.iter().map(|c| self.node(c, copy)).fold(0, usize::saturating_add)
    }

    /// What one step between keys `a` and `b` makes: itself and the steps of the blends in it.
    /// Keys that blend member by member pair as [`member_pairing`] pairs them. For other pairs,
    /// conservatively count the larger of the two keys as a copy, allowing for interpolated profiles.
    fn step(&mut self, a: &Node, b: &Node, strokes: StepStrokes) -> usize {
        let closure = (StrokeClosure::of(a), StrokeClosure::of(b));
        let inner = match member_pairing(a, b) {
            Some((_, pairs)) => {
                let (ga, gb) = (group_appearance(a), group_appearance(b));
                // The steps near a key keep its rows, a hidden stroke's profile included.
                let prof = appearance_profile_weight(ga, gb, closure).max(copied_profile_weight(ga)).max(copied_profile_weight(gb));
                let member = |k: usize| match strokes {
                    StepStrokes::Turned(Lerp { shape: Shape::Group { children, .. }, .. }) => {
                        children.get(k).map_or(StepStrokes::Own, StepStrokes::Turned)
                    }
                    StepStrokes::Scaled(cut) => StepStrokes::Scaled(cut),
                    _ => StepStrokes::Own,
                };
                pairs
                    .into_iter()
                    .enumerate()
                    .map(|(k, (i, j))| match (i.and_then(|i| member_node(a, i)), j.and_then(|j| member_node(b, j)), member(k)) {
                        (Some(x), Some(y), strokes) => self.step(x, y, strokes).saturating_sub(1),
                        (Some(x), None, StepStrokes::Own) | (None, Some(x), StepStrokes::Own) => self.node(x, true),
                        // A member without a counterpart blends with a collapsed copy of itself.
                        (Some(x), None, strokes) | (None, Some(x), strokes) => self.step(x, x, strokes).saturating_sub(1),
                        (None, None, _) => 0,
                    })
                    .fold(prof, usize::saturating_add)
            }
            None => {
                let prof = match strokes {
                    StepStrokes::Own => appearance_profile_weight(&a.appearance, &b.appearance, closure),
                    StepStrokes::Turned(pair) => profile_weight(&pair.a.appearance, &pair.b.appearance, pair.closure, false, &pair.profiles),
                    StepStrokes::Scaled(cut) => scaled_profile_weight(a, b, cut),
                };
                self.node(a, true).max(self.node(b, true)).saturating_add(prof.saturating_sub(node_profile_weight(a).max(node_profile_weight(b))))
            }
        };
        inner.saturating_add(1)
    }

    /// What each step between each pair of `keys` makes ([`Self::step`]), `want[i]` of them asked for
    /// between pair `i`. `keep` gets each pair prepared to weigh its turned strokes, with its place.
    /// A pair is not prepared when it makes no steps, as it has none asked for or the budget, less
    /// the `inside` steps the keys make, leaves it none, or when its turned strokes cost nothing.
    fn steps(&mut self, keys: &[Arc<Node>], spec: &BlendSpec, want: &[usize], inside: usize, mut keep: impl FnMut(usize, Lerp)) -> Vec<usize> {
        let stored = stored_matches(keys, spec);
        // Each step weighs at least 1, so a pair's share ([`fit_steps`]) is 0 when the room split by
        // the steps asked for alone leaves it none.
        let room = MAX_BLEND_STEPS.saturating_sub(inside) as u128;
        let least = want.iter().map(|&n| n as u128).fold(0, u128::saturating_add);
        keys.windows(2)
            .enumerate()
            .map(|(i, w)| match w {
                [a, b] => {
                    let drawn = want.get(i).is_some_and(|&n| n > 0 && n as u128 * room >= least);
                    let turned = (drawn && turning_can_cost(a, b)).then(|| matched_pair(a, b, (spec.start(i), spec.start(i + 1)), stored(i)).0);
                    let made = self.step(a, b, turned.as_ref().map_or(StepStrokes::Own, StepStrokes::Turned));
                    if let Some(pair) = turned {
                        keep(i, pair);
                    }
                    made
                }
                _ => 1,
            })
            .collect()
    }

    /// The steps between each pair of keys a blend makes ([`fit_steps`]), and the steps it makes
    /// in all, its keys' included. `keep` as in [`Self::steps`].
    fn blend(&mut self, keys: &[Arc<Node>], spec: &BlendSpec, rail: Option<&Rail>, keep: impl FnMut(usize, Lerp)) -> (Vec<usize>, usize) {
        let inside = self.nodes(keys, false);
        let want = requested_steps(keys, spec, rail);
        let each = self.steps(keys, spec, &want, inside, keep);
        let kept = fit_steps(&want, &each, inside);
        let total = kept.iter().zip(&each).map(|(&n, &c)| n.saturating_mul(c)).fold(inside, usize::saturating_add);
        (kept, total)
    }

    /// The most steps a copy of a blend makes in all, at any scale: what [`Self::blend`] counts
    /// with [`most_steps`] between each pair, before rounding.
    fn most(&mut self, keys: &[Arc<Node>], spec: &BlendSpec) -> usize {
        let inside = self.nodes(keys, true);
        let stored = stored_matches(keys, spec);
        let pairs = keys.windows(2).enumerate().map(|(i, w)| match w {
            [a, b] => {
                let cut = can_start_elsewhere(a, b, (spec.start(i), spec.start(i + 1)), stored(i));
                let count = most_steps(a, b, spec.spacing, spec.rings, spec.plate_color_distances.get(i).copied());
                self.step(a, b, StepStrokes::Scaled(cut)).saturating_mul(count)
            }
            _ => 0,
        });
        let demand = pairs.fold(0, usize::saturating_add);
        inside.saturating_add(demand.min(MAX_BLEND_STEPS.saturating_sub(inside)))
    }
}

/// How many steps `keys` blended with `spec` make between each pair of keys: as many as the
/// spacing asks for, fewer when they and the steps of the blends nested in them would pass
/// [`MAX_BLEND_STEPS`] ([`blend_expand`] makes these).
pub fn blend_steps(keys: &[Arc<Node>], spec: &BlendSpec) -> Vec<usize> {
    StepCount::default().blend(keys, spec, Rail::new(keys, spec).as_ref(), |_, _| ()).0
}

/// The steps a blend makes ([`blend_steps`]), with what counting them prepared, so drawing them
/// ([`blend_expand_with`]) does not turn the keys' strokes again.
pub(crate) struct CountedBlend {
    rail: Option<Rail>,
    /// The steps between each pair of keys.
    pub(crate) steps: Vec<usize>,
    /// The pairs of keys the count prepared for their steps, by place, as many as fit
    /// [`Self::MAX_POINTS`].
    pairs: HashMap<usize, Lerp>,
}

impl CountedBlend {
    /// Most points ([`Lerp::held_points`]) the prepared pairs kept from the count until the steps
    /// are drawn hold together, so a blend of many or large keys does not hold them all at once.
    /// Other pairs are prepared again.
    const MAX_POINTS: usize = 1 << 16;

    pub(crate) fn new(keys: &[Arc<Node>], spec: &BlendSpec) -> Self {
        let rail = Rail::new(keys, spec);
        let mut pairs = HashMap::new();
        let mut room = Self::MAX_POINTS;
        let keep = |i, pair: Lerp| {
            if let Some(left) = room.checked_sub(pair.held_points()) {
                room = left;
                pairs.insert(i, pair);
            }
        };
        let (steps, _) = StepCount::default().blend(keys, spec, rail.as_ref(), keep);
        Self { rail, steps, pairs }
    }
}

/// Most steps the blends in `n` and its subtree make in all when drawn: a step that copies a
/// blend counts that blend's steps again, and each instance of a repeat counts its source's
/// steps again. Objects that are not blend steps count 0.
pub fn blend_steps_made(n: &Node) -> usize {
    StepCount::default().node(n, false)
}

/// Does each pair of `keys` blended with `spec` ask for the same number of steps
/// ([`blend_step_count`]) when each coordinate it counts from moves by up to `length` points and,
/// for Smooth Color, a nonzero color or opacity difference changes by up to `color` (0 to 1)?
/// False when a count sits that close to where it changes, and for Smooth Color by distance when
/// the keys are at most `4 × length` wide or high. Specified Steps always asks for the same number.
pub fn blend_steps_settled(keys: &[Arc<Node>], spec: &BlendSpec, length: f64, color: f64) -> bool {
    let rail = Rail::new(keys, spec);
    keys.windows(2).enumerate().all(|(i, w)| {
        let [a, b] = w else { return true };
        match spec.spacing {
            BlendSpacing::Steps(_) => true,
            // The count is `len / d` rounded, which grows with `len`.
            BlendSpacing::Distance(d) => {
                let len = rail.as_ref().map_or_else(|| center_of(a).distance(center_of(b)), |r| r.len(i));
                let count = |len: f64| blend_step_count(a, b, BlendSpacing::Distance(d), len);
                count(len - length) == count(len + length)
            }
            BlendSpacing::SmoothColor => smooth_color_settled(a, b, length, color, spec.rings),
        }
    })
}

/// [`blend_steps_settled`] for one pair of Smooth Color keys. Each count [`blend_step_count`]
/// takes grows with what it counts from (the color or opacity difference, the keys' reach,
/// the distance between their edges in key sizes), so the pair is settled when the least and
/// the most of these ask for the same count.
fn smooth_color_settled(a: &Node, b: &Node, length: f64, color: f64, rings: bool) -> bool {
    let bounds = counted_bounds(a).zip(counted_bounds(b));
    let by_level = |d: f64| level_steps(d.max(0.0)) as usize;
    match (color_distance(a, b, rings), bounds) {
        // A small color or opacity difference may cross the threshold for counting by distance.
        // Matching colors and opacities stay matched.
        (Some(d), _) if d > 0.0 && d * 255.0 <= 1e-3 + color * 255.0 => false,
        (Some(d), Some((ba, bb))) if d * 255.0 > 1e-3 => {
            let (ca, cb) = (ba.center(), bb.center());
            let reach =
                [(ca.x - cb.x).abs(), (ca.y - cb.y).abs(), ba.width(), ba.height(), bb.width(), bb.height()].into_iter().fold(0.0f64, f64::max);
            // The centers and sizes move by up to twice `length`.
            let by_density = |r: f64| (8.0 * r.max(0.0) + 0.5).floor().clamp(1.0, 254.0) as usize;
            let least = by_level(d - color).min(by_density(reach - 2.0 * length));
            let most = by_level(d + color).min(by_density(reach + 2.0 * length));
            reach.is_finite() && least == most
        }
        (Some(d), None) if d * 255.0 > 1e-3 => by_level(d - color) == by_level(d + color),
        (_, Some((ba, bb))) => {
            let (w, h) = ((ba.width() + bb.width()) / 2.0, (ba.height() + bb.height()) / 2.0);
            if w <= 4.0 * length || h <= 4.0 * length {
                return false;
            }
            let dx = (ba.x0 - bb.x0).abs().max((ba.x1 - bb.x1).abs());
            let dy = (ba.y0 - bb.y0).abs().max((ba.y1 - bb.y1).abs());
            // Each edge moves by up to `length`: the distances between them by up to twice that,
            // and the mean sizes too.
            let q = |dx: f64, dy: f64, w: f64, h: f64| (dx.max(0.0) / w).max(dy.max(0.0) / h);
            let count = |q: f64| ((q + 0.5).floor() - 1.0).clamp(1.0, 1000.0) as usize;
            let m = 2.0 * length;
            let least = q(dx - m, dy - m, w + m, h + m);
            let most = q(dx + m, dy + m, w - m, h - m);
            least.is_finite() && most.is_finite() && count(least) == count(most)
        }
        (_, None) => true,
    }
}

/// True when any ID is zero or repeats.
pub(crate) fn ambiguous_ids(ids: impl IntoIterator<Item = NodeId>) -> bool {
    let mut seen = HashSet::new();
    ids.into_iter().any(|id| id == NodeId(0) || !seen.insert(id))
}

/// Look up matches by unambiguous ordered key IDs, keeping the first entry for duplicate stored
/// pairs. Generated copies can have ambiguous key IDs. Use a complete match list by position
/// for those keys, or ignore an incomplete list.
fn stored_matches<'a>(keys: &'a [Arc<Node>], spec: &'a BlendSpec) -> impl Fn(usize) -> Option<&'a BlendPairMatches> {
    let ambiguous = !spec.matches.is_empty() && ambiguous_ids(keys.iter().map(|key| key.id));
    let by_position = ambiguous && spec.matches.len() == keys.len().saturating_sub(1);
    let mut index = HashMap::new();
    if !ambiguous {
        index.reserve(spec.matches.len());
        for pair in &spec.matches {
            index.entry(pair.keys).or_insert(pair);
        }
    }
    move |i| {
        if by_position {
            return spec.matches.get(i);
        }
        if ambiguous {
            return None;
        }
        let (a, b) = (keys.get(i)?, keys.get(i + 1)?);
        index.get(&[a.id, b.id]).copied()
    }
}

/// Whether stored member IDs still describe the keys' members: equal lists, or lists of the same
/// length when the keys' path members have zero or repeated IDs, as in a generated copy.
fn same_members(a: &Node, b: &Node, stored: &[[Option<NodeId>; 2]], current: &[[Option<NodeId>; 2]]) -> bool {
    if stored == current {
        return true;
    }
    if stored.len() != current.len() {
        return false;
    }
    // Count path nodes, since several contours of one path legitimately share its ID.
    let member_ids: HashSet<_> = current.iter().flatten().flatten().copied().collect();
    let mut ids = Vec::new();
    for key in [a, b] {
        key.walk(&mut |node| {
            if node.path_data().is_some() && member_ids.contains(&node.id) {
                ids.push(node.id);
            }
        });
    }
    ambiguous_ids(ids)
}

/// Prepare a pair of keys and record its matches. If the traversal finds a different layout or
/// different group members, prepare the entire pair again with fresh matches.
fn matched_pair<'a>(a: &Node, b: &Node, starts: (Option<usize>, Option<usize>), stored: Option<&'a BlendPairMatches>) -> (Lerp, Matcher<'a>) {
    #[cfg(test)]
    PREPARED_PAIRS.with(|pairs| pairs.set(pairs.get() + 1));
    let stored = stored.filter(|pair| !pair.layout.is_empty() && !pair.contours.is_empty());
    let mut matcher = stored.map_or_else(Matcher::default, |pair| Matcher::with_stored(&pair.contours));
    let mut lerp = Lerp::matched(a, b, starts, false, &mut matcher);
    if stored.is_some_and(|pair| pair.layout != matcher.layout || !same_members(a, b, &pair.members, &matcher.members)) {
        matcher = Matcher::default();
        lerp = Lerp::matched(a, b, starts, false, &mut matcher);
    }
    (lerp, matcher)
}

/// The member IDs of the `new` copies of the `old` keys of `pair`, taken by position from the
/// actual contour traversal, which can skip incompatible members or include collapsed
/// counterparts. Returns `None` if the pair does not describe the old keys, or the copies have
/// another layout.
pub(crate) fn remapped_members(
    old: [&Node; 2],
    new: [&Node; 2],
    starts: (Option<usize>, Option<usize>),
    pair: &BlendPairMatches,
) -> Option<Vec<[Option<NodeId>; 2]>> {
    let walked = |[a, b]: [&Node; 2]| {
        let mut matcher = Matcher::with_stored(&pair.contours);
        let _ = Lerp::matched(a, b, starts, false, &mut matcher);
        (matcher.layout == pair.layout).then_some(matcher.members)
    };
    let members = walked(old).filter(|members| same_members(old[0], old[1], &pair.members, members))?;
    walked(new).filter(|copied| copied.len() == members.len())
}

/// How a blend of `keys` matches each pair of neighboring keys' closed contours, for
/// [`BlendSpec::matches`]. Keep the stored matches while the layout, group member order, drawn winding,
/// normalization, and fold hold. Find the best match for the rest. Empty when no pair has closed
/// contours to match.
pub fn blend_matches(keys: &[Arc<Node>], spec: &BlendSpec) -> Vec<BlendPairMatches> {
    let stored = stored_matches(keys, spec);
    let matches: Vec<BlendPairMatches> = keys
        .windows(2)
        .enumerate()
        .map(|(i, pair)| {
            let ids = [pair[0].id, pair[1].id];
            let (_, matcher) = matched_pair(&pair[0], &pair[1], (spec.start(i), spec.start(i + 1)), stored(i));
            BlendPairMatches { keys: ids, layout: matcher.layout, members: matcher.members, contours: matcher.used }
        })
        .collect();
    if matches.iter().all(|p| p.contours.is_empty()) { vec![] } else { matches }
}

std::thread_local! {
    /// Whether [`SingleStrokes`] is on for this thread.
    static SINGLE_STROKES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While one made with `true` is alive, blends evaluated on this thread leave
/// [`BlendSpec::stroke_edges`] out, so that a step draws one stroke for each stroke of its keys;
/// once dropped, the setting before it applies again. A writer that stands a line for every stroke
/// holds one: two strokes on one path would be the same line twice.
#[must_use]
pub struct SingleStrokes(bool);

impl SingleStrokes {
    pub fn set(on: bool) -> Self {
        Self(SINGLE_STROKES.with(|single| single.replace(on)))
    }
}

impl Drop for SingleStrokes {
    fn drop(&mut self) {
        SINGLE_STROKES.with(|single| single.set(self.0));
    }
}

/// Whether a [`SingleStrokes`] made with `true` is in effect on this thread.
pub(crate) fn single_strokes() -> bool {
    SINGLE_STROKES.with(std::cell::Cell::get)
}

/// Evaluate a blend: the keys and generated steps in paint order. The steps keep to
/// [`MAX_BLEND_STEPS`] in all ([`blend_steps`]).
pub fn blend_expand(keys: &[Arc<Node>], spec: &BlendSpec) -> Vec<Node> {
    blend_expand_with(keys, spec, None, None).unwrap_or_default()
}

/// [`blend_expand_measured`] with each step counted as it is, its live objects not evaluated.
pub(crate) fn blend_expand_with(
    keys: &[Arc<Node>],
    spec: &BlendSpec,
    counted: Option<CountedBlend>,
    reserve: Option<fn(usize) -> bool>,
) -> Option<Vec<Node>> {
    blend_expand_measured(keys, spec, counted, reserve, &|step| crate::live::drawn_anchors(step, &std::collections::HashSet::new()))
}

/// Evaluate with an optional placement budget, charging each key and step before copying it.
/// `counted`: the steps of this blend, when they are already counted and its keys charged. Once a
/// step has no room for the anchors that `held` counts in it ([`crate::live::with_copy_room`]), only
/// the keys follow.
pub(crate) fn blend_expand_measured(
    keys: &[Arc<Node>],
    spec: &BlendSpec,
    counted: Option<CountedBlend>,
    reserve: Option<fn(usize) -> bool>,
    held: &dyn Fn(&Node) -> usize,
) -> Option<Vec<Node>> {
    if let Some(reserve) = reserve.filter(|_| counted.is_none())
        && !reserve(keys.iter().fold(0usize, |n, k| n.saturating_add(crate::live::placement_size(k))))
    {
        return None;
    }
    let k = keys.len();
    if k < 2 {
        return Some(keys.iter().map(|n| (**n).clone()).collect());
    }
    let CountedBlend { rail, steps: counts, mut pairs } = counted.unwrap_or_else(|| CountedBlend::new(keys, spec));
    let stored = stored_matches(keys, spec);
    let mut out = Vec::new();
    let pair_count = counts.iter().take(k - 1).filter(|&&n| n > 0).count().max(1);
    let share = RING_WORK / pair_count;
    let limited = crate::live::copy_room_limited();
    let mut room = true;
    for (i, a) in keys.iter().enumerate() {
        let mut key = (**a).clone();
        if let Some(r) = &rail {
            r.place(&mut key, i, 0.0);
        }
        out.push(key);
        let Some(b) = keys.get(i + 1) else { break };
        let n = counts.get(i).copied().unwrap_or(0);
        if n == 0 || !room {
            continue;
        }
        let prepared = pairs.remove(&i);
        let mut lerp = prepared.unwrap_or_else(|| matched_pair(a, b, (spec.start(i), spec.start(i + 1)), stored(i)).0);
        let step_costs = reserve.map(|reserve| (reserve, [lerp.step_objects(false), lerp.step_objects(true)]));
        for j in 1..=n {
            let (t, tc) = step_position(spec, rail.is_some(), j, n);
            if let Some((reserve, costs)) = step_costs
                && !reserve(costs[usize::from(t < 0.5)])
            {
                return None;
            }
            if j == 1 {
                lerp.set_rings(spec.rings, share, RING_HULL_WORK / pair_count / n);
                lerp.set_stroke_edges(spec.stroke_edges && !single_strokes());
            }
            #[cfg(test)]
            EXPANDED_STEPS.with(|steps| steps.set(steps.get() + 1));
            let mut s = lerp.at_eased(t, tc);
            room = !limited || crate::live::take_copy(|| held(&s));
            if !room {
                break;
            }
            if let Some(r) = &rail {
                r.place(&mut s, i, t);
            }
            out.push(s);
        }
    }
    Some(out)
}

/// Where the easing puts the shape and the colours of step `j` (from 1) of `n` between two keys of
/// a blend with a rail to follow or not (`railed`).
fn step_position(spec: &BlendSpec, railed: bool, j: usize, n: usize) -> (f64, f64) {
    // Even position of the step.
    let u = j as f64 / (n + 1) as f64;
    // Easing needs a spine: a blend made without one keeps its steps evenly spaced.
    let eased = railed && spec.eases_along_spine();
    (if eased { spec.ease.apply(u) } else { u }, spec.color_position(u))
}

/// Calls `each` with steps of a blend that show what its steps draw from hidden objects, one at a
/// time until the work is canceled: for each pair of neighboring keys that holds a hidden object, the first and the last step for each combination of the keys that
/// its steps take their content and their paints from. What a step can't interpolate (type and its
/// fonts, symbols, patterns, a copied key) switches halfway, so the steps between those two draw the
/// same. A pair with area type or type on a path gives every step: which of its runs fit depends on
/// each step's own frame or path.
/// The steps are not placed on the spine, and their objects keep the ids of the objects of the keys
/// they are made from ([`Lerp::step`]). A pair without hidden objects gives none: its steps draw
/// only what its keys show.
pub fn blend_steps_from_hidden(keys: &[Arc<Node>], spec: &BlendSpec, each: impl FnMut(Node)) {
    blend_steps_from_undrawn(keys, spec, |n| !n.visible, |_| false, each);
}

/// [`blend_steps_from_hidden`] for the pairs of keys that hold an object `undrawn` picks, such as one
/// at 0% opacity: its steps draw above 0% next to a key that is not. A pair without one that holds an
/// object `drawn` picks gives only the first and the last step for each combination of its keys, with
/// area type or type on a path too: the steps between them interpolate the strokes and shapes of
/// these, but a run can fit in one of them only.
pub fn blend_steps_from_undrawn(
    keys: &[Arc<Node>],
    spec: &BlendSpec,
    undrawn: impl Fn(&Node) -> bool,
    drawn: impl Fn(&Node) -> bool,
    mut each: impl FnMut(Node),
) {
    /// What a key holds.
    #[derive(Default)]
    struct Holds {
        undrawn: bool,
        drawn: bool,
        /// Type that can overflow.
        flows: bool,
    }
    let holds: Vec<Holds> = keys
        .iter()
        .map(|key| {
            let mut holds = Holds::default();
            key.walk(&mut |n| {
                holds.undrawn |= undrawn(n);
                holds.drawn |= drawn(n);
                holds.flows |= matches!(&n.kind, NodeKind::Text(t) if !matches!(t.kind, crate::TextKind::Point));
            });
            holds
        })
        .collect();
    if keys.len() < 2 || !holds.iter().any(|h| h.undrawn || h.drawn) {
        return;
    }
    let CountedBlend { rail, steps, mut pairs } = CountedBlend::new(keys, spec);
    let stored = stored_matches(keys, spec);
    for (i, (pair, holds)) in keys.windows(2).zip(holds.windows(2)).enumerate() {
        let n = steps.get(i).copied().unwrap_or(0);
        let [a, b] = pair else { continue };
        let undrawn = holds.iter().any(|h| h.undrawn);
        if n == 0 || !undrawn && !holds.iter().any(|h| h.drawn) {
            continue;
        }
        let every = undrawn && holds.iter().any(|h| h.flows);
        let mut lerp = pairs.remove(&i);
        // The keys that step `j` copies from; `None` past the ends.
        let sides = |j: usize| {
            (1..=n).contains(&j).then(|| {
                let (t, tc) = step_position(spec, rail.is_some(), j, n);
                (t < 0.5, tc < 0.5)
            })
        };
        for j in 1..=n {
            if crate::cancel::is_cancelled() {
                return;
            }
            if every || sides(j) != sides(j - 1) || sides(j) != sides(j + 1) {
                let (t, tc) = step_position(spec, rail.is_some(), j, n);
                let lerp = lerp.get_or_insert_with(|| matched_pair(a, b, (spec.start(i), spec.start(i + 1)), stored(i)).0);
                each(lerp.step(t, tc, true));
            }
        }
    }
}

#[cfg(test)]
std::thread_local! {
    static EXPANDED_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PREPARED_PAIRS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static MEASURED_RING_KEYS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    fn steps_from_hidden(keys: &[Arc<Node>], spec: &BlendSpec) -> Vec<Node> {
        let mut steps = vec![];
        blend_steps_from_hidden(keys, spec, |step| steps.push(step));
        steps
    }

    /// The steps shown for hidden keys hold what all of the blend's steps hold, few of them however
    /// many it makes, and none for keys that hide nothing.
    #[test]
    fn steps_from_hidden_keys_show_what_every_step_draws() {
        let square = |id, x: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art());
        // A group and a clip group don't pair, so each step copies the nearer one.
        let key = |id, x, clip, name: &str| {
            let mut inside = square(id + 1, x);
            inside.name = Some(name.into());
            Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(inside)], clip })
        };
        let (mut a, b) = (key(1, 0.0, false, "back"), key(3, 50.0, true, "front"));
        let spec = |n| BlendSpec { spacing: BlendSpacing::Steps(n), ..Default::default() };
        let names = |steps: &[Node]| -> HashSet<String> {
            steps.iter().filter(|s| s.visible).flat_map(|s| s.children().unwrap()).filter_map(|c| c.name.clone()).collect()
        };
        assert!(steps_from_hidden(&[Arc::new(a.clone()), Arc::new(b.clone())], &spec(50)).is_empty(), "nothing is hidden");
        a.visible = false;
        let keys = [Arc::new(a), Arc::new(b)];
        for n in [1, 2, 50] {
            let every: Vec<Node> = blend_expand(&keys, &spec(n)).into_iter().filter(|s| s.id == NodeId(0)).collect();
            let shown = steps_from_hidden(&keys, &spec(n));
            assert_eq!(every.len(), n as usize);
            assert_eq!(names(&shown), names(&every), "{n} steps");
            // The first and the last step nearer each key.
            assert_eq!(shown.len(), n.min(4) as usize, "{n} steps");
            // Each keeps the ids of the key it copies; a step halfway copies the second one.
            let mut ids: Vec<_> = shown.iter().map(|s| (s.id.0, s.children().unwrap()[0].id.0)).collect();
            ids.dedup();
            assert_eq!(ids, if n == 1 { vec![(3, 4)] } else { vec![(1, 2), (3, 4)] }, "{n} steps");
        }
    }

    /// Hidden area type gives every step: a frame that grows taller and narrower can fit a run only
    /// in the steps between the first and the last.
    #[test]
    fn steps_from_hidden_area_type_show_every_frame() {
        let key = |id, width, height, visible| {
            let mut t = crate::TextObject::point(Point::ZERO, "Hi", crate::CharStyle::default());
            t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, width, height)) };
            Arc::new(Node { visible, ..Node::new(NodeId(id), NodeKind::Text(Box::new(t))) })
        };
        let keys = [key(1, 60.0, 2.0, true), key(2, 2.0, 60.0, false)];
        let spec = BlendSpec { spacing: BlendSpacing::Steps(9), ..Default::default() };
        let frames = |steps: Vec<Node>| -> Vec<Rect> {
            let frame = |s: Node| if let NodeKind::Text(t) = &s.kind { t.area_frame().unwrap().bounds().unwrap() } else { panic!("a type step") };
            steps.into_iter().map(frame).collect()
        };
        let shown = frames(steps_from_hidden(&keys, &spec));
        assert_eq!(shown.len(), 9);
        assert_eq!(shown, frames(blend_expand(&keys, &spec).into_iter().filter(|s| s.id == NodeId(0)).collect()));
    }

    /// Shrink Text to Fit draws each step's type at the size its own frame needs, so a step between
    /// frames of two sizes does not keep the nearer key's fit, nor the bounds that would keep it from
    /// being laid out for its own. Steps between equal frames do.
    #[test]
    fn steps_of_shrunk_area_type_keep_a_fit_only_in_the_frame_it_was_measured_for() {
        let key = |id, width: f64, fit| {
            let mut t = crate::TextObject::point(Point::ZERO, "Hi", crate::CharStyle::default());
            t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, width, 20.0)) };
            t.area.fit = crate::AreaFit::ShrinkText { min_percent: 10.0 };
            t.cached_bounds = Some(Rect::new(0.0, 0.0, width, 20.0));
            t.cache_fit(fit);
            t.xf = Affine::translate((0.0, 50.0 * id as f64));
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
        let kept = |keys: [Arc<Node>; 2]| -> Vec<(f64, bool)> {
            let steps = blend_expand(&keys, &spec).into_iter().filter(|s| s.id == NodeId(0));
            steps.map(|s| if let NodeKind::Text(t) = &s.kind { (t.fit_scale(), t.cached_bounds.is_some()) } else { panic!("a type step") }).collect()
        };
        assert_eq!(kept([key(1, 60.0, 0.75), key(2, 20.0, 0.25)]), [(1.0, false); 3]);
        assert_eq!(kept([key(1, 60.0, 0.75), key(2, 60.0, 0.75)]), [(0.75, true); 3]);
    }

    /// Area type picked as drawn gives the first and the last step nearer each key, however many
    /// steps the blend has; area type picked as undrawn gives every step.
    #[test]
    fn steps_from_drawn_area_type_are_the_outer_ones() {
        let key = |id, width| {
            let mut t = crate::TextObject::point(Point::ZERO, "Hi", crate::CharStyle::default());
            t.kind = crate::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, width, 20.0)) };
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(t))))
        };
        let keys = [key(1, 10.0), key(2, 110.0)];
        let spec = BlendSpec { spacing: BlendSpacing::Steps(9), ..Default::default() };
        let widths = |undrawn: bool, drawn: bool| -> Vec<f64> {
            let mut out = vec![];
            let each = |s: Node| {
                let NodeKind::Text(t) = &s.kind else { panic!("a type step") };
                out.push(t.area_frame().unwrap().bounds().unwrap().width().round());
            };
            blend_steps_from_undrawn(&keys, &spec, |_| undrawn, |_| drawn, each);
            out
        };
        assert_eq!(widths(false, true), [20.0, 50.0, 60.0, 100.0]);
        assert_eq!(widths(true, true).len(), 9);
        assert!(widths(false, false).is_empty());
    }

    #[test]
    fn review_blend_placement_refuses_before_generating_steps() {
        let key = |x| {
            let art = Node::path(NodeId(1), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art());
            Arc::new(Node::group(NodeId(2), vec![Arc::new(art)]))
        };
        let blend = Node::new(
            NodeId(3),
            NodeKind::Blend {
                children: vec![key(0.0), key(50.0)],
                spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(8), ..Default::default() }),
            },
        );
        EXPANDED_STEPS.with(|steps| steps.set(0));
        assert!(crate::live::expanded_group_bounded(&blend, Default::default(), 6).is_none());
        EXPANDED_STEPS.with(|steps| assert_eq!(steps.get(), 0, "the remaining budget cannot fit even one step"));
        let expected = crate::live::expanded_group(&blend, None);
        let cost = expected.count_with_masks();
        let (actual, used) = crate::live::expanded_group_bounded(&blend, Default::default(), cost).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(used, cost);
    }

    /// A budget that counts anchors takes those that each step holds before the step is made: the
    /// frame matched between two of area type, and a path with live corners without its uncut
    /// outline.
    #[test]
    fn a_budget_that_counts_anchors_charges_each_step_what_it_holds() {
        let zigzag = |n: usize| PathData::single(SubPath::polyline(&(0..n).map(|i| Point::new(i as f64, (i % 2) as f64)).collect::<Vec<_>>(), true));
        let blend = |a, b| {
            let spec = BlendSpec { spacing: BlendSpacing::Steps(8), ..Default::default() };
            Node::new(NodeId(3), NodeKind::Blend { children: vec![Arc::new(a), Arc::new(b)], spec: Box::new(spec) })
        };
        let area = |id, n| {
            let mut text = crate::TextObject::point(Point::ZERO, "Hi", crate::CharStyle::default());
            text.kind = crate::TextKind::Area { frame: zigzag(n) };
            Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
        };
        // Room for the keys and one or two steps of 1000 anchors, also of the steps nearer the frame
        // of four.
        EXPANDED_STEPS.with(|steps| steps.set(0));
        assert!(crate::live::expanded_for_measuring(&blend(area(1, 4), area(2, 1_000)), None, 3_100).is_none());
        EXPANDED_STEPS.with(|steps| assert!(steps.get() <= 2, "{} steps", steps.get()));

        let mut cut = Node::path(NodeId(1), zigzag(100), Appearance::default_art());
        if let NodeKind::Path { live, .. } = &mut cut.kind {
            *live = Some(Box::new(LiveShape::Path { base: zigzag(1_000), radii: vec![], kinds: vec![], radii_relative: false }));
        }
        let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((300.0, 0.0)) });
        // The key keeps its uncut outline, and its four steps have 100 anchors each.
        assert!(crate::live::expanded_for_measuring(&blend(cut, instance), None, 3_000).is_some());
    }

    #[test]
    fn fallback_blend_skips_transforms_of_discarded_root_masks() {
        let path = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut a = Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(path(2))], clip: true });
        let mut b = path(3);
        for key in [&mut a, &mut b] {
            key.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(path(4), true)));
        }
        let lerp = Lerp::new(&a, &b, (None, None));
        assert!([&lerp.a, &lerp.b].iter().all(|key| key.extras().mask.is_none()));
    }

    #[test]
    fn blend_start_eligibility_keeps_indices_through_skipped_paths() {
        let path = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 10.0), Point::new(20.0, 0.0)], false));
        let mut leaf = Node::path(NodeId(1), path, Appearance::default_art());
        assert!(usable_start(&leaf, 0) && usable_start(&leaf, 2));
        assert!(!usable_start(&leaf, 1) && !usable_start(&leaf, 3));
        assert_eq!(pickable_start_points(&leaf, false, None, |_| true).iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 2]);
        leaf.locked = true;
        let last = Node::path(NodeId(2), shapes::rectangle(Rect::new(30.0, 0.0, 40.0, 10.0)), Appearance::default_art());
        for compound in [false, true] {
            let children = vec![Arc::new(leaf.clone()), Arc::new(last.clone())];
            let mut key = Node::new(
                NodeId(3),
                if compound { NodeKind::Compound { children, rule: Default::default() } } else { NodeKind::Group { children, clip: false } },
            );
            let picks = pickable_start_points(&key, false, None, |_| true);
            assert_eq!(picks.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [3, 4, 5, 6]);
            key.locked = true;
            assert!(pickable_start_points(&key, false, None, |_| true).is_empty());
        }
        leaf.locked = false;
        if let NodeKind::Path { guide, path, .. } = &mut leaf.kind {
            *guide = true;
            path.subpaths[0].closed = true;
        }
        assert!(usable_start(&leaf, 1));
        assert_eq!(pickable_start_points(&leaf, false, None, |_| true).len(), 3);
        assert!(
            placed_start_points(&leaf, crate::hit::HitOptions { skip_guides: true, ..Default::default() }, Affine::IDENTITY, |_| true).is_empty()
        );
    }

    #[test]
    fn pickable_blend_starts_follow_retained_source_isolation() {
        let leaf = |id, rect| Arc::new(Node::path(NodeId(id), shapes::rectangle(rect), Appearance::default_art()));
        let sources = Arc::new(Node::group(NodeId(3), vec![leaf(1, Rect::new(0.0, 0.0, 50.0, 50.0)), leaf(2, Rect::new(25.0, 25.0, 75.0, 75.0))]));
        let mut key = Node::group(NodeId(5), vec![sources.clone(), leaf(4, Rect::new(0.0, 0.0, 75.0, 75.0))]);
        key.extras_mut().shaper = Some(Box::default());
        for outline in [false, true] {
            for scope in [None, Some(key.id), Some(NodeId(99))] {
                let points = pickable_start_points(&key, outline, scope, |_| true);
                assert!(!points.is_empty());
                assert!(points.iter().all(|(i, _)| *i >= 8), "retained sources cannot supply picks");
                assert!(points.contains(&(10, Point::new(75.0, 75.0))), "result keeps its stored index");
            }
            let points = pickable_start_points(&key, outline, Some(sources.id), |_| true);
            assert!(points.contains(&(2, Point::new(50.0, 50.0))), "isolated sources are pickable");
            assert!(!points.is_empty());
            assert!(points.iter().all(|(i, _)| *i < 8), "result is hidden during source isolation");
            assert!(pickable_start_points(&key, outline, None, |_| false).is_empty());
        }
        key.extras_mut().shaper = None;
        assert!(pickable_start_points(&key, false, None, |_| true).contains(&(2, Point::new(50.0, 50.0))), "ordinary groups keep source anchors");
    }

    #[test]
    fn pickable_blend_starts_respect_nested_masks_visibility_and_compounds() {
        let leaf = |rect| Arc::new(Node::path(NodeId(0), craft_geom::shapes::rectangle(rect), Appearance::default_art()));
        let group = |children, clip| Arc::new(Node::new(NodeId(0), NodeKind::Group { children, clip }));
        let outer = leaf(Rect::new(0.0, 0.0, 20.0, 20.0));
        let inner = leaf(Rect::new(2.0, 2.0, 40.0, 40.0));
        let art = leaf(Rect::new(5.0, 5.0, 50.0, 50.0));
        let mut hidden = (*art).clone();
        hidden.visible = false;
        let compound = Arc::new(Node::new(NodeId(0), NodeKind::Compound { children: vec![Arc::new(hidden), art], rule: Default::default() }));
        let key = group(vec![outer, group(vec![inner, compound], true)], true);
        for outline in [false, true] {
            let points = pickable_start_points(&key, outline, None, |_| true);
            assert!(points.contains(&(12, Point::new(5.0, 5.0))), "visible compound member keeps its original index");
            assert!(!points.iter().any(|(i, _)| (8..12).contains(i)), "hidden member contributes indices, not picks");
            assert!(!points.iter().any(|(_, p)| p.x > 20.0 || p.y > 20.0), "outer mask clips the nested mask and art");
        }
        let empty = Arc::new(Node::path(NodeId(0), PathData::default(), Appearance::default_art()));
        let key = group(vec![empty, leaf(Rect::new(5.0, 5.0, 10.0, 10.0))], true);
        assert!(pickable_start_points(&key, false, None, |_| true).is_empty(), "an empty mask exposes no art anchors");
        let open = group(vec![leaf(Rect::new(0.0, 0.0, 10.0, 10.0)), leaf(Rect::new(50.0, 50.0, 60.0, 60.0))], false);
        assert!(pickable_start_points(&open, false, None, |_| true).contains(&(6, Point::new(60.0, 60.0))), "ordinary groups do not clip");
    }

    #[test]
    fn blend_start_anchors_include_mask_boundaries_without_pick_tolerance() {
        let leaf = |path| Arc::new(Node::path(NodeId(0), path, Appearance::default_art()));
        let mask = leaf(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)));
        let anchors = [Point::new(100.0, 50.0), Point::new(50.0, 100.0), Point::new(100.0, 100.0), Point::new(100.5, 50.0)];
        // Each boundary point is an open endpoint, so clipping is tested independently of
        // the endpoint-only picking rule.
        let art = leaf(PathData::new(anchors.iter().map(|p| SubPath::polyline(&[*p], false)).collect()));
        let key = Node::new(NodeId(0), NodeKind::Group { children: vec![mask, art], clip: true });
        for outline in [false, true] {
            let picks = pickable_start_points(&key, outline, None, |_| true);
            for (i, p) in anchors[..3].iter().enumerate() {
                assert!(picks.contains(&(4 + i, *p)), "visible boundary anchor retains its index: {p:?}");
            }
            assert!(!picks.iter().any(|(i, _)| *i == 7), "a nearby outside anchor is still clipped");
        }
    }

    #[test]
    fn blend_anchor_queries_prepare_masks_once_and_only_test_nearby_candidates() {
        let leaf = |r| Arc::new(Node::path(NodeId(0), shapes::rectangle(r), Appearance::default_art()));
        let mask = leaf(Rect::new(0.0, 0.0, 1000.0, 1000.0));
        let mut children = vec![mask];
        children.extend((0..100).map(|i| leaf(Rect::new(10.0 + i as f64 * 5.0, 10.0, 12.0 + i as f64 * 5.0, 12.0))));
        let key = Node::new(NodeId(0), NodeKind::Group { children, clip: true });
        let work = || crate::hit::CLIP_WORK.with(std::cell::Cell::get);
        let before = work();
        let points = pickable_start_points(&key, false, None, |p| p.distance(Point::new(10.0, 10.0)) < 4.0);
        assert!(!points.is_empty());
        assert!(points.iter().all(|(_, p)| p.distance(Point::new(10.0, 10.0)) < 4.0));
        let near = work();
        assert!(near.0 - before.0 < points.len(), "several nearby anchors share one prepared mask");
        assert_eq!(near.1 - before.1, points.len(), "distant anchors never reach containment testing");
        assert!(pickable_start_points(&key, false, None, |p| p.x < 0.0).is_empty());
        assert_eq!(work(), near, "no mask is prepared when no candidate is nearby");
    }

    use super::*;
    use crate::appearance::Arrowhead;
    use crate::live::BlendSplit;
    use crate::node::Knockout;
    use craft_geom::{Rect, shapes};

    #[test]
    fn clicked_start_points_pair_up() {
        let a = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut b = shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0));
        b.subpaths[0].anchors.rotate_left(2);
        // Starting both at their anchor 0 pairs each corner of `a` with the opposite one of `b`:
        // the middle step shrinks to a point.
        assert!(PathPair::new(&a, &b, (Some(0), Some(0))).at(0.5).bounds().unwrap().height() < 1e-6);
        // Starting `b` at its anchor 2 (its first corner again) pairs like corners.
        let r = PathPair::new(&a, &b, (Some(0), Some(2))).at(0.5).bounds().unwrap();
        assert!((r.width() - 10.0).abs() < 1e-6 && (r.height() - 10.0).abs() < 1e-6, "{r:?}");
        // Force the opposite pairing by picking the first key's start and the second key's end.
        let line = |x: f64| PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 10.0, 0.0)], false));
        let m = PathPair::new(&line(0.0), &line(100.0), (Some(0), Some(1))).at(0.5);
        assert_eq!(m.subpaths[0].anchors[0].p, Point::new(55.0, 0.0));
    }

    /// Two wavy open lines that cross, the second drawn the other way (right to left), with
    /// different anchor counts, as two Pencil strokes are.
    fn crossing_waves() -> (PathData, PathData) {
        let wave = |n: usize, sign: f64| -> Vec<Point> {
            (0..=n)
                .map(|i| {
                    let x = 200.0 * i as f64 / n as f64;
                    Point::new(x, 50.0 + sign * 30.0 * (x / 200.0 * std::f64::consts::TAU).sin())
                })
                .collect()
        };
        let a = wave(17, 1.0);
        let mut b = wave(9, -1.0);
        b.reverse();
        (PathData::single(SubPath::polyline(&a, false)), PathData::single(SubPath::polyline(&b, false)))
    }

    #[test]
    fn open_paths_drawn_opposite_ways_blend_end_to_end() {
        let (a, b) = crossing_waves();
        // Without clicks, each end blends to the nearer end of the other line: the step halfway
        // spans the lines' width instead of folding up in the middle.
        let mid = PathPair::new(&a, &b, (None, None)).at(0.5);
        let r = mid.bounds().unwrap();
        assert!(r.width() > 199.0, "{r:?}");
        let first = mid.subpaths[0].anchors[0].p;
        assert!(first.distance(Point::new(0.0, 50.0)) < 1e-6, "{first:?}");
        // A click on an anchor in the middle of an open line leaves its direction to the blend.
        let mid = PathPair::new(&a, &b, (Some(8), Some(4))).at(0.5);
        assert!(mid.bounds().unwrap().width() > 199.0);
        // Clicks on an end of each line still pair those ends, even when that twists: A's left
        // end with B's right end.
        let twisted = PathPair::new(&a, &b, (Some(0), Some(0))).at(0.5);
        assert!(twisted.bounds().unwrap().width() < 50.0, "the clicked ends pair up");
        // Clicking an end of only one line turns the other to match it.
        let mid = PathPair::new(&a, &b, (Some(a.subpaths[0].anchors.len() - 1), None)).at(0.5);
        let first = mid.subpaths[0].anchors[0].p;
        assert!(first.distance(Point::new(200.0, 50.0)) < 1e-6, "{first:?}");
        assert!(mid.bounds().unwrap().width() > 199.0);
    }

    #[test]
    fn open_paths_along_one_line_drawn_opposite_ways_blend_end_to_end() {
        // The ends are as far apart paired either way (110 + 90 = 100 + 100), yet B runs back.
        let a = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false));
        let b = PathData::single(SubPath::polyline(&[Point::new(110.0, 0.0), Point::new(100.0, 0.0)], false));
        let mid = PathPair::new(&a, &b, (None, None)).at(0.5);
        let r = mid.bounds().unwrap();
        assert!((r.width() - 10.0).abs() < 1e-9, "the step halfway keeps its length: {r:?}");
        assert_eq!(mid.subpaths[0].anchors[0].p, Point::new(50.0, 0.0));
    }

    #[test]
    fn automatic_turning_preserves_exact_dashes_on_unequal_contours() {
        let keyed = |x: f64, reversed: bool, lengths: [f64; 2], fitted: bool| {
            let subpaths = lengths
                .into_iter()
                .enumerate()
                .map(|(i, length)| {
                    let mut points = [Point::new(x, i as f64 * 20.0), Point::new(x + length, i as f64 * 20.0)];
                    if reversed {
                        points.reverse();
                    }
                    SubPath::polyline(&points, false)
                })
                .collect();
            let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
            appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![2.0, 3.0], offset: 0.0, align_corners: fitted });
            Node::path(NodeId(1), PathData::new(subpaths), appearance)
        };
        let covers = |node: &Node, contour: usize, x: f64| {
            let path = node.path_data().unwrap();
            let dash = node.appearance.stroke().unwrap().dash.as_ref().unwrap();
            let distance = (x - path.subpaths[contour].anchors[0].p.x).abs();
            (distance + dash.offset).rem_euclid(dash.pattern.iter().sum()) < dash.pattern[0]
        };
        let a = keyed(0.0, false, [10.0, 12.0], false);
        let b = keyed(100.0, true, [10.0, 12.0], false);
        let end = Lerp::new(&a, &b, (None, None)).at(1.0);
        assert!(!covers(&end, 0, 100.5), "the first contour keeps its gap at the key's original position");
        assert!(covers(&end, 1, 100.5), "the second contour keeps its dash at the key's original position");
        for (lengths, fitted) in [([10.0, 10.0], false), ([10.0, 15.0], false), ([10.0, 12.0], true)] {
            let a = keyed(0.0, false, lengths, fitted);
            let b = keyed(100.0, true, lengths, fitted);
            let end = Lerp::new(&a, &b, (None, None)).at(1.0);
            let path = end.path_data().unwrap();
            assert!(path.subpaths[0].anchors[0].p.x < path.subpaths[0].anchors.last().unwrap().p.x, "compatible dashes still turn the key");
            if !fitted {
                assert!(!covers(&end, 0, 100.5) && !covers(&end, 1, 100.5), "compatible exact dashes keep both gaps");
            }
        }
    }

    /// Two straight dashed contours, optionally running back from their right ends.
    fn dashed_lines(lengths: [f64; 2], reversed: bool, pattern: Vec<f64>, offset: f64) -> Node {
        let subpaths = lengths
            .into_iter()
            .enumerate()
            .map(|(i, length)| {
                let mut points = [Point::new(0.0, i as f64 * 20.0), Point::new(length, i as f64 * 20.0)];
                if reversed {
                    points.reverse();
                }
                SubPath::polyline(&points, false)
            })
            .collect();
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        appearance.stroke_mut().unwrap().dash = Some(Dash { pattern, offset, align_corners: false });
        Node::path(NodeId(1), PathData::new(subpaths), appearance)
    }

    fn runs_right(node: &Node) -> bool {
        let path = node.path_data().unwrap();
        path.subpaths[0].anchors[0].p.x < path.subpaths[0].anchors.last().unwrap().p.x
    }

    #[test]
    fn automatic_turning_checks_computed_dash_offsets() {
        for (offset, turns) in [(0.0, true), (10000.0, true), (1e10, false)] {
            let a = dashed_lines([1.0, 1.3], false, vec![0.1, 0.2], offset);
            let b = dashed_lines([1.0, 1.3], true, vec![0.1, 0.2], offset);
            let end = Lerp::new(&a, &b, (None, None)).at(1.0);
            assert_eq!(runs_right(&end), turns, "offset {offset} must permit a common transformed offset");
            let dash = end.appearance.stroke().unwrap().dash.as_ref().unwrap();
            let own = b.appearance.stroke().unwrap().dash.as_ref().unwrap();
            let distance = if turns { 0.15 } else { 0.85 };
            let covered = |d: &Dash, u: f64| (u + d.offset).rem_euclid(d.pattern.iter().sum()) < d.pattern[0];
            assert_eq!(covered(dash, distance), covered(own, 0.85), "dash placement at x = 0.15, offset {offset}");
        }
    }

    #[test]
    fn endpoint_picks_do_not_bypass_the_other_keys_dash_guard() {
        for length in [100.0, 107.0, 115.0] {
            let a = dashed_lines([100.0, length], false, vec![10.0, 5.0], 0.0);
            let mut b = dashed_lines([100.0, length], true, vec![10.0, 5.0], 0.0);
            // Anchor 1 is a middle anchor; the other key has an explicit start pick.
            for sp in &mut b.path_data_mut().unwrap().subpaths {
                sp.anchors.insert(1, Anchor::corner(sp.anchors[0].p.lerp(sp.anchors[1].p, 0.5)));
            }
            for pick in [Some(1), Some(usize::MAX), None] {
                let end = Lerp::new(&a, &b, (Some(0), pick)).at(1.0);
                assert_eq!(runs_right(&end), length != 107.0, "automatic B, length {length}, pick {pick:?}");
                let start = Lerp::new(&b, &a, (pick, Some(0))).at(0.0);
                assert_eq!(runs_right(&start), length != 107.0, "automatic A, length {length}, pick {pick:?}");
            }
            // Explicit picks still turn the whole key even if its dash phases disagree.
            let end = Lerp::new(&a, &b, (Some(0), Some(2))).at(1.0);
            assert!(runs_right(&end), "an explicit end pick sets the direction");
            let blend = Lerp::new(&a, &a, (Some(1), None));
            let start = blend.at(0.0);
            assert!(!runs_right(&start), "the picked key reverses even when the other key cannot");
            let second = &start.path_data().unwrap().subpaths[1];
            assert!(second.anchors[0].p.x > second.anchors.last().unwrap().p.x, "the entire picked key reverses");
            assert_eq!(runs_right(&blend.at(1.0)), length == 107.0, "the other key still needs compatible dashes");
        }
    }

    #[test]
    fn automatic_turning_checks_every_strokes_dash_offsets() {
        let a = dashed_lines([100.0, 115.0], false, vec![10.0, 5.0], 0.0);
        let b = dashed_lines([100.0, 115.0], true, vec![10.0, 5.0], 0.0);
        assert!(runs_right(&Lerp::new(&a, &b, (None, None)).at(1.0)), "one compatible stroke can turn");
        for (pattern, turns) in [(vec![10.0, 4.0], false), (vec![2.0], false), (vec![2.5], true), (vec![1.0, 2.0, 3.0], false)] {
            let mut layered = b.clone();
            let mut extra = layered.appearance.stroke().unwrap().clone();
            extra.dash.as_mut().unwrap().pattern = pattern;
            layered.appearance.items.push(AppearanceItem::Stroke(extra));
            assert_eq!(runs_right(&Lerp::new(&a, &layered, (None, None)).at(1.0)), turns, "every stroke must permit the turn");
            layered.appearance.items.reverse();
            assert_eq!(runs_right(&Lerp::new(&a, &layered, (None, None)).at(1.0)), turns, "stroke order does not affect the guard");
        }
    }

    #[test]
    fn a_stationary_keys_arrowheads_do_not_block_the_other_keys_turn() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0])), arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        let b = Node::path(NodeId(2), PathData::new(lines(110.0, 100.0, &[0.0, 20.0])), arrowed(None, None));
        let blend = Lerp::new(&a, &b, (None, None));
        assert!(blend.at(0.5).path_data().unwrap().bounds().unwrap().width() > 9.0, "the paired lines keep their width");
        let original_start = arrowheads(&a).into_iter().find(|h| h.0 == Arrowhead::Diamond).unwrap();
        assert!(arrowheads(&blend.at(0.0)).contains(&original_start), "the stationary start head stays on its contour");
        assert!(runs_right(&blend.at(1.0)), "the arrowless key can turn");
        // Turning the smaller key automatically remains unsafe, including with a pick on B.
        for starts in [(None, None), (None, Some(0))] {
            let blend = Lerp::new(&b, &a, starts);
            assert!(runs_right(&blend.at(1.0)), "the smaller key keeps its direction");
            assert!(arrowheads(&blend.at(1.0)).contains(&original_start), "the guarded start head stays on its contour");
        }
    }

    #[test]
    fn turning_open_subpaths_keeps_a_filled_paths_holes() {
        // Two open triangles each, closed only by their fill: A's both run one way (no hole
        // under nonzero), B's inner one runs back (a hole).
        let tri = |c: Point, s: f64, back: bool| {
            let mut pts = vec![c + Vec2::new(-s, s), c + Vec2::new(s, s), c + Vec2::new(0.0, -s)];
            if back {
                pts.reverse();
            }
            SubPath::polyline(&pts, false)
        };
        let a = PathData::new(vec![tri(Point::new(50.0, 50.0), 40.0, false), tri(Point::new(50.0, 50.0), 10.0, false)]);
        let b = PathData::new(vec![tri(Point::new(250.0, 50.0), 40.0, false), tri(Point::new(250.0, 50.0), 10.0, true)]);
        let near_b = PathPair::new(&a, &b, (None, None)).at(1.0);
        for (got, want) in near_b.subpaths.iter().zip(&b.subpaths) {
            assert!(got.area() * want.area() > 0.0, "each subpath keeps B's winding");
        }
        // Pick B's last anchor on its inner contour. Both contours must reverse together.
        let explicit = PathPair::new(&a, &b, (Some(0), Some(5))).at(1.0);
        for (got, want) in explicit.subpaths.iter().zip(&b.subpaths) {
            assert!(got.area() * want.area() < 0.0, "both contours reverse to keep B's hole");
        }
        assert_eq!(explicit.subpaths[1].anchors[0].p, b.subpaths[1].anchors[2].p);
    }

    #[test]
    fn a_turned_key_turns_its_arrowheads_and_width_profile() {
        let stroked = |start: Option<crate::appearance::Arrowhead>, end, profile| {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
            if let Some(s) = ap.stroke_mut() {
                (s.start_arrow, s.end_arrow, s.arrow_scale, s.profile) = (start, end, (50.0, 150.0), profile);
            }
            ap
        };
        let (a, b) = crossing_waves();
        let two_contours = |mut waves: PathData, left: f64, right: f64| {
            waves.subpaths.push(SubPath::polyline(&[Point::new(left, 120.0), Point::new(right, 120.0)], false));
            waves
        };
        let (a, b) = (two_contours(a, 0.0, 200.0), two_contours(b, 200.0, 0.0));
        let b_later_end = b.subpaths[0].anchors.len() + 1;
        let line = |p: PathData, ap: Appearance| Node::path(NodeId(1), p, ap);
        // B, drawn right to left, has its end arrowhead and its thin end on the left.
        let taper = WidthProfile { points: vec![(0.0, 1.0, 0.5), (1.0, 0.0, 0.0)] };
        let a = line(a, stroked(None, None, None));
        let b = line(b, stroked(None, Some(crate::appearance::Arrowhead::Triangle), Some(taper)));
        // Near B the steps run left to right, like A: the arrowhead and the thin end stay left.
        let step = Lerp::new(&a, &b, (Some(0), Some(b_later_end))).at(1.0);
        let s = step.appearance.stroke().unwrap();
        assert_eq!((s.start_arrow.as_ref(), s.end_arrow.as_ref()), (Some(&crate::appearance::Arrowhead::Triangle), None));
        assert_eq!(s.arrow_scale, (150.0, 50.0));
        let p = s.profile.as_ref().unwrap();
        assert!(p.at(0.0).0 < 1e-9 && (p.at(1.0).0 - 0.5).abs() < 1e-9 && (p.at(1.0).1 - 1.0).abs() < 1e-9, "{p:?}");
        // Keys drawn the same way are left as they are.
        let same = Lerp::new(&b, &b, (None, None)).at(1.0);
        assert_eq!(same.appearance.stroke().unwrap().end_arrow.as_ref(), Some(&crate::appearance::Arrowhead::Triangle));
    }

    /// A stroke of weight 2 with `start` and `end` arrowheads placed at the tip, scaled 50% and 150%.
    fn arrowed(start: Option<Arrowhead>, end: Option<Arrowhead>) -> Appearance {
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        if let Some(s) = ap.stroke_mut() {
            (s.start_arrow, s.end_arrow, s.arrow_align, s.arrow_scale) = (start, end, crate::ArrowAlign::Tip, (50.0, 150.0));
        }
        ap
    }

    /// Open lines from `x0` to `x1`, one at each of `ys`.
    fn lines(x0: f64, x1: f64, ys: &[f64]) -> Vec<SubPath> {
        ys.iter().map(|&y| SubPath::polyline(&[Point::new(x0, y), Point::new(x1, y)], false)).collect()
    }

    /// Each arrowhead `n`'s stroke draws: its kind, tip, direction and inset.
    fn arrowheads(n: &Node) -> Vec<(Arrowhead, Point, Vec2, f64)> {
        let (Some(path), Some(stroke)) = (n.stroke_path(), n.appearance.stroke()) else { return Vec::new() };
        crate::arrow::stroke_pieces(&path, stroke).heads.into_iter().map(|h| (h.kind, h.tip, h.dir, h.inset)).collect()
    }

    /// `got` draws the arrowheads `want` does, each of a kind at the same tip, pointing the same way.
    fn assert_same_arrowheads(got: &[(Arrowhead, Point, Vec2, f64)], want: &[(Arrowhead, Point, Vec2, f64)]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (kind, tip, dir, inset) in want {
            let found = got.iter().any(|(k, p, d, i)| k == kind && p.distance(*tip) < 1e-9 && (*d - *dir).hypot() < 1e-9 && (i - inset).abs() < 1e-9);
            assert!(found, "{kind:?} at {tip:?}: {got:?}");
        }
    }

    #[test]
    fn a_turned_key_keeps_each_arrowhead_on_its_contour() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0])), arrowed(None, None));
        // B is drawn right to left: its start arrowhead on the line at y = 0, its end one at y = 20.
        let b = Node::path(NodeId(2), PathData::new(lines(110.0, 100.0, &[0.0, 20.0])), arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        let want = arrowheads(&b);
        assert_eq!(want.len(), 2);
        let blend = Lerp::new(&a, &b, (None, None));
        // B turns, and steps before halfway take A's stroke and contour order.
        let early = blend.at(0.25);
        let subpaths = &early.path_data().unwrap().subpaths;
        assert_eq!((subpaths[0].anchors[0].p, subpaths[1].anchors[0].p), (Point::new(25.0, 0.0), Point::new(25.0, 20.0)));
        assert_same_arrowheads(&arrowheads(&blend.at(1.0)), &want);
    }

    #[test]
    fn picking_a_later_end_keeps_each_arrowhead_on_its_contour() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0])), arrowed(None, None));
        let b = Node::path(NodeId(2), PathData::new(lines(100.0, 110.0, &[0.0, 20.0])), arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        let want = arrowheads(&b);
        // Both keys run the same way; picking B's last anchor turns B anyway.
        let step = Lerp::new(&a, &b, (Some(0), Some(3))).at(1.0);
        let starts: Vec<Point> = step.path_data().unwrap().subpaths.iter().map(|sp| sp.anchors[0].p).collect();
        assert!(starts.contains(&Point::new(110.0, 0.0)) && starts.contains(&Point::new(110.0, 20.0)), "{starts:?}");
        assert_same_arrowheads(&arrowheads(&step), &want);
    }

    #[test]
    fn picked_starts_keep_the_contour_order_and_arrowheads() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0])), arrowed(None, None));
        let b = Node::path(NodeId(2), PathData::new(lines(110.0, 100.0, &[0.0, 20.0])), arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        // Picking A's start and the start of B's second line keeps both keys as drawn.
        let step = Lerp::new(&a, &b, (Some(0), Some(2))).at(1.0);
        let subpaths = &step.path_data().unwrap().subpaths;
        assert_eq!((subpaths[0].anchors[0].p, subpaths[1].anchors[0].p), (Point::new(110.0, 0.0), Point::new(110.0, 20.0)));
        assert_same_arrowheads(&arrowheads(&step), &arrowheads(&b));
    }

    #[test]
    fn a_turned_key_with_fewer_contours_keeps_each_arrowhead_on_its_contour() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0, 40.0])), arrowed(None, None));
        let b = Node::path(NodeId(2), PathData::new(lines(110.0, 100.0, &[0.0, 20.0])), arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        let step = Lerp::new(&a, &b, (None, None)).at(1.0);
        // A's third line goes to a point in B, listed between B's two lines.
        let subpaths = &step.path_data().unwrap().subpaths;
        assert_eq!(subpaths.len(), 3);
        assert_eq!((subpaths[0].anchors[0].p, subpaths[2].anchors[0].p), (Point::new(100.0, 20.0), Point::new(100.0, 0.0)));
        assert_eq!(subpaths[1].anchors.len(), 2);
        assert!(subpaths[1].anchors.iter().all(|x| x.p == subpaths[1].anchors[0].p), "{:?}", subpaths[1]);
        assert_same_arrowheads(&arrowheads(&step), &arrowheads(&b));
    }

    #[test]
    fn a_key_with_fewer_contours_keeps_its_end_arrowhead_off_the_added_ones() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0, 40.0])), arrowed(None, None));
        let b = Node::path(NodeId(2), PathData::new(lines(100.0, 110.0, &[0.0, 20.0])), arrowed(None, Some(Arrowhead::Triangle)));
        let step = Lerp::new(&a, &b, (None, None)).at(1.0);
        assert_eq!(step.path_data().unwrap().subpaths[2].anchors[0].p, Point::new(100.0, 20.0));
        assert_same_arrowheads(&arrowheads(&step), &arrowheads(&b));
        // With only an end head and one line of its own, the added lines go first.
        let one = Node::path(NodeId(2), PathData::new(lines(100.0, 110.0, &[0.0])), arrowed(None, Some(Arrowhead::Triangle)));
        let step = Lerp::new(&a, &one, (None, None)).at(1.0);
        assert_eq!(step.path_data().unwrap().subpaths[2].anchors[0].p, Point::new(100.0, 0.0));
        assert_same_arrowheads(&arrowheads(&step), &arrowheads(&one));
        // A turned key without arrowheads keeps the order.
        let plain = Node::path(NodeId(2), PathData::new(lines(110.0, 100.0, &[0.0, 20.0])), arrowed(None, None));
        let subpaths = Lerp::new(&a, &plain, (None, None)).at(1.0).path_data().unwrap().subpaths.clone();
        assert_eq!((subpaths[0].anchors[0].p, subpaths[1].anchors[0].p), (Point::new(100.0, 0.0), Point::new(100.0, 20.0)));
    }

    #[test]
    fn a_key_with_one_contour_keeps_both_arrowheads_on_it_among_added_contours() {
        let both = || arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle));
        let one = Node::path(NodeId(1), PathData::new(lines(100.0, 110.0, &[0.0])), both());
        let three = Node::path(NodeId(2), PathData::new(lines(0.0, 10.0, &[0.0, 20.0, 40.0])), arrowed(None, None));
        let want = arrowheads(&one);
        // In front, behind, and turned by a picked end.
        for starts in [(None, None), (Some(0), Some(1))] {
            assert_same_arrowheads(&arrowheads(&Lerp::new(&three, &one, starts).at(1.0)), &want);
        }
        assert_same_arrowheads(&arrowheads(&Lerp::new(&one, &three, (None, None)).at(0.0)), &want);
        let heads = arrowheads(&Lerp::new(&one, &three, (None, None)).at(0.25));
        assert_eq!(heads.len(), 2, "{heads:?}");
        assert!(heads.iter().all(|h| h.1.y.abs() < 1e-9), "both heads are on the line at y = 0: {heads:?}");
    }

    /// A key whose own stroke names the contour of its end arrowhead, as an expanded step's does,
    /// keeps both heads there, drawn either way and with an open lone anchor in front.
    #[test]
    fn a_key_whose_stroke_names_its_end_arrowheads_contour_keeps_the_heads_on_it() {
        let other = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0, 40.0, 60.0])), arrowed(None, None));
        let key = |x0: f64, x1: f64, dot: bool| {
            let mut ap = arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle));
            ap.stroke_mut().unwrap().end_arrow_subpath = Some(0);
            let mut subs = lines(x0, x1, &[0.0, 20.0, 40.0]);
            if dot {
                subs.insert(0, SubPath::new(vec![Anchor::corner(Point::new(x0, -20.0))], false));
            }
            Node::path(NodeId(2), PathData::new(subs), ap)
        };
        for (named, starts) in [
            (key(100.0, 110.0, false), (None, None)),
            (key(110.0, 100.0, false), (None, None)),
            (key(100.0, 110.0, false), (Some(0), Some(1))),
            (key(100.0, 110.0, true), (None, None)),
        ] {
            let want = arrowheads(&named);
            assert!(want.len() == 2 && want.iter().all(|h| h.1.y == 0.0), "{want:?}");
            assert_same_arrowheads(&arrowheads(&Lerp::new(&other, &named, starts).at(1.0)), &want);
        }
    }

    /// A contour that the other key has without anchors is not in the steps, and their strokes do
    /// not count it.
    #[test]
    fn a_contour_left_out_of_the_steps_does_not_move_a_named_end_arrowhead() {
        let mut subs = lines(0.0, 10.0, &[0.0, 20.0, 40.0]);
        subs[0].anchors.clear();
        let a = Node::path(NodeId(1), PathData::new(subs), arrowed(None, None));
        let mut ap = arrowed(None, Some(Arrowhead::Triangle));
        // The step lists the contour of the front stroke's head last, and the other one names its own.
        let mut over = ap.stroke().unwrap().clone();
        over.end_arrow_subpath = Some(1);
        ap.items.push(AppearanceItem::Stroke(over));
        ap.items.push(AppearanceItem::Stroke(ap.stroke().unwrap().clone()));
        ap.stroke_mut().unwrap().end_arrow_subpath = None;
        let b = Node::path(NodeId(2), PathData::new(lines(100.0, 110.0, &[0.0, 20.0, 40.0])), ap);
        let step = Lerp::new(&a, &b, (None, None)).at(1.0);
        let path = step.stroke_path().unwrap();
        let tips: Vec<f64> = step.appearance.painted_strokes().flat_map(|s| crate::arrow::stroke_pieces(&path, s).heads).map(|h| h.tip.y).collect();
        assert_eq!(tips, vec![40.0, 20.0, 40.0]);
    }

    /// Two strokes of a key whose end arrowheads are on different contours each keep theirs.
    #[test]
    fn strokes_with_end_arrowheads_on_different_contours_keep_each_on_its_own() {
        let mut ap = arrowed(None, Some(Arrowhead::Triangle));
        let mut over = ap.stroke().unwrap().clone();
        (over.end_arrow, over.end_arrow_subpath) = (Some(Arrowhead::Diamond), Some(0));
        ap.items.push(AppearanceItem::Stroke(over));
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0, 40.0])), ap.clone());
        let b = Node::path(NodeId(2), PathData::new(lines(100.0, 110.0, &[0.0, 20.0])), ap);
        let heads = |n: &Node| -> Vec<(Arrowhead, f64)> {
            let path = n.stroke_path().unwrap();
            n.appearance.painted_strokes().flat_map(|s| crate::arrow::stroke_pieces(&path, s).heads).map(|h| (h.kind, h.tip.y)).collect()
        };
        // Drawn the other way, a key would have both heads on its first contour, so it does not turn.
        let mut back = b.clone();
        for sp in back.path_data_mut().unwrap().subpaths.iter_mut() {
            sp.anchors.reverse();
        }
        for (b, t, key) in [(&b, 0.0, &a), (&b, 1.0, &b), (&back, 1.0, &back)] {
            let want = heads(key);
            assert_eq!(want.len(), 2);
            assert_eq!(heads(&Lerp::new(&a, b, (None, None)).at(t)), want, "at {t}");
        }
        // A hidden stroke keeps its contour for when it is shown.
        let hide = |n: &Node, visible: bool| {
            let mut n = n.clone();
            n.appearance.stroke_mut().unwrap().visible = visible;
            n
        };
        let step = Lerp::new(&hide(&a, false), &hide(&b, false), (None, None)).at(1.0);
        assert_eq!(heads(&step).len(), 1);
        assert_eq!(heads(&hide(&step, true)), heads(&b));
    }

    #[test]
    fn a_compound_member_keeps_both_arrowheads_when_the_step_adds_a_member() {
        let a = compound_lines(0.0, 10.0, &[&[0.0, 20.0], &[40.0]], arrowed(None, None));
        let b = compound_lines(100.0, 110.0, &[&[0.0, 20.0]], arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        let step = Lerp::new(&a, &b, (None, None)).at_eased(0.25, 0.75);
        assert_eq!(step.children().unwrap().len(), 2, "the members stay");
        let mut heads = arrowheads(&step);
        heads.sort_by(|x, y| x.1.y.total_cmp(&y.1.y));
        let ends: Vec<(Arrowhead, f64)> = heads.into_iter().map(|h| (h.0, h.1.y)).collect();
        assert_eq!(ends, vec![(Arrowhead::Diamond, 0.0), (Arrowhead::Triangle, 20.0)]);
    }

    #[test]
    fn a_point_key_draws_the_other_keys_end_arrowhead_on_that_keys_last_contour() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0])), arrowed(None, Some(Arrowhead::Triangle)));
        let click = PathData::single(SubPath::polyline(&[Point::new(200.0, 10.0)], false));
        let b = Node::path(NodeId(2), click, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let step = Lerp::new(&a, &b, (None, None)).at(0.75);
        assert_eq!(step.appearance.stroke().and_then(|s| s.end_arrow.as_ref()), Some(&Arrowhead::Triangle));
        // The head stays on the line that starts at y 20, past halfway as before it.
        let subpaths = &step.path_data().unwrap().subpaths;
        assert!(subpaths.last().unwrap().anchors[0].p.y > subpaths[0].anchors[0].p.y, "{subpaths:?}");
    }

    /// The steps between a point and a key whose stroke names the contour of its end arrowhead keep
    /// the head there on both sides of halfway, also where the point's own stroke is drawn.
    #[test]
    fn a_point_keys_stroke_draws_the_end_arrowhead_on_the_contour_the_other_key_names() {
        let both = || arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle));
        let mut named = both();
        named.stroke_mut().unwrap().end_arrow_subpath = Some(0);
        let shape = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0, 40.0])), named);
        // The point is level with the named line, so that line stays at y = 0 on every step.
        let point = Node::path(NodeId(2), PathData::single(SubPath::polyline(&[Point::new(200.0, 0.0)], false)), both());
        for (a, b) in [(&shape, &point), (&point, &shape)] {
            for t in [0.25, 0.75] {
                let heads = arrowheads(&Lerp::new(a, b, (None, None)).at(t));
                assert!(heads.len() == 2 && heads.iter().all(|h| h.1.y.abs() < 1e-9), "at {t}: {heads:?}");
            }
        }
    }

    #[test]
    fn a_point_key_of_several_contours_leaves_both_arrowheads_on_the_line() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 100.0, &[0.0])), arrowed(Some(Arrowhead::Triangle), Some(Arrowhead::Triangle)));
        // Two closed contours of no size at one place: a point drawn twice.
        let p = Point::new(200.0, 10.0);
        let dot = SubPath::polyline(&[p, p, p], true);
        let b = Node::path(NodeId(2), PathData::new(vec![dot.clone(), dot]), Appearance::basic(Paint::None, Paint::None, 0.0));
        for t in [0.25, 0.75] {
            let step = Lerp::new(&a, &b, (None, None)).at(t);
            assert_eq!(step.path_data().unwrap().subpaths.len(), 1, "the step at {t} holds the line only");
            assert_eq!(arrowheads(&step).len(), 2, "the step at {t} draws both heads");
        }
    }

    /// A filled key blended into a stroked key in front: every step keeps the fill and draws the
    /// front key's stroke at a weight growing from 0. With the stroke on the back key instead, the
    /// steps keep the fill and draw no stroke. The keys themselves keep their own paint.
    #[test]
    fn a_fill_or_stroke_against_no_paint_keeps_its_paint() {
        let red = Paint::solid(Color::rgb8(255, 0, 0));
        let filled = Appearance::basic(red.clone(), Paint::None, 1.0);
        let stroked = Appearance::basic(Paint::None, red.clone(), 4.0);
        for t in [0.25, 0.75] {
            let step = lerp_appearance(&filled, &stroked, t);
            assert_eq!((step.fill_paint(), step.fill().map(|f| f.opacity)), (red.clone(), Some(1.0)), "fill at {t}");
            assert_eq!(step.stroke_paint(), red, "stroke at {t}");
            assert!((step.stroke_width() - 4.0 * t).abs() < 1e-12, "stroke weight at {t}: {}", step.stroke_width());
            let swapped = lerp_appearance(&stroked, &filled, t);
            assert_eq!(swapped.fill_paint(), red, "fill at {t} with the stroke behind");
            assert!(swapped.stroke_paint().is_none(), "a back key's stroke is not drawn at {t}");
        }
        assert_eq!(lerp_appearance(&filled, &stroked, 0.0).stroke_paint(), Paint::None, "the back key keeps no stroke");
        assert_eq!(lerp_appearance(&stroked, &filled, 1.0).stroke_paint(), Paint::None, "the front key keeps no stroke");
        assert!(lerp_appearance(&stroked, &filled, 0.0).fill_paint().is_none(), "the back key keeps no fill");
        // A pattern against no paint still switches halfway.
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let patterned = Appearance::basic(pattern.clone(), Paint::None, 1.0);
        let empty = Appearance::basic(Paint::None, Paint::None, 1.0);
        assert_eq!(lerp_appearance(&patterned, &empty, 0.25).fill_paint(), pattern);
        assert!(lerp_appearance(&patterned, &empty, 0.75).fill_paint().is_none());
    }

    /// Stacks of different rows: a key with only a fill against a key in front with only a
    /// stroke. Every step keeps the fill and copies the stroke row, caps and dashes included, at
    /// a weight growing from 0; with the keys swapped the steps draw no stroke.
    #[test]
    fn a_lone_fill_and_a_lone_stroke_keep_their_rows() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let filled = Appearance { items: vec![AppearanceItem::Fill(crate::appearance::FillLayer::new(red.clone()))], ..Default::default() };
        let mut row = StrokeLayer::new(blue.clone(), 4.0);
        row.cap = LineCap::Round;
        row.dash = Some(Dash { pattern: vec![6.0, 3.0], ..Default::default() });
        let stroked = Appearance { items: vec![AppearanceItem::Stroke(row.clone())], ..Default::default() };
        let step = lerp_appearance(&filled, &stroked, 0.25);
        assert_eq!(step.fill_paint(), red);
        let s = step.stroke().expect("the step has the stroke row");
        assert_eq!((&s.paint, s.width, s.cap), (&blue, 1.0, LineCap::Round));
        assert_eq!(s.dash, row.dash);
        let swapped = lerp_appearance(&stroked, &filled, 0.25);
        assert_eq!(swapped.fill_paint(), red);
        assert!(swapped.stroke_paint().is_none(), "a back key's lone stroke is not drawn");
        assert!(lerp_appearance(&stroked, &filled, 0.75).stroke_paint().is_none());
    }

    /// A square fill and a rectangular stroke blend as inside strokes whose weight thins toward
    /// the stroke's inner weight in either key order. The keys keep their own rows, and without
    /// rings the steps keep the fill.
    #[test]
    fn rings_thin_a_fill_into_an_inside_stroke() {
        use vectorcraft_color::BlendMode;

        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let mut filled = smooth_key((0.0, 0.0), (40.0, 40.0), red.clone(), Paint::None, 1.0);
        let fill = filled.appearance.fill_mut().expect("the filled key has a fill");
        fill.blend = BlendMode::Multiply;
        fill.overprint = true;
        let stroked = smooth_key((200.0, 0.0), (20.0, 40.0), Paint::None, blue.clone(), 4.0);
        let ring = |a: &Node, b: &Node, t: f64| Lerp::new(a, b, (None, None)).with_rings(true).at(t);
        for t in [0.25, 0.75] {
            let settings = if t < 0.5 { (BlendMode::Multiply, true) } else { (BlendMode::Normal, false) };
            let forward = (ring(&filled, &stroked, t), t, lerp_paint(&red, &blue, t as f32));
            let back = (ring(&stroked, &filled, 1.0 - t), 1.0 - t, lerp_paint(&blue, &red, (1.0 - t) as f32));
            for (step, fill_t, color) in [forward, back] {
                let full = lerp_f64(20.0, 10.0, t);
                assert!(step.appearance.fill_paint().is_none(), "no fill at {fill_t}");
                let s = step.appearance.stroke().expect("the step has a stroke");
                assert_eq!((s.blend, s.overprint), settings, "blend mode and overprint at {t} from the fill");
                assert_eq!(s.align, StrokeAlign::Inside, "inside at {fill_t}");
                // The centered 4 pt stroke reaches 2 pt inside its key.
                let want = full + (2.0 - full) * t;
                assert!((s.width - want).abs() < 1e-4, "weight at {t}: {} against {want}", s.width);
                assert_eq!(s.paint, color, "color at {t}");
                assert!(s.paint != red && s.paint != blue, "the color at {t} lies between the keys'");
            }
        }
        let first = ring(&filled, &stroked, 0.25).appearance.stroke().map(|s| s.width).unwrap_or_default();
        let last = ring(&filled, &stroked, 0.75).appearance.stroke().map(|s| s.width).unwrap_or_default();
        assert!(first > last && last > 2.0, "the ring thins toward the stroke key: {first} then {last}");
        assert_eq!(ring(&filled, &stroked, 0.0).appearance.fill_paint(), red, "the fill key keeps its fill");
        assert_eq!(ring(&filled, &stroked, 1.0).appearance.stroke().map(|s| (s.width, s.align)), Some((4.0, StrokeAlign::Center)));
        for (align, inward) in [(StrokeAlign::Inside, 4.0), (StrokeAlign::Outside, 0.0)] {
            let mut key = stroked.clone();
            key.appearance.stroke_mut().expect("the stroke key has a stroke").align = align;
            let step = ring(&filled, &key, 0.75);
            let s = step.appearance.stroke().expect("the step has a ring");
            let want = lerp_f64(lerp_f64(20.0, 10.0, 0.75), inward, 0.75);
            assert_eq!(s.align, StrokeAlign::Inside);
            assert!((s.width - want).abs() < 1e-4, "{align:?} weight: {} against {want}", s.width);
        }
        let plain = Lerp::new(&filled, &stroked, (None, None)).with_rings(false).at(0.5);
        assert_eq!(plain.appearance.fill_paint(), red, "without rings the fill stays");
        // A painted stroke at 0% opacity draws nothing, so the filled key still has only a fill.
        let mut faint = filled.clone();
        if let Some(s) = faint.appearance.stroke_mut() {
            s.paint = blue.clone();
            s.opacity = 0.0;
        }
        assert!(ring(&faint, &stroked, 0.5).appearance.fill_paint().is_none(), "a row that draws nothing does not stop the rings");
    }

    /// Turning both keys 45 degrees preserves the ring weights within the circle search's
    /// precision for matching rectangles and for rectangles whose middle step is a square.
    #[test]
    fn rotating_both_ring_keys_preserves_step_weights() {
        let paint = Paint::solid(Color::BLACK);
        let filled = smooth_key((0.0, 0.0), (10.0, 100.0), paint.clone(), Paint::None, 1.0);
        let stroked = smooth_key((200.0, 0.0), (10.0, 100.0), Paint::None, paint.clone(), 2.0);
        let turn = Affine::rotate_about(45.0_f64.to_radians(), Point::new(20.0, 30.0));
        let rotated = |n: &Node| {
            let mut n = n.clone();
            if let NodeKind::Path { path, .. } = &mut n.kind {
                *path = path.transformed(turn);
            }
            n
        };
        let check = |filled: &Node, stroked: &Node, t: f64, want: f64, tolerance: f64| {
            let unrotated = Lerp::new(filled, stroked, (None, None)).with_rings(true).at(t);
            let step = Lerp::new(&rotated(filled), &rotated(stroked), (None, None)).with_rings(true).at(t);
            let stroke = step.appearance.stroke().expect("the rotated step has a ring");
            assert_eq!(stroke.align, StrokeAlign::Inside);
            assert!((stroke.width - want).abs() < tolerance, "rotated weight at {t}: {} against {want}", stroke.width);
            assert!((stroke.width - unrotated.appearance.stroke_width()).abs() < 0.1, "weight at {t} changes after rotation");
        };
        for t in [0.25, 0.75] {
            check(&filled, &stroked, t, lerp_f64(5.0, 1.0, t), 0.05);
        }
        let filled = smooth_key((0.0, 0.0), (100.0, 10.0), paint.clone(), Paint::None, 1.0);
        let stroked = smooth_key((200.0, 0.0), (10.0, 100.0), Paint::None, paint, 4.0);
        check(&filled, &stroked, 0.5, (27.5 + 2.0) / 2.0, 0.1);
    }

    /// Two separate 20 pt squares on a diagonal have a smallest width of one square's diagonal
    /// and hold a circle of radius 10 pt. The ring weight goes from 10 pt to the stroke key's inner 2 pt.
    #[test]
    fn ring_weight_for_separate_compound_members_uses_the_filled_area() {
        let children = [0.0, 100.0].into_iter().map(|x| Arc::new(smooth_key((x, x), (20.0, 20.0), Paint::None, Paint::None, 0.0))).collect();
        let paint = Paint::solid(Color::BLACK);
        let mut filled = Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::NonZero });
        filled.appearance = Appearance::basic(paint.clone(), Paint::None, 1.0).into();
        let mut stroked = filled.clone();
        stroked.transform(Affine::translate((200.0, 0.0)), false);
        stroked.appearance = Appearance::basic(Paint::None, paint, 4.0).into();

        let step = Lerp::new(&filled, &stroked, (None, None)).with_rings(true).at(0.25);
        let stroke = step.appearance.stroke().expect("the step has a ring");
        assert!(step.appearance.fill_paint().is_none());
        assert_eq!(stroke.align, StrokeAlign::Inside);
        let want = lerp_f64(10.0, 2.0, 0.25);
        assert!((stroke.width - want).abs() < 0.1, "ring weight: {} against {want}", stroke.width);
        assert!(stroke.width < 10.0);
    }

    /// A black 100 pt square frame with a centered 80 pt square hole.
    fn ring_frame_key() -> Node {
        let children = [100.0, 80.0].into_iter().map(|size| Arc::new(smooth_key((0.0, 0.0), (size, size), Paint::None, Paint::None, 0.0))).collect();
        let mut filled = Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::EvenOdd });
        filled.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 1.0).into();
        filled
    }

    /// The ring weight starts at the radius of the largest circle in a corner of the frame's band.
    /// With no measurement work, the weight starts at half the frame's smallest width.
    #[test]
    fn ring_weight_for_a_frame_follows_its_band() {
        let filled = ring_frame_key();
        let mut stroked = filled.clone();
        stroked.transform(Affine::translate((200.0, 0.0)), false);
        stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();

        let pair = Lerp::new(&filled, &stroked, (None, None));
        let step = pair.clone().with_rings(true).at(0.25);
        let want = lerp_f64(20.0 - 10.0 * 2.0_f64.sqrt(), 2.0, 0.25);
        let stroke = step.appearance.stroke().expect("the step has a ring");
        assert!((stroke.width - want).abs() < 0.2, "ring weight: {} against {want}", stroke.width);

        let step = pair.with_rings_sharing(true, 0, RING_HULL_WORK).at(0.25);
        let want = lerp_f64(50.0, 2.0, 0.25);
        let stroke = step.appearance.stroke().expect("the step has a ring");
        assert!((stroke.width - want).abs() < 1e-4, "ring weight: {} against {want}", stroke.width);
    }

    /// A frame and a copy ten times larger give the same fill ratio within the same work share.
    /// A key with no work available has a fill ratio of 1.
    #[test]
    fn a_large_ring_key_is_measured_at_a_fixed_width() {
        let frame = ring_frame_key();
        let mut large = frame.clone();
        large.transform(Affine::scale(10.0), false);
        let want = (20.0 - 10.0 * 2.0_f64.sqrt()) / 50.0;
        for key in [&frame, &large] {
            let width = || smallest_width(&node_path(key).unwrap().0);
            let ratio = ring_fill_ratio(key, width, 60_000);
            assert!((ratio - want).abs() < 0.005, "fill ratio: {ratio} against {want}");
            assert_eq!(ring_fill_ratio(key, width, 0), 1.0);
        }
    }

    /// The ring next to a filled lens starts at its largest circle's radius even when matching
    /// the stroke key divides the lens's curves and reduces its smallest width.
    #[test]
    fn ring_weight_next_to_the_fill_key_is_its_largest_circle() {
        let anchor = |p, h_in, h_out| Anchor { p: Point::from(p), h_in: Point::from(h_in), h_out: Point::from(h_out), kind: Default::default() };
        let own_path = PathData::single(SubPath::new(
            vec![anchor((-50.0, 0.0), (-20.0, -40.0), (-20.0, 40.0)), anchor((50.0, 0.0), (20.0, 40.0), (20.0, -40.0))],
            true,
        ));
        let divided = PathData::single(SubPath::new(
            vec![
                anchor((-50.0, 0.0), (-35.0, -20.0), (-35.0, 20.0)),
                anchor((0.0, 30.0), (-17.5, 30.0), (17.5, 30.0)),
                anchor((50.0, 0.0), (35.0, 20.0), (35.0, -20.0)),
                anchor((0.0, -30.0), (17.5, -30.0), (-17.5, -30.0)),
            ],
            true,
        ));
        let paint = Paint::solid(Color::BLACK);
        let filled = Node::path(NodeId(1), own_path.clone(), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let stroked = Node::path(NodeId(2), divided.transformed(Affine::translate((200.0, 0.0))), Appearance::basic(Paint::None, paint, 4.0));
        let lerp = Lerp::new(&filled, &stroked, (None, None));
        let Shape::Path { pair, .. } = &lerp.shape else { panic!("the lens pair has path steps") };
        assert!(smallest_width(&pair.at(0.0)) < smallest_width(&own_path) - 1.0);

        let circle = craft_pathops::addons::pathtools::inscribed_circle(&own_path, FillRule::NonZero).unwrap();
        let step = lerp.with_rings(true).at(1e-6);
        let stroke = step.appearance.stroke().expect("the step has a ring");
        assert_eq!(stroke.align, StrokeAlign::Inside);
        assert!((stroke.width - circle.radius).abs() < 0.25, "ring weight: {} against {}", stroke.width, circle.radius);
    }

    /// A small frame far from the origin keeps the fill ratio of the original frame.
    /// An 8 pt square centered at (1e16, 1e16) has a fill ratio of 1.
    #[test]
    fn a_ring_key_far_from_the_origin_keeps_its_fill_ratio() {
        let mut far = ring_frame_key();
        far.transform(Affine::translate((1e12, 1e12)) * Affine::scale(0.001), false);
        let ratio = ring_fill_ratio(&far, || smallest_width(&node_path(&far).unwrap().0), 60_000);
        let want = (20.0 - 10.0 * 2.0_f64.sqrt()) / 50.0;
        assert!((ratio - want).abs() < 0.01, "fill ratio: {ratio} against {want}");

        let square = Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(1e16 - 4.0, 1e16 - 4.0, 1e16 + 4.0, 1e16 + 4.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let ratio = ring_fill_ratio(&square, || 8.0, 60_000);
        assert!((ratio - 1.0).abs() < 0.01, "fill ratio: {ratio} against 1");
    }

    /// A triangle with 3000 anchors has a fill ratio of 1 when its share falls short of its
    /// charge. With work left for its circle search, its ratio is the radius over half its width.
    #[test]
    fn a_ring_key_needs_the_square_of_its_anchor_count_in_work() {
        let corners = [Point::ORIGIN, Point::new(30.0, 0.0), Point::new(0.0, 40.0), Point::ORIGIN];
        let points: Vec<_> = corners.windows(2).flat_map(|edge| (0..1000).map(move |i| edge[0].lerp(edge[1], f64::from(i) / 1000.0))).collect();
        let path = PathData::single(SubPath::polyline(&points, true));
        let key = Node::path(NodeId(1), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let width = || smallest_width(&node_path(&key).unwrap().0);
        let charge = 3000 * (3000 + RING_ANCHOR_WORK);
        assert_eq!(ring_fill_ratio(&key, width, charge - 1), 1.0);
        let ratio = ring_fill_ratio(&key, width, charge + (1 << 23));
        let want = 10.0 / 12.0;
        assert!((ratio - want).abs() < 0.01, "fill ratio: {ratio} against {want}");
    }

    /// A nearby third key makes no steps and leaves the first pair's ring weights unchanged.
    #[test]
    fn pairs_without_steps_take_no_ring_work() {
        let corners = [Point::ORIGIN, Point::new(30.0, 0.0), Point::new(0.0, 40.0), Point::ORIGIN];
        let points: Vec<_> = corners.windows(2).flat_map(|edge| (0..500).map(move |i| edge[0].lerp(edge[1], f64::from(i) / 500.0))).collect();
        let path = PathData::single(SubPath::polyline(&points, true));
        let paint = Paint::solid(Color::BLACK);
        let filled = Node::path(NodeId(1), path.clone(), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let stroked = Node::path(NodeId(2), path.transformed(Affine::translate((200.0, 0.0))), Appearance::basic(Paint::None, paint, 4.0));
        let mut nearby = stroked.clone();
        nearby.id = NodeId(3);
        nearby.transform(Affine::translate((1.0, 0.0)), false);
        let keys = [Arc::new(filled), Arc::new(stroked), Arc::new(nearby)];
        let spec = BlendSpec { spacing: BlendSpacing::Distance(50.0), rings: true, ..Default::default() };

        assert_eq!(blend_steps(&keys[..2], &spec), vec![3]);
        assert_eq!(blend_steps(&keys, &spec), vec![3, 0]);
        let two = blend_expand(&keys[..2], &spec);
        let three = blend_expand(&keys, &spec);
        for (a, b) in two[1..4].iter().zip(&three[1..4]) {
            let a = a.appearance.stroke().expect("the step has a ring");
            let b = b.appearance.stroke().expect("the step has a ring");
            assert!((a.width - b.width).abs() < 1e-9, "ring weight: {} against {}", a.width, b.width);
        }
    }

    /// A pair measures its two ring keys once the placement budget accepts its first step.
    #[test]
    fn a_refused_first_step_takes_no_ring_work() {
        let paint = Paint::solid(Color::BLACK);
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let filled = Node::path(NodeId(1), path.clone(), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let stroked = Node::path(NodeId(2), path.transformed(Affine::translate((200.0, 0.0))), Appearance::basic(Paint::None, paint, 4.0));
        let keys = [Arc::new(filled), Arc::new(stroked)];
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), rings: true, ..Default::default() };

        MEASURED_RING_KEYS.with(|keys| keys.set(0));
        assert!(blend_expand_with(&keys, &spec, None, Some(|n| n != 1)).is_none());
        MEASURED_RING_KEYS.with(|keys| assert_eq!(keys.get(), 0));

        let expanded = blend_expand_with(&keys, &spec, None, Some(|_| true)).unwrap();
        assert_eq!(expanded.len(), 5);
        assert!(expanded[2].appearance.fill_paint().is_none());
        assert_eq!(expanded[2].appearance.stroke().map(|s| s.align), Some(StrokeAlign::Inside));
        MEASURED_RING_KEYS.with(|keys| assert_eq!(keys.get(), 2));
    }

    /// A 100 by 10 pt fill key blended into a 10 by 100 pt stroke key passes through a 55 pt
    /// square. The middle ring's weight is halfway between the square's 27.5 pt full weight and
    /// the stroke key's inner 2 pt.
    #[test]
    fn ring_weight_follows_the_step_shape() {
        let paint = Paint::solid(Color::BLACK);
        let filled = smooth_key((0.0, 0.0), (100.0, 10.0), paint.clone(), Paint::None, 1.0);
        let stroked = smooth_key((200.0, 0.0), (10.0, 100.0), Paint::None, paint, 4.0);
        let step = Lerp::new(&filled, &stroked, (None, None)).with_rings(true).at(0.5);
        let want = (27.5 + 2.0) / 2.0;
        let stroke = step.appearance.stroke().expect("the step has a ring");
        assert_eq!(stroke.align, StrokeAlign::Inside);
        assert!((stroke.width - want).abs() < 1e-4, "ring weight: {} against {want}", stroke.width);
    }

    /// The smallest width of a right triangle is its height over the hypotenuse, of a turned
    /// rectangle its shorter side, of a circle its diameter, and of a segment 0.
    #[test]
    fn smallest_width_measures_across_any_direction() {
        let triangle = PathData::single(SubPath::polyline(&[Point::ORIGIN, Point::new(30.0, 0.0), Point::new(0.0, 40.0)], true));
        let rectangle = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 100.0)).transformed(Affine::rotate(30.0_f64.to_radians()));
        let circle = shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0));
        let line = shapes::line(Point::ORIGIN, Point::new(30.0, 40.0));
        for (path, want) in [(triangle, 24.0), (rectangle, 10.0), (circle, 20.0), (line, 0.0)] {
            let width = smallest_width(&path);
            assert!((width - want).abs() < 1e-6, "smallest width: {width} against {want}");
        }
    }

    /// When a pair's hull share covers its four anchors per step, the middle ring uses the
    /// turned square's side. With a smaller share, the steps and both key ratios use their boxes.
    #[test]
    fn ring_steps_past_their_hull_share_are_measured_across_their_boxes() {
        let paint = Paint::solid(Color::BLACK);
        let mut filled = smooth_key((0.0, 0.0), (100.0, 10.0), paint.clone(), Paint::None, 1.0);
        let mut stroked = smooth_key((200.0, 0.0), (10.0, 100.0), Paint::None, paint, 4.0);
        let turn = Affine::rotate_about(45.0_f64.to_radians(), Point::new(20.0, 30.0));
        for key in [&mut filled, &mut stroked] {
            if let NodeKind::Path { path, .. } = &mut key.kind {
                *path = path.transformed(turn);
            }
        }
        let lerp = Lerp::new(&filled, &stroked, (None, None));
        let Shape::Path { pair, .. } = &lerp.shape else { panic!("the keys pair as paths") };
        assert_eq!(pair.a[0].anchors.len(), 4);
        assert_eq!(pair.b[0].anchors.len(), 4);
        for (hull, full) in [(4, 27.5), (3, 5.0)] {
            let step = lerp.clone().with_rings_sharing(true, RING_WORK, hull).at(0.5);
            let want = (full + 2.0) / 2.0;
            let stroke = step.appearance.stroke().expect("the step has a ring");
            assert!((stroke.width - want).abs() < 0.1, "ring weight with a share of {hull}: {} against {want}", stroke.width);
        }
    }

    /// A 300-anchor pair uses boxes at 1,000 steps and convex hulls at 800 steps.
    /// The middle ring's weight includes both keys' fill ratios measured the same way.
    #[test]
    fn a_blend_shares_its_hull_work_between_its_steps() {
        let turn = Affine::rotate_about(45.0_f64.to_radians(), Point::new(20.0, 30.0));
        let path = |cx: f64, w: f64, h: f64| {
            let corners = [
                Point::new(cx - w / 2.0, -h / 2.0),
                Point::new(cx + w / 2.0, -h / 2.0),
                Point::new(cx + w / 2.0, h / 2.0),
                Point::new(cx - w / 2.0, h / 2.0),
                Point::new(cx - w / 2.0, -h / 2.0),
            ];
            let points: Vec<_> = corners.windows(2).flat_map(|edge| (0..75).map(move |i| edge[0].lerp(edge[1], i as f64 / 75.0))).collect();
            PathData::single(SubPath::polyline(&points, true)).transformed(turn)
        };
        let paint = Paint::solid(Color::BLACK);
        let filled = Node::path(NodeId(1), path(0.0, 100.0, 60.0), Appearance::basic(paint.clone(), Paint::None, 1.0));
        let stroked = Node::path(NodeId(2), path(200.0, 60.0, 100.0), Appearance::basic(Paint::None, paint, 4.0));
        let keys = [Arc::new(filled), Arc::new(stroked)];
        let mut spec = BlendSpec { rings: true, ..Default::default() };
        // Keep the corresponding anchors paired one to one in the stored match.
        spec.matches = blend_matches(&keys, &spec);
        let contour = &mut spec.matches[0].contours[0];
        contour.start = 0;
        contour.splits = Default::default();
        let (lerp, _) = matched_pair(&keys[0], &keys[1], (None, None), spec.matches.first());
        let Shape::Path { pair, .. } = &lerp.shape else { panic!("the keys pair as paths") };
        assert_eq!(pair.a[0].anchors.len(), 300);
        assert_eq!(pair.b[0].anchors.len(), 300);

        let t = 400.0 / 801.0;
        let full = lerp_f64(100.0, 60.0, t).min(lerp_f64(60.0, 100.0, t)) / 2.0;
        for (steps, want) in [(1000, lerp_f64(30.0, 2.0, 500.0 / 1001.0)), (800, lerp_f64(full, 2.0, t))] {
            spec.spacing = BlendSpacing::Steps(steps);
            assert_eq!(blend_steps(&keys, &spec), vec![steps as usize]);
            let expanded = blend_expand(&keys, &spec);
            let stroke = expanded[steps as usize / 2].appearance.stroke().expect("the step has a ring");
            assert!((stroke.width - want).abs() < 0.25, "ring weight with {steps} steps: {} against {want}", stroke.width);
        }
    }

    /// Under the nonzero rule, a ring step covers the area of the nearer key: solid next to a key
    /// whose two squares run the same way, and with a hole next to one whose inner square runs the
    /// other way, whichever of them has the fill and whichever is in front.
    #[test]
    fn ring_steps_run_their_contours_as_the_nearer_key_does() {
        let key = |x: f64, hole: bool, appearance: Appearance| {
            let mut path = shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0));
            let mut inner = shapes::rectangle(Rect::new(x + 30.0, 30.0, x + 70.0, 70.0)).subpaths.remove(0);
            if hole {
                reverse_closed(&mut inner);
            }
            path.subpaths.push(inner);
            let mut n = Node::path(NodeId(1), path, appearance);
            if let NodeKind::Path { rule, .. } = &mut n.kind {
                *rule = FillRule::NonZero;
            }
            n
        };
        let has_hole = |n: &Node| {
            let (path, rule, _) = node_path(n).expect("the step is a path");
            assert_eq!((path.subpaths.len(), rule), (2, FillRule::NonZero));
            path.subpaths[0].area() * path.subpaths[1].area() < 0.0
        };
        for fill_has_hole in [false, true] {
            let filled = key(0.0, fill_has_hole, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let stroked = key(300.0, !fill_has_hole, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
            for (a, b, a_has_hole) in [(&filled, &stroked, fill_has_hole), (&stroked, &filled, !fill_has_hole)] {
                let pair = Lerp::new(a, b, (None, None)).with_rings(true);
                for (t, want) in [(0.25, a_has_hole), (0.75, !a_has_hole)] {
                    let step = pair.at(t);
                    assert_eq!(step.appearance.stroke().map(|s| s.align), Some(StrokeAlign::Inside), "the step at {t} is a ring");
                    assert_eq!(has_hole(&step), want, "hole at {t}, fill key with a hole: {fill_has_hole}");
                }
            }
        }
    }

    /// A nonzero path of the given boxes, each run the other way where its flag is set.
    fn boxes_key(boxes: &[(Rect, bool)], appearance: Appearance) -> Node {
        let subpaths = boxes.iter().map(|&(rect, reversed)| {
            let mut sp = shapes::rectangle(rect).subpaths.remove(0);
            if reversed {
                reverse_closed(&mut sp);
            }
            sp
        });
        let mut n = Node::path(NodeId(1), PathData::new(subpaths.collect()), appearance);
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = FillRule::NonZero;
        }
        n
    }

    /// An inner contour only one key has stays solid, or stays a hole, in the steps next to both
    /// keys when the other key's outer contour runs the other way.
    #[test]
    fn ring_steps_keep_the_winding_of_a_contour_only_one_key_has() {
        let fill = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let stroke = || Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        for hole in [false, true] {
            let two = [(Rect::new(0.0, 0.0, 100.0, 100.0), false), (Rect::new(30.0, 30.0, 70.0, 70.0), hole)];
            let one = [(Rect::new(300.0, 0.0, 400.0, 100.0), true)];
            for (extra, other) in [(boxes_key(&two, fill()), boxes_key(&one, stroke())), (boxes_key(&two, stroke()), boxes_key(&one, fill()))] {
                for (a, b, extra_in) in [(&extra, &other, "back"), (&other, &extra, "front")] {
                    let pair = Lerp::new(a, b, (None, None)).with_rings(true);
                    for t in [0.25, 0.75] {
                        let step = pair.at(t);
                        assert_eq!(step.appearance.stroke().map(|s| s.align), Some(StrokeAlign::Inside), "the step at {t} is a ring");
                        let (path, ..) = node_path(&step).expect("the step is a path");
                        let areas: Vec<f64> = path.subpaths.iter().map(SubPath::area).collect();
                        assert_eq!(areas.len(), 2);
                        assert_eq!(areas[0] * areas[1] < 0.0, hole, "hole at {t}, extra contour in the {extra_in} key: {areas:?}");
                    }
                }
            }
        }
    }

    /// When matching turned only some contours, a contour only one key has turns with the matched
    /// contour that holds it, else with one it holds, else with the largest one, which also decides
    /// when no work is left to compare the shapes.
    #[test]
    fn a_contour_only_one_key_has_turns_with_the_matched_contour_around_it() {
        let large = Rect::new(0.0, 0.0, 100.0, 100.0);
        let small = Rect::new(200.0, 0.0, 240.0, 40.0);
        let extras = [
            ("inside the small one", Rect::new(210.0, 10.0, 230.0, 30.0), true),
            ("around the small one", Rect::new(190.0, -10.0, 250.0, 50.0), true),
            ("inside the large one", Rect::new(20.0, 20.0, 60.0, 60.0), false),
            ("apart from both", Rect::new(400.0, 0.0, 430.0, 30.0), false),
        ];
        let mut boxes = vec![(large, false), (small, false)];
        boxes.extend(extras.iter().map(|&(_, rect, _)| (rect, false)));
        let filled = boxes_key(&boxes, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let stroked = boxes_key(&[(large, false), (small, true)], Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        let drawn = PathData::new(vec![shapes::rectangle(large).subpaths.remove(0)]).subpaths[0].area();
        for (a, b, t) in [(&filled, &stroked, 0.75), (&stroked, &filled, 0.25)] {
            let turned = |work: usize| -> Vec<bool> {
                let step = Lerp::new(a, b, (None, None)).with_rings_sharing(true, work, RING_HULL_WORK).at(t);
                let (path, ..) = node_path(&step).expect("the step is a path");
                path.subpaths.iter().map(|sp| sp.area() * drawn < 0.0).collect()
            };
            let compared = turned(RING_WORK);
            assert_eq!(compared[..2], [false, true], "the matched contours at {t} run as in the nearer key");
            for ((name, _, want), got) in extras.iter().zip(&compared[2..]) {
                assert_eq!(got, want, "the contour {name} at {t}");
            }
            assert_eq!(turned(0), [false, true, false, false, false, false], "all follow the largest contour at {t} with no work");
        }
    }

    /// A contour only one key has does not turn with a small matched contour that it only overlaps
    /// when a larger one holds it.
    #[test]
    fn a_contour_only_one_key_has_ignores_a_matched_contour_it_overlaps() {
        let (large, small) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(60.0, 60.0, 90.0, 90.0));
        // Three of the four side middles are inside the small contour.
        let extra = Rect::new(50.0, 65.0, 80.0, 85.0);
        let filled = boxes_key(&[(large, false), (small, false), (extra, false)], Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let stroked = boxes_key(&[(large, false), (small, true)], Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        let step = Lerp::new(&filled, &stroked, (None, None)).with_rings(true).at(0.75);
        let (path, ..) = node_path(&step).expect("the step is a path");
        let areas: Vec<f64> = path.subpaths.iter().map(SubPath::area).collect();
        assert!(areas[0] * areas[1] < 0.0, "the small contour turns: {areas:?}");
        assert!(areas[0] * areas[2] > 0.0, "the extra contour follows the large one: {areas:?}");
    }

    /// A line that a contour's spike comes near in its middle, and that is far from the contour on
    /// both sides of the spike, is not on it, but a line along two of its segments is.
    #[test]
    fn an_outline_checks_a_whole_line_against_its_edge() {
        let outline =
            |points: &[(f64, f64)]| KeyOutline::of(&SubPath::new(points.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect(), true));
        let square = outline(&[(30.0, 30.0), (70.0, 30.0), (70.0, 70.0), (30.0, 70.0)]);
        // A notch from x 40 to 60 whose floor has a spike up to just below the square's top side.
        let spiked = [(20.0, 20.0), (40.0, 20.0), (40.0, 60.0), (50.0, 30.01), (60.0, 60.0), (60.0, 20.0), (80.0, 20.0), (80.0, 80.0), (20.0, 80.0)];
        assert_eq!(outline(&spiked).holds(&square, &mut 1_000_000), Some(false), "the notch cuts into the square beside the spike");
        let split_side = [(30.0, 30.0), (45.0, 30.0), (70.0, 30.0), (70.0, 70.0), (30.0, 70.0)];
        assert_eq!(outline(&split_side).holds(&square, &mut 1_000_000), Some(true), "the same square with a side in two segments");
    }

    /// An outline does not hold a square that its notch cuts into, and holds a box that shares two
    /// edges with it, at any size of the art. The notch misses the middle of each side of the square.
    #[test]
    fn an_outline_finds_where_a_notch_cuts_a_tiny_contour() {
        for size in [1.0, 2e-7] {
            let outline = |points: &[(f64, f64)]| {
                KeyOutline::of(&SubPath::new(points.iter().map(|&(x, y)| Anchor::corner(Point::new(x * size, y * size))).collect(), true))
            };
            let notched = outline(&[(20.0, 20.0), (52.0, 20.0), (52.0, 60.0), (56.0, 60.0), (56.0, 20.0), (80.0, 20.0), (80.0, 80.0), (20.0, 80.0)]);
            let cut = outline(&[(30.0, 30.0), (70.0, 30.0), (70.0, 70.0), (30.0, 70.0)]);
            assert_eq!(notched.holds(&cut, &mut 1_000_000), Some(false), "the notch cuts into the square at size {size}");
            let sharing = outline(&[(20.0, 30.0), (52.0, 30.0), (52.0, 50.0), (20.0, 50.0)]);
            assert_eq!(notched.holds(&sharing, &mut 1_000_000), Some(true), "the box shares two edges at size {size}");
        }
    }

    /// A small matched contour with a notch does not hold a contour that the notch cuts into, but
    /// holds one that only shares edges with it. The notch misses the middle of each side of the
    /// contour it cuts into.
    #[test]
    fn a_notched_matched_contour_holds_only_a_contour_its_notch_does_not_cut() {
        let outline = |points: &[(f64, f64)]| SubPath::new(points.iter().map(|&(x, y)| Anchor::corner(Point::new(x, y))).collect(), true);
        let large = outline(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        let notched = outline(&[(20.0, 20.0), (52.0, 20.0), (52.0, 60.0), (56.0, 60.0), (56.0, 20.0), (80.0, 20.0), (80.0, 80.0), (20.0, 80.0)]);
        let cut = outline(&[(30.0, 30.0), (70.0, 30.0), (70.0, 70.0), (30.0, 70.0)]);
        let sharing = outline(&[(20.0, 30.0), (52.0, 30.0), (52.0, 50.0), (20.0, 50.0)]);
        let key = |subpaths: Vec<SubPath>, appearance: Appearance| {
            let mut n = Node::path(NodeId(1), PathData::new(subpaths), appearance);
            if let NodeKind::Path { rule, .. } = &mut n.kind {
                *rule = FillRule::NonZero;
            }
            n
        };
        let mut turned = notched.clone();
        reverse_closed(&mut turned);
        let filled = key(vec![large.clone(), notched, cut, sharing], Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let stroked = key(vec![large, turned], Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        let step = Lerp::new(&filled, &stroked, (None, None)).with_rings(true).at(0.75);
        let (path, ..) = node_path(&step).expect("the step is a path");
        let areas: Vec<f64> = path.subpaths.iter().map(SubPath::area).collect();
        assert!(areas[0] * areas[1] < 0.0, "the notched contour turns: {areas:?}");
        assert!(areas[0] * areas[2] > 0.0, "the contour the notch cuts into follows the large one: {areas:?}");
        assert!(areas[0] * areas[3] < 0.0, "the contour sharing edges follows the notched one: {areas:?}");
    }

    #[test]
    fn rings_keep_their_width_and_alignment_on_a_plate() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let mut filled = smooth_key((0.0, 0.0), (40.0, 40.0), red.clone(), Paint::None, 1.0);
        let mut stroked = smooth_key((200.0, 0.0), (40.0, 40.0), Paint::None, blue.clone(), 4.0);
        let step = |a: &Node, b: &Node| Lerp::new(a, b, (None, None)).with_rings(true).at(0.75);
        let composite = step(&filled, &stroked);
        let fill = filled.appearance.fill_mut().expect("the filled key has a fill");
        fill.plate_source = Some(Box::new(std::mem::replace(&mut fill.paint, Paint::None)));
        let stroke = stroked.appearance.stroke_mut().expect("the stroked key has a stroke");
        stroke.plate_source = Some(Box::new(stroke.paint.clone()));
        let plate = step(&filled, &stroked);
        let composite = composite.appearance.stroke().expect("the composite has a ring");
        let plate = plate.appearance.stroke().expect("the plate has a ring");
        assert_eq!((plate.width, plate.align), (composite.width, composite.align));
        assert_eq!(plate.align, StrokeAlign::Inside);
        assert_eq!(plate.paint, blue);
        assert_eq!(plate.plate_source.as_deref(), Some(&composite.paint));
        assert!(composite.paint != red && composite.paint != blue);
    }

    #[test]
    fn smooth_color_counts_the_change_from_fill_to_ring_stroke() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let filled = smooth_key((0.0, 0.0), (40.0, 40.0), red, Paint::None, 1.0);
        let stroked = smooth_key((200.0, 0.0), (40.0, 40.0), Paint::None, blue, 4.0);
        let keys = [Arc::new(filled), Arc::new(stroked)];
        let mut spec = BlendSpec { spacing: BlendSpacing::SmoothColor, ..Default::default() };
        let plain = blend_steps(&keys, &spec);
        spec.rings = true;
        let rings = blend_steps(&keys, &spec);
        assert!(rings[0] > plain[0], "Smooth Color makes {} ring steps and {} plain steps", rings[0], plain[0]);
    }

    #[test]
    fn smooth_color_for_rings_uses_plate_sources_only_in_pairs() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let mut filled = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::solid(Color::gray(0.2)), Paint::None, 1.0);
        let mut stroked = smooth_key((200.0, 0.0), (40.0, 40.0), Paint::None, Paint::solid(Color::gray(0.4)), 4.0);
        let spec = BlendSpec { spacing: BlendSpacing::SmoothColor, rings: true, ..Default::default() };
        let steps = |a: &Node, b: &Node| blend_steps(&[Arc::new(a.clone()), Arc::new(b.clone())], &spec);
        let gray_steps = steps(&filled, &stroked);
        stroked.appearance.stroke_mut().expect("the stroked key has a stroke").plate_source = Some(Box::new(blue.clone()));
        assert_eq!(steps(&filled, &stroked), gray_steps);

        let fill = filled.appearance.fill_mut().expect("the filled key has a fill");
        fill.paint = Paint::None;
        fill.plate_source = Some(Box::new(red.clone()));
        let plate_steps = steps(&filled, &stroked);
        let fill = filled.appearance.fill_mut().expect("the filled key has a fill");
        fill.paint = red;
        fill.plate_source = None;
        let stroke = stroked.appearance.stroke_mut().expect("the stroked key has a stroke");
        stroke.paint = blue;
        stroke.plate_source = None;
        assert_eq!(plate_steps, steps(&filled, &stroked));
    }

    /// Rings need a closed key with only a fill and a closed key with only a stroke: a filled key
    /// that also strokes, an open stroke key, and a stroke with a brush, dashes, a width profile,
    /// effects, or a gradient along its path keep the plain rule. So do a point key, a fill row
    /// with an effect, an object-level effect, a pattern fill, or a contour gradient.
    #[test]
    fn rings_leave_other_pairs_to_the_plain_rule() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let stroked = smooth_key((200.0, 0.0), (40.0, 40.0), Paint::None, blue.clone(), 4.0);
        let both = smooth_key((0.0, 0.0), (40.0, 40.0), red.clone(), blue.clone(), 1.0);
        let open = Node::path(NodeId(2), PathData::new(lines(180.0, 220.0, &[0.0])), Appearance::basic(Paint::None, blue.clone(), 4.0));
        let filled = smooth_key((0.0, 0.0), (40.0, 40.0), red.clone(), Paint::None, 1.0);
        let styled = |edit: fn(&mut StrokeLayer)| {
            let mut n = stroked.clone();
            if let Some(s) = n.appearance.stroke_mut() {
                edit(s);
            }
            n
        };
        let brushed = styled(|s| s.brush = Some("Pen".into()));
        let dashed = styled(|s| s.dash = Some(Dash { pattern: vec![6.0, 30.0], ..Default::default() }));
        let profiled = styled(|s| s.profile = Some(WidthProfile::lens()));
        let offset = styled(|s| {
            s.effects.push(crate::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 3.0}), visible: true });
        });
        let mut filled_offset = filled.clone();
        filled_offset.appearance.effects.push(crate::Effect {
            id: "path.offsetPath".into(),
            params: serde_json::json!({"offset": 3.0}),
            visible: true,
        });
        let mut row_offset = filled.clone();
        row_offset.appearance.fill_mut().expect("the fill key has a fill").effects = filled_offset.appearance.effects.clone();
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let patterned = smooth_key((0.0, 0.0), (40.0, 40.0), pattern, Paint::None, 1.0);
        let dot = SubPath::polyline(&[Point::ZERO; 3], true);
        let point = Node::path(NodeId(1), PathData::single(dot), Appearance::basic(red, Paint::None, 1.0));
        let along = styled(|s| {
            s.paint = gradient_fill(red_to_blue(GradientKind::Linear));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        let pairs = [
            (&both, &stroked, "a filled key that strokes"),
            (&filled, &open, "an open key"),
            (&filled, &brushed, "a brush"),
            (&filled, &dashed, "dashes"),
            (&filled, &profiled, "a width profile"),
            (&filled, &offset, "a stroke effect"),
            (&filled_offset, &stroked, "an object-level effect"),
            (&row_offset, &stroked, "a fill effect"),
            (&patterned, &stroked, "a pattern fill"),
            (&point, &stroked, "a closed point key"),
            (&filled, &along, "a gradient along the path"),
        ];
        for (a, b, what) in pairs {
            let pair = Lerp::new(a, b, (None, None));
            let plain = pair.at(0.5);
            let step = pair.with_rings(true).at(0.5);
            assert_eq!(step.appearance, plain.appearance, "{what} follows the plain rule");
        }
        let contour = smooth_key((0.0, 0.0), (40.0, 40.0), gradient_fill(red_to_blue(GradientKind::Contour)), Paint::None, 1.0);
        let step = Lerp::new(&contour, &stroked, (None, None)).with_rings(true).at(0.5);
        assert_eq!(step_gradient(&step).gradient.kind, GradientKind::Contour, "a contour gradient keeps the fill");
    }

    #[test]
    fn rings_place_a_gradient_within_a_stroke_with_dormant_along_mode() {
        let fill = gradient_fill(red_to_blue(GradientKind::Linear));
        let filled = smooth_key((0.0, 0.0), (40.0, 40.0), fill, Paint::None, 1.0);
        let mut stroked = smooth_key((200.0, 0.0), (40.0, 40.0), Paint::None, Paint::solid(Color::BLACK), 4.0);
        stroked.appearance.stroke_mut().expect("the stroked key has a stroke").gradient_mode = StrokeGradientMode::Along;

        let step = Lerp::new(&filled, &stroked, (None, None)).with_rings(true).at(0.5);
        assert!(step.appearance.fill_paint().is_none());
        let stroke = step.appearance.stroke().expect("the step has a ring");
        assert_eq!(stroke.align, StrokeAlign::Inside);
        assert!(matches!(&stroke.paint, Paint::Gradient(_)));
        assert_eq!(stroke.gradient_mode, StrokeGradientMode::Within);
    }

    /// A blend with `rings` set draws its expanded steps as rings, members of groups included.
    #[test]
    fn a_blend_with_rings_expands_to_rings() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let filled = smooth_key((0.0, 0.0), (40.0, 40.0), red.clone(), Paint::None, 1.0);
        let stroked = smooth_key((200.0, 0.0), (40.0, 40.0), Paint::None, blue, 4.0);
        let grouped = |n: &Node| Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(n.clone())], clip: false });
        for (a, b) in [(filled.clone(), stroked.clone()), (grouped(&filled), grouped(&stroked))] {
            let keys = [Arc::new(a), Arc::new(b)];
            let mut spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
            let plain = blend_expand(&keys, &spec);
            spec.rings = true;
            let ringed = blend_expand(&keys, &spec);
            let leaf = |n: &Node| n.children().and_then(|c| c.first().map(|c| (**c).clone())).unwrap_or_else(|| n.clone());
            assert_eq!(ringed.len(), 5);
            for (p, r) in plain[1..4].iter().zip(&ringed[1..4]) {
                let (p, r) = (leaf(p), leaf(r));
                assert_eq!(p.appearance.fill_paint(), red, "the plain step keeps the fill");
                assert!(r.appearance.fill_paint().is_none(), "the ring step has no fill");
                assert_eq!(r.appearance.stroke().map(|s| s.align), Some(StrokeAlign::Inside));
            }
        }
    }

    /// A black stroke of `width` with `align` on a square of side 40 centered at `x`, with no fill.
    fn aligned_key(x: f64, width: f64, align: StrokeAlign) -> Node {
        let mut n = smooth_key((x, 0.0), (40.0, 40.0), Paint::None, Paint::solid(Color::BLACK), width);
        n.appearance.stroke_mut().unwrap().align = align;
        n
    }

    /// `n` with its stroke changed by `edit`.
    fn restroked(mut n: Node, edit: impl FnOnce(&mut StrokeLayer)) -> Node {
        edit(n.appearance.stroke_mut().unwrap());
        n
    }

    /// The alignment and weight of each stroke `n` paints, bottom first.
    fn stroke_rows(n: &Node) -> Vec<(StrokeAlign, f64)> {
        n.appearance.painted_strokes().map(|s| (s.align, s.width)).collect()
    }

    /// Each edge of the stroke goes evenly from one key to the other, whatever the weights, and the
    /// contours stay as they are without the option.
    #[test]
    fn stroke_edges_go_evenly_between_two_alignments() {
        use StrokeAlign::{Center, Inside, Outside};
        // The two keys' alignments and weights, a position, and the strokes of the step there.
        let cases = [
            ((Inside, 4.0), (Outside, 8.0), 0.25, vec![(Inside, 3.0), (Center, 4.0)]),
            ((Inside, 4.0), (Outside, 8.0), 0.5, vec![(Outside, 4.0), (Center, 4.0)]),
            ((Inside, 4.0), (Outside, 8.0), 0.75, vec![(Outside, 6.0), (Center, 2.0)]),
            ((Outside, 8.0), (Center, 6.0), 0.5, vec![(Outside, 5.5), (Center, 3.0)]),
            ((Center, 6.0), (Inside, 4.0), 0.5, vec![(Inside, 3.5), (Center, 3.0)]),
            ((Inside, 4.0), (Outside, 4.0), 0.5, vec![(Center, 4.0)]),
            ((Inside, 4.0), (Outside, 0.0), 0.5, vec![(Inside, 2.0)]),
            ((Center, 0.0), (Outside, 4.0), 0.25, vec![(Outside, 1.0)]),
        ];
        for (a, b, t, want) in cases {
            let pair = Lerp::new(&aligned_key(0.0, a.1, a.0), &aligned_key(200.0, b.1, b.0), (None, None));
            let plain = pair.at(t);
            let step = pair.with_stroke_edges(true).at(t);
            assert_eq!(stroke_rows(&step), want, "{a:?} to {b:?} at {t}");
            assert_eq!(step.kind, plain.kind, "{a:?} to {b:?} at {t}");
        }
    }

    /// Where a stroke drawn over itself shows, the two strokes of a step meet at the path.
    #[test]
    fn stroke_edges_of_see_through_strokes_do_not_overlap() {
        let see_through: [fn(&mut StrokeLayer); 4] = [
            |s| s.opacity = 0.5,
            |s| s.blend = vectorcraft_color::BlendMode::Multiply,
            |s| s.paint = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY },
            |s| {
                let mut g = red_to_blue(GradientKind::Linear);
                g.gradient.stops[0].opacity = 0.5;
                s.paint = gradient_fill(g);
            },
        ];
        for (i, edit) in see_through.into_iter().enumerate() {
            let a = restroked(aligned_key(0.0, 4.0, StrokeAlign::Inside), edit);
            let b = restroked(aligned_key(200.0, 8.0, StrokeAlign::Outside), edit);
            let step = Lerp::new(&a, &b, (None, None)).with_stroke_edges(true).at(0.25);
            assert_eq!(stroke_rows(&step), [(StrokeAlign::Inside, 3.0), (StrokeAlign::Outside, 2.0)], "case {i}");
        }
    }

    /// Both strokes of a step show the gradient where one stroke of the step's weight does.
    #[test]
    fn stroke_edges_share_one_gradient_placement() {
        let graded = |s: &mut StrokeLayer| s.paint = gradient_fill(red_to_blue(GradientKind::Linear));
        let a = restroked(aligned_key(0.0, 4.0, StrokeAlign::Inside), graded);
        let b = restroked(aligned_key(200.0, 8.0, StrokeAlign::Outside), graded);
        let pair = Lerp::new(&a, &b, (None, None));
        let plain = pair.at(0.25);
        let one = plain.appearance.stroke().unwrap();
        assert_eq!(one.width, 5.0);
        let Paint::Gradient(fitted) = &one.paint else { panic!("a gradient stroke") };
        let want = fitted.resolve(plain.geometric_bounds().unwrap().inflate(2.5, 2.5));
        let step = pair.with_stroke_edges(true).at(0.25);
        let placed: Vec<_> = step.appearance.painted_strokes().map(|s| if let Paint::Gradient(g) = &s.paint { g.geom } else { None }).collect();
        assert_eq!(placed, [Some(want), Some(want)]);
    }

    /// Both strokes of a step take the interpolated dashes and width profile and the nearer key's
    /// caps and joins.
    #[test]
    fn stroke_edges_keep_width_profiles_dashes_and_caps() {
        let even = |f: f64| Some(WidthProfile { points: vec![(0.0, f, f), (1.0, f, f)] });
        let a = restroked(aligned_key(0.0, 4.0, StrokeAlign::Inside), |s| {
            s.dash = Some(Dash { pattern: vec![10.0, 20.0], ..Default::default() });
            s.profile = even(1.0);
            (s.cap, s.join) = (LineCap::Square, LineJoin::Round);
        });
        let b = restroked(aligned_key(200.0, 8.0, StrokeAlign::Outside), |s| {
            s.dash = Some(Dash { pattern: vec![30.0, 20.0], ..Default::default() });
            s.profile = even(0.5);
        });
        let step = Lerp::new(&a, &b, (None, None)).with_stroke_edges(true).at(0.25);
        assert_eq!(stroke_rows(&step), [(StrokeAlign::Inside, 3.0), (StrokeAlign::Center, 4.0)]);
        for stroke in step.appearance.painted_strokes() {
            assert_eq!(stroke.dash.as_ref().map(|d| d.pattern.clone()), Some(vec![15.0, 20.0]));
            assert_eq!(stroke.profile.as_ref().map(|p| p.at(0.5)), Some((0.875, 0.875)));
            assert_eq!((stroke.cap, stroke.join), (LineCap::Square, LineJoin::Round));
        }
    }

    /// Pairs that do not qualify take the nearer key's alignment, as every pair does without the
    /// option.
    #[test]
    fn stroke_edges_leave_other_pairs_to_the_plain_rule() {
        let (inside, outside) = (aligned_key(0.0, 4.0, StrokeAlign::Inside), aligned_key(200.0, 8.0, StrokeAlign::Outside));
        let mut open = Node::path(NodeId(1), PathData::new(lines(-20.0, 20.0, &[0.0])), Appearance::default());
        open.appearance = inside.appearance.clone();
        let mut mixed = inside.clone();
        if let NodeKind::Path { path, .. } = &mut mixed.kind {
            path.subpaths.extend(lines(-20.0, 20.0, &[60.0]));
        }
        // Widths that go up and down from each point to the next, so that no point can be left out.
        let detailed = |n: usize| {
            let width = |i: usize| if i.is_multiple_of(2) { 1.0 } else { 0.5 };
            WidthProfile { points: (0..n).map(|i| (i as f64 / (n - 1) as f64, width(i), width(i))).collect() }
        };
        let offset = crate::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 3.0}), visible: true };
        let mut object_effect = inside.clone();
        object_effect.appearance.effects.push(offset.clone());
        let mut fill_effect = inside.clone();
        fill_effect.appearance.set_fill(Paint::solid(Color::WHITE));
        fill_effect.appearance.fill_mut().unwrap().effects.push(offset.clone());
        let cases = [
            (open, "an open key"),
            (mixed, "a key with an open and a closed contour"),
            (restroked(inside.clone(), |s| s.brush = Some("Pen".into())), "a brush"),
            (restroked(inside.clone(), |s| s.align = StrokeAlign::Outside), "one alignment"),
            (
                restroked(inside.clone(), |s| {
                    s.paint = gradient_fill(red_to_blue(GradientKind::Linear));
                    s.gradient_mode = StrokeGradientMode::Along;
                }),
                "a gradient along the path",
            ),
            (restroked(inside.clone(), |s| s.paint = gradient_fill(red_to_blue(GradientKind::Contour))), "a contour gradient"),
            (restroked(inside.clone(), |s| s.paint = Paint::None), "a stroke with no paint"),
            (restroked(inside.clone(), |s| s.effects.push(offset.clone())), "a stroke effect"),
            (object_effect, "an object-level effect"),
            (fill_effect, "a fill effect"),
            (restroked(inside.clone(), |s| s.profile = Some(detailed(4000))), "a width profile of 4,000 points"),
        ];
        for (a, what) in &cases {
            let pair = Lerp::new(a, &outside, (None, None));
            let plain = [0.25, 0.75].map(|t| pair.at(t));
            let on = pair.with_stroke_edges(true);
            assert_eq!([0.25, 0.75].map(|t| on.at(t)), plain, "{what} follows the plain rule");
        }
        let mut group = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(inside.clone())], clip: false });
        group.appearance.effects.push(offset);
        let other = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(outside.clone())], clip: false });
        let pair = Lerp::new(&group, &other, (None, None));
        let plain = pair.at(0.25);
        assert_eq!(pair.with_stroke_edges(true).at(0.25), plain, "a group with an effect follows the plain rule");
        // Don't Fill Open Paths limits a group's fill to closed subpaths, which reads no stroke.
        let limited = |n: &Node, id: u64| {
            let mut group = Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(n.clone())], clip: false });
            group.appearance.set_fill(Paint::solid(Color::WHITE));
            let closed = crate::Effect { id: crate::open_fills::CLOSED_PARTS.into(), params: serde_json::Value::Null, visible: true };
            group.appearance.fill_mut().unwrap().effects.push(closed);
            group
        };
        let step = Lerp::new(&limited(&inside, 3), &limited(&outside, 4), (None, None)).with_stroke_edges(true).at(0.25);
        let rows = stroke_rows(&step.children().unwrap()[0]);
        assert_eq!(rows, [(StrokeAlign::Inside, 3.0), (StrokeAlign::Center, 4.0)], "groups whose fills paint closed subpaths");
        let shorter = restroked(inside.clone(), |s| s.profile = Some(detailed(128)));
        let step = Lerp::new(&shorter, &outside, (None, None)).with_stroke_edges(true).at(0.25);
        assert_eq!(stroke_rows(&step), [(StrokeAlign::Inside, 3.0), (StrokeAlign::Center, 4.0)], "a width profile of 128 points");
        let off = Lerp::new(&inside, &outside, (None, None)).with_stroke_edges(false);
        assert_eq!([0.25, 0.75].map(|t| stroke_rows(&off.at(t))), [[(StrokeAlign::Inside, 5.0)], [(StrokeAlign::Outside, 7.0)]], "off");
    }

    /// A ring step keeps its one inside stroke, though the fill key has a stroke of no weight.
    #[test]
    fn stroke_edges_leave_ring_steps_alone() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let filled = restroked(smooth_key((0.0, 0.0), (40.0, 40.0), red, blue.clone(), 0.0), |s| s.align = StrokeAlign::Outside);
        let stroked = smooth_key((200.0, 0.0), (40.0, 40.0), Paint::None, blue, 4.0);
        let rings = Lerp::new(&filled, &stroked, (None, None)).with_rings(true);
        assert!(rings.rings.is_some());
        let plain = rings.at(0.5);
        assert_eq!(rings.with_stroke_edges(true).at(0.5), plain);
    }

    /// Rows pair as in other steps: only the pair with two alignments changes, right where it is in
    /// the stack, and stacks that do not match pair their top strokes.
    #[test]
    fn stroke_edges_pair_rows_as_other_steps_do() {
        use StrokeAlign::{Center, Inside, Outside};
        let mut a = aligned_key(0.0, 4.0, Inside);
        let mut b = aligned_key(200.0, 8.0, Outside);
        let mut other = StrokeLayer::new(Paint::solid(Color::WHITE), 10.0);
        other.align = Outside;
        a.appearance.items.insert(0, AppearanceItem::Stroke(other.clone()));
        let step = Lerp::new(&a, &b, (None, None)).with_stroke_edges(true).at(0.25);
        assert_eq!(stroke_rows(&step), [(Outside, 10.0), (Inside, 3.0), (Center, 4.0)], "stacks that do not match");
        b.appearance.items.insert(0, AppearanceItem::Stroke(other.clone()));
        for n in [&mut a, &mut b] {
            n.appearance.items.push(AppearanceItem::Stroke(other.clone()));
        }
        let step = Lerp::new(&a, &b, (None, None)).with_stroke_edges(true).at(0.25);
        assert_eq!(stroke_rows(&step), [(Outside, 10.0), (Inside, 3.0), (Center, 4.0), (Outside, 10.0)], "stacks that match");
    }

    /// A live rectangle's steps stay live rectangles.
    #[test]
    fn stroke_edges_of_live_rectangles_go_evenly_and_the_steps_stay_live() {
        let styled = |x: f64, width, align| {
            let mut n = rounded(x, 40.0, 40.0, 5.0);
            n.appearance = aligned_key(0.0, width, align).appearance;
            n
        };
        let (a, b) = (styled(0.0, 4.0, StrokeAlign::Inside), styled(200.0, 8.0, StrokeAlign::Outside));
        let step = Lerp::new(&a, &b, (None, None)).with_stroke_edges(true).at(0.25);
        assert!(matches!(&step.kind, NodeKind::Path { live: Some(_), .. }));
        assert_eq!(stroke_rows(&step), [(StrokeAlign::Inside, 3.0), (StrokeAlign::Center, 4.0)]);
    }

    /// A blend with `stroke_edges` set expands to steps with both edges between the keys', members
    /// of groups included, and its keys keep their strokes.
    #[test]
    fn a_blend_with_stroke_edges_expands_to_evenly_spaced_edges() {
        use StrokeAlign::{Center, Inside, Outside};
        let grouped = |n: &Node| Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(n.clone())], clip: false });
        let (a, b) = (aligned_key(0.0, 4.0, Inside), aligned_key(200.0, 8.0, Outside));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), stroke_edges: true, ..Default::default() };
        for (a, b) in [(a.clone(), b.clone()), (grouped(&a), grouped(&b))] {
            let steps = blend_expand(&[Arc::new(a), Arc::new(b)], &spec);
            let rows: Vec<_> = steps.iter().map(|n| stroke_rows(n.children().and_then(|c| c.first()).map_or(n, |c| c))).collect();
            let want = [
                vec![(Inside, 4.0)],
                vec![(Inside, 3.0), (Center, 4.0)],
                vec![(Outside, 4.0), (Center, 4.0)],
                vec![(Outside, 6.0), (Center, 2.0)],
                vec![(Outside, 8.0)],
            ];
            assert_eq!(rows, want);
        }
    }

    /// A solid stroke that keeps a gradient mode gives it to the steps near it, so a gradient key
    /// beside it follows the plain rule. Solid and freeform strokes, which ignore the mode, take the
    /// option whatever their modes, a freeform one beside a linear gradient too.
    #[test]
    fn stroke_edges_look_at_the_gradient_mode_a_solid_stroke_keeps() {
        let across = restroked(aligned_key(200.0, 8.0, StrokeAlign::Outside), |s| s.gradient_mode = StrokeGradientMode::Across);
        let solid = aligned_key(0.0, 4.0, StrokeAlign::Inside);
        let graded = restroked(solid.clone(), |s| s.paint = gradient_fill(red_to_blue(GradientKind::Linear)));
        let pair = Lerp::new(&graded, &across, (None, None));
        let plain = pair.at(0.75);
        assert_eq!(pair.with_stroke_edges(true).at(0.75), plain);
        let freeform = restroked(solid.clone(), |s| s.paint = gradient_fill(red_to_blue(GradientKind::Freeform)));
        let freeform_across = restroked(across.clone(), |s| s.paint = gradient_fill(red_to_blue(GradientKind::Freeform)));
        for (key, other, what) in [(solid, &across, "solid"), (freeform, &across, "freeform"), (graded, &freeform_across, "linear beside freeform")] {
            let step = Lerp::new(&key, other, (None, None)).with_stroke_edges(true).at(0.75);
            assert_eq!(stroke_rows(&step), [(StrokeAlign::Outside, 6.0), (StrokeAlign::Center, 2.0)], "{what}");
        }
    }

    /// While [`SingleStrokes`] is on, a blend with `stroke_edges` set has the steps of one without
    /// it, and the option applies again once it is dropped.
    #[test]
    fn single_strokes_leave_the_stroke_edges_option_out_while_on() {
        let keys = [Arc::new(aligned_key(0.0, 4.0, StrokeAlign::Inside)), Arc::new(aligned_key(200.0, 8.0, StrokeAlign::Outside))];
        let rows = |stroke_edges| {
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), stroke_edges, ..Default::default() };
            blend_expand(&keys, &spec).iter().map(stroke_rows).collect::<Vec<_>>()
        };
        let (off, on) = (rows(false), rows(true));
        assert_eq!((off[1].len(), on[1].len()), (1, 2));
        {
            let _single = SingleStrokes::set(true);
            assert_eq!(rows(true), off);
        }
        assert_eq!(rows(true), on);
    }

    /// A plate whose ink the strokes do not hold draws them where the composite does.
    #[test]
    fn stroke_edges_stay_where_they_are_on_a_plate() {
        let (a, b) = (aligned_key(0.0, 4.0, StrokeAlign::Inside), aligned_key(200.0, 8.0, StrokeAlign::Outside));
        let cleared = |n: Node| restroked(n, |s| s.plate_source = Some(Box::new(std::mem::replace(&mut s.paint, Paint::None))));
        let plate = Lerp::new(&cleared(a), &cleared(b), (None, None)).with_stroke_edges(true).at(0.25);
        let rows: Vec<_> = plate
            .appearance
            .items
            .iter()
            .filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some((s.align, s.width, s.plate_source.is_some())) } else { None })
            .collect();
        assert_eq!(rows, [(StrokeAlign::Inside, 3.0, true), (StrokeAlign::Center, 4.0, true)]);
    }

    /// A front key's stroke copied whole against a back key's stroke with no paint is charged to
    /// the step budget for its whole width profile, even where an interpolated pair is thinned,
    /// twice when an open key's stroke runs out and back, and the back key's replaced profile is
    /// not charged.
    #[test]
    fn a_copied_stroke_profile_is_charged_in_full() {
        let n = 8 * MAX_BLEND_PROFILE_POINTS;
        let points = (0..n).map(|i| (i as f64 / (n - 1) as f64, 1.0 + (i % 2) as f64, 1.0)).collect();
        let mut front = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        front.profile = Some(WidthProfile { points });
        front.profile_start = 0.25;
        let a = Appearance { items: vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 2.0))], ..Default::default() };
        let b = Appearance { items: vec![AppearanceItem::Stroke(front)], ..Default::default() };
        let closed = (StrokeClosure::Closed, StrokeClosure::Closed);
        assert_eq!(appearance_profile_weight(&a, &b, closed), profile_tuple_weight(n));
        assert!(profile_tuple_weight(n) > 0);
        // A back key with no stroke row at all is charged the same.
        let filled = Appearance { items: vec![AppearanceItem::Fill(crate::appearance::FillLayer::new(Paint::None))], ..Default::default() };
        assert_eq!(appearance_profile_weight(&filled, &b, closed), profile_tuple_weight(n));
        // An open front key against a closed back key draws its profile out and back.
        assert_eq!(appearance_profile_weight(&a, &b, (StrokeClosure::Closed, StrokeClosure::Open)), profile_tuple_weight(2 * n));
        assert_eq!(
            appearance_profile_weight(&a, &b, (StrokeClosure::Open, StrokeClosure::Closed)),
            profile_tuple_weight(n),
            "a closed front key does not fold"
        );
        // A profile short enough to cost nothing is charged once folding makes it longer than that.
        let short = 2 * MAX_BLEND_PROFILE_POINTS - 1;
        let mut folded = b.clone();
        if let AppearanceItem::Stroke(s) = &mut folded.items[0]
            && let Some(p) = &mut s.profile
        {
            p.points.truncate(short);
        }
        assert_eq!(appearance_profile_weight(&a, &folded, closed), 0);
        let cost = appearance_profile_weight(&a, &folded, (StrokeClosure::Closed, StrokeClosure::Open));
        assert!(cost > 0);
        assert_eq!(cost, profile_tuple_weight(2 * short));
        // The back key's unpainted profile is replaced on every step, so it costs nothing.
        let (AppearanceItem::Stroke(dense), AppearanceItem::Stroke(plain)) = (&b.items[0], &a.items[0]) else { panic!("strokes") };
        let mut back = dense.clone();
        back.paint = Paint::None;
        let mut front = plain.clone();
        front.paint = Paint::solid(Color::BLACK);
        let a = Appearance { items: vec![AppearanceItem::Stroke(back)], ..Default::default() };
        let b = Appearance { items: vec![AppearanceItem::Stroke(front)], ..Default::default() };
        assert_eq!(appearance_profile_weight(&a, &b, closed), 0);
    }

    /// A front key's stroke below its contents, copied into a step whose back key has no stroke
    /// row, stays below the step's contents.
    #[test]
    fn a_copied_front_stroke_stays_below_contents() {
        let fill = AppearanceItem::Fill(crate::appearance::FillLayer::new(Paint::solid(Color::WHITE)));
        let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 4.0));
        let a = Appearance { items: vec![fill.clone()], ..Default::default() };
        let b = Appearance { items: vec![stroke, fill], contents_index: Some(1), ..Default::default() };
        let step = lerp_appearance(&a, &b, 0.25);
        let stroke_index = step.items.iter().rposition(|item| matches!(item, AppearanceItem::Stroke(_))).expect("the step has the stroke row");
        assert!(stroke_index < step.contents_at(), "the copied stroke paints below the contents");
    }

    /// A fill copied from either key stays below the step's contents when it paints below the
    /// source key's contents and the nearer key has no fill row.
    #[test]
    fn a_copied_fill_stays_below_contents() {
        let fill = AppearanceItem::Fill(crate::appearance::FillLayer::new(Paint::solid(Color::rgb8(255, 0, 0))));
        let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0));
        let painted = Appearance { items: vec![fill, stroke.clone()], contents_index: Some(1), ..Default::default() };
        let unfilled = Appearance { items: vec![stroke], ..Default::default() };
        for (a, b, t) in [(&unfilled, &painted, 0.25), (&painted, &unfilled, 0.75)] {
            let step = lerp_appearance(a, b, t);
            let fill_index = step.items.iter().rposition(|item| matches!(item, AppearanceItem::Fill(_))).expect("the step has the fill row");
            assert!(fill_index < step.contents_at(), "the copied fill paints below the contents at {t}");
        }
    }

    /// A fill or stroke copied over a row with no paint goes to the side of the contents it has
    /// on its own key, from above to below and back, whether or not the keys' stacks match. The
    /// other rows keep their side and their order.
    #[test]
    fn a_copied_row_that_replaces_another_keeps_its_side_of_the_contents() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let fill = |p: &Paint| AppearanceItem::Fill(crate::appearance::FillLayer::new(p.clone()));
        let stroke = |p: &Paint| AppearanceItem::Stroke(StrokeLayer::new(p.clone(), 4.0));
        let none = Paint::None;
        let rows = |items: &[AppearanceItem], below: usize| {
            let mut ap = Appearance { items: items.to_vec(), ..Default::default() };
            ap.set_contents_at(below);
            ap
        };
        // Each step's paints below the contents and above them.
        let sides = |a: &Appearance, b: &Appearance, t: f64| {
            let step = lerp_appearance(a, b, t);
            let (below, above) = step.split_contents();
            let paints = |items: &[AppearanceItem]| items.iter().map(|i| i.paint().clone()).collect::<Vec<_>>();
            (paints(below), paints(above))
        };
        // Matching stacks.
        let empty = rows(&[fill(&none), stroke(&none)], 0);
        let filled = rows(&[fill(&red), stroke(&none)], 1);
        assert_eq!(sides(&empty, &filled, 0.25), (vec![red.clone()], vec![none.clone()]));
        assert_eq!(sides(&filled, &empty, 0.75), (vec![red.clone()], vec![none.clone()]));
        let stroked = rows(&[fill(&none), stroke(&blue)], 2);
        assert_eq!(sides(&empty, &stroked, 0.25), (vec![blue.clone()], vec![none.clone()]), "only the copied stroke moves");
        let empty_below = rows(&[fill(&none), stroke(&none)], 2);
        let filled_above = rows(&[fill(&red), stroke(&none)], 0);
        assert_eq!(sides(&empty_below, &filled_above, 0.25), (vec![none.clone()], vec![red.clone()]), "from below to above");
        // Different stacks: the nearer key has one more stroke on top of its fill.
        let empty = rows(&[stroke(&none), fill(&none), stroke(&none)], 0);
        assert_eq!(sides(&empty, &filled, 0.25), (vec![red.clone()], vec![none.clone(), none.clone()]));
        assert_eq!(sides(&filled, &empty, 0.75), (vec![red], vec![none.clone(), none.clone()]));
        assert_eq!(sides(&empty, &stroked, 0.25), (vec![blue.clone()], vec![none.clone(), none.clone()]));
        let empty_below = rows(&[stroke(&none), fill(&none), stroke(&none)], 3);
        let stroked_above = rows(&[fill(&none), stroke(&blue)], 0);
        assert_eq!(sides(&empty_below, &stroked_above, 0.25), (vec![none.clone(), none.clone()], vec![blue.clone()]));
        // A copied fill goes under the painted strokes of its side, whether it adds a row or
        // moves one, and a moved stroke goes over the painted fills of its side.
        let (red, below) = (Paint::solid(Color::rgb8(255, 0, 0)), |items: &[AppearanceItem]| rows(items, items.len()));
        let both = below(&[fill(&red), stroke(&blue)]);
        assert_eq!(sides(&below(&[stroke(&blue)]), &both, 0.25), (vec![red.clone(), blue.clone()], vec![]));
        let unfilled = rows(&[stroke(&blue), fill(&none)], 1);
        assert_eq!(sides(&unfilled, &both, 0.25), (vec![red.clone(), blue.clone()], vec![]));
        // It stays over the other fills.
        let green = Paint::solid(Color::rgb8(0, 255, 0));
        let layered = rows(&[fill(&green), stroke(&blue), fill(&none)], 2);
        assert_eq!(sides(&layered, &both, 0.25), (vec![green, red.clone(), blue.clone()], vec![]));
        let unstroked = rows(&[stroke(&none), fill(&red)], 1);
        let both_above = rows(&[fill(&red), stroke(&blue)], 0);
        assert_eq!(sides(&unstroked, &both_above, 0.25), (vec![], vec![red, blue]));
    }

    /// The steps between two groups keep a copied stroke below the members, as the front group
    /// paints it, and so do the steps from a path to a group. Paths have no contents row, so steps
    /// that are paths keep their rows in order.
    #[test]
    fn group_steps_keep_a_copied_stroke_below_the_members() {
        let blue = Paint::solid(Color::rgb8(0, 0, 255));
        let member = || Node::path(NodeId(3), PathData::new(lines(0.0, 10.0, &[0.0, 20.0])), Appearance::default());
        let empty = Appearance::basic(Paint::None, Paint::None, 4.0);
        let mut stroked = Appearance::basic(Paint::None, blue.clone(), 4.0);
        stroked.set_contents_at(2);
        let step = |back_group: bool, front_group: bool| {
            let key = |id, ap: &Appearance, group: bool| {
                let mut n = if group { Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(member())], clip: false }) } else { member() };
                n.appearance = ap.clone().into();
                n
            };
            Lerp::new(&key(1, &empty, back_group), &key(2, &stroked, front_group), (None, None)).at(0.25)
        };
        let group = step(true, true);
        let (below, above) = group.appearance.split_contents();
        assert_eq!((below.len(), above.len()), (1, 1));
        assert_eq!(below[0].paint(), &blue);
        // A path stands in for a group of one, so its steps toward a group are groups too.
        let mixed = step(false, true);
        assert_eq!(step_members(&mixed).len(), 1);
        let (below, _) = mixed.appearance.split_contents();
        assert!(below.iter().any(|row| row.paint() == &blue), "the group's stroke paints below the member");
        let path = step(false, false);
        assert!(matches!(path.kind, NodeKind::Path { .. }));
        assert_eq!(path.appearance.items[1].paint(), &blue, "a path's rows keep their order");
    }

    /// Text runs follow the same rule: a run filled red against a run in front stroked blue at
    /// 2 pt keeps the red fill and draws the blue stroke at a weight growing from 0.
    #[test]
    fn text_runs_keep_a_fill_or_stroke_against_no_paint() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let text = |x: f64, style: crate::CharStyle| {
            Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(x, 50.0), "Hi", style))))
        };
        let a = text(0.0, crate::CharStyle { fill: red.clone(), stroke: Paint::None, stroke_width: 1.0, ..Default::default() });
        let dash = Some(Dash { pattern: vec![4.0, 2.0], ..Default::default() });
        let b = text(
            100.0,
            crate::CharStyle {
                fill: Paint::None,
                stroke: blue.clone(),
                stroke_width: 2.0,
                stroke_dash: dash.clone(),
                stroke_align: crate::StrokeAlign::Outside,
                ..Default::default()
            },
        );
        let style = |n: &Node| if let NodeKind::Text(t) = &n.kind { t.runs[0].style.clone() } else { panic!("a text step") };
        let early = style(&Lerp::new(&a, &b, (None, None)).at(0.25));
        assert_eq!((&early.fill, &early.stroke, early.stroke_width), (&red, &blue, 0.5));
        assert_eq!((&early.stroke_dash, early.stroke_align), (&dash, crate::StrokeAlign::Outside), "the front run's stroke style");
        let late = style(&Lerp::new(&a, &b, (None, None)).at(0.75));
        assert_eq!((&late.fill, &late.stroke, late.stroke_width), (&red, &blue, 1.5));
        let swapped = style(&Lerp::new(&b, &a, (None, None)).at(0.25));
        assert_eq!((&swapped.fill, &swapped.stroke), (&red, &Paint::None));
    }

    /// Point type that looks the same but for its size matches also when only one still has the
    /// language it was made with, in all or a part of it. Type in another language does not.
    #[test]
    fn point_type_matches_whoever_set_its_language() {
        let style = |language: &str, new_type| crate::CharStyle { language: Some(language.into()), new_type, ..Default::default() };
        let text = |language: &str, new_type| crate::TextObject::point(Point::ZERO, "Hi", style(language, new_type));
        let made = crate::text::NewTypeDefaults { language: Some("de"), char_align: None };
        let by_hand = text("de", Default::default());
        assert!(same_point_type(&text("de", made), &by_hand));
        assert!(!same_point_type(&text("fr", made), &by_hand));
        let mut part = by_hand.clone();
        part.runs = vec![crate::TextRun::new("H", style("de", made)), crate::TextRun::new("i", style("de", Default::default()))];
        assert!(same_point_type(&part, &by_hand));
        // Setting the language of all of it leaves two runs that are equal.
        let mut all = part.clone();
        all.runs[0].style.choose_language(Some("de".into()));
        assert_eq!(all.runs[0].style, all.runs[1].style);
        assert!(same_point_type(&all, &part) && same_point_type(&all, &by_hand));
    }

    /// Point type whose runs line up matches when the runs of one look the same and those of the
    /// other are of two sizes.
    #[test]
    fn point_type_of_two_equal_runs_matches_runs_of_two_sizes() {
        let text = |sizes: [f64; 2]| {
            let [h, i] = sizes.map(|size| crate::CharStyle { size, ..Default::default() });
            let mut text = crate::TextObject::point(Point::ZERO, "Hi", h.clone());
            text.runs = vec![crate::TextRun::new("H", h), crate::TextRun::new("i", i)];
            text
        };
        assert!(same_point_type(&text([12.0, 12.0]), &text([20.0, 40.0])));
        assert!(same_point_type(&text([20.0, 40.0]), &text([12.0, 12.0])));
    }

    /// The steps of type toward runs of two sizes are the same when a part of it still has the
    /// language it was made with and the rest was set to that language by hand.
    #[test]
    fn a_step_of_type_does_not_depend_on_who_set_its_language() {
        let made = crate::text::NewTypeDefaults { language: Some("de"), char_align: None };
        let run = |text: &str, size: f64, new_type| {
            crate::TextRun::new(text, crate::CharStyle { size, language: Some("de".into()), new_type, ..Default::default() })
        };
        let key = |runs: Vec<crate::TextRun>| {
            let mut text = crate::TextObject::point(Point::ZERO, "Hi", runs[0].style.clone());
            text.runs = runs;
            Node::new(NodeId(1), NodeKind::Text(Box::new(text)))
        };
        let whole = key(vec![run("Hi", 12.0, Default::default())]);
        let split = key(vec![run("H", 12.0, made), run("i", 12.0, Default::default())]);
        let sizes = key(vec![run("H", 20.0, Default::default()), run("i", 40.0, Default::default())]);
        let step = |from: &Node| {
            let step = Lerp::new(from, &sizes, (None, None)).at(0.25);
            if let NodeKind::Text(t) = &step.kind { t.without_new_type().runs } else { panic!("a text step") }
        };
        assert_eq!(step(&split), step(&whole));
        assert_eq!(step(&whole).iter().map(|r| (r.text.as_str(), r.style.size)).collect::<Vec<_>>(), [("Hi", 19.0)]);
    }

    /// On a separation plate that clears overprinting runs, a step takes the plate source of each
    /// fill and stroke from the key that supplies it, and a hidden stroke has none.
    #[test]
    fn text_steps_take_each_plate_source_from_the_key_that_supplies_the_paint() {
        let (red, blue) = (Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(0, 0, 255)));
        let text = |x: f64, style: crate::CharStyle| {
            Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(x, 50.0), "Hi", style))))
        };
        let empty = text(0.0, crate::CharStyle { fill: Paint::None, stroke: Paint::None, ..Default::default() });
        let cleared = text(
            100.0,
            crate::CharStyle {
                fill: Paint::None,
                fill_plate_source: Some(Box::new(red.clone())),
                stroke: Paint::None,
                stroke_plate_source: Some(Box::new(blue.clone())),
                ..Default::default()
            },
        );
        let sources = |a: &Node, b: &Node, t: f64| {
            let step = Lerp::new(a, b, (None, None)).at(t);
            let NodeKind::Text(text) = &step.kind else { panic!("a text step") };
            let style = &text.runs[0].style;
            (style.fill_plate_source.as_deref().cloned(), style.stroke_plate_source.as_deref().cloned())
        };
        for t in [0.25, 0.75] {
            assert_eq!(sources(&empty, &cleared, t), (Some(red.clone()), Some(blue.clone())), "the front key supplies both at {t}");
            assert_eq!(sources(&cleared, &empty, t), (Some(red.clone()), None), "the back key's stroke is hidden at {t}");
        }
    }

    /// A step that draws the front key's stroke against a back key with no stroke paint puts the
    /// front key's end arrowhead on the end of that key's last contour, even before halfway and
    /// when the back key has more contours.
    #[test]
    fn a_grown_stroke_keeps_its_end_arrowhead_on_its_keys_last_contour() {
        let a = Node::path(
            NodeId(1),
            PathData::new(lines(0.0, 10.0, &[0.0, 20.0, 40.0])),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let b = Node::path(NodeId(2), PathData::new(lines(100.0, 110.0, &[0.0, 20.0])), arrowed(None, Some(Arrowhead::Triangle)));
        let step = Lerp::new(&a, &b, (None, None)).at(0.25);
        assert_eq!(step.appearance.stroke().and_then(|s| s.end_arrow.as_ref()), Some(&Arrowhead::Triangle));
        let heads = arrowheads(&step);
        assert_eq!(heads.len(), 1, "{heads:?}");
        assert!((heads[0].1.y - 20.0).abs() < 1e-9, "the head is on the contour of b's last line: {heads:?}");
        // An arrowhead stored on a back key's row that no step draws does not change that.
        let mut unpainted = StrokeLayer::new(Paint::None, 1.0);
        unpainted.end_arrow = Some(Arrowhead::Triangle);
        let mut a = a;
        a.appearance = Appearance {
            items: vec![AppearanceItem::Stroke(unpainted), AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0))],
            ..Default::default()
        }
        .into();
        let mut b = b;
        let mut front = (*b.appearance).clone();
        front.items[0] = AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0));
        b.appearance = front.into();
        let heads = arrowheads(&Lerp::new(&a, &b, (None, None)).at(0.25));
        assert_eq!(heads.len(), 1, "{heads:?}");
        assert!((heads[0].1.y - 20.0).abs() < 1e-9, "the head is still on the contour of b's last line: {heads:?}");
    }

    /// A grown stroke without arrowheads leaves the back key's arrowhead on the back key's last
    /// contour before halfway, even when the front key has more contours.
    #[test]
    fn a_grown_stroke_without_arrowheads_keeps_the_back_keys_arrowhead_on_its_contour() {
        let key = |plain: Paint, end: Option<Arrowhead>| {
            let mut ap = arrowed(None, end);
            ap.items[0] = AppearanceItem::Stroke(StrokeLayer::new(plain, 1.0));
            ap
        };
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0])), key(Paint::None, Some(Arrowhead::Triangle)));
        let b = Node::path(NodeId(2), PathData::new(lines(100.0, 110.0, &[0.0, 20.0, 40.0])), key(Paint::solid(Color::BLACK), None));
        let step = Lerp::new(&a, &b, (None, None)).at(0.25);
        assert_eq!(step.appearance.items.len(), 2);
        assert!(!step.appearance.items[0].paint().is_none(), "the front key's plain stroke is drawn");
        let heads = arrowheads(&step);
        assert_eq!(heads.len(), 1, "{heads:?}");
        assert!((heads[0].1.y - 20.0).abs() < 1e-9, "the head is on the contour of a's last line: {heads:?}");
    }

    /// Before halfway, a back key's start arrowhead stays on the first contour while a stroke
    /// grown from the front key puts its end arrowhead on the front key's last contour.
    #[test]
    fn a_step_places_arrowheads_on_contours_from_both_keys() {
        let start = arrowed(Some(Arrowhead::Diamond), None).stroke().unwrap().clone();
        let end = arrowed(None, Some(Arrowhead::Triangle)).stroke().unwrap().clone();
        let empty = StrokeLayer::new(Paint::None, 2.0);
        let key = |id, x, ys: &[f64], first, second| {
            let appearance = Appearance { items: vec![AppearanceItem::Stroke(first), AppearanceItem::Stroke(second)], ..Default::default() };
            Node::path(NodeId(id), PathData::new(lines(x, x + 10.0, ys)), appearance)
        };
        let a = key(1, 0.0, &[0.0, 20.0, 40.0], start, empty);
        let b = key(2, 100.0, &[0.0, 20.0], StrokeLayer::new(Paint::solid(Color::BLACK), 2.0), end);
        let compound_key = |key: &Node, counts: &[usize]| {
            let mut node = compound(
                PathData::from_bezpath(&key.stroke_path().unwrap()),
                FillRule::NonZero,
                counts,
                counts.iter().sum(),
                &mut None,
                (false, false),
            );
            node.appearance = key.appearance.clone();
            node
        };
        let compound_a = compound_key(&a, &[2, 1]);
        let compound_b = compound_key(&b, &[1, 1]);
        for (a, b) in [(&a, &b), (&compound_a, &compound_b)] {
            let step = Lerp::new(a, b, (None, None)).at(0.25);
            let path = step.stroke_path().unwrap();
            let [AppearanceItem::Stroke(kept), AppearanceItem::Stroke(grown)] = step.appearance.items.as_slice() else {
                panic!("two step strokes");
            };
            let start_heads = crate::arrow::stroke_pieces(&path, kept).heads;
            let end_heads = crate::arrow::stroke_pieces(&path, grown).heads;
            assert_eq!(start_heads.len(), 1);
            assert_eq!(end_heads.len(), 1);
            assert_eq!(start_heads[0].kind, Arrowhead::Diamond);
            assert_eq!(end_heads[0].kind, Arrowhead::Triangle);
            assert!(start_heads[0].tip.y.abs() < 1e-9);
            assert!((end_heads[0].tip.y - 20.0).abs() < 1e-9);
        }
    }

    /// A step's arrowheads stay on the same contours on a separation plate that clears a stroke's
    /// paint as in the composite.
    #[test]
    fn arrowheads_keep_their_contours_on_a_plate_that_clears_a_stroke() {
        let black = Paint::solid(Color::BLACK);
        let end = arrowed(None, Some(Arrowhead::Triangle)).stroke().unwrap().clone();
        let key = |id, x, ys: &[f64], first: StrokeLayer, second: StrokeLayer| {
            let appearance = Appearance { items: vec![AppearanceItem::Stroke(first), AppearanceItem::Stroke(second)], ..Default::default() };
            Node::path(NodeId(id), PathData::new(lines(x, x + 10.0, ys)), appearance)
        };
        // The back key's lower stroke has an end arrowhead; the front key grows another one.
        let a = key(1, 0.0, &[0.0, 20.0, 40.0], end.clone(), StrokeLayer::new(Paint::None, 2.0));
        let b = key(2, 100.0, &[0.0, 20.0], StrokeLayer::new(black.clone(), 2.0), end);
        let grown_head = |a: &Node, b: &Node| {
            let step = Lerp::new(a, b, (None, None)).at(0.25);
            let path = step.stroke_path().unwrap();
            let AppearanceItem::Stroke(grown) = &step.appearance.items[1] else { panic!("a step stroke") };
            crate::arrow::stroke_pieces(&path, grown).heads[0].tip.y
        };
        let composite = grown_head(&a, &b);
        // On the plate the lower strokes print no ink; their paint is kept as the plate source.
        let clear = |n: &Node| {
            let mut n = n.clone();
            let mut ap = (*n.appearance).clone();
            if let AppearanceItem::Stroke(s) = &mut ap.items[0] {
                s.plate_source = Some(Box::new(std::mem::replace(&mut s.paint, Paint::None)));
            }
            n.appearance = ap.into();
            n
        };
        assert_eq!(grown_head(&clear(&a), &clear(&b)), composite);
    }

    #[test]
    fn a_blend_of_two_points_keeps_every_contour() {
        // An open lone anchor and a closed one at the same place, in both keys.
        let key = |x: f64, id: u64| {
            let p = Point::new(x, 0.0);
            let path = PathData::new(vec![SubPath::polyline(&[p], false), SubPath::polyline(&[p, p], true)]);
            Node::path(NodeId(id), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0))
        };
        let step = Lerp::new(&key(0.0, 1), &key(100.0, 2), (None, None)).at(0.5);
        let subpaths = &step.path_data().unwrap().subpaths;
        assert_eq!(subpaths.len(), 2, "{subpaths:?}");
        assert!(subpaths[1].closed, "the closed contour that draws the dot stays: {subpaths:?}");
    }

    /// A compound path whose members hold open lines from `x0` to `x1`, one at each y of `groups`.
    fn compound_lines(x0: f64, x1: f64, groups: &[&[f64]], ap: Appearance) -> Node {
        let children = groups.iter().map(|ys| Arc::new(Node::path(NodeId(0), PathData::new(lines(x0, x1, ys)), Appearance::default()))).collect();
        let mut n = Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::NonZero });
        n.appearance = ap.into();
        n
    }

    /// The y of each subpath's start, member by member.
    fn member_ys(n: &Node) -> Vec<Vec<f64>> {
        let NodeKind::Compound { children, .. } = &n.kind else { panic!("{:?}", n.kind) };
        children.iter().map(|c| c.path_data().unwrap().subpaths.iter().map(|sp| sp.anchors[0].p.y).collect()).collect()
    }

    #[test]
    fn a_turned_compound_key_keeps_each_arrowhead_and_member_on_its_contours() {
        let a = compound_lines(0.0, 10.0, &[&[0.0], &[20.0, 40.0]], arrowed(None, None));
        let b = compound_lines(110.0, 100.0, &[&[0.0], &[20.0, 40.0]], arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        let step = Lerp::new(&a, &b, (None, None)).at(1.0);
        assert_same_arrowheads(&arrowheads(&step), &arrowheads(&b));
        // Each member keeps its own lines, the turned stroke runs from the lowest line up.
        assert_eq!(member_ys(&step), vec![vec![40.0, 20.0], vec![0.0]]);
    }

    #[test]
    fn a_compound_step_keeps_its_members_when_the_turned_stroke_spans_part_of_one() {
        let a = compound_lines(0.0, 10.0, &[&[0.0], &[20.0, 40.0]], arrowed(None, None));
        let b = compound_lines(110.0, 100.0, &[&[0.0], &[20.0]], arrowed(None, Some(Arrowhead::Triangle)));
        // The shape is still A's (its members hold one line and two) while the stroke is already
        // B's turned one, whose start head is on the line at y = 20, inside A's second member.
        let step = Lerp::new(&a, &b, (None, None)).at_eased(0.25, 0.75);
        assert_eq!(member_ys(&step), vec![vec![20.0, 32.5], vec![0.0]]);
    }

    #[test]
    fn arrowhead_guard_allows_a_plain_step_between_compound_and_plain_keys() {
        let a = compound_lines(0.0, 10.0, &[&[0.0, 20.0], &[40.0]], arrowed(None, None));
        let b = Node::path(NodeId(2), PathData::new(lines(110.0, 100.0, &[0.0, 20.0])), arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        for swap in [false, true] {
            let step = if swap { Lerp::new(&b, &a, (None, None)).at_eased(0.5, 0.25) } else { Lerp::new(&a, &b, (None, None)).at_eased(0.5, 0.75) };
            let path = step.path_data().unwrap();
            let contour = &path.subpaths[0];
            assert!(contour.anchors[0].p.distance(contour.anchors.last().unwrap().p) > 5.0, "paired lines retain their length");
            let heads = arrowheads(&step);
            let diamond = heads.iter().find(|head| head.0 == Arrowhead::Diamond).unwrap();
            assert_eq!(diamond.1.y, 0.0, "the start head stays on its original contour");
        }
    }

    #[test]
    fn arrowhead_guard_applies_to_middle_and_unknown_anchor_picks() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0])), arrowed(None, None));
        let b = Node::path(
            NodeId(2),
            PathData::single(SubPath::polyline(&[Point::new(110.0, 0.0), Point::new(105.0, 0.0), Point::new(100.0, 0.0)], false)),
            arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)),
        );
        for pick in [1, usize::MAX] {
            let step = Lerp::new(&a, &b, (None, Some(pick))).at_eased(0.75, 0.75);
            let heads = arrowheads(&step);
            let diamond = heads.iter().find(|head| head.0 == Arrowhead::Diamond).unwrap();
            assert_eq!(diamond.1.y, 0.0, "a non-endpoint pick keeps the original start head off padding");
        }
    }

    #[test]
    fn automatic_turning_does_not_move_a_single_contours_start_head_to_padding() {
        let a = Node::path(NodeId(1), PathData::new(lines(0.0, 10.0, &[0.0, 20.0, 40.0])), arrowed(None, None));
        let b = Node::path(NodeId(2), PathData::new(lines(110.0, 100.0, &[0.0])), arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        let step = Lerp::new(&a, &b, (None, None)).at_eased(0.75, 0.75);
        let heads = arrowheads(&step);
        let diamond = heads.iter().find(|head| head.0 == Arrowhead::Diamond).unwrap();
        assert_eq!(diamond.1.y, 0.0, "the original start head stays on its original contour");
    }

    #[test]
    fn automatic_turning_keeps_a_grouped_start_head_off_an_added_member() {
        let a = compound_lines(0.0, 10.0, &[&[0.0, 20.0], &[40.0]], arrowed(None, None));
        let b = compound_lines(110.0, 100.0, &[&[0.0, 20.0]], arrowed(Some(Arrowhead::Diamond), Some(Arrowhead::Triangle)));
        let step = Lerp::new(&a, &b, (None, None)).at_eased(0.25, 0.75);
        let heads = arrowheads(&step);
        let diamond = heads.iter().find(|head| head.0 == Arrowhead::Diamond).unwrap();
        assert_eq!(diamond.1.y, 0.0, "the original start head stays in its original member");
        assert_eq!(step.children().unwrap().len(), 2, "the member grouping is preserved");
    }

    #[test]
    fn a_compound_step_puts_the_member_with_the_end_arrowhead_last() {
        let a = compound_lines(0.0, 10.0, &[&[0.0, 20.0], &[40.0]], arrowed(None, None));
        let b = compound_lines(100.0, 110.0, &[&[0.0], &[20.0]], arrowed(None, Some(Arrowhead::Triangle)));
        // A's first member holds both of B's lines, so it goes last, after the line added for A's
        // third one, and the end head stays on the line at y = 20.
        let step = Lerp::new(&a, &b, (None, None)).at_eased(0.25, 0.75);
        assert_eq!(member_ys(&step), vec![vec![32.5], vec![0.0, 20.0]]);
    }

    /// A square blended to a straight line: every step keeps its closing segment, whichever key
    /// the line is, and the line drawn either way gives the same steps.
    #[test]
    fn closed_shape_blended_to_a_line_stays_closed_either_way() {
        let square = shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
        let line = |y0: f64, y1: f64| PathData::single(SubPath::polyline(&[Point::new(350.0, y0), Point::new(350.0, y1)], false));
        let down = PathPair::new(&square, &line(100.0, 200.0), (None, None));
        // The steps nearer the line were open, one segment short.
        for t in [0.25, 0.5, 0.75] {
            let sp = &down.at(t).subpaths[0];
            assert!(sp.closed && sp.segment_count() == 4, "the step at {t} is closed with 4 segments: {sp:?}");
        }
        // Key order does not matter.
        let up_first = PathPair::new(&line(100.0, 200.0), &square, (None, None)).at(0.25);
        assert!(up_first.subpaths[0].closed, "the step nearer a line given as the first key is closed");
        // The line drawn upwards gives the same middle step (it twisted).
        let sorted = |p: PathData| {
            let mut v: Vec<(i64, i64)> = p.subpaths[0].anchors.iter().map(|a| ((a.p.x * 1e6).round() as i64, (a.p.y * 1e6).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        let up = PathPair::new(&square, &line(200.0, 100.0), (None, None));
        assert_eq!(sorted(down.at(0.5)), sorted(up.at(0.5)), "the line's direction does not change the steps");
    }

    /// A line's pen pressure, blended to a square, runs out along the line and back, so the steps
    /// beside the line match its pressure at each end, whichever way the line was drawn.
    #[test]
    fn a_line_blended_to_a_square_keeps_its_pressure_at_its_ends() {
        let keyed = |path: PathData, pressure: Option<PressureProfile>| {
            let mut ap = Appearance::default();
            ap.set_stroke(Paint::solid(Color::BLACK));
            if let Some(s) = ap.stroke_mut() {
                s.pressure = pressure;
            }
            Node::path(NodeId(1), path, ap)
        };
        let square = keyed(shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), None);
        let line = |y0: f64, y1: f64| {
            let path = PathData::single(SubPath::polyline(&[Point::new(350.0, y0), Point::new(350.0, y1)], false));
            keyed(path, Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] }))
        };
        for (y0, y1) in [(100.0, 200.0), (200.0, 100.0)] {
            let step = Lerp::new(&square, &line(y0, y1), (None, None)).at(1.0);
            let path = step.path_data().cloned().unwrap_or_else(|| panic!("a path"));
            let sp = &path.subpaths[0];
            let s = step.appearance.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
            let pressure = |f: f64| s.pressure.as_ref().map_or(PressureProfile::MID, |p| p.at(f));
            // The step's start and its point half way along are the line's two ends.
            let (start, half) = (sp.anchors[0].p, sp.anchors[sp.anchors.len() / 2].p);
            assert!((start.y - half.y).abs() > 99.0, "the step runs along the line and back: {sp:?}");
            let want = |p: Point| if (p.y - y1).abs() < 1e-6 { 1.0 } else { 0.0 };
            assert!((pressure(0.0) - want(start)).abs() < 1e-6, "pressure at the start {start:?}: {:?}", s.pressure);
            assert!((pressure(0.5) - want(half)).abs() < 1e-6, "pressure half way at {half:?}: {:?}", s.pressure);
        }
        // A width profile with one sample is wide on one side all along the line: its sides swap
        // where the step turns back, with no blend between them.
        let mut wide = line(100.0, 200.0);
        if let Some(s) = wide.appearance.stroke_mut() {
            s.profile = Some(WidthProfile { points: vec![(0.5, 2.0, 0.0)] });
        }
        let s = Lerp::new(&square, &wide, (None, None)).at(1.0).appearance.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
        let side = |f: f64| s.profile.as_ref().map(|p| p.at(f));
        assert_eq!(
            (side(0.1), side(0.4), side(0.6), side(0.9)),
            (Some((2.0, 0.0)), Some((2.0, 0.0)), Some((0.0, 2.0)), Some((0.0, 2.0))),
            "{:?}",
            s.profile
        );
    }

    /// A path key with a black stroke changed by `edit`.
    fn stroked_key(points: &[(f64, f64)], closed: bool, edit: impl FnOnce(&mut StrokeLayer)) -> Node {
        let mut ap = Appearance::default();
        ap.set_stroke(Paint::solid(Color::BLACK));
        if let Some(s) = ap.stroke_mut() {
            edit(s);
        }
        let points: Vec<Point> = points.iter().copied().map(Point::from).collect();
        Node::path(NodeId(1), PathData::single(SubPath::polyline(&points, closed)), ap)
    }

    /// The anchor of a step's only contour that is farthest along `by`, and how far along it is.
    fn farthest_anchor(step: &Node, by: impl Fn(Point) -> f64) -> (usize, f64) {
        let sp = &step.path_data().unwrap().subpaths[0];
        let i = (0..sp.anchors.len()).max_by(|&i, &j| by(sp.anchors[i].p).total_cmp(&by(sp.anchors[j].p))).unwrap();
        (i, arc_fraction(sp, i))
    }

    /// A line's width profile and pen pressure, blended to a closed path whose sides have other
    /// lengths, stay at the corners the line's ends open into, whichever key the line is.
    #[test]
    fn a_folded_lines_widths_and_pressure_follow_its_ends() {
        let line = stroked_key(&[(0.0, 0.0), (0.0, 100.0)], false, |s| {
            s.profile = Some(WidthProfile { points: vec![(0.0, 2.0, 2.0), (0.5, 1.0, 1.0), (1.0, 5.0, 5.0)] });
            s.pressure = Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] });
        });
        let triangle = stroked_key(&[(200.0, 0.0), (500.0, 60.0), (200.0, 100.0)], true, |_| {});
        for (a, b, t) in [(&line, &triangle, 0.25), (&triangle, &line, 0.75)] {
            let step = Lerp::new(a, b, (None, None)).at(t);
            let (_, bottom) = farthest_anchor(&step, |p| p.y);
            assert!((bottom - 0.5).abs() > 0.05, "the far end is not half way along the step: {bottom}");
            let s = step.appearance.stroke().unwrap();
            assert!((s.profile.as_ref().unwrap().at(bottom).0 - 4.0).abs() < 1e-6, "{:?}", s.profile);
            assert!((s.pressure.as_ref().unwrap().at(bottom) - 0.875).abs() < 1e-3, "{:?}", s.pressure);
            let (_, top) = farthest_anchor(&step, |p| -p.y);
            assert!((s.profile.as_ref().unwrap().at(top).0 - 1.75).abs() < 1e-6, "{:?}", s.profile);
        }
    }

    /// A closed key's two-sample pen ramps keep their corner readings as the blend reaches it.
    #[test]
    fn a_closed_keys_pen_ramps_keep_their_corner_readings() {
        // The short line keeps the near-endpoint step's arc fractions close to the triangle's.
        let line = stroked_key(&[(0.0, 0.0), (0.0, 0.04)], false, |s| {
            s.pressure = Some(PressureProfile { points: vec![(0.0, 0.5), (1.0, 0.5)] });
            s.bearing = Some(AngleProfile { points: vec![(0.0, 0.0), (1.0, 0.0)] });
        });
        // The third corner is two thirds of the way around the triangle and pairs with the fold at 0.5.
        let triangle = stroked_key(&[(0.0, 0.0), (3.0, 0.0), (0.0, 4.0)], true, |s| {
            s.pressure = Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] });
            s.bearing = Some(AngleProfile { points: vec![(0.0, 0.0), (1.0, 360.0)] });
        });
        let corners = |n: &Node| anchor_fractions(&n.path_data().unwrap().subpaths[0]).unwrap();
        let key_corners = corners(&triangle);
        for (a, b, line_first) in [(&line, &triangle, true), (&triangle, &line, false)] {
            let blend = Lerp::new(a, b, (Some(0), Some(0)));
            for closed_weight in [1.0, 0.999] {
                let t = if line_first { closed_weight } else { 1.0 - closed_weight };
                let step = blend.at(t);
                let stroke = step.appearance.stroke().unwrap();
                let pressure = stroke.pressure.as_ref().unwrap();
                let bearing = stroke.bearing.as_ref().unwrap();
                let step_corners = corners(&step);
                assert_eq!(step_corners.len(), key_corners.len());
                for (&key_at, at) in key_corners.iter().zip(step_corners) {
                    let want_pressure = 0.5 + closed_weight * (key_at - 0.5);
                    let want_bearing = closed_weight * 360.0 * key_at;
                    assert!((pressure.at(at) - want_pressure).abs() < 1e-4, "pressure at {at}, t={t}: {pressure:?}");
                    assert!((bearing.unwrapped_at(at) - want_bearing).abs() < 0.02, "bearing at {at}, t={t}: {bearing:?}");
                }
            }
        }
    }

    /// A square's copied rotation recording keeps all four turns at the step's corners.
    #[test]
    fn a_copied_rotation_recording_keeps_its_whole_turns() {
        let line = stroked_key(&[(0.0, 0.0), (1.0, 1.0), (4.0, 4.0)], false, |s| s.paint = Paint::None);
        let square = stroked_key(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)], true, |s| {
            s.rotation = AngleProfile::from_samples((0..=16).map(|i| (f64::from(i) / 16.0, f64::from(i) * 90.0)));
        });
        let key_rotation = square.appearance.stroke().unwrap().rotation.as_ref().unwrap();
        let key_corners = anchor_fractions(&square.path_data().unwrap().subpaths[0]).unwrap();
        let step = Lerp::new(&line, &square, (Some(0), Some(0))).at(0.5);
        let rotation = step.appearance.stroke().unwrap().rotation.as_ref().unwrap();
        let step_corners = anchor_fractions(&step.path_data().unwrap().subpaths[0]).unwrap();
        assert_eq!(step_corners.len(), key_corners.len());
        for (key_at, at) in key_corners.into_iter().zip(step_corners) {
            let want = key_rotation.unwrapped_at(key_at);
            assert!((rotation.unwrapped_at(at) - want).abs() < 1.1, "rotation at {at}, expected {want}: {rotation:?}");
        }
    }

    /// Two tapers blend the widths from the matching corners of both keys, including at the closed key.
    #[test]
    fn folded_tapers_keep_the_closed_keys_corner_widths() {
        let line = stroked_key(&[(0.0, 0.0), (0.0, 0.04)], false, |s| s.profile = Some(WidthProfile::taper_end()));
        let triangle = stroked_key(&[(0.0, 0.0), (3.0, 0.0), (0.0, 4.0)], true, |s| s.profile = Some(WidthProfile::taper_start()));
        check_fold_corner_widths(&line, &triangle, [1.0, 0.5, 0.0, 1.0]);
    }

    /// The width readings added at a line's anchors do not change its own curve between them.
    #[test]
    fn a_folded_line_reads_its_source_width_between_anchors() {
        let line = stroked_key(&[(0.0, 0.0), (25.0, 0.0), (100.0, 0.0)], false, |s| {
            s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 3.0, 3.0), (1.0, 1.0, 1.0)] });
        });
        let square = stroked_key(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true, |_| {});
        let step = Lerp::new(&line, &square, (Some(0), Some(0))).at(0.0);
        let profile = step.appearance.stroke().unwrap().profile.as_ref().unwrap();
        // An eighth of the line is a sixteenth of the out-and-back contour.
        let (left, right) = profile.at(1.0 / 16.0);
        assert!((left - 1.59375).abs() < 1e-6 && (right - 1.59375).abs() < 1e-6, "{left}, {right}");
    }

    /// A regular polygon key of `count` corners that starts at its top. Its width profile has the
    /// `widths` at the corners with those numbers (`count` is the end of the path), and two points
    /// where a corner is listed twice.
    fn polygon_key(count: u32, widths: &[(usize, f64)]) -> Node {
        let corners = (0..count).map(|i| f64::from(i) * 2.0 * PI / f64::from(count));
        let corners: Vec<(f64, f64)> = corners.map(|a| (300.0 + 50.0 * a.sin(), 50.0 - 50.0 * a.cos())).collect();
        let mut key = stroked_key(&corners, true, |_| {});
        let at = anchor_fractions(&key.path_data().unwrap().subpaths[0]).unwrap();
        key.appearance.stroke_mut().unwrap().profile = Some(WidthProfile { points: widths.iter().map(|&(i, w)| (at[i], w, w)).collect() });
        key
    }

    /// Two keys whose width points land in the same places, once each has readings at its anchors,
    /// are still read between them on their own curves.
    #[test]
    fn folded_keys_with_width_points_in_the_same_places_read_their_source_curves() {
        // Out and back, the line has anchors at 0, 1/8, 1/4, 1/2, 3/4 and 7/8, and width points at
        // 1/4 and 3/4 and on both sides of its far end at 1/2, as the hexagon has at its corners.
        let line = stroked_key(&[(0.0, 0.0), (0.0, 25.0), (0.0, 50.0), (0.0, 100.0)], false, |s| {
            s.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)] });
        });
        let hexagon = polygon_key(6, &[(0, 0.0), (2, 1.0), (3, 0.0), (3, 0.0), (4, 1.0), (6, 0.0)]);
        for (a, b, line_first) in [(&line, &hexagon, true), (&hexagon, &line, false)] {
            let blend = Lerp::new(a, b, (Some(0), Some(0)));
            let [x, y] = [&blend.a, &blend.b].map(|n| n.appearance.stroke().unwrap().profile.as_ref().unwrap());
            assert!(same_profile_positions(x, y), "{x:?}, {y:?}");
            // Half way to the second anchor of either key is a quarter of the way to its widest point.
            for (closed_weight, at) in [(0.0, 1.0 / 16.0), (1.0, 1.0 / 12.0)] {
                let step = blend.at(if line_first { closed_weight } else { 1.0 - closed_weight });
                let profile = step.appearance.stroke().unwrap().profile.as_ref().unwrap();
                let (left, right) = profile.at(at);
                assert!((left - 0.296875).abs() < 1e-6 && (right - 0.296875).abs() < 1e-6, "{closed_weight}: {left}, {right}, {profile:?}");
            }
        }
    }

    /// A uniform line still blends the closed profile's reading at a corner between its knots.
    #[test]
    fn a_uniform_line_keeps_the_closed_keys_corner_widths() {
        let line = stroked_key(&[(0.0, 0.0), (0.0, 0.04)], false, |_| {});
        let triangle = stroked_key(&[(0.0, 0.0), (3.0, 0.0), (0.0, 4.0)], true, |s| {
            s.profile = Some(WidthProfile { points: vec![(0.0, 0.0, 0.0), (2.0 / 3.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        });
        check_fold_corner_widths(&line, &triangle, [1.0; 4]);
    }

    /// Check every triangle corner and both sides of its seam, with the keys in either order.
    fn check_fold_corner_widths(line: &Node, triangle: &Node, open_widths: [f64; 4]) {
        let corners = |n: &Node| anchor_fractions(&n.path_data().unwrap().subpaths[0]).unwrap();
        let key_corners = corners(triangle);
        let closed = triangle.appearance.stroke().unwrap().profile.as_ref().unwrap();
        for (a, b, line_first) in [(line, triangle, true), (triangle, line, false)] {
            let blend = Lerp::new(a, b, (Some(0), Some(0)));
            for closed_weight in [1.0, 0.999] {
                let t = if line_first { closed_weight } else { 1.0 - closed_weight };
                let step = blend.at(t);
                let stroke = step.appearance.stroke().unwrap();
                let profile = stroke.profile.as_ref().unwrap();
                let step_corners = corners(&step);
                assert_eq!(step_corners.len(), open_widths.len());
                assert_eq!(stroke.profile_start, 0.0);
                for ((&key_at, at), open_width) in key_corners.iter().zip(step_corners).zip(open_widths) {
                    let want = lerp_f64(open_width, closed.at(key_at).0, closed_weight);
                    let (left, right) = profile.at(at);
                    assert!((left - want).abs() < 1e-6 && (right - want).abs() < 1e-6, "width at {at}, t={t}: {left}, {right}, expected {want}");
                }
            }
        }
    }

    /// A closed key's wide corner keeps its width in the steps toward a line, also where its
    /// profile starts away from the path's start.
    #[test]
    fn a_closed_keys_widths_follow_its_corners_toward_a_line() {
        let line = stroked_key(&[(0.0, 0.0), (0.0, 100.0)], false, |_| {});
        for start in [0.0, 0.1] {
            let mut triangle = stroked_key(&[(200.0, 0.0), (500.0, 60.0), (200.0, 100.0)], true, |_| {});
            let (_, corner) = farthest_anchor(&triangle, |p| p.x);
            let stroke = triangle.appearance.stroke_mut().unwrap();
            stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (corner - start, 5.0, 5.0), (1.0, 1.0, 1.0)] });
            stroke.profile_start = start;
            for (a, b, t) in [(&line, &triangle, 0.75), (&triangle, &line, 0.25)] {
                let step = Lerp::new(a, b, (None, None)).at(t);
                let (_, at) = farthest_anchor(&step, |p| p.x);
                let s = step.appearance.stroke().unwrap();
                let width = s.profile.as_ref().unwrap().at(s.profile_t(at, true)).0;
                assert!((width - 4.0).abs() < 1e-6, "started at {start}: {width}, {:?}", s.profile);
            }
            // Against a line without a stroke color, every step has the closed key's own profile.
            let bare = stroked_key(&[(0.0, 0.0), (0.0, 100.0)], false, |s| s.paint = Paint::None);
            let step = Lerp::new(&bare, &triangle, (None, None)).at(0.5);
            let (_, at) = farthest_anchor(&step, |p| p.x);
            let s = step.appearance.stroke().unwrap();
            let width = s.profile.as_ref().unwrap().at(s.profile_t(at, true)).0;
            assert!((width - 5.0).abs() < 1e-6, "started at {start}: {width}, {:?}", s.profile);
        }
    }

    /// A copied taper keeps the closed key's width at each corner, including with a shifted start.
    #[test]
    fn a_copied_width_profile_keeps_its_corner_widths() {
        let line = stroked_key(&[(0.0, 0.0), (0.0, 4.0), (0.0, 12.0)], false, |s| s.paint = Paint::None);
        let diamond = [(0.0, 0.0), (-3.0, 4.0), (0.0, 4.0 + 7_f64.sqrt()), (3.0, 4.0)];
        let widths = [(0.0, [0.0, 5.0 / 18.0, 0.5, 13.0 / 18.0, 1.0]), (0.25, [0.75, 1.0 / 36.0, 0.25, 17.0 / 36.0, 0.75])];
        for (start, widths) in widths {
            let closed = stroked_key(&diamond, true, |s| {
                s.profile = Some(WidthProfile::taper_start());
                s.profile_start = start;
            });
            let step = Lerp::new(&line, &closed, (Some(0), Some(0))).at(0.5);
            let stroke = step.appearance.stroke().unwrap();
            let profile = stroke.profile.as_ref().unwrap();
            let corners = anchor_fractions(&step.path_data().unwrap().subpaths[0]).unwrap();
            assert_eq!(stroke.profile_start, 0.0);
            assert_eq!(corners.len(), widths.len());
            for (at, want) in corners.into_iter().zip(widths) {
                let (left, right) = profile.at(at);
                assert!((left - want).abs() < 1e-9 && (right - want).abs() < 1e-9, "{at}: {left}, {right}, expected {want}");
            }
        }
    }

    /// A copied pressure recording keeps both readings at an abrupt rise at the endpoint.
    #[test]
    fn a_copied_pressure_recording_keeps_its_end_step() {
        let line = stroked_key(&[(0.0, 0.0), (0.0, 8.0)], false, |s| s.paint = Paint::None);
        let triangle = stroked_key(&[(0.0, 0.0), (0.0, 4.0), (3.0, 0.0)], true, |s| {
            s.pressure = Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)] });
        });
        let step = Lerp::new(&line, &triangle, (Some(0), Some(0))).at(0.5);
        let pressure = step.appearance.stroke().unwrap().pressure.as_ref().unwrap();
        assert_eq!(pressure.points, vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]);
        assert_eq!(pressure.at(0.999), 0.0);
        assert_eq!(pressure.at(1.0), 1.0);
    }

    /// Width profiles gain a corner knot at the budget boundary and keep their own knots above it.
    #[test]
    fn width_anchor_readings_respect_the_profile_budget() {
        let at = 0.375;
        let anchors = [0.0, at, 1.0];
        for count in [MAX_BLEND_PROFILE_POINTS - 1, MAX_BLEND_PROFILE_POINTS] {
            let profile = zigzag_profile(count);
            let want = profile.at(at);
            let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
            s.profile = Some(profile);
            prepare_fold_width(&mut s, (&anchors, &anchors), true);
            let points = s.profile.unwrap().points;
            assert_eq!(points.len(), MAX_BLEND_PROFILE_POINTS);
            assert_eq!(points.iter().find(|p| p.0 == at).copied(), (count < MAX_BLEND_PROFILE_POINTS).then_some((at, want.0, want.1)));
        }
    }

    /// A step next to a closed key keeps the width points on every side of it, also where the line
    /// it blends from has two anchors in one place.
    #[test]
    fn a_line_with_coincident_anchors_keeps_the_closed_keys_width_points() {
        let line = stroked_key(&[(0.0, 0.0), (0.0, 50.0), (0.0, 50.0), (0.0, 100.0)], false, |_| {});
        let hexagon: Vec<(f64, f64)> = (0..6).map(|i| f64::from(i) * PI / 3.0).map(|a| (300.0 + 50.0 * a.sin(), 50.0 - 50.0 * a.cos())).collect();
        let hexagon = stroked_key(&hexagon, true, |s| {
            let points = (0..=12).map(|i| (f64::from(i) / 12.0, if i % 2 == 0 { 1.0 } else { 5.0 }));
            s.profile = Some(WidthProfile { points: points.map(|(t, w)| (t, w, w)).collect() });
        });
        let step = Lerp::new(&line, &hexagon, (None, None)).at(0.999);
        let s = step.appearance.stroke().unwrap();
        let widths: Vec<f64> = (0..6).map(|side| s.profile.as_ref().unwrap().at(s.profile_t((f64::from(side) + 0.5) / 6.0, true)).0).collect();
        assert!(widths.iter().all(|w| *w > 4.5), "{widths:?}");
    }

    /// A pen sample on a side of the closed key that opens out of a very short piece of the line
    /// stays where it is by length with either key first.
    #[test]
    fn a_short_folded_side_keeps_pen_samples_by_length() {
        let line = stroked_key(&[(0.0, 0.0), (0.0103, 0.0), (100.0, 0.0)], false, |_| {});
        let rectangle = stroked_key(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], true, |s| {
            s.pressure = Some(PressureProfile { points: vec![(0.0, 0.0), (0.125, 1.0), (1.0, 0.0)] });
        });
        for (a, b) in [(&line, &rectangle), (&rectangle, &line)] {
            let step = Lerp::new(a, b, (Some(0), Some(0))).at(0.5);
            let pressure = step.appearance.stroke().unwrap().pressure.as_ref().unwrap();
            assert!(pressure.points.iter().any(|&(at, value)| (at.min(1.0 - at) - 0.125).abs() < 1e-9 && value > 0.74), "{pressure:?}");
        }
    }

    /// Anchor readings fit at the budget boundary, and a larger recording keeps its own samples.
    #[test]
    fn pen_anchor_readings_respect_the_recording_budget() {
        let anchors = [0.0, 0.5, 1.0];
        let mut points = vec![(0.0, 0.0); MAX_PEN_SAMPLES_WITH_ANCHORS - 1];
        let sampled = pen_samples_at_anchors(&points, &anchors, |at| at).unwrap();
        assert_eq!(sampled.last(), Some(&(0.5, 0.5)));

        points.push((1.0, 1.0));
        assert!(pen_samples_at_anchors(&points, &anchors, |at| at).is_none());
    }

    /// A copied rotation on a contour with many anchors is simplified and still turns as far.
    #[test]
    fn a_dense_closed_keys_copied_rotation_keeps_its_turns_within_the_sample_budget() {
        let segments = PressureProfile::MAX_POINTS / 2 + 1;
        let line_points: Vec<_> = (0..=segments).map(|i| (i as f64, 0.0)).collect();
        let line = stroked_key(&line_points, false, |s| s.paint = Paint::None);
        let mut contour = line_points;
        // The return leg has two long sides, so the turn at the line's end changes fraction.
        contour.extend((1..segments).rev().map(|i| (i as f64, 128.0)));
        let degrees = 4.0 * 360.0;
        let closed = stroked_key(&contour, true, |s| {
            s.rotation = Some(AngleProfile { points: vec![(0.0, 0.0), (1.0, degrees)] });
        });
        let step = Lerp::new(&line, &closed, (Some(0), Some(0))).at(0.5);
        let rotation = step.appearance.stroke().unwrap().rotation.as_ref().unwrap();
        assert!(rotation.points.len() <= PressureProfile::MAX_POINTS);
        assert_eq!(rotation.unwrapped_at(1.0) - rotation.unwrapped_at(0.0), degrees);
        let key_turn = arc_fraction(&closed.path_data().unwrap().subpaths[0], segments);
        let step_turn = arc_fraction(&step.path_data().unwrap().subpaths[0], segments);
        assert!((rotation.unwrapped_at(step_turn) - degrees * key_turn).abs() < 1.2, "{rotation:?}");
    }

    /// Every step between a brushed stroke that follows its width profile and one without a profile
    /// follows the profile it is given; beside a profile the brush leaves unused, or a stroke with pen
    /// samples, each step does as the nearer key.
    #[test]
    fn a_brushs_width_profile_fades_over_the_steps() {
        let mut wide = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        wide.brush = Some("3 pt. Round".into());
        let even = wide.clone();
        wide.set_width_profile(Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 3.0, 3.0), (1.0, 1.0, 1.0)] }));
        let unused = StrokeLayer { brush_uses_width_profile: false, ..wide.clone() };
        let pressed = StrokeLayer { pressure: Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] }), ..even.clone() };
        let step = |x: &StrokeLayer, y: &StrokeLayer, t: f64| {
            let mut o = if t < 0.5 { x } else { y }.clone();
            lerp_stroke(&mut o, x, y, t, (StrokeClosure::Open, StrokeClosure::Open), (None, None), None);
            o
        };
        for (t, widest) in [(0.25, 2.5), (0.75, 1.5)] {
            let o = step(&wide, &even, t);
            assert!(o.brush_uses_width_profile, "the step at {t}");
            assert!((o.profile.as_ref().unwrap().at(0.5).0 - widest).abs() < 1e-9, "{:?}", o.profile);
            for (what, other) in [("an unused profile", &unused), ("pen samples", &pressed)] {
                assert_eq!(step(&wide, other, t).brush_uses_width_profile, t < 0.5, "beside {what} at {t}");
            }
        }
    }

    /// A sample on a straight recording in the folded contour can be needed in the step.
    #[test]
    fn pen_samples_are_simplified_in_step_coordinates() {
        let mut key = StrokeLayer::new(Paint::solid(Color::BLACK), 10.0);
        let pressure = PressureProfile { points: vec![(0.0, 0.0), (0.25, 0.25), (1.0, 1.0)] };
        let angle = AngleProfile { points: vec![(0.0, 0.0), (0.25, 20.0), (1.0, 80.0)] };
        key.pressure = Some(pressure.clone());
        key.tilt = Some(pressure.clone());
        key.wheel = Some(pressure);
        key.bearing = Some(angle.clone());
        key.rotation = Some(angle);
        let mut step = key.clone();
        let from = [0.0, 0.25, 1.0];
        let to = [0.0, 0.75, 1.0];
        let fractions = Some((from.as_slice(), to.as_slice()));
        lerp_stroke(&mut step, &key, &key, 0.5, (StrokeClosure::Open, StrokeClosure::Closed), (None, fractions), None);
        for profile in [step.pressure, step.tilt, step.wheel] {
            let profile = profile.unwrap();
            assert!((profile.at(0.75) - 0.25).abs() < 0.01, "{profile:?}");
        }
        for profile in [step.bearing, step.rotation] {
            let profile = profile.unwrap();
            assert!((profile.at(0.75) - 20.0).abs() < 1.0, "{profile:?}");
        }
    }

    /// Distinct interior samples stay distinct near both sides of the seam, across changed and
    /// unchanged segments, and samples sharing the seam stay in place.
    #[test]
    fn moved_samples_keep_their_order_beside_the_seam() {
        for mirror in [false, true] {
            let p = |p: f64| if mirror { 1.0 - p } else { p };
            let ordered = |mut points: [f64; 5]| {
                points = points.map(p);
                if mirror {
                    points.reverse();
                }
                points
            };
            let from = ordered([0.0, 1.25e-6, 1.5e-6, 1.75e-6, 1.0]);
            let to = ordered([0.0, 0.125e-6, 1.5e-6, 1.75e-6, 1.0]);
            let samples = ordered([0.0, 0.5e-6, 1.125e-6, 1.625e-6, 1.7e-6]);
            let moved = samples.map(|f| moved_fraction(f, &from, &to));
            assert!(moved.is_sorted_by(|a, b| a < b), "{moved:?}");
            for (f, m) in samples.into_iter().zip(moved) {
                if off_seam_places(f) {
                    assert!(off_seam_places(m), "{moved:?}");
                } else {
                    assert_eq!(f, m);
                }
            }
        }
    }

    /// An open key's width point near the seam reaches the corresponding step anchor.
    #[test]
    fn an_open_keys_width_point_near_the_seam_follows_its_anchor() {
        let folded = [0.0, 1.5e-6, 0.5, 1.0];
        let step = [0.0, 0.25, 0.5, 1.0];
        let mut key = stroked_key(&[(0.0, 0.0), (1.0, 0.0)], false, |s| {
            s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (folded[1], 2.0, 2.0), (1.0, 1.0, 1.0)] });
        });

        prepare_fold_samples(&mut key.appearance, &folded, &folded, false);
        let stroke = key.appearance.stroke_mut().unwrap();
        move_width_samples(stroke, |p| moved_fraction(p, &folded, &step));

        let profile = stroke.profile.as_ref().unwrap();
        assert!((profile.points[1].0 - step[1]).abs() < 1e-12, "{profile:?}");
    }

    /// Width positions round-trip through the folded fractions beside either side of the seam.
    #[test]
    fn moved_width_positions_round_trip_near_the_seam() {
        let closed = [0.0, 0.5, 1.0];
        for folded in [[0.0, 0.000125, 1.0], [0.0, 1.0 - 0.000125, 1.0]] {
            for p in [0.002, 0.998, 0.25] {
                let moved = prepare_fraction(p, &closed, &folded);
                let returned = moved_fraction(moved, &folded, &closed);
                assert!((returned - p).abs() < 1e-9, "{p} moved to {moved} and returned to {returned}");
            }
        }
    }

    /// A sample at the folded end of a line with a repeated last anchor moves to the middle
    /// of the coincident anchors, between the samples on either side of the run.
    #[test]
    fn a_sample_at_a_repeated_fold_end_moves_to_the_middle_anchor() {
        let from = [0.0, 0.5, 0.5, 0.5, 1.0];
        let to = [0.0, 0.2, 0.4, 0.7, 1.0];
        let [before, end, after] = [0.49, 0.5, 0.51].map(|p| moved_fraction(p, &from, &to));
        assert_eq!(end, to[2]);
        assert!(before < to[1] && to[3] < after);
    }

    /// Samples between nearby anchors stay in order, including when the upper anchor is repeated.
    #[test]
    fn moved_samples_stay_in_order_between_nearby_anchors() {
        let lower = 0.25;
        let upper = lower + 1.5e-9;
        let gap = upper - lower;
        let repeated = [0.0, lower, upper, upper, upper, 1.0];
        let spread = [0.0, 0.2, 0.6, 0.7, 0.8, 1.0];
        let maps: [FractionMap<'_>; 2] = [(&[0.0, lower, upper, 1.0], &[0.0, 0.2, 0.6, 1.0]), (&repeated, &spread)];
        for (from, to) in maps {
            let [early, halfway] = [lower + gap / 6.0, lower + gap / 2.0].map(|p| moved_fraction(p, from, to));
            assert!(0.2 < early && early < halfway && halfway < 0.6, "{early}, {halfway}");
        }
        assert_eq!(moved_fraction(upper - gap / 6.0, &repeated, &spread), spread[3]);
    }

    /// Moving a width profile's points between a contour's anchors keeps a smooth seam smooth.
    #[test]
    fn a_moved_width_profile_keeps_its_smooth_seam() {
        let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), 10.0);
        let mut points = vec![(0.0, 1.0, 1.0), (0.2, 3.0, 2.0), (0.5, 1.0, 4.0), (0.7, 2.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        s.profile = Some(WidthProfile { points });
        move_width_samples(&mut s, |p| prepare_fraction(p, &[0.0, 0.5, 1.0], &[0.0, 0.25, 1.0]));
        let p = s.profile.unwrap();
        assert!((p.points[1].0 - 0.1).abs() < 1e-12 && (p.points[3].0 - 0.55).abs() < 1e-12, "{p:?}");
        assert!(p.smooth_seam(), "{p:?}");
    }

    /// Anchors in one place share the corner between the segments on either side of them, across a
    /// closed path's start too, and an open path has no corner at its ends.
    #[test]
    fn anchors_in_one_place_share_a_miter() {
        let square = [(0.0, 0.0), (10.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)].map(Point::from);
        let right = |r: &Option<f64>| r.is_some_and(|r| (r - 2_f64.sqrt()).abs() < 1e-9);
        let closed = SubPath::polyline(&square, true);
        let ratios = miter_ratios(&closed);
        assert_eq!(ratios.len(), closed.anchors.len());
        assert!(ratios.iter().all(right));
        let open = miter_ratios(&SubPath::polyline(&square, false));
        assert!(open[1..5].iter().all(right) && open[0].is_none() && open[5].is_none(), "{open:?}");
    }

    /// Only anchors connected to a fold end by zero-length segments share its corner, including
    /// across the contour's seam. Another visit to the same position makes its own corner.
    #[test]
    fn fold_ends_share_corners_only_with_connected_anchors() {
        let points = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 0.0)];
        let contour = SubPath::polyline(&points.map(Point::from), true);
        let ends = FoldEnds { side: Side::A, anchors: [0, 2], closed_miters: [None; 2] };
        let ratios = miter_ratios(&contour);
        assert_eq!(ratios[0], ratios[3]);
        assert_eq!(ends.corners(&contour), vec![Some(0), None, Some(1), None, None, None, Some(0)]);
    }

    /// A fold end uses the closed key's join and limit for blended rows and the copied row's
    /// own join and limit for lower rows of unmatched stacks.
    #[test]
    fn fold_end_miters_use_the_corresponding_closed_stroke() {
        let mut line = stroked_key(&[(0.0, 0.0), (5.0, 0.0), (10.0, 0.0)], false, |s| {
            s.join = LineJoin::Miter;
            s.miter_limit = 4.0;
        });
        let mut diamond = stroked_key(&[(0.0, 0.0), (5.0, 5.0), (10.0, 0.0), (5.0, -5.0)], true, |s| {
            s.join = LineJoin::Miter;
            s.miter_limit = 4.0;
        });
        let open = line.appearance.stroke().unwrap().clone();
        let miter = diamond.appearance.stroke().unwrap().clone();
        let mut low = miter.clone();
        low.miter_limit = 1.2;
        let mut round = miter.clone();
        round.join = LineJoin::Round;
        line.appearance.items = vec![AppearanceItem::Stroke(open.clone()), AppearanceItem::Stroke(open.clone()), AppearanceItem::Stroke(open)];
        diamond.appearance.items = vec![AppearanceItem::Stroke(low), AppearanceItem::Stroke(round), AppearanceItem::Stroke(miter)];

        let end_and_limits = |diamond: &Node| {
            let step = Lerp::new(&line, diamond, (Some(0), Some(0))).at_eased(0.75, 0.25);
            let (i, _) = farthest_anchor(&step, |p| p.x);
            let ratio = miter_ratios(&step.path_data().unwrap().subpaths[0])[i].unwrap();
            let limits: Vec<_> = step
                .appearance
                .items
                .iter()
                .filter_map(|item| match item {
                    AppearanceItem::Stroke(s) => Some(s.miter_limit),
                    _ => None,
                })
                .collect();
            (ratio, limits)
        };
        let (ratio, limits) = end_and_limits(&diamond);
        assert!(limits[0] < ratio && limits[1] < ratio && limits[2] > ratio, "end {ratio}, limits {limits:?}");

        diamond.appearance.items.truncate(2);
        let (ratio, limits) = end_and_limits(&diamond);
        assert!(limits[0] > ratio && limits[1] > ratio && limits[2] < ratio, "end {ratio}, limits {limits:?}");
    }

    /// The steps beside an open key are beveled where its line turns back and keep the miter of
    /// the key's own corner. A step near the closed key keeps the stroke's miter limit, and so
    /// does a stroke with round joins.
    #[test]
    fn a_folded_keys_ends_are_beveled_and_its_own_corner_is_not() {
        let bent = stroked_key(&[(0.0, 0.0), (0.0, 100.0), (100.0, 100.0)], false, |_| {});
        let square = stroked_key(&[(300.0, 0.0), (300.0, 100.0), (400.0, 100.0), (400.0, 0.0)], true, |_| {});
        let limit = square.appearance.stroke().unwrap().miter_limit;
        for (a, b, near_line) in [(&bent, &square, 0.2), (&square, &bent, 0.8)] {
            let pair = Lerp::new(a, b, (None, None));
            let step = pair.at(near_line);
            let sp = &step.path_data().unwrap().subpaths[0];
            let ratio = |i: usize| miter_ratios(sp)[i].unwrap();
            let own = ratio(farthest_anchor(&step, |p| p.y - p.x).0);
            let end = ratio(farthest_anchor(&step, |p| -p.y - p.x).0);
            let cut = step.appearance.stroke().unwrap().miter_limit;
            assert!(own < cut && cut < end && end < limit, "the corner {own}, the end {end}, the limit {cut}");
            assert_eq!(pair.at(if near_line < 0.5 { 0.95 } else { 0.05 }).appearance.stroke().unwrap().miter_limit, limit);
        }
        let mut round = bent.clone();
        round.appearance.stroke_mut().unwrap().join = LineJoin::Round;
        assert_eq!(Lerp::new(&round, &square, (None, None)).at(0.2).appearance.stroke().unwrap().miter_limit, limit);
    }

    /// The room left above a kept miter does not reach the miter of a line's end that is a little
    /// longer.
    #[test]
    fn a_folded_end_is_beveled_when_its_miter_is_just_longer_than_a_kept_miter() {
        let line = stroked_key(&[(1.0005, 0.0), (0.0, 1.0), (0.0, 0.5)], false, |_| {});
        let closed = stroked_key(&[(1.0005, 0.0), (0.0, 1.0), (0.0, 0.5), (0.0, -1.0)], true, |_| {});
        let closed = closed.path_data().unwrap();
        let pair = PathPair::new(line.path_data().unwrap(), closed, (Some(0), Some(0)));
        let step = pair.at(0.5);
        let ratios = miter_ratios(&step.subpaths[0]);
        let (end, corner) = (ratios[0].unwrap(), ratios[1].unwrap());
        let limit = PathPair::fold_miter_limit(&pair.fold_miters(&step), 0.5, 4.0, [None, Some(4.0)]);
        assert!(corner <= limit && limit < end, "kept {corner}, beveled {end}, limit {limit}");
    }

    /// A fold end shorter than the kept corner stays mitered while the longer end is beveled.
    #[test]
    fn a_shorter_fold_end_does_not_keep_a_longer_end_mitered() {
        let ends = FoldEnds { side: Side::A, anchors: [0, 2], closed_miters: [None; 2] };
        let miters = FoldMiters { ratios: vec![Some(1.9), Some(2.0), Some(2.001)], ends: Some((ends, vec![Some(0), None, Some(1)])) };
        let limit = PathPair::fold_miter_limit(&[miters], 0.5, 4.0, [None, Some(4.0)]);
        assert!((2.0..2.001).contains(&limit), "miter limit {limit}");
    }

    /// A width profile read out and back gives the key's widths on the way out and the same widths
    /// with their sides swapped on the way back, its curve unchanged by the samples added at the ends.
    #[test]
    fn a_folded_width_profile_reads_the_same_curve_out_and_back() {
        let key = [(0.25, 0.0, 1.0), (0.75, 2.0, 3.0)];
        let pts: Vec<(f64, (f64, f64))> = key.iter().map(|&(t, l, r)| (t, (l, r))).collect();
        let fold: Vec<(f64, f64, f64)> =
            folded(&pts, |f| WidthProfile::at_points(&key, f), |(l, r)| (r, l)).into_iter().map(|(t, (l, r))| (t, l, r)).collect();
        // At the far end itself (u = 1) the path turns back, and the way out's widths hold there.
        for u in [0.0, 0.1, 0.375, 0.6, 0.9, 0.999] {
            let (l, r) = WidthProfile::at_points(&key, u);
            let (ol, or) = WidthProfile::at_points(&fold, u / 2.0);
            let (bl, br) = WidthProfile::at_points(&fold, 1.0 - u / 2.0);
            assert!((ol - l).abs() < 1e-9 && (or - r).abs() < 1e-9, "out at {u}: {:?} against {:?}", (ol, or), (l, r));
            assert!((bl - r).abs() < 1e-9 && (br - l).abs() < 1e-9, "back at {u}: {:?} against {:?}", (bl, br), (l, r));
        }
    }

    /// A 5-point star (10 anchors) blended to a circle (4 anchors) with the same center: the
    /// circle grows to 10 anchors and its start is matched to the star's. Scaling the whole blend
    /// uniformly keeps where the new anchors go and which anchor starts, so no step twists.
    #[test]
    fn a_uniform_resize_keeps_the_grown_anchors_and_the_start_match() {
        let c = Point::new(1403.15, 866.14);
        let star = PathData::single(SubPath::polyline(
            &(0..10)
                .map(|i| {
                    let (r, a) = (if i % 2 == 0 { 313.2 } else { 119.6 }, -PI / 2.0 + i as f64 * PI / 5.0);
                    Point::new(c.x + r * a.cos(), c.y + r * a.sin())
                })
                .collect::<Vec<_>>(),
            true,
        ));
        let circle = shapes::ellipse(Rect::new(c.x - 163.0, c.y - 163.0, c.x + 163.0, c.y + 163.0));
        let layout = |k: f64| {
            let xf = Affine::scale(k);
            let pair = PathPair::new(&star.transformed(xf), &circle.transformed(xf), (None, None));
            // The circle's top and bottom anchors lie at points of the star, and its sides between them.
            assert_eq!((pair.a[0].anchors.len(), pair.b[0].anchors.len()), (12, 12), "scale {k}");
            let step = pair.at(0.5);
            (normalised(&pair.b[0]), normalised(&step.subpaths[0]))
        };
        let (grown, step) = layout(1.0);
        for k in [0.37, 1.9, 3.3, 7.0, 0.004] {
            let (g, s) = layout(k);
            let same = |x: &[Vec2], y: &[Vec2]| x.len() == y.len() && x.iter().zip(y).all(|(p, q)| (*p - *q).hypot() < 1e-6);
            assert!(same(&g, &grown), "scale {k}: the circle's grown anchors moved: {g:?} against {grown:?}");
            assert!(same(&s, &step), "scale {k}: the middle step changed: {s:?} against {step:?}");
        }
    }

    /// The star and circle of [`a_uniform_resize_keeps_the_grown_anchors_and_the_start_match`],
    /// the star turned `turn` radians round their center, as key objects moved by `xf`.
    fn star_and_circle_keys(turn: f64, xf: Affine) -> Vec<Arc<Node>> {
        let c = Point::new(1403.15, 866.14);
        let star = PathData::single(SubPath::polyline(
            &(0..10)
                .map(|i| {
                    let (r, a) = (if i % 2 == 0 { 313.2 } else { 119.6 }, turn - PI / 2.0 + i as f64 * PI / 5.0);
                    Point::new(c.x + r * a.cos(), c.y + r * a.sin())
                })
                .collect::<Vec<_>>(),
            true,
        ));
        let circle = shapes::ellipse(Rect::new(c.x - 163.0, c.y - 163.0, c.x + 163.0, c.y + 163.0));
        [star, circle]
            .into_iter()
            .enumerate()
            .map(|(i, p)| Arc::new(Node::path(NodeId(i as u64 + 1), p.transformed(xf), Appearance::default_art())))
            .collect()
    }

    /// The path of the one step of a blend of `keys`.
    fn middle_step(keys: &[Arc<Node>], spec: &BlendSpec) -> PathData {
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..spec.clone() };
        let out = blend_expand(keys, &spec);
        assert_eq!(out.len(), 3);
        out[1].path_data().cloned().unwrap_or_else(|| panic!("the step is a path: {:?}", out[1].kind))
    }

    /// The star-to-circle blend, with the star turned 17 degrees, made at its drawn size keeps the
    /// start match it was made with when it is stretched more one way than the other, and its step
    /// is the made step stretched.
    #[test]
    fn a_non_uniform_resize_keeps_the_start_match_the_blend_was_made_with() {
        let turn = 17f64.to_radians();
        let keys = star_and_circle_keys(turn, Affine::IDENTITY);
        let spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        assert_eq!(spec.matches.len(), 1, "one pair of keys");
        assert_eq!(spec.matches[0].keys, [NodeId(1), NodeId(2)]);
        assert_eq!(spec.matches[0].contours.len(), 1, "one pair of closed contours");
        assert_eq!(spec.matches[0].contours[0].anchors, [10, 4]);
        let splits = spec.matches[0].contours[0].splits.each_ref().map(Vec::len);
        assert_eq!(10 + splits[0], 4 + splits[1], "both contours end with the same anchor count");
        let made = middle_step(&keys, &spec);
        let c = Point::new(1403.15, 866.14);
        for (sx, sy) in [(2.0, 1.0), (3.0, 1.0), (1.0, 2.5), (0.4, 1.7), (1.0, 0.3)] {
            let xf = Affine::translate(c.to_vec2()) * Affine::scale_non_uniform(sx, sy) * Affine::translate(-c.to_vec2());
            let resized = star_and_circle_keys(turn, xf);
            assert_eq!(blend_matches(&resized, &spec), spec.matches, "({sx}, {sy}): the stored match is kept");
            let back = middle_step(&resized, &spec).transformed(xf.inverse());
            let (got, want) = (&back.subpaths[0].anchors, &made.subpaths[0].anchors);
            assert_eq!(got.len(), want.len(), "({sx}, {sy})");
            for (g, w) in got.iter().zip(want) {
                assert!((g.p - w.p).hypot() < 1e-6, "({sx}, {sy}): the step changed: {:?} against {:?}", g.p, w.p);
            }
        }
    }

    fn triangle_blend_keys() -> Vec<Arc<Node>> {
        [[(-4.0, 0.0), (4.0, -1.0), (0.0, 2.0)], [(0.0, -2.0), (2.0, 1.0), (-1.0, 1.0)]]
            .into_iter()
            .enumerate()
            .map(|(i, points)| {
                let path = PathData::single(SubPath::polyline(&points.map(|(x, y)| Point::new(x, y)), true));
                Arc::new(Node::path(NodeId(i as u64 + 1), path, Appearance::default_art()))
            })
            .collect()
    }

    fn stretched_blend_with_stored_start() -> (Vec<Arc<Node>>, BlendSpec) {
        // Stretching the triangles vertically makes a fresh match favor their bottom points.
        let mut keys = triangle_blend_keys();
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        for key in &mut keys {
            Arc::make_mut(key).transform(Affine::scale_non_uniform(1.0, 4.0), false);
        }
        let fresh = blend_matches(&keys, &plain);
        assert_ne!(fresh[0].contours[0].start, spec.matches[0].contours[0].start);
        assert_ne!(middle_step(&keys, &spec), middle_step(&keys, &plain));
        (keys, spec)
    }

    #[test]
    fn clearing_blend_key_ids_keeps_the_stored_start() {
        let (mut keys, spec) = stretched_blend_with_stored_start();
        let before = middle_step(&keys, &spec);
        for key in &mut keys {
            Arc::make_mut(key).id = NodeId(0);
        }
        assert_eq!(middle_step(&keys, &spec), before);
        assert_eq!(blend_matches(&keys, &spec)[0].contours, spec.matches[0].contours);
    }

    #[test]
    fn repeating_a_stretched_blend_keeps_the_stored_start() {
        let (keys, spec) = stretched_blend_with_stored_start();
        let before = middle_step(&keys, &spec);
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let repeat = crate::pattern::RepeatSpec::grid(vec![Arc::new(blend)], 0.0, 0.0);
        let copies = repeat.expand(None);
        // The first grid copy sits at the source position.
        let copy = &copies[0].children().expect("a group of repeated art")[0];
        let NodeKind::Blend { children, spec } = &copy.kind else { panic!("expected a copied blend") };
        assert_eq!(children.iter().map(|key| key.id).collect::<Vec<_>>(), [NodeId(0), NodeId(0)]);
        assert_eq!(middle_step(children, spec), before);
    }

    #[test]
    fn repeating_a_stretched_blend_of_groups_keeps_the_stored_start() {
        let mut keys: Vec<_> = triangle_blend_keys().into_iter().map(|path| Arc::new(Node::group(NodeId(path.id.0 + 2), vec![path]))).collect();
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        for key in &mut keys {
            Arc::make_mut(key).transform(Affine::scale_non_uniform(1.0, 4.0), false);
        }
        let member_step = |keys: &[Arc<Node>], spec: &BlendSpec| blend_expand(keys, spec)[1].children().unwrap()[0].path_data().unwrap().clone();
        let before = member_step(&keys, &spec);
        assert_ne!(before, member_step(&keys, &plain));

        let blend = Node::new(NodeId(5), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let repeat = crate::pattern::RepeatSpec::grid(vec![Arc::new(blend)], 0.0, 0.0);
        let copies = repeat.expand(None);
        // The first grid copy sits at the source position.
        let copy = &copies[0].children().unwrap()[0];
        let NodeKind::Blend { children, spec } = &copy.kind else { panic!("expected a copied blend") };
        assert_eq!(member_step(children, spec), before);
    }

    fn assert_repeated_blend_steps(keys: Vec<Arc<Node>>, spec: BlendSpec) {
        let blend = Node::new(NodeId(99), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let repeat = crate::pattern::RepeatSpec::grid(vec![Arc::new(blend.clone())], 0.0, 0.0);
        let copies = repeat.expand(None);
        let transforms = repeat.transforms(None);
        assert_eq!(copies.len(), transforms.len());
        assert!(copies.len() > 1);
        for (copy, transform) in copies.iter().zip(transforms) {
            let mut placed = blend.clone();
            crate::pattern::place_art(&mut placed, transform, false);
            let NodeKind::Blend { children, spec } = &placed.kind else { panic!("expected a blend") };
            let expected = blend_expand(children, spec);
            let NodeKind::Blend { children, spec } = &copy.children().unwrap()[0].kind else { panic!("expected a copied blend") };
            let actual = blend_expand(children, spec);
            assert_eq!(actual.len(), expected.len());
            for i in (1..expected.len()).step_by(2) {
                assert_eq!(actual[i], expected[i]);
            }
        }
    }

    fn blend_with_out_of_order_matches(id_offset: u64) -> (Vec<Arc<Node>>, BlendSpec) {
        let mut keys = triangle_blend_keys();
        for key in &mut keys {
            Arc::make_mut(key).id.0 += id_offset;
        }
        let mut third = (*keys[0]).clone();
        third.id = NodeId(3 + id_offset);
        third.transform(Affine::translate((30.0, 0.0)), false);
        keys.push(Arc::new(third));
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let fresh = blend_matches(&keys, &plain);
        let mut spec = BlendSpec { matches: fresh.clone(), ..plain.clone() };
        let first = (fresh[0].contours[0].start + 1) % 3;
        let second = (0..3).find(|&start| start != first && start != fresh[1].contours[0].start).unwrap();
        spec.matches[0].contours[0].start = first;
        spec.matches[1].contours[0].start = second;
        let ordered = blend_expand(&keys, &spec);
        let best = blend_expand(&keys, &plain);
        assert_ne!(ordered[1], best[1]);
        assert_ne!(ordered[3], best[3]);
        spec.matches.reverse();
        assert_eq!(blend_expand(&keys, &spec), ordered);
        (keys, spec)
    }

    #[test]
    fn repeating_a_blend_with_out_of_order_matches_keeps_each_pairs_start() {
        let (keys, spec) = blend_with_out_of_order_matches(0);
        assert_repeated_blend_steps(keys, spec);
    }

    #[test]
    fn raising_a_blend_with_out_of_order_matches_keeps_each_pairs_start() {
        let (keys, spec) = blend_with_out_of_order_matches(0);
        let mut blend = Node::new(NodeId(4), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        blend.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0))));
        let steps = |n: &Node| {
            let NodeKind::Blend { children, spec } = &n.kind else { panic!("expected a blend") };
            blend_expand(children, spec).iter().map(|step| step.path_data().cloned()).collect::<Vec<_>>()
        };
        let drawn = crate::intertwine::expand(&[Arc::new(blend)]);
        let raised = &drawn[1].children().unwrap()[1];
        assert_eq!(raised.id, NodeId(0));
        assert_eq!(steps(raised), steps(&drawn[0]));
    }

    #[test]
    fn blending_blends_with_out_of_order_matches_keeps_each_pairs_start() {
        let (a, sa) = blend_with_out_of_order_matches(0);
        let (b, sb) = blend_with_out_of_order_matches(4);
        let starts = |matches: &[BlendPairMatches]| matches.iter().map(|pair| pair.contours[0].start).collect::<Vec<_>>();
        // At the midpoint the fallback copies the second key. Its stored starts differ by pair.
        let expected = starts(&blend_matches(&b, &sb));
        assert_ne!(starts(&sb.matches), expected);
        let first = Node::new(NodeId(4), NodeKind::Blend { children: a, spec: Box::new(sa) });
        let mut second = Node::new(NodeId(8), NodeKind::Blend { children: b, spec: Box::new(sb) });
        second.transform(Affine::translate((100.0, 0.0)), false);
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let steps = blend_expand(&[Arc::new(first), Arc::new(second)], &spec);
        assert_eq!(steps.len(), 3);
        let NodeKind::Blend { children, spec } = &steps[1].kind else { panic!("expected a copied blend") };
        assert_eq!(children.iter().map(|key| key.id).collect::<Vec<_>>(), [NodeId(0); 3]);
        assert_eq!(starts(&spec.matches), expected);
    }

    #[test]
    fn repeating_a_blend_with_stale_group_member_order_rematches_the_pair() {
        let paths = triangle_blend_keys();
        let group = |side: usize| {
            let children = (0..3)
                .map(|i| {
                    let mut path = (*paths[side]).clone();
                    path.id = NodeId(10 * (side as u64 + 1) + i);
                    path.transform(Affine::translate((i as f64 * 20.0, 0.0)), false);
                    Arc::new(path)
                })
                .collect();
            Arc::new(Node::group(paths[side].id, children))
        };
        let mut keys = vec![group(0), group(1)];
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let mut spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        Arc::make_mut(&mut keys[1]).children_mut().unwrap().swap(0, 1);
        let fresh = blend_matches(&keys, &plain);
        assert_eq!(spec.matches[0].layout, fresh[0].layout);
        for (old, best) in spec.matches[0].contours.iter_mut().zip(&fresh[0].contours) {
            old.start = (best.start + 1) % 3;
        }
        assert_eq!(blend_expand(&keys, &spec), blend_expand(&keys, &plain));
        assert_repeated_blend_steps(keys, spec);
    }

    #[test]
    fn repeating_a_blend_with_a_swapped_incompatible_member_rematches_the_pair() {
        let paths = triangle_blend_keys();
        let mut extra = (*paths[0]).clone();
        extra.id = NodeId(3);
        extra.transform(Affine::translate((20.0, 0.0)), false);
        let text = crate::TextObject::point(Point::new(5.0, 5.0), "Hi", crate::CharStyle::default());
        let text = Arc::new(Node::new(NodeId(4), NodeKind::Text(Box::new(text))));
        let mut keys = vec![
            Arc::new(Node::group(NodeId(5), vec![paths[0].clone(), Arc::new(extra)])),
            Arc::new(Node::group(NodeId(6), vec![paths[1].clone(), text])),
        ];
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        for key in &mut keys {
            Arc::make_mut(key).transform(Affine::scale_non_uniform(1.0, 4.0), false);
        }
        // The text/path pair is skipped, so swapping the text changes the matched path
        // without reversing the order of any recorded members or changing the contour counts.
        Arc::make_mut(&mut keys[1]).children_mut().unwrap().swap(0, 1);
        let fresh = blend_matches(&keys, &plain);
        assert_eq!(spec.matches[0].layout, fresh[0].layout);
        assert_ne!(spec.matches[0].members, fresh[0].members);
        assert_ne!(spec.matches[0].contours[0].start, fresh[0].contours[0].start);
        assert_eq!(blend_expand(&keys, &spec), blend_expand(&keys, &plain));
        assert_repeated_blend_steps(keys, spec);
    }

    #[test]
    fn reid_keeps_a_blends_match_when_key_ids_repeat() {
        let (mut keys, spec) = stretched_blend_with_stored_start();
        let expected = middle_step(&keys, &spec);
        for key in &mut keys {
            Arc::make_mut(key).id = NodeId(7);
        }
        let blend = Node::new(NodeId(8), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let mut doc = crate::Document::new(100.0, 100.0);
        let copy = doc.reid(&blend);
        let NodeKind::Blend { children, spec } = &copy.kind else { panic!("expected a copied blend") };
        assert_ne!(children[0].id, children[1].id);
        assert_eq!(middle_step(children, spec), expected);
    }

    #[test]
    fn numbering_pattern_tiles_keeps_grouped_blend_matches() {
        let mut keys: Vec<_> = triangle_blend_keys().into_iter().map(|path| Arc::new(Node::group(NodeId(path.id.0 + 2), vec![path]))).collect();
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        for key in &mut keys {
            Arc::make_mut(key).transform(Affine::scale_non_uniform(1.0, 4.0), false);
        }
        let blend = Arc::new(Node::new(NodeId(5), NodeKind::Blend { children: keys, spec: Box::new(spec) }));
        let pattern = crate::PatternDef::new("Blend tile", vec![blend]);
        let mut doc = crate::Document::new(100.0, 100.0);
        let tiles = pattern.instances_in(Affine::IDENTITY, pattern.tile);
        let tile = tiles.first().expect("a tile");
        let step = |node: &Node| {
            let NodeKind::Blend { children, spec } = &node.kind else { panic!("expected a blend") };
            blend_expand(children, spec)[1].children().unwrap()[0].path_data().unwrap().clone()
        };
        let expected = step(tile);
        let mut fresh = tile.clone();
        if let NodeKind::Blend { spec, .. } = &mut fresh.kind {
            spec.matches.clear();
        }
        assert_ne!(step(&fresh), expected);
        assert_eq!(step(&doc.reid(tile)), expected);

        // Temporary stored-art copies use a separate ID allocator.
        let mut copies = [Arc::new(tile.clone())];
        let mut ids = crate::CopiedArtIds::new(&doc, std::iter::once(tile));
        assert!(ids.number(&mut copies));
        assert_eq!(step(&copies[0]), expected);
    }

    /// A symbol's blend whose group keys have IDs of their own and whose members have none, or
    /// share one, keeps its match when the document gives the members IDs.
    #[test]
    fn numbering_members_that_share_an_id_keeps_the_match_of_keys_with_their_own_ids() {
        for shared in [0, 1] {
            let mut keys: Vec<_> = triangle_blend_keys().into_iter().map(|path| Arc::new(Node::group(NodeId(path.id.0 + 2), vec![path]))).collect();
            let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
            for key in &mut keys {
                Arc::make_mut(&mut Arc::make_mut(key).children_mut().unwrap()[0]).id = NodeId(shared);
            }
            let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
            assert_eq!(spec.matches[0].members, [[Some(NodeId(shared)); 2]]);
            for key in &mut keys {
                Arc::make_mut(key).transform(Affine::scale_non_uniform(1.0, 4.0), false);
            }
            let step = |keys: &[Arc<Node>], spec: &BlendSpec| blend_expand(keys, spec)[1].children().unwrap()[0].path_data().unwrap().clone();
            let expected = step(&keys, &spec);
            assert_ne!(step(&keys, &plain), expected);
            let blend = Node::new(NodeId(5), NodeKind::Blend { children: keys, spec: Box::new(spec) });
            let mut doc = crate::Document::new(100.0, 100.0);
            doc.symbols.push(crate::Symbol { name: "Blend".into(), art: Arc::new(blend), dynamic: false });
            doc.fix_next_id();
            let NodeKind::Blend { children, spec } = &doc.symbols[0].art.kind else { panic!("expected a blend") };
            let members: Vec<_> = children.iter().map(|key| key.children().unwrap()[0].id).collect();
            assert!(members[0] != members[1] && !members.contains(&NodeId(0)), "{members:?}");
            assert_eq!(step(children, spec), expected, "members numbered {shared}");
        }
    }

    #[test]
    fn reid_keeps_group_matches_with_a_collapsed_counterpart() {
        let mut keys: Vec<_> = triangle_blend_keys().into_iter().map(|path| Arc::new(Node::group(NodeId(path.id.0 + 2), vec![path]))).collect();
        let extra = Node::path(NodeId(5), shapes::rectangle(Rect::new(5.0, 5.0, 8.0, 8.0)), Appearance::default_art());
        Arc::make_mut(&mut keys[0]).children_mut().unwrap().push(Arc::new(extra));
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        for key in &mut keys {
            Arc::make_mut(key).transform(Affine::scale_non_uniform(1.0, 4.0), false);
            zero_ids(Arc::make_mut(key));
        }
        let step = |keys: &[Arc<Node>], spec: &BlendSpec| blend_expand(keys, spec)[1].children().unwrap()[0].path_data().unwrap().clone();
        let expected = step(&keys, &spec);
        assert_ne!(step(&keys, &plain), expected);
        let blend = Node::new(NodeId(0), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let mut doc = crate::Document::new(100.0, 100.0);
        let copy = doc.reid(&blend);
        let NodeKind::Blend { children, spec } = &copy.kind else { panic!("expected a copied blend") };
        assert_eq!(step(children, spec), expected);
    }

    #[test]
    fn reid_keeps_group_matches_with_skipped_and_collapsed_members() {
        let mut keys: Vec<_> = triangle_blend_keys().into_iter().map(|path| Arc::new(Node::group(NodeId(path.id.0 + 2), vec![path]))).collect();
        let style = crate::CharStyle { size: 12.0, ..Default::default() };
        let text = crate::TextObject::point(Point::new(5.0, 5.0), "Hi", style);
        let text = Node::new(NodeId(5), NodeKind::Text(Box::new(text)));
        let extra = |id, rect| Arc::new(Node::path(NodeId(id), shapes::rectangle(rect), Appearance::default_art()));
        // Each key has two path members, but the text/path pair skips contour matching and
        // the final path pairs with a collapsed copy of itself.
        Arc::make_mut(&mut keys[0]).children_mut().unwrap().extend([Arc::new(text), extra(6, Rect::new(5.0, 5.0, 8.0, 8.0))]);
        Arc::make_mut(&mut keys[1]).children_mut().unwrap().push(extra(7, Rect::new(10.0, 5.0, 13.0, 8.0)));
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        for key in &mut keys {
            Arc::make_mut(key).transform(Affine::scale_non_uniform(1.0, 4.0), false);
            zero_ids(Arc::make_mut(key));
        }
        let step = |keys: &[Arc<Node>], spec: &BlendSpec| blend_expand(keys, spec)[1].children().unwrap()[0].path_data().unwrap().clone();
        let expected = step(&keys, &spec);
        assert_ne!(step(&keys, &plain), expected);
        let blend = Node::new(NodeId(0), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let mut doc = crate::Document::new(100.0, 100.0);
        let copy = doc.reid(&blend);
        let NodeKind::Blend { children, spec } = &copy.kind else { panic!("expected a copied blend") };
        assert_eq!(step(children, spec), expected);
    }

    #[test]
    fn reflecting_a_stretched_blend_keeps_the_stored_start() {
        let (keys, spec) = stretched_blend_with_stored_start();
        let old = spec.matches.clone();
        let reflection = Affine::scale_non_uniform(-1.0, 1.0);
        let expected = middle_step(&keys, &spec).transformed(reflection);
        let mut blend = Node::new(NodeId(3), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        blend.transform(reflection, false);
        let NodeKind::Blend { children, spec } = &blend.kind else { panic!("expected a blend") };

        let actual = middle_step(children, spec);
        let (got, want) = (&actual.subpaths[0].anchors, &expected.subpaths[0].anchors);
        assert_eq!(got.len(), want.len());
        for (got, want) in got.iter().zip(want) {
            assert!((got.p - want.p).hypot() < 1e-9, "expected {:?}, got {:?}", want.p, got.p);
        }

        let mut expected_matches = old;
        let winding = expected_matches[0].contours[0].winding.as_mut().unwrap();
        for sign in winding {
            *sign = -*sign;
        }
        assert_eq!(spec.matches, expected_matches);
        assert_eq!(blend_matches(children, spec), expected_matches);
    }

    #[test]
    fn reflecting_a_blend_with_invalid_winding_matches_it_again() {
        let (keys, mut spec) = stretched_blend_with_stored_start();
        spec.matches[0].contours[0].winding = Some([-128, 1]);
        let mut blend = Node::new(NodeId(3), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        blend.transform(Affine::scale_non_uniform(-1.0, 1.0), false);
        let NodeKind::Blend { children, spec } = &blend.kind else { panic!("expected a blend") };
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let fresh = blend_matches(children, &plain);
        assert_ne!(spec.matches[0].contours[0].start, fresh[0].contours[0].start);
        assert_eq!(blend_matches(children, spec), fresh);
        assert_eq!(middle_step(children, spec), middle_step(children, &plain));
    }

    /// A hexagon slanted up and down, and a square, as the keys of a blend.
    fn hexagon_and_square_keys(slant: f64) -> Vec<Arc<Node>> {
        let hexagon: Vec<Point> = (0..6).map(|i| Point::new(80.0 * (i as f64 * PI / 3.0).cos(), 80.0 * (i as f64 * PI / 3.0).sin())).collect();
        let hexagon = PathData::single(SubPath::polyline(&hexagon, true)).transformed(Affine::new([1.0, slant, 0.0, 1.0, 0.0, 0.0]));
        [hexagon, shapes::rectangle(Rect::new(-50.0, -50.0, 50.0, 50.0))]
            .into_iter()
            .enumerate()
            .map(|(i, path)| Arc::new(Node::path(NodeId(i as u64 + 1), path, Appearance::default_art())))
            .collect()
    }

    /// Whether two paths of one contour have the same anchors from left to right, in order.
    fn same_places_across(a: &PathData, b: &PathData) -> bool {
        let xs = |p: &PathData| p.subpaths[0].anchors.iter().map(|a| a.p.x).collect::<Vec<_>>();
        let (a, b) = (xs(a), xs(b));
        a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    /// A square (4 anchors) blended to a hexagon gains 2 anchors where the hexagon's other two
    /// corners face it. Slanting the hexagon moves those corners up and down, and a blend made
    /// then would split the square elsewhere. The edited blend splits the sides where it was made
    /// to, so its step moves up and down only.
    #[test]
    fn slanting_a_key_keeps_the_places_that_gained_anchors() {
        let (keys, slanted) = (hexagon_and_square_keys(0.0), hexagon_and_square_keys(0.3));
        let spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        let fresh = blend_matches(&slanted, &BlendSpec::default());
        assert!(!fresh[0].same_steps(&spec.matches[0]), "a blend made slanted splits other places");
        assert_eq!(blend_matches(&slanted, &spec), spec.matches, "the stored match is kept");
        assert!(same_places_across(&middle_step(&slanted, &spec), &middle_step(&keys, &spec)));
    }

    /// With a start picked on either key or both, the edited blend still splits the sides where it
    /// was made to. The picked anchors stay paired, and another pick splits the sides again.
    #[test]
    fn slanting_a_key_keeps_the_places_that_gained_anchors_with_a_picked_start() {
        let (keys, slanted) = (hexagon_and_square_keys(0.0), hexagon_and_square_keys(0.3));
        for starts in [vec![None, Some(0)], vec![Some(2), None], vec![Some(4), Some(2)]] {
            let plain = BlendSpec { starts: starts.clone(), ..Default::default() };
            let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
            let stored = &spec.matches[0].contours[0];
            assert_eq!((stored.picked, stored.start), ([starts[0], starts[1]], 0));
            let fresh = blend_matches(&slanted, &plain);
            assert!(!fresh[0].same_steps(&spec.matches[0]), "{starts:?}: a blend made slanted splits other places");
            assert_eq!(blend_matches(&slanted, &spec), spec.matches, "{starts:?}: the stored splits are kept");
            assert!(same_places_across(&middle_step(&slanted, &spec), &middle_step(&keys, &spec)), "{starts:?}");
            let other = BlendSpec { starts: vec![Some(3), Some(3)], ..plain };
            let moved = BlendSpec { matches: spec.matches, ..other.clone() };
            assert_eq!(blend_matches(&slanted, &moved), blend_matches(&slanted, &other), "{starts:?}: another pick splits again");
        }
    }

    /// A folded line blended to a square keeps the parts it was split into only when they fit it.
    #[test]
    fn stored_parts_that_do_not_fit_are_not_used() {
        let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 10.0)], false));
        let keys = [line, shapes::rectangle(Rect::new(0.0, 50.0, 80.0, 130.0))]
            .into_iter()
            .enumerate()
            .map(|(i, path)| Arc::new(Node::path(NodeId(i as u64 + 1), path, Appearance::default_art())))
            .collect::<Vec<_>>();
        let fresh = blend_matches(&keys, &BlendSpec::default());
        assert_eq!(fresh[0].contours[0].anchors, [2, 4]);
        for (parts, used) in [(vec![3, 1], true), (vec![4], false), (vec![0, 4], false), (vec![3, 3], false), (vec![u32::MAX, 1], false)] {
            let mut spec = BlendSpec { matches: fresh.clone(), ..Default::default() };
            let stored = &mut spec.matches[0].contours[0];
            stored.start = (stored.start + 1) % 4;
            stored.parts = parts.clone();
            let want = if used { &spec.matches } else { &fresh };
            assert_eq!(&blend_matches(&keys, &spec), want, "{parts:?}");
        }
    }

    /// A match with parts, as files kept for two closed contours before those were matched by
    /// position, is matched again, and so is one whose splits do not fit the contours.
    #[test]
    fn stored_splits_that_do_not_fit_are_not_used() {
        let keys = star_and_circle_keys(0.0, Affine::IDENTITY);
        let plain = BlendSpec::default();
        let fresh = blend_matches(&keys, &plain);
        let best = fresh[0].contours[0].clone();
        let stored = |change: &dyn Fn(&mut BlendMatch)| {
            let mut spec = BlendSpec { matches: fresh.clone(), ..plain.clone() };
            let m = &mut spec.matches[0].contours[0];
            m.start = (best.start + 1) % 12;
            change(m);
            let used = blend_matches(&keys, &spec) == spec.matches;
            assert!(used || blend_matches(&keys, &spec) == fresh, "another match is worked out from scratch");
            used
        };
        assert!(stored(&|_| ()), "the splits fit");
        type Damage<'a> = (&'a str, &'a dyn Fn(&mut BlendMatch));
        let damages: [Damage; 9] = [
            ("parts and no splits", &|m| (m.parts, m.splits) = (vec![3, 3, 2, 2], Default::default())),
            ("a missing split", &|m| m.splits[1].truncate(1)),
            ("a segment past the last of the first contour", &|m| m.splits[0][1].segment = 10),
            ("a segment past the last of the second contour", &|m| m.splits[1][7].segment = 4),
            ("a parameter past the end", &|m| m.splits[1][0].at = 1.5),
            ("a parameter before the start", &|m| m.splits[0][0].at = -0.5),
            ("the first contour's splits out of order", &|m| m.splits[0].reverse()),
            ("the second contour's splits out of order", &|m| m.splits[1].reverse()),
            ("a start past the last anchor", &|m| m.start = 12),
        ];
        for (name, damage) in damages {
            assert!(!stored(damage), "{name}");
        }
    }

    /// Splits a rounding error apart draw the same steps. Another place, segment, count or start
    /// does not.
    #[test]
    fn matches_a_rounding_error_apart_draw_the_same_steps() {
        let best = blend_matches(&star_and_circle_keys(0.0, Affine::IDENTITY), &BlendSpec::default())[0].clone();
        let same_after = |change: &dyn Fn(&mut BlendMatch)| {
            let mut other = best.clone();
            change(&mut other.contours[0]);
            best.same_steps(&other)
        };
        assert!(same_after(&|m| m.splits[1][0].at += 1e-9));
        assert!(!same_after(&|m| m.splits[1][0].at += 1e-3));
        assert!(!same_after(&|m| m.splits[1][0].segment += 1));
        assert!(!same_after(&|m| m.splits[1].truncate(1)));
        assert!(!same_after(&|m| m.start += 1));
    }

    /// With a start picked, stored splits that start the second contour elsewhere are not used.
    #[test]
    fn a_picked_start_ignores_a_stored_start() {
        let keys = star_and_circle_keys(0.0, Affine::IDENTITY);
        let plain = BlendSpec { starts: vec![Some(2), Some(1)], ..Default::default() };
        let fresh = blend_matches(&keys, &plain);
        assert_eq!(fresh[0].contours[0].start, 0);
        let mut spec = BlendSpec { matches: fresh.clone(), ..plain };
        spec.matches[0].contours[0].start = 1;
        assert_eq!(blend_matches(&keys, &spec), fresh);
    }

    #[test]
    fn equal_count_contours_ignore_stored_matches_with_parts() {
        let keys = [Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(20.0, 0.0, 30.0, 10.0)]
            .into_iter()
            .enumerate()
            .map(|(i, rect)| Arc::new(Node::path(NodeId(i as u64 + 1), shapes::rectangle(rect), Appearance::default_art())))
            .collect::<Vec<_>>();
        let plain = BlendSpec::default();
        let fresh = blend_matches(&keys, &plain);
        let mut spec = BlendSpec { matches: fresh.clone(), ..Default::default() };
        let stored = &mut spec.matches[0].contours[0];
        stored.start = (stored.start + 1) % 4;
        assert_ne!(middle_step(&keys, &spec), middle_step(&keys, &plain));
        assert_eq!(blend_matches(&keys, &spec), spec.matches, "a legacy unsplit rotation is kept");
        let mut split = spec.clone();
        split.matches[0].contours[0].splits = [vec![BlendSplit { segment: 0, at: 0.5 }], vec![BlendSplit { segment: 0, at: 0.5 }]];
        // Balanced splits now describe a supported equal-count match, even if a fresh match
        // would not split these particular contours.
        assert_eq!(blend_matches(&keys, &split), split.matches);
        let mut invalid = split.clone();
        invalid.matches[0].contours[0].splits[1].clear();
        assert_eq!(blend_matches(&keys, &invalid), fresh, "unbalanced splits do not fit");
        invalid = split.clone();
        invalid.matches[0].contours[0].splits[0][0].segment = 4;
        assert_eq!(blend_matches(&keys, &invalid), fresh, "the split segment must exist");
        split.matches[0].contours[0].parts = vec![1; 4];
        assert_eq!(blend_matches(&keys, &split), fresh, "splits cannot be combined with growth parts");
        spec.matches[0].contours[0].parts = vec![1; 4];
        assert_eq!(blend_matches(&keys, &spec), fresh);
        assert_eq!(middle_step(&keys, &spec), middle_step(&keys, &plain));
    }

    /// An equal-count match made by position survives serialization and an edit that would
    /// otherwise change the positions of its splits.
    #[test]
    fn equal_count_generated_splits_survive_native_roundtrip_and_edits() {
        let disk = Rect::new(-100.0, -100.0, 100.0, 100.0);
        let keys: Vec<_> = [shapes::ellipse_pie(disk, 45.0, 225.0), shapes::ellipse(disk)]
            .into_iter()
            .enumerate()
            .map(|(i, path)| Arc::new(Node::path(NodeId(i as u64 + 1), path, Appearance::default_art())))
            .collect();
        let plain = BlendSpec::default();
        let spec = BlendSpec { matches: blend_matches(&keys, &plain), ..Default::default() };
        let stored = &spec.matches[0].contours[0];
        assert_eq!(stored.anchors, [4, 4]);
        assert!(stored.splits.iter().all(|s| !s.is_empty()), "both contours gain anchors");
        assert!(stored.parts.is_empty());
        let made = middle_step(&keys, &plain);
        assert_eq!(middle_step(&keys, &spec), made);
        let mut legacy = spec.clone();
        legacy.matches[0].contours[0].splits = Default::default();
        legacy.matches[0].contours[0].start = 1;
        assert_eq!(blend_matches(&keys, &legacy), legacy.matches, "legacy rotations survive even on contours that now gain anchors");
        assert_eq!(middle_step(&keys, &legacy).subpaths[0].anchors.len(), 4);
        assert_ne!(middle_step(&keys, &legacy), made);
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: keys, spec: Box::new(spec.clone()) });
        let read: Node = serde_json::from_str(&serde_json::to_string(&blend).unwrap()).unwrap();
        let NodeKind::Blend { mut children, spec: read } = read.kind else { panic!("expected a blend") };
        assert_eq!(*read, spec);
        assert_eq!(blend_matches(&children, &read), spec.matches);
        assert_eq!(middle_step(&children, &read), made);
        // Rotate only the circle so its anchors face different directions from the pie's.
        Arc::make_mut(&mut children[1]).transform(Affine::rotate(22.5_f64.to_radians()), false);
        let fresh = blend_matches(&children, &plain);
        assert!(!fresh[0].same_steps(&spec.matches[0]), "a fresh match would split other places");
        assert_eq!(blend_matches(&children, &read), spec.matches);
        assert_eq!(middle_step(&children, &read), middle_step(&children, &spec));
        assert_ne!(middle_step(&children, &read), middle_step(&children, &plain));
    }

    /// The exact keys of an equal-count match that gained splits keep the key's own anchors and the
    /// place of its gradient fill, wherever the colors are between the keys'.
    #[test]
    fn equal_anchor_gradient_endpoints_keep_the_original_path_and_gradient_box() {
        let disk = Rect::new(-100.0, -100.0, 100.0, 100.0);
        let keys: Vec<_> = [shapes::ellipse_pie(disk, 45.0, 225.0), shapes::ellipse(disk)]
            .into_iter()
            .enumerate()
            .map(|(i, mut path)| {
                path.transform(Affine::translate((i as f64 * 300.0, 0.0)));
                let mut gradient = red_to_blue(GradientKind::Linear);
                gradient.pin(path.bounds().unwrap_or_else(|| panic!("key bounds")));
                Arc::new(Node::path(NodeId(i as u64 + 1), path, Appearance::basic(gradient_fill(gradient), Paint::None, 0.0)))
            })
            .collect();
        let matches = blend_matches(&keys, &BlendSpec::default());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].contours.len(), 1);
        let stored = &matches[0].contours[0];
        assert_eq!(stored.anchors, [4, 4]);
        assert!(stored.splits.iter().all(|s| !s.is_empty()), "both keys must gain positional splits");
        let pair = Lerp::new(&keys[0], &keys[1], (None, None));
        for (t, key) in [(0.0, &keys[0]), (1.0, &keys[1])] {
            let original = key.path_data().unwrap_or_else(|| panic!("key path"));
            let expected_gradient = step_geom(key);
            for color_t in [0.0, 0.35, 1.0] {
                let step = pair.at_eased(t, color_t);
                let path = step.path_data().unwrap_or_else(|| panic!("step path"));
                assert_eq!(path.subpaths.len(), 1);
                assert_eq!(original.subpaths.len(), 1);
                assert_eq!(path.subpaths[0].anchors.len(), original.subpaths[0].anchors.len());
                assert_eq!(path.bounds(), original.bounds());
                let gradient = step_geom(&step);
                assert!(gradient.start.distance(expected_gradient.start) < 1e-6, "t={t}, color={color_t}: {gradient:?}");
                assert!(gradient.end.distance(expected_gradient.end) < 1e-6, "t={t}, color={color_t}: {gradient:?}");
            }
        }
    }

    /// A key with one stroke on two contours that turn to different starts keeps that stroke as it
    /// is, so the key's own contours carry it at the exact key. A key of one contour turns its
    /// stroke to the start the contour was split at.
    #[test]
    fn exact_keys_keep_a_stroke_gradient_where_split_contours_start_apart() {
        let key = |paths: &[PathData]| {
            let mut appearance = Appearance::default();
            appearance.set_stroke(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
            appearance.stroke_mut().unwrap().gradient_mode = StrokeGradientMode::Along;
            Node::path(NodeId(1), PathData::new(paths.iter().map(|p| p.subpaths[0].clone()).collect()), appearance)
        };
        let disk = |x: f64| Rect::new(x - 100.0, -100.0, x + 100.0, 100.0);
        let pies = [shapes::ellipse_pie(disk(0.0), 45.0, 225.0), shapes::ellipse_pie(disk(300.0), 80.0, 260.0)];
        let circles = [shapes::ellipse(disk(0.0)), shapes::ellipse(disk(300.0))];
        // A square hole, drawn against the outline round it. Both of the second key's contours run
        // the other way from the first's, and only the outline is split.
        let backward = |p: &PathData| {
            let mut p = p.clone();
            p.subpaths[0].reverse();
            p
        };
        let hole = shapes::rectangle(Rect::new(20.0, -20.0, 60.0, 20.0));
        let holed = ([pies[0].clone(), backward(&hole)], [backward(&circles[0]), hole]);
        for (name, paths, splits) in [("side by side", (&pies, &circles), 2), ("with a hole", (&holed.0, &holed.1), 1)] {
            let (a, b) = (key(paths.0), key(paths.1));
            let blend = Lerp::new(&a, &b, (None, None));
            let Shape::Path { pair, .. } = &blend.shape else { panic!("a path blend") };
            assert!(pair.split_endpoints.len() == splits && pair.split_endpoints.iter().all(|e| e.split_seam), "{name}");
            assert!(pair.orient.1.is_identity(), "{name}: the contours start apart, so the stroke does not turn: {:?}", pair.orient.1);
            for (t, key) in [(0.0, &a), (1.0, &b)] {
                let step = blend.at(t);
                assert_eq!(step.appearance.stroke().unwrap().paint, key.appearance.stroke().unwrap().paint);
                assert_eq!(step.path_data().unwrap().subpaths, key.path_data().unwrap().subpaths, "{name} at {t}");
            }
        }
        // One contour: the stroke turns with it, and both start at the split.
        let (a, b) = (key(&pies[..1]), key(&circles[..1]));
        let blend = Lerp::new(&a, &b, (None, None));
        let Shape::Path { pair, .. } = &blend.shape else { panic!("a path blend") };
        assert!(pair.split_endpoints[0].split_seam && pair.orient.1.seam() > 0.0);
        let step = blend.at(1.0);
        assert_eq!(step.path_data().unwrap().subpaths[0].anchors, pair.b[0].anchors);
        assert_ne!(step.appearance.stroke().unwrap().paint, b.appearance.stroke().unwrap().paint);
    }

    /// A step's dashes lie where the nearer key's do when that key's contours start at different
    /// places from the other key's, or turn alike but need different dash offsets, whichever key
    /// comes first.
    #[test]
    fn steps_next_to_a_key_dash_contours_that_start_apart_as_the_key_does() {
        let covered = |d: &Dash, u: f64| (u + d.offset).rem_euclid(d.pattern.iter().sum()) < d.pattern[0];
        // The length of `node`'s contour `i` from its start to `p`.
        let along = |node: &Node, i: usize, p: Point| {
            let Some((path, ..)) = node_path(node) else { panic!("path") };
            let sp = &path.subpaths[i];
            let at = sp.anchor_arc_positions();
            let n = sp.segment_count();
            (0..n)
                .map(|k| {
                    let c = sp.segment(k);
                    let (a, b) = (c.p0, c.p3);
                    let f = if a.distance(b) > 0.0 { ((p - a).dot(b - a) / (b - a).hypot2()).clamp(0.0, 1.0) } else { 0.0 };
                    (p.distance(a.lerp(b, f)), at[k] + f * a.distance(b))
                })
                .min_by(|x, y| x.0.total_cmp(&y.0))
                .unwrap()
                .1
        };
        // The share of the key's outline where the step's dashes differ from it, per contour.
        let differs = |step: &Node, key: &Node, off: Vec2| -> Vec<f64> {
            let dash = |n: &Node| n.appearance.stroke().unwrap().dash.clone().unwrap();
            let (ds, dk) = (dash(step), dash(key));
            let Some((path, ..)) = node_path(key) else { panic!("path") };
            path.subpaths
                .iter()
                .enumerate()
                .map(|(i, sp)| {
                    let (mut bad, mut all) = (0, 0);
                    for k in 0..sp.segment_count() {
                        let c = sp.segment(k);
                        for j in 0..200 {
                            let p = c.p0.lerp(c.p3, (j as f64 + 0.5) / 200.0);
                            all += 1;
                            bad += usize::from(covered(&ds, along(step, i, p + off)) != covered(&dk, along(key, i, p)));
                        }
                    }
                    bad as f64 / all as f64
                })
                .collect()
        };
        let rect = |x: f64, w: f64, h: f64| shapes::rectangle(Rect::new(x, 0.0, x + w, h)).subpaths[0].clone();
        let spun = |mut sp: SubPath, r: usize, back: bool| {
            if back {
                reverse_closed(&mut sp);
            }
            sp.anchors.rotate_left(r);
            sp
        };
        let extra = |mut sp: SubPath, r: usize| {
            let p = sp.anchors[0].p.lerp(sp.anchors[1].p, 0.5);
            sp.anchors.insert(1, Anchor::corner(p));
            sp.anchors.rotate_left(r);
            sp
        };
        let open = || SubPath::polyline(&[Point::new(0.0, 90.0), Point::new(50.0, 90.0)], false);
        let style = || {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
            ap.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![14.0, 9.0], offset: 0.0, align_corners: false });
            ap
        };
        let path = |subs: Vec<SubPath>| Node::path(NodeId(1), PathData::new(subs), style());
        let group = |subs: Vec<SubPath>| {
            let children =
                subs.into_iter().enumerate().map(|(i, s)| Arc::new(Node::path(NodeId(10 + i as u64), PathData::new(vec![s]), style()))).collect();
            let mut n = Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::default() });
            *n.appearance = style();
            n
        };
        let (p, q) = (|| rect(0.0, 100.0, 60.0), || rect(200.0, 70.0, 30.0));
        let plain = || vec![p(), q()];
        type Case = (&'static str, Node, Node, (Option<usize>, Option<usize>));
        let cases: Vec<Case> = vec![
            ("same starts", path(plain()), path(plain()), (None, None)),
            ("turned alike, other lengths", path(plain()), path(vec![spun(p(), 2, false), spun(q(), 2, false)]), (None, None)),
            ("start apart", path(plain()), path(vec![spun(p(), 1, false), spun(q(), 2, false)]), (None, None)),
            ("only the second turned", path(plain()), path(vec![p(), spun(q(), 1, false)]), (None, None)),
            ("the second runs back", path(plain()), path(vec![p(), spun(q(), 1, true)]), (None, None)),
            ("compound path", group(plain()), group(vec![spun(p(), 1, false), spun(q(), 2, false)]), (None, None)),
            ("picked in the first", path(plain()), path(plain()), (Some(1), None)),
            ("picked in both", path(plain()), path(plain()), (Some(1), Some(5))),
            ("picked and run back", path(plain()), path(vec![spun(p(), 0, true), q()]), (Some(1), Some(3))),
            ("other anchor counts", path(plain()), path(vec![extra(p(), 1), extra(q(), 3)]), (None, None)),
            ("other anchor counts, picked", path(plain()), path(vec![extra(p(), 1), q()]), (Some(2), Some(3))),
            ("with an open contour", path(vec![p(), open()]), path(vec![spun(p(), 1, false), open()]), (None, None)),
        ];
        for (name, a, mut b, starts) in cases {
            let off = Vec2::new(300.0, 0.0);
            b.transform(Affine::translate(off), false);
            for (way, x, y, starts, off) in [("in order", &a, &b, starts, off), ("swapped", &b, &a, (starts.1, starts.0), -off)] {
                let blend = Lerp::new(x, y, starts);
                let near = 0.001;
                for (t, key, off) in [(0.0, x, Vec2::ZERO), (near, x, off * near), (1.0 - near, y, -off * near), (1.0, y, Vec2::ZERO)] {
                    let wrong = differs(&blend.at(t), key, off);
                    // Beside a key, a dash can end a little before or after the key's.
                    let most = if t == 0.0 || t == 1.0 { 0.0 } else { 0.03 };
                    assert!(wrong.iter().all(|&share| share <= most), "{name}, {way}, at {t}: {wrong:?}");
                }
            }
        }
    }

    /// Every contour of a step starts where the nearer key's own contour does, and runs its way,
    /// where the contours start apart: split ones, folded ones, and ones without a partner.
    #[test]
    fn steps_next_to_a_key_start_contours_that_start_apart_where_the_key_does() {
        let disk = |x: f64| Rect::new(x - 100.0, -100.0, x + 100.0, 100.0);
        let sub = |p: PathData| p.subpaths[0].clone();
        let rect = |x: f64, turn: usize| {
            let mut sp = sub(shapes::rectangle(Rect::new(x, 0.0, x + 90.0, 40.0)));
            sp.anchors.rotate_left(turn);
            sp
        };
        let line = |x: f64, back: bool| {
            let mut points = [Point::new(x, 0.0), Point::new(x + 90.0, 0.0), Point::new(x + 90.0, 40.0)];
            if back {
                points.reverse();
            }
            SubPath::polyline(&points, false)
        };
        let pies = || [sub(shapes::ellipse_pie(disk(0.0), 45.0, 225.0)), sub(shapes::ellipse_pie(disk(300.0), 80.0, 260.0))];
        let circles = || [sub(shapes::ellipse(disk(0.0))), sub(shapes::ellipse(disk(300.0)))];
        let key = |subpaths: Vec<SubPath>| {
            let mut appearance = Appearance::default();
            appearance.set_stroke(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
            appearance.stroke_mut().unwrap().gradient_mode = StrokeGradientMode::Along;
            Node::path(NodeId(1), PathData::new(subpaths), appearance)
        };
        for (name, a, b) in [
            ("split", key(pies().to_vec()), key(circles().to_vec())),
            ("folded", key(vec![rect(0.0, 0), rect(200.0, 0)]), key(vec![rect(0.0, 1), line(200.0, false)])),
            ("folded from its end", key(vec![rect(0.0, 0), rect(200.0, 0)]), key(vec![rect(0.0, 1), line(200.0, true)])),
            ("no partner", key(vec![rect(0.0, 0), rect(200.0, 0), rect(400.0, 0)]), key(vec![rect(0.0, 1), rect(200.0, 2)])),
        ] {
            for (way, x, y) in [("in order", &a, &b), ("swapped", &b, &a)] {
                let blend = Lerp::new(x, y, (None, None));
                for (t, key) in [(0.001, x), (0.999, y)] {
                    let step = blend.at(t);
                    assert_eq!(step.appearance.stroke().unwrap().paint, key.appearance.stroke().unwrap().paint, "{name}, {way}, at {t}");
                    for (i, (got, own)) in step.path_data().unwrap().subpaths.iter().zip(&key.path_data().unwrap().subpaths).enumerate() {
                        let (got, own) = (got.segment(0), own.segment(0));
                        let way_on = (got.eval(0.1) - got.p0).normalize().dot((own.eval(0.1) - own.p0).normalize());
                        assert!(got.p0.distance(own.p0) < 1.0 && way_on > 0.9, "{name}, {way}, at {t}, contour {i}: {got:?} for {own:?}");
                    }
                }
            }
        }
    }

    /// The contours of a step start as in the key its stroke comes from: the nearer one in color,
    /// or the only one whose stroke draws and depends on the start. Its arrowheads stay at
    /// that key's end of an open contour picked to run the other way.
    #[test]
    fn contours_that_start_apart_follow_the_key_the_stroke_comes_from() {
        let rect = |x: f64, turn: usize| {
            let mut sp = shapes::rectangle(Rect::new(x, 0.0, x + 90.0, 40.0)).subpaths[0].clone();
            sp.anchors.rotate_left(turn);
            sp
        };
        let line = || SubPath::polyline(&[Point::new(0.0, 90.0), Point::new(50.0, 90.0)], false);
        let dashed = |subpaths: Vec<SubPath>, paint: Paint| {
            let mut ap = Appearance::basic(Paint::None, paint, 2.0);
            ap.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![14.0, 9.0], offset: 0.0, align_corners: false });
            Node::path(NodeId(1), PathData::new(subpaths), ap)
        };
        let first = |n: &Node| n.path_data().unwrap().subpaths.iter().map(|sp| sp.anchors[0].p).collect::<Vec<_>>();
        let black = || Paint::solid(Color::BLACK);
        for (name, paint, t, tc, from_b) in [
            ("shape near a, color near b", black(), 0.25, 0.75, true),
            ("shape near b, color near a", black(), 0.75, 0.25, false),
            ("only b has paint", Paint::None, 0.25, 0.25, true),
        ] {
            let a = dashed(vec![rect(0.0, 0), rect(200.0, 0)], paint);
            let b = dashed(vec![rect(0.0, 1), rect(200.0, 2)], black());
            let key = if from_b { &b } else { &a };
            assert_eq!(first(&Lerp::new(&a, &b, (None, None)).at_eased(t, tc)), first(key), "{name}");
        }
        // A solid stroke that both keys have does not need a start, so it does not choose one.
        let layered = |turns: [usize; 2], top: Paint| {
            let mut n = dashed(vec![rect(0.0, turns[0]), rect(200.0, turns[1])], top);
            n.appearance.items.insert(0, AppearanceItem::Stroke(StrokeLayer::new(black(), 6.0)));
            n
        };
        let (a, b) = (layered([0, 0], Paint::None), layered([1, 2], black()));
        assert_eq!(first(&Lerp::new(&a, &b, (None, None)).at(0.25)), first(&b), "a dashed stroke over a solid one");
        // Dashes that open out of a solid stroke are the dashed key's all the way.
        let mut solid = dashed(vec![rect(0.0, 0), rect(200.0, 0)], black());
        solid.appearance.stroke_mut().unwrap().dash = None;
        let b = dashed(vec![rect(0.0, 1), rect(200.0, 2)], black());
        assert_eq!(first(&Lerp::new(&solid, &b, (None, None)).at(0.25)), first(&b), "a solid stroke to a dashed one");
        assert_eq!(first(&Lerp::new(&b, &solid, (None, None)).at(0.75)), first(&b), "a dashed stroke to a solid one");
        // So are dashes that fade or grow in from a stroke that does not draw.
        for (name, opacity, width) in [("clear", 0.0, 2.0), ("no weight", 1.0, 0.0)] {
            let mut unseen = dashed(vec![rect(0.0, 0), rect(200.0, 0)], black());
            let stroke = unseen.appearance.stroke_mut().unwrap();
            (stroke.opacity, stroke.width) = (opacity, width);
            assert_eq!(first(&Lerp::new(&unseen, &b, (None, None)).at(0.25)), first(&b), "{name} to dashed");
            assert_eq!(first(&Lerp::new(&b, &unseen, (None, None)).at(0.75)), first(&b), "dashed to {name}");
        }
        // The line of `a` is picked at its far end, so it runs the other way to pair with `b`'s.
        let headed = || {
            let mut n = dashed(vec![rect(0.0, 0), line()], black());
            n.appearance.stroke_mut().unwrap().start_arrow = Some(Arrowhead::Triangle);
            n
        };
        let blend = Lerp::new(&headed(), &headed(), (Some(5), None));
        for (t, tc, head, tail) in [(0.1, 0.9, 45.0, 5.0), (0.1, 0.1, 5.0, 45.0), (0.9, 0.1, 45.0, 5.0)] {
            let step = blend.at_eased(t, tc);
            let sp = step.path_data().unwrap().subpaths.iter().find(|sp| !sp.closed).unwrap();
            let ends = [sp.anchors[0].p.x, sp.anchors[1].p.x];
            assert!((ends[0] - head).abs() < 1e-9 && (ends[1] - tail).abs() < 1e-9, "shape at {t}, color at {tc}: {ends:?}");
        }
        // At an exact key, contours that gain anchors still start where the stroke's key starts them.
        let disk = |x: f64| Rect::new(x - 100.0, -100.0, x + 100.0, 100.0);
        let pies = [shapes::ellipse_pie(disk(0.0), 45.0, 225.0), shapes::ellipse_pie(disk(300.0), 80.0, 260.0)];
        let circles = [shapes::ellipse(disk(0.0)), shapes::ellipse(disk(300.0))];
        let [a, b] = [pies, circles].map(|paths| dashed(paths.map(|p| p.subpaths[0].clone()).to_vec(), black()));
        let blend = Lerp::new(&a, &b, (None, None));
        let (made, drawn) = (first(&blend.at_eased(1.0, 0.25)), first(&blend.at_eased(0.999, 0.25)));
        assert!(made.iter().zip(&drawn).all(|(p, q)| p.distance(*q) < 1.0), "{made:?} for {drawn:?}");
    }

    /// The hole of a filled ring stays open where a step has the first key's nonzero fill rule and
    /// the second key's stroke, whose contours both run the same way.
    #[test]
    fn a_stroke_from_the_other_key_does_not_close_a_hole() {
        let ring = |turn: usize, hole_back: bool, rule: FillRule| {
            let sub = |r: Rect| shapes::rectangle(r).subpaths[0].clone();
            let (mut outline, mut hole) = (sub(Rect::new(0.0, 0.0, 90.0, 60.0)), sub(Rect::new(20.0, 20.0, 50.0, 40.0)));
            outline.anchors.rotate_left(turn);
            if hole_back {
                hole.reverse();
            }
            let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 2.0);
            ap.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![14.0, 9.0], offset: 0.0, align_corners: false });
            let mut n = Node::path(NodeId(1), PathData::new(vec![outline, hole]), ap);
            if let NodeKind::Path { rule: own, .. } = &mut n.kind {
                *own = rule;
            }
            n
        };
        let runs_alike = |n: &Node| {
            let subpaths = &n.path_data().unwrap().subpaths;
            (subpaths[0].area() > 0.0) == (subpaths[1].area() > 0.0)
        };
        let (a, b) = (ring(0, true, FillRule::NonZero), ring(1, false, FillRule::EvenOdd));
        let blend = Lerp::new(&a, &b, (None, None));
        assert!(!runs_alike(&blend.at_eased(0.25, 0.75)), "the nonzero rule needs the hole to run back");
        assert!(runs_alike(&blend.at_eased(0.75, 0.75)), "the second key's contours run its way");
        let blend = Lerp::new(&b, &a, (None, None));
        assert!(!runs_alike(&blend.at_eased(0.75, 0.25)), "the second key's nonzero rule needs its hole to run back");
        // A fill that draws nothing leaves the directions to the stroke.
        let [a, b] = [a, b].map(|mut n| {
            n.appearance.fill_mut().unwrap().opacity = 0.0;
            n
        });
        assert!(runs_alike(&Lerp::new(&a, &b, (None, None)).at_eased(0.25, 0.75)), "a clear fill");
        // So does an exact key whose contours gained anchors, with the other key's stroke.
        let filled = |paths: [PathData; 2], hole_back: bool, rule: FillRule| {
            let [outline, mut hole] = paths.map(|p| p.subpaths[0].clone());
            if hole_back {
                reverse_closed(&mut hole);
            }
            let mut ap = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 2.0);
            ap.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![14.0, 9.0], offset: 0.0, align_corners: false });
            let mut n = Node::path(NodeId(1), PathData::new(vec![outline, hole]), ap);
            if let NodeKind::Path { rule: own, .. } = &mut n.kind {
                *own = rule;
            }
            n
        };
        let (outer, inner) = (Rect::new(-100.0, -100.0, 100.0, 100.0), Rect::new(-40.0, -40.0, 40.0, 40.0));
        let a = filled([shapes::ellipse_pie(outer, 45.0, 225.0), shapes::ellipse_pie(inner, 80.0, 260.0)], false, FillRule::EvenOdd);
        let b = filled([shapes::ellipse(outer), shapes::ellipse(inner)], true, FillRule::NonZero);
        let blend = Lerp::new(&a, &b, (None, None));
        let Shape::Path { pair, .. } = &blend.shape else { panic!("a path blend") };
        assert!(!pair.split_endpoints.is_empty(), "the contours gain anchors");
        assert!(!runs_alike(&blend.at_eased(1.0, 0.25)), "the exact key's hole runs back");
        // Without a fill, the exact key's contours run as the stroke's key runs them.
        let unfilled = |mut n: Node| {
            n.appearance.fill_mut().unwrap().paint = Paint::None;
            n
        };
        let blend = Lerp::new(&unfilled(a), &unfilled(b), (None, None));
        assert_eq!(runs_alike(&blend.at_eased(1.0, 0.25)), runs_alike(&blend.at_eased(0.999, 0.25)), "the stroke runs on");
    }

    /// A blend read back from a native file keeps its stored splits, also when its keys would now
    /// be split elsewhere.
    #[test]
    fn stored_splits_read_back_from_a_native_file_draw_the_same_step() {
        let (keys, slanted) = (hexagon_and_square_keys(0.0), hexagon_and_square_keys(0.3));
        let spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        let read: BlendSpec = serde_json::from_str(&serde_json::to_string(&spec).unwrap()).unwrap();
        assert_eq!(read, spec);
        assert_eq!(middle_step(&slanted, &read), middle_step(&slanted, &spec));
        assert_ne!(middle_step(&slanted, &read), middle_step(&slanted, &BlendSpec::default()));
    }

    /// Stored matches go with the two keys they were made for. With the first two of four keys
    /// gone, the remaining pair, whose anchor counts are the first pair's, does not take the first
    /// pair's matches. A copy of the blend names its own keys in its matches.
    #[test]
    fn stored_matches_follow_their_keys() {
        let keys = star_and_circle_keys(0.0, Affine::IDENTITY);
        let again = |k: &Arc<Node>, id| Arc::new(Node { id: NodeId(id), ..(**k).clone() });
        let four = vec![again(&keys[0], 101), again(&keys[1], 102), again(&keys[0], 103), again(&keys[1], 104)];
        let fresh = blend_matches(&four, &BlendSpec::default());
        assert_eq!(fresh[0].contours[0].anchors, fresh[2].contours[0].anchors);
        let mut odd = fresh.clone();
        let first = &mut odd[0].contours[0];
        first.start = (first.start + 3) % 10;
        let spec = BlendSpec { matches: odd.clone(), ..Default::default() };
        assert_eq!(blend_matches(&four, &spec), odd, "each pair keeps its own match");
        let rest = blend_matches(&four[2..], &spec);
        assert_eq!(rest, fresh[2..].to_vec(), "the remaining pair keeps its own match, not the first pair's");
        let blend = Node::new(NodeId(9), NodeKind::Blend { children: four.clone(), spec: Box::new(spec) });
        let copy = crate::Document::new(612.0, 792.0).reid(&blend);
        let NodeKind::Blend { children, spec } = &copy.kind else { panic!("not a blend") };
        assert!(children.iter().all(|c| four.iter().all(|k| k.id != c.id)), "the copy's keys have new ids");
        let names: Vec<[NodeId; 2]> = spec.matches.iter().map(|p| p.keys).collect();
        assert_eq!(names, children.windows(2).map(|w| [w[0].id, w[1].id]).collect::<Vec<_>>());
        assert_eq!(blend_matches(children, spec)[0].contours, odd[0].contours, "the copy keeps the matches");
    }

    /// Two keys with two contours each: two stars in the first and two circles in the second.
    fn two_contour_keys() -> Vec<Arc<Node>> {
        let both = |a: &Arc<Node>, b: &Arc<Node>, id: u64| {
            let mut path = a.path_data().cloned().unwrap_or_default();
            path.subpaths.extend(b.path_data().map(|p| p.subpaths.clone()).unwrap_or_default());
            Arc::new(Node::path(NodeId(id), path, Appearance::default_art()))
        };
        let near = star_and_circle_keys(0.0, Affine::IDENTITY);
        let far = star_and_circle_keys(0.0, Affine::translate((900.0, 0.0)));
        vec![both(&near[0], &far[0], 1), both(&near[1], &far[1], 2)]
    }

    /// A contour that shrinks to a point without losing anchors still occupies its place in the
    /// layout. The next contour can keep its match.
    #[test]
    fn stored_matches_follow_their_contours() {
        let keys = two_contour_keys();
        let fresh = blend_matches(&keys, &BlendSpec::default());
        assert_eq!(fresh[0].contours.iter().map(|m| (m.contour, m.anchors)).collect::<Vec<_>>(), [(0, [10, 4]), (1, [10, 4])]);
        let mut odd = fresh.clone();
        let second = &mut odd[0].contours[1];
        second.start = (second.start + 3) % 10;
        let spec = BlendSpec { matches: odd.clone(), ..Default::default() };
        let mut edited = keys.clone();
        let mut path = keys[1].path_data().cloned().unwrap_or_default();
        let p = path.subpaths[0].anchors[0].p;
        path.subpaths[0] = SubPath::new(vec![Anchor::corner(p); path.subpaths[0].anchors.len()], true);
        edited[1] = Arc::new(Node::path(NodeId(2), path, Appearance::default_art()));
        let kept = blend_matches(&edited, &spec);
        assert_eq!(kept[0].contours.len(), 1, "only the second pair of contours is matched");
        assert_eq!(kept[0].contours[0], odd[0].contours[1], "the second pair keeps its own match");
    }

    /// Deleting the first contour from one key invalidates the pair's matches even when the
    /// contour that moves into its place has the same anchor count.
    #[test]
    fn deleting_a_contour_matches_the_whole_key_pair_again() {
        let keys = two_contour_compound_keys();
        let mut edited = keys.clone();
        Arc::make_mut(&mut edited[1]).children_mut().unwrap().remove(0);
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let fresh = blend_matches(&edited, &plain);
        let mut spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        let first = &mut spec.matches[0].contours[0];
        assert_eq!(first.anchors, fresh[0].contours[0].anchors);
        first.start = (fresh[0].contours[0].start + 1) % 10;
        assert_eq!(fresh[0].layout, [[10, 4], [10, 0]], "the unmatched pair contributes to the layout");
        assert_eq!(blend_matches(&edited, &spec), fresh);
        assert_eq!(blend_expand(&edited, &spec), blend_expand(&edited, &plain));
    }

    /// [`two_contour_keys`] as compound paths of one member per contour.
    fn two_contour_compound_keys() -> Vec<Arc<Node>> {
        two_contour_keys()
            .into_iter()
            .map(|key| {
                let children = key
                    .path_data()
                    .unwrap()
                    .subpaths
                    .iter()
                    .enumerate()
                    .map(|(i, contour)| {
                        let id = NodeId(key.id.0 * 10 + i as u64);
                        Arc::new(Node::path(id, PathData::single(contour.clone()), Appearance::default_art()))
                    })
                    .collect();
                Arc::new(Node::new(key.id, NodeKind::Compound { children, rule: FillRule::NonZero }))
            })
            .collect()
    }

    /// Swapping the two circles of a compound key keeps the layout (both have 4 anchors), but
    /// each pair of contours now pairs a star with the other circle, so the pair of keys is
    /// matched again.
    #[test]
    fn swapping_compound_members_matches_the_key_pair_again() {
        let keys = two_contour_compound_keys();
        let mut edited = keys.clone();
        Arc::make_mut(&mut edited[1]).children_mut().unwrap().swap(0, 1);
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let fresh = blend_matches(&edited, &plain);
        let mut spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        assert_eq!(spec.matches[0].layout, fresh[0].layout);
        for (old, best) in spec.matches[0].contours.iter_mut().zip(&fresh[0].contours) {
            old.start = (best.start + 1) % 10;
        }
        assert_eq!(blend_matches(&keys, &spec), spec.matches, "unswapped, the stored starts are kept");
        assert_eq!(blend_matches(&edited, &spec), fresh);
    }

    /// Reversing a key contour preserves its layout but changes the traversal used to match
    /// closed contours, so the blend recomputes both the splits and the start.
    #[test]
    fn a_winding_flip_matches_the_contour_again() {
        let keys = star_and_circle_keys(0.0, Affine::IDENTITY);
        let mut edited = keys.clone();
        reverse_closed(&mut Arc::make_mut(&mut edited[1]).path_data_mut().unwrap().subpaths[0]);
        let fresh = blend_matches(&edited, &BlendSpec::default());
        let mut spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        assert_eq!(spec.matches[0].layout, fresh[0].layout);
        let old = &mut spec.matches[0].contours[0];
        let best = &fresh[0].contours[0];
        assert_ne!(old.reversed, best.reversed);
        old.start = (best.start + 1) % 10;
        old.parts = if best.parts == [7, 1, 1, 1] { vec![1, 7, 1, 1] } else { vec![7, 1, 1, 1] };
        assert_eq!(blend_matches(&edited, &spec), fresh);
        assert_eq!(middle_step(&edited, &spec), middle_step(&edited, &BlendSpec::default()));
    }

    /// Editing an open contour can change the endpoint it folds from while leaving the layout
    /// and winding normalization alone. Recompute its start and splits for the new fold.
    #[test]
    fn a_fold_direction_change_matches_the_contour_again() {
        check_fold_direction_change(false);
    }

    #[test]
    fn a_second_key_fold_direction_change_matches_the_contour_again() {
        check_fold_direction_change(true);
    }

    fn check_fold_direction_change(open_second: bool) {
        let open = |first, last| {
            let points = [Point::new(first, 0.0), Point::new(40.0, 50.0), Point::new(last, 0.0)];
            Arc::new(Node::path(NodeId(1), PathData::single(SubPath::polyline(&points, false)), Appearance::default_art()))
        };
        let points = [Point::new(0.0, 0.0), Point::new(50.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)];
        let closed = Arc::new(Node::path(NodeId(2), PathData::single(SubPath::polyline(&points, true)), Appearance::default_art()));
        let mut keys = [open(0.0, 100.0), closed.clone()];
        let mut edited = [open(100.0, 0.0), closed];
        if open_second {
            keys.swap(0, 1);
            edited.swap(0, 1);
        }
        let plain = BlendSpec::default();
        let fresh = blend_matches(&edited, &plain);
        let mut spec = BlendSpec { matches: blend_matches(&keys, &plain), ..Default::default() };
        assert_eq!(spec.matches[0].layout, fresh[0].layout);
        let old = &mut spec.matches[0].contours[0];
        let best = &fresh[0].contours[0];
        assert_eq!((old.anchors, old.reversed), (best.anchors, best.reversed));
        let fold: fn(bool) -> BlendFold = if open_second { BlendFold::Second } else { BlendFold::First };
        assert_eq!((old.fold, best.fold), (Some(fold(false)), Some(fold(true))));
        old.start = (best.start + 1) % best.anchors[0].max(best.anchors[1]);
        old.parts = if best.parts == [2, 1, 1, 1] { vec![1, 2, 1, 1] } else { vec![2, 1, 1, 1] };
        assert_eq!(blend_matches(&edited, &spec), fresh);
        assert_eq!(middle_step(&edited, &spec), middle_step(&edited, &plain));
    }

    /// Swapping equal-count group members rematches the entire key pair, including a member
    /// that stayed in place. A copy of the original blend keeps the matches for its own members.
    #[test]
    fn swapping_group_members_matches_the_whole_key_pair_again() {
        let paths = star_and_circle_keys(0.0, Affine::IDENTITY);
        let group = |side: usize| {
            let children = (0..3)
                .map(|i| {
                    let mut path = (*paths[side]).clone();
                    path.id = NodeId(10 * (side as u64 + 1) + i);
                    path.transform(Affine::translate((i as f64 * 900.0, 0.0)), false);
                    Arc::new(path)
                })
                .collect();
            Arc::new(Node::group(paths[side].id, children))
        };
        let keys = vec![group(0), group(1)];
        let mut edited = keys.clone();
        Arc::make_mut(&mut edited[1]).children_mut().unwrap().swap(0, 1);
        let plain = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let fresh = blend_matches(&edited, &plain);
        let mut spec = BlendSpec { matches: blend_matches(&keys, &plain), ..plain.clone() };
        assert_eq!(spec.matches[0].layout, fresh[0].layout);
        for (old, best) in spec.matches[0].contours.iter_mut().zip(&fresh[0].contours) {
            old.start = (best.start + 1) % old.anchors[0].max(old.anchors[1]);
        }
        assert_eq!(blend_matches(&keys, &spec), spec.matches);
        assert_eq!(blend_matches(&edited, &spec), fresh);
        assert_eq!(blend_expand(&edited, &spec), blend_expand(&edited, &plain));

        let blend = Node::new(NodeId(9), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        let copy = crate::Document::new(612.0, 792.0).reid(&blend);
        let NodeKind::Blend { children, spec } = &copy.kind else { panic!("not a blend") };
        assert_eq!(blend_matches(children, spec), spec.matches);
    }

    /// Indexing supports direct lookups in both key orders and preserves the first stored entry
    /// if a file contains duplicate pairs.
    #[test]
    fn stored_matches_are_indexed_by_ordered_keys() {
        let keys = star_and_circle_keys(0.0, Affine::IDENTITY);
        let mut spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        let mut duplicate = spec.matches[0].clone();
        duplicate.contours[0].start = (duplicate.contours[0].start + 1) % 10;
        spec.matches.push(duplicate);
        let reversed_keys = [keys[1].clone(), keys[0].clone()];
        spec.matches.extend(blend_matches(&reversed_keys, &BlendSpec::default()));
        assert_eq!(stored_matches(&keys, &spec)(0), Some(&spec.matches[0]));
        assert_eq!(stored_matches(&reversed_keys, &spec)(0), Some(&spec.matches[2]));
    }

    /// Out-of-order contours with the same counts and winding keep their own stored matches.
    #[test]
    fn stored_matches_are_indexed_by_contour() {
        let matched = |contour, start| BlendMatch {
            contour,
            picked: [None; 2],
            anchors: [4, 4],
            start,
            reversed: false,
            winding: Some([1, 1]),
            fold: None,
            parts: vec![],
            splits: Default::default(),
        };
        let contours = vec![matched(1, 3), matched(0, 2), matched(1, 1)];
        let pair = BlendPairMatches { keys: [NodeId(1), NodeId(2)], layout: vec![[4, 4]; 2], members: vec![], contours };
        let matcher = Matcher::with_stored(&pair.contours);
        assert_eq!(matcher.next(0, [None; 2], [4, 4], [1, 1], false, None), Some(&pair.contours[1]));
        assert_eq!(matcher.next(1, [None; 2], [4, 4], [1, 1], false, None), Some(&pair.contours[0]));
    }

    /// Turning the star a fifth of a turn keeps its anchor count, and the blend keeps the start it
    /// was made with though another start now matches better.
    #[test]
    fn a_key_edit_that_keeps_the_anchor_counts_keeps_the_start_match() {
        let keys = star_and_circle_keys(0.0, Affine::IDENTITY);
        let spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        let mut edited = keys.clone();
        edited[0] = star_and_circle_keys(PI / 5.0, Affine::IDENTITY)[0].clone();
        let fresh = blend_matches(&edited, &BlendSpec::default());
        assert_ne!(fresh, spec.matches, "the turned star matches best from another start");
        assert_eq!(blend_matches(&edited, &spec), spec.matches);
        let (kept, best) = (middle_step(&edited, &spec), middle_step(&edited, &BlendSpec::default()));
        assert!(
            kept.subpaths[0].anchors.iter().zip(&best.subpaths[0].anchors).any(|(k, b)| (k.p - b.p).hypot() > 1.0),
            "the stored start draws its own step"
        );
    }

    /// An anchor added to the circle changes its anchor count: the stored match no longer applies
    /// and the start is matched again, as for a blend that stores none.
    #[test]
    fn an_added_anchor_matches_the_start_again() {
        let keys = star_and_circle_keys(0.0, Affine::IDENTITY);
        let mut spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        spec.matches[0].contours[0].start = 7;
        let mut edited = keys.clone();
        let mut circle = keys[1].path_data().unwrap().clone();
        circle.subpaths[0].insert_anchor(0, 0.5);
        edited[1] = Arc::new(Node::path(NodeId(2), circle, Appearance::default_art()));
        let fresh = blend_matches(&edited, &BlendSpec::default());
        assert_eq!(fresh[0].contours[0].anchors, [10, 5]);
        assert_ne!(fresh[0].contours[0].start, 7, "the stale start is not the best one");
        assert_eq!(blend_matches(&edited, &spec), fresh);
        assert_eq!(middle_step(&edited, &spec), middle_step(&edited, &BlendSpec::default()));
        // With the counts the match records, the same stale start is used.
        assert_eq!(blend_matches(&keys, &spec)[0].contours[0].start, 7);
    }

    #[test]
    fn reversing_both_closed_keys_matches_the_start_again() {
        let mut keys = star_and_circle_keys(17f64.to_radians(), Affine::IDENTITY);
        Arc::make_mut(&mut keys[0]).path_data_mut().unwrap().subpaths[0].anchors[0].p.x += 40.0;
        let plain = BlendSpec::default();
        let mut spec = BlendSpec { matches: blend_matches(&keys, &plain), ..Default::default() };
        let reversed: Vec<_> = keys
            .iter()
            .map(|key| {
                let mut path = key.path_data().unwrap().clone();
                path.subpaths[0].reverse();
                Arc::new(Node::path(key.id, path, Appearance::default_art()))
            })
            .collect();
        let fresh = blend_matches(&reversed, &plain);
        let original = &mut spec.matches[0].contours[0];
        let rematched = &fresh[0].contours[0];
        assert_eq!(original.reversed, rematched.reversed, "relative winding is unchanged");
        assert_ne!(original.anchors[0], original.anchors[1]);
        // Give the old winding a valid start that differs from the fresh one after reversal.
        original.start = (rematched.start + 1) % original.anchors[0].max(original.anchors[1]);
        assert_eq!(middle_step(&reversed, &spec), middle_step(&reversed, &plain));
        assert_eq!(blend_matches(&reversed, &spec), fresh);
    }

    /// A stored start past the grown contour's last anchor is not used.
    #[test]
    fn a_stored_start_out_of_range_is_matched_again() {
        let keys = star_and_circle_keys(0.0, Affine::IDENTITY);
        let fresh = blend_matches(&keys, &BlendSpec::default());
        let mut spec = BlendSpec { matches: fresh.clone(), ..Default::default() };
        let stored = &mut spec.matches[0].contours[0];
        stored.start = 10 + stored.splits[0].len() as u32;
        assert_eq!(blend_matches(&keys, &spec), fresh);
    }

    /// Matches are kept in a native file, read leniently, and left out when there are none.
    #[test]
    fn blend_matches_read_back_from_a_native_file() {
        let pair = |keys, layout, contours| BlendPairMatches { keys, layout, members: vec![], contours };
        let matched = BlendMatch {
            contour: 1,
            picked: [None, Some(2)],
            anchors: [10, 4],
            start: 7,
            reversed: true,
            winding: Some([1, -1]),
            fold: None,
            parts: vec![3, 2, 3, 2],
            splits: [vec![], vec![BlendSplit { segment: 1, at: 0.1 + 0.2 }, BlendSplit { segment: 3, at: 1.0 }]],
        };
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(5),
            matches: vec![pair([NodeId(1), NodeId(2)], vec![[2, 2]], vec![]), pair([NodeId(2), NodeId(3)], vec![[2, 2], [10, 4]], vec![matched])],
            ..Default::default()
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(serde_json::from_value::<BlendSpec>(json.clone()).unwrap(), spec);
        assert!(serde_json::to_value(BlendSpec::default()).unwrap().get("matches").is_none());
        let mut legacy = json.clone();
        legacy["matches"][1].as_object_mut().unwrap().remove("layout");
        legacy["matches"][1]["contours"][0].as_object_mut().unwrap().remove("reversed");
        assert!(legacy["matches"][1]["contours"][0].as_object_mut().unwrap().remove("splits").is_some());
        let read = serde_json::from_value::<BlendSpec>(legacy).unwrap();
        assert!(read.matches[1].contours[0].splits.iter().all(Vec::is_empty));
        assert!(read.matches[1].layout.is_empty());
        assert!(!read.matches[1].contours[0].reversed);
        assert_eq!(read.matches[1].contours[0].winding, Some([1, -1]));
        assert!(read.matches[1].members.is_empty());
        assert!(read.matches[1].contours[0].fold.is_none());
        let mut bad = json;
        bad["matches"] = serde_json::json!([{ "keys": [1, 2], "contours": [{ "anchors": [1], "start": "x" }] }]);
        let read = serde_json::from_value::<BlendSpec>(bad).unwrap();
        assert!(read.matches.is_empty());
        assert_eq!(read.spacing, BlendSpacing::Steps(5), "the rest of the blend still reads");
    }

    #[test]
    fn a_native_blend_keeps_valid_pairs_alongside_malformed_matches() {
        let mut keys = triangle_blend_keys();
        let mut third = (*keys[0]).clone();
        third.id = NodeId(3);
        keys.push(Arc::new(third));
        let spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        assert_eq!(spec.matches.len(), 2);
        let mut json = serde_json::to_value(&spec).unwrap();
        json["matches"][1]["contours"][0]["start"] = serde_json::json!("x");
        let read = serde_json::from_value::<BlendSpec>(json).unwrap();
        assert_eq!(read.matches, spec.matches[..1]);

        let mut json = serde_json::to_value(&spec).unwrap();
        json["matches"] = serde_json::json!({});
        assert!(serde_json::from_value::<BlendSpec>(json).unwrap().matches.is_empty());
    }

    #[test]
    fn ambiguous_keys_ignore_an_incomplete_match_list() {
        let keys: Vec<_> = [0.0, 20.0, 40.0]
            .into_iter()
            .map(|x| Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art())))
            .collect();
        let plain = BlendSpec::default();
        let fresh = blend_matches(&keys, &plain);
        assert_eq!(fresh.len(), 2);
        let mut spec = BlendSpec { matches: fresh.clone(), ..plain.clone() };
        spec.matches[0].contours[0].start = (fresh[0].contours[0].start + 1) % 4;
        spec.matches[1].contours[0].start = (fresh[1].contours[0].start + 2) % 4;
        assert_eq!(blend_matches(&keys, &spec), spec.matches);

        spec.matches.remove(1);
        assert_eq!(blend_matches(&keys, &spec), fresh);
    }

    #[test]
    fn remapping_ambiguous_keys_discards_an_incomplete_match_list() {
        let keys: Vec<_> = [1, 2, 1, 2]
            .into_iter()
            .enumerate()
            .map(|(i, id)| {
                let x = i as f64 * 20.0;
                Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()))
            })
            .collect();
        let mut spec = BlendSpec { matches: blend_matches(&keys, &BlendSpec::default()), ..Default::default() };
        assert_eq!(spec.matches.len(), 3);
        spec.matches.truncate(1);
        assert_eq!(spec.matches[0].keys, [NodeId(1), NodeId(2)]);
        let mut blend = Node::new(NodeId(5), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        blend.remap_blend_child_ids(|node| {
            for (i, key) in node.children_mut().unwrap().iter_mut().enumerate() {
                Arc::make_mut(key).id = NodeId(10 + i as u64);
            }
        });
        let NodeKind::Blend { children, spec } = &blend.kind else { panic!("expected a blend") };
        assert_eq!(children.iter().map(|key| key.id).collect::<Vec<_>>(), [NodeId(10), NodeId(11), NodeId(12), NodeId(13)]);
        assert!(spec.matches.is_empty());
    }

    #[test]
    fn a_native_blend_without_drawn_winding_keeps_its_stored_start() {
        let keys = star_and_circle_keys(17f64.to_radians(), Affine::IDENTITY);
        let plain = BlendSpec::default();
        let mut spec = BlendSpec { matches: blend_matches(&keys, &plain), ..Default::default() };
        let stored = &mut spec.matches[0].contours[0];
        stored.start = (stored.start + 1) % stored.anchors[0].max(stored.anchors[1]);
        let mut json = serde_json::to_value(&spec).unwrap();
        json["matches"][0]["contours"][0].as_object_mut().unwrap().remove("winding");
        let read = serde_json::from_value::<BlendSpec>(json).unwrap();
        assert_ne!(middle_step(&keys, &spec), middle_step(&keys, &plain));
        assert_eq!(middle_step(&keys, &read), middle_step(&keys, &spec));
    }

    /// Keys without closed contours to match store no matches.
    #[test]
    fn open_keys_store_no_matches() {
        let line = |y| {
            Arc::new(Node::path(
                NodeId(1),
                PathData::single(SubPath::polyline(&[Point::new(0.0, y), Point::new(100.0, y)], false)),
                Appearance::default_art(),
            ))
        };
        assert!(blend_matches(&[line(0.0), line(50.0)], &BlendSpec::default()).is_empty());
    }

    /// A square blended to the same square turned 45 degrees matches two starts equally well.
    /// The match does not change when both are scaled or moved, though the rounding of their
    /// anchors does.
    #[test]
    fn equally_good_starts_pick_the_same_one_at_any_scale() {
        let square = SubPath::polyline(&[Point::new(-50.0, -50.0), Point::new(50.0, -50.0), Point::new(50.0, 50.0), Point::new(-50.0, 50.0)], true);
        let diamond = SubPath::polyline(&[Point::new(0.0, -70.7), Point::new(70.7, 0.0), Point::new(0.0, 70.7), Point::new(-70.7, 0.0)], true);
        let at = |k: f64, dx: f64| {
            let xf = Affine::translate((dx, 3.0 * dx)) * Affine::scale(k);
            let (mut a, mut b) = (square.clone(), diamond.clone());
            for an in a.anchors.iter_mut().chain(b.anchors.iter_mut()) {
                *an = an.transform(xf);
            }
            best_rotation(&a, &b)
        };
        let want = at(1.0, 0.0);
        assert_eq!(want, 0, "rotation 0 wins the tie with rotation 3");
        for i in 0..200 {
            let (k, dx) = (0.013 + i as f64 * 0.173, i as f64 * 13.7 - 900.0);
            assert_eq!(at(k, dx), want, "scale {k}, moved {dx}");
        }
    }

    /// A contour of 1,201 anchors, where only every third rotation is tried before refining,
    /// matched to itself started 7 anchors on: the refinement finds the rotation between the tried
    /// ones.
    #[test]
    fn a_long_contour_finds_a_rotation_between_the_ones_tried_first() {
        let n = 1201;
        let pts: Vec<Point> = (0..n)
            .map(|i| {
                let a = i as f64 * 2.0 * PI / n as f64;
                let r = 100.0 + 30.0 * (3.0 * a).sin() + 10.0 * (5.0 * a).cos();
                Point::new(r * a.cos(), r * a.sin())
            })
            .collect();
        let a = SubPath::polyline(&pts, true);
        let mut b = a.clone();
        b.anchors.rotate_left(n - 7);
        assert_eq!(best_rotation(&a, &b), 7);
    }

    /// Segments 100, 100.000075 and 100.00015 long: the second is the first within the tie
    /// tolerance of the longest, so it takes the new anchor, though it is not within it of the first.
    #[test]
    fn the_new_anchor_goes_to_the_first_segment_tied_with_the_longest() {
        let xs = [0.0, 100.0, 200.000075, 300.000225];
        let mut sp = SubPath::polyline(&xs.map(|x| Point::new(x, 0.0)), false);
        grow(&mut sp, 5);
        let got: Vec<f64> = sp.anchors.iter().map(|a| a.p.x).collect();
        assert_eq!(got.len(), 5);
        assert!((got[2] - 150.0000375).abs() < 1e-3, "the second segment is split in half: {got:?}");
    }

    /// An infinite least value (a segment measured as infinitely long, negated) goes to the first
    /// value equal to it, not to every finite value.
    #[test]
    fn the_first_infinite_minimum_wins() {
        assert_eq!(first_near_least(&[f64::NAN, -2.0, f64::NEG_INFINITY, 1.0, f64::NEG_INFINITY]), Some(2));
        assert_eq!(first_near_least(&[f64::INFINITY, 1.0]), Some(1));
    }

    /// Values that are all NaN have no least.
    #[test]
    fn all_nan_values_have_no_minimum() {
        assert_eq!(first_near_least(&[f64::NAN, f64::NAN]), None);
    }

    /// A curve whose two anchors sit on one point, with handles far apart, still splits into
    /// pieces of equal length when it grows.
    #[test]
    fn a_curve_with_coincident_anchors_and_long_handles_grows() {
        let p = Point::new(10.0, 10.0);
        let far = |dx: f64| Anchor { p, h_in: p + Vec2::new(dx, -4.0e6), h_out: p + Vec2::new(-dx, 4.0e6), kind: Default::default() };
        let mut sp = SubPath::new(vec![far(4.0e6), far(-4.0e6)], true);
        grow(&mut sp, 10);
        assert_eq!(sp.anchors.len(), 10);
        assert!(sp.anchors.iter().any(|a| (a.p - p).hypot() > 1.0e5), "the new anchors lie along the curve, away from its ends");
        let lengths: Vec<f64> = (0..sp.segment_count()).map(|i| sp.segment(i).arclen(1e-4)).collect();
        let mean = lengths.iter().sum::<f64>() / lengths.len() as f64;
        for length in lengths {
            assert!((length - mean).abs() <= 0.01 * mean, "piece length {length}, mean {mean}");
        }
    }

    /// Both new anchors go to the first segment when the second segment's measured length overflows.
    #[test]
    fn a_segment_with_overflowing_length_gets_no_new_anchors() {
        let mut sp = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(20.0, 0.0)], false);
        sp.anchors[1].h_out = Point::new(1.0e200, 0.0);
        sp.anchors[2].h_in = Point::new(-1.0e200, 0.0);
        assert_eq!(segment_length(sp.segment(1)), f64::INFINITY);

        grow(&mut sp, 5);

        assert_eq!(sp.anchors.len(), 5);
        for anchor in sp.anchors.iter().skip(1).take(2) {
            assert!(anchor.p.x > 0.0 && anchor.p.x < 10.0, "new anchor at x = {}", anchor.p.x);
        }
    }

    /// An open line with a far handle its segments do not use still grows at thirds: that handle
    /// does not set how accurately the line is measured.
    #[test]
    fn an_unused_far_handle_does_not_move_the_new_anchors() {
        let mut sp = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false);
        sp.anchors[0].h_in = Point::new(1.0e9, 0.0);
        grow(&mut sp, 4);
        let xs: Vec<f64> = sp.anchors.iter().map(|a| a.p.x).collect();
        assert_eq!(xs.len(), 4);
        for (x, want) in xs.iter().zip([0.0, 10.0 / 3.0, 20.0 / 3.0, 10.0]) {
            assert!((x - want).abs() < 1e-6, "anchors at thirds: {xs:?}");
        }
    }

    /// A segment too short, or too long, for a fraction of its length to be a normal number is
    /// measured to a positive accuracy: kurbo never meets an accuracy of 0 and subdivides to its
    /// depth limit. Others are measured in proportion to their size.
    #[test]
    fn segments_are_measured_to_a_positive_accuracy() {
        let line = |s: f64| CubicBez::new((0.0, 0.0), (s, 0.0), (2.0 * s, 0.0), (3.0 * s, 0.0));
        for s in [1.0e-310, 0.0, f64::INFINITY] {
            let acc = arclen_accuracy(line(s));
            assert!(acc.is_normal(), "{s}: {acc}");
        }
        assert!((arclen_accuracy(line(7.0)) / arclen_accuracy(line(1.0)) - 7.0).abs() < 1e-9);
    }

    /// An open line grown to more anchors gets them at equal spacing (halving the longest segment
    /// gave 100, 150, 175, 200).
    #[test]
    fn grown_line_spaces_its_new_anchors_evenly() {
        let mut sp = SubPath::polyline(&[Point::new(0.0, 100.0), Point::new(0.0, 200.0)], false);
        grow(&mut sp, 4);
        let ys: Vec<f64> = sp.anchors.iter().map(|a| a.p.y).collect();
        assert_eq!(ys.len(), 4);
        for (y, want) in ys.iter().zip([100.0, 100.0 + 100.0 / 3.0, 100.0 + 200.0 / 3.0, 200.0]) {
            assert!((y - want).abs() < 1e-3, "anchors at thirds: {ys:?}");
        }
    }

    /// A line whose ends lie equally near the start of the closed shape it blends to gives the
    /// same steps whichever way it was drawn.
    #[test]
    fn a_line_with_ends_equally_near_the_closed_start_blends_alike_either_way() {
        let triangle = PathData::single(SubPath::polyline(&[Point::new(0.0, -100.0), Point::new(100.0, 100.0), Point::new(-100.0, 100.0)], true));
        let line = |x0: f64, x1: f64| PathData::single(SubPath::polyline(&[Point::new(x0, 0.0), Point::new(x1, 0.0)], false));
        let sorted = |p: PathData| {
            let mut v: Vec<(i64, i64)> = p.subpaths[0].anchors.iter().map(|a| ((a.p.x * 1e6).round() as i64, (a.p.y * 1e6).round() as i64)).collect();
            v.sort_unstable();
            v
        };
        let right = PathPair::new(&triangle, &line(-100.0, 100.0), (None, None)).at(0.5);
        let left = PathPair::new(&triangle, &line(100.0, -100.0), (None, None)).at(0.5);
        assert_eq!(sorted(right), sorted(left), "the line's direction does not change the steps");
    }

    /// An open subpath of many anchors, run along itself and back, can outgrow the closed one it
    /// pairs with by more than `grow` adds: every step still holds all of its anchors, the way
    /// back included.
    #[test]
    fn a_long_line_blended_to_a_square_keeps_its_way_back() {
        let square = shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
        let n = 10_600;
        let pts: Vec<Point> = (0..n).map(|i| Point::new(350.0, 100.0 + i as f64 / 100.0)).collect();
        let line = PathData::single(SubPath::polyline(&pts, false));
        let step = PathPair::new(&square, &line, (None, None)).at(0.5);
        let sp = &step.subpaths[0];
        assert!(sp.closed);
        assert_eq!(sp.anchors.len(), 2 * n - 2, "every anchor of the line out and back is in the step");
    }

    /// A Blend tool click on a line that is a later subpath starts the line there, though the
    /// other end lies nearer the closed shape's start.
    #[test]
    fn a_clicked_line_in_a_later_subpath_runs_from_the_click() {
        let square = |x0: f64, y0: f64| shapes::rectangle(Rect::new(x0, y0, x0 + 10.0, y0 + 10.0));
        let line = SubPath::polyline(&[Point::new(100.0, 0.0), Point::new(110.0, 0.0)], false);
        let a = PathData::new(square(0.0, 0.0).subpaths.into_iter().chain([line]).collect());
        let b = PathData::new(square(200.0, 0.0).subpaths.into_iter().chain(square(80.0, 20.0).subpaths).collect());
        // Anchor 5 is the line's second anchor, its end at x = 110.
        let first = PathPair::new(&a, &b, (Some(5), None)).at(0.0).subpaths[1].anchors[0].p;
        assert_eq!(first, Point::new(110.0, 0.0));
    }

    /// A closed path that is a single point, blended to an open line, takes the line's open ends:
    /// the line is not run out and back.
    #[test]
    fn a_closed_point_blended_to_a_line_stays_open() {
        let point = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(0.0, 0.0)], true));
        let line = PathData::single(SubPath::polyline(&[Point::new(100.0, 0.0), Point::new(110.0, 0.0)], false));
        let sp = &PathPair::new(&point, &line, (None, None)).at(0.5).subpaths[0];
        assert!(!sp.closed && sp.anchors.len() == 2, "{sp:?}");
    }

    /// A start past the first subpath's anchors starts a later subpath, of a path, of a compound
    /// path's later member or of a path in a group: anchor 4 is the second square's first.
    #[test]
    fn clicked_start_points_on_later_subpaths_pair_up() {
        let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let turned = |x: f64| {
            let mut s = square(x);
            s.subpaths[0].anchors.rotate_left(2);
            s
        };
        let two = |x: f64, second: PathData| PathData::new(square(x).subpaths.into_iter().chain(second.subpaths).collect());
        let (a, b) = (two(0.0, square(20.0)), two(100.0, turned(120.0)));
        let height = |p: &PathData| PathData::single(p.subpaths[1].clone()).bounds().unwrap().height();
        // Both second squares started at their anchor 0: opposite corners pair, the step is a point.
        assert!(height(&PathPair::new(&a, &b, (Some(4), Some(4))).at(0.5)) < 1e-6);
        // b's second square started at its first corner again: like corners pair.
        assert!((height(&PathPair::new(&a, &b, (Some(4), Some(6))).at(0.5)) - 10.0).abs() < 1e-6);
        // The first squares keep their own pairing either way.
        assert!(
            (PathData::single(PathPair::new(&a, &b, (Some(4), Some(4))).at(0.5).subpaths[0].clone()).bounds().unwrap().height() - 10.0).abs() < 1e-6
        );
        // The same through a compound path's second member and a group's second path.
        let leaf = |p: PathData| Arc::new(Node::path(NodeId(0), p, Appearance::default_art()));
        let compound = |x: f64, second: PathData| {
            Node::new(NodeId(0), NodeKind::Compound { children: vec![leaf(square(x)), leaf(second)], rule: FillRule::NonZero })
        };
        let group = |x: f64, second: PathData| Node::new(NodeId(0), NodeKind::Group { children: vec![leaf(square(x)), leaf(second)], clip: false });
        let second_height = |n: &Node| match &n.kind {
            NodeKind::Compound { children, .. } | NodeKind::Group { children, .. } => children[1].geometric_bounds().unwrap().height(),
            _ => panic!("not a compound path or group: {n:?}"),
        };
        for (a, b) in [(compound(0.0, square(20.0)), compound(100.0, turned(120.0))), (group(0.0, square(20.0)), group(100.0, turned(120.0)))] {
            assert_eq!(start_anchor_count(&a), 8);
            assert_eq!(start_point(&b, 6), Some(Point::new(120.0, 0.0)));
            assert!(second_height(&Lerp::new(&a, &b, (Some(4), Some(4))).at(0.5)) < 1e-6);
            assert!((second_height(&Lerp::new(&a, &b, (Some(4), Some(6))).at(0.5)) - 10.0).abs() < 1e-6);
        }
    }

    /// A live rectangle `w` by `h` at `(x, 0)` with every corner radius `r`.
    fn rounded(x: f64, w: f64, h: f64, r: f64) -> Node {
        let live =
            LiveShape::Rectangle { w, h, radii: [r; 4], kinds: [CornerKind::Round; 4], radii_relative: false, xf: Affine::translate((x, 0.0)) };
        let mut n = Node::path(NodeId(1), live.to_path(), Appearance::default());
        if let NodeKind::Path { live: l, .. } = &mut n.kind {
            *l = Some(Box::new(live));
        }
        n
    }

    /// The step's live radii, after checking that every curve of its outline is a circular arc of
    /// that radius about the matching corner center.
    fn round_step_radii(step: &Node) -> [f64; 4] {
        let Some(LiveShape::Rectangle { radii, .. }) = step.live_shape() else { panic!("a live rectangle step: {step:?}") };
        let r = radii[0];
        let b = step.path_data().and_then(|p| p.bounds()).unwrap_or_default();
        let centers = [(b.x0 + r, b.y0 + r), (b.x1 - r, b.y0 + r), (b.x1 - r, b.y1 - r), (b.x0 + r, b.y1 - r)].map(|(x, y)| Point::new(x, y));
        let path = step.path_data().map(|p| p.to_bezpath()).unwrap_or_default();
        let curves = path.segments().filter(|s| matches!(s, craft_geom::kurbo::PathSeg::Cubic(_))).count();
        assert_eq!(curves, if r > 1e-9 { 4 } else { 0 }, "one arc per corner: {path:?}");
        for seg in path.segments() {
            if let craft_geom::kurbo::PathSeg::Cubic(c) = seg {
                for u in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let p = c.eval(u);
                    let d = centers.iter().map(|q| (p - *q).hypot()).fold(f64::INFINITY, f64::min);
                    assert!((d - r).abs() < 0.01 * r.max(1.0), "{p:?} is {d} from its corner center, not {r}");
                }
            }
        }
        *radii
    }

    /// Steps between live rectangles are live rectangles whose corner radii lie between the keys'.
    #[test]
    fn steps_between_rounded_rectangles_keep_round_corners() {
        let blend = Lerp::new(&rounded(0.0, 100.0, 100.0, 10.0), &rounded(300.0, 200.0, 60.0, 30.0), (None, None));
        for r in round_step_radii(&blend.at(0.5)) {
            assert!((r - 20.0).abs() < 1e-9, "{r}");
        }
        let blend = Lerp::new(&rounded(0.0, 100.0, 100.0, 0.0), &rounded(300.0, 200.0, 60.0, 30.0), (None, None));
        for t in [0.25, 0.5, 0.75] {
            for r in round_step_radii(&blend.at(t)) {
                assert!((r - 30.0 * t).abs() < 1e-9, "{t}: {r}");
            }
        }
        // A radius too large for its rectangle counts as the radius it draws.
        let blend = Lerp::new(&rounded(0.0, 20.0, 20.0, 100.0), &rounded(300.0, 200.0, 200.0, 10.0), (None, None));
        for r in round_step_radii(&blend.at(0.5)) {
            assert!((r - 10.0).abs() < 1e-9, "{r}");
        }
        // Keys turned differently keep the anchor-by-anchor route.
        let mut turned = rounded(300.0, 200.0, 60.0, 30.0);
        turned.transform(Affine::rotate(0.5), false);
        assert!(matches!(Lerp::new(&rounded(0.0, 100.0, 100.0, 10.0), &turned, (None, None)).shape, Shape::Path { .. }));
        let mut a = rounded(0.0, 100.0, 100.0, 10.0);
        let mut b = rounded(300.0, 100.0, 100.0, 30.0);
        a.transform(Affine::rotate(30.0_f64.to_radians()), false);
        b.transform(Affine::rotate(390.0_f64.to_radians()), false);
        let blend = Lerp::new(&a, &b, (None, None));
        assert!(matches!(&blend.shape, Shape::LiveRect(_)));
        let step = blend.at(0.5);
        let Some(LiveShape::Rectangle { xf, .. }) = step.live_shape() else { panic!("a live rectangle step") };
        let Some(LiveShape::Rectangle { xf: first, .. }) = a.live_shape() else { panic!("a live rectangle key") };
        assert_eq!(xf.as_coeffs()[..4], first.as_coeffs()[..4]);
        for starts in [(Some(0), None), (None, Some(0))] {
            assert!(matches!(Lerp::new(&a, &b, starts).shape, Shape::Path { .. }));
        }
        b.transform(Affine::scale_non_uniform(-1.0, 1.0), false);
        assert!(matches!(Lerp::new(&a, &b, (None, None)).shape, Shape::Path { .. }));
        for scale in [1.0, 1e-200] {
            let mut a = rounded(0.0, 100.0, 100.0, 10.0);
            let mut b = rounded(300.0, 100.0, 100.0, 30.0);
            a.transform(Affine::scale_non_uniform(scale, scale * 1e-12), false);
            b.transform(Affine::scale_non_uniform(scale, -scale * 1e-12), false);
            assert!(matches!(Lerp::new(&a, &b, (None, None)).shape, Shape::Path { .. }));
        }
        // Keys whose corner kinds differ keep the anchor-by-anchor route.
        let mut kinds = [CornerKind::Round; 4];
        kinds[2] = CornerKind::InvertedRound;
        let live = LiveShape::Rectangle { w: 200.0, h: 60.0, radii: [30.0; 4], kinds, radii_relative: false, xf: Affine::translate((300.0, 0.0)) };
        let mut inverted = Node::path(NodeId(1), live.to_path(), Appearance::default());
        if let NodeKind::Path { live: l, .. } = &mut inverted.kind {
            *l = Some(Box::new(live));
        }
        let blend = Lerp::new(&rounded(0.0, 100.0, 100.0, 10.0), &inverted, (None, None));
        assert!(matches!(blend.shape, Shape::Path { .. }));
        // The last step is the inverted key's outline.
        assert_eq!(blend.at(1.0).path_data().and_then(|p| p.bounds()), inverted.path_data().and_then(|p| p.bounds()));
        // Each step keeps the fill rule of the key it is nearer.
        let mut a = rounded(0.0, 100.0, 100.0, 10.0);
        if let NodeKind::Path { rule, .. } = &mut a.kind {
            *rule = FillRule::EvenOdd;
        }
        let blend = Lerp::new(&a, &rounded(300.0, 200.0, 60.0, 30.0), (None, None));
        assert!(matches!(&blend.shape, Shape::LiveRect(_)));
        let rule = |n: &Node| match &n.kind {
            NodeKind::Path { rule, .. } => *rule,
            _ => panic!("a path step: {n:?}"),
        };
        assert_eq!(rule(&blend.at(0.25)), FillRule::EvenOdd);
        assert_eq!(rule(&blend.at(0.75)), FillRule::NonZero);
    }

    /// A step between two distorted images has its corners between the keys' corners.
    #[test]
    fn steps_between_distorted_images_have_corners_between_theirs() {
        let image = |q: [(f64, f64); 4]| {
            let im = crate::ImageObject {
                key: "k".into(),
                width: 10,
                height: 10,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut n = Node::new(NodeId(1), NodeKind::Image(Box::new(im)));
            n.set_image_corners(q.map(|(x, y)| Point::new(x, y))).unwrap();
            n
        };
        let a = image([(40.0, 0.0), (60.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        let b = image([(200.0, 0.0), (300.0, 0.0), (280.0, 100.0), (220.0, 100.0)]);
        let mid = Lerp::new(&a, &b, (None, None)).at(0.5);
        let want = [(120.0, 0.0), (180.0, 0.0), (190.0, 100.0), (110.0, 100.0)];
        let got = mid.image_corners().unwrap();
        for (g, (x, y)) in got.iter().zip(want) {
            assert!(g.distance(Point::new(x, y)) < 1e-9, "{got:?}");
        }
        // Toward a key flipped left to right, the middle step's corners would meet: each step
        // there keeps the nearer key's corners, whether that key is distorted or not.
        let flipped = image([(60.0, 0.0), (40.0, 0.0), (0.0, 100.0), (100.0, 100.0)]);
        let mirror = image([(100.0, 0.0), (0.0, 0.0), (0.0, 100.0), (100.0, 100.0)]);
        assert!(!mirror.is_distorted_image());
        for (b, t) in [(&flipped, 0.5), (&mirror, 0.5), (&mirror, 0.45)] {
            let got = Lerp::new(&a, b, (None, None)).at(t).image_corners().unwrap();
            let near = (if t < 0.5 { &a } else { b }).image_corners().unwrap();
            // test-lint: allow all-unguarded image_corners gives [Point; 4]
            assert!(got.iter().zip(near).all(|(g, w)| g.distance(w) < 1e-9), "{t}: {got:?} against {near:?}");
        }
        // Toward an image whose transform has no height, neither the step's corners nor the
        // nearer key's pass the check: the step is placed as that key is.
        let mut flat = image([(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]);
        let collapsed = Affine::new([-3.0, 0.0, 0.0, 0.0, 100.0, 0.0]);
        if let NodeKind::Image(im) = &mut flat.kind {
            im.xf = collapsed;
        }
        let step = Lerp::new(&a, &flat, (None, None)).at(0.5);
        let NodeKind::Image(im) = &step.kind else { panic!("an image") };
        assert_eq!(im.xf, collapsed);
        assert!(!step.is_distorted_image() && step.extras().image_quad.is_none());
    }

    fn key(x: f64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default()))
    }

    #[test]
    fn a_replaced_spine_gets_anchors_where_its_keys_sit() {
        let keys = vec![key(0.0), key(100.0), key(200.0)];
        let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(300.0, 50.0)], false));
        let spec = BlendSpec { spine: Some(line), ..Default::default() };
        let (path, anchors) = pin_spine(&keys, &spec).unwrap();
        assert_eq!(anchors, vec![0, 1, 2]);
        assert!((path.subpaths[0].anchors[1].p.x - 150.0).abs() < 1e-6, "the middle key sits halfway");
        // Pinned, each key's anchor follows it.
        let pinned = BlendSpec { spine: Some(path), key_anchors: vec![0, 1, 2], ..Default::default() };
        let (moved, _) = blend_spine(&[key(0.0), key(100.0), key(300.0)], &pinned).unwrap();
        assert_eq!(moved.subpaths[0].anchors[2].p, Point::new(305.0, 5.0));
    }

    #[test]
    fn a_blend_without_a_spine_has_a_layout_line_through_its_key_centers() {
        let at =
            |x: f64, y: f64| Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(x - 5.0, y - 5.0, x + 5.0, y + 5.0)), Appearance::default()));
        let line_of = |path: &PathData| path.subpaths.iter().flat_map(|s| s.anchors.iter().map(|a| a.p)).collect::<Vec<_>>();
        // A stored spine is ignored once the blend is made without one.
        let stored = PathData::single(SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(300.0, 50.0)], false));
        let spec = BlendSpec { no_spine: true, spine: Some(stored), ..Default::default() };
        for keys in [vec![at(10.0, 20.0), at(110.0, 20.0)], vec![at(10.0, 20.0), at(110.0, 20.0), at(110.0, 220.0), at(-40.0, 0.0)]] {
            assert!(blend_spine(&keys, &spec).is_none(), "still no spine");
            let line = blend_layout_line(&keys, &spec).unwrap();
            assert_eq!(line.subpaths.len(), 1);
            assert!(!line.subpaths[0].closed);
            let centers: Vec<Point> = keys.iter().map(|k| center_of(k)).collect();
            assert_eq!(line_of(&line), centers, "in key order");
        }
        // With a spine, the layout line is the spine.
        let keys = vec![key(0.0), key(100.0), key(300.0)];
        assert_eq!(blend_layout_line(&keys, &BlendSpec::default()), blend_spine(&keys, &BlendSpec::default()).map(|(p, _)| p));
        assert!(blend_layout_line(&keys[..1], &spec).is_none(), "one key");
    }

    #[test]
    fn steps_follow_a_bent_spine() {
        let keys = vec![key(0.0), key(100.0)];
        // A spine through the key centres bent up through (55, -95).
        let spine = PathData::single(SubPath::polyline(&[Point::new(5.0, 5.0), Point::new(55.0, -95.0), Point::new(105.0, 5.0)], false));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), spine: Some(spine), key_anchors: vec![0, 2], ..Default::default() };
        let out = blend_expand(&keys, &spec);
        let mid = out[1].geometric_bounds().unwrap().center();
        assert!(mid.distance(Point::new(55.0, -95.0)) < 1e-6, "{mid:?}");
        assert_eq!(out[0].geometric_bounds().unwrap().center(), Point::new(5.0, 5.0), "keys stay put");
    }

    #[test]
    fn orientations_follow_a_curved_spine_smoothly() {
        // A curved spine: from (0, 0) with handles (+50, +50) / (-50, -50) to (100, 0) with handles
        // (+50, -50) / (-50, +50) — the classic up-bow arc.
        let spine = PathData::single(SubPath::new(
            vec![Anchor::smooth(Point::new(0.0, 0.0), Point::new(50.0, 50.0)), Anchor::smooth(Point::new(100.0, 0.0), Point::new(50.0, -50.0))],
            false,
        ));
        let sp = Spine::new(&spine).unwrap();
        // Many steps along the bow: each step's tangent comes from the curve at its arc length,
        // not from a flattened chord — so the orientations must sweep the true angle, smoothly.
        let len = sp.length();
        let mut prev: Option<f64> = None;
        for i in 1..=200 {
            let (pt, ang) = sp.at_length(len * i as f64 / 201.0);
            if let Some(p) = prev {
                let step = (ang - p).abs().min(2.0 * std::f64::consts::PI - (ang - p).abs());
                assert!(step < 0.1, "tangent step {} is too big at {} ({}, {})", step, i, pt.x, pt.y);
            }
            prev = Some(ang);
        }
    }

    /// A rectangle `w` wide and `h` high centered on `c`.
    fn box_key(c: Point, w: f64, h: f64) -> Arc<Node> {
        Arc::new(Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(c.x - w / 2.0, c.y - h / 2.0, c.x + w / 2.0, c.y + h / 2.0)),
            Appearance::default(),
        ))
    }

    fn turn_of(m: Affine) -> f64 {
        decompose(m)[2]
    }

    /// With Align to Path, keys on a straight spine that runs at an angle keep the orientation they
    /// were drawn in, and so do the steps between them.
    #[test]
    fn aligned_objects_on_a_straight_diagonal_spine_keep_the_drawn_orientation() {
        let keys = vec![box_key(Point::new(10.0, 5.0), 20.0, 10.0), box_key(Point::new(110.0, 105.0), 20.0, 10.0)];
        let drawn = keys[0].geometric_bounds().unwrap();
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), orientation: BlendOrientation::AlignToPath, ..Default::default() };
        for m in blend_key_transforms(&keys, &spec) {
            assert!(turn_of(m).abs() < 1e-9, "{m:?}");
        }
        let out = blend_expand(&keys, &spec);
        assert_eq!(out.len(), 5);
        for n in &out {
            let b = n.geometric_bounds().unwrap();
            assert!((b.width() - drawn.width()).abs() < 1e-6 && (b.height() - drawn.height()).abs() < 1e-6, "{b:?}");
        }
    }

    /// Two keys drawn round one center have a spine a fraction of a point long, whose direction
    /// turns right round as one of them moves a little: moving the inner key leaves the outer one as
    /// it was drawn, with Align to Path.
    #[test]
    fn moving_one_of_two_concentric_keys_a_little_does_not_turn_the_other() {
        let center = Point::new(50.0, 50.0);
        let outer = box_key(center, 80.0, 60.0);
        let spec = BlendSpec { spacing: BlendSpacing::Steps(4), orientation: BlendOrientation::AlignToPath, ..Default::default() };
        for shift in [Vec2::new(0.2, 0.3), Vec2::new(-0.1, 0.4), Vec2::new(0.0, -0.3)] {
            let keys = vec![outer.clone(), box_key(center + shift, 10.0, 10.0)];
            assert!(turn_of(blend_key_transforms(&keys, &spec)[0]).abs() < 1e-9, "{shift:?}");
            let out = blend_expand(&keys, &spec);
            assert_eq!(out[0].geometric_bounds(), outer.geometric_bounds(), "{shift:?}");
        }
    }

    /// Two keys less than [`MIN_TURN_SPAN`] apart along the spine turn nothing between them: the
    /// objects there take the direction of the nearest longer stretch between keys, before them when
    /// there is one and otherwise after them.
    #[test]
    fn a_short_spine_segment_between_keys_turns_nothing() {
        let p = Point::new;
        let spec = BlendSpec { spacing: BlendSpacing::Steps(2), orientation: BlendOrientation::AlignToPath, ..Default::default() };
        for centers in [[p(5.0, 5.0), p(105.0, 5.0), p(105.2, 5.3)], [p(5.0, 5.0), p(5.2, 5.3), p(105.0, 5.3)]] {
            let keys: Vec<Arc<Node>> = centers.iter().map(|&c| box_key(c, 20.0, 10.0)).collect();
            for (i, m) in blend_key_transforms(&keys, &spec).into_iter().enumerate() {
                assert!(turn_of(m).abs() < 1e-9, "key {i} of {centers:?}: {m:?}");
            }
        }
    }

    /// On a closed spine, a key that ends a lap back at the first anchor takes the direction of the
    /// closing segment it arrives along, as the steps before it do.
    #[test]
    fn a_key_at_the_end_of_a_closed_spine_takes_the_closing_direction() {
        let p = Point::new;
        // Right, down, left, and closed back up to the start.
        let spine = PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(100.0, 0.0), p(100.0, 100.0), p(0.0, 100.0)], true));
        let keys = vec![box_key(p(0.0, 0.0), 20.0, 10.0), box_key(p(0.0, 0.0), 20.0, 10.0)];
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(7),
            orientation: BlendOrientation::AlignToPath,
            spine: Some(spine),
            key_anchors: vec![0, 0],
            ..Default::default()
        };
        let turns: Vec<f64> = blend_key_transforms(&keys, &spec).into_iter().map(turn_of).collect();
        assert_eq!(turns.len(), 2);
        assert!(turns[0].abs() < 1e-9, "{turns:?}");
        assert!((turns[1].abs() - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{turns:?}");
    }

    /// The last evenly spaced key takes the closing direction even when the spacing formula rounds up.
    #[test]
    fn the_last_evenly_spaced_key_takes_the_closing_direction() {
        let p = Point::new;
        let pts = [p(0.0, 0.0), p(20.0, 0.0), p(0.0, 35.0)];
        let path = PathData::single(SubPath::polyline(&pts, true));
        let spine = Spine::new(&path).unwrap();
        let keys = [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0].map(|f| box_key(spine.at(f).0, 20.0, 10.0));
        let spec = BlendSpec { orientation: BlendOrientation::AlignToPath, spine: Some(path), key_anchors: Vec::new(), ..Default::default() };
        let turn = turn_of(blend_key_transforms(&keys, &spec)[3]);
        assert!((turn.abs() - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{turn}");
    }

    /// A key just past the seam keeps the outgoing direction because it does not end a lap.
    /// A key exactly at the end of a lap takes the closing direction.
    #[test]
    fn a_step_just_past_the_closed_spine_seam_does_not_end_a_lap() {
        let p = Point::new;
        let pts = [p(0.0, 0.0), p(100.0, 0.0), p(100.0, 100.0), p(0.0, 100.0)];
        let keys = [box_key(pts[0], 20.0, 10.0), box_key(pts[0], 20.0, 10.0)];
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(7),
            orientation: BlendOrientation::AlignToPath,
            spine: Some(PathData::single(SubPath::polyline(&pts, true))),
            key_anchors: vec![0, 0],
            ..Default::default()
        };
        let mut rail = Rail::new(&keys, &spec).unwrap();
        rail.stops[1] = 400.0;
        let turn = turn_of(rail.transform(&keys[1], 1, 0.0));
        assert!((turn.abs() - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{turn}");

        rail.stops[1] = 400.0 + 1e-10;
        let turn = turn_of(rail.transform(&keys[1], 1, 0.0));
        assert!(turn.abs() < 1e-6, "{turn}");
    }

    /// Keys on a spine's anchors in the other order, as the `.ai` reader can leave them, turn as
    /// they would in spine order: the key nearest the spine's start keeps its drawn orientation, a
    /// key at a corner takes the direction the spine arrives at it with, and the one at the end
    /// turns by how far the spine turns.
    #[test]
    fn keys_on_a_spine_in_reverse_order_turn_as_they_did() {
        let p = Point::new;
        // Right and then down, with a key at the corner.
        let spine = PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(100.0, 0.0), p(100.0, 100.0)], false));
        let keys = vec![box_key(p(0.0, 0.0), 20.0, 10.0), box_key(p(100.0, 0.0), 20.0, 10.0), box_key(p(100.0, 100.0), 20.0, 10.0)];
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(3),
            orientation: BlendOrientation::AlignToPath,
            spine: Some(spine),
            key_anchors: vec![0, 1, 2],
            ..Default::default()
        };
        let reversed = BlendSpec { key_anchors: vec![2, 1, 0], ..spec.clone() };
        let keys_back: Vec<Arc<Node>> = keys.iter().rev().cloned().collect();
        let mut turns_back: Vec<f64> = blend_key_transforms(&keys_back, &reversed).into_iter().map(turn_of).collect();
        turns_back.reverse();
        let turns: Vec<f64> = blend_key_transforms(&keys, &spec).into_iter().map(turn_of).collect();
        assert_eq!(turns.len(), 3);
        assert!(turns[0].abs() < 1e-9 && turns[1].abs() < 1e-9 && (turns[2] - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{turns:?}");
        assert!(turns.iter().zip(&turns_back).all(|(a, b)| (a - b).abs() < 1e-9), "{turns:?} and reversed {turns_back:?}");
        let bounds = |out: Vec<Node>| -> Vec<Rect> { out.iter().filter_map(|n| n.geometric_bounds()).collect() };
        let mut back = bounds(blend_expand(&keys_back, &reversed));
        back.reverse();
        assert_eq!(bounds(blend_expand(&keys, &spec)).len(), back.len());
        for (a, b) in bounds(blend_expand(&keys, &spec)).iter().zip(&back) {
            assert!(a.center().distance(b.center()) < 1e-6 && (a.width() - b.width()).abs() < 1e-6, "{a:?} and reversed {b:?}");
        }
    }

    /// A short span between long spans borrows from the earlier one along the spine in either key order.
    #[test]
    fn a_short_span_borrows_from_earlier_along_the_spine() {
        let p = Point::new;
        let points = [p(0.0, 0.0), p(100.0, 0.0), p(100.0, 0.3), p(100.0, 100.0)];
        let keys = points.map(|center| box_key(center, 20.0, 10.0));
        let spec = BlendSpec {
            orientation: BlendOrientation::AlignToPath,
            spine: Some(PathData::single(SubPath::polyline(&points, false))),
            key_anchors: vec![0, 1, 2, 3],
            ..Default::default()
        };
        let reversed = BlendSpec { key_anchors: vec![3, 2, 1, 0], ..spec.clone() };
        let keys_back: Vec<_> = keys.iter().rev().cloned().collect();
        let turns: Vec<_> = blend_key_transforms(&keys, &spec).into_iter().map(turn_of).collect();
        let turns_back: Vec<_> = blend_key_transforms(&keys_back, &reversed).into_iter().rev().map(turn_of).collect();
        assert_eq!(turns.len(), keys.len());
        assert_eq!(turns_back.len(), turns.len());
        assert!(turns[2].abs() < 1e-9, "the short span should borrow the horizontal direction: {turns:?}");
        assert!(turns.iter().zip(&turns_back).all(|(a, b)| (a - b).abs() < 1e-9), "{turns:?} and reversed {turns_back:?}");
    }

    /// When most keys run forward along an open spine and the last one goes back to its start, a
    /// short span still borrows the direction of the long span before it along the spine: the key
    /// at its far end keeps the horizontal direction instead of taking the vertical one after it.
    #[test]
    fn a_short_span_borrows_from_earlier_along_the_spine_in_mixed_key_order() {
        let p = Point::new;
        // Right to anchor 2, a 0.3 pt step down to anchor 3, then down to anchor 4.
        let points = [p(0.0, 0.0), p(100.0, 0.0), p(200.0, 0.0), p(200.0, 0.3), p(200.0, 100.0)];
        let key_anchors = [1, 2, 3, 4, 0];
        let keys = key_anchors.map(|anchor| box_key(points[anchor as usize], 20.0, 10.0));
        let spec = BlendSpec {
            orientation: BlendOrientation::AlignToPath,
            spine: Some(PathData::single(SubPath::polyline(&points, false))),
            key_anchors: key_anchors.to_vec(),
            ..Default::default()
        };
        let turns: Vec<_> = blend_key_transforms(&keys, &spec).into_iter().map(turn_of).collect();
        assert_eq!(turns.len(), 5);
        // The key on anchor 3 ends the short span.
        assert!(turns[2].abs() < 1e-9, "{turns:?}");
        // The key on anchor 4 turns with the vertical stretch.
        assert!((turns[3].abs() - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{turns:?}");
    }

    /// A short span borrows from the earlier shared key along the spine even when most spans run backward.
    #[test]
    fn a_short_span_borrows_from_earlier_along_the_spine_with_a_backward_majority() {
        let p = Point::new;
        let points = [p(-80.0, 0.0), p(-60.0, 0.0), p(-40.0, 0.0), p(-20.0, 0.0), p(0.0, 0.0), p(100.0, 0.0), p(100.0, 0.3), p(100.0, 100.0)];
        let key_anchors = [4, 5, 6, 7, 3, 2, 1, 0];
        let keys = key_anchors.map(|anchor| box_key(points[anchor as usize], 20.0, 10.0));
        let spec = BlendSpec {
            orientation: BlendOrientation::AlignToPath,
            spine: Some(PathData::single(SubPath::polyline(&points, false))),
            key_anchors: key_anchors.to_vec(),
            ..Default::default()
        };
        let turns: Vec<_> = blend_key_transforms(&keys, &spec).into_iter().map(turn_of).collect();
        assert_eq!(turns.len(), 8);
        assert!(turns[2].abs() < 1e-9, "{turns:?}");
        assert!((turns[3].abs() - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{turns:?}");
    }

    /// A first key at a corner of the spine takes the direction the spine leaves it with, into the
    /// blend: the objects on a straight stretch from there keep their drawn orientation.
    #[test]
    fn a_first_key_at_a_spine_corner_takes_the_direction_into_the_blend() {
        let p = Point::new;
        // From the left to the first key, then down to the second.
        let spine = PathData::single(SubPath::polyline(&[p(-100.0, 0.0), p(0.0, 0.0), p(0.0, 100.0)], false));
        let keys = vec![box_key(p(0.0, 0.0), 20.0, 10.0), box_key(p(0.0, 100.0), 20.0, 10.0)];
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(3),
            orientation: BlendOrientation::AlignToPath,
            spine: Some(spine),
            key_anchors: vec![1, 2],
            ..Default::default()
        };
        for m in blend_key_transforms(&keys, &spec) {
            assert!(turn_of(m).abs() < 1e-9, "{m:?}");
        }
        let drawn = keys[0].geometric_bounds().unwrap();
        for n in blend_expand(&keys, &spec) {
            let b = n.geometric_bounds().unwrap();
            assert!((b.width() - drawn.width()).abs() < 1e-6 && (b.height() - drawn.height()).abs() < 1e-6, "{b:?}");
        }
    }

    /// A spine made of many segments shorter than [`MIN_TURN_SPAN`] still turns the objects with
    /// Align to Path: the length that counts is the one between neighboring keys.
    #[test]
    fn a_finely_divided_spine_still_turns_the_objects() {
        let p = Point::new;
        // Right 50 pt from the first key's center, then down 50 pt, in quarter-point segments.
        let mut points: Vec<Point> = (0..=200).map(|i| p(10.0 + f64::from(i) * 0.25, 5.0)).collect();
        points.extend((1..=200).map(|i| p(60.0, 5.0 + f64::from(i) * 0.25)));
        let spine = PathData::single(SubPath::polyline(&points, false));
        let last = points.len() - 1;
        let keys = vec![box_key(p(10.0, 5.0), 20.0, 10.0), box_key(p(60.0, 55.0), 20.0, 10.0)];
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(3),
            orientation: BlendOrientation::AlignToPath,
            spine: Some(spine),
            key_anchors: vec![0, u32::try_from(last).unwrap()],
            ..Default::default()
        };
        let turns: Vec<f64> = blend_key_transforms(&keys, &spec).into_iter().map(turn_of).collect();
        assert!(turns[0].abs() < 1e-9 && (turns[1].abs() - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{turns:?}");
        let out = blend_expand(&keys, &spec);
        let last_step = out[3].geometric_bounds().unwrap();
        assert!(last_step.width() < last_step.height(), "the step on the second stretch turns a quarter round: {last_step:?}");
    }

    /// On a curved spine Align to Path still turns the steps, by how far the spine has turned from
    /// its direction at the first key, which stays as drawn.
    #[test]
    fn a_curved_spine_turns_the_steps_from_the_first_keys_direction() {
        let p = Point::new;
        // Starts heading down and right at 45°, heads up and right at its middle (a quarter turn
        // from its start) and ends heading down and right again.
        let spine =
            PathData::single(SubPath::new(vec![Anchor::smooth(p(0.0, 0.0), p(50.0, 50.0)), Anchor::smooth(p(100.0, 0.0), p(150.0, 50.0))], false));
        let keys = vec![box_key(p(0.0, 0.0), 20.0, 10.0), box_key(p(100.0, 0.0), 20.0, 10.0)];
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(1),
            orientation: BlendOrientation::AlignToPath,
            spine: Some(spine),
            key_anchors: vec![0, 1],
            ..Default::default()
        };
        let turns: Vec<f64> = blend_key_transforms(&keys, &spec).into_iter().map(turn_of).collect();
        assert_eq!(turns.len(), 2);
        assert!(turns.iter().all(|t| t.abs() < 1e-6), "both ends head the same way: {turns:?}");
        let out = blend_expand(&keys, &spec);
        let drawn = keys[0].geometric_bounds().unwrap();
        assert_eq!(out[0].geometric_bounds(), Some(drawn), "the first key stays as drawn");
        let mid = out[1].geometric_bounds().unwrap();
        assert!(mid.width() < mid.height() && drawn.width() > drawn.height(), "the middle step turns a quarter round: {mid:?}");
    }

    /// Where the spine starts at an anchor whose handle sits on it, the first step still faces along
    /// the curve (towards the next handle), not along a direction of zero length.
    #[test]
    fn a_handle_on_its_anchor_still_gives_the_curve_direction() {
        let spine = PathData::single(SubPath::new(
            vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::smooth(Point::new(100.0, 0.0), Point::new(150.0, -50.0))],
            false,
        ));
        let sp = Spine::new(&spine).unwrap();
        let (p, angle) = sp.at_length(0.0);
        assert!(p.x.abs() < 1e-6 && p.y.abs() < 1e-6, "{p:?}");
        assert!((angle - std::f64::consts::FRAC_PI_4).abs() < 0.05, "faces the in handle at (50, 50): {angle}");
        let (_, end) = sp.at_length(sp.length());
        assert!(end.is_finite(), "{end}");
    }

    /// [`Spine::at_length`] by walking the segments from the first, as a reference for the search.
    fn walked_at_length(sp: &Spine, s: f64) -> (Point, f64) {
        let s = if s.is_finite() { s.clamp(0.0, sp.length()) } else { 0.0 };
        let n = sp.subpath.segment_count();
        let mut start = 0.0;
        for i in 0..n {
            let c = sp.subpath.segment(i);
            let end = sp.anchor_length(i + 1).unwrap_or(sp.length());
            if s <= end || i + 1 == n {
                let local_s = (s - start).max(0.0) / (end - start).max(1e-12) * c.arclen(1e-9);
                let t = c.inv_arclen(local_s, 1e-9).clamp(0.0, 1.0);
                let e = c.eval(t);
                let tv = c.deriv().eval(t).to_vec2();
                let tv = if tv.hypot2() < 1e-24 { c.eval((t + 1e-3).min(1.0)) - c.eval((t - 1e-3).max(0.0)) } else { tv };
                return (Point::new(e.x, e.y), tv.y.atan2(tv.x));
            }
            start = end;
        }
        panic!("a spine without segments")
    }

    /// The search picks the same segment as walking them in order, so points and tangents stay the
    /// same: on open and closed spines, one segment, curves, and zero-length segments whose anchors
    /// share an arc length; at every anchor, between anchors, at both ends, past them, and for
    /// values that are not finite.
    #[test]
    fn spine_lookup_matches_walking_the_segments() {
        let p = Point::new;
        let bow = SubPath::new(
            vec![Anchor::smooth(p(0.0, 0.0), p(50.0, 50.0)), Anchor::smooth(p(100.0, 0.0), p(150.0, -50.0)), Anchor::corner(p(200.0, 0.0))],
            false,
        );
        let spines = [
            SubPath::polyline(&[p(0.0, 0.0), p(10.0, 0.0), p(10.0, 0.0), p(10.0, 0.0), p(30.0, 5.0), p(30.0, 5.0)], false),
            SubPath::polyline(&[p(0.0, 0.0), p(0.0, 0.0), p(40.0, 0.0), p(40.0, 30.0)], true),
            SubPath::polyline(&[p(0.0, 0.0), p(40.0, 0.0), p(40.0, 30.0), p(0.0, 0.0)], true),
            SubPath::polyline(&[p(0.0, 0.0), p(25.0, 25.0)], false),
            SubPath::polyline(&[p(0.0, 0.0), p(25.0, 25.0)], true),
            bow.clone(),
            SubPath { closed: true, ..bow },
        ];
        for sub in spines {
            let sp = Spine::new(&PathData::single(sub)).unwrap();
            let len = sp.length();
            let mut lengths = vec![0.0, len, -1.0, len + 1.0, -len, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX, f64::MIN];
            lengths.extend(sp.anchors.iter().flat_map(|&a| [a, a - 1e-9, a + 1e-9]));
            lengths.extend((0..=400).map(|k| len * k as f64 / 400.0));
            for s in lengths {
                assert_eq!(sp.at_length(s), walked_at_length(&sp, s), "s = {s} on {:?}", sp.anchors);
            }
        }
    }

    /// A path has a length for a spine exactly when [`Spine::new`] builds one from it: its first
    /// subpath needs two points apart, and the other subpaths do not count.
    #[test]
    fn a_path_has_a_spine_length_when_a_spine_can_be_built_from_it() {
        let (p, q) = (Point::new(100.0, 300.0), Point::new(200.0, 300.0));
        let line = |pts: &[Point]| SubPath::polyline(pts, false);
        // One closed curve that leaves its two anchors, which are on the same point.
        let mut ring = SubPath::polyline(&[p, p], true);
        ring.anchors[0].h_out = Point::new(150.0, 250.0);
        ring.anchors[1].h_in = Point::new(50.0, 250.0);
        let cases = [
            ("no subpath", PathData::default(), false),
            ("one anchor", PathData::single(line(&[p])), false),
            ("one closed anchor", PathData::single(SubPath::polyline(&[p], true)), false),
            ("anchors on one point", PathData::single(line(&[p, p, p])), false),
            ("anchors too close to tell apart", PathData::single(line(&[p, Point::new(100.0 + 1e-10, 300.0)])), false),
            ("anchors a millionth of a point apart", PathData::single(line(&[p, Point::new(100.0 + 1e-6, 300.0)])), true),
            ("one anchor, then a line", PathData { subpaths: vec![line(&[p]), line(&[p, q])] }, false),
            ("a line, then one anchor", PathData { subpaths: vec![line(&[p, q]), line(&[p])] }, true),
            ("a line whose length is in its last segment", PathData::single(line(&[p, p, q])), true),
            ("a curve back to its start", PathData::single(ring), true),
        ];
        for (name, path, expected) in cases {
            assert_eq!(Spine::has_length(&path), expected, "{name}");
            assert_eq!(Spine::new(&path).is_some(), expected, "{name}");
        }
    }

    /// Finding the segment for an arc length on a spine of thousands of segments takes a few
    /// comparisons, not one for each segment before it.
    #[test]
    fn spine_lookup_compares_a_few_segment_ends() {
        let pts: Vec<Point> = (0..=4096).map(|i| Point::new(i as f64, if i % 2 == 0 { 0.0 } else { 1.0 })).collect();
        let sp = Spine::new(&PathData::single(SubPath::polyline(&pts, false))).unwrap();
        let n = sp.subpath.segment_count();
        assert_eq!(n, 4096);
        for s in [sp.length() - 0.5, sp.length(), sp.length() / 2.0, 0.25] {
            let mut compared = 0;
            let i = segment_at(&sp.anchors, n, s, || compared += 1);
            assert!(compared <= 13, "{compared} comparisons at {s}");
            assert_eq!(sp.at_length(s), walked_at_length(&sp, s));
            assert!(sp.anchors[i] <= s && (i + 1 == n || s <= sp.anchors[i + 1]), "segment {i} at {s}");
        }
    }

    /// [`spread_anchors`] by measuring the whole spine again for each key and walking its segments
    /// from the last, as a reference for the measurement kept up to date between keys.
    fn rebuilt_spread_anchors(path: &mut PathData, k: usize) -> Option<Vec<usize>> {
        let total = Spine::new(path)?.length();
        let closed = path.subpaths.first().is_some_and(|s| s.closed);
        let mut out = vec![0usize];
        for i in 1..k.saturating_sub(1) {
            let s = total * i as f64 / (k - 1) as f64;
            let spine = Spine::new(path)?;
            let sp = path.subpaths.first_mut()?;
            let n = sp.segment_count();
            let seg = (0..n).rev().find(|i| spine.anchor_length(*i).is_some_and(|l| l <= s)).unwrap_or(0);
            let from = spine.anchor_length(seg).unwrap_or(0.0);
            let to = spine.anchor_length(seg + 1).unwrap_or(spine.length());
            out.push(if s - from < 0.01 {
                seg
            } else if to - s < 0.01 {
                (seg + 1) % sp.anchors.len().max(1)
            } else {
                let c = sp.segment(seg);
                let arc = c.arclen(1e-4).max(1e-12);
                let t = c.inv_arclen((s - from) / (to - from).max(1e-12) * arc, 1e-4).clamp(1e-4, 1.0 - 1e-4);
                sp.insert_anchor(seg, t)
            });
        }
        let last = path.subpaths.first().map_or(0, |sp| if closed { 0 } else { sp.anchors.len().saturating_sub(1) });
        out.push(last);
        Some(out)
    }

    /// Spreading keys along a spine measured once and kept up to date gives the same anchors and
    /// the same spine as measuring it again for each key: on open and closed polylines and curves,
    /// zero-length segments, keys exactly on anchors, keys within, at and just past a hundredth of
    /// a point from an anchor, a closed curve whose keys go round past its first anchor, many keys
    /// in one segment, and paths with no segment. The closed spines open as [`pin_spine`] opens
    /// them.
    #[test]
    fn spreading_keys_matches_measuring_the_spine_for_each_key() {
        let p = Point::new;
        let bow = SubPath::new(
            vec![Anchor::smooth(p(0.0, 0.0), p(50.0, 50.0)), Anchor::smooth(p(100.0, 0.0), p(150.0, -50.0)), Anchor::corner(p(200.0, 0.0))],
            false,
        );
        let mut spines = vec![
            PathData::default(),
            PathData::single(SubPath::default()),
            PathData::single(SubPath::polyline(&[p(5.0, 5.0)], false)),
            PathData::single(SubPath::polyline(&[p(5.0, 5.0), p(5.0, 5.0)], false)),
            PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(100.0, 0.0)], false)),
            PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(100.0, 0.0)], true)),
            PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(10.0, 0.0), p(20.0, 0.0), p(30.0, 0.0)], false)),
            PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(10.0, 0.0), p(10.0, 0.0), p(10.0, 0.0), p(30.0, 5.0), p(30.0, 5.0)], false)),
            PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(0.0, 0.0), p(40.0, 0.0), p(40.0, 30.0)], true)),
            PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(40.0, 0.0), p(40.0, 30.0), p(0.0, 0.0)], true)),
            PathData::single(bow.clone()),
            PathData::single(SubPath { closed: true, ..bow }),
            shapes::ellipse(Rect::new(0.0, 0.0, 120.0, 80.0)),
        ];
        // An anchor near where the middle of three keys goes, 10 along a spine 20 long.
        for d in [0.0, 0.005, 0.0099, 0.01, 0.0101, 0.02] {
            for x in [10.0 - d, 10.0 + d] {
                spines.push(PathData::single(SubPath::polyline(&[p(0.0, 0.0), p(x, 0.0), p(20.0, 0.0)], false)));
            }
        }
        let mut compared = 0;
        for spine in &spines {
            for k in (0..=12).chain([17, 50, 200]) {
                let (mut a, mut b) = (spine.clone(), spine.clone());
                let (ka, kb) = (spread_anchors(&mut a, k), rebuilt_spread_anchors(&mut b, k));
                assert_eq!(ka, kb, "{k} keys on {spine:?}");
                assert_eq!(a, b, "{k} keys on {spine:?}");
                if let (Some(mut ka), Some(mut kb)) = (ka, kb) {
                    let (mut sa, mut sb) = (a.subpaths[0].clone(), b.subpaths[0].clone());
                    open_at_start(&mut sa, &mut ka);
                    open_at_start(&mut sb, &mut kb);
                    assert_eq!((sa, ka), (sb, kb), "{k} keys on {spine:?}, opened");
                    compared += 1;
                }
            }
        }
        assert!(compared > 200, "{compared} spreads compared");
    }

    /// Spreading 1,000 keys along a spine of 4,096 segments flattens the spine once and then only
    /// the two halves of each split segment, finds each key's segment in a few comparisons, and
    /// measures about as many segments as the spine ends up with, not the whole spine per key.
    #[test]
    fn spreading_keys_measures_the_spine_once() {
        let pts: Vec<Point> = (0..=4096).map(|i| Point::new(i as f64, if i % 2 == 0 { 0.0 } else { 1.0 })).collect();
        let mut path = PathData::single(SubPath::polyline(&pts, false));
        let (mut whole, mut segments, mut measured, mut compared) = (0, 0, 0, 0);
        let ka = spread_anchors_with(&mut path, 1000, |w| match w {
            SpreadWork::WholePath => whole += 1,
            SpreadWork::Segment => segments += 1,
            SpreadWork::Measure => measured += 1,
            SpreadWork::Compare => compared += 1,
        })
        .unwrap();
        assert_eq!(ka.len(), 1000);
        let n = path.subpaths[0].segment_count();
        assert!(n > 4096 + 900, "{n} segments");
        assert_eq!(whole, 1);
        assert!(segments <= 2 * 998, "{segments} segments flattened");
        assert!(compared <= 998 * 14, "{compared} comparisons");
        assert!(measured <= 4096 + n + 3 * 1000, "{measured} segments measured for {n}");
        let mut reference = PathData::single(SubPath::polyline(&pts, false));
        assert_eq!(rebuilt_spread_anchors(&mut reference, 1000), Some(ka));
        assert_eq!(reference, path);
    }

    /// A spine so large that its length overflows spreads no keys, and is left as it was, rather
    /// than getting an anchor split at a parameter that is not a number. Two keys, which split
    /// nothing, get no anchors either.
    #[test]
    fn spreading_keys_along_a_spine_whose_length_overflows_changes_nothing() {
        let p = Point::new;
        for closed in [false, true] {
            for k in [2, 3, 5] {
                let spine = PathData::single(SubPath::polyline(&[p(-1e308, 0.0), p(0.0, 0.0), p(1e308, 0.0)], closed));
                let mut path = spine.clone();
                assert_eq!(spread_anchors(&mut path, k), None, "closed {closed}, {k} keys");
                assert_eq!(path, spine);
                assert_eq!(path.subpaths[0].anchors.len(), 3);
                assert!(path.subpaths[0].anchors.iter().all(|a| a.p.x.is_finite() && a.h_in.x.is_finite() && a.h_out.x.is_finite()));
            }
        }
    }

    /// When a later arc length has no anchor (here one that is not finite, as when a spine's length
    /// overflows only after earlier splits), the splits already made are dropped with it.
    #[test]
    fn a_failed_anchor_keeps_none_of_the_earlier_splits() {
        let sp = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false);
        for bad in [f64::NAN, f64::INFINITY] {
            let mut split = sp.clone();
            let lengths = SpreadLengths::new(&split, &mut |_| {});
            assert_eq!(anchors_at_lengths(&mut split, lengths, [25.0, 50.0, bad], &mut |_| {}, &mut |_, _, _| {}), None);
            assert_eq!(split, sp);
        }
        let mut split = sp.clone();
        let lengths = SpreadLengths::new(&split, &mut |_| {});
        assert_eq!(anchors_at_lengths(&mut split, lengths, [25.0, 50.0], &mut |_| {}, &mut |_, _, _| {}), Some(vec![1, 2]));
        assert_eq!(split.anchors.len(), 4);
    }

    #[test]
    fn easing_keeps_the_ends_and_stays_monotone() {
        use crate::live::{BlendEase, BlendEaseType as K};
        for kind in [K::In, K::Out, K::InOut, K::OutIn] {
            for ramp in [0.0, 0.5, 1.0, f64::NAN, f64::INFINITY] {
                let e = BlendEase { kind, ramp };
                assert_eq!((e.apply(0.0), e.apply(1.0)), (0.0, 1.0));
                let ys: Vec<f64> = (0..=100).map(|i| e.apply(i as f64 / 100.0)).collect();
                // test-lint: allow all-unguarded ys holds the 101 values of the range above
                assert!(ys.windows(2).all(|w| w[0] <= w[1]));
                assert_eq!(e.apply(f64::NAN), 0.0);
                if ramp == 0.0 {
                    assert_eq!(e.apply(0.25), 0.25);
                }
            }
        }
        let e = |kind| BlendEase { kind, ramp: 1.0 };
        assert!(e(K::In).apply(0.25) < 0.25);
        assert!(e(K::Out).apply(0.25) > 0.25);
        assert!(e(K::InOut).apply(0.25) < 0.25 && e(K::InOut).apply(0.75) > 0.75);
        assert!(e(K::OutIn).apply(0.25) > 0.25 && e(K::OutIn).apply(0.75) < 0.75);
    }

    #[test]
    fn colour_easing_moves_colours_apart_from_positions() {
        let rect = |x: f64, c: Color| {
            let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default());
            n.appearance = Appearance::basic(Paint::solid(c), Paint::None, 0.0).into();
            Arc::new(n)
        };
        let keys = vec![rect(0.0, Color::BLACK), rect(100.0, Color::WHITE)];
        let mid = |spec: &BlendSpec| {
            let out = blend_expand(&keys, spec);
            let n = &out[1];
            (n.geometric_bounds().unwrap().x0, n.appearance.fill_paint())
        };
        // Position easing runs along a spine: Align to Path gives the blend one.
        let base = BlendSpec { spacing: BlendSpacing::Steps(1), orientation: BlendOrientation::AlignToPath, ..Default::default() };
        let (x0, p0) = mid(&base);
        // Colour easing alone leaves the position and moves the colour.
        let colour = BlendSpec { color_shift: 50.0, ..base.clone() };
        let (x1, p1) = mid(&colour);
        assert!((x0 - x1).abs() < 1e-9 && p0 != p1);
        // Position easing alone leaves the colour and moves the position.
        let pos = BlendSpec { ease: crate::live::BlendEase { kind: crate::live::BlendEaseType::In, ramp: 1.0 }, ..base.clone() };
        let (x2, p2) = mid(&pos);
        assert!((x0 - x2).abs() > 1e-3 && p0 == p2);
        assert_eq!(mid(&pos).0, x2, "deterministic");
    }

    #[test]
    fn affine_lerp_turns_the_short_way() {
        let x = Affine::rotate(170f64.to_radians());
        let y = Affine::rotate(-170f64.to_radians());
        let m = lerp_affine(x, y, 0.5);
        let ang = decompose(m)[2].to_degrees();
        assert!((ang.abs() - 180.0).abs() < 1e-6, "{ang}");
        let s = lerp_affine(Affine::scale(1.0), Affine::translate((10.0, 0.0)) * Affine::scale(3.0), 0.5);
        assert!((s.as_coeffs()[0] - 2.0).abs() < 1e-9 && (s.as_coeffs()[4] - 5.0).abs() < 1e-9);
    }

    #[test]
    fn closed_paths_start_where_they_twist_least() {
        let a = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut b = shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0));
        b.subpaths[0].anchors.rotate_left(2);
        let mid = lerp_path(&a, &b, 0.5);
        let r = mid.bounds().unwrap();
        assert!((r.width() - 10.0).abs() < 1e-6 && (r.height() - 10.0).abs() < 1e-6, "no twist: {r:?}");
        // Clicked start points win over the automatic match.
        let pair = PathPair::new(&a, &b, (Some(0), Some(0)));
        assert!(pair.at(0.5).bounds().unwrap().height() < 1e-6, "the clicked anchors pair up");
    }

    /// A closed path blended to a single point keeps its closing segment in every step, whichever
    /// key the point is and however many anchors it has.
    #[test]
    fn closed_path_blended_to_a_point_stays_closed() {
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 40.0, 40.0));
        let n = circle.subpaths[0].anchors.len();
        let point = |count: usize| PathData::single(SubPath::new(vec![Anchor::corner(Point::new(100.0, 20.0)); count], false));
        let step = |a: &PathData, b: &PathData, t: f64| {
            let p = lerp_path(a, b, t);
            assert_eq!(p.subpaths.len(), 1, "one subpath at {t}");
            (p.subpaths[0].closed, p.subpaths[0].segment_count())
        };
        // The point as the second key: the steps nearer it were open, one segment short.
        assert_eq!(step(&circle, &point(1), 0.75), (true, n), "a one-anchor point as key b");
        // The point as the first key: the steps nearer it.
        assert_eq!(step(&point(1), &circle, 0.25), (true, n), "a one-anchor point as key a");
        // A zero-length two-anchor path counts as a point too.
        assert_eq!(step(&circle, &point(2), 0.75), (true, n), "a zero-length two-anchor key");
        // An open line blended to a point stays open.
        let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(40.0, 0.0)], false));
        assert_eq!(step(&line, &point(1), 0.75), (false, 1), "an open line keeps its open steps");
    }

    /// A point whose open path holds handles that draw nothing still counts as a point, and those
    /// handles do not bend the closing segment.
    #[test]
    fn closed_path_blended_to_a_point_with_unused_handles_stays_closed() {
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 40.0, 40.0));
        let n = circle.subpaths[0].anchors.len();
        let at = Point::new(100.0, 20.0);
        let stray = Anchor { p: at, h_in: Point::new(130.0, 60.0), h_out: Point::new(70.0, -20.0), kind: Anchor::corner(at).kind };
        let handles = PathData::single(SubPath::new(vec![stray], false));
        let end = lerp_path(&circle, &handles, 1.0);
        assert_eq!(end.subpaths.len(), 1);
        assert_eq!((end.subpaths[0].closed, end.subpaths[0].segment_count()), (true, n), "the unused handles leave it a point");
        assert!(end.bounds().is_none_or(|r| r.width() < 1e-9 && r.height() < 1e-9), "the last step draws only the point");
    }

    /// A point whose anchors land a rounding error apart once split still counts as a point.
    #[test]
    fn closed_path_blended_to_a_point_split_with_a_rounding_error_stays_closed() {
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 40.0, 40.0));
        let n = circle.subpaths[0].anchors.len();
        let small = Point::new(0.3, 0.3);
        let pair = PathData::single(SubPath::new(vec![Anchor::corner(small); 2], false));
        let step = lerp_path(&circle, &pair, 0.75);
        assert_eq!(step.subpaths.len(), 1);
        assert_eq!((step.subpaths[0].closed, step.subpaths[0].segment_count()), (true, n), "a point split with a rounding error");
    }

    /// A closed one-anchor path has no segments, so its handles draw nothing and it counts as a
    /// point: blended to a closed path it draws only the point, and blended to another point no
    /// step grows a curve out of its handles.
    #[test]
    fn closed_one_anchor_path_with_handles_blends_as_a_point() {
        let at = Point::ZERO;
        let stray = Anchor { p: at, h_in: Point::new(0.0, 100.0), h_out: Point::new(-50.0, 30.0), kind: Anchor::corner(at).kind };
        let singleton = PathData::single(SubPath::new(vec![stray], true));
        let is_point = |p: &PathData| p.bounds().is_none_or(|r| r.width() < 1e-9 && r.height() < 1e-9);
        let circle = shapes::ellipse(Rect::new(200.0, 0.0, 240.0, 40.0));
        let n = circle.subpaths[0].anchors.len();
        let end = lerp_path(&circle, &singleton, 1.0);
        assert_eq!(end.subpaths.len(), 1);
        assert_eq!((end.subpaths[0].closed, end.subpaths[0].segment_count()), (true, n), "the closed singleton counts as a point");
        assert!(is_point(&end), "the last step draws only the point: {:?}", end.bounds());
        let other = PathData::single(SubPath::new(vec![Anchor::corner(Point::new(100.0, 0.0)); 2], false));
        for t in [0.25, 0.75] {
            let step = lerp_path(&singleton, &other, t);
            assert!(is_point(&step), "the step at {t} draws only a point: {:?}", step.bounds());
        }
    }

    /// A blend between two gradients that repeat steps the count; one between a gradient that
    /// pads and one that repeats switches halfway, as the method does.
    #[test]
    fn blend_between_repeating_gradients_steps_the_count() {
        use vectorcraft_color::GradientSpread;
        let spread = |spread, repeats| Paint::Gradient(Box::new(GradientPaint::new(Gradient { spread, repeats, ..Gradient::default() })));
        let at = |a: &Paint, b: &Paint, t: f32| match lerp_paint(a, b, t) {
            Paint::Gradient(g) => (g.gradient.spread, g.gradient.repeat_count()),
            p => panic!("a gradient, not {p:?}"),
        };
        let (two, twenty) = (spread(GradientSpread::Repeat, 2), spread(GradientSpread::Repeat, 20));
        assert_eq!(at(&two, &twenty, 0.25), (GradientSpread::Repeat, 7));
        assert_eq!(at(&two, &twenty, 0.5), (GradientSpread::Repeat, 11));
        assert_eq!(at(&two, &twenty, 1.0), (GradientSpread::Repeat, 20));
        let pad = spread(GradientSpread::Pad, 1);
        assert_eq!(at(&pad, &twenty, 0.25), (GradientSpread::Pad, 1));
        assert_eq!(at(&pad, &twenty, 0.75), (GradientSpread::Repeat, 20));
    }

    #[test]
    fn blend_between_tints_of_one_swatch_keeps_the_link() {
        let tinted = |tint: f32| Paint::Solid { color: Color::cmyk(1.0, 0.7, 0.0, 0.4).tinted(tint), swatch: Some("Spot".into()), tint };
        let Paint::Solid { swatch, tint, .. } = lerp_paint(&tinted(0.2), &tinted(1.0), 0.5) else { panic!() };
        assert_eq!(swatch.as_deref(), Some("Spot"));
        assert!((tint - 0.6).abs() < 1e-6, "{tint}");
        let other = Paint::Solid { color: Color::BLACK, swatch: Some("Other".into()), tint: 1.0 };
        assert!(matches!(lerp_paint(&tinted(0.2), &other, 0.5), Paint::Solid { swatch: None, .. }));

        // Gradient stops on tints of one swatch stay linked too; a process solid unlinks them.
        let spot_gradient = |tint: f32| {
            let mut stop = GradientStop::new(0.0, Color::cmyk(1.0, 0.7, 0.0, 0.4).tinted(tint));
            stop.swatch = Some("Spot".into());
            stop.tint = tint;
            let stops = vec![stop.clone(), GradientStop { offset: 1.0, ..stop }];
            Paint::Gradient(Box::new(GradientPaint::new(Gradient { stops, ..Gradient::default() })))
        };
        let Paint::Gradient(m) = lerp_paint(&spot_gradient(0.2), &spot_gradient(1.0), 0.5) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 2);
        assert!(m.gradient.stops.iter().all(|s| s.swatch.as_deref() == Some("Spot") && (s.tint - 0.6).abs() < 1e-6), "{:?}", m.gradient.stops);
        let Paint::Gradient(m) = lerp_paint(&tinted(0.2), &spot_gradient(1.0), 0.5) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 2);
        assert!(m.gradient.stops.iter().all(|s| s.swatch.as_deref() == Some("Spot") && (s.tint - 0.6).abs() < 1e-6), "{:?}", m.gradient.stops);
        let Paint::Gradient(m) = lerp_paint(&Paint::solid(Color::BLACK), &spot_gradient(1.0), 0.5) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 2);
        assert!(m.gradient.stops.iter().all(|s| s.swatch.is_none()), "{:?}", m.gradient.stops);
    }

    #[test]
    fn resampled_gradient_stops_keep_the_swatch_link() {
        let spot = |offset: f32, tint: f32| {
            let mut stop = GradientStop::new(offset, Color::cmyk(1.0, 0.7, 0.0, 0.4).tinted(tint));
            stop.swatch = Some("Spot".into());
            stop.tint = tint;
            stop
        };
        let paint = |stops: Vec<GradientStop>| Paint::Gradient(Box::new(GradientPaint::new(Gradient { stops, ..Gradient::default() })));
        let two = paint(vec![spot(0.0, 0.2), spot(1.0, 1.0)]);
        let three = paint(vec![spot(0.0, 0.2), spot(0.5, 0.6), spot(1.0, 1.0)]);
        let Paint::Gradient(m) = lerp_paint(&two, &three, 0.5) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 3);
        assert!(m.gradient.stops.iter().all(|s| s.swatch.as_deref() == Some("Spot")), "{:?}", m.gradient.stops);
        let tints: Vec<f32> = m.gradient.stops.iter().map(|s| s.tint).collect();
        assert!((tints[1] - 0.6).abs() < 1e-6 && (tints[2] - 1.0).abs() < 1e-6, "{tints:?}");

        // Spot on one side, process on the other: the stops are unlinked.
        let mut plain = spot(0.5, 1.0);
        plain.swatch = None;
        let mixed = paint(vec![spot(0.0, 1.0), plain, spot(1.0, 1.0)]);
        let Paint::Gradient(m) = lerp_paint(&two, &mixed, 0.5) else { panic!() };
        assert!(m.gradient.stops.iter().any(|s| s.swatch.is_none()), "{:?}", m.gradient.stops);
    }

    /// A stop linked to the spot swatch "Spot" at `tint`, printed with process `plates`.
    fn spot_stop(offset: f32, tint: f32, plates: Option<[f32; 4]>) -> GradientStop {
        let mut stop = GradientStop::new(offset, Color::cmyk(1.0, 0.7, 0.0, 0.4).tinted(tint));
        stop.swatch = Some("Spot".into());
        stop.tint = tint;
        stop.plates = plates;
        stop
    }

    fn gradient_paint(stops: Vec<GradientStop>) -> Paint {
        Paint::Gradient(Box::new(GradientPaint::new(Gradient { stops, ..Gradient::default() })))
    }

    fn assert_plates(got: Option<[f32; 4]>, want: [f32; 4]) {
        let got = got.unwrap_or_else(|| panic!("plates {want:?}, not none"));
        assert!(got.iter().zip(&want).all(|(g, w)| (g - w).abs() < 1e-5), "{got:?} != {want:?}");
    }

    #[test]
    fn blend_gradient_spot_process_plates_interpolate() {
        let (p, q) = ([0.2, 0.4, 0.0, 0.0], [0.6, 0.0, 0.8, 1.0]);
        let a = gradient_paint(vec![spot_stop(0.0, 0.2, Some(p)), spot_stop(1.0, 0.2, Some(p))]);
        let b = gradient_paint(vec![spot_stop(0.0, 1.0, Some(q)), spot_stop(1.0, 1.0, Some(q))]);
        let Paint::Gradient(m) = lerp_paint(&a, &b, 0.25) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 2);
        for s in &m.gradient.stops {
            assert_eq!(s.swatch.as_deref(), Some("Spot"));
            assert!((s.tint - 0.4).abs() < 1e-6, "{}", s.tint);
            assert_plates(s.plates, [0.3, 0.3, 0.2, 0.25]);
        }
        // Without plates on either side the steps print the spot ink alone, as before.
        let bare = |tint| gradient_paint(vec![spot_stop(0.0, tint, None), spot_stop(1.0, tint, None)]);
        let Paint::Gradient(m) = lerp_paint(&bare(0.2), &bare(1.0), 0.5) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 2);
        assert!(m.gradient.stops.iter().all(|s| s.plates.is_none()), "{:?}", m.gradient.stops);
    }

    #[test]
    fn resampled_gradient_spot_process_plates_interpolate() {
        let (p, q, r) = ([0.0, 0.4, 0.0, 0.0], [0.6, 0.4, 0.3, 0.0], [0.2, 0.2, 0.2, 0.2]);
        let mut first = spot_stop(0.0, 0.2, Some(p));
        first.midpoint = 0.25;
        let two = Gradient { stops: vec![first, spot_stop(1.0, 0.8, Some(q))], ..Gradient::default() };
        let three =
            Gradient { stops: vec![spot_stop(0.0, 1.0, Some(r)), spot_stop(0.5, 1.0, Some(r)), spot_stop(1.0, 1.0, Some(r))], ..Gradient::default() };
        let Some((ra, rb)) = common_stops(&two, &three) else { panic!() };
        let offsets: Vec<f32> = ra.stops.iter().map(|s| s.offset).collect();
        assert_eq!(offsets, [0.0, 0.25, 0.5, 1.0]);
        // The original stops keep their plates; between them, the midpoint at 0.25 puts 0.5 two
        // thirds of the way along the inks.
        assert_eq!((ra.stops[0].plates, ra.stops[3].plates), (Some(p), Some(q)));
        assert_plates(ra.stops[1].plates, [0.3, 0.4, 0.15, 0.0]);
        assert_plates(ra.stops[2].plates, [0.4, 0.4, 0.2, 0.0]);
        assert!((ra.stops[2].tint - 0.6).abs() < 1e-5, "{}", ra.stops[2].tint);
        assert!(rb.stops.iter().all(|s| s.plates == Some(r)), "{:?}", rb.stops);

        let Paint::Gradient(m) = lerp_paint(&gradient_paint(two.stops), &gradient_paint(three.stops), 0.5) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 4);
        assert!(m.gradient.stops.iter().all(|s| s.swatch.as_deref() == Some("Spot")), "{:?}", m.gradient.stops);
        assert_plates(m.gradient.stops[2].plates, [0.3, 0.3, 0.2, 0.1]);
    }

    /// A midpoint stored outside 0.01..=0.99 gets a stop where the gradient draws it, with half of
    /// each neighbor's tint.
    #[test]
    fn resampled_gradients_keep_a_midpoint_out_of_range() {
        for (midpoint, want) in [(0.0, [0.0, 0.01, 0.5, 1.0]), (1.0, [0.0, 0.5, 0.99, 1.0]), (-0.5, [0.0, 0.01, 0.5, 1.0])] {
            let first = GradientStop { midpoint, ..spot_stop(0.0, 0.2, None) };
            let two = Gradient { stops: vec![first, spot_stop(1.0, 0.8, None)], ..Gradient::default() };
            let three = Gradient { stops: [0.0, 0.5, 1.0].map(|o| spot_stop(o, 1.0, None)).to_vec(), ..Gradient::default() };
            let Some((resampled, _)) = common_stops(&two, &three) else { panic!() };
            let offsets: Vec<f32> = resampled.stops.iter().map(|s| s.offset).collect();
            assert_eq!(offsets, want, "midpoint {midpoint}");
            let half = &resampled.stops[if midpoint > 0.5 { 2 } else { 1 }];
            assert_eq!(half.swatch.as_deref(), Some("Spot"));
            assert!((half.tint - 0.5).abs() < 1e-5, "midpoint {midpoint}: {}", half.tint);
        }
    }

    #[test]
    fn blend_gradient_missing_plates_mean_zero() {
        let p = [0.4, 0.8, 0.0, 0.2];
        let with = gradient_paint(vec![spot_stop(0.0, 1.0, Some(p)), spot_stop(1.0, 1.0, Some(p))]);
        let without = gradient_paint(vec![spot_stop(0.0, 1.0, None), spot_stop(1.0, 1.0, None)]);
        let Paint::Gradient(m) = lerp_paint(&without, &with, 0.25) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 2);
        assert!(m.gradient.stops.iter().all(|s| s.swatch.as_deref() == Some("Spot")), "{:?}", m.gradient.stops);
        m.gradient.stops.iter().for_each(|s| assert_plates(s.plates, [0.1, 0.2, 0.0, 0.05]));
        // The ends keep their own plates.
        let Paint::Gradient(m) = lerp_paint(&without, &with, 0.0) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 2);
        assert!(m.gradient.stops.iter().all(|s| s.plates.is_none()), "{:?}", m.gradient.stops);

        // Another swatch, or an unlinked stop: process steps with no plates, as before.
        let mut other = spot_stop(0.0, 1.0, Some(p));
        other.swatch = Some("Other".into());
        let other = gradient_paint(vec![other.clone(), GradientStop { offset: 1.0, ..other }]);
        let mut plain = spot_stop(0.0, 1.0, None);
        plain.swatch = None;
        let plain = gradient_paint(vec![plain.clone(), GradientStop { offset: 1.0, ..plain }]);
        for b in [&other, &plain] {
            let Paint::Gradient(m) = lerp_paint(&with, b, 0.5) else { panic!() };
            assert_eq!(m.gradient.stops.len(), 2);
            assert!(m.gradient.stops.iter().all(|s| s.swatch.is_none() && s.plates.is_none()), "{:?}", m.gradient.stops);
        }
    }

    #[test]
    fn blend_solid_to_spot_gradient_does_not_copy_plates() {
        let p = [0.4, 0.8, 0.0, 0.2];
        let gradient = gradient_paint(vec![spot_stop(0.0, 1.0, Some(p)), spot_stop(1.0, 1.0, Some(p))]);
        let Paint::Gradient(g) = &gradient else { panic!() };
        let linked = solid_gradient(Color::BLACK, Some("Spot"), 0.2, &g.gradient);
        assert_eq!(linked.stops.len(), 2);
        assert!(linked.stops.iter().all(|s| s.plates.is_none() && s.swatch.as_deref() == Some("Spot") && s.tint == 0.2), "{:?}", linked.stops);
        let solid = Paint::Solid { color: Color::cmyk(1.0, 0.7, 0.0, 0.4).tinted(0.2), swatch: Some("Spot".into()), tint: 0.2 };
        // The solid's end has no plates: they grow from none toward the gradient's, both ways round.
        for (a, b, t) in [(&solid, &gradient, 0.25), (&gradient, &solid, 0.75)] {
            let Paint::Gradient(m) = lerp_paint(a, b, t) else { panic!() };
            assert_eq!(m.gradient.stops.len(), 2);
            for s in &m.gradient.stops {
                assert_eq!(s.swatch.as_deref(), Some("Spot"));
                assert!((s.tint - 0.4).abs() < 1e-6, "{}", s.tint);
                assert_plates(s.plates, [0.1, 0.2, 0.0, 0.05]);
            }
        }
        // A process solid unlinks the steps, and they take no plates.
        let Paint::Gradient(m) = lerp_paint(&Paint::solid(Color::BLACK), &gradient, 0.5) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 2);
        assert!(m.gradient.stops.iter().all(|s| s.swatch.is_none() && s.plates.is_none()), "{:?}", m.gradient.stops);
    }

    /// A 100 by 100 square centered at (`x`, 50) with `fill` and no stroke.
    fn shaded_square(x: f64, fill: Paint) -> Node {
        smooth_key((x, 50.0), (100.0, 100.0), fill, Paint::None, 0.0)
    }

    fn red_to_blue(kind: GradientKind) -> GradientPaint {
        GradientPaint::new(Gradient::new(kind, vec![GradientStop::new(0.0, Color::rgb8(255, 0, 0)), GradientStop::new(1.0, Color::rgb8(0, 0, 255))]))
    }

    fn gradient_fill(g: GradientPaint) -> Paint {
        Paint::Gradient(Box::new(g))
    }

    /// `g` placed as it fits a [`shaded_square`] at `x`.
    fn placed_at(x: f64, mut g: GradientPaint) -> Paint {
        g.pin(Rect::new(x - 50.0, 0.0, x + 50.0, 100.0));
        gradient_fill(g)
    }

    /// A freeform gradient of `colors` in a row across the middle of a [`shaded_square`] at `x`.
    fn freeform_fill(x: f64, colors: &[Color]) -> Paint {
        let mut g = red_to_blue(GradientKind::Freeform);
        let n = colors.len() as f64;
        let points = colors.iter().enumerate().map(|(i, c)| FreeformPoint::new(Point::new(x - 50.0 + (i as f64 + 0.5) / n * 100.0, 50.0), *c));
        g.set_freeform(Freeform { points: points.collect(), ..Default::default() });
        gradient_fill(g)
    }

    fn step_gradient(n: &Node) -> GradientPaint {
        let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("a gradient fill, not {:?}", n.appearance.fill_paint()) };
        *g
    }

    fn step_geom(n: &Node) -> vectorcraft_color::GradientGeom {
        step_gradient(n).geom.unwrap_or_else(|| panic!("a placed gradient"))
    }

    fn step_points(n: &Node) -> Vec<FreeformPoint> {
        step_gradient(n).freeform.unwrap_or_else(|| panic!("freeform points")).points
    }

    /// How far apart angles `a` and `b` (degrees) are, the shorter way round.
    fn turn_between(a: f64, b: f64) -> f64 {
        ((b - a + 180.0).rem_euclid(360.0) - 180.0).abs()
    }

    #[test]
    fn unplaced_gradient_angles_turn_the_shorter_way_round() {
        let at = |angle: f64| shaded_square(50.0, gradient_fill(GradientPaint { angle, ..red_to_blue(GradientKind::Linear) }));
        let step = Lerp::new(&at(90.0), &at(-180.0), (None, None)).at(0.5);
        let g = step_gradient(&step);
        assert!(g.geom.is_none() && turn_between(g.angle, 135.0) < 1e-9, "{g:?}");
        // Less than half a turn apart, the angle is between the two as they are.
        assert_eq!(step_gradient(&Lerp::new(&at(-30.0), &at(90.0), (None, None)).at(0.25)).angle, 0.0);
        // It follows the step's shape when the colors are eased apart from it.
        assert_eq!(step_gradient(&Lerp::new(&at(-30.0), &at(90.0), (None, None)).at_eased(0.25, 0.75)).angle, 0.0);
    }

    #[test]
    fn a_reflected_gradient_key_blends_from_the_way_it_runs() {
        let mut reflected = shaded_square(50.0, gradient_fill(red_to_blue(GradientKind::Linear)));
        reflected.transform(Affine::new([-1.0, 0.0, 0.0, 1.0, 100.0, 0.0]), false);
        let key = step_geom(&reflected);
        let plain = shaded_square(350.0, gradient_fill(red_to_blue(GradientKind::Linear)));
        let lerp = Lerp::new(&reflected, &plain, (None, None));
        let near = step_geom(&lerp.at(0.05));
        assert!(turn_between(near.angle_deg(), key.angle_deg()) < 20.0, "{near:?} against {key:?}");
        // Halfway between opposite vectors the step's is turned, as long as theirs and on the step.
        let middle = step_geom(&lerp.at(0.5));
        assert!((middle.length() - key.length()).abs() < 1e-6, "{middle:?}");
        assert!(middle.start.midpoint(middle.end).distance(Point::new(200.0, 50.0)) < 1e-6, "{middle:?}");
    }

    #[test]
    fn opposite_placed_gradients_keep_their_length() {
        let a = shaded_square(50.0, placed_at(50.0, red_to_blue(GradientKind::Linear)));
        let b = shaded_square(350.0, placed_at(350.0, GradientPaint { angle: 180.0, ..red_to_blue(GradientKind::Linear) }));
        let geom = step_geom(&Lerp::new(&a, &b, (None, None)).at(0.5));
        assert!((geom.length() - 100.0).abs() < 1e-6, "{geom:?}");
    }

    #[test]
    fn a_color_shift_leaves_a_placed_gradient_on_its_step() {
        let a = shaded_square(50.0, placed_at(50.0, red_to_blue(GradientKind::Radial)));
        let green = Gradient::new(GradientKind::Radial, vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)]);
        let b = shaded_square(450.0, placed_at(450.0, GradientPaint::new(green)));
        let step = Lerp::new(&a, &b, (None, None)).at_eased(0.25, 0.75);
        assert!(step_geom(&step).start.distance(center_of(&step)) < 1e-6, "{:?}", step_geom(&step));
    }

    #[test]
    fn a_color_shift_keeps_gradients_fitted_to_the_stroke() {
        let key = |x: f64, width: f64| {
            let mut g = red_to_blue(GradientKind::Linear);
            g.pin(Rect::new(x - 50.0 - width / 2.0, -width / 2.0, x + 50.0 + width / 2.0, 100.0 + width / 2.0));
            let paint = gradient_fill(g);
            let mut n = smooth_key((x, 50.0), (100.0, 100.0), Paint::None, paint.clone(), width);
            let Some(stroke) = n.appearance.stroke_mut() else { panic!("a stroke") };
            stroke.plate_source = Some(Box::new(paint));
            n
        };
        let (a, mut b) = (key(50.0, 4.0), key(450.0, 20.0));
        for different_stacks in [false, true] {
            if different_stacks {
                b.appearance.items.insert(0, AppearanceItem::Fill(crate::appearance::FillLayer::new(Paint::None)));
            }
            let step = Lerp::new(&a, &b, (None, None)).at_eased(0.25, 0.75);
            let Some(stroke) = step.appearance.stroke() else { panic!("a stroke") };
            let bounds = step.geometric_bounds().unwrap_or_else(|| panic!("step bounds"));
            for paint in [&stroke.paint, stroke.plate_source.as_deref().unwrap_or_else(|| panic!("plate source"))] {
                let Paint::Gradient(g) = paint else { panic!("a gradient stroke") };
                let geom = g.geom.unwrap_or_else(|| panic!("a placed gradient"));
                assert!((geom.start.x - (bounds.x0 - stroke.width / 2.0)).abs() < 1e-6, "{geom:?}");
                assert!((geom.end.x - (bounds.x1 + stroke.width / 2.0)).abs() < 1e-6, "{geom:?}");
            }
        }
    }

    #[test]
    fn a_placed_gradient_moves_with_the_steps_against_a_solid_or_no_paint() {
        let placed = shaded_square(350.0, placed_at(350.0, GradientPaint { angle: 90.0, ..red_to_blue(GradientKind::Linear) }));
        let solid = shaded_square(50.0, Paint::solid(Color::BLACK));
        let bare = shaded_square(50.0, Paint::None);
        for step in [Lerp::new(&solid, &placed, (None, None)).at(0.5), Lerp::new(&placed, &bare, (None, None)).at(0.5)] {
            let geom = step_geom(&step);
            assert!(geom.start.midpoint(geom.end).distance(Point::new(200.0, 50.0)) < 1e-6, "{geom:?}");
            assert!(turn_between(geom.angle_deg(), 90.0) < 1e-6 && (geom.length() - 100.0).abs() < 1e-6, "{geom:?}");
        }
    }

    #[test]
    fn a_growing_stroke_takes_its_placed_gradient_along() {
        let mut g = red_to_blue(GradientKind::Linear);
        g.pin(Rect::new(295.0, -5.0, 405.0, 105.0));
        let stroked = smooth_key((350.0, 50.0), (100.0, 100.0), Paint::None, gradient_fill(g), 10.0);
        let step = Lerp::new(&shaded_square(50.0, Paint::None), &stroked, (None, None)).at(0.5);
        let Paint::Gradient(g) = step.appearance.stroke_paint() else { panic!("a gradient stroke") };
        let geom = g.geom.unwrap_or_else(|| panic!("a placed gradient"));
        // It spans the box of a 5 pt stroke about the step.
        assert!(geom.start.distance(Point::new(147.5, 50.0)) < 1e-6 && geom.end.distance(Point::new(252.5, 50.0)) < 1e-6, "{geom:?}");
    }

    #[test]
    fn keys_with_one_placed_gradient_keep_its_swatch_and_place() {
        let mut g = red_to_blue(GradientKind::Linear);
        g.swatch = Some("Shading".into());
        let a = shaded_square(50.0, placed_at(50.0, g));
        let mut b = a.clone();
        b.transform(Affine::translate((300.0, 0.0)), false);
        let step = Lerp::new(&a, &b, (None, None)).at(0.5);
        assert_eq!(step_gradient(&step).swatch.as_deref(), Some("Shading"));
        assert!(step_geom(&step).start.distance(Point::new(150.0, 50.0)) < 1e-6, "{:?}", step_geom(&step));
        // One gradient laid across both keys is laid across the step too.
        let across = shaded_square(350.0, a.appearance.fill_paint());
        let step = Lerp::new(&a, &across, (None, None)).at(0.5);
        assert!(step_geom(&step).start.distance(step_geom(&a).start) < 1e-6, "{:?}", step_geom(&step));
    }

    #[test]
    fn a_point_key_takes_a_placed_gradient_onto_itself() {
        let shape = shaded_square(50.0, placed_at(50.0, GradientPaint { angle: 45.0, ..red_to_blue(GradientKind::Linear) }));
        let point = Node::path(NodeId(2), PathData::single(SubPath::polyline(&[Point::new(350.0, 50.0)], false)), Appearance::default());
        for step in [Lerp::new(&shape, &point, (None, None)).at(0.5), Lerp::new(&point, &shape, (None, None)).at(0.5)] {
            let geom = step_geom(&step);
            assert!(geom.start.midpoint(geom.end).distance(Point::new(200.0, 50.0)) < 1e-6, "{geom:?}");
            assert!(turn_between(geom.angle_deg(), 45.0) < 1e-6, "{geom:?}");
            assert!((geom.length() - step_geom(&shape).length() / 2.0).abs() < 1e-6, "half the size: {geom:?}");
        }
    }

    /// Each member of a group blended to a path takes that path's placed gradient onto its own step.
    #[test]
    fn a_placed_gradient_moves_with_each_member_of_a_group_blended_to_its_path() {
        let xs = [50.0, 250.0];
        let group = Node::group(NodeId(1), xs.iter().map(|&x| Arc::new(shaded_square(x, Paint::solid(Color::BLACK)))).collect());
        let path = shaded_square(650.0, placed_at(650.0, GradientPaint { angle: 90.0, ..red_to_blue(GradientKind::Linear) }));
        for (a, b, t) in [(&group, &path, 0.25), (&path, &group, 0.75)] {
            let step = Lerp::new(a, b, (None, None)).at(t);
            let NodeKind::Group { children, .. } = &step.kind else { panic!("the step is a group") };
            assert_eq!(children.len(), 2);
            for (member, x) in children.iter().zip(xs) {
                let geom = step_geom(member);
                let center = Point::new(lerp_f64(x, 650.0, 0.25), 50.0);
                assert!(geom.start.midpoint(geom.end).distance(center) < 1e-6, "{geom:?}");
                assert!(turn_between(geom.angle_deg(), 90.0) < 1e-6 && (geom.length() - 100.0).abs() < 1e-6, "{geom:?}");
            }
        }
    }

    #[test]
    fn a_copied_lower_row_moves_its_gradient_onto_the_step() {
        let mut two_fills = shaded_square(50.0, Paint::solid(Color::BLACK));
        let lower = crate::appearance::FillLayer::new(placed_at(50.0, red_to_blue(GradientKind::Linear)));
        two_fills.appearance.items.insert(0, AppearanceItem::Fill(lower));
        let step = Lerp::new(&two_fills, &shaded_square(450.0, Paint::solid(Color::WHITE)), (None, None)).at(0.25);
        let Some(AppearanceItem::Fill(f)) = step.appearance.items.first() else { panic!("the lower fill") };
        let Paint::Gradient(g) = &f.paint else { panic!("a gradient") };
        assert!(g.geom.is_some_and(|g| g.start.distance(Point::new(100.0, 50.0)) < 1e-6), "{g:?}");
    }

    #[test]
    fn freeform_gradients_interpolate_point_by_point() {
        let a = shaded_square(50.0, freeform_fill(50.0, &[Color::BLACK, Color::BLACK]));
        let b = shaded_square(450.0, freeform_fill(450.0, &[Color::WHITE, Color::WHITE]));
        let points = step_points(&Lerp::new(&a, &b, (None, None)).at(0.25));
        assert_eq!(points.len(), 2);
        assert!(points[0].at.distance(Point::new(125.0, 50.0)) < 1e-6 && points[1].at.distance(Point::new(175.0, 50.0)) < 1e-6, "{points:?}");
        assert!(points.iter().all(|p| (p.color.to_rgb()[0] - 0.25).abs() < 1e-4), "{points:?}");
    }

    #[test]
    fn automatic_freeform_points_travel_between_a_wide_and_a_tall_key() {
        let mut g = red_to_blue(GradientKind::Freeform);
        g.swatch = Some("Shading".into());
        let key = |x, size| smooth_key((x, 50.0), size, gradient_fill(g.clone()), Paint::None, 0.0);
        let wide = key(50.0, (400.0, 100.0));
        let tall = key(450.0, (100.0, 400.0));
        let square = key(450.0, (100.0, 100.0));
        let automatic = |n: &Node| Freeform::auto(n.geometric_bounds().unwrap(), &g.gradient, &|_| true).points;
        let (a, b) = (automatic(&wide), automatic(&tall));
        assert_eq!(a.len(), b.len());
        assert_ne!(a.len(), automatic(&square).len());
        let lerp = Lerp::new(&wide, &tall, (None, None));
        let different_counts = Lerp::new(&square, &wide, (None, None));
        let mut other = g.clone();
        other.gradient.stops[0].color = Color::WHITE;
        other.swatch = None;
        let other_square = shaded_square(450.0, gradient_fill(other));
        let different_colors = Lerp::new(&other_square, &wide, (None, None));
        for t in [0.25, 0.5, 0.75] {
            let step = lerp.at(t);
            let points = step_points(&step);
            assert_eq!(points.len(), a.len());
            for ((p, x), y) in points.iter().zip(&a).zip(&b) {
                assert!(p.at.distance(x.at.lerp(y.at, t)) < 1e-6, "{p:?} between {x:?} and {y:?}");
            }
            assert_eq!(step_gradient(&step).swatch.as_deref(), Some("Shading"));
            let gradient = step_gradient(&different_counts.at(t));
            assert!(!gradient.has_freeform_points());
            assert_eq!(gradient.swatch.as_deref(), Some("Shading"));
            let gradient = step_gradient(&different_colors.at(t));
            assert!(!gradient.has_freeform_points());
            let first = gradient.gradient.stops[0].color.to_rgb();
            assert!((first[1] - (1.0 - t as f32)).abs() < 1e-4, "from white to red: {first:?}");
        }
    }

    #[test]
    fn linked_freeform_stops_keep_points_automatic() {
        let mut g = red_to_blue(GradientKind::Freeform);
        g.gradient.stops[0].swatch = Some("Ink".into());
        g.gradient.stops[0].tint = 0.5;
        g.gradient.stops[0].color = g.gradient.stops[0].color.tinted(0.5);
        let wide = smooth_key((50.0, 50.0), (400.0, 100.0), gradient_fill(g.clone()), Paint::None, 0.0);
        let tall = smooth_key((450.0, 50.0), (100.0, 400.0), gradient_fill(g), Paint::None, 0.0);
        let step = Lerp::new(&wide, &tall, (None, None)).at(0.5);
        let gradient = step_gradient(&step);
        assert!(!gradient.has_freeform_points());
        assert_eq!(gradient.gradient.stops[0].swatch.as_deref(), Some("Ink"));
        assert_eq!(gradient.gradient.stops[0].tint, 0.5);
    }

    #[test]
    fn freeform_gradients_of_other_point_counts_switch_halfway_on_the_step() {
        let a = shaded_square(50.0, freeform_fill(50.0, &[Color::BLACK, Color::BLACK]));
        let b = shaded_square(450.0, freeform_fill(450.0, &[Color::WHITE, Color::WHITE, Color::WHITE]));
        let lerp = Lerp::new(&a, &b, (None, None));
        for (t, count) in [(0.25, 2), (0.75, 3)] {
            let step = lerp.at(t);
            let (points, bounds) = (step_points(&step), step.geometric_bounds().unwrap_or(Rect::ZERO));
            assert_eq!(points.len(), count);
            assert!(points.iter().all(|p| bounds.contains(p.at)), "{points:?} in {bounds:?}");
        }
    }

    #[test]
    fn a_solid_colors_the_points_of_a_freeform_gradient() {
        let solid = shaded_square(50.0, Paint::solid(Color::BLACK));
        let free = shaded_square(350.0, freeform_fill(350.0, &[Color::WHITE, Color::WHITE]));
        // Both steps are a quarter of the way from the solid to the freeform gradient.
        for (lerp, t) in [(Lerp::new(&solid, &free, (None, None)), 0.25), (Lerp::new(&free, &solid, (None, None)), 0.75)] {
            let points = step_points(&lerp.at(t));
            assert!(points.len() == 2 && points.iter().all(|p| (p.color.to_rgb()[0] - 0.25).abs() < 1e-4), "{points:?}");
            assert!(points[0].at.distance(Point::new(100.0, 50.0)) < 1e-6 && points[1].at.distance(Point::new(150.0, 50.0)) < 1e-6, "{points:?}");
        }
    }

    #[test]
    fn a_linear_gradient_is_sampled_at_a_freeform_gradients_points() {
        let green = Color::rgb8(0, 255, 0);
        let free = shaded_square(50.0, freeform_fill(50.0, &[green, green]));
        let linear = shaded_square(350.0, gradient_fill(red_to_blue(GradientKind::Linear)));
        for (lerp, t) in [(Lerp::new(&free, &linear, (None, None)), 0.75), (Lerp::new(&linear, &free, (None, None)), 0.25)] {
            let step = lerp.at(t);
            let (points, bounds) = (step_points(&step), step.geometric_bounds().unwrap_or(Rect::ZERO));
            assert_eq!((step_gradient(&step).gradient.kind, points.len()), (GradientKind::Freeform, 2));
            assert!(points.iter().all(|p| bounds.contains(p.at)), "{points:?} in {bounds:?}");
            // The points sit a quarter and three quarters along the linear gradient.
            let [left, right] = [points[0].color.to_rgb(), points[1].color.to_rgb()];
            assert!((left[1] - 0.25).abs() < 1e-4 && (right[1] - 0.25).abs() < 1e-4, "{left:?} {right:?}");
            assert!(left[0] > left[2] && right[2] > right[0], "{left:?} {right:?}");
        }
        // Nothing jumps halfway.
        let lerp = Lerp::new(&free, &linear, (None, None));
        let (before, after) = (step_points(&lerp.at(0.499)), step_points(&lerp.at(0.501)));
        assert_eq!(before.len(), 2);
        assert_eq!(after.len(), 2);
        assert!(before.iter().zip(&after).all(|(p, q)| (p.color.to_rgb()[1] - q.color.to_rgb()[1]).abs() < 0.01), "{before:?} {after:?}");
    }

    #[test]
    fn a_contour_gradient_still_switches_with_a_freeform_one() {
        let free = shaded_square(50.0, freeform_fill(50.0, &[Color::BLACK, Color::WHITE]));
        let contour = shaded_square(350.0, gradient_fill(red_to_blue(GradientKind::Contour)));
        let lerp = Lerp::new(&free, &contour, (None, None));
        assert_eq!(step_gradient(&lerp.at(0.75)).gradient.kind, GradientKind::Contour);
        let points = step_points(&lerp.at(0.25));
        assert!(points[0].at.distance(Point::new(100.0, 50.0)) < 1e-6, "{points:?}");
    }

    /// A separation plate clears a stroke's paint and keeps its gradient as the plate source, so
    /// the stroke still needs its contours to start as in its key on that plate.
    #[test]
    fn a_plate_cleared_path_gradient_still_depends_on_where_contours_start() {
        for (mode, kind, depends) in [
            (StrokeGradientMode::Along, GradientKind::Linear, true),
            (StrokeGradientMode::Across, GradientKind::Radial, true),
            (StrokeGradientMode::Within, GradientKind::Linear, false),
            (StrokeGradientMode::Along, GradientKind::Freeform, false),
        ] {
            let mut appearance = Appearance::default();
            appearance.set_stroke(Paint::Gradient(Box::new(GradientPaint::new(Gradient { kind, ..Gradient::default() }))));
            let stroke = appearance.stroke_mut().unwrap_or_else(|| panic!("a stroke"));
            stroke.gradient_mode = mode;
            stroke.plate_source = Some(Box::new(std::mem::replace(&mut stroke.paint, Paint::None)));
            assert_eq!(depends_on_start(stroke), depends, "{mode:?} {kind:?}");
        }
    }

    /// A dash pattern of zeros draws the stroke solid, so it does not tie the stroke to where its
    /// contours start.
    #[test]
    fn a_dash_pattern_that_draws_solid_does_not_depend_on_where_contours_start() {
        for (pattern, depends) in [(vec![0.0, 0.0], false), (vec![-1.0, 2.0], false), (vec![4.0, 2.0], true)] {
            let mut appearance = Appearance::default();
            appearance.set_stroke(Paint::solid(Color::BLACK));
            let stroke = appearance.stroke_mut().unwrap_or_else(|| panic!("a stroke"));
            stroke.dash = Some(Dash { pattern: pattern.clone(), ..Dash::default() });
            assert_eq!(depends_on_start(stroke), depends, "{pattern:?}");
        }
    }

    #[test]
    fn a_gradient_along_a_stroke_still_switches_with_a_freeform_one() {
        let stroked = |x: f64, paint: Paint, mode: StrokeGradientMode| {
            let mut n = smooth_key((x, 50.0), (100.0, 100.0), Paint::None, paint, 4.0);
            n.appearance.stroke_mut().unwrap_or_else(|| panic!("a stroke")).gradient_mode = mode;
            n
        };
        let free = stroked(50.0, freeform_fill(50.0, &[Color::BLACK, Color::WHITE]), StrokeGradientMode::Within);
        for (mode, kind) in [
            (StrokeGradientMode::Along, GradientKind::Linear),
            (StrokeGradientMode::Across, GradientKind::Linear),
            (StrokeGradientMode::Within, GradientKind::Freeform),
        ] {
            let other = stroked(350.0, gradient_fill(red_to_blue(GradientKind::Linear)), mode);
            let Paint::Gradient(g) = Lerp::new(&free, &other, (None, None)).at(0.75).appearance.stroke_paint() else { panic!("a gradient stroke") };
            assert_eq!(g.gradient.kind, kind, "{mode:?}");
        }
    }

    #[test]
    fn a_linked_gradient_still_switches_with_a_freeform_one() {
        let free = shaded_square(50.0, freeform_fill(50.0, &[Color::BLACK, Color::WHITE]));
        let mut g = red_to_blue(GradientKind::Linear);
        g.gradient.stops[0].swatch = Some("Ink".into());
        g.gradient.stops[0].tint = 0.5;
        g.gradient.stops[0].color = g.gradient.stops[0].color.tinted(0.5);
        let linear = shaded_square(350.0, placed_at(350.0, g));
        let step = Lerp::new(&free, &linear, (None, None)).at(0.75);
        let gradient = step_gradient(&step);
        assert_eq!(gradient.gradient.kind, GradientKind::Linear);
        assert_eq!(gradient.gradient.stops[0].swatch.as_deref(), Some("Ink"));
        assert_eq!(gradient.gradient.stops[0].tint, 0.5);
        let geom = step_geom(&step);
        assert!(geom.start.distance(Point::new(225.0, 50.0)) < 1e-6, "{geom:?}");
        assert!(geom.end.distance(Point::new(325.0, 50.0)) < 1e-6, "{geom:?}");

        let mut g = red_to_blue(GradientKind::Freeform);
        g.gradient.stops[0].swatch = Some("Ink".into());
        g.gradient.stops[0].tint = 0.5;
        g.gradient.stops[0].color = g.gradient.stops[0].color.tinted(0.5);
        let free = shaded_square(50.0, gradient_fill(g));
        let linear = shaded_square(350.0, gradient_fill(red_to_blue(GradientKind::Linear)));
        for (lerp, t) in [(Lerp::new(&free, &linear, (None, None)), 0.25), (Lerp::new(&linear, &free, (None, None)), 0.75)] {
            let gradient = step_gradient(&lerp.at(t));
            assert_eq!(gradient.gradient.kind, GradientKind::Freeform);
            assert!(!gradient.has_freeform_points());
            assert_eq!(gradient.gradient.stops[0].swatch.as_deref(), Some("Ink"));
            assert_eq!(gradient.gradient.stops[0].tint, 0.5);
        }
    }

    #[test]
    fn a_run_gradient_fits_the_nearer_keys_font() {
        let text = |font: &str, bounds: Rect, gradient: bool| {
            let style = crate::CharStyle { font_family: font.into(), size: 20.0, ..Default::default() };
            let mut t = crate::TextObject::point(Point::ZERO, "Hi", style);
            t.cached_bounds = Some(bounds);
            let mut g = red_to_blue(GradientKind::Linear);
            g.pin(bounds);
            t.runs[0].style.fill = if gradient { gradient_fill(g) } else { Paint::solid(Color::BLACK) };
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let (a_bounds, b_bounds) = (Rect::new(0.0, -16.0, 20.0, 4.0), Rect::new(2.0, -18.0, 42.0, 6.0));
        let a = text("Serif", a_bounds, true);
        let b = text("Sans", b_bounds, false);
        let lerp = Lerp::new(&a, &b, (None, None));
        for (fraction, font, bounds) in [(0.25, "Serif", a_bounds), (0.75, "Sans", b_bounds)] {
            let step = lerp.at(fraction);
            let NodeKind::Text(t) = &step.kind else { panic!("type") };
            assert_eq!(t.runs[0].style.font_family, font);
            assert_eq!(t.local_bounds(), bounds);
            let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("a gradient run") };
            let geom = g.geom.unwrap_or_else(|| panic!("a placed gradient"));
            assert!(geom.start.distance(Point::new(bounds.x0, bounds.center().y)) < 1e-6, "{geom:?}");
            assert!(geom.end.distance(Point::new(bounds.x1, bounds.center().y)) < 1e-6, "{geom:?}");
        }
    }

    #[test]
    fn fill_plate_source_gradients_fit_the_step() {
        let key = |x: f64, paints: bool, drawn: bool| {
            let mut n = shaded_square(x, if paints && drawn { Paint::solid(Color::BLACK) } else { Paint::None });
            let fill = n.appearance.fill_mut().unwrap_or_else(|| panic!("a fill"));
            fill.plate_source = paints.then(|| Box::new(placed_at(x, red_to_blue(GradientKind::Linear))));
            n
        };
        let fits = |fill: &crate::appearance::FillLayer, bounds: Rect| {
            let Some(Paint::Gradient(g)) = fill.plate_source.as_deref() else { panic!("a gradient plate source") };
            let geom = g.geom.unwrap_or_else(|| panic!("a placed gradient"));
            assert!(geom.start.distance(Point::new(bounds.x0, bounds.center().y)) < 1e-6, "{geom:?} in {bounds:?}");
            assert!(geom.end.distance(Point::new(bounds.x1, bounds.center().y)) < 1e-6, "{geom:?} in {bounds:?}");
        };
        for (a_paints, b_paints) in [(true, true), (true, false), (false, true)] {
            for drawn in [false, true] {
                let a = key(50.0, a_paints, drawn);
                let mut b = key(450.0, b_paints, drawn);
                for different_stacks in [false, true] {
                    if different_stacks {
                        let lower = key(450.0, true, drawn).appearance.fill().cloned().unwrap_or_else(|| panic!("a lower fill"));
                        b.appearance.items.insert(0, AppearanceItem::Fill(lower));
                    }
                    let lerp = Lerp::new(&a, &b, (None, None));
                    for fraction in [0.25, 0.75] {
                        let step = lerp.at_eased(fraction, 1.0 - fraction);
                        let bounds = step.geometric_bounds().unwrap_or_else(|| panic!("step bounds"));
                        fits(step.appearance.fill().unwrap_or_else(|| panic!("a top fill")), bounds);
                        if different_stacks && fraction < 0.5 {
                            let Some(AppearanceItem::Fill(lower)) = step.appearance.items.first() else { panic!("a lower fill") };
                            fits(lower, bounds);
                            assert_eq!(step.appearance.items.iter().filter(|item| item.is_fill()).count(), 2);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn run_plate_source_gradients_fit_the_step() {
        let text = |size: f64, width: f64, stroke_width: f64, fill_source: bool, stroke_source: bool| {
            let mut t = crate::TextObject::point(
                Point::ZERO,
                "Hi",
                crate::CharStyle { size, fill: Paint::None, stroke: Paint::None, stroke_width, ..Default::default() },
            );
            let bounds = Rect::new(0.0, -size, width, 0.0);
            t.cached_bounds = Some(bounds);
            let source = |bounds: Rect| {
                let mut g = red_to_blue(GradientKind::Linear);
                g.pin(bounds);
                Box::new(gradient_fill(g))
            };
            t.runs[0].style.fill_plate_source = fill_source.then(|| source(bounds));
            t.runs[0].style.stroke_plate_source = stroke_source.then(|| source(stroke_paint_bounds(bounds, stroke_width)));
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let fits = |source: Option<&Paint>, bounds: Rect| {
            let Some(Paint::Gradient(g)) = source else { panic!("a gradient plate source") };
            let geom = g.geom.unwrap_or_else(|| panic!("a placed gradient"));
            assert!(geom.start.distance(Point::new(bounds.x0, bounds.center().y)) < 1e-6, "{geom:?} in {bounds:?}");
            assert!(geom.end.distance(Point::new(bounds.x1, bounds.center().y)) < 1e-6, "{geom:?} in {bounds:?}");
        };
        // Both keys paint, only the front key paints, or the front key supplies only a fill.
        for (both, stroke) in [(true, true), (false, true), (false, false)] {
            let a = text(10.0, 20.0, 2.0, both, both && stroke);
            let b = text(30.0, 60.0, 10.0, true, stroke);
            let lerp = Lerp::new(&a, &b, (None, None));
            for fraction in [0.25, 0.75] {
                let step = lerp.at_eased(fraction, 1.0 - fraction);
                let NodeKind::Text(t) = &step.kind else { panic!("type") };
                let style = &t.runs[0].style;
                let bounds = Rect::new(0.0, -lerp_f64(10.0, 30.0, fraction), lerp_f64(20.0, 60.0, fraction), 0.0);
                fits(style.fill_plate_source.as_deref(), bounds);
                if stroke {
                    let width = if both { lerp_f64(2.0, 10.0, fraction) } else { 10.0 * fraction };
                    fits(style.stroke_plate_source.as_deref(), stroke_paint_bounds(bounds, width));
                } else {
                    assert!(style.stroke_plate_source.is_none());
                }
            }
        }
    }

    #[test]
    fn a_run_gradient_grows_with_a_later_runs_size() {
        let text = |tail: &str, size: f64, width: f64, gradient: bool| {
            let mut t = crate::TextObject::point(Point::ZERO, "é", crate::CharStyle { size: 10.0, ..Default::default() });
            t.runs.push(crate::TextRun::new(tail, crate::CharStyle { size, ..Default::default() }));
            t.cached_bounds = Some(Rect::new(0.0, -8.0, width, 4.0));
            if gradient {
                let mut g = red_to_blue(GradientKind::Linear);
                g.pin(t.local_bounds());
                t.runs[0].style.fill = gradient_fill(g);
            } else {
                t.runs[0].style.fill = Paint::solid(Color::BLACK);
            }
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let a = text("abc", 10.0, 100.0, true);
        for (tail, width) in [("abc", 120.0), ("def", 137.5)] {
            let b = text(tail, 30.0, 180.0, false);
            let step = Lerp::new(&a, &b, (None, None)).at(0.25);
            let NodeKind::Text(t) = &step.kind else { panic!("type") };
            let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("a gradient run") };
            let geom = g.geom.unwrap_or_else(|| panic!("a placed gradient"));
            // Three of the four characters grow from 10 to 15 points, so the estimate grows by 37.5%.
            // Matching text instead follows the measured widths of the keys.
            assert!((geom.length() - width).abs() < 1e-6, "{tail}: {geom:?}");
        }
    }

    #[test]
    fn a_run_gradient_keeps_its_height_with_fixed_leading() {
        let text = |size: f64, gradient: bool| {
            let style = crate::CharStyle { size, leading: Some(40.0), ..Default::default() };
            let mut t = crate::TextObject::point(Point::ZERO, if gradient { "Hi\nHi" } else { "Ho\nHo" }, style);
            let mut g = GradientPaint { angle: 90.0, ..red_to_blue(GradientKind::Linear) };
            g.pin(t.local_bounds());
            t.runs[0].style.fill = if gradient { gradient_fill(g) } else { Paint::solid(Color::BLACK) };
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let step = Lerp::new(&text(10.0, true), &text(30.0, false), (None, None)).at(0.25);
        let NodeKind::Text(t) = &step.kind else { panic!("type") };
        let Paint::Gradient(g) = &t.runs[0].style.fill else { panic!("a gradient run") };
        let geom = g.geom.unwrap_or_else(|| panic!("a placed gradient"));
        let bounds = t.local_bounds();
        assert!((geom.length() - bounds.height()).abs() < 1e-6, "{geom:?}");
        assert!(geom.start.distance(Point::new(bounds.center().x, bounds.y1)) < 1e-6, "{geom:?} in {bounds:?}");
        assert!(geom.end.distance(Point::new(bounds.center().x, bounds.y0)) < 1e-6, "{geom:?} in {bounds:?}");
    }

    #[test]
    fn a_type_path_gradient_moves_with_the_frame_of_its_step() {
        let area = |x: f64| {
            let mut t = crate::TextObject::point(Point::ZERO, "Hi", crate::CharStyle::default());
            t.kind = crate::text::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
            t.xf = Affine::translate((x, 0.0));
            t.type_path_paint = Some(Box::new(Appearance::basic(placed_at(x + 50.0, red_to_blue(GradientKind::Linear)), Paint::None, 0.0)));
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let step = Lerp::new(&area(0.0), &area(300.0), (None, None)).at(0.25);
        let NodeKind::Text(t) = &step.kind else { panic!("type") };
        let Some(Paint::Gradient(g)) = t.type_path_paint.as_deref().map(Appearance::fill_paint) else { panic!("a gradient frame") };
        assert!(g.geom.is_some_and(|g| g.start.distance(Point::new(75.0, 50.0)) < 1e-6), "{g:?}");
    }

    #[test]
    fn gradients_with_different_stop_counts_interpolate() {
        let g = |stops: &[(f32, Color)]| {
            let gradient = Gradient { stops: stops.iter().map(|(o, c)| GradientStop::new(*o, *c)).collect(), ..Gradient::default() };
            Paint::Gradient(Box::new(GradientPaint::new(gradient)))
        };
        let a = g(&[(0.0, Color::BLACK), (1.0, Color::BLACK)]);
        let b = g(&[(0.0, Color::WHITE), (0.5, Color::WHITE), (1.0, Color::WHITE)]);
        let Paint::Gradient(m) = lerp_paint(&a, &b, 0.25) else { panic!() };
        assert_eq!(m.gradient.stops.len(), 3);
        assert!(m.gradient.stops.iter().all(|s| (s.color.to_rgb()[0] - 0.25).abs() < 1e-4), "{:?}", m.gradient.stops);
    }

    #[test]
    fn dashes_and_profiles_interpolate() {
        let d = lerp_dash(Some(&Dash { pattern: vec![10.0, 10.0], ..Default::default() }), None, 0.5).unwrap();
        assert_eq!(d.pattern, vec![15.0, 5.0]);
        let d =
            lerp_dash(Some(&Dash { pattern: vec![4.0], ..Default::default() }), Some(&Dash { pattern: vec![2.0, 6.0], ..Default::default() }), 0.5);
        assert_eq!(d.unwrap().pattern, vec![3.0, 5.0]);
        let p = lerp_profile(Some(&WidthProfile::lens()), None, 0.5).unwrap();
        assert_eq!(p.at(0.0), (0.5, 0.5));
        assert_eq!(p.at(0.5), (1.0, 1.0));
    }

    #[test]
    fn identical_long_dash_patterns_are_preserved() {
        let a = Dash { pattern: (1..=14).map(f64::from).collect(), offset: 2.0, align_corners: false };
        let b = Dash { pattern: a.pattern.clone(), offset: 6.0, align_corners: true };
        assert_eq!(lerp_dash(Some(&a), Some(&a), 0.5), Some(a.clone()));
        for (t, offset, align_corners) in [(0.25, 3.0, false), (0.5, 4.0, true), (0.75, 5.0, true)] {
            let Some(dash) = lerp_dash(Some(&a), Some(&b), t) else { panic!("expected a dash pattern at t = {t}") };
            assert_eq!(dash.pattern, a.pattern);
            assert_eq!(dash.offset, offset);
            assert_eq!(dash.align_corners, align_corners);
        }
    }

    #[test]
    fn pen_pressure_tilt_and_angles_interpolate_for_brushes() {
        let stroked = |pressure: Option<f64>, tilt: Option<f64>, bearing: Option<f64>| {
            let mut ap = Appearance::default();
            ap.set_stroke(Paint::solid(Color::BLACK));
            if let Some(s) = ap.stroke_mut() {
                s.brush = Some("Pressure Round".into());
                s.pressure = pressure.map(|p| PressureProfile { points: vec![(0.0, p), (1.0, p)] });
                s.tilt = tilt.map(|p| PressureProfile { points: vec![(0.0, p), (1.0, p)] });
                s.bearing = bearing.map(|a| AngleProfile { points: vec![(0.0, a), (1.0, a)] });
            }
            ap
        };
        let at = |ap: &Appearance, f: f64| {
            let s = ap.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
            let read = |p: Option<&PressureProfile>| p.map_or(PressureProfile::MID, |p| p.at(f));
            (read(s.pressure.as_ref()), read(s.tilt.as_ref()), s.bearing.as_ref().map_or(0.0, |p| p.at(f)))
        };
        let (light, heavy) = (stroked(Some(0.0), Some(0.2), Some(170.0)), stroked(Some(1.0), Some(0.6), Some(-170.0)));
        let (p, tilt, bearing) = at(&lerp_appearance(&light, &heavy, 0.25), 0.5);
        assert!((p - 0.25).abs() < 1e-9 && (tilt - 0.3).abs() < 1e-9, "a quarter of the way: {p} {tilt}");
        assert!((bearing - 175.0).abs() < 1e-9, "the angle turns the shorter way round, through 180°: {bearing}");
        assert!((at(&lerp_appearance(&light, &heavy, 0.5), 0.5).2.abs() - 180.0).abs() < 1e-9);
        // A stroke drawn without a recording reads as half pressure, half tilt and 0°.
        let plain = stroked(None, None, None);
        let (p, tilt, bearing) = at(&lerp_appearance(&heavy, &plain, 0.5), 0.0);
        assert!((p - 0.75).abs() < 1e-9 && (tilt - 0.55).abs() < 1e-9 && (bearing + 85.0).abs() < 1e-9, "{p} {tilt} {bearing}");
        // Profiles that vary along the stroke interpolate at each position.
        let mut ramp = stroked(None, None, None);
        if let Some(s) = ramp.stroke_mut() {
            s.pressure = Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] });
        }
        let mid = lerp_appearance(&ramp, &heavy, 0.5);
        assert!((at(&mid, 0.0).0 - 0.5).abs() < 1e-9 && (at(&mid, 0.5).0 - 0.75).abs() < 1e-9, "{:?}", mid.stroke().map(|s| &s.pressure));
        // A step in a recording (two samples at one position) stays a step.
        let mut stepped = stroked(None, None, None);
        if let Some(s) = stepped.stroke_mut() {
            s.pressure = Some(PressureProfile { points: vec![(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (1.0, 1.0)] });
        }
        let mid = lerp_appearance(&stepped, &stepped, 0.5);
        assert!(at(&mid, 0.25).0.abs() < 1e-9 && (at(&mid, 0.75).0 - 1.0).abs() < 1e-9, "{:?}", mid.stroke().map(|s| &s.pressure));
        // A whole turn recorded along a stroke stays a whole turn in the steps.
        let mut turning = stroked(None, None, None);
        if let Some(s) = turning.stroke_mut() {
            s.rotation = Some(AngleProfile { points: vec![(0.0, 0.0), (1.0, 360.0)] });
        }
        let rot = |ap: &Appearance, f: f64| ap.stroke().and_then(|s| s.rotation.as_ref()).map_or(0.0, |p| p.at(f));
        let same = lerp_appearance(&turning, &turning, 0.5);
        assert!((rot(&same, 0.25) - 90.0).abs() < 1e-9 && (rot(&same, 0.5).abs() - 180.0).abs() < 1e-9, "{:?}", same.stroke().map(|s| &s.rotation));
        let half = lerp_appearance(&turning, &plain, 0.5);
        assert!((rot(&half, 0.5) - 90.0).abs() < 1e-9 && (rot(&half, 1.0).abs() - 180.0).abs() < 1e-9, "{:?}", half.stroke().map(|s| &s.rotation));
        // Neither key has a recording: the steps have none either.
        let none = lerp_appearance(&plain, &plain, 0.5);
        let s = none.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
        assert!(s.pressure.is_none() && s.tilt.is_none() && s.bearing.is_none() && s.rotation.is_none());
    }

    #[test]
    fn a_point_near_the_other_keys_step_keeps_the_step() {
        let flat = PressureProfile { points: vec![(0.0, 0.0), (0.4999995, 0.0), (1.0, 0.0)] };
        let stepped = PressureProfile { points: vec![(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (1.0, 1.0)] };
        let p = lerp_pressure(Some(&flat), Some(&stepped), 1.0, None).unwrap_or_default();
        assert!((p.at(0.75) - 1.0).abs() < 1e-9, "{p:?}");
        let narrow = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.4999995, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        let stepped = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5, 1.0, 1.0), (0.5, 0.0, 0.0), (1.0, 0.0, 0.0)] };
        let w = lerp_profile(Some(&narrow), Some(&stepped), 1.0).unwrap_or_default();
        assert!(w.at(0.75).0.abs() < 1e-9, "{w:?}");
        // The other key's step doesn't reshape a smooth profile's curve.
        let early = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.0), (0.25, 0.5, 0.5), (1.0, 0.5, 0.5)] };
        let w = lerp_profile(Some(&WidthProfile::lens()), Some(&early), 0.0).unwrap_or_default();
        for u in [0.1, 0.125, 0.2, 0.3, 0.4] {
            let (got, want) = (w.at(u).0, WidthProfile::lens().at(u).0);
            assert!((got - want).abs() < 5e-3, "at {u}: {got} for {want}: {w:?}");
        }
        let lens = WidthProfile::lens();
        assert_eq!(lerp_profile(Some(&lens), Some(&lens), 0.5).and_then(|p| p.preset_id()), Some("lens"));
    }

    /// Between keys whose widths run on across the start of a closed path, so do the steps' widths;
    /// a key with ends of its own keeps them. A key turned to start elsewhere stays smooth too.
    #[test]
    fn steps_between_smooth_seams_have_smooth_seams() {
        let looped = |at: f64, width: f64| {
            let mut points = vec![(0.0, 1.0, 1.0), (at, width, width), (at + 0.5, 1.0, 1.0), (1.0, 1.0, 1.0)];
            WidthProfile::snap_seam(&mut points);
            WidthProfile { points }
        };
        let (a, b) = (looped(0.25, 6.0), looped(0.1, 3.0));
        for other in [Some(&b), None] {
            let step = lerp_profile(Some(&a), other, 0.5).unwrap();
            assert!(step.smooth_seam(), "{step:?}");
        }
        let near = looped(0.000005, 6.0);
        assert!(near.smooth_seam());
        let step = lerp_profile(Some(&near), Some(&b), 0.5).unwrap();
        assert!(step.smooth_seam(), "{step:?}");
        // An even width's points beside or at the start, a step of equal widths among them, do not
        // part the seam pair.
        for beside in [vec![5e-7, 1.0 - 5e-7], vec![0.0, 1.0]] {
            let mut points: Vec<(f64, f64, f64)> = vec![(0.0, 2.0, 2.0), (1.0, 2.0, 2.0)];
            points.extend(beside.into_iter().map(|t| (t, 2.0, 2.0)));
            points.sort_by(|p, q| p.0.total_cmp(&q.0));
            let even = WidthProfile { points };
            let step = lerp_profile(Some(&a), Some(&even), 0.5).unwrap();
            assert!(step.smooth_seam(), "{step:?}");
            assert!((step.at(0.0).0 - (a.at(0.0).0 + 2.0) / 2.0).abs() < 5e-3, "{step:?}");
        }
        let step = lerp_profile(Some(&a), Some(&WidthProfile::lens()), 0.5).unwrap();
        assert!(!step.smooth_seam() && (step.at(0.0).0 - a.at(0.0).0 / 2.0).abs() < 1e-9, "{step:?}");
        let own = WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.25, 6.0, 6.0), (0.75, 1.0, 1.0), (1.0, 1.0, 1.0)] };
        assert!(!own.smooth_seam());
        let step = lerp_profile(Some(&a), Some(&own), 0.0).unwrap();
        for u in [0.1, 0.9] {
            assert!((step.at(u).0 - a.at(u).0).abs() < 5e-3, "at {u}: {step:?}");
        }

        for reversed in [false, true] {
            let turned = reorient_profile_points(&a, Orient { start: 0.4, reversed, closed: true, fold: None });
            assert!(turned.smooth_seam(), "{turned:?}");
            for u in [0.05, 0.3, 0.7, 0.95] {
                let from = if reversed { 0.4 - u } else { 0.4 + u };
                assert!((turned.at(u).0 - a.at(from.rem_euclid(1.0)).0).abs() < 1e-6, "{reversed} at {u}: {turned:?}");
            }
        }
    }

    /// Two keys with width points at the same places, one smooth across the start and one not, are
    /// charged to the step budget for the samples each step gets between the points. Two that read
    /// their points alike are charged for the points alone, and other keys for theirs and the
    /// samples between.
    #[test]
    fn samples_between_unlike_seams_are_charged() {
        let n = 4 * MAX_BLEND_PROFILE_POINTS;
        let dense = |count: usize, end: f64| {
            let mut points: Vec<_> = (0..count).map(|i| (i as f64 / (count - 1) as f64, 1.0 + (i % 2) as f64, 1.0)).collect();
            points[0].1 = end;
            points[count - 1].1 = end;
            WidthProfile { points }
        };
        let own = dense(n, 5.0);
        let mut smooth = own.clone();
        WidthProfile::snap_seam(&mut smooth.points);
        assert!(smooth.smooth_seam() && !own.smooth_seam());
        let key = |p: Option<&WidthProfile>, start: f64| {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
            stroke.profile = p.cloned();
            stroke.profile_start = start;
            Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }
        };
        let closed = (StrokeClosure::Closed, StrokeClosure::Closed);
        let weight = |x: &WidthProfile, y: &WidthProfile| appearance_profile_weight(&key(Some(x), 0.0), &key(Some(y), 0.0), closed);
        for (x, y, want) in [(&smooth, &own, 2 * n - 1), (&own, &own, n), (&smooth, &smooth, n)] {
            let made = PreparedProfile::new(Some(x), Some(y), None).samples.len();
            assert_eq!(made, want);
            assert_eq!(weight(x, y), profile_tuple_weight(made));
        }
        let (x, y) = (dense(600, 5.0), dense(601, 5.0));
        let made = PreparedProfile::new(Some(&x), Some(&y), None).samples.len();
        assert!(made > 3000, "{made}");
        assert_eq!(weight(&x, &y), profile_tuple_weight(made));

        // Two profiles of 512 points have few enough to cost nothing, until samples are added
        // between them. The same holds for one of them and a stroke without a profile.
        let own = dense(MAX_BLEND_PROFILE_POINTS, 5.0);
        let mut smooth = own.clone();
        WidthProfile::snap_seam(&mut smooth.points);
        for (x, y, want) in [(&smooth, Some(&own), 4089), (&own, None, 4089), (&own, Some(&own), 512), (&smooth, Some(&smooth), 512)] {
            for (x, y) in [(Some(x), y), (y, Some(x))] {
                assert_eq!(PreparedProfile::new(x, y, None).samples.len(), want);
                assert_eq!(appearance_profile_weight(&key(x, 0.0), &key(y, 0.0), closed), profile_tuple_weight(want));
            }
        }
        // Points too close together for samples between them are charged for themselves alone.
        let at = |i: usize| ((i / 8) as f64 + (i % 8) as f64 * 1e-8) / (63.0 + 7e-8);
        let close = WidthProfile { points: (0..512).map(|i| (at(i), 1.0 + (i % 2) as f64, 1.0)).collect() };
        assert_eq!(PreparedProfile::new(Some(&close), None, None).samples.len(), 953);
        assert_eq!(appearance_profile_weight(&key(Some(&close), 0.0), &key(None, 0.0), closed), 0);
        // Profiles that start at different places are thinned instead, and cost nothing here.
        let (a, b) = (key(Some(&smooth), 0.0), key(Some(&own), 0.25));
        let (Some(x), Some(y)) = (a.stroke(), b.stroke()) else { panic!("strokes") };
        let made = prepare_stroke_profile(x, y, closed).expect("the starts differ").samples.len();
        assert_eq!((profile_tuple_weight(made), appearance_profile_weight(&a, &b, closed)), (0, 0), "{made}");
        // Short profiles cost nothing.
        let (x, y) = (dense(60, 5.0), dense(61, 5.0));
        assert_eq!(weight(&x, &y), 0);
        assert_eq!(profile_tuple_weight(PreparedProfile::new(Some(&x), Some(&y), None).samples.len()), 0);
    }

    /// A closed square in a row of keys, its stroke's width profile started at `start`.
    fn profiled_square(i: usize, profile: &WidthProfile, start: f64) -> Node {
        let x = 100.0 * i as f64;
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        let stroke = appearance.stroke_mut().unwrap();
        stroke.profile = Some(profile.clone());
        stroke.profile_start = start;
        Node::path(NodeId(i as u64 + 1), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), appearance)
    }

    /// `count` width points evenly along a path, every other one twice as wide.
    fn zigzag_profile(count: usize) -> WidthProfile {
        WidthProfile { points: (0..count).map(|i| (i as f64 / (count - 1) as f64, 1.0 + (i % 2) as f64, 1.0)).collect() }
    }

    /// 1000 steps between each pair of keys, every other key started at its second anchor.
    fn turned_spec(keys: usize) -> BlendSpec {
        BlendSpec { spacing: BlendSpacing::Steps(1000), starts: (0..keys).map(|i| Some((i % 2) as u32)).collect(), ..Default::default() }
    }

    /// The width points of the first step between `a` and `b`, each started where `turned_spec`
    /// starts it.
    fn turned_step_points(a: &Node, b: &Node) -> usize {
        Lerp::new(a, b, (Some(0), Some(1))).at(0.5).appearance.stroke().unwrap().profile.as_ref().unwrap().points.len()
    }

    /// What one step between each pair of `keys` is charged, itself included.
    fn step_costs(keys: &[Arc<Node>], spec: &BlendSpec) -> Vec<usize> {
        StepCount::default().steps(keys, spec, &vec![1; keys.len() - 1], 0, |_, _| ())
    }

    /// A key started elsewhere gets width points where its profile is cut, and each step samples
    /// between them. Profiles that cost nothing unturned are charged for these.
    #[test]
    fn the_step_budget_counts_the_points_a_turned_key_gains() {
        let keys: Vec<Arc<Node>> = (0..5).map(|i| Arc::new(profiled_square(i, &zigzag_profile(100), 0.0))).collect();
        let cost = 1 + profile_tuple_weight(turned_step_points(&keys[0], &keys[1]));
        assert_eq!(appearance_profile_weight(&keys[0].appearance, &keys[1].appearance, (StrokeClosure::Closed, StrokeClosure::Closed)), 0);
        assert!(cost > 40, "{cost}");
        let spec = turned_spec(5);
        let share = MAX_BLEND_STEPS * 1000 / (4000 * cost);
        assert!(share < 1000, "{share}");
        assert_eq!(blend_steps(&keys, &spec), vec![share; 4]);
        assert_eq!(blend_expand(&keys, &spec).len(), 5 + 4 * share);
        // Started alike, the keys' points stay at the same places and every step is kept.
        assert_eq!(blend_steps(&keys, &BlendSpec { starts: vec![], ..spec.clone() }), vec![1000; 4]);

        // Members of a group are charged the same, as are a member without a counterpart (a group is
        // not shared) and a path that blends to every member of a group.
        let group = |members: Vec<Node>| Arc::new(Node::group(NodeId(90), members.into_iter().map(Arc::new).collect()));
        let groups: Vec<Arc<Node>> = keys.iter().map(|k| group(vec![(**k).clone()])).collect();
        assert_eq!(step_costs(&groups, &spec), vec![cost; 4]);
        fn drawn_weight(n: &Node) -> usize {
            let own = n.appearance.stroke().and_then(|s| s.profile.as_ref()).map_or(0, |p| profile_tuple_weight(p.points.len()));
            own + n.children().into_iter().flatten().map(|c| drawn_weight(c)).sum::<usize>()
        }
        let long = profiled_square(4, &zigzag_profile(2 * MAX_BLEND_PROFILE_POINTS), 0.0);
        assert_eq!(node_profile_weight(&long), 0);
        let nested = |n: Node| (*group(vec![n])).clone();
        let alone = [group(vec![nested((*keys[0]).clone())]), group(vec![nested((*keys[1]).clone()), nested(long)])];
        let shared = [keys[0].clone(), group(vec![(*keys[1]).clone(), (*keys[2]).clone()])];
        for (pair, weight) in [(alone, 1), (shared, cost - 1)] {
            let drawn = drawn_weight(&Lerp::new(&pair[0], &pair[1], (None, Some(5))).at(0.5));
            assert_eq!(drawn, weight);
            assert_eq!(step_costs(&pair, &BlendSpec { starts: vec![None, Some(5)], ..spec.clone() }), vec![1 + drawn]);
        }
    }

    /// A step that copies a blend of turned keys is charged for the steps of that copy at any scale:
    /// width points that line up in the blend itself can be apart in a copy scaled unevenly.
    #[test]
    fn a_copied_blend_of_turned_keys_is_charged_for_any_scale() {
        for count in [4, 10, 40, 101, 400, 1200] {
            // The places of 101 points line up where the second key's start cuts them.
            let inner = |i: usize| {
                let children = (0..2).map(|j| Arc::new(profiled_square(10 * i + j, &zigzag_profile(count), 0.0))).collect();
                let spec = BlendSpec { spacing: BlendSpacing::Steps(20), ..turned_spec(2) };
                Arc::new(Node::new(NodeId(100 + i as u64), NodeKind::Blend { children, spec: Box::new(spec) }))
            };
            let blend = inner(1);
            let charged = step_costs(&[blend.clone(), inner(2)], &BlendSpec::default())[0];
            assert!(count > 4 || charged == 21, "a few points cost nothing at any scale: {charged}");
            for wide in [1.0, 1.7, 3.0] {
                let mut copy = (*blend).clone();
                copy.transform(Affine::scale_non_uniform(wide, 1.0), false);
                let keys = copy.children().unwrap();
                let made = 1 + 20 * (1 + profile_tuple_weight(turned_step_points(&keys[0], &keys[1])));
                assert!(made <= charged, "{count} points {wide} times as wide: {made} > {charged}");
            }
        }
    }

    /// A copied blend whose closed keys start at their own first anchors at every scale, by a pick
    /// or by the match stored when it was made, is not charged for points no copy gains.
    #[test]
    fn a_copied_blend_of_keys_that_keep_their_starts_is_charged_for_its_own_points() {
        let charged = |spec: &dyn Fn(&[Arc<Node>]) -> BlendSpec| {
            let inner = |i: usize| {
                let children: Vec<_> = (0..2).map(|j| Arc::new(profiled_square(10 * i + j, &zigzag_profile(101), 0.0))).collect();
                let spec = BlendSpec { spacing: BlendSpacing::Steps(20), ..spec(&children) };
                Arc::new(Node::new(NodeId(100 + i as u64), NodeKind::Blend { children, spec: Box::new(spec) }))
            };
            step_costs(&[inner(1), inner(2)], &BlendSpec::default())[0]
        };
        assert_eq!(charged(&|_| BlendSpec { starts: vec![Some(0), Some(0)], ..Default::default() }), 21);
        assert_eq!(charged(&|keys| BlendSpec { matches: blend_matches(keys, &BlendSpec::default()), ..Default::default() }), 21);
        // A pick past the anchors is no pick, and without either the keys are matched at each scale.
        assert!(charged(&|_| BlendSpec { starts: vec![Some(9), None], ..Default::default() }) > 21);
        assert!(charged(&|_| BlendSpec::default()) > 21);
    }

    /// Open keys can only be reversed. Even points stay at the same places then and cost nothing in
    /// a copied blend, while uneven ones are charged for the samples between them.
    #[test]
    fn a_copied_blend_of_open_keys_is_charged_for_either_direction() {
        let uneven = WidthProfile { points: zigzag_profile(128).points.iter().map(|&(t, l, r)| (t * t, l, r)).collect() };
        for (profile, even) in [(zigzag_profile(128), true), (uneven, false)] {
            let inner = |i: usize| {
                let open = |j: usize| {
                    let mut key = profiled_square(10 * i + j, &profile, 0.0);
                    if let NodeKind::Path { path, .. } = &mut key.kind {
                        path.subpaths[0].closed = false;
                    }
                    Arc::new(key)
                };
                let spec = BlendSpec { spacing: BlendSpacing::Steps(20), ..Default::default() };
                Arc::new(Node::new(NodeId(100 + i as u64), NodeKind::Blend { children: vec![open(0), open(1)], spec: Box::new(spec) }))
            };
            let charged = step_costs(&[inner(1), inner(2)], &BlendSpec::default())[0];
            assert_eq!(charged == 21, even, "{charged}");
        }
    }

    /// Starting keys elsewhere can also bring their profiles to different starts, which are thinned
    /// to fewer points than the keys' own places would make: every step is then kept.
    #[test]
    fn the_step_budget_keeps_every_step_when_turning_thins_the_profiles() {
        let mut smooth = zigzag_profile(MAX_BLEND_PROFILE_POINTS);
        WidthProfile::snap_seam(&mut smooth.points);
        let own = zigzag_profile(MAX_BLEND_PROFILE_POINTS);
        let keys: Vec<Arc<Node>> = (0..3).map(|i| Arc::new(profiled_square(i, if i % 2 == 0 { &own } else { &smooth }, 0.25))).collect();
        assert_eq!(profile_tuple_weight(turned_step_points(&keys[0], &keys[1])), 0);
        let spec = turned_spec(3);
        assert!(blend_steps(&keys, &BlendSpec { starts: vec![], ..spec.clone() })[0] < 1000, "started alike, the samples between are charged");
        assert_eq!(blend_steps(&keys, &spec), vec![1000; 2]);
    }

    /// Drawing a blend prepares each pair of keys once, the count of its steps included, also when
    /// the caller is charged for the steps before they are made. Counting the steps of keys whose
    /// width profiles are too short to cost anything prepares none.
    #[test]
    fn drawing_a_blend_of_turned_keys_prepares_each_pair_once() {
        let prepared = |run: &dyn Fn()| {
            PREPARED_PAIRS.with(|pairs| pairs.set(0));
            run();
            PREPARED_PAIRS.with(std::cell::Cell::get)
        };
        let keys = |profile: &WidthProfile| (0..3).map(|i| Arc::new(profiled_square(i, profile, 0.0))).collect::<Vec<_>>();
        let spec = BlendSpec { spacing: BlendSpacing::Steps(4), ..turned_spec(3) };
        let dense = keys(&zigzag_profile(100));
        let blend = Node::new(NodeId(9), NodeKind::Blend { children: dense.clone(), spec: Box::new(spec.clone()) });
        assert_eq!(prepared(&|| assert_eq!(blend_steps(&dense, &spec), vec![4, 4])), 2);
        assert_eq!(prepared(&|| assert_eq!(blend_expand(&dense, &spec).len(), 11)), 2);
        let charged = std::cell::Cell::new(0);
        let charge = |cost: usize| {
            charged.set(charged.get() + cost);
            true
        };
        let hooks = crate::live::Hooks { reserve: Some(&charge), ..Default::default() };
        assert_eq!(prepared(&|| assert_eq!(crate::live::expanded_group_hooks(&blend, hooks).children().unwrap().len(), 11)), 2);
        assert!(charged.get() >= 11, "{}", charged.get());
        let lens = keys(&WidthProfile::lens());
        assert_eq!(prepared(&|| assert_eq!(blend_steps(&lens, &spec), vec![4, 4])), 0);
        assert_eq!(profile_tuple_weight(turned_step_points(&lens[0], &lens[1])), 0);
        // Pairs that make no steps are not prepared: none asked for, or no room beside the keys' own.
        let far = BlendSpec { spacing: BlendSpacing::Distance(500.0), ..spec.clone() };
        assert_eq!(prepared(&|| assert_eq!(blend_expand(&dense, &far).len(), 3)), 0);
        assert_eq!(prepared(&|| drop(StepCount::default().steps(&dense, &spec, &[4, 4], MAX_BLEND_STEPS, |_, _| ()))), 0);
        // Nor is a pair whose share of the budget is none however little each step weighs.
        assert_eq!(prepared(&|| drop(StepCount::default().steps(&dense, &spec, &[1, MAX_BLEND_STEPS], 0, |_, _| ()))), 1);
        // A caller without room for the keys prepares none.
        let refuse = |cost| cost == 0;
        let hooks = crate::live::Hooks { reserve: Some(&refuse), ..Default::default() };
        assert_eq!(prepared(&|| assert_eq!(crate::live::expanded_group_hooks(&blend, hooks).children().unwrap().len(), 0)), 0);
        // Nor does one whose placement budget has no room for them, and the keys are charged to that
        // budget once.
        let hooks = crate::live::Hooks { reserve: Some(&|_| true), ..Default::default() };
        let placed = |mut left: usize, hooks: crate::live::Hooks| {
            let expand = || (crate::live::expanded_group_hooks(&blend, hooks).children().unwrap().len(), 0);
            let made = crate::live::with_placement_work(&mut left, expand).map(|(made, _)| made);
            (made, left)
        };
        assert_eq!(prepared(&|| assert_eq!(placed(2, hooks).0, None)), 0);
        assert_eq!(placed(64, hooks).0, Some(11));
        assert_eq!(placed(64, hooks), placed(64, crate::live::Hooks::default()));
        // The pairs kept between the count and the steps hold a limited number of points together.
        let pairs = 300;
        let many: Vec<_> = (0..=pairs).map(|i| Arc::new(profiled_square(i, &zigzag_profile(200), 0.0))).collect();
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..turned_spec(many.len()) };
        let kept = CountedBlend::new(&many, &spec).pairs;
        assert!(kept.values().map(Lerp::held_points).sum::<usize>() <= CountedBlend::MAX_POINTS);
        assert!(!kept.is_empty() && kept.len() < pairs, "{}", kept.len());
        assert_eq!(prepared(&|| assert_eq!(blend_expand(&many, &spec).len(), 2 * pairs + 1)), 2 * pairs - kept.len());
        // A pen recording counts, so a pair with a recording too long to hold is prepared again.
        let mut pen = (*dense[1]).clone();
        let samples = (0..=CountedBlend::MAX_POINTS).map(|i| (i as f64 / CountedBlend::MAX_POINTS as f64, 1.0)).collect();
        pen.appearance.stroke_mut().unwrap().pressure = Some(PressureProfile { points: samples });
        // So does a freeform gradient's points.
        let mut freeform = (*dense[1]).clone();
        let fill = freeform_fill(0.0, &vec![Color::BLACK; CountedBlend::MAX_POINTS]);
        freeform.appearance.items.insert(0, AppearanceItem::Fill(crate::FillLayer::new(fill.clone())));
        // And the paint a stroke had before it was drawn on a separation plate.
        let mut plate = (*dense[1]).clone();
        plate.appearance.stroke_mut().unwrap().plate_source = Some(Box::new(fill));
        // And the rest of what its rows copy, such as a dash pattern.
        let mut dashed = (*dense[1]).clone();
        let dash = crate::Dash { pattern: vec![1.0; CountedBlend::MAX_POINTS], ..Default::default() };
        dashed.appearance.stroke_mut().unwrap().dash = Some(dash);
        for key in [pen, freeform, plate, dashed] {
            let keys = [dense[0].clone(), Arc::new(key)];
            assert!(CountedBlend::new(&keys, &turned_spec(2)).pairs.is_empty());
        }
        // A group's own data counts beside its members', its name included.
        let kept = |name: usize| {
            let keys = [&dense[0], &dense[1]].map(|k| {
                let mut group = Node::group(NodeId(90), vec![k.clone()]);
                group.name = Some("n".repeat(name));
                Arc::new(group)
            });
            CountedBlend::new(&keys, &turned_spec(2)).pairs.len()
        };
        assert_eq!((kept(1), kept(CountedBlend::MAX_POINTS)), (1, 0));
    }

    /// A step between keys with other rows keeps the nearer key's lower strokes beside the top one,
    /// and is charged for them together, as they are drawn.
    #[test]
    fn a_step_is_charged_for_the_lower_strokes_it_keeps() {
        let key = |i: usize, start: f64, fills: bool| {
            let mut n = profiled_square(i, &zigzag_profile(2 * MAX_BLEND_PROFILE_POINTS), 0.0);
            let mut top = n.appearance.stroke().unwrap().clone();
            top.profile = Some(zigzag_profile(if i == 0 { 12 } else { MAX_BLEND_PROFILE_POINTS }));
            top.profile_start = start;
            n.appearance.items.push(AppearanceItem::Stroke(top));
            if fills {
                n.appearance.items.insert(0, AppearanceItem::Fill(crate::FillLayer::new(Paint::solid(Color::BLACK))));
            }
            Arc::new(n)
        };
        let drawn = |pair: &[Arc<Node>; 2], starts: (Option<u32>, Option<u32>)| {
            let lerp = Lerp::new(&pair[0], &pair[1], (starts.0.map(|s| s as usize), starts.1.map(|s| s as usize)));
            [0.25, 0.75].map(|t| copied_profile_weight(&lerp.at(t).appearance)).into_iter().max().unwrap()
        };
        let keys = [key(0, 0.0, false), key(1, 0.25, true)];
        for starts in [vec![], vec![Some(0), Some(1)], vec![Some(1), Some(1)]] {
            let picks = (starts.first().copied().flatten(), starts.get(1).copied().flatten());
            let spec = BlendSpec { starts, ..turned_spec(2) };
            let (cost, drawn) = (step_costs(&keys, &spec)[0], 1 + drawn(&keys, picks));
            assert!(cost >= drawn && cost <= drawn + 6, "{cost} for {drawn}, started at {picks:?}");
        }
        // Short top profiles with their points at the same places are counted as they are sampled.
        let short = [false, true].map(|fills| {
            let mut n = (*key(0, 0.0, fills)).clone();
            n.appearance.stroke_mut().unwrap().profile = Some(zigzag_profile(60));
            Arc::new(n)
        });
        assert_eq!(step_costs(&short, &turned_spec(2))[0], 1 + drawn(&short, (Some(0), Some(1))));
        assert_eq!(step_costs(&short, &BlendSpec { starts: vec![], ..turned_spec(2) }), vec![1 + profile_tuple_weight(1024 + 60)]);
    }

    /// The profile of an open key against a closed one, which already runs out and back in the
    /// prepared pair, is charged for those points once.
    #[test]
    fn a_folded_profile_is_charged_once() {
        let mut back = profiled_square(0, &zigzag_profile(2), 0.0);
        let stroke = back.appearance.stroke_mut().unwrap();
        stroke.paint = Paint::None;
        stroke.profile = None;
        let points = 3 * MAX_BLEND_PROFILE_POINTS;
        let mut front = profiled_square(1, &zigzag_profile(points), 0.0);
        if let NodeKind::Path { path, .. } = &mut front.kind {
            path.subpaths[0].closed = false;
        }
        let step = Lerp::new(&back, &front, (None, None)).at(0.5);
        let drawn = step.appearance.stroke().unwrap().profile.as_ref().unwrap().points.len();
        assert!((2 * points..2 * points + 100).contains(&drawn), "{drawn}");
        let cost = profile_tuple_weight(drawn);
        assert_eq!(step_costs(&[Arc::new(back), Arc::new(front)], &BlendSpec::default()), vec![1 + cost]);
    }

    /// Folded keys with width points in the same places are charged for the samples read between them.
    #[test]
    fn folded_width_points_in_the_same_places_are_charged_for_their_samples() {
        let points: Vec<(f64, f64)> = (0..=100).map(|i| (0.0, f64::from(i))).collect();
        let line = stroked_key(&points, false, |s| s.profile = Some(WidthProfile::taper_end()));
        let polygon = polygon_key(200, &[(0, 1.0), (100, 2.0), (100, 1.0), (200, 2.0)]);
        let blend = Lerp::new(&line, &polygon, (Some(0), Some(0)));
        let [x, y] = [&blend.a, &blend.b].map(|n| n.appearance.stroke().unwrap().profile.as_ref().unwrap());
        assert!(same_profile_positions(x, y), "{x:?}, {y:?}");
        let drawn = blend.at(0.5).appearance.stroke().unwrap().profile.as_ref().unwrap().points.len();
        let cost = profile_tuple_weight(drawn);
        assert!(cost > 0, "{drawn}");
        let spec = BlendSpec { starts: vec![Some(0); 2], ..Default::default() };
        assert_eq!(step_costs(&[Arc::new(line), Arc::new(polygon)], &spec), vec![1 + cost]);
    }

    /// A short profile of an open key gains points both when it runs out and back against a closed
    /// key and when that key's start cuts it, which together can cost something.
    #[test]
    fn a_short_folded_profile_is_charged_for_the_points_it_gains() {
        let mut closed = profiled_square(0, &zigzag_profile(2), 0.0);
        closed.appearance.stroke_mut().unwrap().profile = None;
        let profile = WidthProfile { points: (1..=7).map(|i| (f64::from(i) / 8.0, 1.0 + f64::from(i % 2), 1.0)).collect() };
        let mut open = profiled_square(1, &profile, 0.0);
        // Its ends are away from the closed key's start, so the folded path starts along it.
        if let NodeKind::Path { path, .. } = &mut open.kind {
            let around = [(110.0, 10.0), (110.0, 0.0), (100.0, 0.0), (100.0, 10.0), (109.0, 10.0)];
            *path = PathData::single(SubPath::polyline(&around.map(Point::from), false));
        }
        let step = Lerp::new(&closed, &open, (None, None)).at(0.5);
        let drawn = step.appearance.stroke().unwrap().profile.as_ref().unwrap().points.len();
        let cost = profile_tuple_weight(drawn);
        assert!(cost > 0, "{drawn}");
        assert_eq!(step_costs(&[Arc::new(closed), Arc::new(open)], &BlendSpec::default()), vec![1 + cost]);
    }

    #[test]
    fn stroke_profiles_turn_with_a_key_path_started_elsewhere() {
        let keyed = |path: PathData, edit: &dyn Fn(&mut StrokeLayer)| {
            let mut ap = Appearance::default();
            ap.set_stroke(Paint::solid(Color::BLACK));
            if let Some(s) = ap.stroke_mut() {
                edit(s);
            }
            Node::path(NodeId(1), path, ap)
        };
        let stroke = |n: &Node| n.appearance.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
        let pressure = |s: &StrokeLayer, f: f64| s.pressure.as_ref().map_or(PressureProfile::MID, |p| p.at(f));
        // An open key clicked at its last anchor runs the other way, and so do its pressure, its
        // width profile (whose sides swap) and its arrowheads.
        let line = |x: f64| PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 10.0, 0.0)], false));
        let light = keyed(line(0.0), &|s| s.pressure = Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 0.0)] }));
        let ramp = keyed(line(100.0), &|s| {
            s.pressure = Some(PressureProfile { points: vec![(0.0, 1.0), (1.0, 0.0)] });
            s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 0.0), (1.0, 0.0, 0.0)] });
            s.start_arrow = Some(Arrowhead::Triangle);
            s.arrow_scale = (200.0, 100.0);
        });
        let blend = Lerp::new(&light, &ramp, (None, Some(1)));
        let s = stroke(&blend.at(0.25));
        assert!(pressure(&s, 0.0).abs() < 1e-9 && (pressure(&s, 1.0) - 0.25).abs() < 1e-9, "{:?}", s.pressure);
        let s = stroke(&blend.at(1.0));
        assert_eq!(s.profile.as_ref().map(|p| p.at(1.0)), Some((0.0, 1.0)), "{:?}", s.profile);
        assert_eq!((s.start_arrow, s.end_arrow, s.arrow_scale), (None, Some(Arrowhead::Triangle), (100.0, 200.0)));
        // Open contours turn together, including their shared stroke recording.
        let two = |x: f64| {
            let sub = |y: f64| SubPath::polyline(&[Point::new(x, y), Point::new(x + 10.0, y)], false);
            PathData::new(vec![sub(0.0), sub(20.0)])
        };
        let ramps = keyed(two(100.0), &|s| s.pressure = Some(PressureProfile { points: vec![(0.0, 1.0), (1.0, 0.0)] }));
        let step = Lerp::new(&keyed(two(0.0), &|_| {}), &ramps, (None, Some(1))).at(1.0);
        let paths = &step.path_data().unwrap().subpaths;
        assert_eq!(paths[0].anchors[0].p, Point::new(110.0, 0.0));
        assert_eq!(paths[1].anchors[0].p, Point::new(110.0, 20.0));
        let s = stroke(&step);
        assert!(pressure(&s, 0.0).abs() < 1e-9 && (pressure(&s, 1.0) - 1.0).abs() < 1e-9, "{:?}", s.pressure);
        // A closed key started half way round starts its recordings there too, keeping the step
        // where its own start was and the whole turn its rotation makes.
        let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let plain = keyed(square(0.0), &|_| {});
        let turning = keyed(square(100.0), &|s| {
            s.pressure = Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] });
            s.rotation = Some(AngleProfile { points: vec![(0.0, 0.0), (1.0, 360.0)] });
            s.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.0, 0.0)] });
        });
        let blend = Lerp::new(&plain, &turning, (Some(0), Some(2)));
        let s = stroke(&blend.at(1.0));
        assert!((pressure(&s, 0.25) - 0.75).abs() < 1e-9 && (pressure(&s, 0.75) - 0.25).abs() < 1e-9, "{:?}", s.pressure);
        let width = s.profile.as_ref().map_or((1.0, 1.0), |p| p.at(0.75));
        assert!((width.0 - 0.75).abs() < 1e-6 && (width.1 - 0.75).abs() < 1e-6, "the width steps where the key started: {:?}", s.profile);
        // A width curve split by the new start keeps its shape.
        let lensed = keyed(square(100.0), &|s| s.profile = Some(WidthProfile::lens()));
        let s = stroke(&Lerp::new(&plain, &lensed, (Some(0), Some(1))).at(1.0));
        for u in [0.05, 0.125, 0.2, 0.6, 0.7, 0.74, 0.76, 0.8, 0.875, 0.95] {
            let (got, want) = (s.profile.as_ref().map_or(1.0, |p| p.at(u).0), WidthProfile::lens().at((u + 0.25) % 1.0).0);
            assert!((got - want).abs() < 2e-3, "at {u}: {got} for {want}: {:?}", s.profile);
        }
        let rot = |t: f64, f: f64| stroke(&blend.at(t)).rotation.as_ref().map_or(0.0, |p| p.unwrapped_at(f));
        assert!((craft_geom::normalize_deg(rot(1.0, 0.25)) + 90.0).abs() < 1e-6, "{:?}", s.rotation);
        assert!((rot(0.5, 0.499) - rot(0.5, 0.501)).abs() < 1.0, "no jump where the key started: {:?}", stroke(&blend.at(0.5)).rotation);
    }

    #[test]
    fn shifted_width_profile_start_blends_and_reverses() {
        let keyed = |path: PathData, edit: &dyn Fn(&mut StrokeLayer)| {
            let mut ap = Appearance::default();
            ap.set_stroke(Paint::solid(Color::BLACK));
            if let Some(s) = ap.stroke_mut() {
                edit(s);
            }
            Node::path(NodeId(1), path, ap)
        };
        let stroke = |n: &Node| n.appearance.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
        let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let plain = keyed(square(0.0), &|_| {});

        // A closed key with non-zero profile_start preserves its shifted profile when blended or reversed.
        let mut shifted = keyed(square(100.0), &|s| {
            s.profile = Some(WidthProfile::lens());
            s.profile_start = 0.25;
        });
        let mid = stroke(&Lerp::new(&plain, &shifted, (None, None)).at(1.0));
        assert_eq!(mid.profile_start, 0.0);
        assert!((mid.profile.as_ref().unwrap().at(0.75).0 - 1.0).abs() < 2e-3, "blended peak sits at 0.75");

        let mut sp_rev = shifted.path_data().unwrap().subpaths[0].clone();
        reverse_stroke_records(&mut shifted, &[true]);
        sp_rev.reverse();
        let s_rev = stroke(&shifted);
        // On reversed square, u = 0.5 is now A1 (which was old u = 0.25, profile_start), and u = 0 is A3 (old u = 0.75, peak 1.0).
        assert!((s_rev.profile_start - 0.5).abs() < 1e-9, "profile_start follows the reversed seam: {}", s_rev.profile_start);
        assert!((s_rev.profile.as_ref().unwrap().at(s_rev.profile_t(0.0, true)).0 - 1.0).abs() < 1e-6, "peak stays at A3");

        // Mixed open/closed keys preserve profile_start on closed subpaths without shifting open ones;
        // open keys discard dormant profile_start when folded.
        let mixed = keyed(
            PathData::new(vec![
                SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0)], true),
                SubPath::polyline(&[Point::new(0.0, 20.0), Point::new(10.0, 20.0)], false),
            ]),
            &|s| {
                s.profile = Some(WidthProfile::lens());
                s.profile_start = 0.25;
            },
        );
        let same_mixed = stroke(&Lerp::new(&mixed, &mixed, (None, None)).at(0.0));
        assert!((same_mixed.profile_start - 0.25).abs() < 1e-9);
        assert!((same_mixed.profile.as_ref().unwrap().at(0.5).0 - 1.0).abs() < 1e-6);

        let mut open_dormant = keyed(PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false)), &|s| {
            s.profile = Some(WidthProfile::lens());
            s.profile_start = 0.25;
        });
        reorient_strokes(&mut open_dormant, Orient { fold: Some(0.0), ..Orient::default() });
        let folded_open = stroke(&open_dormant);
        assert_eq!(folded_open.profile_start, 0.0);
        assert!((folded_open.profile.as_ref().unwrap().at(0.25).0 - 1.0).abs() < 1e-3, "folded lens peaks at 0.25/0.75");

        // Reversing an open line + 1-anchor closed subpath still reverses the profile with the path.
        let mut mixed_one_anchor = keyed(
            PathData::new(vec![
                SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false),
                SubPath::new(vec![Anchor::corner(Point::new(20.0, 0.0))], true),
            ]),
            &|s| s.profile = Some(WidthProfile::taper_start()),
        );
        reverse_stroke_records(&mut mixed_one_anchor, &[true, true]);
        let rev_mixed = stroke(&mixed_one_anchor);
        assert!(rev_mixed.profile.as_ref().unwrap().at(0.0).0 > 0.9, "reversed taperStart starts full width");
        assert!(rev_mixed.profile.as_ref().unwrap().at(1.0).0 < 1e-3, "reversed taperStart ends tapered");

        // Seam landing directly on a width point (profile_start = 0.5 on Lens peak) preserves the peak's curve.
        let half_shifted = keyed(square(100.0), &|s| {
            s.profile = Some(WidthProfile::lens());
            s.profile_start = 0.5;
        });
        let baked_half = stroke(&Lerp::new(&plain, &half_shifted, (None, None)).at(1.0));
        let got = baked_half.profile.as_ref().unwrap().at(0.1).0;
        let want = WidthProfile::lens().at(0.6).0;
        assert!((got - want).abs() < 2e-3, "peak seam at 0.5 keeps smooth tangent: got {got}, want {want}");

        // Equal offsets on identical closed keys keep profile_start and profile points intact without baking.
        let held = keyed(square(100.0), &|s| {
            s.profile = Some(WidthProfile { points: vec![(0.25, 1.0, 1.0), (0.75, 0.0, 0.0)] });
            s.profile_start = 0.125;
        });
        let mid_held = stroke(&Lerp::new(&held, &held, (None, None)).at(0.5));
        assert!((mid_held.profile_start - 0.125).abs() < 1e-9);
        assert!((mid_held.profile.as_ref().unwrap().at(mid_held.profile_t(0.5, true)).0 - 0.75).abs() < 1e-6);

        // Rotating a profile with held regions via shift preserves the linear ramp slope too.
        let baked_held = stroke(&Lerp::new(&plain, &held, (None, None)).at(1.0));
        assert!((baked_held.profile.as_ref().unwrap().at(0.5).0 - 0.75).abs() < 2e-3);

        // Reversing a mixed path whose closed contour has seam 0 also shifts its closed offset.
        let mut mixed_seam0 = keyed(
            PathData::new(vec![
                SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false),
                SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(0.0, 100.0), Point::new(0.0, 0.0)], true),
            ]),
            &|s| {
                s.profile = Some(WidthProfile::lens());
                s.profile_start = 0.25;
            },
        );
        reverse_stroke_records(&mut mixed_seam0, &[true, true]);
        assert!((stroke(&mixed_seam0).profile_start - 0.75).abs() < 1e-9);

        // Open line blended with a closed square holding profile_start keeps Open closure (doesn't classify as Mixed).
        let open_uniform = keyed(PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false)), &|_| {});
        assert_eq!(StrokeClosure::of(&open_uniform), StrokeClosure::Open);
        let sq_shifted = keyed(
            PathData::single(SubPath::polyline(
                &[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)],
                true,
            )),
            &|s| {
                s.profile = Some(WidthProfile::taper_start());
                s.profile_start = 0.25;
            },
        );
        let step = Lerp::new(&open_uniform, &sq_shifted, (Some(0), Some(0))).at(0.5);
        let open_to_sq = stroke(&step);
        assert_eq!(open_to_sq.profile_start, 0.0);
        // Three quarters of the way along the first side, wherever that side ends in the step.
        let along = 0.75 * arc_fraction(&step.path_data().unwrap().subpaths[0], 1);
        assert!((open_to_sq.profile.as_ref().unwrap().at(along).0 - 0.96875).abs() < 2e-3);

        // Groups classify closure by their member paths so open-only groups stay Open and groups
        // with closed members stay Closed (preserving their start offset).
        let bare_open =
            Node::path(NodeId(2), PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(20.0, 0.0)], false)), Appearance::default());
        let bare_sq = Node::path(
            NodeId(3),
            PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(20.0, 20.0), Point::new(0.0, 20.0)], true)),
            Appearance::default(),
        );
        let mut open_ap = Appearance::default();
        open_ap.set_stroke(Paint::solid(Color::BLACK));
        open_ap.stroke_mut().unwrap().profile_start = 0.25;
        let mut open_group = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(bare_open.clone())], clip: false });
        open_group.appearance = open_ap.into();
        let mut closed_ap = Appearance::default();
        closed_ap.set_stroke(Paint::solid(Color::BLACK));
        closed_ap.stroke_mut().unwrap().profile = Some(WidthProfile::taper_start());
        closed_ap.stroke_mut().unwrap().profile_start = 0.25;
        let mut closed_group = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(bare_sq.clone()), Arc::new(bare_sq)], clip: false });
        closed_group.appearance = closed_ap.into();
        let mixed_group = Node::new(
            NodeId(6),
            NodeKind::Group {
                children: vec![
                    Arc::new(bare_open),
                    Arc::new(Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default())),
                ],
                clip: false,
            },
        );
        assert_eq!(StrokeClosure::of(&open_group), StrokeClosure::Open);
        assert_eq!(StrokeClosure::of(&closed_group), StrokeClosure::Closed);
        assert_eq!(StrokeClosure::of(&mixed_group), StrokeClosure::Mixed);
        let open_grp_step = Lerp::new(&open_group, &closed_group, (None, None)).at(0.5);
        assert_eq!(stroke(&open_grp_step).profile_start, 0.0, "open-only group must keep unshifted blend");
        assert!(
            (stroke(&open_grp_step).profile.as_ref().unwrap().at(0.1875).0 - 0.96875).abs() < 2e-3,
            "open group blended with shifted closed group must shift closed side cleanly"
        );
    }

    #[test]
    fn mixed_reversal_and_point_blend_offsets() {
        let keyed = |path: PathData, edit: &dyn Fn(&mut StrokeLayer)| {
            let mut ap = Appearance::default();
            ap.set_stroke(Paint::solid(Color::BLACK));
            if let Some(s) = ap.stroke_mut() {
                edit(s);
            }
            Node::path(NodeId(1), path, ap)
        };
        let stroke = |n: &Node| n.appearance.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
        let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));

        // Mixed closed+open key whose every subpath reverses from seam 0 reverses its shared Taper Start profile too.
        let line_rev_a = keyed(
            PathData::new(vec![
                SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(50.0, 0.0), Point::new(50.0, 50.0)], true),
                SubPath::polyline(&[Point::new(0.0, 100.0), Point::new(100.0, 100.0)], false),
            ]),
            &|s| s.profile = Some(WidthProfile::taper_start()),
        );
        let line_rev_b = keyed(
            PathData::new(vec![
                SubPath::polyline(&[Point::new(200.0, 0.0), Point::new(200.0, 50.0), Point::new(250.0, 0.0)], true),
                SubPath::polyline(&[Point::new(200.0, 100.0), Point::new(300.0, 100.0)], false),
            ]),
            &|s| s.profile = Some(WidthProfile::taper_start()),
        );
        let mix_rev = stroke(&Lerp::new(&line_rev_a, &line_rev_b, (None, Some(4))).at(1.0));
        assert!(mix_rev.profile.as_ref().unwrap().at(0.0).0 > 0.9, "mixed reversed key keeps thin end at x=300 (now end)");
        assert!(mix_rev.profile.as_ref().unwrap().at(1.0).0 < 1e-3);

        // With nonzero profile_start = 0.25 on both mixed keys, reversing key B transforms its closed
        // offset to 0.75 while preserving the reversed profile table for its open line.
        let shifted_rev_a = keyed(
            PathData::new(vec![
                SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(50.0, 0.0), Point::new(50.0, 50.0)], true),
                SubPath::polyline(&[Point::new(0.0, 100.0), Point::new(100.0, 100.0)], false),
            ]),
            &|s| {
                s.profile = Some(WidthProfile::taper_start());
                s.profile_start = 0.25;
            },
        );
        let shifted_rev_b = keyed(
            PathData::new(vec![
                SubPath::polyline(&[Point::new(200.0, 0.0), Point::new(200.0, 50.0), Point::new(250.0, 0.0)], true),
                SubPath::polyline(&[Point::new(200.0, 100.0), Point::new(300.0, 100.0)], false),
            ]),
            &|s| {
                s.profile = Some(WidthProfile::taper_start());
                s.profile_start = 0.25;
            },
        );
        let mix_shifted = stroke(&Lerp::new(&shifted_rev_a, &shifted_rev_b, (None, Some(4))).at(1.0));
        assert!((mix_shifted.profile_start - 0.75).abs() < 1e-9, "reversed closed offset moves to 0.75: {}", mix_shifted.profile_start);
        assert!(mix_shifted.profile.as_ref().unwrap().at(0.0).0 > 0.9, "open line keeps thin end at x=300");
        assert!((mix_shifted.profile.as_ref().unwrap().at(mix_shifted.profile_t(0.125, true)).0 - 0.625).abs() < 2e-3);

        // Equal rotated closed offsets preserve original table + adjusted offset, and baking differing
        // offsets preserves adjacent unsampled spans' exact curve shape.
        let asymmetric = WidthProfile { points: vec![(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 1.25, 1.25)] };
        let want_at_75 = asymmetric.at(0.75).0;
        let rot_a = keyed(square(0.0), &|s| {
            s.profile = Some(asymmetric.clone());
            s.profile_start = 0.25;
        });
        let rot_b = keyed(square(100.0), &|s| {
            s.profile = Some(asymmetric.clone());
            s.profile_start = 0.25;
        });
        let same_rot = stroke(&Lerp::new(&rot_a, &rot_b, (Some(2), Some(2))).at(0.5));
        assert!((same_rot.profile_start - 0.75).abs() < 1e-9, "same rotated offset stays 0.75: {}", same_rot.profile_start);
        assert_eq!(same_rot.profile.as_ref().unwrap().points, asymmetric.points, "unbaked table preserved");
        assert!((same_rot.profile.as_ref().unwrap().at(same_rot.profile_t(0.5, true)).0 - want_at_75).abs() < 1e-12);

        let unshifted_a = keyed(square(0.0), &|s| s.profile = Some(asymmetric.clone()));
        let baked_rot = stroke(&Lerp::new(&unshifted_a, &rot_b, (Some(2), Some(2))).at(1.0));
        assert!((baked_rot.profile.as_ref().unwrap().at(0.5).0 - want_at_75).abs() < 5e-4, "baked adjacent span preserves {want_at_75}");

        // Blending an unstroked open 1-anchor point to a closed key with shifted Lens preserves the active offset.
        let unstroked_pt = Node::path(NodeId(1), PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0)], false)), Appearance::default());
        let pt_target = keyed(square(100.0), &|s| {
            s.profile = Some(WidthProfile::lens());
            s.profile_start = 0.25;
        });
        let shifted_mid = stroke(&Lerp::new(&unstroked_pt, &pt_target, (None, None)).at(0.5));
        assert!((shifted_mid.profile_start - 0.25).abs() < 1e-9, "copied closed offset stays active: {}", shifted_mid.profile_start);
        assert!((shifted_mid.profile.as_ref().unwrap().at(0.5).0 - 1.0).abs() < 1e-6);

        // If that open point had its own stroke with a dormant offset, it stays ignored while the closed key rotates onto 0.
        let stroked_pt = keyed(PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0)], false)), &|s| {
            s.profile = Some(WidthProfile::lens());
            s.profile_start = 0.375;
        });
        let dormant_blend = Lerp::new(&stroked_pt, &pt_target, (None, None));
        let dormant_0 = stroke(&dormant_blend.at(0.0));
        assert_eq!(dormant_0.profile_start, 0.0);
        assert!((dormant_0.profile.as_ref().unwrap().at(0.5).0 - 1.0).abs() < 1e-6);
        let dormant_mid = stroke(&dormant_blend.at(0.5));
        assert_eq!(dormant_mid.profile_start, 0.0);
        assert!((dormant_mid.profile.as_ref().unwrap().at(0.75).0 - 0.8125).abs() < 2e-3);
    }

    #[test]
    fn a_copied_open_key_stroke_drops_its_dormant_profile_start() {
        let unstroked = Appearance::default();
        let mut offset = Appearance::default();
        offset.set_stroke(Paint::solid(Color::BLACK));
        if let Some(s) = offset.stroke_mut() {
            s.profile = Some(WidthProfile::lens());
            s.profile_start = 0.125;
        }
        let start = |ap: &Appearance| ap.stroke().map_or(f64::NAN, |s| s.profile_start);
        // Only the open key has a stroke: the step copies it, without the offset it ignored.
        let copied = lerp_appearance_with_closure(&unstroked, &offset, 0.75, (StrokeClosure::Closed, StrokeClosure::Open));
        assert_eq!(start(&copied), 0.0);
        // A mixed key's closed contours use theirs, so it stays.
        let mixed = lerp_appearance_with_closure(&unstroked, &offset, 0.75, (StrokeClosure::Closed, StrokeClosure::Mixed));
        assert!((start(&mixed) - 0.125).abs() < 1e-12);
    }

    #[test]
    fn a_stylus_wheel_recording_turns_with_the_gradient_and_dashes_of_its_stroke() {
        let keyed = |path: PathData, edit: &dyn Fn(&mut StrokeLayer)| {
            let mut ap = Appearance::default();
            ap.set_stroke(Paint::solid(Color::BLACK));
            if let Some(s) = ap.stroke_mut() {
                edit(s);
            }
            Node::path(NodeId(1), path, ap)
        };
        let stroke = |n: &Node| n.appearance.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
        let wheel = |s: &StrokeLayer, f: f64| s.wheel.as_ref().map_or(PressureProfile::MID, |p| p.at(f));
        let light = |s: &StrokeLayer, u: f32| match &s.paint {
            Paint::Gradient(g) => g.gradient.sample(u).0.to_rgb().iter().sum::<f32>(),
            p => panic!("a gradient: {p:?}"),
        };
        let recorded = |s: &mut StrokeLayer| {
            s.wheel = Some(PressureProfile { points: vec![(0.0, 0.0), (1.0, 1.0)] });
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            s.gradient_mode = StrokeGradientMode::Along;
            s.dash = Some(Dash { pattern: vec![1.0, 2.0, 3.0, 1.5], offset: 0.75, align_corners: false });
        };
        // An open key clicked at its last anchor: the wheel runs the other way with the gradient
        // along it, and the dashes are read from its end.
        let line = |x: f64| PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 13.0, 0.0)], false));
        let key = keyed(line(100.0), &recorded);
        let s = stroke(&Lerp::new(&keyed(line(0.0), &|_| {}), &key, (None, Some(1))).at(1.0));
        assert!((wheel(&s, 0.0) - 1.0).abs() < 1e-9 && wheel(&s, 1.0).abs() < 1e-9, "{:?}", s.wheel);
        assert!(light(&s, 0.0) < 0.01 && light(&s, 1.0) > 2.99, "{:?}", s.paint);
        assert_ne!(s.dash, stroke(&key).dash, "the dashes turn too");
        // A closed key started half way round starts its wheel recording there, stepping where its
        // own start was, as its gradient does.
        let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let key = keyed(square(100.0), &recorded);
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &key, (Some(0), Some(2))).at(1.0));
        assert!((wheel(&s, 0.25) - 0.75).abs() < 1e-9 && (wheel(&s, 0.75) - 0.25).abs() < 1e-9, "{:?}", s.wheel);
        assert!((light(&s, 0.25) - 0.75).abs() < 0.02 && (light(&s, 0.75) - 2.25).abs() < 0.02, "{:?}", s.paint);
        // Half way through, a key without a recording counts as the wheel half way.
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &key, (Some(0), Some(2))).at(0.5));
        assert!((wheel(&s, 0.25) - 0.625).abs() < 1e-9, "{:?}", s.wheel);
    }

    #[test]
    fn stroke_gradients_and_dashes_turn_with_a_key_path_started_elsewhere() {
        let keyed = |path: PathData, edit: &dyn Fn(&mut StrokeLayer)| {
            let mut ap = Appearance::default();
            ap.set_stroke(Paint::solid(Color::BLACK));
            if let Some(s) = ap.stroke_mut() {
                edit(s);
            }
            Node::path(NodeId(1), path, ap)
        };
        let stroke = |n: &Node| n.appearance.stroke().cloned().unwrap_or_else(|| panic!("a stroke"));
        // How light the stroke's gradient is at `u` (0 black, 3 white).
        let light = |s: &StrokeLayer, u: f32| match &s.paint {
            Paint::Gradient(g) => g.gradient.sample(u).0.to_rgb().iter().sum::<f32>(),
            p => panic!("a gradient: {p:?}"),
        };
        // Whether dash pattern `d` draws a dash `at` this far along its subpath.
        let dash_at = |d: &Dash, at: f64| {
            let p = if d.pattern.len() % 2 == 1 { d.pattern.repeat(2) } else { d.pattern.clone() };
            let mut x = (at + d.offset).rem_euclid(p.iter().sum());
            for (i, v) in p.iter().enumerate() {
                if x < *v {
                    return i % 2 == 0;
                }
                x -= v;
            }
            false
        };
        let graded = |mode: StrokeGradientMode| {
            move |s: &mut StrokeLayer| {
                s.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
                s.gradient_mode = mode;
                s.dash = Some(Dash { pattern: vec![1.0, 2.0, 3.0, 1.5], offset: 0.75, align_corners: false });
            }
        };
        // An open key clicked at its last anchor runs the other way: a gradient along it or across
        // it (whose sides swap) runs the other way too, and its dashes are read from its end.
        let line = |x: f64| PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 13.0, 0.0)], false));
        let plain = keyed(line(0.0), &|_| {});
        for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
            let key = keyed(line(100.0), &graded(mode));
            let s = stroke(&Lerp::new(&plain, &key, (None, Some(1))).at(1.0));
            assert!(light(&s, 0.0) < 0.01 && light(&s, 1.0) > 2.99, "{mode:?}: {:?}", s.paint);
            let (own, d) = (stroke(&key).dash.unwrap_or_default(), s.dash.unwrap_or_default());
            for k in 1..130 {
                let u = k as f64 / 10.0 + 0.03;
                assert_eq!(dash_at(&d, u), dash_at(&own, 13.0 - u), "at {u}: {d:?}");
            }
        }
        // A closed key started half way round starts its gradient along it there too, stepping
        // where its own start was, and its dashes start there.
        let square = |x: f64| shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let key = keyed(square(100.0), &graded(StrokeGradientMode::Along));
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &key, (Some(0), Some(2))).at(1.0));
        for (u, want) in [(0.0, 1.5), (0.25, 0.75), (0.499, 0.0), (0.501, 3.0), (0.75, 2.25), (1.0, 1.5)] {
            assert!((light(&s, u) - want).abs() < 0.02, "at {u}: {} for {want}: {:?}", light(&s, u), s.paint);
        }
        let (own, d) = (stroke(&key).dash.unwrap_or_default(), s.dash.unwrap_or_default());
        for k in 1..200 {
            let u = k as f64 / 10.0 + 0.03;
            assert_eq!(dash_at(&d, u), dash_at(&own, u + 20.0), "at {u}: {d:?}");
        }
        // A closed key that winds the other way runs the other way from the same anchor: its
        // dashes are read back from the end of its own subpath, which is 40 long and not a whole
        // number of periods.
        let wound = |x: f64| {
            let mut p = square(x);
            for sp in &mut p.subpaths {
                sp.reverse();
            }
            p
        };
        let back = keyed(wound(100.0), &graded(StrokeGradientMode::Along));
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &back, (Some(0), Some(0))).at(1.0));
        let (own, d) = (stroke(&back).dash.unwrap_or_default(), s.dash.unwrap_or_default());
        for k in 1..400 {
            let u = k as f64 / 10.0 + 0.03;
            assert_eq!(dash_at(&d, u), dash_at(&own, 40.0 - u), "at {u}: {d:?}");
        }
        // Stops that reflect twice read the same either way; a link to a swatch stays.
        let reflected = keyed(line(100.0), &|s| {
            let mut g = Gradient { spread: GradientSpread::Reflect, repeats: 2, ..Gradient::default() };
            g.stops[1].swatch = Some("Ink".into());
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        assert_eq!(stroke(&Lerp::new(&plain, &reflected, (None, Some(1))).b).paint, stroke(&reflected).paint);
        let linked = keyed(square(100.0), &|s| {
            let mut g = Gradient::default();
            g.stops[1].swatch = Some("Ink".into());
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &linked, (Some(0), Some(2))).b);
        let links = match &s.paint {
            Paint::Gradient(g) => g.gradient.stops.iter().filter(|st| st.swatch.as_deref() == Some("Ink")).map(|st| st.offset).collect::<Vec<_>>(),
            p => panic!("a gradient: {p:?}"),
        };
        assert!(links.contains(&0.5), "the stop the old start ended on keeps its link: {:?}", s.paint);
        // Each stop of a step keeps its own link.
        let step = keyed(square(100.0), &|s| {
            let mut g = Gradient::default();
            let (mut before, mut after) = (GradientStop::new(0.25, Color::BLACK), GradientStop::new(0.25, Color::WHITE));
            (before.swatch, after.swatch) = (Some("Ink".into()), Some("Paper".into()));
            g.stops.splice(1..1, [before, after]);
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &step, (Some(0), Some(2))).b);
        let links = match &s.paint {
            Paint::Gradient(g) => g.gradient.stops.iter().filter(|st| st.offset == 0.75).map(|st| st.swatch.clone()).collect::<Vec<_>>(),
            p => panic!("a gradient: {p:?}"),
        };
        assert_eq!(links, vec![Some("Ink".into()), Some("Paper".into())], "{:?}", s.paint);
        // A step of one color between two swatches, where the turned subpath now starts: the
        // start takes the link after the step and the end the link before it.
        let seam_step = keyed(square(100.0), &|s| {
            let mut g = Gradient::default();
            let gray = Color::rgb8(128, 128, 128);
            let (mut before, mut after) = (GradientStop::new(0.5, gray), GradientStop::new(0.5, gray));
            (before.swatch, after.swatch) = (Some("Ink".into()), Some("Paper".into()));
            g.stops.splice(1..1, [before, after]);
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &seam_step, (Some(0), Some(2))).b);
        let ends = match &s.paint {
            Paint::Gradient(g) => (g.gradient.stops.first().map(|st| st.swatch.clone()), g.gradient.stops.last().map(|st| st.swatch.clone())),
            p => panic!("a gradient: {p:?}"),
        };
        assert_eq!(ends, (Some(Some("Paper".into())), Some(Some("Ink".into()))), "{:?}", s.paint);
        // A hue gradient that reflects keeps its links on the repeated stops.
        let hue = keyed(square(100.0), &|s| {
            let (mut red, mut blue) =
                (GradientStop::new(0.0, Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }), GradientStop::new(1.0, Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }));
            (red.swatch, blue.swatch) = (Some("Ink".into()), Some("Paper".into()));
            let g = Gradient {
                method: GradientMethod::HueClockwise,
                spread: GradientSpread::Reflect,
                repeats: 2,
                ..Gradient::new(vectorcraft_color::GradientKind::Linear, vec![red, blue])
            };
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &hue, (Some(0), Some(2))).b);
        let linked = |name: &str| match &s.paint {
            Paint::Gradient(g) => g.gradient.stops.iter().filter(|st| st.swatch.as_deref() == Some(name)).map(|st| st.offset).collect::<Vec<_>>(),
            p => panic!("a gradient: {p:?}"),
        };
        assert!(linked("Paper").contains(&0.0) && linked("Paper").contains(&1.0), "{:?}", s.paint);
        assert!(linked("Ink").contains(&0.5), "{:?}", s.paint);
        // Two stops of one color at one place keep their own links, in reverse in a mirrored run.
        let hue_step = keyed(square(100.0), &|s| {
            let green = Color::Rgb { r: 0.0, g: 1.0, b: 0.0 };
            let (mut before, mut after) = (GradientStop::new(0.5, green), GradientStop::new(0.5, green));
            (before.swatch, after.swatch) = (Some("Ink".into()), Some("Paper".into()));
            let stops = vec![
                GradientStop::new(0.0, Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }),
                before,
                after,
                GradientStop::new(1.0, Color::Rgb { r: 0.0, g: 0.0, b: 1.0 }),
            ];
            let g = Gradient {
                method: GradientMethod::HueClockwise,
                spread: GradientSpread::Reflect,
                repeats: 2,
                ..Gradient::new(vectorcraft_color::GradientKind::Linear, stops)
            };
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &hue_step, (Some(0), Some(2))).b);
        // The links at `u` in order, a link repeated by the next stop listed once.
        let links_at = |u: f32| match &s.paint {
            Paint::Gradient(g) => {
                let mut links =
                    g.gradient.stops.iter().filter(|st| (st.offset - u).abs() < 1e-4).filter_map(|st| st.swatch.clone()).collect::<Vec<_>>();
                links.dedup();
                links
            }
            p => panic!("a gradient: {p:?}"),
        };
        assert_eq!(links_at(0.25), vec!["Paper".to_string(), "Ink".to_string()], "{:?}", s.paint);
        assert_eq!(links_at(0.75), vec!["Ink".to_string(), "Paper".to_string()], "{:?}", s.paint);
        // Where two runs meet, each run's stops keep their own links.
        let hue_end = keyed(square(100.0), &|s| {
            let green = Color::Rgb { r: 0.0, g: 1.0, b: 0.0 };
            let (mut a, mut b) = (GradientStop::new(1.0, green), GradientStop::new(1.0, green));
            (a.swatch, b.swatch) = (Some("Ink".into()), Some("Paper".into()));
            let g = Gradient {
                method: GradientMethod::HueClockwise,
                spread: GradientSpread::Reflect,
                repeats: 2,
                ..Gradient::new(vectorcraft_color::GradientKind::Linear, vec![GradientStop::new(0.0, Color::Rgb { r: 1.0, g: 0.0, b: 0.0 }), a, b])
            };
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        let s = stroke(&Lerp::new(&keyed(square(0.0), &|_| {}), &hue_end, (Some(0), Some(1))).b);
        let links_at = |u: f32| match &s.paint {
            Paint::Gradient(g) => {
                let mut links =
                    g.gradient.stops.iter().filter(|st| (st.offset - u).abs() < 1e-4).filter_map(|st| st.swatch.clone()).collect::<Vec<_>>();
                links.dedup();
                links
            }
            p => panic!("a gradient: {p:?}"),
        };
        assert_eq!(links_at(0.25), vec!["Ink".to_string(), "Paper".to_string(), "Ink".to_string()], "{:?}", s.paint);
        // Blended with a gradient of other stops, the steps keep that step.
        let three = keyed(square(0.0), &|s| {
            let mut g = Gradient::default();
            g.stops.insert(1, GradientStop::new(0.5, Color::BLACK));
            s.paint = Paint::Gradient(Box::new(GradientPaint::new(g)));
            s.gradient_mode = StrokeGradientMode::Along;
        });
        let s = stroke(&Lerp::new(&three, &key, (Some(0), Some(2))).at(0.75));
        assert!(light(&s, 0.501) - light(&s, 0.499) > 1.5, "{:?}", s.paint);
        // Subpaths whose lengths call for different dash offsets keep the stroke as drawn, and the
        // key's own starts with it.
        let rings = |x: f64, turn: usize| {
            let mut inner = shapes::rectangle(Rect::new(x, 20.0, x + 7.0, 27.0)).subpaths.remove(0);
            inner.anchors.rotate_left(turn);
            PathData::new(vec![square(x).subpaths.remove(0), inner])
        };
        let key = keyed(rings(100.0, 2), &graded(StrokeGradientMode::Along));
        let blend = Lerp::new(&keyed(rings(0.0, 0), &|_| {}), &key, (Some(0), Some(2)));
        let Shape::Path { pair, .. } = &blend.shape else { panic!("a path blend") };
        assert_eq!(pair.own_starts.iter().map(|own| own[1].unwrap().anchor).collect::<Vec<_>>(), [2, 2], "both rings turn half way round");
        let step = blend.at(1.0);
        assert_eq!((stroke(&step).dash, stroke(&step).paint), (stroke(&key).dash, stroke(&key).paint));
        assert_eq!(step.path_data().unwrap().subpaths, key.path_data().unwrap().subpaths);
    }

    #[test]
    fn gradients_of_other_stop_counts_keep_their_steps() {
        let red = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
        let stepped = Gradient::new(
            vectorcraft_color::GradientKind::Linear,
            vec![
                GradientStop::new(0.0, Color::WHITE),
                GradientStop::new(0.5, Color::BLACK),
                GradientStop::new(0.5, Color::WHITE),
                GradientStop::new(0.50015, red),
                GradientStop::new(1.0, Color::BLACK),
            ],
        );
        let (a, b) = common_stops(&stepped, &Gradient::default()).unwrap_or_else(|| panic!("one kind"));
        let at = |g: &Gradient| g.stops.iter().map(|s| (s.offset, s.color)).collect::<Vec<_>>();
        assert_eq!(at(&a), vec![(0.0, Color::WHITE), (0.5, Color::BLACK), (0.5, Color::WHITE), (0.50015, red), (1.0, Color::BLACK)]);
        assert_eq!(b.stops.len(), 5);
        assert_eq!(b.stops.get(1).map(|s| s.color), b.stops.get(2).map(|s| s.color), "a gradient without the step paints one color there");
        // A gradient with two stops close to the other's step, but no step of its own, does not step there.
        let close = Gradient::new(
            vectorcraft_color::GradientKind::Linear,
            vec![
                GradientStop::new(0.0, Color::WHITE),
                GradientStop::new(0.5, Color::BLACK),
                GradientStop::new(0.50005, red),
                GradientStop::new(1.0, Color::BLACK),
            ],
        );
        let (_, b) = common_stops(&stepped, &close).unwrap_or_else(|| panic!("one kind"));
        assert_eq!(b.stops.get(1).map(|s| s.color), Some(Color::BLACK));
        assert_eq!(b.stops.get(2).map(|s| s.color), Some(Color::BLACK), "{:?}", b.stops);
    }

    #[test]
    fn odd_dash_blends_to_solid_with_closed_gaps() {
        let d = lerp_dash(Some(&Dash { pattern: vec![2.0, 3.0, 4.0], ..Default::default() }), None, 1.0).unwrap();
        // Doubled to dash, gap, dash, gap, dash, gap; each dash takes the gap after it.
        assert_eq!(d.pattern, [5.0, 0.0, 6.0, 0.0, 7.0, 0.0]);
    }

    #[test]
    fn copied_steps_get_new_members() {
        let rect = |x: f64| Arc::new(Node::path(NodeId(7), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default()));
        let a = Node::new(NodeId(1), NodeKind::Group { children: vec![rect(0.0), rect(20.0)], clip: true });
        let b = Node::new(NodeId(2), NodeKind::Group { children: vec![rect(100.0)], clip: true });
        let mid = lerp_node(&a, &b, 0.4);
        let mut ids = vec![];
        mid.walk(&mut |n| ids.push(n.id));
        // The step and its two members, all of them new.
        assert_eq!(ids, [NodeId(0); 3]);
    }

    /// A blend of `a` and `b` spaced by `spacing`.
    fn blend_of(a: Node, b: Node, spacing: BlendSpacing) -> Node {
        let spec = BlendSpec { spacing, ..Default::default() };
        Node::new(NodeId(1), NodeKind::Blend { children: vec![Arc::new(a), Arc::new(b)], spec: Box::new(spec) })
    }

    /// A blend's keys and options.
    fn blend_parts(n: &Node) -> Option<(&Vec<Arc<Node>>, &BlendSpec)> {
        match &n.kind {
            NodeKind::Blend { children, spec } => Some((children, spec)),
            _ => None,
        }
    }

    /// A square of side `side` at (`x`, `y`).
    fn square(x: f64, y: f64, side: f64) -> Node {
        Node::path(NodeId(1), shapes::rectangle(Rect::new(x, y, x + side, y + side)), Appearance::default())
    }

    /// `levels` of blends of 15 steps whose keys are the blends a level down (#3579's input).
    fn nested(levels: u32, x: f64) -> Node {
        if levels == 0 {
            return square(x, 0.0, 4.0);
        }
        let w = 40.0 * f64::from(levels);
        blend_of(nested(levels - 1, x), nested(levels - 1, x + w), BlendSpacing::Steps(15))
    }

    /// The steps drawing `n` makes in all, each blend evaluated as the renderer does: one level at
    /// a time, the blends in its keys and steps evaluated again.
    fn drawn_steps(n: &Node) -> usize {
        match &n.kind {
            NodeKind::Blend { children, spec } => {
                let out = blend_expand(children, spec);
                out.len() - children.len() + out.iter().map(drawn_steps).sum::<usize>()
            }
            _ => n.children().map_or(0, |c| c.iter().map(|c| drawn_steps(c)).sum()),
        }
    }

    /// Steps `levels` of [`nested`] blends of 15 steps make in all: each level its 15 steps,
    /// and again the steps of the level below in each key and each step.
    fn nested_steps(levels: u32) -> usize {
        (17usize.pow(levels) - 1) * 15 / 16
    }

    /// #3579: blends whose keys are blends draw their steps again in every step above them. Five
    /// levels of 15 steps made 1.3 million steps from a 23 KB file. Now a blend makes fewer steps
    /// where they would pass `MAX_BLEND_STEPS`, and none where its keys already fill it, so each
    /// level past that adds only what its keys draw.
    #[test]
    fn nested_blends_keep_to_the_step_budget() {
        assert_eq!(nested_steps(5), 1_331_115);
        let four = nested_steps(4);
        assert!(four < MAX_BLEND_STEPS && 2 * four > MAX_BLEND_STEPS);
        let five = nested(5, 0.0);
        let (children, spec) = blend_parts(&five).unwrap();
        assert_eq!(blend_steps(children, spec), vec![0]);
        assert_eq!(drawn_steps(&five), 2 * four);
        assert_eq!(drawn_steps(&nested(6, 0.0)), 4 * four);
        // A blend whose keys leave room keeps the same share of its steps between each pair.
        let mut three = nested(3, 0.0);
        if let NodeKind::Blend { spec, .. } = &mut three.kind {
            spec.spacing = BlendSpacing::Steps(1000);
        }
        let (children, spec) = blend_parts(&three).unwrap();
        let inside = 2 * nested_steps(2);
        let each = 1 + nested_steps(2);
        let kept = (MAX_BLEND_STEPS - inside) * 1000 / (1000 * each);
        assert_eq!(blend_steps(children, spec), vec![kept]);
        let drawn = drawn_steps(&three);
        assert_eq!(drawn, inside + kept * each);
        assert!(drawn <= MAX_BLEND_STEPS && drawn > MAX_BLEND_STEPS - each, "{drawn}");
    }

    /// Nested blends within the budget make every step their spacing asks for, as before.
    #[test]
    fn nested_blends_within_the_budget_draw_every_step() {
        for levels in 1..=4 {
            let n = nested(levels, 0.0);
            let (children, spec) = blend_parts(&n).unwrap();
            assert_eq!(blend_steps(children, spec), vec![15]);
            assert_eq!(drawn_steps(&n), nested_steps(levels), "{levels}");
        }
        // The keys, then 15 steps, then the last key, each a blend whose keys moved with it.
        let two = nested(2, 0.0);
        let (children, spec) = blend_parts(&two).unwrap();
        let out = blend_expand(children, spec);
        assert_eq!(out.len(), 17);
        assert_eq!(out[0], *children[0]);
        assert!(out.iter().all(|s| matches!(s.kind, NodeKind::Blend { .. })));
        assert_eq!(out[8].geometric_bounds(), children[0].geometric_bounds().map(|b| b + Vec2::new(40.0, 0.0)));
    }

    /// A blend spaced by distance makes more steps scaled up, so a step's copy of one counts the
    /// most its spacing can make. Here a tiny blend of one step is blended with a large blend of
    /// one step: copies of the tiny one, scaled up toward the large one's size, make up to 1000
    /// steps each, which neither key's own count shows.
    #[test]
    fn scaled_copies_of_blends_spaced_by_distance_keep_to_the_budget() {
        let tiny = blend_of(square(0.0, 0.0, 1.0), square(2.0, 0.0, 1.0), BlendSpacing::Distance(1.0));
        let large = blend_of(square(0.0, 100.0, 1000.0), square(2000.0, 100.0, 1000.0), BlendSpacing::Steps(1));
        assert_eq!((drawn_steps(&tiny), drawn_steps(&large)), (1, 1));
        let n = blend_of(tiny, large, BlendSpacing::Steps(1000));
        let (children, spec) = blend_parts(&n).unwrap();
        let steps = blend_steps(children, spec);
        assert!(steps[0] < 1000, "{steps:?}");
        let drawn = drawn_steps(&n);
        assert!(drawn <= MAX_BLEND_STEPS && drawn > 1000, "{drawn}");
    }

    /// A flat blend of many keys shares the budget evenly between its pairs.
    #[test]
    fn many_keys_share_the_step_budget() {
        let keys: Vec<Arc<Node>> = (0..300).map(|i| key(f64::from(i) * 20.0)).collect();
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() };
        let steps = blend_steps(&keys, &spec);
        assert!(steps.iter().all(|&n| n == MAX_BLEND_STEPS * 1000 / (299 * 1000)), "{:?}", &steps[..3]);
        assert_eq!(blend_expand(&keys, &spec).len(), 300 + steps.iter().sum::<usize>());
        // Within the budget, every step stays.
        assert_eq!(blend_steps(&keys[..50], &spec), vec![1000; 49]);
        assert_eq!(fit_steps(&[10, 20], &[1, 1], MAX_BLEND_STEPS), vec![0, 0]);
    }

    /// A key for the Smooth Color tests: a rectangle of `size` (width, height) centered on `c`,
    /// with `fill`, and `stroke` at `width`.
    fn smooth_key(c: (f64, f64), size: (f64, f64), fill: Paint, stroke: Paint, width: f64) -> Node {
        let ((cx, cy), (w, h)) = (c, size);
        let rect = Rect::new(cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0);
        Node::path(NodeId(1), shapes::rectangle(rect), Appearance::basic(fill, stroke, width))
    }

    /// A compound path of one-click paths at `points`, filled black with no stroke item.
    fn clicks(points: &[(f64, f64)]) -> Node {
        let mut filled = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        filled.items.retain(AppearanceItem::is_fill);
        let members = points
            .iter()
            .map(|&(x, y)| Arc::new(Node::path(NodeId(2), PathData::single(SubPath::polyline(&[Point::new(x, y)], false)), Appearance::default())));
        let mut n = Node::new(NodeId(1), NodeKind::Compound { children: members.collect(), rule: FillRule::default() });
        n.appearance = filled.into();
        n
    }

    #[test]
    fn a_point_key_does_not_give_its_fill_to_a_shape_whose_fill_draws_nothing() {
        let mut square = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 2.0);
        square.appearance.fill_mut().unwrap().opacity = 0.0;
        let point = Node::path(
            NodeId(2),
            PathData::single(SubPath::polyline(&[Point::new(200.0, 0.0)], false)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let step = Lerp::new(&square, &point, (None, None)).at(0.75);
        assert!(!step.appearance.has_drawn_fill(), "{:?}", step.appearance.items);
        assert!(step.appearance.has_drawn_stroke());
    }

    #[test]
    fn a_point_key_takes_the_other_keys_paint_when_their_stacks_differ() {
        // The square has only a stroke and the point only a fill: steps on the point's side of
        // halfway have the square's stroke and no fill.
        let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        stroked.items.retain(|i| !i.is_fill());
        let mut square = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::None, Paint::None, 0.0);
        square.appearance = stroked.into();
        let step = Lerp::new(&square, &clicks(&[(200.0, 0.0), (200.0, 0.0)]), (None, None)).at(0.75);
        assert!(step.appearance.fill_paint().is_none(), "{:?}", step.appearance.items);
        assert_eq!(step.appearance.stroke_paint(), Paint::solid(Color::BLACK));
        assert!((step.appearance.stroke_width() - 2.0).abs() < 1e-9);
        // A stroke both keys paint keeps interpolating its weight.
        let mut red = clicks(&[(200.0, 0.0)]);
        red.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 6.0).into();
        let step = Lerp::new(&square, &red, (None, None)).at(0.5);
        assert!((step.appearance.stroke_width() - 4.0).abs() < 1e-9, "{:?}", step.appearance.items);
        assert!(step.appearance.fill_paint().is_none());
        // Clicks at two places draw more than one point: that key keeps its own paint.
        let step = Lerp::new(&square, &clicks(&[(200.0, 0.0), (220.0, 0.0)]), (None, None)).at(0.75);
        assert_eq!(step.appearance.fill_paint(), Paint::solid(Color::BLACK));
    }

    #[test]
    fn smooth_color_counts_a_points_stroke_paired_with_a_lower_row() {
        let mut square = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::None, Paint::solid(Color::BLACK), 2.0);
        square.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 2.0)));
        let point = Node::path(
            NodeId(2),
            PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0)], false)),
            Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 2.0),
        );
        for (a, b) in [(&square, &point), (&point, &square)] {
            assert!(blend_step_count(a, b, BlendSpacing::SmoothColor, 0.0) > 1);
        }
    }

    #[test]
    fn a_point_key_keeps_an_inherited_gradient_swatch_link() {
        let mut gradient = GradientPaint::new(Gradient::default());
        gradient.swatch = Some("Shading".into());
        let square = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::Gradient(Box::new(gradient)), Paint::None, 0.0);
        let point = Node::path(
            NodeId(2),
            PathData::single(SubPath::polyline(&[Point::new(200.0, 0.0)], false)),
            Appearance::basic(Paint::None, Paint::None, 0.0),
        );
        let step = Lerp::new(&square, &point, (None, None)).at(0.75);
        let Paint::Gradient(g) = step.appearance.fill_paint() else { panic!("an inherited gradient fill") };
        assert_eq!(g.swatch.as_deref(), Some("Shading"));
    }

    #[test]
    fn a_closed_point_key_preserves_the_painted_keys_start_and_direction() {
        // Against a point, summing the squared distances in this anchor order rounds higher
        // than summing them from the second anchor.
        let anchors = [Point::ZERO, Point::new(10.0, 0.0), Point::new(9.0, 10.0), Point::new(4.0, 7.0)];
        let contour = SubPath::polyline(&anchors, true);
        let mut gradient = GradientPaint::new(Gradient::default());
        gradient.swatch = Some("Shading".into());
        let mut appearance = Appearance::basic(Paint::None, Paint::Gradient(Box::new(gradient)), 2.0);
        appearance.stroke_mut().unwrap_or_else(|| panic!("a stroke")).gradient_mode = StrokeGradientMode::Along;
        let painted = Node::path(NodeId(1), PathData::single(contour.clone()), appearance);
        let p = Point::new(20.0, 0.0);
        let point = Node::path(NodeId(2), PathData::single(SubPath::polyline(&[p; 4], true)), Appearance::default());

        for (a, b, t) in [(&painted, &point, 0.25), (&point, &painted, 0.75)] {
            let step = Lerp::new(a, b, (None, None)).at(t);
            let path = step.path_data().unwrap_or_else(|| panic!("a path step"));
            let subpath = &path.subpaths[0];
            assert_eq!(subpath.anchors[0].p, anchors[0].lerp(p, 0.25));
            assert!(subpath.area() * contour.area() > 0.0, "the step keeps the painted key's direction");
            let Paint::Gradient(g) = step.appearance.stroke_paint() else { panic!("a gradient stroke") };
            assert_eq!(g.swatch.as_deref(), Some("Shading"));
        }
    }

    #[test]
    fn a_solid_blended_to_a_linked_gradient_of_its_color_drops_the_link() {
        let solid = Paint::solid(Color::BLACK);
        let Paint::Solid { color, swatch, tint } = &solid else { panic!("a solid paint") };
        let mut gradient = GradientPaint::new(solid_gradient(*color, swatch.as_deref(), *tint, &Gradient::default()));
        gradient.swatch = Some("Shading".into());
        let gradient = Paint::Gradient(Box::new(gradient));
        for (a, b) in [(&solid, &gradient), (&gradient, &solid)] {
            let Paint::Gradient(g) = lerp_paint(a, b, 0.5) else { panic!("a gradient step") };
            assert_eq!(g.swatch, None);
        }
    }

    #[test]
    fn smooth_color_skips_a_hidden_gradient_row_next_to_a_point() {
        let mut square = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut hidden = crate::appearance::FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
        hidden.visible = false;
        square.appearance.items.push(AppearanceItem::Fill(hidden));
        let point = Node::path(
            NodeId(2),
            PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0)], false)),
            Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0),
        );
        for (a, b) in [(&square, &point), (&point, &square)] {
            assert!(blend_step_count(a, b, BlendSpacing::SmoothColor, 0.0) > 1);
        }
    }

    #[test]
    fn smooth_color_skips_an_inherited_gradient_row_next_to_a_point() {
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let square = smooth_key((0.0, 0.0), (40.0, 40.0), gradient, Paint::solid(Color::BLACK), 2.0);
        let point = Node::path(
            NodeId(2),
            PathData::single(SubPath::polyline(&[Point::ZERO], false)),
            Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 2.0),
        );
        for (a, b) in [(&square, &point), (&point, &square)] {
            assert!(blend_step_count(a, b, BlendSpacing::SmoothColor, 0.0) > 1);
        }
    }

    #[test]
    fn smooth_color_uses_distance_when_both_keys_paint_the_same_gradient_stroke() {
        // The shared gradient sits below an unpainted top stroke on both keys.
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut square = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::solid(Color::BLACK), gradient.clone(), 2.0);
        square.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 2.0)));
        let mut appearance = Appearance::basic(Paint::solid(Color::rgb(0.01, 0.0, 0.0)), gradient, 2.0);
        appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 2.0)));
        let point = Node::path(NodeId(2), PathData::single(SubPath::polyline(&[Point::ZERO], false)), appearance);
        for (a, b) in [(&square, &point), (&point, &square)] {
            assert_eq!(color_distance(a, b, false), None);
        }
    }

    #[test]
    fn a_zero_size_live_rectangle_blends_as_a_point_key() {
        let mut rect = rounded(0.0, 40.0, 40.0, 0.0);
        rect.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        let mut point = rounded(200.0, 0.0, 0.0, 0.0);
        point.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();

        for (a, b, t) in [(&rect, &point, 0.75), (&point, &rect, 0.25)] {
            let step = Lerp::new(a, b, (None, None)).at(t);
            assert!(matches!(step.kind, NodeKind::Path { live: None, .. }));
            assert!(!step.appearance.has_drawn_fill());
            assert!(step.appearance.has_drawn_stroke());
        }
        let other = rounded(300.0, 0.0, 0.0, 0.0);
        let step = Lerp::new(&point, &other, (None, None)).at(0.5);
        assert!(matches!(step.kind, NodeKind::Path { live: Some(_), .. }), "two point keys keep the live rectangle route");
    }

    #[test]
    fn a_point_key_stroked_in_another_slot_still_interpolates_its_stroke() {
        // Both keys hold two strokes: the square paints the lower one black and the point the upper
        // one red. The steps blend the two painted strokes.
        let stack = |lower: Paint, upper: Paint, width: f64| {
            let mut ap = Appearance::basic(Paint::None, lower, width);
            ap.items.push(AppearanceItem::Stroke(crate::appearance::StrokeLayer::new(upper, width)));
            ap
        };
        let mut square = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::None, Paint::None, 0.0);
        square.appearance = stack(Paint::solid(Color::BLACK), Paint::None, 2.0).into();
        let click = PathData::single(SubPath::polyline(&[Point::new(200.0, 0.0)], false));
        let point = Node::path(NodeId(2), click, stack(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 6.0));
        let step = Lerp::new(&square, &point, (None, None)).at(0.5);
        let painted: Vec<&crate::appearance::StrokeLayer> = step
            .appearance
            .items
            .iter()
            .filter_map(|i| match i {
                AppearanceItem::Stroke(s) if paints(i) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(painted.len(), 1, "{:?}", step.appearance.items);
        assert!((painted[0].width - 4.0).abs() < 1e-9, "the weight lies between 2 and 6: {}", painted[0].width);
        let Some([r, _, _]) = painted[0].paint.color().map(|c| c.to_rgb()) else { panic!("a solid stroke") };
        assert!(r > 0.2 && r < 0.8, "the color lies between black and red: {r}");
    }

    #[test]
    fn a_point_key_keeps_its_fills_beside_a_stroke_in_another_slot() {
        // The second painted fill and the painted stroke occupy different slots in the two keys.
        // The second painted fill still blends from white to blue.
        let stack = |middle_fill: Paint, top_fill: Paint, lower: Paint, upper: Paint| {
            let mut ap = Appearance::basic(Paint::solid(Color::BLACK), lower, 2.0);
            ap.items.insert(1, AppearanceItem::Fill(crate::appearance::FillLayer::new(middle_fill)));
            ap.items.insert(2, AppearanceItem::Fill(crate::appearance::FillLayer::new(top_fill)));
            ap.items.push(AppearanceItem::Stroke(crate::appearance::StrokeLayer::new(upper, 2.0)));
            ap
        };
        let mut square = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::None, Paint::None, 0.0);
        square.appearance = stack(Paint::solid(Color::WHITE), Paint::None, Paint::solid(Color::BLACK), Paint::None).into();
        let click = PathData::single(SubPath::polyline(&[Point::new(200.0, 0.0)], false));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let point = Node::path(NodeId(2), click, stack(Paint::None, blue, Paint::None, Paint::solid(Color::BLACK)));
        let step = Lerp::new(&square, &point, (None, None)).at(0.5);
        let fills: Vec<Paint> = step.appearance.items.iter().filter(|i| i.is_fill()).map(|i| i.paint().clone()).collect();
        assert_eq!(fills.len(), 3, "{:?}", step.appearance.items);
        let Some([r, _, b]) = fills[1].color().map(|c| c.to_rgb()) else { panic!("a solid fill") };
        assert!(r > 0.2 && r < 0.8 && b > 0.9, "the second fill lies between white and blue: {r} {b}");
    }

    #[test]
    fn paired_groups_carry_their_own_strokes_to_a_point() {
        let point = Arc::new(Node::path(
            NodeId(0),
            PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0)], false)),
            Appearance::basic(Paint::None, Paint::None, 0.0),
        ));
        let line = Arc::new(Node::path(
            NodeId(1),
            PathData::single(SubPath::polyline(&[Point::new(100.0, 0.0), Point::new(140.0, 0.0)], false)),
            Appearance::basic(Paint::None, Paint::None, 0.0),
        ));
        let group = |child| {
            let mut n = Node::group(NodeId(2), vec![child]);
            n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 40.0).into();
            Arc::new(n)
        };
        let Some(r) = point_pair_reach(&group(point), &group(line), None) else { panic!("the groups stroke the steps near the point") };
        assert!(r.x0 <= -20.0 && r.y0 <= -20.0 && r.x1 >= 20.0 && r.y1 >= 20.0, "{r:?}");
    }

    #[test]
    fn a_point_paired_with_a_group_keeps_its_child_stroke_reach() {
        let point = Arc::new(Node::path(
            NodeId(0),
            PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0)], false)),
            Appearance::basic(Paint::None, Paint::None, 0.0),
        ));
        let square = Arc::new(Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(400.0, 0.0, 440.0, 40.0)),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0),
        ));
        let group = Arc::new(Node::group(NodeId(2), vec![square]));
        for (a, b) in [(&point, &group), (&group, &point)] {
            let Some(r) = point_pair_reach(a, b, None) else { panic!("the group's stroke reaches past the point") };
            assert!(r.x0 <= -75.0 && r.y0 <= -75.0 && r.x1 >= 75.0 && r.y1 >= 75.0, "{r:?}");
        }
    }

    #[test]
    fn two_points_keep_the_wider_stroke_reach_only_when_stroked() {
        let point = |x, width| {
            Arc::new(Node::path(
                NodeId(0),
                PathData::single(SubPath::polyline(&[Point::new(x, 0.0)], false)),
                Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width),
            ))
        };
        let Some(r) = point_pair_reach(&point(0.0, 1.0), &point(200.0, 60.0), None) else { panic!("the points draw stroked steps") };
        for x in [0.0, 200.0] {
            assert!(r.x0 <= x - 30.0 && r.y0 <= -30.0 && r.x1 >= x + 30.0 && r.y1 >= 30.0, "{r:?}");
        }
        assert_eq!(point_pair_reach(&point(0.0, 0.0), &point(200.0, 0.0), None), None);
    }

    #[test]
    fn a_point_in_clipping_groups_reaches_only_inside_the_clipping_paths() {
        let mask = |x: f64| Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), Appearance::default()));
        let click = PathData::single(SubPath::polyline(&[Point::new(0.0, 300.0)], false));
        let point = Arc::new(Node::path(NodeId(0), click, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let square = Arc::new(Node::path(
            NodeId(0),
            shapes::rectangle(Rect::new(400.0, 280.0, 440.0, 320.0)),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0),
        ));
        let group = |children: Vec<Arc<Node>>, clip: bool| Arc::new(Node::new(NodeId(1), NodeKind::Group { children, clip }));
        // Without a clip the steps next to the point draw the square's stroke around it.
        let a = group(vec![mask(0.0), point.clone()], false);
        let b = group(vec![mask(400.0), square.clone()], false);
        let Some(r) = point_pair_reach(&a, &b, None) else { panic!("the point pairs with a stroked square") };
        assert!(r.x0 <= -10.0 && r.x1 >= 10.0 && r.y0 <= 290.0 && r.y1 >= 310.0 && r.y0 > 40.0, "{r:?}");
        assert!(point_pair_pad(&a, &b, None) > 0.0);
        // Inside clipping paths far from the point, that stroke is hidden.
        let a = group(vec![mask(0.0), point], true);
        let b = group(vec![mask(400.0), square], true);
        assert_eq!(point_pair_reach(&a, &b, None), None);
        assert_eq!(point_pair_pad(&a, &b, None), 0.0);
    }

    /// A stroke for the point-reach tests: `paint`, `width`, round caps and joins, and a constant
    /// width profile of `factor` when given.
    fn round_stroke(paint: Paint, width: f64, factor: Option<f64>) -> AppearanceItem {
        let mut s = StrokeLayer::new(paint, width);
        s.cap = LineCap::Round;
        s.join = LineJoin::Round;
        s.profile = factor.map(|f| WidthProfile { points: vec![(0.0, f, f), (1.0, f, f)] });
        AppearanceItem::Stroke(s)
    }

    /// A click at `x` and a horizontal line 100 long right of it, each with the stroke rows given.
    fn point_and_line(point_rows: Vec<AppearanceItem>, line_rows: Vec<AppearanceItem>) -> (Arc<Node>, Arc<Node>) {
        let stack = |items| Appearance { items, ..Appearance::default() };
        let click = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0)], false));
        let line = PathData::single(SubPath::polyline(&[Point::new(200.0, 0.0), Point::new(300.0, 0.0)], false));
        (Arc::new(Node::path(NodeId(1), click, stack(point_rows))), Arc::new(Node::path(NodeId(2), line, stack(line_rows))))
    }

    /// The widest any step between `a` and `b` paints past its path.
    fn widest_step_outset(a: &Node, b: &Node) -> f64 {
        let lerp = Lerp::new(a, b, (None, None));
        (1..20).map(|k| lerp.at(k as f64 / 20.0).appearance.outset()).fold(0.0, f64::max)
    }

    /// Asserts that every step between `a` and `b` paints inside the box of `r` and the keys' own
    /// visual boxes, as a blend measures them.
    fn assert_steps_within(a: &Node, b: &Node, r: Rect) {
        let lerp = Lerp::new(a, b, (None, None));
        let keys = craft_geom::union_opt(a.visual_bounds(), b.visual_bounds());
        let outer = craft_geom::union_opt(Some(r), keys).unwrap_or(r).inflate(1e-9, 1e-9);
        for k in 1..20 {
            let Some(v) = lerp.at(k as f64 / 20.0).visual_bounds() else { panic!("step {k} has bounds") };
            assert!(v.x0 >= outer.x0 && v.y0 >= outer.y0 && v.x1 <= outer.x1 && v.y1 <= outer.y1, "step {k} {v:?} lies in {outer:?}");
        }
    }

    #[test]
    fn a_point_reach_covers_strokes_interpolated_across_rows() {
        // The line paints only its lower row (weight 8) and the point only its upper row (weight 64
        // at a profile of 0.125), so the steps blend weight 8 into a profile of 0.125: halfway they
        // reach 36 / 2 × 0.5625 = 10.125, past either key's 4.
        let black = || Paint::solid(Color::BLACK);
        let (point, line) = point_and_line(
            vec![round_stroke(Paint::None, 8.0, None), round_stroke(black(), 64.0, Some(0.125))],
            vec![round_stroke(black(), 8.0, None), round_stroke(Paint::None, 64.0, Some(0.125))],
        );
        let widest = widest_step_outset(&point, &line);
        assert!(widest > 10.0, "the steps reach past the keys: {widest}");
        for (a, b) in [(&point, &line), (&line, &point)] {
            let Some(r) = point_pair_reach(a, b, None) else { panic!("the steps are stroked") };
            assert!(r.y0 <= -widest && r.y1 >= widest && r.x0 <= -widest && r.x1 >= widest, "{r:?} within {widest}");
            assert_steps_within(a, b, r);
        }
        // Rows that match in weight and profile keep the bound at the keys' own reach.
        let (point, line) = point_and_line(
            vec![round_stroke(Paint::None, 8.0, None), round_stroke(black(), 8.0, None)],
            vec![round_stroke(black(), 8.0, None), round_stroke(Paint::None, 8.0, None)],
        );
        let Some(r) = point_pair_reach(&point, &line, None) else { panic!("the steps are stroked") };
        assert_eq!(r, Rect::new(-4.0, -4.0, 304.0, 4.0));
    }

    #[test]
    fn point_reach_includes_a_recycled_members_stroke() {
        let black = || Paint::solid(Color::BLACK);
        let (point, line) = point_and_line(
            vec![round_stroke(Paint::None, 8.0, None), round_stroke(black(), 64.0, Some(0.125))],
            vec![round_stroke(black(), 8.0, None), round_stroke(Paint::None, 64.0, Some(0.125))],
        );
        let one = Arc::new(group_of(vec![(*line).clone()]));
        let two = Arc::new(group_of(vec![(*line).clone(), (*point).clone()]));
        let widest = widest_step_outset(&line, &point);
        assert!(widest > line.appearance.outset().max(point.appearance.outset()));
        let reach = point_pair_reach(&one, &two, None).unwrap();
        assert!(point_pair_pad(&one, &two, None) >= widest);
        assert_steps_within(&one, &two, reach);
    }

    #[test]
    fn rail_reach_covers_cross_row_strokes_when_aligned_to_path() {
        // Both keys' strokes reach 4. Halfway, the step's stroke reaches about 102.
        let black = || Paint::solid(Color::BLACK);
        let (point, mut line) = point_and_line(
            vec![round_stroke(Paint::None, 8.0, None), round_stroke(black(), 800.0, Some(0.01))],
            vec![round_stroke(black(), 8.0, None), round_stroke(Paint::None, 800.0, Some(0.01))],
        );
        Arc::make_mut(&mut line).transform(Affine::scale_non_uniform(0.01, 1.0), false);
        let spine = PathData::single(SubPath::polyline(&[center_of(&point), Point::new(1.25, -100.0), center_of(&line)], false));
        let spec = BlendSpec {
            orientation: BlendOrientation::AlignToPath,
            spine: Some(spine),
            key_anchors: vec![0, 2],
            spacing: BlendSpacing::Steps(1),
            ..Default::default()
        };
        let keys = [point, line];
        let Some(bounds) = rail_reach(&keys, &spec, None) else { panic!("the rail has bounds") };
        let out = blend_expand(&keys, &spec);
        assert_eq!(out.len(), 3, "two keys and one step");
        for (i, node) in out.iter().enumerate() {
            let Some(visual) = node.visual_bounds() else { panic!("output {i} has bounds") };
            assert!(bounds.contains_rect(visual), "output {i} {visual:?} lies in {bounds:?}");
        }
    }

    #[test]
    fn a_point_reach_covers_steps_on_the_other_keys_side() {
        // A point with a miter-joined stroke at a miter limit of 16 and a V with the same weight
        // and round joins: past halfway the steps take the point's join, and a step's spike at the
        // V's tip reaches past both the point's box and the V's own bounds.
        let stroke = |join: LineJoin| {
            let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), 100.0);
            s.join = join;
            s.miter_limit = 16.0;
            AppearanceItem::Stroke(s)
        };
        let stack = |item| Appearance { items: vec![item], ..Appearance::default() };
        let click = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0)], false));
        let v = PathData::single(SubPath::polyline(&[Point::new(800.0, -15.0), Point::new(1000.0, 0.0), Point::new(800.0, 15.0)], false));
        let point = Arc::new(Node::path(NodeId(1), click, stack(stroke(LineJoin::Miter))));
        let v = Arc::new(Node::path(NodeId(2), v, stack(stroke(LineJoin::Round))));
        for (a, b) in [(&point, &v), (&v, &point)] {
            let Some(r) = point_pair_reach(a, b, None) else { panic!("the steps are stroked") };
            assert_steps_within(a, b, r);
        }
    }

    #[test]
    fn blend_bounds_cover_mixed_alignment_strokes_before_and_after_a_move() {
        let key = |id, bounds, align| {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
            stroke.align = align;
            stroke.join = LineJoin::Round;
            Arc::new(Node::path(
                NodeId(id),
                shapes::rectangle(bounds),
                Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() },
            ))
        };
        let a = key(1, Rect::new(0.0, -40.0, 80.0, 40.0), crate::StrokeAlign::Inside);
        let b = key(2, Rect::new(200.0, -35.0, 270.0, 35.0), crate::StrokeAlign::Center);
        for stroke_edges in [false, true] {
            let spec = BlendSpec { spacing: BlendSpacing::Steps(4), stroke_edges, ..Default::default() };
            let mut blend = Node::new(NodeId(3), NodeKind::Blend { children: vec![a.clone(), b.clone()], spec: Box::new(spec) });
            for offset in [(0.0, 0.0), (300.0, 100.0)] {
                blend.transform(Affine::translate(offset), false);
                let bounds = blend.visual_bounds().expect("the blend has bounds").inflate(1e-9, 1e-9);
                let NodeKind::Blend { children, spec } = &blend.kind else { panic!("the moved blend stays editable") };
                for child in blend_expand(children, spec) {
                    let step = child.visual_bounds().expect("the stroked step has bounds");
                    assert!(bounds.contains_rect(step), "at {offset:?}, stroke edges {stroke_edges}: step {step:?} lies outside {bounds:?}");
                }
            }
        }
    }

    #[test]
    fn a_point_reach_counts_a_turned_keys_arrowhead_at_its_new_end() {
        // A key turned to run the other way swaps its arrowheads and their scales, so a start head
        // can end up at the end, at the other stroke's end scale.
        let mut x = StrokeLayer::new(Paint::solid(Color::BLACK), 10.0);
        x.start_arrow = Some(Arrowhead::Triangle);
        let mut y = StrokeLayer::new(Paint::solid(Color::BLACK), 10.0);
        y.arrow_scale = (100.0, 1000.0);
        let mut turned = x.clone();
        std::mem::swap(&mut turned.start_arrow, &mut turned.end_arrow);
        turned.arrow_scale = y.arrow_scale;
        assert!(lerp_stroke_reach(&x, &y) >= turned.reach(), "{} covers {}", lerp_stroke_reach(&x, &y), turned.reach());
        assert_eq!(lerp_stroke_reach(&x, &y), lerp_stroke_reach(&turned, &y));
    }

    #[test]
    fn a_point_paired_with_a_group_counts_the_groups_own_stroke() {
        // The steps are groups whose member, the line, morphs into the point, and whose own stroke
        // (weight 8, reaching 4) is the group's interpolated against no stroke.
        let black = || Paint::solid(Color::BLACK);
        let (point, line) = point_and_line(vec![round_stroke(black(), 64.0, Some(0.125))], Vec::new());
        let mut group = Node::group(NodeId(3), vec![line]);
        group.appearance = Appearance { items: vec![round_stroke(black(), 8.0, None)], ..Appearance::default() }.into();
        let group = Arc::new(group);
        let widest = widest_step_outset(&point, &group);
        assert!(widest > 0.0, "the steps' groups are stroked: {widest}");
        for (a, b) in [(&point, &group), (&group, &point)] {
            let Some(r) = point_pair_reach(a, b, None) else { panic!("the steps are stroked") };
            assert!(r.y0 <= -widest && r.y1 >= widest && r.x0 <= -widest && r.x1 >= 300.0 + widest, "{r:?} within {widest}");
            assert_steps_within(a, b, r);
        }
    }

    #[test]
    fn a_point_paired_with_a_group_adds_its_stroke_reach_to_the_members() {
        let black = || Paint::solid(Color::BLACK);
        let (point, _) = point_and_line(vec![round_stroke(black(), 100.0, None)], Vec::new());
        let style = crate::CharStyle { size: 12.0, ..Default::default() };
        let text = crate::TextObject::point(Point::new(200.0, 0.0), "Hi", style);
        let mut member = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
        member.appearance = Appearance { items: vec![round_stroke(black(), 100.0, None)], ..Appearance::default() }.into();
        let mut group = Node::group(NodeId(3), vec![Arc::new(member)]);
        group.appearance = Appearance { items: vec![round_stroke(black(), 2.0, None)], ..Appearance::default() }.into();
        let group = Arc::new(group);
        // The text member pairs with the point as a copy of the nearer key, inside a step group
        // whose stroke adds to the text's 50 pt stroke reach.
        for (a, b) in [(&point, &group), (&group, &point)] {
            let Some(r) = point_pair_reach(a, b, None) else { panic!("the steps are stroked") };
            assert_steps_within(a, b, r);
        }
    }

    #[test]
    fn step_stroke_reach_leaves_out_rows_no_step_paints() {
        let row = |width: f64, visible: bool, opacity: f32| {
            let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), width);
            s.visible = visible;
            s.opacity = opacity;
            AppearanceItem::Stroke(s)
        };
        let stack = |items| Appearance { items, ..Appearance::default() };
        let fill = || AppearanceItem::Fill(crate::appearance::FillLayer::new(Paint::solid(Color::BLACK)));
        for (x, y) in [(row(10.0, false, 1.0), row(40.0, false, 1.0)), (row(10.0, true, 0.0), row(40.0, true, 0.0))] {
            // Two hidden or transparent rows of different weights, in stacks of the same structure.
            assert_eq!(step_stroke_reach(&stack(vec![x.clone()]), &stack(vec![y.clone()])), 0.0);
            // The same as top strokes in stacks of different structures.
            assert_eq!(step_stroke_reach(&stack(vec![fill(), x.clone()]), &stack(vec![y.clone()])), 0.0);
            // And as lower rows the steps keep, under a top stroke without weight.
            let top = row(0.0, true, 1.0);
            assert_eq!(step_stroke_reach(&stack(vec![fill(), x, top.clone()]), &stack(vec![y, top])), 0.0);
        }
        // Arrowheads have a minimum weight even on a zero-width stroke.
        let mut arrow = StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
        arrow.start_arrow = Some(Arrowhead::Triangle);
        let arrows = stack(vec![AppearanceItem::Stroke(arrow)]);
        assert_eq!(step_stroke_reach(&arrows, &arrows), 0.0);
        let unpainted = stack(vec![round_stroke(Paint::None, 100.0, None)]);
        assert_eq!(step_stroke_reach(&unpainted, &unpainted), 0.0);
        // One shown row still counts.
        assert!(step_stroke_reach(&stack(vec![row(10.0, true, 1.0)]), &stack(vec![row(40.0, false, 1.0)])) >= 20.0);
    }

    #[test]
    fn step_stroke_reach_counts_only_the_painted_reach_of_a_lone_top_stroke() {
        let stack = |item| Appearance { items: vec![item], ..Appearance::default() };
        let fill = stack(AppearanceItem::Fill(crate::appearance::FillLayer::new(Paint::solid(Color::BLACK))));
        let AppearanceItem::Stroke(mut stroke) = round_stroke(Paint::solid(Color::BLACK), 40.0, None) else { panic!("a round stroke") };
        let own = stroke.reach();
        let painted = stack(AppearanceItem::Stroke(stroke.clone()));
        stroke.opacity = 0.0;
        let transparent = stack(AppearanceItem::Stroke(stroke));
        for (a, b) in [(&painted, &fill), (&fill, &painted)] {
            assert_eq!(step_stroke_reach(a, b), own);
        }
        for (a, b) in [(&transparent, &fill), (&fill, &transparent)] {
            assert_eq!(step_stroke_reach(a, b), 0.0);
        }
    }

    #[test]
    fn paired_groups_add_their_own_strokes_to_a_point_pairs_reach() {
        // Groups with a round 40 pt stroke (reach 20) around an unstroked point and a line with a
        // round 10 pt stroke (reach 5): a group's stroke can paint around a member's painted box.
        let black = || Paint::solid(Color::BLACK);
        let (point, line) = point_and_line(Vec::new(), vec![round_stroke(black(), 10.0, None)]);
        let group = |child| {
            let mut n = Node::group(NodeId(3), vec![child]);
            n.appearance = Appearance { items: vec![round_stroke(black(), 40.0, None)], ..Appearance::default() }.into();
            Arc::new(n)
        };
        let (a, b) = (group(point), group(line));
        assert_eq!(point_pair_reach(&a, &b, None), Some(Rect::new(-25.0, -25.0, 325.0, 25.0)));
        assert_eq!(point_pair_pad(&a, &b, None), 25.0);
        // Pairs without a point key add nothing.
        let (_, line) = point_and_line(Vec::new(), Vec::new());
        assert_eq!(point_pair_pad(&group(line.clone()), &group(line), None), 0.0);
    }

    #[test]
    fn a_blend_to_a_point_on_a_spine_covers_steps_placed_on_it() {
        // The cross-row strokes of `a_point_reach_covers_strokes_interpolated_across_rows`, with
        // the step halfway placed at the top of a bent spine, far from both keys.
        let black = || Paint::solid(Color::BLACK);
        let (point, line) = point_and_line(
            vec![round_stroke(Paint::None, 8.0, None), round_stroke(black(), 64.0, Some(0.125))],
            vec![round_stroke(black(), 8.0, None), round_stroke(Paint::None, 64.0, Some(0.125))],
        );
        let spine = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(125.0, -500.0), Point::new(250.0, 0.0)], false));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), spine: Some(spine), key_anchors: vec![0, 2], ..Default::default() };
        let keys = vec![point.clone(), line.clone()];
        let blend = Node::new(NodeId(4), NodeKind::Blend { children: keys.clone(), spec: Box::new(spec.clone()) });
        let Some(bounds) = blend.visual_bounds() else { panic!("the blend has bounds") };
        let out = blend_expand(&keys, &spec);
        assert_eq!(out.len(), 3, "two keys and one step");
        let Some(step) = out.get(1).and_then(|n| n.visual_bounds()) else { panic!("the step has bounds") };
        assert!(step.y0 < -505.0, "the step reaches past the spine's padding by the keys' own strokes: {step:?}");
        let outer = bounds.inflate(1e-9, 1e-9);
        assert!(step.x0 >= outer.x0 && step.y0 >= outer.y0 && step.x1 <= outer.x1 && step.y1 <= outer.y1, "{step:?} lies in {bounds:?}");
    }

    #[test]
    fn a_point_reach_covers_miter_spikes_of_interpolated_strokes() {
        // The point's weight 100 at a miter limit of 1 and the line's weight 1 at a limit of 100
        // interpolate to about 50.5 at a limit of 50.5 halfway: spikes reach about 1275.
        let stroke = |width: f64, limit: f64| {
            let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), width);
            s.join = LineJoin::Miter;
            s.miter_limit = limit;
            AppearanceItem::Stroke(s)
        };
        let (point, line) = point_and_line(vec![stroke(100.0, 1.0)], vec![stroke(1.0, 100.0)]);
        let widest = widest_step_outset(&point, &line);
        assert!(widest > 1000.0, "the steps spike past the keys: {widest}");
        let Some(r) = point_pair_reach(&point, &line, None) else { panic!("the steps are stroked") };
        assert!(r.y0 <= -widest && r.y1 >= widest, "{r:?} within {widest}");
    }

    #[test]
    fn a_point_reach_leaves_out_strokes_the_steps_do_not_draw() {
        let black = || Paint::solid(Color::BLACK);
        // The line has no stroke, so the steps draw none, and the point's own stroke adds nothing.
        let mut butt = StrokeLayer::new(black(), 100.0);
        butt.cap = LineCap::Butt;
        let (point, line) = point_and_line(vec![AppearanceItem::Stroke(butt)], Vec::new());
        assert_eq!(widest_step_outset(&point, &line), 0.0);
        assert_eq!(point_pair_reach(&point, &line, None), Some(Rect::new(0.0, 0.0, 300.0, 0.0)));
        // A painted point stroke pairs with the line's stroke and reaches as far as it does.
        let (point, line) = point_and_line(vec![round_stroke(black(), 100.0, None)], vec![round_stroke(black(), 2.0, None)]);
        assert_eq!(point_pair_reach(&point, &line, None), Some(Rect::new(-50.0, -50.0, 350.0, 50.0)));
        // A hidden point stroke does not pair, so the steps draw only the line's weight 2.
        let mut hidden = round_stroke(black(), 100.0, None);
        if let AppearanceItem::Stroke(s) = &mut hidden {
            s.visible = false;
        }
        let (point, line) = point_and_line(vec![hidden], vec![round_stroke(black(), 2.0, None)]);
        assert_eq!(point_pair_reach(&point, &line, None), Some(Rect::new(-1.0, -1.0, 301.0, 1.0)));
    }

    #[test]
    fn two_point_keys_reach_as_far_as_strokes_interpolated_across_rows() {
        // Two stacks of the same structure blend row by row: weight 8 into a profile of 0.125.
        let black = || Paint::solid(Color::BLACK);
        let (a, _) = point_and_line(vec![round_stroke(black(), 8.0, None), round_stroke(black(), 64.0, Some(0.125))], Vec::new());
        let (b, _) = point_and_line(vec![round_stroke(black(), 64.0, Some(0.125)), round_stroke(black(), 8.0, None)], Vec::new());
        let widest = widest_step_outset(&a, &b);
        assert!(widest > 10.0, "the steps reach past the keys: {widest}");
        let Some(r) = point_pair_reach(&a, &b, None) else { panic!("the points draw stroked steps") };
        assert!(r.y0 <= -widest && r.y1 >= widest, "{r:?} within {widest}");
    }

    #[test]
    fn paired_groups_pass_strokes_interpolated_across_rows_to_a_point() {
        // The groups' own stacks blend row by row, weight 8 into a profile of 0.125, around an
        // unstroked point and line.
        let black = || Paint::solid(Color::BLACK);
        let (point, line) = point_and_line(Vec::new(), Vec::new());
        let group = |child, rows| {
            let mut n = Node::group(NodeId(3), vec![child]);
            n.appearance = Appearance { items: rows, ..Appearance::default() }.into();
            Arc::new(n)
        };
        let a = group(point, vec![round_stroke(black(), 8.0, None), round_stroke(black(), 64.0, Some(0.125))]);
        let b = group(line, vec![round_stroke(black(), 64.0, Some(0.125)), round_stroke(black(), 8.0, None)]);
        let widest = widest_step_outset(&a, &b);
        assert!(widest > 10.0, "the steps reach past the groups' own strokes: {widest}");
        let Some(r) = point_pair_reach(&a, &b, None) else { panic!("the groups stroke the steps near the point") };
        assert!(r.y0 <= -widest && r.y1 >= widest, "{r:?} within {widest}");
        // Unstroked groups pass nothing on.
        let (point, line) = point_and_line(Vec::new(), Vec::new());
        assert_eq!(point_pair_reach(&group(point, Vec::new()), &group(line, Vec::new()), None), Some(Rect::new(0.0, 0.0, 300.0, 0.0)));
    }

    #[test]
    fn a_point_key_takes_the_other_keys_fill_rule() {
        // A filled even-odd ring keeps its hole in the steps on the point's side of halfway.
        let mut subpaths = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)).subpaths;
        subpaths.extend(shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)).subpaths);
        let mut ring = Node::path(NodeId(1), PathData::new(subpaths), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        if let NodeKind::Path { rule, .. } = &mut ring.kind {
            *rule = FillRule::EvenOdd;
        }
        let click = PathData::single(SubPath::polyline(&[Point::new(200.0, 20.0)], false));
        let point = Node::path(NodeId(2), click, Appearance::basic(Paint::None, Paint::None, 0.0));
        for (a, b, t) in [(&ring, &point, 0.75), (&point, &ring, 0.25)] {
            let step = Lerp::new(a, b, (None, None)).at(t);
            assert!(matches!(step.kind, NodeKind::Path { rule: FillRule::EvenOdd, .. }), "{:?}", step.kind);
            assert_eq!(step.appearance.fill_paint(), Paint::solid(Color::BLACK));
        }
    }

    /// Smooth Color's steps between two filled `size` rectangles centered on `a` and `b`.
    fn smooth(a: (f64, f64), b: (f64, f64), size: (f64, f64), fill_a: Color, fill_b: Color) -> usize {
        let key = |c, fill| smooth_key(c, size, Paint::solid(fill), Paint::None, 0.0);
        blend_step_count(&key(a, fill_a), &key(b, fill_b), BlendSpacing::SmoothColor, a.0.max(b.0) - a.0.min(b.0))
    }

    /// Smooth Color counts 255 steps for a full change of the channel that changes most, a half
    /// step rounding down: RGB values over 256, CMYK and gray in percent, a spot color by its
    /// tint, colors in different spaces by their RGB values over 255, a fill or a stroke,
    /// whichever changes more.
    #[test]
    fn smooth_color_counts_a_step_per_level_of_color_change() {
        let (a, b, size) = ((50.0, 150.0), (250.0, 150.0), (20.0, 20.0));
        let black = Color::rgb8(0, 0, 0);
        for (level, steps) in [(1, 1), (2, 2), (5, 5), (64, 64), (127, 127), (128, 127), (129, 128), (200, 199), (254, 253), (255, 254)] {
            assert_eq!(smooth(a, b, size, black, Color::rgb8(level, 0, 0)), steps, "black to red {level}");
            assert_eq!(smooth(a, b, size, black, Color::rgb8(level, level, level)), steps, "black to gray {level}");
        }
        assert_eq!(smooth(a, b, size, Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255)), 254);
        assert_eq!(smooth(a, b, size, black, Color::rgb8(64, 128, 0)), 127, "the channel that changes most");
        assert_eq!(smooth(a, b, size, Color::rgb8(17, 42, 93), Color::rgb8(91, 147, 220)), 127);
        for (percent, steps) in [(0.2, 1), (1.0, 3), (5.0, 13), (10.0, 25), (25.0, 64), (50.0, 127), (100.0, 254)] {
            let p = percent / 100.0;
            assert_eq!(smooth(a, b, size, Color::cmyk(0.0, 0.0, 0.0, 0.0), Color::cmyk(p, 0.0, 0.0, 0.0)), steps, "cyan {percent}%");
            assert_eq!(smooth(a, b, size, Color::gray(0.0), Color::gray(p)), steps, "gray {percent}%");
        }
        let spot = |tint: f32| Paint::Solid { color: Color::rgb8(255, 0, 0).tinted(tint), swatch: Some("Spot".into()), tint };
        let key = |c, fill| smooth_key(c, size, fill, Paint::None, 0.0);
        assert_eq!(blend_step_count(&key(a, spot(1.0)), &key(b, spot(0.5)), BlendSpacing::SmoothColor, 200.0), 127, "a tint of 50%");
        let stroked = |c, fill: Color, stroke: Color| smooth_key(c, size, Paint::solid(fill), Paint::solid(stroke), 1.0);
        let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
        assert_eq!(blend_step_count(&stroked(a, red, black), &stroked(b, red, blue), BlendSpacing::SmoothColor, 200.0), 254, "the stroke changes");
        let outline = |c, stroke: Color| smooth_key(c, size, Paint::None, Paint::solid(stroke), 1.0);
        assert_eq!(blend_step_count(&outline(a, red), &outline(b, blue), BlendSpacing::SmoothColor, 200.0), 254, "strokes alone");
        assert_eq!(smooth(a, b, size, Color::rgb8(255, 255, 127), Color::cmyk(0.0, 0.0, 0.0, 0.0)), 128, "RGB against CMYK white");
        assert_eq!(smooth(a, b, size, Color::rgb8(255, 255, 127), Color::rgb8(255, 255, 255)), 127, "RGB against RGB white");
    }

    /// Smooth Color reads the colors of group members paired in order and of text runs, and
    /// counts a solid paint against no paint by distance, since the steps keep that paint's color
    /// instead of mixing it.
    #[test]
    fn smooth_color_reads_the_colors_inside_groups_and_text() {
        let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
        let square = |x: f64, c: Color| Arc::new(smooth_key((x, 150.0), (20.0, 20.0), Paint::solid(c), Paint::None, 0.0));
        let group = |x: f64, top: Color| Node::new(NodeId(1), NodeKind::Group { children: vec![square(x, red), square(x, top)], clip: false });
        let steps = |a: &Node, b: &Node| blend_step_count(a, b, BlendSpacing::SmoothColor, 200.0);
        assert_eq!(steps(&group(50.0, red), &group(250.0, blue)), 254, "groups whose members change color");
        assert_eq!(steps(&group(50.0, red), &group(250.0, red)), 9, "groups of the same colors");
        let text = |x: f64, c: Color| {
            let style = crate::CharStyle { fill: Paint::solid(c), ..Default::default() };
            Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(x, 150.0), "Hi", style))))
        };
        assert_eq!(steps(&text(50.0, red), &text(250.0, blue)), 254, "text whose runs change color");
        let mut two_runs = text(250.0, red);
        if let NodeKind::Text(t) = &mut two_runs.kind {
            let style = crate::CharStyle { fill: Paint::solid(blue), ..t.runs[0].style.clone() };
            t.runs.push(crate::text::TextRun::new("Hi", style));
        }
        assert_eq!(steps(&text(50.0, red), &two_runs), 254, "a run that turns blue against one red run");
        let empty = |x: f64| smooth_key((x, 150.0), (20.0, 20.0), Paint::None, Paint::None, 0.0);
        assert_eq!(steps(&smooth_key((50.0, 150.0), (20.0, 20.0), Paint::solid(red), Paint::None, 0.0), &empty(250.0)), 9, "a fill against none");
        let nothing = |c: Color| Node::path(NodeId(1), PathData::new(vec![]), Appearance::basic(Paint::solid(c), Paint::None, 0.0));
        assert_eq!(steps(&nothing(red), &nothing(blue)), 254, "keys without bounds whose colors differ");
        assert_eq!(steps(&nothing(red), &nothing(red)), 1, "keys without bounds of the same color");
    }

    /// Smooth Color makes at most eight steps per point of the largest of the keys' widths and
    /// heights and the distance between their centers along either axis.
    #[test]
    fn smooth_color_makes_at_most_eight_steps_a_point() {
        let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
        for (dx, steps) in [(0.0, 160), (20.0, 160), (20.1, 161), (25.0, 200), (31.5, 252), (40.0, 254)] {
            assert_eq!(smooth((50.0, 150.0), (50.0 + dx, 150.0), (20.0, 20.0), red, blue), steps, "{dx} pt apart");
        }
        assert_eq!(smooth((100.0, 150.0), (100.0, 175.0), (20.0, 20.0), red, blue), 200, "25 pt apart vertically");
        assert_eq!(smooth((100.0, 150.0), (100.0, 150.0), (5.0, 5.0), red, blue), 40, "5 pt squares on each other");
        assert_eq!(smooth((100.0, 150.0), (100.0, 150.0), (25.0, 5.0), red, blue), 200, "the longer side counts");
        assert_eq!(smooth((100.0, 150.0), (100.0, 150.0), (1.0, 1.0), red, blue), 8);
    }

    /// Smooth Color between keys of the same colors counts the largest distance between their
    /// corresponding visible edges in mean key widths or heights, rounded, less one; so do keys
    /// with gradients, whatever their colors.
    #[test]
    fn smooth_color_between_the_same_colors_counts_by_distance() {
        let red = Color::rgb8(255, 0, 0);
        let same = |a, b, size| smooth(a, b, size, red, red);
        for (dx, steps) in [(25.0, 1), (50.0, 2), (100.0, 4), (200.0, 9), (400.0, 19), (800.0, 39)] {
            assert_eq!(same((50.0, 150.0), (50.0 + dx, 150.0), (20.0, 20.0)), steps, "20 pt squares {dx} pt apart");
        }
        for (side, steps) in [(5.0, 39), (10.0, 19), (40.0, 4), (80.0, 2)] {
            assert_eq!(same((50.0, 150.0), (250.0, 150.0), (side, side)), steps, "{side} pt squares");
        }
        assert_eq!(same((50.0, 150.0), (250.0, 150.0), (80.0, 10.0)), 2, "wide");
        assert_eq!(same((50.0, 150.0), (250.0, 150.0), (10.0, 80.0)), 19, "tall");
        assert_eq!(same((50.0, 250.0), (250.0, 50.0), (20.0, 20.0)), 9, "diagonal");
        assert_eq!(same((50.0, 250.0), (250.0, 50.0), (80.0, 10.0)), 19, "wide and diagonal");
        assert_eq!(same((50.0, 150.0), (1050.0, 150.0), (1.0, 1.0)), 999);
        assert_eq!(same((50.0, 150.0), (1052.0, 150.0), (1.0, 1.0)), 1000, "at most 1000");
        assert_eq!(same((50.0, 150.0), (50.0, 150.0), (20.0, 20.0)), 1, "at least one");
        assert_eq!(same((50.0, 150.0), (250.0, 150.0), (0.0, 20.0)), 9, "vertical lines, measured in their height");
        assert_eq!(same((50.0, 150.0), (50.0, 350.0), (20.0, 0.0)), 9, "horizontal lines, measured in their width");
        assert_eq!(same((50.0, 150.0), (60.0, 150.0), (0.0, 0.0)), 9, "points, measured in points");
        let key = |c, size, stroke: f64| smooth_key(c, size, Paint::solid(red), Paint::solid(Color::BLACK), stroke);
        let wide =
            blend_step_count(&key((50.0, 150.0), (10.0, 20.0), 0.0), &key((250.0, 150.0), (80.0, 20.0), 0.0), BlendSpacing::SmoothColor, 200.0);
        assert_eq!(wide, 4, "keys of different widths");
        let strokes =
            blend_step_count(&key((50.0, 150.0), (20.0, 20.0), 1.0), &key((250.0, 150.0), (20.0, 20.0), 10.0), BlendSpacing::SmoothColor, 200.0);
        assert_eq!(strokes, 7, "strokes widen the visible edges");
        let gradient = |a: Color, b: Color| {
            Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
                Default::default(),
                vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)],
            ))))
        };
        let shaded = |c, fill| smooth_key(c, (20.0, 20.0), fill, Paint::None, 0.0);
        let blue = Color::rgb8(0, 0, 255);
        for (from, to) in [(gradient(red, blue), gradient(red, blue)), (gradient(red, blue), gradient(blue, red))] {
            assert_eq!(blend_step_count(&shaded((50.0, 150.0), from), &shaded((250.0, 150.0), to), BlendSpacing::SmoothColor, 200.0), 9);
        }
    }

    /// Smooth Color counts a change of object, fill or stroke opacity like a change of color, so a
    /// fade from a color to the same color at 0% opacity gets as many steps as a full color change.
    #[test]
    fn smooth_color_counts_a_change_of_opacity_like_a_change_of_color() {
        let red = Color::rgb8(255, 0, 0);
        let key = |x: f64| smooth_key((x, 150.0), (20.0, 20.0), Paint::solid(red), Paint::solid(red), 1.0);
        let steps = |a: &Node, b: &Node| blend_step_count(a, b, BlendSpacing::SmoothColor, 200.0);
        assert_eq!(steps(&key(50.0), &key(250.0)), 9, "the same color and opacity count by distance");
        for (opacity, want) in [(0.0, 254), (0.5, 127)] {
            let mut faded = key(250.0);
            faded.opacity = opacity;
            assert_eq!(steps(&key(50.0), &faded), want, "object opacity {opacity}");
            assert_eq!(steps(&faded, &key(50.0)), want, "object opacity {opacity}, reversed");
        }
        let mut faded_fill = key(250.0);
        faded_fill.appearance.fill_mut().unwrap().opacity = 0.0;
        assert_eq!(steps(&key(50.0), &faded_fill), 254, "fill opacity");
        let mut faded_stroke = key(250.0);
        faded_stroke.appearance.stroke_mut().unwrap().opacity = 0.0;
        assert_eq!(steps(&key(50.0), &faded_stroke), 254, "stroke opacity");
        assert_eq!(most_steps(&key(50.0), &faded_stroke, BlendSpacing::SmoothColor, false, None), 254, "a copy counts the opacity change too");
        faded_stroke.appearance.stroke_mut().unwrap().width = 0.0;
        assert_eq!(steps(&key(50.0), &faded_stroke), 254, "stroke opacity with weight on one key");
        let mut unpainted_stroke = smooth_key((250.0, 150.0), (20.0, 20.0), Paint::solid(red), Paint::None, 1.0);
        unpainted_stroke.appearance.stroke_mut().unwrap().opacity = 0.0;
        assert_eq!(steps(&key(50.0), &unpainted_stroke), 9, "a stroke with paint on one key");
        let hidden_stroke = |x: f64, opacity: f32| {
            let mut k = key(x);
            let stroke = k.appearance.stroke_mut().unwrap();
            (stroke.visible, stroke.opacity) = (false, opacity);
            k
        };
        assert_eq!(steps(&hidden_stroke(50.0, 1.0), &hidden_stroke(250.0, 0.0)), 9, "a stroke hidden on both keys");
        let weightless = |x: f64| smooth_key((x, 150.0), (20.0, 20.0), Paint::solid(red), Paint::solid(red), 0.0);
        let mut weightless_faded = weightless(250.0);
        weightless_faded.appearance.stroke_mut().unwrap().opacity = 0.0;
        assert_eq!(steps(&weightless(50.0), &weightless_faded), 9, "the opacity of a stroke with no weight on either key");
        let mut out_of_range = key(250.0);
        out_of_range.opacity = 3.0;
        assert_eq!(steps(&key(50.0), &out_of_range), 9, "opacities compare within 0 to 1");
        let hidden_fill = |x: f64, opacity: f32| {
            let mut k = key(x);
            let fill = k.appearance.fill_mut().unwrap();
            (fill.visible, fill.opacity) = (false, opacity);
            k
        };
        assert_eq!(steps(&hidden_fill(50.0, 1.0), &hidden_fill(250.0, 0.0)), 9, "a fill hidden on both keys");
        assert_eq!(steps(&key(50.0), &hidden_fill(250.0, 0.0)), 254, "a fill hidden on one key");
    }

    /// A separation plate clears the paint of an overprinting row it does not print and keeps the
    /// paint the row was given as its source. A fade of that row counts as it does in the composite.
    #[test]
    fn smooth_color_counts_the_opacity_of_rows_a_plate_clears() {
        let red = Paint::solid(Color::rgb8(255, 0, 0));
        let key = |x: f64| smooth_key((x, 150.0), (20.0, 20.0), red.clone(), red.clone(), 1.0);
        let clear_fill = |k: &mut Node| {
            let fill = k.appearance.fill_mut().unwrap();
            fill.plate_source = Some(Box::new(std::mem::replace(&mut fill.paint, Paint::None)));
        };
        let clear_stroke = |k: &mut Node| {
            let stroke = k.appearance.stroke_mut().unwrap();
            stroke.plate_source = Some(Box::new(std::mem::replace(&mut stroke.paint, Paint::None)));
        };
        let steps = |a: &Node, b: &Node| blend_step_count(a, b, BlendSpacing::SmoothColor, 200.0);
        for (cleared_a, cleared_b) in [(true, false), (false, true), (true, true)] {
            let (mut a, mut b) = (key(50.0), key(250.0));
            b.appearance.fill_mut().unwrap().opacity = 0.0;
            assert_eq!(steps(&a, &b), 254, "the composite fill");
            if cleared_a {
                clear_fill(&mut a);
            }
            if cleared_b {
                clear_fill(&mut b);
            }
            assert_eq!(steps(&a, &b), 254, "a fill cleared on the keys ({cleared_a}, {cleared_b})");

            let (mut a, mut b) = (key(50.0), key(250.0));
            b.appearance.stroke_mut().unwrap().opacity = 0.0;
            assert_eq!(steps(&a, &b), 254, "the composite stroke");
            if cleared_a {
                clear_stroke(&mut a);
            }
            if cleared_b {
                clear_stroke(&mut b);
            }
            assert_eq!(steps(&a, &b), 254, "a stroke cleared on the keys ({cleared_a}, {cleared_b})");
        }
    }

    /// Keys with a gradient count by distance in the composite, so they do on a plate that clears
    /// the gradient too, whatever opacity changes between them.
    #[test]
    fn smooth_color_counts_by_distance_when_a_plate_clears_a_gradient() {
        let gradient = || Paint::Gradient(Box::new(red_to_blue(GradientKind::Linear)));
        let steps = |a: &Node, b: &Node| blend_step_count(a, b, BlendSpacing::SmoothColor, 200.0);
        let key = |x: f64, opacity: f32| {
            let mut k = smooth_key((x, 150.0), (20.0, 20.0), gradient(), Paint::solid(Color::BLACK), 1.0);
            k.appearance.fill_mut().unwrap().opacity = opacity;
            k
        };
        let clear = |mut k: Node| {
            let fill = k.appearance.fill_mut().unwrap();
            fill.plate_source = Some(Box::new(std::mem::replace(&mut fill.paint, Paint::None)));
            k
        };
        let composite = steps(&key(50.0, 1.0), &key(250.0, 0.0));
        assert!(composite < 20, "{composite} steps by distance");
        assert_eq!(steps(&clear(key(50.0, 1.0)), &clear(key(250.0, 0.0))), composite, "a fading fill");

        let text = |x: f64, opacity: f32| {
            let style = crate::CharStyle { fill: gradient(), ..Default::default() };
            let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(x, 150.0), "Hi", style))));
            n.opacity = opacity;
            n
        };
        let clear_run = |mut n: Node| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
            let style = &mut t.runs[0].style;
            style.fill_plate_source = Some(Box::new(std::mem::replace(&mut style.fill, Paint::None)));
            n
        };
        let composite = steps(&text(50.0, 1.0), &text(250.0, 0.0));
        assert!(composite < 100, "{composite} text steps by distance");
        assert_eq!(steps(&clear_run(text(50.0, 1.0)), &clear_run(text(250.0, 0.0))), composite, "a fading text object");
    }

    /// `n` with the fill (`fill`) or the stroke of its top row cleared as a separation plate that
    /// does not print it clears it.
    fn plate_cleared(mut n: Node, fill: bool) -> Node {
        let (paint, source) = if fill {
            let row = n.appearance.fill_mut().unwrap();
            (&mut row.paint, &mut row.plate_source)
        } else {
            let row = n.appearance.stroke_mut().unwrap();
            (&mut row.paint, &mut row.plate_source)
        };
        *source = Some(Box::new(std::mem::replace(paint, Paint::None)));
        n
    }

    /// A point pairs with the rows of a shape as in the composite when a separation plate clears
    /// one of them on either key.
    #[test]
    fn smooth_color_pairs_a_point_with_rows_a_plate_clears() {
        let red = Paint::solid(Color::rgb8(255, 0, 0));
        let steps = |a: &Node, b: &Node| blend_step_count(a, b, BlendSpacing::SmoothColor, 200.0);
        let shape = |fill: &Paint, opacity: f32| {
            let mut n = smooth_key((0.0, 0.0), (40.0, 40.0), fill.clone(), Paint::solid(Color::BLACK), 2.0);
            n.appearance.fill_mut().unwrap().opacity = opacity;
            n
        };
        let point = |fill: &Paint| {
            let appearance = Appearance::basic(fill.clone(), Paint::solid(Color::BLACK), 2.0);
            Node::path(NodeId(2), PathData::single(SubPath::polyline(&[Point::new(200.0, 0.0)], false)), appearance)
        };
        assert_eq!(steps(&point(&red), &shape(&red, 0.5)), 127, "the composite fill");
        for (point, shape) in [
            (plate_cleared(point(&red), true), shape(&red, 0.5)),
            (point(&red), plate_cleared(shape(&red, 0.5), true)),
            (plate_cleared(point(&red), true), plate_cleared(shape(&red, 0.5), true)),
        ] {
            assert_eq!(steps(&point, &shape), 127, "a cleared fill");
            assert_eq!(steps(&shape, &point), 127, "a cleared fill, reversed");
        }

        let gradient = Paint::Gradient(Box::new(red_to_blue(GradientKind::Linear)));
        let mut faded = shape(&gradient, 1.0);
        faded.opacity = 0.0;
        let composite = steps(&point(&gradient), &faded);
        assert!(composite < 20, "{composite} steps by distance");
        assert_eq!(steps(&plate_cleared(point(&gradient), true), &faded), composite, "a gradient cleared on the point");
        assert_eq!(steps(&plate_cleared(point(&gradient), true), &plate_cleared(faded, true)), composite, "a gradient cleared on both keys");

        // With its first fill cleared, the point's second fill mixes with the shape's first.
        let two_fills = |mut n: Node| {
            n.appearance.items = [&red, &Paint::solid(Color::WHITE)].map(|p| AppearanceItem::Fill(crate::FillLayer::new(p.clone()))).into();
            n
        };
        let mut plate = two_fills(point(&red));
        assert!(steps(&plate, &two_fills(shape(&red, 1.0))) < 20, "the composite's fills match");
        let AppearanceItem::Fill(first) = &mut plate.appearance.items[0] else { panic!("a fill") };
        first.plate_source = Some(Box::new(std::mem::replace(&mut first.paint, Paint::None)));
        assert_eq!(steps(&plate, &two_fills(shape(&red, 1.0))), 254, "the plate mixes white with red");
    }

    /// The distance between keys is measured in their composite sizes on a plate that clears
    /// their strokes, inside groups and on text too.
    #[test]
    fn smooth_color_measures_keys_with_the_strokes_a_plate_clears() {
        let gradient = || Paint::Gradient(Box::new(red_to_blue(GradientKind::Linear)));
        let steps = |a: &Node, b: &Node| blend_step_count(a, b, BlendSpacing::SmoothColor, 200.0);
        let key = |x: f64| smooth_key((x, 150.0), (20.0, 20.0), Paint::solid(Color::BLACK), gradient(), 20.0);
        let cleared = |x: f64| plate_cleared(key(x), false);
        assert_eq!(steps(&key(50.0), &key(250.0)), 4, "the composite");
        assert_eq!(steps(&cleared(50.0), &cleared(250.0)), 4, "cleared strokes");
        let grouped = |n: Node| Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(n)], clip: false });
        assert_eq!(steps(&grouped(cleared(50.0)), &grouped(cleared(250.0))), 4, "cleared strokes in groups");
        let plain = grouped(key(50.0));
        assert!(with_cleared_paints(&plain).is_none(), "nothing is copied without a cleared paint");

        let text = |x: f64, plate: bool| {
            let mut style = crate::CharStyle { stroke: gradient(), stroke_width: 20.0, ..Default::default() };
            if plate {
                style.stroke_plate_source = Some(Box::new(std::mem::replace(&mut style.stroke, Paint::None)));
            }
            Node::new(NodeId(4), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(x, 150.0), "Hi", style))))
        };
        let composite = steps(&text(50.0, false), &text(250.0, false));
        assert_eq!(steps(&text(50.0, true), &text(250.0, true)), composite, "a cleared character stroke");
        let spec = BlendSpec { spacing: BlendSpacing::SmoothColor, ..Default::default() };
        let settled = |a: Node, b: Node| blend_steps_settled(&[Arc::new(a), Arc::new(b)], &spec, 1.0, 0.0);
        assert!(settled(key(50.0), key(250.0)), "the composite count is settled");
        assert!(settled(cleared(50.0), cleared(250.0)), "the count with cleared strokes is settled");
    }

    /// When the keys' stacks differ, the steps' top fill still fades from one key's fill opacity
    /// to the other's.
    #[test]
    fn a_top_fill_fades_its_opacity_when_the_stacks_differ() {
        let red = Paint::solid(Color::rgb8(255, 0, 0));
        let a = Appearance::basic(red.clone(), Paint::None, 0.0);
        let mut b = Appearance::basic(red, Paint::None, 0.0);
        b.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0)));
        b.fill_mut().unwrap().opacity = 0.0;
        assert!(!appearance_stacks_match(&a, &b));
        for (t, want) in [(0.25, 0.75), (0.75, 0.25)] {
            let step = lerp_appearance(&a, &b, t);
            assert_eq!(step.fill().map(|f| f.opacity), Some(want), "at {t}");
        }
    }

    #[test]
    fn a_top_fill_with_a_plate_source_fades_its_opacity_when_the_stacks_differ() {
        let red = Paint::solid(Color::rgb8(255, 0, 0));
        let mut a = Appearance::basic(Paint::None, Paint::None, 0.0);
        a.fill_mut().unwrap().plate_source = Some(Box::new(red.clone()));
        let mut b = Appearance::basic(red, Paint::None, 0.0);
        b.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0)));
        b.fill_mut().unwrap().opacity = 0.0;
        assert!(!appearance_stacks_match(&a, &b));
        assert_eq!(painted_against_none(&top_fill_source(&a), &top_fill_source(&b), 0.25), None);
        let step = lerp_appearance(&a, &b, 0.25);
        assert_eq!(step.fill().map(|f| f.opacity), Some(0.75));
    }

    #[test]
    fn a_top_pattern_fill_has_the_same_opacity_whether_or_not_the_stacks_match() {
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let a = Appearance::basic(pattern.clone(), Paint::None, 0.0);
        let mut matching_b = Appearance::basic(Paint::None, Paint::None, 0.0);
        matching_b.fill_mut().unwrap().opacity = 0.0;
        let mut b = matching_b.clone();
        b.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 1.0)));
        assert!(appearance_stacks_match(&a, &matching_b));
        assert!(!appearance_stacks_match(&a, &b));
        let matching_step = lerp_appearance(&a, &matching_b, 0.25);
        let step = lerp_appearance(&a, &b, 0.25);
        assert_eq!(step.fill_paint(), pattern);
        let opacity = step.fill().map(|f| f.opacity);
        assert_eq!(opacity, matching_step.fill().map(|f| f.opacity));
        assert_eq!(opacity, Some(0.75));
    }

    /// Smooth Color reads the opacity of groups and of their members, and of a point's rows
    /// against the rows they replace on a shape.
    #[test]
    fn smooth_color_reads_the_opacity_of_groups_members_and_points() {
        let red = Color::rgb8(255, 0, 0);
        let square = |x: f64, opacity: f32| {
            let mut s = smooth_key((x, 150.0), (20.0, 20.0), Paint::solid(red), Paint::None, 0.0);
            s.opacity = opacity;
            Arc::new(s)
        };
        let group = |x: f64, member: f32| Node::new(NodeId(1), NodeKind::Group { children: vec![square(x, 1.0), square(x, member)], clip: false });
        let steps = |a: &Node, b: &Node| blend_step_count(a, b, BlendSpacing::SmoothColor, 200.0);
        assert_eq!(steps(&group(50.0, 1.0), &group(250.0, 1.0)), 9, "groups of the same opacity");
        assert_eq!(steps(&group(50.0, 1.0), &group(250.0, 0.0)), 254, "a member that fades out");
        let mut faded_group = group(250.0, 1.0);
        faded_group.opacity = 0.0;
        assert_eq!(steps(&group(50.0, 1.0), &faded_group), 254, "a group that fades out");
        let mut filled_group = Node::new(NodeId(1), NodeKind::Group { children: vec![square(50.0, 1.0), square(250.0, 1.0)], clip: false });
        filled_group.appearance.set_fill(Paint::solid(red));
        let mut faded_group_fill = filled_group.clone();
        faded_group_fill.appearance.fill_mut().unwrap().opacity = 0.0;
        assert_eq!(steps(&filled_group, &faded_group_fill), 254, "a group's own fill opacity");
        let half = |x: f64| Arc::unwrap_or_clone(square(x, 0.5));
        let wrapped = Node::new(NodeId(1), NodeKind::Group { children: vec![square(50.0, 0.5)], clip: false });
        assert!(member_pairing(&wrapped, &half(250.0)).is_some());
        for (a, b) in [(&wrapped, &half(250.0)), (&half(250.0), &wrapped)] {
            assert_eq!(steps(a, b), 9, "a path in an opaque wrapper against the same path in an opaque group");
        }
        let stroked = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::None, Paint::solid(Color::BLACK), 2.0);
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        appearance.stroke_mut().unwrap().opacity = 0.5;
        let point = Node::path(NodeId(2), PathData::single(SubPath::polyline(&[Point::new(200.0, 0.0)], false)), appearance);
        for (a, b) in [(&stroked, &point), (&point, &stroked)] {
            assert_eq!(steps(a, b), 127, "a point's stroke at half the shape's stroke opacity");
        }
    }

    /// A Smooth Color blend counts each pair of keys on its own.
    #[test]
    fn smooth_color_counts_each_pair_of_keys() {
        let key = |x: f64, c: Color| Arc::new(smooth_key((x, 150.0), (20.0, 20.0), Paint::solid(c), Paint::None, 0.0));
        let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
        let spec = BlendSpec::default();
        assert_eq!(blend_steps(&[key(50.0, red), key(150.0, red), key(250.0, blue)], &spec), vec![4, 254]);
        assert_eq!(blend_steps(&[key(50.0, red), key(150.0, blue), key(250.0, red)], &spec), vec![254, 254]);
    }

    /// A Smooth Color blend between different colors inside another blend's keys counts as the
    /// steps its colors ask for, so the outer blend keeps the steps it asks for within
    /// [`MAX_BLEND_STEPS`]: 200 steps, each a copy making 254 more. The copies keep their keys'
    /// colors, also halfway between a red-to-blue and a blue-to-red blend.
    #[test]
    fn a_smooth_color_blend_in_a_key_counts_its_color_steps() {
        let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
        let key = |x: f64, c: Color| smooth_key((x, 150.0), (20.0, 20.0), Paint::solid(c), Paint::None, 0.0);
        let inner = |x: f64, from: Color, to: Color| blend_of(key(x, from), key(x + 100.0, to), BlendSpacing::SmoothColor);
        let outer = blend_of(inner(0.0, red, blue), inner(500.0, red, blue), BlendSpacing::Steps(200));
        let (keys, spec) = blend_parts(&outer).unwrap();
        assert_eq!(blend_steps(keys, spec), vec![200]);
        let crossed = blend_of(inner(0.0, red, blue), inner(500.0, blue, red), BlendSpacing::Steps(199));
        let (keys, spec) = blend_parts(&crossed).unwrap();
        assert_eq!(blend_steps(keys, spec), vec![199]);
        let drawn = blend_expand(keys, spec);
        let Some(NodeKind::Blend { children, .. }) = drawn.get(100).map(|n| &n.kind) else { panic!("a copy of a blend halfway") };
        let fills: Vec<_> = children.iter().map(|k| k.appearance.fill_paint().color()).collect();
        assert!(fills == [Some(red), Some(blue)] || fills == [Some(blue), Some(red)], "{fills:?}");
    }

    /// A Smooth Color blend between the same colors inside another blend's keys counts as up to
    /// 1000 steps, which a copy turned to a path can ask for: 200 steps of copies of it come
    /// down to 99.
    #[test]
    fn a_smooth_color_blend_of_the_same_colors_in_a_key_counts_up_to_1000_steps() {
        let red = Color::rgb8(255, 0, 0);
        let key = |x: f64| smooth_key((x, 150.0), (20.0, 20.0), Paint::solid(red), Paint::None, 0.0);
        let inner = |x: f64| blend_of(key(x), key(x + 100.0), BlendSpacing::SmoothColor);
        let outer = blend_of(inner(0.0), inner(500.0), BlendSpacing::Steps(200));
        let (keys, spec) = blend_parts(&outer).unwrap();
        assert_eq!(blend_steps(keys, spec), vec![99]);
    }

    #[test]
    fn separated_nested_blends_use_the_placed_size_and_composite_budget() {
        let cyan = Color::rgb8(0, 255, 255);
        let key = |x: f64, size: f64, color: Color| smooth_key((x, 150.0), (size, size), Paint::solid(color), Paint::None, 0.0);
        let inner = |x: f64, size: f64, end: Color| blend_of(key(x, size, cyan), key(x + size * 2.0, size, end), BlendSpacing::SmoothColor);
        let separated = |mut inner: Node| {
            let NodeKind::Blend { children, spec } = &mut inner.kind else { panic!("expected a nested blend to separate") };
            retain_plate_sources(children, spec);
            for child in children {
                Arc::make_mut(child).appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            }
            inner
        };
        let small = inner(0.0, 1.0, Color::WHITE);
        let large = inner(500.0, 100.0, Color::WHITE);
        let composite = blend_of(small.clone(), large.clone(), BlendSpacing::Steps(3));
        let plate = blend_of(separated(small), separated(large), BlendSpacing::Steps(3));
        let requested = |node: &Node| {
            let (keys, spec) = blend_parts(node).unwrap();
            blend_expand(keys, spec).iter().filter_map(|node| blend_parts(node)).map(|(keys, spec)| blend_steps(keys, spec)).collect::<Vec<_>>()
        };
        let expected = requested(&composite);
        assert!(expected.iter().any(|steps| steps == &[254]));
        assert_eq!(requested(&plate), expected);

        let left = inner(0.0, 20.0, cyan);
        let right = inner(500.0, 20.0, cyan);
        let plate = blend_of(separated(left.clone()), separated(right.clone()), BlendSpacing::Steps(200));
        let composite = blend_of(left, right, BlendSpacing::Steps(200));
        let (keys, spec) = blend_parts(&composite).unwrap();
        let expected = blend_steps(keys, spec);
        assert!(expected[0] < 200);
        let (keys, spec) = blend_parts(&plate).unwrap();
        assert_eq!(blend_steps(keys, spec), expected);
    }

    /// A count is settled when moving the lengths by 0.01 pt and the colors by 0.001 can't change
    /// it: Specified Steps always; Specified Distance unless the spine's length is a half step from
    /// where its count changes; Smooth Color unless the colors differ by too little to count, the
    /// color difference or the keys' reach sits where its count changes, or keys of the same color
    /// are at most four times 0.01 pt wide.
    #[test]
    fn steps_settle_unless_rounding_can_change_their_count() {
        let (length, color) = (0.01, 0.001);
        let settled = |a: Node, b: Node, spacing: BlendSpacing| {
            let spec = BlendSpec { spacing, ..Default::default() };
            blend_steps_settled(&[Arc::new(a), Arc::new(b)], &spec, length, color)
        };
        let filled = |x: f64, size: f64, c: Color| smooth_key((x, 0.0), (size, size), Paint::solid(c), Paint::None, 0.0);
        let gray = |x: f64| filled(x, 10.0, Color::rgb(0.5, 0.5, 0.5));

        // The keys' centers are 100 pt apart: 100 / 25 is 4, and 100 / (100 / 3.5) is 3.5.
        assert!(settled(gray(0.0), gray(100.0), BlendSpacing::Steps(3)));
        assert!(settled(gray(0.0), gray(100.0), BlendSpacing::Distance(25.0)));
        assert!(!settled(gray(0.0), gray(100.0), BlendSpacing::Distance(100.0 / 3.5)));

        // Smooth Color between colors that differ: by a 2,000th of a step, by 51 steps of 255
        // (settled) and by 51.5 (where the count changes).
        let red = |x: f64, r: f32| filled(x, 10.0, Color::rgb(r, 0.0, 0.0));
        assert!(!settled(red(0.0, 0.0), red(100.0, 0.0005), BlendSpacing::SmoothColor));
        assert!(settled(red(0.0, 0.0), red(100.0, 51.0 / 255.0), BlendSpacing::SmoothColor));
        assert!(!settled(red(0.0, 0.0), red(100.0, 51.5 / 255.0), BlendSpacing::SmoothColor));
        // Black to white is counted by the keys' reach, eight steps a point: 10 pt is settled,
        // 10.0625 pt (80.5 steps) is not.
        let near = |size: f64| settled(filled(0.0, size, Color::BLACK), filled(5.0, size, Color::WHITE), BlendSpacing::SmoothColor);
        assert!(near(10.0));
        assert!(!near(10.0625));
        // Keys without bounds are counted by their colors alone.
        let bare = |r: f32| Node::path(NodeId(1), PathData::default(), Appearance::basic(Paint::solid(Color::rgb(r, 0.0, 0.0)), Paint::None, 0.0));
        assert!(settled(bare(0.0), bare(51.0 / 255.0), BlendSpacing::SmoothColor));
        assert!(!settled(bare(0.0), bare(51.5 / 255.0), BlendSpacing::SmoothColor));
        // Keys of the same color are counted by distance in key sizes; keys 0.04 pt wide or less
        // are never settled.
        assert!(settled(gray(0.0), gray(100.0), BlendSpacing::SmoothColor));
        assert!(!settled(filled(0.0, 0.04, Color::rgb(0.5, 0.5, 0.5)), filled(100.0, 0.04, Color::rgb(0.5, 0.5, 0.5)), BlendSpacing::SmoothColor));
        assert!(settled(filled(0.0, 0.05, Color::rgb(0.5, 0.5, 0.5)), filled(100.0, 0.05, Color::rgb(0.5, 0.5, 0.5)), BlendSpacing::SmoothColor));
    }

    #[test]
    fn shifted_512_point_blend_bounds_tables_and_preserves_steps() {
        let mut pts: Vec<(f64, f64, f64)> = (0..512)
            .map(|i| {
                let u = i as f64 / 512.0;
                (u, 0.3 + 0.5 * (u * std::f64::consts::TAU).sin().abs(), 0.5)
            })
            .collect();
        pts.push((0.5, 0.3, 0.5));
        pts.push((0.5, 1.0, 1.0));
        pts.push((1.0, 0.3, 0.5));
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));

        let sq = PathData::single(SubPath::polyline(
            &[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)],
            true,
        ));
        let make_key = |start: f64| {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
            let st = ap.stroke_mut().unwrap();
            st.profile = Some(WidthProfile { points: pts.clone() });
            st.profile_start = start;
            Node::path(NodeId(1), sq.clone(), ap)
        };
        let a = Arc::new(make_key(0.25));
        let b = Arc::new(make_key(0.3751));
        let lerp = Lerp::new(&a, &b, (None, None));
        let step = lerp.at(0.5);
        let prof = step.appearance.stroke().unwrap().profile.as_ref().unwrap();
        assert!(prof.points.len() <= 540, "output table must stay bounded: {}", prof.points.len());
        // Both shifted steps (at 0.75 from `a` and 0.8751 from `b`) are preserved.
        assert!(steps_at(prof, 0.75), "step from first key must survive thinning");
        assert!(steps_at(prof, 0.8751), "step from second key must survive thinning");

        // Equal offsets keep the direct unshifted interpolation path.
        let b_eq = Arc::new(make_key(0.25));
        let lerp_eq = Lerp::new(&a, &b_eq, (None, None));
        assert!(lerp_eq.profiles.iter().all(Option::is_none));
        let step_eq = lerp_eq.at(0.5);
        assert!((step_eq.appearance.stroke().unwrap().profile_start - 0.25).abs() < 1e-12);

        // Open-path thinning retains isolated width peaks (e.g. knot 1 of 600 at width 1).
        let open = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(600.0, 0.0)], false));
        let mut spike_pts: Vec<(f64, f64, f64)> = (0..600).map(|k| (k as f64 / 599.0, 0.0, 0.0)).collect();
        spike_pts[1] = (1.0 / 599.0, 1.0, 1.0);
        let mut ap_spike = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        ap_spike.stroke_mut().unwrap().profile = Some(WidthProfile { points: spike_pts });
        let n_spike = Arc::new(Node::path(NodeId(10), open.clone(), ap_spike));
        let n_uni = Arc::new(Node::path(NodeId(11), open, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0)));
        let half = Lerp::new(&n_spike, &n_uni, (None, None)).at(0.5);
        let half_prof = half.appearance.stroke().unwrap().profile.as_ref().unwrap();
        assert!((half_prof.at(1.0 / 599.0).0 - 1.0).abs() < 1e-6, "isolated peak at knot 1 preserved");

        // Ordinary unshifted 513-point alternating blend preserves all interior knots without budget thinning.
        let mut alt_pts: Vec<(f64, f64, f64)> =
            (0..=512).map(|k| (k as f64 / 512.0, if k % 2 == 0 { 0.0 } else { 1.0 }, if k % 2 == 0 { 0.0 } else { 1.0 })).collect();
        alt_pts[1] = (1.0 / 512.0, 0.25, 0.25);
        let open2 = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(512.0, 0.0)], false));
        let mut ap_alt = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        ap_alt.stroke_mut().unwrap().profile = Some(WidthProfile { points: alt_pts });
        let n_alt = Arc::new(Node::path(NodeId(12), open2.clone(), ap_alt));
        let n_uni2 = Arc::new(Node::path(NodeId(13), open2, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0)));
        let half_alt = Lerp::new(&n_alt, &n_uni2, (None, None)).at(0.5);
        let alt_prof = half_alt.appearance.stroke().unwrap().profile.as_ref().unwrap();
        assert!((alt_prof.at(1.0 / 512.0).0 - 0.625).abs() < 1e-6, "ordinary blend retains knot 1 at 0.625");

        // Turned 512-knot closed squares still sample the cut span accurately (0.890625 at original 0.375 -> 0.125).
        let mut dense_cut = vec![(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (0.75, 1.0, 1.0)];
        for k in 1..=508 {
            dense_cut.push((0.75 + 0.25 * (k as f64 / 509.0), 1.0, 1.0));
        }
        dense_cut.push((1.0, 1.0, 1.0));
        let mut ap_dc = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        ap_dc.stroke_mut().unwrap().profile = Some(WidthProfile { points: dense_cut });
        let dc_a = Arc::new(Node::path(NodeId(14), sq.clone(), ap_dc));
        let dc_b = Arc::new(dc_a.as_ref().clone());
        let turned_dc = Lerp::new(&dc_a, &dc_b, (Some(1), Some(1))).at(0.5);
        let turned_dc_prof = turned_dc.appearance.stroke().unwrap().profile.as_ref().unwrap();
        assert!((turned_dc_prof.at(0.125).0 - 0.890625).abs() < 1e-6, "cut span retains sample accuracy: {:?}", turned_dc_prof.at(0.125));

        // Turned 64-knot closed squares bound non-cut span sampling.
        let pts_64: Vec<(f64, f64, f64)> = (0..64).map(|k| (k as f64 / 63.0, (k % 2) as f64, (k % 2) as f64)).collect();
        let mut ap_64 = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        ap_64.stroke_mut().unwrap().profile = Some(WidthProfile { points: pts_64 });
        let sq64_a = Arc::new(Node::path(NodeId(15), sq.clone(), ap_64));
        let sq64_b = Arc::new(sq64_a.as_ref().clone());
        let step64 = Lerp::new(&sq64_a, &sq64_b, (Some(1), Some(1))).at(0.5);
        let p64_len = step64.appearance.stroke().unwrap().profile.as_ref().unwrap().points.len();
        assert!(p64_len < 400, "turned 64-knot blend stays bounded: {p64_len}");

        // Small accepted nonzero offsets (5e-10) preserve their seam dot width (~0.5 halfway vs start=0).
        let mut ap_eps = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
        {
            let st = ap_eps.stroke_mut().unwrap();
            st.profile = Some(WidthProfile::taper_start());
            st.profile_start = 5e-10;
        }
        let mut ap_zero = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
        ap_zero.stroke_mut().unwrap().profile = Some(WidthProfile::taper_start());
        let n_eps = Arc::new(Node::path(NodeId(16), sq.clone(), ap_eps));
        let n_zero = Arc::new(Node::path(NodeId(17), sq, ap_zero));
        let half_eps = Lerp::new(&n_eps, &n_zero, (None, None)).at(0.5);
        let st_eps = half_eps.appearance.stroke().unwrap();
        let prof_eps = st_eps.profile.as_ref().unwrap();
        let out_w = prof_eps.at(0.0);
        assert!((out_w.0 - 0.5).abs() < 1e-4 && (out_w.1 - 0.5).abs() < 1e-4, "5e-10 offset blends outgoing start to ~0.5: {out_w:?}");
        let dot_w = st_eps.profile_width_at(prof_eps, 0.0, true);
        assert!(
            (dot_w.0 - 1.0).abs() < 1e-4 && (dot_w.1 - 1.0).abs() < 1e-4,
            "closed seam dot at 0 takes wider incoming/outgoing limit (~1.0): {dot_w:?}"
        );

        // Distinct shifted seams 2^-25 apart (~2.98e-8) keep their own step positions (~0.5 halfway).
        let sq2 = PathData::single(SubPath::polyline(
            &[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 100.0), Point::new(0.0, 100.0)],
            true,
        ));
        let step_prof = WidthProfile { points: vec![(0.0, 0.0, 0.0), (1.0, 1.0, 1.0)] };
        let make_shifted = |id: u64, start: f64| {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
            let st = ap.stroke_mut().unwrap();
            st.profile = Some(step_prof.clone());
            st.profile_start = start;
            Arc::new(Node::path(NodeId(id), sq2.clone(), ap))
        };
        let off_a = 0.125;
        let off_b = 0.125 + f64::exp2(-25.0);
        let mid_sliver = Lerp::new(&make_shifted(18, off_a), &make_shifted(19, off_b), (None, None)).at(0.5);
        let mid_st = mid_sliver.appearance.stroke().unwrap();
        let mid_w = mid_st.profile_width_at(mid_st.profile.as_ref().unwrap(), (off_a + off_b) * 0.5, true);
        assert!((mid_w.0 - 0.5).abs() < 1e-3 && (mid_w.1 - 0.5).abs() < 1e-3, "distinct 2^-25 shifted seams blend to ~0.5: {mid_w:?}");

        // Many mandatory steps (4096 per key) keep total expanded blend steps/memory bounded without discarding steps.
        let mut many_pts = Vec::with_capacity(8192);
        for k in 0..4096 {
            let t = k as f64 / 4096.0;
            let w0 = if k % 2 == 0 { 0.25 } else { 1.0 };
            let w1 = if k % 2 == 0 { 1.0 } else { 0.25 };
            many_pts.push((t, w0, w0));
            many_pts.push((t, w1, w1));
        }
        many_pts.push((1.0, 0.25, 0.25));
        let many_prof = WidthProfile { points: many_pts };
        let make_many = |id: u64, start: f64| {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
            let st = ap.stroke_mut().unwrap();
            st.profile = Some(many_prof.clone());
            st.profile_start = start;
            Arc::new(Node::path(NodeId(id), sq2.clone(), ap))
        };
        let many_keys = [make_many(20, 0.0), make_many(21, 0.25)];
        let spec_many = BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() };
        let steps_many = blend_steps(&many_keys, &spec_many);
        assert!(steps_many[0] < 1000 && steps_many[0] >= 10, "4096-step blend throttles step count to bound retained tuples: {steps_many:?}");
        let expanded_many = blend_expand(&many_keys, &spec_many);
        assert_eq!(expanded_many.len(), steps_many[0] + 2);
        let first_step_pts = expanded_many[1].appearance.stroke().unwrap().profile.as_ref().unwrap().points.len();
        assert!(first_step_pts > 8192, "authored steps preserved on kept blend steps: {first_step_pts}");

        // Close knot pair (0.5 - 4e-10, 0.5 + 4e-10) stays zero past the upper knot in ordinary blends.
        let open_l = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false));
        let mut ap_close = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
        ap_close.stroke_mut().unwrap().profile =
            Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (0.5 - 4e-10, 1.0, 1.0), (0.5 + 4e-10, 0.0, 0.0), (1.0, 0.0, 0.0)] });
        let n_close_a = Arc::new(Node::path(NodeId(22), open_l.clone(), ap_close.clone()));
        let n_close_b = Arc::new(Node::path(NodeId(23), open_l, ap_close));
        let close_step = Lerp::new(&n_close_a, &n_close_b, (None, None)).at(0.5);
        let close_prof = close_step.appearance.stroke().unwrap().profile.as_ref().unwrap();
        assert!(close_prof.at(0.75).0.abs() < 1e-9, "close knot pair stays zero past upper knot: {:?}", close_prof.at(0.75));

        // Compound paths with 4096 steps on the compound parent stroke also throttle blend step counts.
        let compound = |id: u64, start: f64| {
            let child = Arc::new(Node::path(NodeId(id + 100), sq2.clone(), Appearance::default()));
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
            let st = ap.stroke_mut().unwrap();
            st.profile = Some(many_prof.clone());
            st.profile_start = start;
            let mut node = Node::new(NodeId(id), NodeKind::Compound { children: vec![child], rule: Default::default() });
            node.appearance = ap.into();
            Arc::new(node)
        };
        let cmp_keys = [compound(24, 0.0), compound(25, 0.25)];
        let cmp_steps = blend_steps(&cmp_keys, &spec_many);
        assert!(cmp_steps[0] < 1000 && cmp_steps[0] >= 10, "compound 4096-step blend throttles step count: {cmp_steps:?}");

        // Identical 2,048-knot open lines with zero offset keep all 1,000 steps (no double-grid charge).
        let open_2048 = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false));
        let pts_2048: Vec<(f64, f64, f64)> = (0..2048).map(|k| (k as f64 / 2047.0, 0.5, 0.5)).collect();
        let mut ap_2048 = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
        ap_2048.stroke_mut().unwrap().profile = Some(WidthProfile { points: pts_2048.clone() });
        let n_2048_a = Arc::new(Node::path(NodeId(26), open_2048.clone(), ap_2048.clone()));
        let n_2048_b = Arc::new(Node::path(NodeId(27), open_2048, ap_2048.clone()));
        assert_eq!(blend_steps(&[n_2048_a, n_2048_b], &spec_many), vec![1000]);

        // Distinct 2,048-knot open grids merge to one 2,049-position prepared table and keep all 1,000 steps.
        let mut pts_shifted = pts_2048.clone();
        let middle = 1024;
        pts_shifted[middle].0 += 1e-6;
        let mut ap_shifted = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
        ap_shifted.stroke_mut().unwrap().profile = Some(WidthProfile { points: pts_shifted });
        let open_2048_shifted = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0)], false));
        let n_2048_shifted_a = Arc::new(Node::path(NodeId(26), open_2048_shifted.clone(), ap_2048.clone()));
        let n_2048_shifted_b = Arc::new(Node::path(NodeId(27), open_2048_shifted, ap_shifted));
        assert_eq!(blend_steps(&[n_2048_shifted_a, n_2048_shifted_b], &spec_many), vec![1000]);

        // 4,096 close pairs spaced 8e-10 apart per key throttle the shifted blend budget just like duplicate steps.
        let mut close_many = Vec::with_capacity(8192);
        for k in 0..4096 {
            let t = (k as f64 + 0.5) / 4096.0;
            close_many.push((t - 4e-10, 1.0, 1.0));
            close_many.push((t + 4e-10, 0.25, 0.25));
        }
        let close_many_prof = WidthProfile { points: close_many };
        let make_close_many = |id: u64, start: f64| {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
            let st = ap.stroke_mut().unwrap();
            st.profile = Some(close_many_prof.clone());
            st.profile_start = start;
            Arc::new(Node::path(NodeId(id), sq2.clone(), ap))
        };
        let cm_steps = blend_steps(&[make_close_many(28, 0.0), make_close_many(29, 1.0 / 8192.0)], &spec_many);
        assert!(cm_steps[0] < 300 && cm_steps[0] >= 10, "4096 close-pair shifted blend throttles tightly: {cm_steps:?}");

        // Mixed-closure blend interpolates `profile_start` along the shorter cyclic arc (0.9 to 0.1 -> 0.0 at midpoint)
        // and treats a key without a profile as start 0.0 (0.9 to uniform -> 0.95 at midpoint).
        let mixed = PathData::new(vec![
            SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(40.0, 0.0), Point::new(40.0, 40.0), Point::new(0.0, 40.0)], true),
            SubPath::polyline(&[Point::new(50.0, 0.0), Point::new(90.0, 0.0)], false),
        ]);
        let make_mixed = |id: u64, profile: Option<WidthProfile>, start: f64| {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
            let st = ap.stroke_mut().unwrap();
            st.profile = profile;
            st.profile_start = start;
            Arc::new(Node::path(NodeId(id), mixed.clone(), ap))
        };
        let wrap_mid =
            Lerp::new(&make_mixed(30, Some(WidthProfile::lens()), 0.9), &make_mixed(31, Some(WidthProfile::lens()), 0.1), (None, None)).at(0.5);
        assert_eq!(wrap_mid.appearance.stroke().unwrap().profile_start_norm(), 0.0, "0.9 -> 0.1 midpoint wraps through 0.0");

        let no_prof_mid = Lerp::new(&make_mixed(32, Some(WidthProfile::lens()), 0.9), &make_mixed(33, None, 0.5), (None, None)).at(0.5);
        let mid_start = no_prof_mid.appearance.stroke().unwrap().profile_start_norm();
        assert!((mid_start - 0.95).abs() < 1e-9, "0.9 -> no-profile (0.0) midpoint is 0.95, got {mid_start}");
    }

    /// A closed path through `points`, filled with `fill`.
    fn polygon(points: &[(f64, f64)], fill: Color) -> Node {
        let points: Vec<Point> = points.iter().map(|&(x, y)| Point::new(x, y)).collect();
        Node::path(NodeId(2), PathData::single(SubPath::polyline(&points, true)), Appearance::basic(Paint::solid(fill), Paint::None, 0.0))
    }

    /// An open line from `p` to `q`, stroked black.
    fn segment(p: (f64, f64), q: (f64, f64)) -> Node {
        let points = [Point::new(p.0, p.1), Point::new(q.0, q.1)];
        Node::path(NodeId(2), PathData::single(SubPath::polyline(&points, false)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))
    }

    fn filled_square(x: f64, y: f64, size: f64) -> Node {
        polygon(&[(x, y), (x + size, y), (x + size, y + size), (x, y + size)], Color::BLACK)
    }

    fn circle(x: f64, y: f64, size: f64, fill: Color) -> Node {
        Node::path(NodeId(3), shapes::ellipse(Rect::new(x, y, x + size, y + size)), Appearance::basic(Paint::solid(fill), Paint::None, 0.0))
    }

    fn group_of(members: Vec<Node>) -> Node {
        Node::group(NodeId(1), members.into_iter().map(Arc::new).collect())
    }

    /// The members of step `n`, or a panic when it is not a group.
    fn step_members(n: &Node) -> &Vec<Arc<Node>> {
        match &n.kind {
            NodeKind::Group { children, clip: false } => children,
            other => panic!("the step is a group, got {other:?}"),
        }
    }

    /// A group blended to a path makes steps whose members morph into the path: before the
    /// midpoint they are not copies of the group's squares, and after it the step is still a group
    /// of two members lying between the keys.
    #[test]
    fn a_group_blended_to_a_path_morphs_each_member() {
        let group = group_of(vec![filled_square(0.0, 0.0, 40.0), filled_square(10.0, 10.0, 20.0)]);
        let target = circle(200.0, 0.0, 40.0, Color::BLACK);
        let lerp = Lerp::new(&group, &target, (None, None));
        let early = lerp.at(0.25);
        let members = step_members(&early);
        assert_eq!(members.len(), 2);
        for m in members {
            let Some(path) = m.path_data() else { panic!("each member is a path") };
            // A square's anchors have no handles; a step toward the circle curves.
            let curved = path.subpaths.iter().flat_map(|s| &s.anchors).any(|a| a.h_out.distance(a.p) > 1e-6);
            assert!(curved, "the member morphs toward the circle instead of staying a square");
        }
        let late = lerp.at(0.75);
        assert_eq!(step_members(&late).len(), 2);
        let (Some(ba), Some(bb), Some(bs)) = (group.geometric_bounds(), target.geometric_bounds(), late.geometric_bounds()) else {
            panic!("the keys and the step have bounds")
        };
        assert!(bs.x0 > ba.x0 && bs.x1 < bb.x1, "the step lies between the keys: {bs:?}");
        // The group has no paint of its own, so the step's group paints nothing over its members.
        assert!(!late.appearance.has_drawn_fill(), "the path's fill stays on the members");
        assert!(step_members(&late).iter().all(|m| m.appearance.has_drawn_fill()));
    }

    /// Groups of unequal size: the members only the larger group has morph into the smaller
    /// group's members in turn, keeping their size, instead of shrinking to a point.
    #[test]
    fn extra_members_morph_into_the_other_groups_members() {
        let three = group_of(vec![filled_square(0.0, 0.0, 20.0), filled_square(30.0, 0.0, 20.0), filled_square(60.0, 0.0, 20.0)]);
        let one = group_of(vec![filled_square(300.0, 0.0, 20.0)]);
        let mid = Lerp::new(&three, &one, (None, None)).at(0.5);
        let members = step_members(&mid);
        assert_eq!(members.len(), 3);
        for m in members {
            let Some(b) = m.geometric_bounds() else { panic!("each member has bounds") };
            assert!(b.width() > 1.0 && b.height() > 1.0, "no member shrinks to a point: {b:?}");
        }
        // The extra members take the shorter key's members in turn, on either side.
        let any = |_| true;
        let turns = vec![(Some(0), Some(0)), (Some(1), Some(1)), (Some(2), Some(0)), (Some(3), Some(1)), (Some(4), Some(0))];
        assert_eq!(member_pairs((5, 2), any, any), turns);
        let swapped: Vec<_> = turns.iter().map(|&(x, y)| (y, x)).collect();
        assert_eq!(member_pairs((2, 5), any, any), swapped);
        assert_eq!(member_pairs((2, 0), any, any), vec![(Some(0), None), (Some(1), None)], "an empty key has no member to pair with");
        // Member 1 of the shorter key is a group, so the extra member whose turn it is has none.
        let not_one = |j| j != 1;
        assert_eq!(member_pairs((4, 2), any, not_one)[3], (Some(3), None));
    }

    /// A nested group pairs only with the first member of the larger group.
    #[test]
    fn shared_members_do_not_repeat_a_groups_members() {
        let many = |x: f64| (0..3).map(|i| filled_square(x + f64::from(i) * 3.0, 0.0, 2.0)).collect::<Vec<_>>();
        let flat = group_of(many(0.0));
        let nested = group_of(vec![group_of(many(500.0))]);
        let shared = member_pairs((3, 1), |_| true, |_| true);
        assert!(step_weight(&flat, &nested, &shared) < SMALL_STEP_WEIGHT);
        assert_eq!(member_pairing(&flat, &nested), Some((false, vec![(Some(0), Some(0)), (Some(1), None), (Some(2), None)])));
    }

    #[test]
    fn recycled_members_keep_the_picked_start() {
        let one = group_of(vec![segment((0.0, 0.0), (40.0, 0.0))]);
        let two = group_of(vec![segment((0.0, 100.0), (40.0, 100.0)), segment((0.0, 200.0), (40.0, 200.0))]);
        let step = Lerp::new(&one, &two, (Some(1), None)).at(0.5);
        let members = step_members(&step);
        assert_eq!(members.len(), 2);
        for member in members {
            let path = member.path_data().unwrap();
            let anchors = &path.subpaths[0].anchors;
            assert!(anchors[0].p.x > anchors.last().unwrap().p.x, "each member starts at the right end");
        }
    }

    /// Live blends and masked symbol instances cannot be shared, while masked paths can.
    #[test]
    fn shared_members_do_not_repeat_live_objects_or_mask_art() {
        let three = group_of(vec![filled_square(0.0, 0.0, 20.0), filled_square(30.0, 0.0, 20.0), filled_square(60.0, 0.0, 20.0)]);
        let blend = blend_of(filled_square(300.0, 0.0, 20.0), filled_square(350.0, 0.0, 20.0), BlendSpacing::Steps(1));
        let one = group_of(vec![blend]);
        assert_eq!(member_pairing(&three, &one), Some((false, vec![(Some(0), Some(0)), (Some(1), None), (Some(2), None)])));

        let mut instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((200.0, 0.0)) });
        let mask = Box::new(crate::OpacityMask::new(group_of(vec![filled_square(200.0, 0.0, 20.0)]), true));
        assert!(is_shareable(&instance));
        instance.extras_mut().mask = Some(mask.clone());
        assert!(!is_shareable(&instance));
        let mut path = filled_square(200.0, 0.0, 20.0);
        path.extras_mut().mask = Some(mask);
        assert!(is_shareable(&path));
    }

    /// The member weight includes the bytes of a text run's font family.
    #[test]
    fn shared_text_style_strings_count_toward_the_weight() {
        let text = |font_family| {
            let style = crate::CharStyle { font_family, ..Default::default() };
            Node::new(NodeId(1), NodeKind::Text(Box::new(crate::TextObject::point(Point::new(0.0, 0.0), "Hi", style))))
        };
        assert!(weight(&text("x".repeat(1000))) >= weight(&text(String::new())) + 1000);
    }

    /// Sharing a text with a many-stop gradient must account for copying its style into every paired run.
    #[test]
    fn shared_text_run_styles_stay_within_the_keys_weight() {
        let solid = crate::CharStyle { fill: Paint::solid(Color::WHITE), ..Default::default() };
        let a = group_of(
            (0..40)
                .map(|i| {
                    let mut text = TextObject::point(Point::new(f64::from(i) * 10.0, 0.0), "A", solid.clone());
                    text.runs = (0..20).map(|_| crate::text::TextRun::new("A", solid.clone())).collect();
                    Node::new(NodeId(1), NodeKind::Text(Box::new(text)))
                })
                .collect(),
        );
        let stops = (0..200u16).map(|i| GradientStop::new(f32::from(i) / 199.0, Color::BLACK)).collect();
        let gradient = Gradient::new(vectorcraft_color::GradientKind::Linear, stops);
        let style = crate::CharStyle { fill: Paint::Gradient(Box::new(GradientPaint::new(gradient))), ..Default::default() };
        let text = TextObject::point(Point::new(500.0, 0.0), "B", style);
        let b = group_of(vec![Node::new(NodeId(2), NodeKind::Text(Box::new(text)))]);
        let limit = shared_weight_limit(&a, &b);
        let lerp = Lerp::new(&a, &b, (None, None));
        for t in [0.25, 0.75] {
            let w = weight(&lerp.at(t));
            assert!(w <= limit, "a step at {t} weighs {w}, more than {limit}");
        }
    }

    /// A shared path whose geometry would repeat in more than a few times the keys' weight is not
    /// shared: steps between many small paths and one path of many contours stay within
    /// [`MAX_SHARED_WEIGHT`] times the two keys, whether the path stands in for a group or is the
    /// member of a smaller group.
    #[test]
    fn shared_geometry_stays_within_the_keys_weight() {
        let lines = group_of((0..60).map(|i| segment((f64::from(i), 0.0), (f64::from(i), 10.0))).collect());
        let contours = (0..60).map(|i| Arc::new(filled_square(200.0 + f64::from(i) * 3.0, 0.0, 2.0))).collect();
        let compound = Node::new(NodeId(5), NodeKind::Compound { children: contours, rule: FillRule::NonZero });
        for other in [compound.clone(), group_of(vec![compound])] {
            let limit = MAX_SHARED_WEIGHT * (weight(&lines) + weight(&other));
            let lerp = Lerp::new(&lines, &other, (None, None));
            for t in [0.25, 0.75] {
                let w = weight(&lerp.at(t));
                assert!(w <= limit, "a step at {t} weighs {w}, more than {limit}");
            }
        }
        // A small shared path is still shared, and so is one of many anchors among a few members.
        assert!(member_pairing(&lines, &segment((0.0, 50.0), (60.0, 50.0))).is_some());
        let squares = group_of((0..10).map(|i| filled_square(f64::from(i) * 30.0, 0.0, 20.0)).collect());
        let rim: Vec<(f64, f64)> = (0..200).map(|i| (f64::from(i) * PI / 100.0).sin_cos()).map(|(y, x)| (500.0 + 50.0 * x, 50.0 * y)).collect();
        let step = Lerp::new(&squares, &polygon(&rim, Color::BLACK), (None, None)).at(0.75);
        assert_eq!(step_members(&step).len(), 10, "every square morphs into the detailed path");
    }

    #[test]
    fn nested_group_fan_out_limits_shared_geometry() {
        let rim: Vec<(f64, f64)> = (0..1000).map(|i| (f64::from(i) * PI / 500.0).sin_cos()).map(|(y, x)| (500.0 + 50.0 * x, 50.0 * y)).collect();
        let path = polygon(&rim, Color::BLACK);
        let branch = |y| group_of((0..10).map(|j| filled_square(f64::from(j) * 3.0, y, 2.0)).collect());
        let nested = group_of(vec![group_of(vec![branch(0.0), branch(3.0)])]);
        assert!(member_pairing(&nested, &path).is_none(), "the path would be repeated across too many nested members");
    }

    /// Expansion reserves the objects made by each shared member pair, including compound contours.
    #[test]
    fn shared_member_pairs_fit_the_expansion_budget() {
        let compound = |x, ys: &[&[f64]]| compound_lines(x, x + 10.0, ys, Appearance::default());
        let two = group_of(vec![compound(0.0, &[&[0.0], &[10.0]]), compound(20.0, &[&[0.0], &[10.0]])]);
        let four = compound(100.0, &[&[0.0], &[10.0], &[20.0], &[30.0]]);
        let three = group_of(vec![filled_square(0.0, 0.0, 10.0), filled_square(20.0, 0.0, 10.0), filled_square(40.0, 0.0, 10.0)]);
        let one = group_of(vec![filled_square(100.0, 0.0, 10.0)]);
        for (a, b) in [(two, four), (three, one)] {
            let blend = blend_of(a, b, BlendSpacing::Steps(1));
            let cost = crate::live::expanded_group(&blend, None).count_with_masks();
            let (_, used) = crate::live::expanded_group_bounded(&blend, Default::default(), cost).unwrap();
            assert_eq!(used, cost);
            assert!(crate::live::expanded_group_bounded(&blend, Default::default(), cost - 1).is_none());
            // The external reservation hook counts the expanded children, excluding the root group.
            let reserved = std::cell::Cell::new(0);
            let reserve = |nodes| {
                reserved.set(reserved.get() + nodes);
                true
            };
            let hooks = crate::live::Hooks { reserve: Some(&reserve), ..Default::default() };
            let expanded = crate::live::expanded_group_hooks(&blend, hooks);
            assert_eq!(reserved.get() + 1, expanded.count_with_masks());
        }
    }

    /// A dense mesh cannot be repeated among many member pairs beyond the shared weight limit.
    #[test]
    fn shared_mesh_points_stay_within_the_keys_weight() {
        let a = group_of((0..60).map(|i| filled_square(f64::from(i) * 3.0, 0.0, 2.0)).collect());
        let mesh = crate::GradientMesh::from_surface(30, 30, &|u, v| Point::new(200.0 + u * 100.0, v * 100.0), &|_, _| Color::BLACK);
        let points = mesh.points.len();
        let b = group_of(vec![Node::new(NodeId(2), NodeKind::Mesh(mesh))]);
        assert!(weight(&b) >= points, "the key weight includes the mesh points");
        let lerp = Lerp::new(&a, &b, (None, None));
        let limit = MAX_SHARED_WEIGHT * (weight(&a) + weight(&b));
        assert!(weight(&lerp.at(0.75)) <= limit);
    }

    /// A many-stop gradient cannot be repeated among member pairs beyond the shared weight limit.
    #[test]
    fn shared_gradient_stops_stay_within_the_keys_weight() {
        let a = group_of((0..60).map(|i| filled_square(f64::from(i) * 3.0, 0.0, 2.0)).collect());
        let stops = (0..1000u16).map(|i| GradientStop::new(f32::from(i) / 999.0, Color::BLACK)).collect::<Vec<_>>();
        let count = stops.len();
        let gradient = Gradient::new(vectorcraft_color::GradientKind::Linear, stops);
        let mut path = filled_square(200.0, 0.0, 20.0);
        path.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
        assert!(weight(&path) >= count, "the key weight includes the gradient stops");
        for b in [path.clone(), group_of(vec![path])] {
            let limit = MAX_SHARED_WEIGHT * (weight(&a) + weight(&b));
            let lerp = Lerp::new(&a, &b, (None, None));
            assert!(weight(&lerp.at(0.75)) <= limit);
        }
    }

    /// A symbol override's gradient cannot be repeated among member pairs beyond the shared weight limit.
    #[test]
    fn shared_symbol_override_stops_stay_within_the_keys_weight() {
        let a = group_of((0..60).map(|i| filled_square(f64::from(i) * 3.0, 0.0, 2.0)).collect());
        let stops = (0..1000u16).map(|i| GradientStop::new(f32::from(i) / 999.0, Color::BLACK)).collect();
        let gradient = Gradient::new(vectorcraft_color::GradientKind::Linear, stops);
        let mut instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((200.0, 0.0)) });
        instance
            .extras_mut()
            .symbol_overrides
            .push(crate::SymbolOverride { fill: Some(Paint::Gradient(Box::new(GradientPaint::new(gradient)))), ..Default::default() });
        assert!(weight(&instance) >= 1000, "the key weight includes the override gradient stops");
        let b = group_of(vec![instance]);
        let limit = MAX_SHARED_WEIGHT * (weight(&a) + weight(&b));
        let lerp = Lerp::new(&a, &b, (None, None));
        assert!(weight(&lerp.at(0.75)) <= limit);
    }

    /// An open path of `n` anchors, stroked black.
    fn zigzag(x: f64, n: usize) -> Node {
        let points: Vec<Point> = (0..n).map(|i| Point::new(x + i as f64, (i % 2) as f64)).collect();
        Node::path(NodeId(2), PathData::single(SubPath::polyline(&points, false)), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0))
    }

    /// An open path shared among closed ones runs out and back in every pair, which counts toward
    /// the size of a step.
    #[test]
    fn folded_contours_count_toward_the_shared_weight() {
        let squares = group_of((0..60).map(|i| filled_square(f64::from(i) * 3.0, 0.0, 2.0)).collect());
        let open = zigzag(300.0, 150);
        let pairs: MemberPairs = (0..60).map(|i| (Some(i), Some(0))).collect();
        assert!(step_weight(&squares, &open, &pairs) <= shared_weight_limit(&squares, &open), "only the folded anchors pass the limit");
        assert!(member_pairing(&squares, &open).is_none());
        for t in [0.25, 0.75] {
            let w = weight(&Lerp::new(&squares, &open, (None, None)).at(t));
            assert!(w <= shared_weight_limit(&squares, &open), "a step at {t} weighs {w}");
        }
        // A closed path of as many anchors does not fold, so it is still shared.
        let mut closed = open.clone();
        if let NodeKind::Path { path, .. } = &mut closed.kind {
            path.subpaths[0].closed = true;
        }
        assert!(member_pairing(&squares, &closed).is_some());
        // Open members fold against a closed path at any depth.
        let nested = group_of(vec![group_of((0..60).map(|i| zigzag(f64::from(i), 2)).collect()), zigzag(0.0, 3)]);
        let mut growth = PairGrowth::default();
        growth.add(&nested, &filled_square(0.0, 0.0, 2.0));
        assert_eq!((growth.anchors, growth.work), (0, 60 * 2 * 2), "two anchors run out and back as two segments, three as four");
        growth = PairGrowth::default();
        growth.add(&nested, &open);
        assert_eq!((growth.anchors, growth.work, growth.largest), (0, 60 * 148 + 2 * 147, 2 * 147), "open contours do not fold against each other");
    }

    /// Sharing a path that has many more anchors than each of several detailed members is left out
    /// when it would take too many segment comparisons to give them as many.
    #[test]
    fn shared_paths_limit_the_work_of_matching_anchor_counts() {
        let two = |n| group_of(vec![zigzag(0.0, n), zigzag(0.0, n)]);
        let target = zigzag(0.0, 20_001);
        let pairs = vec![(Some(0), Some(0)), (Some(1), Some(0))];
        assert!(step_weight(&two(10_001), &target, &pairs) <= shared_weight_limit(&two(10_001), &target), "the step itself is small enough");
        assert!(member_pairing(&two(10_001), &target).is_none());
        assert_eq!(member_pairing(&two(10_001), &group_of(vec![target.clone()])), Some((false, vec![(Some(0), Some(0)), (Some(1), None)])));
        // The frames of area type blend as paths too, while other type has no frame to match.
        let area = |n| {
            let mut text = TextObject::point(Point::new(0.0, 0.0), "A", crate::CharStyle::default());
            text.kind = crate::TextKind::Area { frame: zigzag(0.0, n).path_data().unwrap().clone() };
            Node::new(NodeId(2), NodeKind::Text(Box::new(text)))
        };
        let label = Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 0.0), "A", crate::CharStyle::default()))));
        for (y, want) in [(area(5), 4 * 15), (label, 0)] {
            let mut growth = PairGrowth::default();
            growth.add(&area(20), &y);
            assert_eq!((growth.anchors, growth.work), (0, want));
        }
        // A single point key pairs only its first contour.
        let click = |n| SubPath::polyline(&vec![Point::new(0.0, 0.0); n], false);
        let point = Node::path(NodeId(3), PathData::new(vec![click(1), click(500)]), Appearance::default());
        let pair = compound_lines(0.0, 10.0, &[&[0.0, 10.0]], Appearance::default());
        for (x, y) in [(&point, &pair), (&pair, &point)] {
            let mut growth = PairGrowth::default();
            growth.add(x, y);
            assert_eq!((growth.anchors, growth.work), (0, 0));
        }
        // One pair costs what a blend of the two paths alone does, and equal counts cost nothing.
        assert!(member_pairing(&group_of(vec![zigzag(0.0, 10_001)]), &target).is_some());
        assert!(member_pairing(&two(20_001), &target).is_some());
    }

    /// No step draws the original shapes a Shaper group keeps or the source image of an Image Trace
    /// object, and the other members keep their picked starts. Hidden members still make steps.
    #[test]
    fn kept_sources_take_no_part_in_the_steps() {
        let sources = group_of(vec![filled_square(0.0, 0.0, 50.0), filled_square(25.0, 25.0, 50.0)]);
        let mut shaper = group_of(vec![sources, segment((0.0, 0.0), (40.0, 0.0))]);
        shaper.extras_mut().shaper = Some(Box::default());
        let line = segment((0.0, 100.0), (40.0, 100.0));
        // The line is the last member, and its right end the last anchor.
        let last = start_anchor_count(&shaper) - 1;
        for target in [line.clone(), group_of(vec![line.clone()])] {
            for (lerp, turned) in [(Lerp::new(&shaper, &target, (Some(last), None)), true), (Lerp::new(&target, &shaper, (None, None)), false)] {
                for t in [0.25, 0.75] {
                    let step = lerp.at(t);
                    let [member] = step_members(&step).as_slice() else { panic!("the step at {t} holds only the line: {step:?}") };
                    let anchors = &member.path_data().unwrap().subpaths[0].anchors;
                    assert_eq!(anchors.len(), 2);
                    assert_eq!(anchors[0].p.x > anchors[1].p.x, turned, "the picked end starts the step");
                }
            }
        }
        // Steps draw what they make from a hidden member, whichever key it is in.
        let mut hidden = filled_square(0.0, 0.0, 10.0);
        hidden.visible = false;
        let other = group_of(vec![hidden.clone(), segment((0.0, 0.0), (40.0, 0.0))]);
        for target in [&line, &hidden] {
            let step = Lerp::new(&other, target, (None, None)).at(0.25);
            assert_eq!(step_members(&step).iter().map(|m| m.visible).collect::<Vec<_>>(), [true, true]);
        }
        // Printing and exports draw the traced shapes whatever the view of an Image Trace group is,
        // so they pair in every view, without the hidden source image.
        let source = crate::ImageObject {
            key: "source".into(),
            width: 2,
            height: 2,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut source = Node::new(NodeId(4), NodeKind::Image(Box::new(source)));
        source.visible = false;
        let mut trace = group_of(vec![source, line.clone()]);
        for view in crate::TraceView::ALL {
            trace.extras_mut().trace = Some(Box::new(serde_json::json!({ "view": view.id() })));
            assert_eq!(paired_members(&trace), [1], "{view:?}");
        }
        // A group that holds only its source has no member to pair with the line.
        let mut bare = group_of(vec![hidden]);
        bare.extras_mut().shaper = Some(Box::default());
        assert!(member_pairing(&bare, &line).is_none());
        assert_eq!(fan_out(&group_of(vec![bare, shaper])), 2);
    }

    /// The extra members of the longer group can make steps whose strokes reach past both keys':
    /// a wide stroke with a thin width profile gains width before it loses weight.
    #[test]
    fn reach_covers_the_strokes_of_shared_members_that_are_not_points() {
        let line = |y: f64, width, factor| {
            let mut n = segment((0.0, y), (100.0, y));
            n.appearance = Appearance { items: vec![round_stroke(Paint::solid(Color::BLACK), width, factor)], ..Appearance::default() }.into();
            n
        };
        let wide = line(0.0, 64.0, Some(0.125));
        let two = Arc::new(group_of(vec![line(0.0, 8.0, None), wide.clone()]));
        let one = Arc::new(group_of(vec![line(0.0, 8.0, None)]));
        assert!(widest_step_outset(&wide, &line(0.0, 8.0, None)) > 10.0, "the steps reach past both keys' 4 pt");
        for (a, b) in [(&two, &one), (&one, &two)] {
            let reach = point_pair_reach(a, b, None).expect("the steps outgrow the keys");
            assert_steps_within(a, b, reach);
            let blend = blend_of((**a).clone(), (**b).clone(), BlendSpacing::Steps(1));
            let bounds = blend.visual_bounds().unwrap();
            assert!(bounds.y0 <= -10.0 && bounds.y1 >= 10.0, "{bounds:?}");
        }
        // An arrowhead grows toward the other key's scale, though neither key draws one so large.
        let arrow = |arrow, scale| {
            let mut n = line(0.0, 4.0, None);
            let mut s = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
            (s.start_arrow, s.arrow_scale) = (arrow, scale);
            n.appearance = Appearance { items: vec![AppearanceItem::Stroke(s)], ..Appearance::default() }.into();
            Arc::new(n)
        };
        let (small, none) = (arrow(Some(Arrowhead::Triangle), (100.0, 1000.0)), arrow(None, (1000.0, 1000.0)));
        assert_steps_within(&small, &none, point_pair_reach(&small, &none, None).expect("the arrowhead outgrows its key"));
        // A group's own stroke paints around members that have none, at any depth of the group.
        let outlined = |members: Vec<Node>, stroke| {
            let mut g = group_of(members);
            g.appearance = Appearance { items: vec![stroke], ..Appearance::default() }.into();
            g
        };
        let small = || filled_square(50.0, 10.0, 100.0);
        let two = outlined(vec![small(), filled_square(0.0, 0.0, 200.0)], round_stroke(Paint::solid(Color::BLACK), 8.0, None));
        let one = outlined(vec![small()], round_stroke(Paint::solid(Color::BLACK), 64.0, Some(0.125)));
        for (a, b) in [(two.clone(), one.clone()), (one.clone(), two.clone()), (group_of(vec![two]), group_of(vec![one]))] {
            let (a, b) = (Arc::new(a), Arc::new(b));
            let reach = point_pair_reach(&a, &b, None).expect("the group's stroke outgrows the keys");
            assert_steps_within(&a, &b, reach);
            assert!(point_pair_pad(&a, &b, None) > 8.0);
        }
        // A group's stroke does not paint its hidden members and guides, but does paint the steps
        // made of them.
        let mut hidden = filled_square(0.0, 1000.0, 10.0);
        hidden.visible = false;
        let mut guide = filled_square(0.0, 1000.0, 10.0);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let lone = Arc::new(filled_square(0.0, 0.0, 10.0));
        for undrawn in [hidden, guide] {
            let framed = outlined(vec![filled_square(0.0, 0.0, 10.0), undrawn], round_stroke(Paint::solid(Color::BLACK), 200.0, None));
            let framed = Arc::new(framed);
            for (a, b) in [(&framed, &lone), (&lone, &framed)] {
                assert_steps_within(a, b, point_pair_reach(a, b, None).expect("the steps are stroked"));
            }
        }
        // Strokes that only change weight stay inside the keys' own reach.
        let plain = |w| Arc::new(group_of(vec![line(0.0, w, None)]));
        assert_eq!(point_pair_reach(&plain(8.0), &plain(64.0), None), None);
        assert_eq!(point_pair_pad(&plain(8.0), &plain(64.0), None), 0.0);
        // Clipped content counts only inside its clips.
        let clipped = |n: &Node| {
            let clip = Arc::new(filled_square(0.0, 0.0, 2.0));
            Arc::new(Node::new(NodeId(1), NodeKind::Group { children: vec![clip, Arc::new(n.clone())], clip: true }))
        };
        assert_eq!(point_pair_reach(&clipped(&wide), &clipped(&line(0.0, 8.0, None)), None), Some(Rect::new(0.0, 0.0, 2.0, 2.0)));
    }

    /// Early steps from a group with a long width profile on its own stroke hold a copy of that
    /// profile, though the stroke does not paint there, so the profile limits how many are made.
    #[test]
    fn hidden_group_strokes_charge_for_their_width_profiles() {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
        stroke.profile = Some(WidthProfile { points: (0..8192).map(|i| (f64::from(i) / 8191.0, 1.0, 1.0)).collect() });
        let mut group = group_of(vec![filled_square(0.0, 0.0, 10.0)]);
        group.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() }.into();
        let target = filled_square(100.0, 0.0, 10.0);
        let profile = |n: &Node| n.appearance.stroke().and_then(|s| s.profile.as_ref()).map_or(0, |p| p.points.len());
        let step = Lerp::new(&group, &target, (None, None)).at(0.25);
        assert_eq!(profile(&step), 8192, "an early step keeps the group's row");
        // The weight that decides whether members are shared counts that row too.
        let (_, pairs) = member_pairing(&group, &target).expect("the member pairs");
        assert!(weight(&step) <= step_weight(&group, &target, &pairs));
        let each = 1 + profile_tuple_weight(8192);
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() };
        for keys in [[group.clone(), target.clone()], [target, group]] {
            assert_eq!(blend_steps(&keys.map(Arc::new), &spec), vec![MAX_BLEND_STEPS / each]);
        }
    }

    /// An empty group has no member to pair with a path, so the steps stay copies of the keys.
    #[test]
    fn an_empty_group_blended_to_a_path_copies_the_keys() {
        let empty = group_of(Vec::new());
        let target = filled_square(100.0, 0.0, 20.0);
        assert!(member_pairing(&empty, &target).is_none());
        assert!(matches!(Lerp::new(&empty, &target, (None, None)).at(0.75).kind, NodeKind::Path { .. }));
    }

    /// Crossing open segments blended to one line: steps on both sides of the midpoint are groups
    /// whose members come closer to the line as the steps go.
    #[test]
    fn crossing_segments_converge_on_a_line() {
        let cross = group_of(vec![segment((0.0, 0.0), (40.0, 40.0)), segment((0.0, 40.0), (40.0, 0.0))]);
        let line = segment((0.0, 100.0), (40.0, 100.0));
        let lerp = Lerp::new(&cross, &line, (None, None));
        let spread = |t: f64| {
            let step = lerp.at(t);
            let ys: Vec<f64> = step_members(&step)
                .iter()
                .filter_map(|m| m.path_data())
                .flat_map(|p| p.subpaths.iter().flat_map(|s| s.anchors.iter().map(|a| a.p.y)))
                .collect();
            assert_eq!(ys.len(), 4, "two segments of two anchors at {t}");
            ys.iter().map(|y| (y - 100.0).abs()).fold(0.0, f64::max)
        };
        let (early, late) = (spread(0.25), spread(0.75));
        assert!(late < early, "the members approach the line: {early} then {late}");
    }

    /// Mixed structures pair member by member at any depth: a group of one, a nested group and a
    /// compound path against a group.
    #[test]
    fn groups_pair_with_paths_at_any_depth() {
        let target = circle(200.0, 0.0, 40.0, Color::BLACK);
        let one = Lerp::new(&group_of(vec![filled_square(0.0, 0.0, 40.0)]), &target, (None, None)).at(0.75);
        assert_eq!(step_members(&one).len(), 1);
        assert!(matches!(step_members(&one)[0].kind, NodeKind::Path { .. }));
        let nested = group_of(vec![group_of(vec![filled_square(0.0, 0.0, 40.0), filled_square(5.0, 5.0, 10.0)])]);
        let deep = Lerp::new(&nested, &target, (None, None)).at(0.75);
        assert_eq!(step_members(&step_members(&deep)[0]).len(), 2, "the inner group's members morph too");
        let compound = Node::new(
            NodeId(4),
            NodeKind::Compound {
                children: vec![Arc::new(filled_square(0.0, 0.0, 40.0)), Arc::new(filled_square(10.0, 10.0, 20.0))],
                rule: FillRule::EvenOdd,
            },
        );
        let group = group_of(vec![filled_square(200.0, 0.0, 40.0), filled_square(260.0, 0.0, 40.0)]);
        let step = Lerp::new(&compound, &group, (None, None)).at(0.25);
        let members = step_members(&step);
        assert_eq!(members.len(), 2);
        let contours = |m: &Arc<Node>| node_path(m).map(|(p, ..)| p.subpaths.len());
        assert!(members.iter().all(|m| contours(m) == Some(2)), "each member keeps both of the compound path's contours");
    }

    /// Each step has the Isolate Blending, Knockout Group and Knockout Shape settings of its nearer
    /// key, the second one halfway, whatever kind of object the keys are.
    #[test]
    fn steps_have_the_isolation_and_knockout_of_their_nearer_key() {
        let compound = |x: f64| {
            let children = vec![Arc::new(filled_square(x, 0.0, 40.0)), Arc::new(filled_square(x + 10.0, 10.0, 20.0))];
            Node::new(NodeId(1), NodeKind::Compound { children, rule: FillRule::EvenOdd })
        };
        let group = |x: f64| group_of(vec![filled_square(x, 0.0, 40.0), filled_square(x + 60.0, 0.0, 40.0)]);
        let settings = |n: &Node| (n.isolate, n.knockout, n.knockout_shape);
        let (on, off) = ((true, Knockout::On, true), (false, Knockout::Off, false));
        let spec = BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() };
        for (what, a, b) in [
            ("paths", filled_square(0.0, 0.0, 40.0), filled_square(200.0, 0.0, 20.0)),
            ("live rectangles", rounded(0.0, 100.0, 100.0, 10.0), rounded(300.0, 200.0, 60.0, 30.0)),
            ("compound paths", compound(0.0), compound(200.0)),
            ("groups", group(0.0), group(300.0)),
        ] {
            for (first, last) in [(on, off), (off, on)] {
                let (mut a, mut b) = (a.clone(), b.clone());
                (a.isolate, a.knockout, a.knockout_shape) = first;
                (b.isolate, b.knockout, b.knockout_shape) = last;
                let drawn = blend_expand(&[Arc::new(a.clone()), Arc::new(b)], &spec);
                let kind = std::mem::discriminant(&a.kind);
                assert_eq!(drawn.iter().map(|n| std::mem::discriminant(&n.kind)).collect::<Vec<_>>(), [kind; 5], "{what}");
                assert_eq!(drawn.iter().filter(|n| n.live_shape().is_some()).count(), if a.live_shape().is_some() { 5 } else { 0 }, "{what}");
                assert_eq!(drawn.iter().map(settings).collect::<Vec<_>>(), [first, first, last, last, last], "{what}");
            }
        }
    }

    /// Where the colors of a step are nearer to the other key than its shape is, a path has the
    /// settings of the key its fill's blend mode comes from, and type and groups have those of the
    /// key nearer in shape.
    #[test]
    fn the_isolation_of_a_path_step_with_shifted_colors_follows_its_fill() {
        let text = |x: f64| {
            let hi = crate::TextObject::point(Point::new(x, 50.0), "Hi", crate::CharStyle::default());
            let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(hi)));
            n.appearance = filled_square(0.0, 0.0, 10.0).appearance;
            n
        };
        let group = |x: f64| group_of(vec![filled_square(x, 0.0, 40.0)]);
        // The settings of the keys, by whether the step has those of the first.
        let settings = |first: bool| (first, if first { Knockout::On } else { Knockout::Off }, first);
        for (what, mut a, mut b, by_color) in [
            ("paths", filled_square(0.0, 0.0, 40.0), filled_square(200.0, 0.0, 20.0), true),
            ("type", text(0.0), text(200.0), false),
            ("groups", group(0.0), group(200.0), false),
        ] {
            (a.isolate, a.knockout, a.knockout_shape) = settings(true);
            if let Some(fill) = a.appearance.fill_mut() {
                fill.blend = vectorcraft_color::BlendMode::Multiply;
            }
            (b.isolate, b.knockout, b.knockout_shape) = settings(false);
            let blend = Lerp::new(&a, &b, (None, None));
            for (t, tc) in [(0.6, 0.4), (0.4, 0.6)] {
                let step = blend.at_eased(t, tc);
                let first = if by_color { tc < 0.5 } else { t < 0.5 };
                assert_eq!((step.isolate, step.knockout, step.knockout_shape), settings(first), "{what} at {t}, colors at {tc}");
                if by_color {
                    let multiplies = step.appearance.fill().map(|f| f.blend == vectorcraft_color::BlendMode::Multiply);
                    assert_eq!(multiplies, Some(first), "the fill of {what} at {t}, colors at {tc}");
                }
            }
        }
    }

    /// Next to a path that gives the steps no paint (its fills and strokes are hidden or unpainted,
    /// or it is a back key with a stroke that the front key lacks), and next to a point with no
    /// paint, or with only a fill or stroke that the path lacks, every step has the settings of the
    /// other key. When both keys paint the steps, each has those of its nearer key.
    #[test]
    fn steps_painted_by_one_key_have_its_isolation() {
        use vectorcraft_color::BlendMode;

        let filled = |x: f64| {
            let mut n = filled_square(x, 0.0, 40.0);
            n.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
            n
        };
        let painted = |mut n: Node, fill: Paint, stroke: Paint| {
            n.appearance = Appearance::basic(fill, stroke, 2.0).into();
            n
        };
        let black = || Paint::solid(Color::BLACK);
        let point = |x: f64| {
            let anchor = Anchor::corner(Point::new(x, 20.0));
            Node::path(NodeId(1), PathData::single(SubPath::new(vec![anchor], false)), Appearance::default())
        };
        let mut hidden = filled(0.0);
        if let Some(fill) = hidden.appearance.fill_mut() {
            fill.visible = false;
        }
        // Without its fill row, its rows do not match those of the filled path.
        let mut only_stroke = painted(filled_square(0.0, 0.0, 40.0), Paint::None, black());
        only_stroke.appearance.items.remove(0);
        // Only the top stroke pairs with the filled path, so the steps next to this key draw the lower one.
        let mut two_strokes = only_stroke.clone();
        two_strokes.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(black(), 6.0)));
        // The keys, then whether the first one paints the steps, if only one does.
        for (what, a, b, first) in [
            ("only a stroke, then fill", only_stroke, filled(200.0), Some(false)),
            ("two strokes, then fill", two_strokes, filled(200.0), None),
            ("hidden fill, then fill", hidden, filled(200.0), Some(false)),
            ("stroke, then fill", painted(filled_square(0.0, 0.0, 40.0), Paint::None, black()), filled(200.0), Some(false)),
            ("fill, then no paint", filled(0.0), painted(filled_square(200.0, 0.0, 40.0), Paint::None, Paint::None), Some(true)),
            ("fill, then stroke", filled(0.0), painted(filled_square(200.0, 0.0, 40.0), Paint::None, black()), None),
            ("unpainted point, then fill", point(0.0), filled(200.0), Some(false)),
            ("fill, then unpainted point", filled(0.0), point(200.0), Some(true)),
            ("filled point, then fill", painted(point(0.0), black(), Paint::None), filled(200.0), None),
            (
                "filled point, then stroke",
                painted(point(0.0), black(), Paint::None),
                painted(filled_square(200.0, 0.0, 40.0), Paint::None, black()),
                Some(false),
            ),
            ("fill, then stroked point", filled(0.0), painted(point(200.0), Paint::None, black()), Some(true)),
            (
                "live rectangles, fill, then no paint",
                painted(rounded(0.0, 100.0, 100.0, 10.0), black(), Paint::None),
                painted(rounded(300.0, 200.0, 60.0, 30.0), Paint::None, Paint::None),
                Some(true),
            ),
        ] {
            for isolates in [true, false] {
                let (mut a, mut b) = (a.clone(), b.clone());
                (a.isolate, b.isolate) = (isolates, !isolates);
                let blend = Lerp::new(&a, &b, (None, None));
                for t in [0.25, 0.75] {
                    let from_first = first.unwrap_or(t < 0.5);
                    assert_eq!(blend.at(t).isolate, from_first == isolates, "{what} at {t}, the first key isolating: {isolates}");
                }
            }
        }
    }

    /// From a path with only a stroke to one with only a fill, steps drawn as rings have the blend
    /// mode and the settings of the key nearer in color, though only the filled path paints the
    /// steps without rings.
    #[test]
    fn ring_steps_have_the_isolation_of_the_key_their_blend_mode_comes_from() {
        use vectorcraft_color::BlendMode;

        let black = || Paint::solid(Color::BLACK);
        let mut stroked = smooth_key((0.0, 0.0), (40.0, 40.0), Paint::None, black(), 4.0);
        let mut filled = smooth_key((200.0, 0.0), (40.0, 40.0), black(), Paint::None, 1.0);
        filled.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        for isolates in [true, false] {
            (stroked.isolate, filled.isolate) = (isolates, !isolates);
            let blend = Lerp::new(&stroked, &filled, (None, None)).with_rings(true);
            for (t, mode, isolate) in [(0.25, BlendMode::Normal, isolates), (0.75, BlendMode::Multiply, !isolates)] {
                let step = blend.at(t);
                let ring = step.appearance.stroke().map(|s| (s.align, s.blend));
                assert_eq!(ring, Some((StrokeAlign::Inside, mode)), "the ring at {t}");
                assert_eq!(step.isolate, isolate, "at {t}, the stroked path isolating: {isolates}");
            }
            let plain = Lerp::new(&stroked, &filled, (None, None)).at(0.25);
            assert_eq!(plain.isolate, !isolates, "without rings, the stroked path isolating: {isolates}");
        }
    }

    /// A path blended to a group is a member of the steps' groups, so the member next to the path
    /// has the path's settings and the group around it has none of them.
    #[test]
    fn a_member_of_a_step_has_the_isolation_of_the_path_it_is_made_from() {
        let mut path = filled_square(0.0, 0.0, 40.0);
        (path.isolate, path.knockout_shape) = (true, true);
        let mut group = group_of(vec![filled_square(200.0, 0.0, 40.0), filled_square(260.0, 0.0, 40.0)]);
        group.isolate = true;
        let blend = Lerp::new(&path, &group, (None, None));
        let settings = |n: &Node| (n.isolate, n.knockout_shape);
        for (t, own, members) in [(0.25, (false, false), (true, true)), (0.75, (true, false), (false, false))] {
            let step = blend.at(t);
            assert_eq!(settings(&step), own, "the group at {t}");
            assert_eq!(step_members(&step).iter().map(|m| settings(m)).collect::<Vec<_>>(), [members; 2], "its members at {t}");
        }
    }

    /// Smooth Color between a group and a path counts the color change between the group's
    /// members and the path, as it does between the two paths.
    #[test]
    fn smooth_color_measures_a_groups_members_against_a_path() {
        let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
        let plain = blend_step_count(&circle(0.0, 0.0, 20.0, red), &circle(200.0, 0.0, 20.0, blue), BlendSpacing::SmoothColor, 200.0);
        let grouped =
            blend_step_count(&group_of(vec![circle(0.0, 0.0, 20.0, red)]), &circle(200.0, 0.0, 20.0, blue), BlendSpacing::SmoothColor, 200.0);
        assert_eq!(grouped, plain);
        assert!(plain > 100, "red to blue asks for many steps, got {plain}");
    }

    #[test]
    fn smooth_color_includes_recycled_member_pairs() {
        let (red, blue) = (Color::rgb8(255, 0, 0), Color::rgb8(0, 0, 255));
        let shared = circle(200.0, 0.0, 40.0, red);
        let extra = circle(30.0, 0.0, 40.0, blue);
        let plain = blend_step_count(&extra, &shared, BlendSpacing::SmoothColor, 200.0);
        let two = group_of(vec![circle(0.0, 0.0, 40.0, red), extra]);
        let one = group_of(vec![shared]);
        assert_eq!(blend_step_count(&two, &one, BlendSpacing::SmoothColor, 200.0), plain);
        assert!(plain > 100);
    }

    /// The steps of a group blended to a path are counted object by object as they expand.
    #[test]
    fn mixed_blend_steps_cost_what_they_expand_to() {
        let group = group_of(vec![filled_square(0.0, 0.0, 20.0), filled_square(30.0, 0.0, 20.0)]);
        let blend = blend_of(group, circle(200.0, 0.0, 20.0, Color::BLACK), BlendSpacing::Steps(3));
        let expected = crate::live::expanded_group(&blend, None);
        let steps: Vec<&Arc<Node>> = expected.children().into_iter().flatten().filter(|c| c.id == NodeId(0)).collect();
        assert_eq!(steps.len(), 3);
        assert!(steps.iter().all(|s| step_members(s).len() == 2), "every step is a group of two members");
        let cost = expected.count_with_masks();
        let Some((actual, used)) = crate::live::expanded_group_bounded(&blend, Default::default(), cost) else { panic!("the budget fits") };
        assert_eq!(actual, expected);
        assert_eq!(used, cost);
    }
}
