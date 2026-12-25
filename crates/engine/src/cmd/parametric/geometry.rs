use super::{Part, Pick, Result, err};
use craft_geom::{
    Point, Vec2,
    kurbo::{CubicBez, ParamCurve, ParamCurveNearest},
};
use vectorcraft_doc::{Document, LiveShape, NodeKind, dimension};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Shape {
    Pt,
    Line,
    Curve,
    Circle,
    Ellipse,
    Arc,
    Rect,
    Polygon,
}
#[derive(Clone)]
pub(super) struct Feature {
    pub shape: Shape,
    pub a: Point,
    pub b: Point,
    pub center: Point,
    pub x: f64,
    pub y: f64,
    pub axis: Vec2,
    pub spans: Vec<CubicBez>,
}
impl Feature {
    pub fn round(&self) -> bool {
        matches!(self.shape, Shape::Arc | Shape::Circle)
    }
    pub fn coordinates(&self) -> Vec<f64> {
        let mut fixed = vec![self.a.x, self.a.y, self.b.x, self.b.y, self.center.x, self.center.y, self.x, self.y];
        for c in &self.spans {
            for p in [c.p0, c.p1, c.p2, c.p3] {
                fixed.extend([p.x, p.y]);
            }
        }
        fixed
    }
    pub fn closest(&self, p: Point) -> Result<Point> {
        self.spans
            .iter()
            .map(|c| c.eval(c.nearest(p, 1e-6).t))
            .min_by(|x, y| x.distance(p).total_cmp(&y.distance(p)))
            .ok_or_else(|| err("Select a nonempty curve."))
    }
    pub fn spot(&self) -> Point {
        match self.shape {
            Shape::Pt => self.a,
            Shape::Line => self.a.midpoint(self.b),
            Shape::Arc | Shape::Curve => self.spans.get(self.spans.len() / 2).map_or(self.center, |s| s.eval(0.5)),
            _ => self.center,
        }
    }
}
pub fn location(doc: &Document, p: Pick) -> Option<Point> {
    Some(read(doc, p).ok()?.spot())
}
fn missing() -> super::EngineError {
    err("Select an editable vector path, line or live shape.")
}
pub(super) fn topology(doc: &Document, p: Pick) -> Result<usize> {
    let node = doc.node(p.node).ok_or_else(missing)?;
    let sub = node.path_data().and_then(|p0| p0.subpaths.get(p.sub)).ok_or_else(missing)?;
    Ok(2 * sub.anchors.len() + usize::from(sub.closed))
}
pub(super) fn read(doc: &Document, p: Pick) -> Result<Feature> {
    read_spans(doc, p, 1)
}

