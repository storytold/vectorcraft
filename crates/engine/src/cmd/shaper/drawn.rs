//! Which parts of the edges in Shaper's planar map are drawn. The line that closes the fill of an open
//! path bounds faces like the path's own outline, but no stroke runs along it.
use std::collections::BTreeSet;

use craft_geom::{Affine, CubicBez, Line, ParamCurve as _, PathData, Point, Rect, Shape as _, SubPath};
use craft_pathops as po;
use kurbo::ParamCurveNearest as _;
use vectorcraft_doc::path_outline;

/// How far, in points, an edge can lie from an outline and still follow it: five times the 0.01 points
/// that the planar map works to.
const SNAP: f64 = 0.05;

/// The outline of one source shape as it is drawn.
struct Outline {
    path: PathData,
    /// The lines that close the open subpaths of its fill in the planar map.
    closings: Vec<Line>,
}

impl Outline {
    /// Whether `path` comes near a line that closes the fill.
    fn closes_near(&self, path: &PathData) -> bool {
        let Some(bounds) = path.bounds().map(|bounds| bounds.inflate(SNAP, SNAP)) else { return false };
        self.closings.iter().any(|line| bounds.overlaps(line.bounding_box().inflate(SNAP, SNAP)))
    }
    fn closes_along(&self, points: &[Point; 3]) -> bool {
        self.closings.iter().any(|line| points.iter().all(|p| line.nearest(*p, 1e-9).distance_sq.sqrt() <= SNAP))
    }
    fn drawn_along(&self, points: &[Point; 3]) -> bool {
        follows(&self.path, points)
    }
}

/// Whether `path` passes each of `points`.
fn follows(path: &PathData, points: &[Point; 3]) -> bool {
    points.iter().all(|p| path.nearest(*p).is_some_and(|(.., distance)| distance <= SNAP))
}

/// A part of an edge where the shape that the planar map gives the edge to only closes its fill.
pub(super) struct Undrawn {
    /// The part, keyed by that shape's index.
    pub piece: po::Shape,
    /// Whether the drawn outline of a shape behind runs along the part.
    pub covers_stroke: bool,
    /// The indices of the drawn pieces still keyed by the original source. An edit made on this part
    /// applies to those pieces.
    pub rest: Vec<usize>,
}

/// The drawn outlines of the source shapes, back to front.
#[derive(Default)]
pub(super) struct Drawn(Vec<Outline>);

impl Drawn {
    /// Adds the next source shape: its outline as it is drawn, and as `closed` for the planar map.
    pub(super) fn push(&mut self, path: PathData, closed: &PathData) {
        let closings = path
            .subpaths
            .iter()
            .zip(&closed.subpaths)
            .filter(|(drawn, closed)| !drawn.closed && closed.closed)
            .filter_map(|(drawn, _)| Some(Line::new(drawn.anchors.last()?.p, drawn.anchors.first()?.p)))
            .filter(|line| line.p0 != line.p1)
            .collect();
        self.0.push(Outline { path, closings });
    }

    /// Divides `edges`, the edges of the planar map keyed by source index, into the parts that a drawn
    /// outline runs along and those that only close a fill. An edge that several shapes share is keyed by
    /// the front one. Where that shape only closes its fill, the part goes to the next shape behind it
    /// that is drawn there. A shape that has a piece of its own there, in `edges` or in the map's `lines`,
    /// lies beside the edge and does not share it.
    pub(super) fn divide(&self, edges: &[po::Shape], lines: &[po::Shape]) -> (Vec<po::Shape>, Vec<Undrawn>) {
        let mut pieces = vec![vec![]; self.0.len()];
        for piece in edges.iter().chain(lines) {
            if let Some(paths) = usize::try_from(piece.key).ok().and_then(|i| pieces.get_mut(i)) {
                paths.push(&piece.path);
            }
        }
        let open = self.0.iter().flat_map(|o| &o.path.subpaths).filter(|sub| !sub.closed);
        let ends: Vec<Point> = open.flat_map(|sub| [sub.anchors.first(), sub.anchors.last()]).flatten().map(|a| a.p).collect();
        let (mut outlines, mut undrawn) = (vec![], vec![]);
        for edge in edges {
            let Some(front) = usize::try_from(edge.key).ok().filter(|i| self.0.get(*i).is_some_and(|o| o.closes_near(&edge.path))) else {
                outlines.push(edge.clone());
                continue;
            };
            let mut rest = vec![];
            let mut closing = vec![];
            for (outline, part) in edge.path.subpaths.iter().flat_map(|sub| self.parts(front, sub, &ends, &pieces)) {
                let piece = po::Shape::new(PathData::single(part), edge.rule, edge.key);
                if outline == Some(front) {
                    rest.push(outlines.len());
                } else {
                    closing.push((piece.clone(), outline.is_some()));
                }
                if let Some(i) = outline {
                    outlines.push(po::Shape { key: i as u64, ..piece });
                }
            }
            undrawn.extend(closing.into_iter().map(|(piece, covers_stroke)| Undrawn { piece, covers_stroke, rest: rest.clone() }));
        }
        (outlines, undrawn)
    }

