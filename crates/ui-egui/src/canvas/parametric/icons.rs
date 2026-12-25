//! Shared by the relation wheel, Properties and the constraint marks on the canvas.
//! Coordinates are in a 20 x 20 point icon grid.
use super::{Kind, Pos2, Rect, vec2};
use Kind::*;
use craft::ui::contract::{MemoKey, MemoProps};
use craft::ui::primitives::Glyph;
use craft::ui::style::UiTokens;
use egui::{Color32, Painter, Stroke};

/// Let the standard icon button own layout, interaction and the current theme ink.
pub(crate) struct RelationGlyph(pub(crate) Kind);

impl MemoProps for RelationGlyph {
    fn key(&self, key: &mut MemoKey) {
        key.feed_hash(&self.0.label());
    }
}

impl Glyph for RelationGlyph {
    fn paint(&self, painter: &Painter, _tokens: &UiTokens, rect: Rect, color: Color32, _mirrored: bool) {
        symbol(painter, rect.center(), rect.width().min(rect.height()), color, Some(self.0));
    }
}

pub(super) fn symbol(p: &Painter, center: Pos2, size: f32, color: Color32, kind: Option<Kind>) {
    let s = size / 20.;
    let at = |x: f32, y: f32| center + vec2(x, y) * s;
    let pen = Stroke::new((s * 1.8).clamp(1.35, 2.4), color);
    let line = |x, y, a, b| {
        p.line_segment([at(x, y), at(a, b)], pen);
    };
    let path = |xy: &[(f32, f32)]| {
        for w in xy.windows(2) {
            line(w[0].0, w[0].1, w[1].0, w[1].1);
        }
    };
    let dot = |x, y| {
        p.circle_filled(at(x, y), 2.45 * s, color);
    };
    let ring = |x, y, r| {
        p.circle_stroke(at(x, y), s * r, pen);
    };
    let arrow = |ang: f32| {
        let u = egui::Vec2::angled(ang) * s;
        let v = vec2(-u.y, u.x);
        for t in [-1., 1.] {
            let end = center + u * 8. * t;
            p.line_segment([center, end], pen);
            for k in [-1., 1.] {
                p.line_segment([end, end - u * 3. * t + v * 2.7 * k], pen);
            }
        }
    };
    let Some(k) = kind else {
        for x in [-7., 0., 7.] {
            dot(x, 0.)
        }
        return;
    };
    match k {
        Parallel => {
            for x in [-4., 4.] {
                line(x - 4., 7., x + 4., -7.);
            }
        }
        Perpendicular => {
            line(-8., 6., 8., 6.);
            line(0., 6., 0., -8.);
        }
        Horizontal => {
            for y in [-3., 1.] {
                line(-8., y, 8., y);
            }
            for x in [-5., 0., 5.] {
                line(x - 2., 5., x + 1., 1.);
            }
        }
        Vertical => {
            for x in [-1., 3.] {
                line(x, -8., x, 8.);
            }
            for y in [-5., 0., 5.] {
                line(-5., y + 2., -1., y - 1.);
            }
        }
        Collinear => {
            line(-8., 6., -3., 2.25);
            line(3., -2.25, 8., -6.);
            dot(0., 0.);
        }
        Equal => {
            for y in [-3., 3.] {
                line(-7., y, 7., y);
            }
        }
        Coincident => {
            ring(0., 0., 5.);
            dot(0., 0.);
            line(-8., 8., -3.6, 3.6);
            line(3.6, -3.6, 8., -8.);
        }
        Midpoint => {
            line(-9., 4., 9., 4.);
            path(&[(-5., 4.), (0., -5.), (5., 4.)]);
            dot(0., 4.);
        }
        Fix => {
            path(&[(-6., -1.), (-6., 8.), (6., 8.), (6., -1.), (-6., -1.)]);
            path(&[(-4., -1.), (-4., -5.), (-2., -8.), (2., -8.), (4., -5.), (4., -1.)]);
            line(0., 2., 0., 4.);
        }
        Concentric => {
            ring(0., 0., 8.);
            ring(0., 0., 3.);
        }
        Coradial => {
            ring(0., 0., 7.);
            line(-5., 5., 5., -5.);
            dot(0., 0.);
        }
        Tangent => {
            ring(0., 1., 6.);
            line(-8., -5., 8., -5.);
            dot(0., -5.);
        }
        PointOnCircle => {
            ring(0., 0., 7.);
            dot(5., -5.);
        }
        PointOnEllipse => {
            let pts = (0..=20)
                .map(|i| {
                    let t = i as f32 * std::f32::consts::TAU / 20.;
                    (8. * t.cos(), 5. * t.sin())
                })
                .collect::<Vec<_>>();
            path(&pts);
            dot(0., -5.);
        }
        PointOnSpline | Curvature => {
            path(&[(-9., 5.), (-6., 6.), (-3., 4.), (3., -4.), (6., -6.), (9., -5.)]);
            if k == PointOnSpline {
                dot(0., 0.);
            } else {
                path(&[(-7., 0.), (-4., -3.), (-3., -7.)]);
                path(&[(3., 7.), (4., 3.), (7., 0.)]);
            }
        }
        SplineContact => {
            path(&[(-8., -6.), (-4., -4.), (0., 4.), (4., -4.), (8., -6.)]);
            dot(0., 4.);
        }
        Symmetric => {
            line(0., -8., 0., 8.);
            for x in [-1., 1.] {
                path(&[(3. * x, -5.), (8. * x, 0.), (3. * x, 5.), (3. * x, -5.)]);
            }
        }
        Parallelogram => path(&[(-8., 6.), (-4., -6.), (8., -6.), (4., 6.), (-8., 6.)]),
        Distance => arrow(-0.63),
        DistanceX | ProfileFirst => {
            arrow(0.);
            if k == ProfileFirst {
                for x in [-9., 9.] {
                    line(x, -6., x, 6.);
                }
            }
        }
        DistanceY | ProfileSecond => {
            arrow(std::f32::consts::FRAC_PI_2);
            if k == ProfileSecond {
                for y in [-9., 9.] {
                    line(-6., y, 6., y);
                }
            }
        }
        Angle => {
            path(&[(5., -7.), (-8., 6.), (9., 6.)]);
            path(&[(-1., -1.), (1., 2.), (2., 6.)]);
        }
        Radius | Diameter => {
            ring(0., 0., 7.);
            if k == Radius {
                line(0., 0., 5., -5.);
                dot(0., 0.);
            } else {
                line(-7.5, 7.5, 7.5, -7.5);
            }
        }
        ArcLength => {
            path(&[(-8., 5.), (-6., 0.), (-3., -3.), (0., -4.), (3., -3.), (6., 0.), (8., 5.)]);
            dot(-8., 5.);
            dot(8., 5.);
        }
        DistanceToLine | DoubledDistance => {
            line(-8., 6., 8., 6.);
            line(0., 6., 0., -6.);
            dot(0., -6.);
            if k == DoubledDistance {
                line(-8., -6., 8., -6.);
                line(-4., 0., 4., 0.);
            } else {
                path(&[(0., 2.), (4., 2.), (4., 6.)]);
            }
        }
        Clearance => {
            ring(-6., 0., 3.);
            ring(6., 0., 3.);
            line(-3., 0., 3., 0.);
        }
    }
}
