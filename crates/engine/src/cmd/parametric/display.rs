//! Geometry for the interactive overlays. Use the solver's feature and
//! measurement conventions, in document space. Never add ink to a path.
use super::{Document, Kind, Pick, Point, Shape, allowed, features, read, solve};
use Kind::*;
use craft_geom::Vec2;

pub enum Guide {
    Linear { a: Point, b: Point, axis: Vec2 },
    Angular { a: Point, b: Point, c: Point, d: Point },
    Radial { center: Point, radius: f64, diameter: bool },
    Along { at: Point },
}

pub fn segment(doc: &Document, pick: Pick) -> Option<(Point, Point)> {
    let f = read(doc, pick).ok()?;
    (f.shape == Shape::Line).then_some((f.a, f.b))
}

pub fn guide(doc: &Document, kind: Kind, picks: &[Pick]) -> Option<Guide> {
    from_features(kind, &features(doc, picks).ok()?)
}

pub(super) fn from_features(kind: Kind, g: &[super::Feature]) -> Option<Guide> {
    if !kind.dimension() || !allowed(kind, g) {
        return None;
    }
    let f = &g[0];
    let span = |a: Point, b: Point, axis: Vec2| {
        let length = axis.hypot();
        (length > 1e-9 && length.is_finite()).then(|| Guide::Linear { a, b, axis: axis / length })
    };
    let project = |p: Point, a: Point, b: Point| {
        let u = (b - a).normalize();
        a + u * u.dot(p - a)
    };
    match kind {
        Distance | DistanceX | DistanceY => {
            let (a, b) = solve::pair(g);
            let axis = match kind {
                DistanceX => Vec2::new(1., 0.),
                DistanceY => Vec2::new(0., 1.),
                _ => b - a,
            };
            span(a, b, axis)
        }
        DistanceToLine | DoubledDistance => {
            let (line, other) = solve::line_other(g);
            let p = other.center;
            let foot = project(p, line.a, line.b);
            let from = if kind == DoubledDistance { foot + (foot - p) } else { foot };
            span(from, p, p - foot)
        }
        Clearance => {
            let (ring, other) = if f.round() { (f, &g[1]) } else { (&g[1], f) };
            let target = if other.shape != Shape::Line { other.center } else { project(ring.center, other.a, other.b) };
            let axis = (target - ring.center).normalize();
            let a = ring.center + axis * ring.x;
            let b = if other.round() { target - axis * other.x } else { target };
            span(a, b, axis)
        }
        Angle => Some(Guide::Angular { a: f.a, b: f.b, c: g[1].a, d: g[1].b }),
        Radius | Diameter => Some(Guide::Radial { center: f.center, radius: f.x, diameter: kind == Diameter }),
        ProfileFirst | ProfileSecond => {
            let (axis, size) = if kind == ProfileFirst { (f.axis, f.x) } else { (Vec2::new(-f.axis.y, f.axis.x), f.y) };
            if f.shape == Shape::Rect {
                let half = axis * (size * 0.5);
                span(f.center - half, f.center + half, axis)
            } else {
                span(f.center, f.center + axis * size, axis)
            }
        }
        ArcLength => Some(Guide::Along { at: f.spot() }),
        _ => None,
    }
}

// Keep sketch geometry in points/degrees. Recover the authored display unit
// from the original expression, including a named parameter such as arm / 2.
fn authored_unit<'a>(
    sketch: &'a super::Sketch,
    expression: &'a str,
    angular: bool,
    visited: &mut std::collections::BTreeSet<&'a str>,
) -> Option<(&'a str, f64)> {
    let mut source = expression;
    let mut inherited = None;
    while !source.is_empty() {
        source = source.trim_start_matches(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.'));
        let digits = super::expr::number_len(source);
        if digits > 0 {
            source = &source[digits..];
            continue;
        }
        if source.is_empty() {
            break;
        }
        let end = source.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(source.len());
        let name = &source[..end];
        source = &source[end..];
        if let Some(scale) = super::expr::unit(name)
            && angular == matches!(name, "deg" | "rad")
        {
            return Some((name, scale));
        }
        if inherited.is_none()
            && visited.len() < 20
            && let Some(formula) = sketch.parameters.get(name)
            && visited.insert(name)
        {
            inherited = authored_unit(sketch, formula, angular, visited);
        }
    }
    inherited
}

/// Preview the entered formula when placing, or show the measured result of
/// a solved rule. Unitless input stays a bare number on the artwork.
pub fn number(sketch: &super::Sketch, kind: Kind, expression: &str, actual: Option<f64>, reference: bool) -> String {
    let Some(v) = actual.or_else(|| super::expr::value(expression, &sketch.values().ok()?).ok()).filter(|v| v.is_finite()) else {
        return "—".into();
    };
    let unit = authored_unit(sketch, expression, kind == Angle, &mut Default::default());
    let (name, scale) = unit.unwrap_or(("", 1.));
    let v = v / scale;
    let raw = expression.trim().strip_suffix(name).unwrap_or(expression.trim()).trim();
    let literal = raw.parse::<f64>().ok().filter(|&input| (input - v).abs() < 1e-7);
    let keep = if literal.is_some() && !reference { raw.split_once('.').map_or(0, |(_, fraction)| fraction.len().min(6)) } else { 0 };
    let digits = if (v * 100.).round().abs() < 1. && v.abs() > 1e-9 { 6 } else { 3.max(keep) };
    let mut text = format!("{v:.digits$}");
    while text.ends_with('0') && text.split_once('.').is_some_and(|(_, frac)| frac.len() > keep) {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text == "-0" {
        text = "0".into();
    }
    if raw.starts_with('.') && literal.is_some() && text.starts_with("0.") {
        text.remove(0);
    }
    if kind == Angle && (name.is_empty() || name == "deg") {
        text.push('°');
    } else if !name.is_empty() {
        text.push(' ');
        text.push_str(name);
    }
    if reference { format!("({text})") } else { text }
}

#[test]
fn canvas_units_follow_literals_and_parameter_expressions() {
    let mut s = super::Sketch::default();
    s.parameters.insert("side".into(), "2 in".into());
    s.parameters.insert("half".into(), "side / 2".into());
    for (expression, expected) in [
        ("1.500 in", "1.500 in"),
        (".250in", ".250 in"),
        ("48px", "48 px"),
        ("18", "18"),
        ("10 mm", "10 mm"),
        ("1e2mm", "100 mm"),
        ("2E-1in", "0.2 in"),
        ("2 cm", "2 cm"),
        ("1 ft", "1 ft"),
        ("0.001 m", "0.001 m"),
        ("24 pt", "24 pt"),
        ("half * 1.25", "1.25 in"),
        ("side + 25.4 mm", "76.2 mm"),
    ] {
        assert_eq!(number(&s, Distance, expression, None, false), expected);
    }
    assert_eq!(number(&s, Radius, "2 in", Some(36.), true), "(0.5 in)");
    assert_eq!(number(&s, Angle, "90 deg", None, false), "90°");
    assert_eq!(number(&s, Angle, "1 rad", None, false), "1 rad");
    assert_eq!(number(&s, Angle, "45", None, false), "45°");
    assert_eq!(number(&s, Distance, "foo", None, false), "—");
}