    /// The parts of `edge`, an edge of the shape at index `front`, each with the shape whose drawn outline
    /// runs along it ([`Self::along`]). A path can end on an edge without a junction in the planar map, so
    /// the edge is cut at the `ends` it passes.
    fn parts(&self, front: usize, edge: &SubPath, ends: &[Point], pieces: &[Vec<&PathData>]) -> Vec<(Option<usize>, SubPath)> {
        let mut cut = edge.clone();
        let area = path_outline::subpath_control_bounds(edge, Affine::IDENTITY).map(|bounds| bounds.inflate(SNAP, SNAP));
        for end in ends.iter().filter(|end| area.is_some_and(|area| area.contains(**end))) {
            add_anchor(&mut cut, *end);
        }
        let along: Vec<Option<usize>> = (0..cut.segment_count()).map(|k| self.along(front, cut.segment(k), pieces)).collect();
        let n = along.len();
        // An anchor where the part before it and the part after it differ. A closed edge goes on past its start.
        let cuts: BTreeSet<usize> = (0..n).filter(|i| (cut.closed || *i > 0) && along.get(*i) != along.get((i + n - 1) % n)).collect();
        if cuts.is_empty() {
            return along.first().map(|along| (*along, edge.clone())).into_iter().collect();
        }
        let start = (!cut.closed).then_some(0);
        let parts = start.into_iter().chain(cuts.iter().copied()).filter_map(|i| along.get(i).copied());
        parts.zip(cut.cut_at(&cuts)).collect()
    }

    /// The front shape, from the one at index `front` back, whose drawn outline runs along `segment`, a
    /// part of an edge of that shape. `pieces` are the pieces of each shape in the planar map. None where
    /// only lines that close fills run.
    fn along(&self, front: usize, segment: CubicBez, pieces: &[Vec<&PathData>]) -> Option<usize> {
        let points = [0.25, 0.5, 0.75].map(|t| segment.eval(t));
        let outline = self.0.get(front)?;
        if !outline.closes_along(&points) || outline.drawn_along(&points) {
            return Some(front);
        }
        let samples = Rect::from_points(points[0], points[1]).union_pt(points[2]);
        self.0.iter().zip(pieces).take(front).rposition(|(outline, paths)| {
            outline.drawn_along(&points)
                && !paths.iter().any(|path| {
                    path_outline::control_bounds(path).is_some_and(|bounds| bounds.inflate(SNAP, SNAP).contains_rect(samples))
                        && follows(path, &points)
                })
        })
    }
}

