//! Suggestions keep their document coordinates and target through the Pen
//! preview. Only an exact, valid relation on the final geometry is stored.
use super::{Document, Kind, NodeId, Part, Pick, Point, Result, Rule, Shape, Sketch, allowed, features, geometry, read, solve};
use Kind::*;
use craft_geom::{
    Affine, Vec2,
    kurbo::{ParamCurve, ParamCurveNearest},
};
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, NodeKind};
use vectorcraft_tools::pen::Suggestion;

#[derive(Clone, Copy)]
struct Candidate {
    at: Point,
    kind: Kind,
    target: Option<Pick>,
    score: f64,
}

fn prefer(best: &mut Option<Candidate>, next: Candidate) {
    if best.is_none_or(|old| next.score < old.score) {
        *best = Some(next);
    }
}

fn aligned(start: Point, cursor: Point, axis: Vec2, tol: f64) -> Option<Point> {
    let d = cursor - start;
    let length = axis.hypot();
    if d.hypot() < 2.0 * tol || length < 1e-7 {
        return None;
    }
    let u = axis / length;
    let gap = d.cross(u).abs();
    (gap <= tol && gap <= d.hypot() * 0.05234).then(|| if gap < 1e-9 { cursor } else { start + u * d.dot(u) })
}

pub(crate) fn suggest(doc: &Document, path: Option<(NodeId, usize)>, mut at: Point, tol: f64) -> Option<Suggestion> {
    if tol <= 0. || !tol.is_finite() {
        return None;
    }
    let sub = path.and_then(|(id, si)| doc.node(id)?.path_data()?.subpaths.get(si));
    let last = sub.and_then(|s| s.anchors.last());
    if last.is_some_and(|p| p.p.distance(at) <= tol) {
        return None;
    }
    let closing = sub.and_then(|s| s.anchors.first()).filter(|a| a.p.distance(at) <= tol);
    if let Some(first) = closing {
        at = first.p
    }
    let start = last.filter(|a| a.h_out == a.p).map(|a| a.p);
    let mut best = None;
    // Keep the closing anchor fixed. Closing can record an exact direction.
    let angle_tol = if closing.is_some() { 1e-7 } else { tol };
    if let Some(origin) = start {
        for (axis, kind) in [(Vec2::new(1., 0.), Horizontal), (Vec2::new(0., 1.), Vertical)] {
            if let Some(point) = aligned(origin, at, axis, angle_tol) {
                prefer(&mut best, Candidate { at: point, kind, target: None, score: 3. + at.distance(point) / tol });
            }
        }
    }
    let editable = doc.editable();
    doc.walk(|node| {
        let Some(pd) = node.path_data() else { return };
        if !editable(node.id) {
            return;
        }
        let this_path = path.is_some_and(|(id, _)| id == node.id);
        let object = Pick::object(node.id);
        let mut point_candidate = |point: Point, kind: Kind, target: Pick, priority: f64| {
            let gap = point.distance(at);
            if gap <= tol && closing.is_none() && last.is_none_or(|p| p.p.distance(point) > tol) {
                prefer(&mut best, Candidate { at: point, kind, target: Some(target), score: priority + gap / tol });
            }
        };
        if let NodeKind::Path { live: Some(live), .. } = &node.kind
            && let Some(center) = live.center()
        {
            point_candidate(center, Coincident, Pick { part: Part::Center, ..object }, 0.);
            if matches!(**live, LiveShape::Ellipse { .. })
                && let Ok(shape) = read(doc, object)
            {
                let v = at - center;
                let u = shape.axis;
                let normal = Vec2::new(-u.y, u.x);
                let local = Vec2::new(v.dot(u) / shape.x, v.dot(normal) / shape.y);
                if local.hypot() > 1e-9 && matches!(shape.shape, Shape::Circle | Shape::Ellipse) {
                    let t = local / local.hypot();
                    let edge = center + u * (t.x * shape.x) + normal * (t.y * shape.y);
                    let kind = if shape.round() { PointOnCircle } else { PointOnEllipse };
                    point_candidate(edge, kind, object, 1.);
                }
                if shape.shape == Shape::Circle
                    && let Some(origin) = start
                {
                    let r = shape.x;
                    let d = center - origin;
                    let n = d.hypot2();
                    if n >= r * r && n > 1e-9 {
                        let tangent = Vec2::new(-d.y, d.x) * (r / n);
                        let along = d * ((n - r * r).sqrt() / n);
                        for axis in [along + tangent, along - tangent] {
                            if let Some(point) = aligned(origin, at, axis, angle_tol) {
                                let foot = d.dot(axis);
                                if foot >= -tol && foot <= (point - origin).dot(axis) + tol {
                                    prefer(
                                        &mut best,
                                        Candidate { at: point, kind: Tangent, target: Some(object), score: 2. + at.distance(point) / tol },
                                    );
                                }
                            }
                        }
                    }
                }
                return;
            }
        }
        for (si, sp) in pd.subpaths.iter().enumerate() {
            let base = Pick { sub: si, ..object };
            if !this_path && closing.is_none() {
                for (i, a) in sp.anchors.iter().enumerate() {
                    let gap = at.distance(a.p);
                    if gap <= tol && (sp.closed || (i != 0 && i + 1 != sp.anchors.len())) {
                        prefer(
                            &mut best,
                            Candidate { at: a.p, kind: Coincident, target: Some(Pick { part: Part::Anchor(i), ..base }), score: gap / tol },
                        );
                    }
                }
            }
            for i in 0..sp.segment_count() {
                let c = sp.segment(i);
                let segment = Pick { part: Part::Segment(i), ..base };
                let target = Some(segment);
                if sp.segment_is_line(i) {
                    let v = c.p3 - c.p0;
                    let len = v.hypot();
                    if len < 1e-7 {
                        continue;
                    }
                    let u = v / len;
                    let t = (at - c.p0).dot(u);
                    let foot = c.p0 + u * t;
                    if !this_path && closing.is_none() && t > tol && t < len - tol {
                        let mid = c.p0.midpoint(c.p3);
                        if at.distance(mid) <= tol {
                            prefer(&mut best, Candidate { at: mid, kind: Midpoint, target, score: at.distance(mid) / tol });
                        } else if at.distance(foot) <= tol {
                            prefer(&mut best, Candidate { at: foot, kind: Coincident, target, score: 1. + at.distance(foot) / tol });
                        }
                    }
                    if let Some(origin) = start {
                        let distance =
                            at.distance(c.p0 + u * t.clamp(0., len)).min(origin.distance(c.p0 + u * (origin - c.p0).dot(u).clamp(0., len)));
                        if !this_path && distance > tol * 72. {
                            continue;
                        }
                        for (axis, kind) in [(u, Parallel), (Vec2::new(-u.y, u.x), Perpendicular)] {
                            if let Some(point) = aligned(origin, at, axis, angle_tol) {
                                if kind == Parallel && (origin - c.p0).cross(u).abs() < tol {
                                    continue;
                                }
                                prefer(
                                    &mut best,
                                    Candidate { at: point, kind, target, score: 4. + at.distance(point) / tol + 0.001 * distance / tol },
                                );
                            }
                        }
                    }
                } else if !this_path && closing.is_none() {
                    let pts = [c.p0, c.p1, c.p2, c.p3];
                    if pts.iter().all(|p| p.x < at.x - tol)
                        || pts.iter().all(|p| p.x > at.x + tol)
                        || pts.iter().all(|p| p.y < at.y - tol)
                        || pts.iter().all(|p| p.y > at.y + tol)
                    {
                        continue;
                    }
                    let nearest = c.nearest(at, 1e-6);
                    let point = c.eval(nearest.t);
                    if point.distance(at) <= tol
                        && point.distance(c.p0) > tol
                        && point.distance(c.p3) > tol
                        && let Some(hit) = curve_candidate(doc, segment, point, at, tol)
                    {
                        prefer(&mut best, hit);
                    }
                }
            }
        }
    });
    let c = best?;
    Some(Suggestion { at: c.at, label: c.kind.label(), relation: json!({"kind":c.kind,"target":c.target}), on_point: point_kind(c.kind) })
}

