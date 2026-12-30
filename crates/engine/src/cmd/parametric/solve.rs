//! Damped least-squares projection in artwork space. Only features referenced
//! by a rule are adjustable. All trial documents stay inside Session::edit.
use super::{Document, Feature, Kind, Part, Pick, Point, Result, Rule, Shape, Sketch, allowed, err, expr, geometry};
use Kind::*;
use craft_geom::{Affine, Vec2, kurbo::ParamCurveArclen};
use std::collections::BTreeSet;
use std::f64::consts::{PI, TAU};
use vectorcraft_doc::{LiveShape, NodeId, NodeKind};

const EPS: f64 = 1e-7;
fn unit(v: Vec2) -> Result<Vec2> {
    let n = v.hypot();
    if n < EPS {
        return Err(err("A zero-length edge cannot define a direction."));
    }
    Ok(v / n)
}
fn direction(a: &Feature) -> Result<Vec2> {
    unit(a.b - a.a)
}
fn signed(a: Point, line: &Feature) -> Result<f64> {
    Ok(direction(line)?.cross(a - line.a))
}
pub(super) fn pair(g: &[Feature]) -> (Point, Point) {
    if g.len() == 2 {
        (g[0].center, g[1].center)
    } else if g[0].shape == Shape::Pt {
        (Point::ZERO, g[0].a)
    } else {
        (g[0].a, g[0].b)
    }
}
fn point_other(g: &[Feature]) -> (Point, &Feature) {
    if g[0].shape == Shape::Pt { (g[0].a, &g[1]) } else { (g[1].a, &g[0]) }
}
pub(super) fn line_other(g: &[Feature]) -> (&Feature, &Feature) {
    if g[0].shape == Shape::Line { (&g[0], &g[1]) } else { (&g[1], &g[0]) }
}
fn clearance(g: &[Feature]) -> Result<f64> {
    let (c, b) = if g[0].round() { (&g[0], &g[1]) } else { (&g[1], &g[0]) };
    let d = if b.shape == Shape::Line { signed(c.center, b)?.abs() } else { c.center.distance(b.center) };
    Ok(d - c.x - if b.round() { b.x } else { 0. })
}
fn angle(g: &[Feature]) -> Result<f64> {
    let (u, v) = (direction(&g[0])?, direction(&g[1])?);
    Ok(u.cross(v).atan2(u.dot(v)))
}
fn wrap(x: f64, period: f64) -> f64 {
    (x + period / 2.).rem_euclid(period) - period / 2.
}

pub(super) fn measure(kind: Kind, g: &[Feature]) -> Result<f64> {
    let (a, b) = pair(g);
    Ok(match kind {
        Distance => a.distance(b),
        DistanceX => b.x - a.x,
        DistanceY => b.y - a.y,
        Angle => angle(g)?.to_degrees().abs(),
        Radius | ProfileFirst => g[0].x,
        Diameter => 2. * g[0].x,
        ProfileSecond => g[0].y,
        ArcLength => {
            let f = &g[0];
            // The two radii of a live pie are part of the fill boundary only.
            f.spans.iter().filter(|s| f.shape != Shape::Arc || (s.p0 != f.center && s.p3 != f.center)).map(|s| s.arclen(1e-6)).sum()
        }
        DistanceToLine | DoubledDistance => {
            let (l, o) = line_other(g);
            signed(o.center, l)?.abs() * if kind == DoubledDistance { 2. } else { 1. }
        }
        Clearance => clearance(g)?,
        _ => return Err(err("This relation has no length.")),
    })
}