pub(super) fn read_spans(doc: &Document, p: Pick, spans: usize) -> Result<Feature> {
    let node = doc.node(p.node).ok_or_else(missing)?;
    let NodeKind::Path { path, live, .. } = &node.kind else { return Err(missing()) };
    let sub = path.subpaths.get(p.sub).ok_or_else(missing)?;
    let at = |i: usize| sub.anchors.get(i).map(|a| a.p).ok_or_else(missing);
    let mut g = Feature { shape: Shape::Pt, a: at(0)?, b: at(0)?, center: at(0)?, x: 0., y: 0., axis: Vec2::new(1., 0.), spans: vec![] };
    if let Part::Anchor(i) = p.part {
        g.a = at(i)?;
        g.center = g.a;
        g.b = g.a;
        return Ok(g);
    }
    if p.part == Part::Center {
        g.a = live.as_deref().and_then(LiveShape::center).ok_or_else(missing)?;
        g.b = g.a;
        g.center = g.a;
        return Ok(g);
    }
    let count = sub.segment_count();
    if count == 0 && p.part == Part::Object {
        return Ok(g);
    }
    let range = match p.part {
        Part::Segment(i) if (1..=512).contains(&spans) && spans <= count.saturating_sub(i) => i..i + spans,
        Part::Object if path.subpaths.len() == 1 && count <= 512 => 0..count,
        _ => return Err(err("Choose an individual segment on a compound or complex path.")),
    };
    let start = range.start;
    let one = range.len() == 1;
    g.spans = range.map(|i| sub.segment(i)).collect();
    g.a = g.spans[0].p0;
    g.b = g.spans.last().ok_or_else(missing)?.p3;
    g.center = g.a.midpoint(g.b);
    g.shape = if one && sub.segment_is_line(start) { Shape::Line } else { Shape::Curve };
    if p.part == Part::Object
        && let Some(live) = live.as_deref()
    {
        match live {
            LiveShape::Ellipse { w, h, xf, .. } | LiveShape::Rectangle { w, h, xf, .. } => {
                let [a, b, c, d, ..] = xf.as_coeffs();
                let u = Vec2::new(a, b);
                let v = Vec2::new(c, d);
                if u.hypot() < 1e-9 || v.hypot() < 1e-9 || u.dot(v).abs() > 1e-6 * u.hypot() * v.hypot() {
                    return Err(err("Use the individual edges of a sheared shape."));
                }
                g.axis = u / u.hypot();
                g.center = live.center().ok_or_else(missing)?;
                g.x = w * u.hypot();
                g.y = h * v.hypot();
                if let LiveShape::Ellipse { pie, .. } = live {
                    g.x *= 0.5;
                    g.y *= 0.5;
                    g.shape = if (g.x - g.y).abs() < 1e-6 {
                        if (pie.1 - pie.0).abs() % 360.0 < 1e-7 { Shape::Circle } else { Shape::Arc }
                    } else {
                        Shape::Ellipse
                    };
                } else {
                    g.shape = Shape::Rect
                }
                return Ok(g);
            }
            LiveShape::Polygon { .. } => {
                g.shape = Shape::Polygon;
                g.center = live.center().ok_or_else(missing)?;
                g.x = live.polygon_radius().ok_or_else(missing)?;
                return Ok(g);
            }
            LiveShape::Line { .. } => return Ok(g),
            _ => {}
        }
    }
    if p.part == Part::Object
        && let Some((center, r)) = dimension::circle(doc, p.node)
    {
        g.shape = Shape::Circle;
        g.center = center;
        g.x = r;
        g.y = r;
    } else if g.shape == Shape::Curve
        && !sub.closed
        && let Some((center, r)) = dimension::arc(doc, &dimension::SegmentRef { node: p.node, subpath: p.sub, segment: start })
        && g.spans.iter().all(|s| (center.distance(s.p3) - r).abs() < 1e-4 * r && (center.distance(s.eval(0.5)) - r).abs() < 1e-4 * r)
    {
        g.shape = Shape::Arc;
        g.center = center;
        g.x = r;
        g.y = r;
    }
    Ok(g)
}

/// Pick a second target without changing the selection the command started from.
/// A point near a stroke wins only for commands expecting a point.
pub fn hit(doc: &Document, at: Point, tol: f64, prefer_point: bool, skip: &[Pick]) -> Option<Pick> {
    let mut best = None;
    let mut gap = tol;
    let editable = doc.editable();
    doc.walk(|node| {
        let Some(path) = node.path_data() else { return };
        if !editable(node.id) {
            return;
        }
        let mut consider = |p: Pick, d: f64| {
            if d <= gap && !skip.contains(&p) && !skip.iter().any(|q| q.node == p.node && q.part == Part::Object && p.part == Part::Object) {
                gap = d;
                best = Some(p)
            }
        };
        for (sub, sp) in path.subpaths.iter().enumerate() {
            let pick = Pick { node: node.id, sub, part: Part::Object };
            if prefer_point {
                for (i, a) in sp.anchors.iter().enumerate() {
                    consider(Pick { part: Part::Anchor(i), ..pick }, a.p.distance(at) * 0.75);
                }
                if let NodeKind::Path { live: Some(live), .. } = &node.kind
                    && let Some(c) = live.center()
                {
                    consider(Pick { part: Part::Center, ..pick }, c.distance(at) * 0.75);
                }
                continue;
            }
            for i in 0..sp.segment_count() {
                let c = sp.segment(i);
                let d = c.nearest(at, 1e-4).distance_sq.sqrt();
                let part = if sp.segment_count() > 1 && sp.segment_is_line(i) || path.subpaths.len() > 1 { Part::Segment(i) } else { Part::Object };
                consider(Pick { part, ..pick }, d);
            }
        }
    });
    best
}
