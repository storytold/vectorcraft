//! Non-interactive editing layer. Highlight counterparts by rule index,
//! since several unrelated pairs may share the same constraint kind.
use super::{CanvasSpace, Document, Part, Perpendicular, Pick, Pos2, Rect, Sketch, Ui, icons, model, vec2};
use egui::{Color32, Stroke};
use model::display;
struct Badge {
    rule: usize,
    center: Pos2,
    anchor: Pos2,
}

fn corner(segments: [(Pos2, Pos2); 2]) -> Option<(Pos2, egui::Vec2)> {
    let [(a, b), (c, d)] = segments;
    for (origin, first) in [(a, b), (b, a)] {
        for (joint, second) in [(c, d), (d, c)] {
            if origin.distance(joint) < 1.5 && origin.distance(first) > 1. && joint.distance(second) > 1. {
                let u = (first - origin).normalized();
                let v = (second - joint).normalized();
                return Some((origin, (u + v).normalized()));
            }
        }
    }
    None
}

fn positions(space: &CanvasSpace, doc: &Document, sketch: &Sketch, picks: &[Pick], labels: &[(Rect, usize)], hover: Option<Pos2>) -> Vec<Badge> {
    let mut out = Vec::<Badge>::new();
    let busy = sketch.rules.len() > 16;
    let bounds = space.view.rect;
    let screen = |p| space.view.to_screen(p);
    for (rule, r) in sketch.rules.iter().enumerate() {
        if r.kind.dimension() || !r.matches_topology(doc) || r.picks.iter().any(|p| !doc.is_visible(p.node)) {
            continue;
        }
        let matches =
            r.picks.iter().any(|p| picks.iter().any(|sel| sel.node == p.node && (sel == p || sel.part == Part::Object || p.part == Part::Object)));
        if busy
            && !matches
            && !hover.is_some_and(|h| r.picks.iter().any(|&p| model::location(doc, p).is_some_and(|pos| screen(pos).distance(h) < 52.)))
        {
            continue;
        }
        let shared = if let (Perpendicular, [a, b]) = (r.kind, r.picks.as_slice()) {
            let segment = |p| display::segment(doc, p).map(|(a, b)| (screen(a), screen(b)));
            segment(*a).zip(segment(*b)).and_then(|(s, t)| corner([s, t]))
        } else {
            None
        };
        for &p in &r.picks {
            if shared.is_some() && out.last().is_some_and(|b| b.rule == rule) {
                break;
            }
            let Some(anchor) = shared.map(|(pos, _)| pos).or_else(|| model::location(doc, p).map(screen)) else { continue };
            if !bounds.expand(20.).contains(anchor) || out.iter().any(|b| b.rule == rule && b.anchor.distance(anchor) < 2.) {
                continue;
            }
            let endpoints = display::segment(doc, p).map(|(a, b)| (screen(a), screen(b)));
            let mut normal = endpoints
                .map(|(a, b)| {
                    let u = (b - a).normalized();
                    vec2(u.y, -u.x)
                })
                .unwrap_or(vec2(0., -1.));
            if let Some((_, bisector)) = shared {
                normal = bisector * 1.5;
            }
            if normal.length_sq() < 0.1 {
                normal = vec2(0., -1.);
            }
            let tangent = vec2(-normal.y, normal.x).normalized();
            let mut chosen = None;
            for offset in [0., 23., -23., 46., -46.] {
                for side in [1., -1.] {
                    let c = anchor + normal * side * 18. + tangent * offset;
                    let rect = Rect::from_center_size(c, vec2(22., 22.));
                    if bounds.contains_rect(rect)
                        && !labels.iter().any(|(r, _)| r.expand(2.).intersects(rect))
                        && !out.iter().any(|b| rect.expand(10.).contains(b.center))
                    {
                        chosen = Some(c);
                        break;
                    }
                }
                if chosen.is_some() {
                    break;
                }
            }
            if let Some(center) = chosen {
                out.push(Badge { rule, center, anchor })
            }
        }
        if out.len() >= 96 {
            break;
        }
    }
    out
}

#[test]
fn perpendicular_marker_follows_the_shared_corner_after_rotation() {
    let origin = egui::pos2(230., 170.);
    for angle in [0., -0.39, 1.15, 3.12] {
        let u = egui::Vec2::angled(angle);
        let v = vec2(-u.y, u.x);
        let p = origin + u * 180.;
        let q = origin + v * 120.;
        let (point, offset) = corner([(p, origin), (origin, q)]).unwrap();
        assert_eq!(point, origin);
        assert!(offset.dot(u) > 0.7 && offset.dot(v) > 0.7);
        assert!(corner([(p, origin), (q, q + v * 10.)]).is_none());
    }
}

pub(super) fn show(ui: &Ui, space: &CanvasSpace, doc: &Document, sketch: &Sketch, picks: &[Pick], labels: &[(Rect, usize)]) {
    let bounds = space.view.rect;
    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|&p| bounds.contains(p) && ui.ctx().layer_id_at(p).is_none_or(|id| id == ui.layer_id()));
    let marks = positions(space, doc, sketch, picks, labels, hover);
    let hit = hover.and_then(|pos| marks.iter().find(|b| b.center.distance(pos) <= 11.));
    let painter = ui.painter().with_clip_rect(bounds);
    let red = Color32::from_rgb(186, 46, 38);
    if let Some(active) = hit {
        let highlight = Color32::from_rgb(0, 151, 101);
        for &pick in &sketch.rules[active.rule].picks {
            if let Some((a, end)) = display::segment(doc, pick) {
                painter.line_segment([space.view.to_screen(a), space.view.to_screen(end)], Stroke::new(2.8, highlight));
            } else if let Some(pt) = model::location(doc, pick) {
                painter.circle(space.view.to_screen(pt), 4., highlight, Stroke::new(1., Color32::WHITE));
            }
        }
    }
    for b in &marks {
        let hot = hit.is_some_and(|h| h.rule == b.rule);
        let (fill, ink, rim) = if hot {
            (red, Color32::WHITE, Color32::WHITE)
        } else {
            (Color32::from_rgb(246, 249, 252), Color32::from_rgb(41, 65, 93), Color32::from_rgb(145, 161, 179))
        };
        let rect = Rect::from_center_size(b.center, vec2(20., 20.));
        painter.rect(rect, 4., fill, Stroke::new(1., rim), egui::StrokeKind::Inside);
        icons::symbol(&painter, b.center, 15., ink, Some(sketch.rules[b.rule].kind));
    }
    if let Some(b) = hit {
        let name = sketch.rules[b.rule].kind.label();
        let galley = painter.layout_no_wrap(tl!(name).to_string(), egui::TextStyle::Button.resolve(ui.style()), Color32::WHITE);
        let size = galley.size() + vec2(14., 8.);
        let c = b.center + vec2(0., if b.center.y < bounds.top() + 50. { 31. } else { -31. });
        let rect = Rect::from_center_size(bounds.shrink2(size.min(bounds.size()) * 0.5).clamp(c), size);
        painter.rect_filled(rect, 5., Color32::from_rgb(34, 42, 53));
        painter.galley(rect.min + vec2(7., 4.), galley, Color32::WHITE);
    }
}