fn curve_candidate(doc: &Document, target: Pick, point: Point, at: Point, tol: f64) -> Option<Candidate> {
    let edge = read(doc, target).ok()?;
    // Circular arcs are drawn as cubics. Snap to the solver's exact radius
    // even between the endpoints and midpoint of the approximating curve.
    let (point, kind) = if edge.round() {
        let radius = point - edge.center;
        if radius.hypot() < 1e-9 {
            return None;
        }
        (edge.center + radius.normalize() * edge.x, PointOnCircle)
    } else {
        (point, PointOnSpline)
    };
    let gap = point.distance(at);
    (gap <= tol).then_some(Candidate { at: point, kind, target: Some(target), score: 1. + gap / tol })
}

fn point_kind(kind: Kind) -> bool {
    matches!(kind, Coincident | Midpoint | PointOnCircle | PointOnEllipse | PointOnSpline)
}

// The new pick is derived from the actual edit, never from a caller-supplied index.
fn candidate(doc: &Document, id: NodeId, sub: usize, hint: &Value) -> Option<Rule> {
    let kind: Kind = serde_json::from_value(hint.get("kind")?.clone()).ok()?;
    let path = doc.node(id)?.path_data()?.subpaths.get(sub)?;
    let part = if point_kind(kind) && !path.closed {
        Part::Anchor(path.anchors.len().checked_sub(1)?)
    } else if matches!(kind, Horizontal | Vertical | Parallel | Perpendicular | Tangent) {
        Part::Segment(path.segment_count().checked_sub(1)?)
    } else {
        return None;
    };
    let mut picks = vec![Pick { node: id, sub, part }];
    if let Some(target) = serde_json::from_value::<Option<Pick>>(hint.get("target")?.clone()).ok()? {
        if target == picks[0] || !doc.is_editable(target.node) {
            return None;
        }
        picks.push(target)
    }
    let g = features(doc, &picks).ok()?;
    if !allowed(kind, &g) {
        return None;
    }
    let topology = picks.iter().map(|p| geometry::topology(doc, *p)).collect::<Result<Vec<_>>>().ok()?;
    let rule =
        Rule { kind, picks, topology, turned: 0, expression: String::new(), reference: false, dimension_id: None, fixed: vec![], offset: [0.; 2] };
    let mut errors = vec![];
    solve::residual(&rule, &g, 0., &mut errors).ok()?;
    errors.iter().all(|x| x.abs() < 1e-6).then_some(rule)
}