// Tangent and curvature use the closest pair of path ends. The derivatives
// point away from the joint at both ends, so signed curvatures sum to zero.
fn joint(a: &Feature, b: &Feature) -> Result<[(Point, Vec2, f64); 2]> {
    let mut best = f64::INFINITY;
    let mut ends = [false, false];
    for (i, p) in [a.a, a.b].iter().enumerate() {
        for (j, q) in [b.a, b.b].iter().enumerate() {
            let d = p.distance(*q);
            if d < best {
                best = d;
                ends = [i == 1, j == 1]
            }
        }
    }
    let at = |f: &Feature, end: bool| -> Result<_> {
        let s = if end { f.spans.last() } else { f.spans.first() }.ok_or_else(|| err("Choose two path ends."))?;
        let (p, u, v, z) = if end { (s.p3, s.p2, s.p1, s.p0) } else { (s.p0, s.p1, s.p2, s.p3) };
        let d = u - p;
        if d.hypot() < EPS {
            return Ok((p, unit(z - p)?, 0.));
        }
        Ok((p, unit(d)?, (2. / 3.) * d.cross(v - p) / d.hypot().powi(3)))
    };
    Ok([at(a, ends[0])?, at(b, ends[1])?])
}

pub(super) fn residual(r: &Rule, g: &[Feature], target: f64, out: &mut Vec<f64>) -> Result<()> {
    let a = &g[0];
    if g.iter().any(|f| f.shape == Shape::Line && f.a.distance(f.b) < EPS) {
        return Err(err("A constrained line cannot collapse to a point."));
    }
    let kind = if r.kind == Coincident && g.len() == 2 {
        match point_other(g).1.shape {
            Shape::Circle | Shape::Arc => PointOnCircle,
            Shape::Ellipse => PointOnEllipse,
            Shape::Curve => PointOnSpline,
            _ => Coincident,
        }
    } else {
        r.kind
    };
    let vector = |out: &mut Vec<f64>, v: Vec2| out.extend([v.x, v.y]);
    match kind {
        Fix => {
            let coords = a.coordinates();
            if coords.len() != r.fixed.len() {
                return Err(err("Release Fix before changing path topology."));
            }
            out.extend(coords.iter().zip(&r.fixed).map(|(x, t)| x - t))
        }
        Horizontal => {
            let (p, q) = pair(g);
            out.push(p.y - q.y)
        }
        Vertical => {
            let (p, q) = pair(g);
            out.push(p.x - q.x)
        }
        Parallel | Perpendicular | Angle => {
            let t = match r.kind {
                Parallel => 0.,
                Perpendicular => PI / 2.,
                _ => target.to_radians(),
            };
            let ang = angle(g)?;
            if r.kind == Angle { out.push(50. * (ang.abs() - t)) } else { out.push(50. * wrap(ang - t, PI)) }
        }
        Equal => out.push(if a.round() { a.x - g[1].x } else { a.a.distance(a.b) - g[1].a.distance(g[1].b) }),
        Collinear if g.len() == 3 => out.push(unit(g[1].a - a.a)?.cross(g[2].a - a.a)),
        Collinear if a.shape == Shape::Line && g[1].shape == Shape::Line => {
            // Use endpoint distances. A wrapped angle and one midpoint can
            // collapse the free line or flip it across the angular branch cut.
            out.push(signed(g[1].a, a)?);
            out.push(signed(g[1].b, a)?);
        }
        Coincident if a.shape == Shape::Pt && g[1].shape == Shape::Pt => vector(out, g[1].a - a.a),
        Collinear | Coincident => {
            let (p, l) = point_other(g);
            out.push(signed(p, l)?)
        }
        Midpoint if g.len() == 3 => vector(out, a.a - g[1].a.midpoint(g[2].a)),
        Midpoint => {
            let (p, l) = point_other(g);
            vector(out, p - l.center)
        }
        Concentric | Coradial => {
            vector(out, a.center - g[1].center);
            if r.kind == Coradial {
                out.push(a.x - g[1].x)
            }
        }
        PointOnCircle => {
            let (p, c) = point_other(g);
            out.push(p.distance(c.center) - c.x)
        }
        PointOnEllipse => {
            let (p, e) = point_other(g);
            let d = p - e.center;
            out.push(((d.dot(e.axis) / e.x).hypot(d.cross(e.axis) / e.y) - 1.) * e.x.min(e.y));
        }
        PointOnSpline => {
            let (p, c) = point_other(g);
            vector(out, p - c.closest(p)?)
        }
        Tangent if a.round() || g[1].round() => out.push(clearance(g)?),
        SplineContact | Tangent | Curvature => {
            let [(p, u, k), (q, v, l)] = joint(a, &g[1])?;
            vector(out, p - q);
            if r.kind != SplineContact {
                out.push(50. * wrap(u.cross(v).atan2(u.dot(v)) - PI, TAU))
            }
            if r.kind == Curvature {
                out.push(500. * (k + l))
            }
        }
        Symmetric if !g.iter().any(|f| f.shape == Shape::Pt) => {
            let axis = &g[2];
            let u = direction(axis)?;
            let mirror = |p: Point| {
                let d = p - axis.a;
                axis.a + u * (2. * d.dot(u)) - d
            };
            if a.round() {
                vector(out, mirror(a.center) - g[1].center);
                out.push(a.x - g[1].x)
            } else {
                let reverse =
                    mirror(a.a).distance(g[1].b) + mirror(a.b).distance(g[1].a) < mirror(a.a).distance(g[1].a) + mirror(a.b).distance(g[1].b);
                for (i, c) in a.spans.iter().enumerate() {
                    let e = &g[1].spans[if reverse { a.spans.len() - 1 - i } else { i }];
                    let other = if reverse { [e.p3, e.p2, e.p1, e.p0] } else { [e.p0, e.p1, e.p2, e.p3] };
                    for (p, q) in [c.p0, c.p1, c.p2, c.p3].into_iter().zip(other) {
                        vector(out, mirror(p) - q)
                    }
                }
            }
        }
        Symmetric => {
            let axis = g.iter().find(|e| e.shape == Shape::Line).ok_or_else(|| err("Select a symmetry axis."))?;
            let pts: Vec<_> = g.iter().filter(|e| e.shape == Shape::Pt).map(|x| x.a).collect();
            out.push(signed(pts[0].midpoint(pts[1]), axis)?);
            out.push(direction(axis)?.dot(pts[0] - pts[1]));
        }
        Parallelogram if a.shape == Shape::Pt => vector(out, (g[0].a - g[1].a) + (g[2].a - g[3].a)),
        Parallelogram => {
            for i in 0..2 {
                let b = &g[i + 2];
                let u = direction(&g[i])?;
                let v = direction(b)?;
                out.push(50. * wrap(u.cross(v).atan2(u.dot(v)), PI));
                out.push(g[i].a.distance(g[i].b) - b.a.distance(b.b))
            }
        }
        DistanceToLine if g[0].shape == Shape::Line && g[1].shape == Shape::Line => {
            out.push(50. * wrap(angle(g)?, PI));
            out.push(measure(r.kind, g)? - target)
        }
        _ => out.push(measure(r.kind, g)? - target),
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Axis {
    Anchor(usize, usize),
    Incoming(usize, usize),
    Outgoing(usize, usize),
    Translate,
    Width,
    Height,
    Circle,
    Polygon,
    Scale(Point),
    Rotate(Point),
}
#[derive(Clone, Copy)]
struct Var {
    id: NodeId,
    axis: Axis,
    vertical: bool,
    weight: f64,
}

impl Var {
    fn shift(self, doc: &mut Document, value: f64) -> Result<()> {
        let invalid = || err("This edit would collapse a constrained shape.");
        if !value.is_finite() || value.abs() > 1e8 {
            return Err(invalid());
        }
        if value == 0. {
            return Ok(());
        }
        let d = if self.vertical { Vec2::new(0., value) } else { Vec2::new(value, 0.) };
        let NodeKind::Path { path, live, .. } = &mut doc.node_mut(self.id).ok_or_else(invalid)?.kind else { return Err(invalid()) };
        if let Some(shape) = live.as_deref_mut() {
            match self.axis {
                Axis::Translate => {
                    shape.transform(Affine::translate(d));
                }
                Axis::Rotate(c) => {
                    shape.transform(Affine::rotate_about(value / 100., c));
                }
                Axis::Scale(c) => {
                    if value <= -100. {
                        return Err(invalid());
                    }
                    shape.transform(Affine::translate(c.to_vec2()) * Affine::scale(1. + value / 100.) * Affine::translate(-c.to_vec2()));
                }
                Axis::Anchor(_, i) => {
                    let LiveShape::Line { a, b } = shape else { return Err(invalid()) };
                    if i == 0 { *a += d } else { *b += d }
                }
                Axis::Polygon => {
                    let r = shape.polygon_radius().ok_or_else(invalid)? + value;
                    if r < EPS {
                        return Err(invalid());
                    }
                    shape.set_polygon_radius(r)
                }
                axis => {
                    let center = shape.center().ok_or_else(invalid)?;
                    let (LiveShape::Rectangle { w, h, .. } | LiveShape::Ellipse { w, h, .. }) = shape else { return Err(invalid()) };
                    if matches!(axis, Axis::Circle) {
                        let scale = 1. + value / *w;
                        *w *= scale;
                        *h *= scale
                    } else if matches!(axis, Axis::Width) {
                        *w += value
                    } else {
                        *h += value
                    }
                    if *w < EPS || *h < EPS {
                        return Err(invalid());
                    }
                    shape.transform(Affine::translate(center - shape.center().ok_or_else(invalid)?));
                }
            }
            *path = shape.to_path();
        } else {
            match self.axis {
                Axis::Anchor(s, i) => path.subpaths[s].anchors[i].translate(d),
                Axis::Incoming(s, i) => path.subpaths[s].anchors[i].h_in += d,
                Axis::Outgoing(s, i) => path.subpaths[s].anchors[i].h_out += d,
                Axis::Translate | Axis::Scale(_) => {
                    for sub in &mut path.subpaths {
                        for a in sub.anchors.iter_mut() {
                            if let Axis::Scale(c) = self.axis {
                                if value <= -100. {
                                    return Err(invalid());
                                }
                                for p in [&mut a.p, &mut a.h_in, &mut a.h_out] {
                                    *p += (*p - c) * (value / 100.)
                                }
                            } else {
                                a.translate(d)
                            }
                        }
                    }
                }
                _ => return Err(invalid()),
            }
        }
        Ok(())
    }
}

fn variables(doc: &Document, before: Option<&Document>, active: &[(&Rule, f64)], new: Option<&Rule>) -> Result<Vec<Var>> {
    let mut out = vec![];
    let ids: BTreeSet<_> = active.iter().flat_map(|(r, _)| r.picks.iter().map(|p| p.node)).collect();
    for id in ids {
        if !doc.is_editable(id) {
            continue;
        }
        let picks: BTreeSet<Pick> = active.iter().flat_map(|(r, _)| r.picks.iter().copied()).filter(|p| p.node == id).collect();
        let Some(NodeKind::Path { path, live, .. }) = doc.node(id).map(|n| &n.kind) else { continue };
        let old = before.and_then(|d| d.node(id)).and_then(|n| n.path_data());
        // Bias the projection toward preserving the user's drag or the first
        // reference. A bias can yield when a fixed entity requires it.
        let preferred = new.is_some_and(|r| {
            if r.kind == Symmetric && r.picks.len() == 3 {
                return r.picks[2].node == id && geometry::read(doc, r.picks[2]).is_ok_and(|f| f.shape == Shape::Line) || r.picks[0].node == id;
            }
            r.picks.len() > 1 && r.picks[0].node == id && r.picks[1].node != id
        });
        let weight = if preferred { 0.0001 } else { 1. };
        let mut add = |axis: Axis, pair: bool, weight: f64| {
            out.push(Var { id, axis, vertical: false, weight });
            if pair {
                out.push(Var { id, axis, vertical: true, weight })
            }
        };
        let shape = live.as_deref();
        let object = geometry::read(doc, Pick::object(id)).ok();
        let round = object.as_ref().filter(|g| g.round());
        let bias = if old.is_some_and(|p| p != path) { 0.0001 } else { weight };
        if let Some(shape) = shape.filter(|s| !matches!(s, LiveShape::Line { .. })) {
            if let Some(c) = shape.center() {
                add(Axis::Translate, true, bias);
                if picks.iter().any(|p| matches!(p.part, Part::Segment(_) | Part::Anchor(_))) {
                    add(Axis::Rotate(c), false, bias)
                }
                match shape {
                    LiveShape::Polygon { .. } => add(Axis::Polygon, false, bias * 0.2),
                    LiveShape::Ellipse { .. } if round.is_some() => add(Axis::Circle, false, bias * 0.2),
                    LiveShape::Rectangle { .. } | LiveShape::Ellipse { .. } => {
                        add(Axis::Width, false, bias * 0.2);
                        add(Axis::Height, false, bias * 0.2)
                    }
                    _ => add(Axis::Scale(c), false, bias),
                }
            } else {
                add(Axis::Translate, true, bias);
                if let Some(g) = object {
                    add(Axis::Scale(g.center), false, bias)
                }
            }
        } else if let Some(g) = round {
            add(Axis::Translate, true, bias);
            add(Axis::Scale(g.center), false, bias * 0.2)
        } else {
            let handles = active
                .iter()
                .any(|(r, _)| matches!(r.kind, Tangent | Curvature | Fix | ArcLength | Symmetric) && r.picks.iter().any(|p| p.node == id));
            let mut indices = BTreeSet::new();
            for p in &picks {
                let n = path.subpaths[p.sub].anchors.len();
                match p.part {
                    Part::Anchor(i) => {
                        indices.insert((p.sub, i));
                    }
                    Part::Segment(i) => indices.extend([(p.sub, i), (p.sub, (i + 1) % n)]),
                    _ => indices.extend((0..n).map(|i| (p.sub, i))),
                }
            }
            for (r, _) in active {
                if r.fixed_spans() > 1
                    && let [Pick { node, sub, part: Part::Segment(start) }] = r.picks.as_slice()
                    && *node == id
                {
                    indices.extend((*start..=*start + r.fixed_spans()).map(|i| (*sub, i % path.subpaths[*sub].anchors.len())));
                }
            }
            for (s, i) in indices {
                let a = &path.subpaths[s].anchors[i];
                let prev = old.and_then(|p| p.subpaths.get(s)).and_then(|sp| sp.anchors.get(i));
                let base = if prev.is_some_and(|x| x.p != a.p) { 0.0001 } else { weight };
                let start = new.is_some_and(|r| {
                    !matches!(r.kind, Collinear | Symmetric | Midpoint | Coincident) && {
                        r.picks.iter().any(|p| {
                            p.node == id
                                && s == p.sub
                                && match p.part {
                                    Part::Object => i == 0,
                                    Part::Segment(j) => i == j,
                                    Part::Anchor(j) => j == i && p == &r.picks[0] && r.picks.len() > 1,
                                    _ => false,
                                }
                        })
                    }
                });
                add(Axis::Anchor(s, i), true, if start { base * 0.001 } else { base });
                if handles {
                    if a.p != a.h_in {
                        add(Axis::Incoming(s, i), true, base)
                    }
                    if a.p != a.h_out {
                        add(Axis::Outgoing(s, i), true, base)
                    }
                }
            }
        }
        if out.len() > 256 {
            return Err(err("Choose fewer connected anchors for this solve."));
        }
    }
    Ok(out)
}

fn errors(doc: &Document, active: &[(&Rule, f64)]) -> Result<Vec<f64>> {
    let mut out = vec![];
    for &(r, t) in active {
        let g = r.features(doc)?;
        if !allowed(r.kind, &g) {
            return Err(err("Remove the incompatible constraint before changing the shape type."));
        }
        residual(r, &g, t, &mut out)?;
    }
    if out.iter().any(|x| !x.is_finite()) {
        return Err(err("The constraints made this geometry undefined."));
    }
    Ok(out)
}
fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

// Solve the regularized normal equations by elimination with partial pivoting.
fn step(cols: &[Vec<f64>], r: &[f64], damping: f64) -> Option<Vec<f64>> {
    let n = cols.len();
    let mut matrix = vec![vec![0.; n + 1]; n];
    for (i, row) in matrix.iter_mut().enumerate() {
        for j in 0..n {
            row[j] = dot(&cols[i], &cols[j])
        }
        row[i] += damping;
        row[n] = -dot(&cols[i], r)
    }
    for k in 0..n {
        let pivot = (k..n).max_by(|&a, &b| matrix[a][k].abs().total_cmp(&matrix[b][k].abs()))?;
        matrix.swap(k, pivot);
        let (head, tail) = matrix.split_at_mut(k + 1);
        let row = &head[k];
        if row[k].abs() < 1e-17 {
            return None;
        }
        for next in tail {
            let factor = next[k] / row[k];
            if factor != 0. {
                for j in k..=n {
                    next[j] -= factor * row[j]
                }
            }
        }
    }
    let mut x = vec![0.; n];
    for i in (0..n).rev() {
        x[i] = (matrix[i][n] - dot(&matrix[i][i + 1..n], &x[i + 1..])) / matrix[i][i]
    }
    Some(x)
}
fn derivative(doc: &Document, active: &[(&Rule, f64)], r: &[f64], var: Var) -> Result<Vec<f64>> {
    let probe = |h: f64| -> Result<Vec<f64>> {
        let mut trial = doc.clone();
        var.shift(&mut trial, h)?;
        let mut col = errors(&trial, active)?;
        if col.len() != r.len() {
            return Err(err("Shape changed during solve."));
        }
        for (e, t) in col.iter_mut().zip(r) {
            *e = (*e - t) * var.weight / h
        }
        Ok(col)
    };
    let h = 1e-5;
    let Ok(col) = probe(h) else { return probe(-h) };
    // At an angular wrap use the one-sided derivative on the current branch.
    if col.iter().any(|x| x.abs() > var.weight * 1e5) { probe(-h) } else { Ok(col) }
}

// Give unconstrained edges a rigid rotation before projecting the full
// system. Projecting only the perpendicular coordinate can turn an exactly
// vertical edge into a point when Horizontal is chosen (and vice versa).
fn orient(doc: &mut Document, r: &Rule, values: &expr::Values) -> Result<()> {
    if r.reference || !matches!(r.kind, Horizontal | Vertical | Parallel | Perpendicular | Angle | Collinear) {
        return Ok(());
    }
    let g = r.features(doc)?;
    if !allowed(r.kind, &g) || g.iter().any(|f| f.shape != Shape::Line) {
        return Ok(());
    }
    let index = g.len() - 1;
    let Pick { node: id, part, sub } = r.picks[index];
    if !doc.is_editable(id) {
        return Ok(());
    }
    let Some(NodeKind::Path { path, live, .. }) = doc.node(id).map(|n| &n.kind) else { return Ok(()) };
    if live.as_deref().is_some_and(|s| !matches!(s, LiveShape::Line { .. })) {
        return Ok(());
    }
    let i = if let Part::Segment(i) = part { i } else { 0 };
    let j = (i + 1) % path.subpaths[sub].anchors.len();
    let (i, j) = if r.turned & (1 << index) != 0 { (j, i) } else { (i, j) };
    let line = &g[index];
    let length = line.a.distance(line.b);
    let dir = direction(line)?;
    let mut a = line.a;
    let mut u = match r.kind {
        Horizontal => Vec2::new(1., 0.),
        Vertical => Vec2::new(0., 1.),
        _ => {
            let first = direction(&g[0])?;
            let normal = Vec2::new(-first.y, first.x);
            match r.kind {
                Perpendicular => normal,
                Angle => {
                    let target = expr::value(&r.expression, values)?.to_radians();
                    let turn = if first.cross(dir) < 0. { -target } else { target };
                    first * turn.cos() + normal * turn.sin()
                }
                Collinear => {
                    a = g[0].a + first * (a - g[0].a).dot(first);
                    first
                }
                _ => first,
            }
        }
    };
    if r.kind != Angle && dir.dot(u) < 0. {
        u = -u
    }
    let mut b = a + u * length;
    // Two edges of one path may share the end being rotated. Pivot
    // around that end so the common corner stays where it was drawn.
    if index == 1 && r.picks[0].node == id && (line.b == g[0].a || line.b == g[0].b) {
        b = line.b;
        a = b - u * length;
    }
    for (anchor, delta) in [(i, a - line.a), (j, b - line.b)] {
        for (vertical, amount) in [(false, delta.x), (true, delta.y)] {
            if amount.abs() > EPS {
                Var { id, axis: Axis::Anchor(sub, anchor), vertical, weight: 1. }.shift(doc, amount)?
            }
        }
    }
    Ok(())
}

struct Evaluation<'a> {
    active: Vec<(&'a Rule, f64)>,
    touched: BTreeSet<NodeId>,
}

fn evaluate<'a>(doc: &Document, sketch: &'a Sketch, vars: &expr::Values) -> Result<Evaluation<'a>> {
    let mut active = vec![];
    let mut touched = BTreeSet::new();
    for r in &sketch.rules {
        if !r.matches_topology(doc) {
            return Err(err("Remove the affected rules in Parametric Relations before changing the path structure."));
        }
        let geo = r.features(doc)?;
        if !allowed(r.kind, &geo) {
            return Err(err("Choose compatible geometry or release the affected constraints."));
        }
        if r.reference {
            continue;
        }
        let target = if r.kind.dimension() {
            let v = expr::value(&r.expression, vars)?;
            match r.kind {
                Angle if !(0.0..=180.).contains(&v) => return Err(err("Enter an angle from 0 to 180 degrees.")),
                DistanceX | DistanceY | Clearance | Angle => {}
                DistanceToLine | DoubledDistance if v >= 0. => {}
                _ if v < EPS => return Err(err("Enter a positive size.")),
                _ => {}
            }
            v
        } else {
            0.
        };
        let mut e = vec![];
        residual(r, &geo, target, &mut e)?;
        if e.iter().any(|x| !x.is_finite() || x.abs() > 1e-6) {
            touched.extend(r.picks.iter().map(|p| p.node))
        }
        active.push((r, target));
    }
    Ok(Evaluation { active, touched })
}

