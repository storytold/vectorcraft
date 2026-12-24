//! A thick stroke whose path turns back on a piece far shorter than it is wide, at its start or at
//! its end, draws without a hole in solid colors and in gradients laid any way.

use craft_geom::PathData;
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, LineCap, LineJoin, Node, StrokeGradientMode, StrokeLayer};

use crate::kurbo::{CubicBez, ParamCurve, ParamCurveDeriv, PathSeg, Vec2};
use crate::*;

const SIZE: u32 = 240;
const WIDTH: f64 = 60.0;

/// The long part of the path.
fn curve() -> CubicBez {
    CubicBez::new((50.0, 150.0), (90.0, 150.0), (130.0, 110.0), (180.0, 100.0))
}

/// [`curve`], then a 2 pt piece that turns by `degrees`: straight, or curved round into the turn.
fn turned_back(degrees: f64, curved: bool) -> BezPath {
    let c = curve();
    let onward = (c.p3 - c.p2).normalize() * 2.0;
    let back = Affine::rotate(degrees.to_radians()) * onward.to_point();
    let end = c.p3 + back.to_vec2();
    let mut p = BezPath::new();
    p.move_to(c.p0);
    p.curve_to(c.p1, c.p2, c.p3);
    if curved {
        p.curve_to(c.p3 + onward, end + onward + Vec2::new(0.0, 0.5), end)
    } else {
        p.line_to(end)
    }
    p
}

fn render(path: &BezPath, st: StrokeLayer) -> Rendered {
    let mut d = Document::new(f64::from(SIZE), f64::from(SIZE));
    let n = Node::path(d.alloc_id(), PathData::from_bezpath(path), Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    Renderer::new().render(&d, SIZE, SIZE, Affine::IDENTITY, &RenderOptions { background: None, ..Default::default() })
}

/// A pixel of `img` on the curve's band, a pixel or more inside its edges, that is not opaque.
fn bare(img: &Rendered) -> Option<(u32, u32)> {
    let c = curve();
    let offsets = (-28..=28).map(f64::from);
    (1..100)
        .map(|i| f64::from(i) / 100.0)
        .flat_map(|t| offsets.clone().map(move |off| c.eval(t) + c.deriv().eval(t).to_vec2().normalize().turn_90() * off))
        .map(|p| (p.x as u32, p.y as u32))
        .find(|&(x, y)| img.pixel(x, y)[3] != 255)
}

#[test]
fn a_thick_stroke_that_turns_back_on_a_short_piece_has_no_hole() {
    let gradient = || Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let paints = [
        ("solid", Paint::solid(Color::BLACK), StrokeGradientMode::Within),
        ("gradient within", gradient(), StrokeGradientMode::Within),
        ("gradient along", gradient(), StrokeGradientMode::Along),
        ("gradient across", gradient(), StrokeGradientMode::Across),
    ];
    for (degrees, curved) in [(180.0, false), (150.0, false), (180.0, true)] {
        let path = turned_back(degrees, curved);
        let start = BezPath::from_path_segments(path.segments().collect::<Vec<_>>().iter().rev().map(PathSeg::reverse));
        for (end, path) in [("end", &path), ("start", &start)] {
            for (name, paint, mode) in &paints {
                for (join, cap) in [(LineJoin::Miter, LineCap::Butt), (LineJoin::Round, LineCap::Round), (LineJoin::Bevel, LineCap::Square)] {
                    let mut st = StrokeLayer::new(paint.clone(), WIDTH);
                    (st.gradient_mode, st.join, st.cap) = (*mode, join, cap);
                    let img = render(path, st);
                    assert_eq!(bare(&img), None, "{name}, {degrees} degrees at the {end}, curved {curved}, {join:?}, {cap:?}");
                }
            }
        }
    }
}