// Keep references attached to the same physical features when the Pen
// continues from the first endpoint or joins a second path.
fn reverse_part(part: Part, stamp: usize, fixed_spans: usize) -> Part {
    let n = stamp / 2;
    // The last segment of a fixed run becomes its first.
    let part = match part {
        Part::Segment(i) if fixed_spans > 1 => Part::Segment(i.saturating_add(fixed_spans - 1)),
        _ => part,
    };
    match part {
        Part::Anchor(i) if i < n => Part::Anchor(n - 1 - i),
        Part::Segment(i) if stamp % 2 == 1 && i < n && n >= 2 => Part::Segment((2 * n - 2 - i) % n),
        Part::Segment(i) if i < n.saturating_sub(1) => Part::Segment(n - 2 - i),
        _ => part,
    }
}

// A reversal exchanges both ends of every cubic, including its handles. In a
// closed contour the closing span stays last. Check against the saved target
// before refreshing derived data (a live shape may now be a plain path).
fn reverse_fixed(doc: &Document, pick: Pick, stamp: usize, fixed: &mut Vec<f64>, spans: usize) -> Result<()> {
    let feature = geometry::read_spans(doc, pick, spans)?;
    let mut coords = feature.coordinates();
    let stale = || super::err("Release Fix before changing the fixed path.");
    if fixed.len() != coords.len() {
        return Err(stale());
    }
    // Feature::coordinates stores the derived header, then four (x,y) pairs per span.
    let spans = &mut fixed[8..];
    if spans.is_empty() {
        return Ok(());
    }
    spans.as_chunks_mut::<2>().0.reverse();
    if pick.part == Part::Object && stamp % 2 == 1 {
        spans.rotate_left(8);
    }
    if spans.iter().zip(&coords[8..]).any(|(a, b)| (a - b).abs() > 1e-6) {
        return Err(stale());
    }
    coords[8..].copy_from_slice(spans);
    *fixed = coords;
    Ok(())
}

