//! The curves usvg makes of the arcs in a shape. It makes more of them the larger the radii are:
//! about 15 for a radius of a million, and millions for the largest radii an SVG can give. A few
//! bytes of path data can hold such an arc, so the curves are counted here from the radii.

use std::f64::consts::PI;

use kurbo::{Arc, Point, SvgArc, Vec2};
use svgtypes::{LengthUnit, PathSegment};

use super::searches::Held;
use super::{ELEMENT_BYTES, Measure, SHARES, Size, XNode, attribute, rule_matches, svg_name};

/// The most curves of an arc that count with its element.
const COUNTED: u64 = 64;

/// What a curve counts as made: usvg keeps 25 bytes for each in the path, and up to 64 while it
/// reads the path data.
const CURVE: u64 = SHARES * 64 / ELEMENT_BYTES;

/// How far off a sum or product may be, for each unit of its size: a few times what one rounding
/// takes.
const ROUNDED: f64 = 1e-15;

/// What usvg makes of the arcs in a shape with more than [`COUNTED`] curves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Curves {
    /// What their curves count as, in [`SHARES`] of an element made, and read.
    pub(super) size: Size,
    /// At most how many vertices the shape has, when it has such an arc.
    pub(super) vertices: Option<u64>,
}

impl Curves {
    /// Of shape `n`, its relative lengths of `base`.
    pub(super) fn of(n: XNode, base: Base) -> Curves {
        let radii = |names: &[&str]| {
            let most = names.iter().filter_map(|name| attribute(n, name)).map(|v| length(v, base)).fold(0.0, f64::max);
            // Four arcs, as large as the path's numbers can be at most.
            let curves = arc(most.min(f64::from(f32::MAX))).saturating_add(4);
            if curves <= COUNTED {
                return Curves::default();
            }
            Curves { size: Size { made: curves.saturating_mul(CURVE), read: 0 }, vertices: Some(curves.saturating_add(8)) }
        };
        match svg_name(n) {
            Some("path") => attribute(n, "d").map_or(Curves::default(), path),
            Some("circle") => radii(&["r"]),
            Some("ellipse" | "rect") => radii(&["rx", "ry"]),
            _ => Curves::default(),
        }
    }
}

/// Lengths at least as large as any that the relative radii in an SVG may be of.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Base {
    /// A font size.
    font: f64,
    /// A side of a view box.
    side: f64,
}

impl Base {
    pub(super) const MOST: Base = Base { font: f64::MAX, side: f64::MAX };
}

/// At most how many curves usvg makes of a full ellipse whose larger radius is `radius` (kurbo's
/// `Arc::append_iter`, with the tolerance of 0.1 that usvg gives it).
fn arc(radius: f64) -> u64 {
    part_of_arc(radius, 1.0)
}

/// The same of `part` of the ellipse.
fn part_of_arc(radius: f64, part: f64) -> u64 {
    // A number past the largest integer becomes it.
    ((1.1163 * radius / 0.1).powf(1.0 / 6.0).max(4.0) * part).ceil() as u64
}

/// At most how many curves usvg makes of `arc`, and how far from its end the last one may stop.
/// `off` is how far from `arc.from` the arc may start.
fn curves_of(arc: &SvgArc, off: f64) -> (u64, f64) {
    let (rx, ry) = (arc.radii.x.abs(), arc.radii.y.abs());
    let (dx, dy) = (arc.to.x - arc.from.x, arc.to.y - arc.from.y);
    // An arc without a radius is a line, one as small as kurbo takes for none included. Between
    // equal ends there is nothing.
    if rx.min(ry) <= 1e-5 || (dx == 0.0 && dy == 0.0 && off == 0.0) {
        return (0, 0.0);
    }
    // kurbo finds the arc turned by the rest of whole turns, and places its curves turned by the
    // angle as given: rounding sets the two apart when the angle is large.
    let ((sin, cos), (sin_given, cos_given)) = ((arc.x_rotation % (2.0 * PI)).sin_cos(), arc.x_rotation.sin_cos());
    let apart = (sin - sin_given).hypot(cos - cos_given);
    // Half the way between the ends, on a circle of the radius 1.
    let half = ((cos * dx + sin * dy) / 2.0 / rx).hypot((cos * dy - sin * dx) / 2.0 / ry);
    // Ends past the largest number have no distance.
    let half = if half.is_finite() { half } else { f64::INFINITY };
    let off = off / rx.min(ry);
    let (least, most) = ((half - off).max(0.0), half + off);
    // Radii too small for the ends are made larger.
    let radius = rx.max(ry) * most.max(1.0);
    let short = |half: f64| half.min(1.0).asin() / PI;
    let part = if radius > 1e70 || !radius.is_finite() {
        // Numbers so large may come out as anything.
        1.0
    } else if least >= 1e-13 {
        if arc.large_arc { 1.0 - short(least) } else { short(most) }
    } else if arc.large_arc || off > 0.0 || dx.hypot(dy) < 1e-100 {
        1.0
    } else {
        // Of ends so near one another for the radii, rounding may make the whole ellipse, or
        // nothing: what kurbo gives usvg tells.
        Arc::from_svg_arc(arc).map_or(0.0, |arc| arc.sweep_angle.abs() / (2.0 * PI))
    };
    let curves = part_of_arc(radius, part).saturating_add(1);
    // The curves are placed from the center, each after the one before.
    let ends = [arc.from.x, arc.from.y, arc.to.x, arc.to.y].iter().fold(radius, |sum, v| sum + v.abs());
    (curves, ends * curves as f64 * ROUNDED + 2.0 * radius * apart)
}

