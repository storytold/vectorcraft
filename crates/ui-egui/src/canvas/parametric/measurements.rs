//! Dimension marks live only in the editor. Projection and extension lines
//! move with the text. The ends that are measured stay on the geometry.
use super::{CanvasSpace, DistanceToLine, Document, DoubledDistance, Kind, Pick, Pos2, ProfileFirst, ProfileSecond, Rect, model, vec2};
use egui::{Color32, Painter, Stroke};
use model::display::Guide;

pub(super) const INK: Color32 = Color32::from_rgb(21, 31, 42);

/// Transparent annotation with a fine light keyline on dark fills.
pub(super) fn number(p: &Painter, center: Pos2, galley: std::sync::Arc<egui::Galley>) {
    let pos = center - galley.size() * 0.5;
    for d in [vec2(-1., 0.), vec2(1., 0.), vec2(0., -1.), vec2(0., 1.), vec2(-0.7, -0.7), vec2(0.7, 0.7), vec2(-0.7, 0.7), vec2(0.7, -0.7)] {
        p.galley_with_override_text_color(pos + d, galley.clone(), Color32::from_white_alpha(226));
    }
    p.galley_with_override_text_color(pos, galley, INK);
}

// Cut the measurement stroke at the text bounds, leaving the artwork visible.
fn cutout(a: Pos2, b: Pos2, rect: Rect) -> Option<(f32, f32)> {
    let mut lo = 0f32;
    let mut hi = 1f32;
    let d = b - a;
    for (p, v, min, max) in [(a.x, d.x, rect.min.x, rect.max.x), (a.y, d.y, rect.min.y, rect.max.y)] {
        if v.abs() < 1e-5 {
            if p < min || p > max {
                return None;
            }
            continue;
        }
        let t = (min - p) / v;
        let s = (max - p) / v;
        lo = lo.max(t.min(s));
        hi = hi.min(t.max(s));
        if lo >= hi {
            return None;
        }
    }
    Some((lo, hi))
}
#[test]
fn break_line_only_where_the_value_is_printed() {
    let a = egui::pos2(0., 0.);
    let b = egui::pos2(100., 100.);
    let r = Rect::from_center_size(egui::pos2(50., 50.), vec2(40., 20.));
    assert_eq!(cutout(a, b, r), Some((0.4, 0.6)));
    assert_eq!(cutout(b, a, r), Some((0.4, 0.6)));
    assert_eq!(cutout(a, egui::pos2(0., 100.), r), None);
    assert_eq!(cutout(r.left_center(), r.right_center(), r), Some((0., 1.)));
}

struct Pen<'a>(&'a Painter, Rect);
impl Pen<'_> {
    fn line(&self, a: Pos2, b: Pos2) {
        if !a.is_finite() || !b.is_finite() || a.distance(b) < 0.2 {
            return;
        }
        if let Some((lo, hi)) = cutout(a, b, self.1) {
            if lo > 0. {
                self.stroke(a, a.lerp(b, lo));
            }
            if hi < 1. {
                self.stroke(a.lerp(b, hi), b);
            }
        } else {
            self.stroke(a, b)
        }
    }
    fn stroke(&self, a: Pos2, b: Pos2) {
        for (w, c) in [(3., Color32::from_white_alpha(210)), (1.15, Color32::from_rgb(36, 56, 81))] {
            self.0.line_segment([a, b], Stroke::new(w, c));
        }
    }
    fn arrow(&self, tip: Pos2, tail: egui::Vec2) {
        let u = tail.normalized();
        let n = vec2(-u.y, u.x);
        let base = tip + u * 9.;
        self.0.add(egui::Shape::convex_polygon(
            vec![tip, base + n * 2.55, base - n * 2.55],
            Color32::from_rgb(35, 55, 79),
            Stroke::new(0.6, Color32::WHITE),
        ));
    }
    fn extension(&self, from: Pos2, to: Pos2) {
        let u = (to - from).normalized();
        if from.distance(to) > 4. {
            self.line(from + u * 3., to + u * 5.);
        }
    }
    fn span(&self, anchor: Pos2, a: Pos2, b: Pos2, axis: egui::Vec2) {
        let mut u = axis.normalized();
        if u.dot(b - a) < 0. {
            u = -u;
        }
        let x = anchor + u * u.dot(a - anchor);
        let y = anchor + u * u.dot(b - anchor);
        self.extension(a, x);
        self.extension(b, y);
        let pad = if x.distance(y) < 31. { 16. } else { 0. };
        self.line(x - u * pad, y + u * pad);
        if (anchor - x).dot(u) < 0. {
            self.line(anchor, x);
        }
        if (anchor - y).dot(u) > 0. {
            self.line(anchor, y);
        }
        if pad > 0. {
            u = -u;
        }
        self.arrow(x, u);
        self.arrow(y, -u);
    }
    fn angle(&self, a: Pos2, b: Pos2, c: Pos2, d: Pos2, at: Pos2) {
        let u = (b - a).normalized();
        let v = (d - c).normalized();
        let cross = u.x * v.y - u.y * v.x;
        if cross.abs() < 0.001 {
            self.line(a.lerp(b, 0.5), at);
            self.line(c.lerp(d, 0.5), at);
            return;
        }
        let delta = c - a;
        let origin = a + u * ((delta.x * v.y - delta.y * v.x) / cross);
        if !origin.is_finite() || origin.distance(at) > 8000. {
            self.line(a.lerp(b, 0.5), at);
            self.line(c.lerp(d, 0.5), at);
            return;
        }
        let radius = origin.distance(at).max(28.);
        let theta = cross.atan2(u.dot(v));
        let start = u.y.atan2(u.x);
        let pt = |t: f32| origin + egui::Vec2::angled(start + t * theta) * radius;
        for (s, e, f) in [(a, b, pt(0.)), (c, d, pt(1.))] {
            if (f - s).dot(f - e) > 0. {
                self.extension(if s.distance(f) < e.distance(f) { s } else { e }, f);
            }
        }
        let count = (radius * theta.abs() / 6.).ceil().clamp(6., 96.) as usize;
        let mut prev = pt(0.);
        for i in 1..=count {
            let next = pt(i as f32 / count as f32);
            self.line(prev, next);
            prev = next;
        }
        self.arrow(pt(0.), pt(0.05) - pt(0.));
        self.arrow(pt(1.), pt(0.95) - pt(1.));
        let t = (0..=count).map(|i| pt(i as f32 / count as f32)).min_by(|x, y| x.distance(at).total_cmp(&y.distance(at)));
        if let Some(t) = t
            && t.distance(at) > 6.
        {
            self.line(t, at);
        }
    }
}