fn remap(doc: &mut Document, mut visit: impl FnMut(&mut Pick, &mut usize, usize) -> Result<bool>) -> Result<()> {
    if !Sketch::present(doc) {
        return Ok(());
    }
    let Ok(mut sketch) = Sketch::load(doc) else { return Ok(()) };
    let mut changed = false;
    for r in &mut sketch.rules {
        let spans = r.fixed_spans();
        let directed = r.kind == Angle || (matches!(r.kind, DistanceX | DistanceY) && r.picks.len() == 1);
        for (i, (pick, stamp)) in r.picks.iter_mut().zip(&mut r.topology).enumerate() {
            let before = (*pick, *stamp);
            let turn = visit(pick, stamp, spans)?;
            if turn && matches!(pick.part, Part::Object | Part::Segment(_)) {
                if r.kind == Fix {
                    reverse_fixed(doc, *pick, *stamp, &mut r.fixed, spans)?;
                    changed = true;
                } else if directed {
                    r.turned ^= 1 << i;
                    changed = true;
                }
            }
            changed |= before != (*pick, *stamp);
        }
    }
    if !changed {
        return Ok(());
    }
    solve::apply(doc, &sketch, &sketch.values()?, None, None)?;
    sketch.save(doc)
}
pub(crate) fn reversed(doc: &mut Document, turned: &std::collections::BTreeMap<NodeId, Vec<bool>>) -> Result<()> {
    remap(doc, |p, stamp, spans| {
        let turn = turned.get(&p.node).and_then(|flip| flip.get(p.sub)) == Some(&true);
        if turn {
            p.part = reverse_part(p.part, *stamp, spans)
        }
        Ok(turn)
    })
}
pub(crate) fn joined(
    doc: &mut Document,
    (a, sa, ra): (NodeId, usize, bool),
    (b, sb, rb): (NodeId, usize, bool),
    offset: usize,
    counts: [usize; 2],
) -> Result<()> {
    if !Sketch::present(doc) {
        return Ok(());
    }
    let joined_sub = sa - usize::from(a == b && sb < sa);
    let joined_stamp = geometry::topology(doc, Pick { node: a, sub: joined_sub, part: Part::Object })?;
    remap(doc, |p, stamp, spans| {
        let (turn, shift, count) = if (p.node, p.sub) == (a, sa) {
            (ra, 0, counts[0])
        } else if (p.node, p.sub) == (b, sb) {
            (rb, offset, counts[1])
        } else {
            if p.node == b && p.sub > sb {
                p.sub -= 1;
            }
            return Ok(false);
        };
        if *stamp != count * 2 {
            return Err(super::err("Remove the stale rule before joining these paths."));
        }
        let part = if p.part == Part::Object && (*stamp == 4 || spans > 1 && spans == count.saturating_sub(1)) { Part::Segment(0) } else { p.part };
        p.part = match if turn { reverse_part(part, *stamp, spans) } else { part } {
            Part::Anchor(i) if i < count => Part::Anchor(i + shift),
            Part::Segment(i) if i < count.saturating_sub(1) => Part::Segment(i + shift),
            _ => return Err(super::err("Release the whole-path relation before joining these paths.")),
        };
        *stamp = joined_stamp;
        p.node = a;
        p.sub = joined_sub;
        Ok(turn)
    })
}