/// Of path data `d`, read up to its first fault as usvg reads it.
fn path(d: &str) -> Curves {
    if !d.contains(['a', 'A']) {
        return Curves::default();
    }
    let mut all = Curves::default();
    // Where the path is, and where the shape it is in started. Each segment may have two vertices:
    // one after a closed shape starts with a move of its own.
    let (mut from, mut start) = ([0.0f64; 2], [0.0f64; 2]);
    // How far from there usvg may be, after arcs: it goes on from the end of the last curve of one.
    let (mut off, mut start_off) = (0.0f64, 0.0f64);
    let (mut vertices, mut large) = (0u64, false);
    for segment in svgtypes::PathParser::from(d).map_while(Result::ok) {
        let to = |abs: bool, x: f64, y: f64| if abs { [x, y] } else { [from[0] + x, from[1] + y] };
        let end = match segment {
            PathSegment::MoveTo { abs, x, y } => {
                start = to(abs, x, y);
                start
            }
            PathSegment::LineTo { abs, x, y }
            | PathSegment::CurveTo { abs, x, y, .. }
            | PathSegment::SmoothCurveTo { abs, x, y, .. }
            | PathSegment::Quadratic { abs, x, y, .. }
            | PathSegment::SmoothQuadratic { abs, x, y }
            | PathSegment::EllipticalArc { abs, x, y, .. } => to(abs, x, y),
            PathSegment::HorizontalLineTo { abs, x } => [to(abs, x, 0.0)[0], from[1]],
            PathSegment::VerticalLineTo { abs, y } => [from[0], to(abs, 0.0, y)[1]],
            PathSegment::ClosePath { .. } => start,
        };
        // Coordinates from here are off by as much, and by what adding to them rounds.
        let added = if off > 0.0 { (end[0].abs() + end[1].abs() + off) * ROUNDED } else { 0.0 };
        let moved_off = off + added;
        let end_off = match segment {
            PathSegment::MoveTo { abs, .. } => {
                start_off = if abs { 0.0 } else { moved_off };
                start_off
            }
            PathSegment::ClosePath { .. } => start_off,
            // They keep the other coordinate.
            PathSegment::HorizontalLineTo { .. } | PathSegment::VerticalLineTo { .. } => moved_off,
            PathSegment::LineTo { abs, .. }
            | PathSegment::CurveTo { abs, .. }
            | PathSegment::SmoothCurveTo { abs, .. }
            | PathSegment::Quadratic { abs, .. }
            | PathSegment::SmoothQuadratic { abs, .. }
            | PathSegment::EllipticalArc { abs, .. } => {
                if abs {
                    0.0
                } else {
                    moved_off
                }
            }
        };
        let (at, at_off) = (from, off);
        (from, off) = (end, end_off);
        vertices = vertices.saturating_add(2);
        let PathSegment::EllipticalArc { abs, rx, ry, x_axis_rotation, large_arc, sweep, .. } = segment else { continue };
        let arc = SvgArc {
            from: Point::new(at[0], at[1]),
            to: Point::new(end[0], end[1]),
            radii: Vec2::new(rx, ry),
            x_rotation: x_axis_rotation.to_radians(),
            large_arc,
            sweep,
        };
        // Both ends of a relative arc are off alike.
        let (curves, last_off) = curves_of(&arc, if abs { at_off } else { added });
        off += last_off;
        vertices = vertices.saturating_add(curves);
        if curves > COUNTED {
            large = true;
            // svgtypes takes the curves from the front of a list, moving the others each time: half
            // of them on average, of 56 bytes, where an element with long values is 1 KiB.
            let moved = curves.saturating_mul(curves).saturating_mul(SHARES / 32);
            all.size = all.size.add(Size { made: curves.saturating_mul(CURVE), read: moved }, 1);
        }
    }
    all.vertices = large.then_some(vertices);
    all
}

