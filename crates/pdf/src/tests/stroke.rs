//! Stroke geometry in PDF export: arrowheads and the trimmed line are written as the one clean
//! outline that `vectorcraft_effects::stroke::for_writer` makes, which takes the stroke opacity once.

use craft_geom::{PathData, Point, Rect, Shape, SubPath, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, ArrowAlign, Arrowhead, Document, LineCap, Node, NodeId, NodeKind, StrokeLayer};
use vectorcraft_effects::stroke::{OUTLINE_TOL, line_outline, stroke_pieces};

use crate::*;

pub(crate) fn line_doc(st: StrokeLayer) -> (Document, Node) {
    let mut d = Document::new(100.0, 100.0);
    let mut n = Node::path(
        NodeId(0),
        shapes::line(Point::new(20.0, 50.0), Point::new(80.0, 50.0)),
        Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() },
    );
    n.id = d.alloc_id();
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, n.clone()).unwrap();
    (d, n)
}

fn arrow_stroke(kind: Arrowhead, align: ArrowAlign, opacity: f32) -> StrokeLayer {
    let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
    st.end_arrow = Some(kind);
    st.arrow_align = align;
    st.opacity = opacity;
    st
}

fn close(a: Rect, b: Rect) -> bool {
    [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)].iter().all(|(p, q)| (p - q).abs() < 0.01)
}

/// Bounding boxes of the filled and the stroked paths of a PDF read back.
pub(crate) fn painted_boxes(d: &Document) -> (Vec<Rect>, Vec<Rect>) {
    let back = import(&export(d, &PdfOptions::default()).unwrap()).unwrap();
    let (mut fills, mut strokes) = (vec![], vec![]);
    back.walk(|m| {
        let Some(bb) = m.geometric_bounds().filter(|_| matches!(m.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })) else { return };
        match m.appearance.items.first() {
            Some(AppearanceItem::Fill(_)) => fills.push(bb),
            Some(AppearanceItem::Stroke(_)) => strokes.push(bb),
            None => {}
        }
    });
    (fills, strokes)
}

#[test]
fn arrowheads_and_the_trimmed_line_match_the_shared_geometry() {
    for align in [ArrowAlign::Extend, ArrowAlign::Tip] {
        for kind in Arrowhead::ALL {
            let (d, n) = line_doc(arrow_stroke(kind.clone(), align, 1.0));
            let bp = n.path_data().unwrap().to_bezpath();
            let st = n.appearance.stroke().unwrap();
            let pieces = stroke_pieces(&bp, st);
            let (fills, strokes) = painted_boxes(&d);
            let head = pieces.heads[0].outline.bounding_box();
            let line = line_outline(&pieces.line, st, st.width, OUTLINE_TOL).bounding_box();
            assert!(strokes.is_empty(), "{kind:?} {align:?}: the line is written as its outline");
            let painted = fills.into_iter().reduce(|a, b| a.union(b)).unwrap();
            assert!(close(painted, line.union(head)), "{kind:?} {align:?}: {painted:?} vs {line:?} and {head:?}");
        }
    }
}

#[test]
fn line_and_head_are_one_path_with_the_stroke_opacity() {
    let (d, _) = line_doc(arrow_stroke(Arrowhead::Triangle, ArrowAlign::Tip, 0.5));
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    let mut group_opacity = 1.0;
    let mut paths = vec![];
    back.walk(|m| match &m.kind {
        NodeKind::Group { .. } => group_opacity *= m.opacity,
        NodeKind::Path { .. } => {
            for i in &m.appearance.items {
                let AppearanceItem::Fill(f) = i else { panic!("the stroke is written as its outline: {i:?}") };
                paths.push(m.opacity * f.opacity);
            }
        }
        _ => {}
    });
    let [path] = paths[..] else { panic!("the line and its head are one path: {paths:?}") };
    assert!((group_opacity * path - 0.5).abs() < 0.01, "group {group_opacity}, path {path}");
}

/// PDF's stroke operator paints a subpath that never leaves its first point only with round caps
/// (ISO 32000-1, 8.5.3.2), and the PDF writer leaves out a path without a width or a height. A
/// stroke that would lose such a dot is written as its filled outline, which is what the canvas
/// paints; one that keeps its dots stays a stroke.
#[test]
fn a_stroke_that_would_lose_a_dot_is_written_as_its_outline() {
    let at = Point::new(30.0, 40.0);
    let still = |closed| SubPath::polyline(&[at, at], closed);
    let line = || SubPath::polyline(&[Point::new(60.0, 40.0), Point::new(80.0, 40.0)], false);
    let (round, square) = (LineCap::Round, LineCap::Square);
    for (what, subpaths, cap, outlined) in [
        ("two anchors", vec![still(false)], round, true),
        ("two anchors, square", vec![still(false)], square, true),
        ("a closed point", vec![still(true)], round, true),
        ("one closed anchor", vec![SubPath::polyline(&[at], true)], round, true),
        ("a square dot next to a line", vec![still(false), line()], square, true),
        ("a round dot next to a line", vec![still(false), line()], round, false),
        ("a line", vec![line()], round, false),
    ] {
        let st = StrokeLayer { cap, ..StrokeLayer::new(Paint::solid(Color::BLACK), 12.0) };
        let (mut d, n) = line_doc(st.clone());
        let path = PathData { subpaths };
        let want = line_outline(&path.to_bezpath(), &st, st.width, OUTLINE_TOL).bounding_box();
        let NodeKind::Path { path: drawn, .. } = &mut d.node_mut(n.id).unwrap().kind else { panic!("the line") };
        *drawn = path;
        let (fills, strokes) = painted_boxes(&d);
        assert_eq!((fills.len(), strokes.len()), if outlined { (1, 0) } else { (0, 1) }, "{what}: {fills:?} {strokes:?}");
        if outlined {
            assert!(close(fills[0], want), "{what}: {:?}, not {want:?}", fills[0]);
        }
    }
}