// During a join, a blend key and its saved Fix targets must move together
// into the retained path's coordinates. Undo the temporary transform only
// for picks that still belong to the source node after the join.
pub(crate) fn join_frame(doc: &mut Document, transforms: &[(NodeId, Affine)], restore: bool) -> Result<()> {
    if transforms.is_empty() || !Sketch::present(doc) {
        return Ok(());
    }
    let Ok(mut sketch) = Sketch::load(doc) else { return Ok(()) };
    let mut changed = false;
    for rule in &mut sketch.rules {
        if rule.kind != Fix {
            continue;
        }
        let [p] = rule.picks.as_slice() else { continue };
        let Some(&(_, m)) = transforms.iter().find(|(id, _)| *id == p.node) else { continue };
        let m = if restore { m.inverse() } else { m };
        // Endpoints and center, followed by two scalar sizes, then cubic points.
        for (i, [x, y]) in rule.fixed.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            if i != 3 {
                let pt = m * Point::new(*x, *y);
                (*x, *y) = (pt.x, pt.y);
            }
        }
        changed = true;
    }
    if changed {
        sketch.save(doc)?;
    }
    Ok(())
}

/// Closing with Join can remove the duplicate endpoint. In that case the
/// last segment becomes the closing edge and keeps the same index.
pub(crate) fn closed(doc: &mut Document, id: NodeId, sub: usize, count: usize) -> Result<()> {
    if !Sketch::present(doc) {
        return Ok(());
    }
    let next = geometry::topology(doc, Pick { node: id, sub, part: Part::Object })?;
    remap(doc, |p, stamp, spans| {
        if (p.node, p.sub) != (id, sub) {
            return Ok(false);
        }
        if *stamp != 2 * count {
            return Err(super::err("Remove the stale rule before closing this path."));
        }
        p.part = match p.part {
            Part::Anchor(i) if i == next / 2 && i < count => Part::Anchor(0),
            Part::Object if count == 1 => Part::Anchor(0),
            Part::Object if count == 2 || spans > 0 && spans == count.saturating_sub(1) => Part::Segment(0),
            Part::Object => return Err(super::err("Release the whole-path relation before closing this path.")),
            other => other,
        };
        *stamp = next;
        Ok(false)
    })
}

/// Called inside the path edit. An append or close preserves all old segment
/// and anchor indices. Other topology changes keep the normal solver guards.
pub(crate) fn placed(doc: &mut Document, id: NodeId, sub: usize, hint: Option<&Value>) -> Result<()> {
    if hint.is_none() && !Sketch::present(doc) {
        return Ok(());
    }
    let Ok(mut sketch) = Sketch::load(doc) else { return Ok(()) };
    let mut changed = false;
    for rule in &mut sketch.rules {
        for (p, stamp) in rule.picks.iter_mut().zip(&mut rule.topology) {
            if p.node != id || p.sub != sub {
                continue;
            }
            let next = geometry::topology(doc, *p)?;
            if *stamp == next {
                continue;
            }
            if *stamp % 2 == 0 && matches!(next.checked_sub(*stamp), Some(1 | 2)) {
                if p.part == Part::Object {
                    p.part = match *stamp {
                        2 => Part::Anchor(0),
                        4 => Part::Segment(0),
                        _ => Part::Object,
                    };
                }
                if matches!(p.part, Part::Anchor(_) | Part::Segment(_)) {
                    *stamp = next;
                    changed = true;
                }
            }
        }
    }
    if let Some(rule) = hint.and_then(|h| candidate(doc, id, sub, h))
        && sketch.rules.len() < 256
    {
        sketch.rules.push(rule);
        changed = true;
    }
    if changed {
        solve::apply(doc, &sketch, &sketch.values()?, None, None)?;
        sketch.save(doc)?;
    }
    Ok(())
}
