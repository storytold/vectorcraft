//! The strokes of blend steps between a line with a width profile and a closed shape.

use craft_geom::{PathData, SubPath};
use kurbo::{Point, Rect, Shape};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::blend::Lerp;
use vectorcraft_doc::{Appearance, Node, NodeId, WidthProfile};

use super::*;

fn key(points: &[(f64, f64)], closed: bool, width: f64, profile: &[(f64, f64, f64)]) -> Node {
    let mut ap = Appearance::default();
    ap.set_stroke(Paint::solid(Color::BLACK));
    let st = ap.stroke_mut().unwrap();
    st.width = width;
    st.profile = (!profile.is_empty()).then(|| WidthProfile { points: profile.to_vec() });
    let points: Vec<Point> = points.iter().copied().map(Point::from).collect();
    Node::path(NodeId(1), PathData::single(SubPath::polyline(&points, closed)), ap)
}

/// The box of what `n`'s stroke paints, and how far its widest part lies from the path.
fn painted(n: &Node) -> (Rect, f64) {
    let st = n.appearance.stroke().unwrap();
    let outline = line_outline(&n.path_data().unwrap().to_bezpath(), st, st.width, 0.05);
    (outline.bounding_box(), st.width / 2.0 * st.profile.as_ref().map_or(1.0, WidthProfile::widest))
}

/// Checks that each of `steps` steps from `a` to `b` paints within the box between the two keys'
/// painted boxes, grown by how far the step's own stroke reaches.
fn check_steps(a: &Node, b: &Node, steps: u32) {
    let ((ka, _), (kb, _)) = (painted(a), painted(b));
    let pair = Lerp::new(a, b, (None, None));
    for i in 1..=steps {
        let t = f64::from(i) / f64::from(steps + 1);
        let (step, reach) = painted(&pair.at(t));
        let mix = |x: f64, y: f64| x + (y - x) * t;
        let room = Rect::new(mix(ka.x0, kb.x0), mix(ka.y0, kb.y0), mix(ka.x1, kb.x1), mix(ka.y1, kb.y1)).inflate(reach, reach);
        assert_eq!(step.union(room), room, "the step at {t} paints past the box between its keys");
    }
}

/// A line that is wide near both ends, blended to a triangle, draws no spikes from the sharp
/// corners its ends open into.
#[test]
fn blend_steps_from_a_profiled_line_to_a_triangle_have_no_spikes() {
    let line =
        key(&[(0.0, 0.0), (0.0, 700.0)], false, 70.0, &[(0.0, 1.0, 1.0), (0.05, 3.2, 3.2), (0.5, 0.6, 0.6), (0.95, 3.2, 3.2), (1.0, 1.0, 1.0)]);
    let triangle = key(&[(1800.0, 0.0), (2175.0, 650.0), (1425.0, 650.0)], true, 70.0, &[]);
    check_steps(&line, &triangle, 4);
    check_steps(&triangle, &line, 4);
}

/// A line that tapers from a very wide end, blended to a thin rectangle, draws no spike from it.
#[test]
fn a_blend_step_from_a_tapered_line_to_a_rectangle_has_no_spike() {
    let line = key(&[(0.0, 0.0), (0.0, 1000.0)], false, 70.0, &[(0.0, 8.0, 8.0), (0.4, 1.2, 1.2), (1.0, 1.0, 1.0)]);
    let rectangle = key(&[(1800.0, 270.0), (2400.0, 270.0), (2400.0, 870.0), (1800.0, 870.0)], true, 5.0, &[]);
    check_steps(&line, &rectangle, 1);
    check_steps(&rectangle, &line, 1);
}