/// Length `v` in pixels, at most, its sign dropped; 0 when usvg can't read it.
fn length(v: &str, base: Base) -> f64 {
    let Ok(svgtypes::Length { number, unit }) = v.parse::<svgtypes::Length>() else { return 0.0 };
    let number = number.abs();
    match unit {
        LengthUnit::None | LengthUnit::Px => number,
        LengthUnit::In | LengthUnit::Cm | LengthUnit::Mm | LengthUnit::Pt | LengthUnit::Pc => number * 96.0,
        LengthUnit::Em | LengthUnit::Ex => number * base.font,
        LengthUnit::Percent => number * base.side / 100.0,
    }
}

/// Does `n` have a radius in a unit that is of a font size or a view box?
fn is_relative(n: &XNode) -> bool {
    let relative =
        |v: &str| matches!(v.parse::<svgtypes::Length>(), Ok(l) if matches!(l.unit, LengthUnit::Em | LengthUnit::Ex | LengthUnit::Percent));
    matches!(svg_name(*n), Some("circle" | "ellipse" | "rect")) && ["r", "rx", "ry"].iter().any(|name| attribute(*n, name).is_some_and(relative))
}

/// What the relative radii in `held` may be of at most; 0 without such radii.
pub(super) fn base<'a, 'i>(measure: &Measure<'a, 'i>, held: &Held<'a, 'i>) -> Base {
    let elements = &held.elements;
    if !elements.iter().any(is_relative) {
        return Base::default();
    }
    let is_font = |d: &simplecss::Declaration| matches!(d.name, "font-size" | "font");
    let rules: Vec<_> = measure.rules().iter().filter(|rule| rule.declarations.iter().any(is_font)).collect();
    // More than usvg's default size of either.
    let (mut most_font, mut most_side) = (1000.0f64, 1000.0f64);
    // Whether a side is of a font size.
    let mut of_font = false;
    // How many times larger each element may make the sizes given around it.
    let (mut by_font, mut by_side) = (Vec::with_capacity(elements.len()), Vec::with_capacity(elements.len()));
    for n in elements {
        let (mut font, mut side) = (1.0f64, 1.0f64);
        for rule in rules.iter().filter(|rule| rule_matches(rule, *n)) {
            font = rule.declarations.iter().filter(|d| is_font(d)).fold(font, |by, d| larger(d.value, &mut most_font).max(by));
        }
        for a in n.attributes() {
            match a.name() {
                "font-size" | "font" => font = larger(a.value(), &mut most_font).max(font),
                "viewBox" => side = larger(a.value(), &mut most_side).max(side),
                "width" | "height" if matches!(svg_name(*n), Some("svg" | "symbol" | "use")) => {
                    side = larger(a.value(), &mut most_side).max(side);
                    of_font |= a.value().contains(['e', 'E']);
                }
                "style" => {
                    let fonts = simplecss::DeclarationTokenizer::from(a.value()).filter(|d| is_font(d));
                    font = fonts.fold(font, |by, d| larger(d.value, &mut most_font).max(by));
                }
                _ => {}
            }
        }
        by_font.push(font);
        by_side.push(side);
    }
    let font = most_font * held.largest_product(&by_font);
    let sides = most_side * held.largest_product(&by_side);
    Base { font, side: if of_font { font * sides } else { sides } }
}

/// How many times larger than the size it is of the lengths in `value` are at most, and at least 1.
/// `most` becomes the largest one in it that is of none, when that is larger.
fn larger(value: &str, most: &mut f64) -> f64 {
    let mut by = 1.0f64;
    for v in value.split([' ', ',', '/', '\t', '\r', '\n']).filter(|v| !v.is_empty()) {
        match v.parse::<svgtypes::Length>() {
            Ok(svgtypes::Length { number, unit: LengthUnit::Em | LengthUnit::Ex }) => by = by.max(number.abs()),
            Ok(svgtypes::Length { number, unit: LengthUnit::Percent }) => by = by.max(number.abs() / 100.0),
            Ok(_) => *most = most.max(length(v, Base::default())),
            // The names are of the size around them for usvg.
            Err(_) => {
                by = by.max(match v {
                    "larger" | "large" => 1.2,
                    "x-large" => 1.2 * 1.2,
                    "xx-large" => 1.2 * 1.2 * 1.2,
                    _ => 1.0,
                });
            }
        }
    }
    by
}