pub(super) fn paint(p: &Painter, space: &CanvasSpace, doc: &Document, kind: Kind, picks: &[Pick], anchor: Pos2, rect: Rect) {
    let at = rect.center();
    let pen = Pen(p, rect);
    let screen = |p| space.view.to_screen(p);
    match model::display::guide(doc, kind, picks) {
        Some(Guide::Linear { a, b, axis }) => pen.span(at, screen(a), screen(b), screen(a + axis * 100.) - screen(a)),
        Some(Guide::Radial { center, radius, diameter }) => {
            let c = screen(center);
            let r = c.distance(screen(center + craft_geom::Vec2::new(radius, 0.)));
            let u = if c.distance(at) > 1. { (at - c).normalized() } else { vec2(1., 0.) };
            let edge = c + u * r;
            let from = if diameter { c - u * r } else { c };
            pen.line(from, edge);
            if c.distance(at) > r {
                pen.line(edge, at);
            }
            pen.arrow(edge, -u);
            if diameter {
                pen.arrow(from, u);
            } else {
                pen.line(c - vec2(4., 0.), c + vec2(4., 0.));
                pen.line(c - vec2(0., 4.), c + vec2(0., 4.));
            }
        }
        Some(Guide::Angular { a, b, c, d }) => pen.angle(screen(a), screen(b), screen(c), screen(d), at),
        Some(Guide::Along { at: p0 }) => {
            let x = screen(p0);
            pen.line(x, at);
            pen.arrow(x, at - x);
        }
        None => pen.line(anchor, at),
    }
}
pub(super) fn default_center(space: &CanvasSpace, doc: &Document, r: &model::Rule, anchor: Pos2) -> Pos2 {
    let screen = |p| space.view.to_screen(p);
    if let Some(Guide::Linear { a, b, axis }) = model::display::guide(doc, r.kind, &r.picks) {
        let v = (screen(a + axis * 100.) - screen(a)).normalized();
        let n = vec2(v.y, -v.x);
        let a = screen(a);
        let b = screen(b);
        if r.kind == DistanceToLine || r.kind == DoubledDistance {
            let mid = a.lerp(b, 0.5);
            return if a.distance(b) < 84. { mid + n * 46. + v * (a.distance(b) / 2. + 54.) } else { mid };
        }
        let mid = a.lerp(b, 0.5);
        let mut center = mid + n * (0.5 * (b - a).dot(n).abs() + 38.);
        if (a - b).dot(v).abs() < 82. {
            center += v * ((a - b).dot(v).abs() / 2. + 53.);
        }
        if matches!(r.kind, ProfileFirst | ProfileSecond)
            && matches!(r.kind.title(doc, &r.picks), "Width" | "Height")
            && let Some(rect) = doc.node(r.picks[0].node).and_then(|node| node.geometric_bounds())
        {
            let reach = [
                rect.origin(),
                craft_geom::Point::new(rect.x1, rect.y0),
                craft_geom::Point::new(rect.x0, rect.y1),
                craft_geom::Point::new(rect.x1, rect.y1),
            ]
            .into_iter()
            .map(|pt| (screen(pt) - anchor).dot(n))
            .fold(0.0f32, f32::max);
            center += n * reach;
        }
        if space.view.rect.shrink2(vec2(45., 16.)).contains(center) {
            return center;
        }
        let other = center - n * (2. * (center - mid).dot(n));
        if space.view.rect.shrink2(vec2(45., 16.)).contains(other) {
            return other;
        }
    }
    anchor - vec2(0., 28.)
}