pub(super) fn validate(doc: &Document, sketch: &Sketch) -> Result<()> {
    if !evaluate(doc, sketch, &sketch.values()?)?.touched.is_empty() {
        return Err(err("Updating dependent artwork would break a drawing rule. Release the conflicting rule first."));
    }
    Ok(())
}

pub(super) fn apply(doc: &mut Document, sketch: &Sketch, vars: &expr::Values, before: Option<&Document>, changed: Option<usize>) -> Result<()> {
    if let Some(r) = changed.and_then(|i| sketch.rules.get(i)) {
        orient(doc, r, vars)?
    }
    let Evaluation { mut active, mut touched } = evaluate(doc, sketch, vars)?;
    if touched.is_empty() {
        return Ok(());
    }
    loop {
        let n = touched.len();
        for &(r, _) in &active {
            if r.picks.iter().any(|p| touched.contains(&p.node)) {
                touched.extend(r.picks.iter().map(|p| p.node))
            }
        }
        if touched.len() == n {
            break;
        }
    }
    active.retain(|(r, _)| touched.contains(&r.picks[0].node));
    let free = variables(doc, before, &active, changed.and_then(|i| sketch.rules.get(i)))?;
    let mut r = errors(doc, &active)?;
    let mut damping = 1e-10;
    for _ in 0..48 {
        if r.iter().all(|v| v.abs() <= 1e-6) {
            return Ok(());
        }
        let cols = free.iter().map(|&v| derivative(doc, &active, &r, v)).collect::<Result<Vec<_>>>()?;
        let norm = dot(&r, &r);
        let Some(dx) = step(&cols, &r, damping) else { break };
        let mut improved = false;
        for k in 0..10 {
            let mut trial = doc.clone();
            let scale = 0.5f64.powi(k);
            if free.iter().zip(&dx).any(|(&v, x)| v.shift(&mut trial, scale * x * v.weight).is_err()) {
                continue;
            }
            let Ok(next) = errors(&trial, &active) else { continue };
            if dot(&next, &next) < norm * (1. - 1e-12) {
                *doc = trial;
                r = next;
                damping = (damping * 0.15).max(1e-14);
                improved = true;
                break;
            }
        }
        if !improved {
            damping *= 100.;
            if damping > 1e3 {
                break;
            }
        }
    }
    Err(err("The constraints conflict or could not be solved. Adjust the value, release a rule or use a reference dimension."))
}