/// Puts an anchor on `edge` where it passes `p`, unless it has one there. The edge keeps its course.
fn add_anchor(edge: &mut SubPath, p: Point) {
    if edge.anchors.iter().any(|a| a.p.distance(p) <= SNAP) {
        return;
    }
    let nearest = (0..edge.segment_count())
        .map(|k| (k, edge.segment(k)))
        .filter(|(_, segment)| segment.bounding_box().inflate(SNAP, SNAP).contains(p))
        .map(|(k, segment)| (k, segment.nearest(p, 1e-9)))
        .min_by(|(_, a), (_, b)| a.distance_sq.total_cmp(&b.distance_sq));
    if let Some((k, near)) = nearest.filter(|(_, near)| near.distance_sq.sqrt() <= SNAP) {
        edge.insert_anchor(k, near.t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn polyline(points: &[(f64, f64)], closed: bool) -> PathData {
        PathData::single(SubPath::polyline(&points.iter().copied().map(Point::from).collect::<Vec<_>>(), closed))
    }
    fn drawn(outlines: &[(&PathData, &PathData)]) -> Drawn {
        let mut drawn = Drawn::default();
        for (path, closed) in outlines {
            drawn.push((*path).clone(), closed);
        }
        drawn
    }
    fn edge(path: &PathData, key: u64) -> po::Shape {
        po::Shape::new(path.clone(), craft_geom::FillRule::NonZero, key)
    }
    fn ends(shape: &po::Shape) -> [Point; 2] {
        let [part] = &shape.path.subpaths[..] else { panic!("one subpath, not {:?}", shape.path) };
        assert!(!part.closed);
        [part.anchors.first().unwrap().p, part.anchors.last().unwrap().p]
    }

    const TRIANGLE: [(f64, f64); 3] = [(0.0, 0.0), (200.0, 50.0), (0.0, 100.0)];

    /// An edge that starts in the middle of the closing line and has no anchors at the ends of the path
    /// still gives the drawn outline in one part.
    #[test]
    fn an_edge_is_cut_at_the_ends_of_the_drawn_outline() {
        let (open, closed) = (polyline(&TRIANGLE, false), polyline(&TRIANGLE, true));
        let round = polyline(&[(0.0, 50.0), (0.0, 0.0), (200.0, 50.0), (0.0, 100.0)], true);
        let (outlines, undrawn) = drawn(&[(&open, &closed)]).divide(&[edge(&round, 0)], &[]);
        let ([outline], [closing]) = (&outlines[..], &undrawn[..]) else { panic!("{outlines:?}") };
        assert_eq!(ends(outline), [Point::new(0.0, 0.0), Point::new(0.0, 100.0)]);
        assert_eq!(outline.path.subpaths[0].anchors.len(), 3);
        assert_eq!(ends(&closing.piece), [Point::new(0.0, 100.0), Point::new(0.0, 0.0)]);
        assert_eq!((closing.covers_stroke, &closing.rest[..]), (false, &[0][..]));

        // Without an anchor at the start of the path, which is on a straight run here.
        let corners = [(0.0, 30.0), (0.0, 0.0), (200.0, 50.0), (0.0, 100.0)];
        let (open, closed) = (polyline(&corners, false), polyline(&corners, true));
        let (outlines, undrawn) = drawn(&[(&open, &closed)]).divide(&[edge(&polyline(&TRIANGLE, true), 0)], &[]);
        let ([outline], [closing]) = (&outlines[..], &undrawn[..]) else { panic!("{outlines:?}") };
        assert!(ends(outline).iter().any(|p| p.distance(Point::new(0.0, 30.0)) < 1e-3), "{outline:?}");
        assert!((closing.piece.path.length() - 70.0).abs() < 1e-3, "{:?}", closing.piece);
    }

    /// Edges of closed shapes, and edges away from the closing line, stay as they are.
    #[test]
    fn edges_without_a_closing_line_stay_whole() {
        let (open, closed) = (polyline(&TRIANGLE, false), polyline(&TRIANGLE, true));
        let side = polyline(&[(100.0, 25.0), (200.0, 50.0)], false);
        let (outlines, undrawn) = drawn(&[(&closed, &closed), (&open, &closed)]).divide(&[edge(&closed, 0), edge(&side, 1)], &[]);
        assert_eq!(outlines.iter().map(|o| (o.key, &o.path)).collect::<Vec<_>>(), [(0, &closed), (1, &side)]);
        assert_eq!(undrawn.len(), 0);
    }

    /// The part of a shared edge where the front shape only closes its fill goes to the shape behind it
    /// that is drawn there, also where that is an open line that ends along the way. A large shape a point
    /// away is not drawn there.
    #[test]
    fn a_closing_line_over_a_drawn_outline_goes_to_the_shape_behind() {
        let (open, closed) = (polyline(&TRIANGLE, false), polyline(&TRIANGLE, true));
        let square = polyline(&[(0.0, 0.0), (0.0, 100.0), (-100.0, 100.0), (-100.0, 0.0)], true);
        let shared = polyline(&[(0.0, 0.0), (0.0, 100.0)], false);
        let (outlines, undrawn) = drawn(&[(&square, &square), (&open, &closed)]).divide(&[edge(&shared, 1)], &[]);
        assert_eq!(outlines, [edge(&shared, 0)]);
        let [closing] = &undrawn[..] else { panic!("one part, not {}", undrawn.len()) };
        assert_eq!((&closing.piece, closing.covers_stroke, closing.rest.len()), (&edge(&shared, 1), true, 0));

        let line = polyline(&[(0.0, 0.0), (0.0, 40.0)], false);
        let (outlines, undrawn) = drawn(&[(&line, &line), (&open, &closed)]).divide(&[edge(&shared, 1)], &[]);
        let ([outline], [covering, closing]) = (&outlines[..], &undrawn[..]) else { panic!("{outlines:?}") };
        assert_eq!((outline.key, covering.piece.key, closing.piece.key), (0, 1, 1));
        assert_eq!((covering.covers_stroke, closing.covers_stroke), (true, false));
        assert!((outline.path.length() - 40.0).abs() < 1e-3, "{outline:?}");

        let large = polyline(&[(-1.0, -10_000.0), (-1.0, 10_000.0), (-20_000.0, 10_000.0), (-20_000.0, -10_000.0)], true);
        let (outlines, undrawn) = drawn(&[(&large, &large), (&open, &closed)]).divide(&[edge(&shared, 1)], &[]);
        let ([], [closing]) = (&outlines[..], &undrawn[..]) else { panic!("{outlines:?}") };
        assert_eq!((&closing.piece, closing.covers_stroke, closing.rest.len()), (&edge(&shared, 1), false, 0));
    }

    #[test]
    fn a_separate_piece_beside_a_closing_line_does_not_get_that_line() {
        let (open, closed) = (polyline(&TRIANGLE, false), polyline(&TRIANGLE, true));
        let square = polyline(&[(-0.03, 0.0), (-0.03, 100.0), (-100.03, 100.0), (-100.03, 0.0)], true);
        let nearby = polyline(&[(-0.03, 0.0), (-0.03, 100.0)], false);
        let shared = polyline(&[(0.0, 0.0), (0.0, 100.0)], false);
        let (outlines, undrawn) = drawn(&[(&square, &square), (&open, &closed)]).divide(&[edge(&square, 0), edge(&shared, 1)], &[]);
        assert_eq!(outlines, [edge(&square, 0)]);
        let [closing] = &undrawn[..] else { panic!("one closing part, got {}", undrawn.len()) };
        assert_eq!((&closing.piece, closing.covers_stroke), (&edge(&shared, 1), false));

        // A separate open line also stays separate. The search still reaches the coincident square behind it.
        let coincident = polyline(&[(0.0, 0.0), (0.0, 100.0), (-100.0, 100.0), (-100.0, 0.0)], true);
        let (outlines, undrawn) =
            drawn(&[(&coincident, &coincident), (&nearby, &nearby), (&open, &closed)]).divide(&[edge(&shared, 2)], &[edge(&nearby, 1)]);
        assert_eq!(outlines, [edge(&shared, 0)]);
        let [closing] = &undrawn[..] else { panic!("one closing part, got {}", undrawn.len()) };
        assert_eq!((&closing.piece, closing.covers_stroke), (&edge(&shared, 2), true));
    }

    #[test]
    fn a_closing_line_edit_keeps_only_the_front_shapes_drawn_pieces() {
        let (open, closed) = (polyline(&TRIANGLE, false), polyline(&TRIANGLE, true));
        let square = polyline(&[(0.0, 0.0), (0.0, 100.0), (-100.0, 100.0), (-100.0, 0.0)], true);
        let (outlines, undrawn) = drawn(&[(&square, &square), (&open, &closed)]).divide(&[edge(&closed, 1)], &[]);
        let ([front, behind], [closing]) = (&outlines[..], &undrawn[..]) else { panic!("{outlines:?}") };
        assert_eq!((front.key, behind.key, closing.piece.key), (1, 0, 1));
        assert_eq!(ends(front), [Point::new(0.0, 0.0), Point::new(0.0, 100.0)]);
        assert_eq!(ends(behind), [Point::new(0.0, 100.0), Point::new(0.0, 0.0)]);
        assert_eq!(closing.rest, [0]);
    }

    /// Where another path ends near an edge, the edge keeps its course.
    #[test]
    fn an_end_beside_an_edge_does_not_bend_it() {
        let (open, closed) = (polyline(&TRIANGLE, false), polyline(&TRIANGLE, true));
        let beside = polyline(&[(100.0, 25.04), (100.0, 0.0)], false);
        let (outlines, undrawn) = drawn(&[(&beside, &beside), (&open, &closed)]).divide(&[edge(&closed, 1)], &[]);
        assert_eq!((outlines.len(), undrawn.len()), (1, 1));
        assert!((outlines[0].path.length() - open.length()).abs() < 1e-6, "{outlines:?}");
        assert_eq!(outlines[0].path.anchors().filter(|(.., a)| open.nearest(a.p).unwrap().4 > 1e-6).count(), 0, "{outlines:?}");
    }
}
