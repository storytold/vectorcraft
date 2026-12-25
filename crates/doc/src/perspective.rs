//! Perspective Grid attachments (Object › Perspective).
//!
//! The grid itself is document data (`Document.unknown["perspectiveGrid"]`, modelled by the tools
//! crate). Which plane an object lies on is kept on the object, so copies, duplicates and pastes
//! stay attached and deleted objects leave nothing stale behind.

use craft_geom::{Homography, Point, Rect};
use serde::{Deserialize, Serialize};

use crate::symbols::SYMBOL_SQUARE;
use crate::{Node, NodeKind, SymbolBoxes};

/// The plane an object in perspective lies on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerspectiveAttachment {
    /// `left`, `right` or `ground`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plane: String,
    /// Where along the plane's normal (points) the parallel plane the object lies on is: 0 is the
    /// grid plane in its original place.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub depth: f64,
    /// Type and symbol instances: the projective map (row-major 3 × 3) that draws their flat art
    /// in perspective. They stay type and symbol instances; the renderer and exporters project
    /// their outlines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<[f64; 9]>,
    /// Object › Perspective › Edit Text in progress: the type is drawn flat to be edited (not
    /// saved).
    #[serde(skip)]
    pub editing: bool,
}

impl PerspectiveAttachment {
    pub fn new(plane: &str, depth: f64) -> Self {
        Self { plane: plane.to_string(), depth: if depth.is_finite() { depth } else { 0.0 }, ..Self::default() }
    }

    /// The projection, when it is a valid one.
    pub fn homography(&self) -> Option<Homography> {
        self.projection.and_then(Homography::from_array)
    }
}

impl Node {
    /// The projective map type or a symbol instance in perspective is drawn through (not while
    /// Edit Text shows it flat).
    pub fn projection(&self) -> Option<Homography> {
        let a = self.extras().perspective.as_deref().filter(|a| !a.editing)?;
        matches!(self.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. }).then(|| a.homography()).flatten()
    }

    /// The box on the page that type in perspective is drawn in
    /// ([`crate::TextObject::projected_box`]). `None` when the type does not project in front of the
    /// viewer, for type without bounds, and for an object that is not type in perspective.
    pub fn projected_type_box(&self) -> Option<Rect> {
        let NodeKind::Text(t) = &self.kind else { return None };
        t.projected_box(&self.projection()?, craft_geom::Vec2::ZERO)
    }

    /// `b` (flat bounds) as drawn: the box of its projection for a symbol instance in perspective.
    pub(crate) fn projected(&self, b: Option<Rect>) -> Option<Rect> {
        match (self.projection(), b) {
            (Some(h), Some(b)) => h.map_rect_bbox(b).or(Some(b)),
            (_, b) => b,
        }
    }

    /// The corners of the box a symbol instance or type is drawn in, on the page (the top left, top
    /// right, bottom right and bottom left of the box before the object's transform): an instance's
    /// art box (measured from `symbols`, or `SYMBOL_SQUARE` when it has none) and type's own box, both
    /// placed by the object's transform, or type's upright bounds where
    /// [`crate::TextObject::flat_corners`] measures it by them. They are drawn
    /// through the projection of type or an instance in perspective. Joined by straight lines,
    /// they outline the box as drawn. When the projection sends a corner to infinity the corners
    /// stay flat, as the flat box is kept for [`Node::geometric_bounds_with`]. `None` for other
    /// objects and for type without bounds.
    pub fn drawn_corners(&self, symbols: &SymbolBoxes) -> Option<[Point; 4]> {
        let flat = self.flat_corners(symbols)?;
        Some(self.project_corners(flat).unwrap_or(flat))
    }

    /// [`Node::drawn_corners`], with `None` when the projection sends a corner to infinity or behind
    /// the viewer.
    pub fn projected_corners(&self, symbols: &SymbolBoxes) -> Option<[Point; 4]> {
        self.project_corners(self.flat_corners(symbols)?)
    }

    /// The box an envelope draws in, without strokes: its surface, or where it draws the art of the
    /// symbol instances in it (measured from `symbols`) when that art reaches past the surface, which
    /// [`Node::geometric_bounds_with`] leaves out. `None` for other objects and for an envelope
    /// without a box.
    pub fn envelope_drawn_box(&self, symbols: &SymbolBoxes) -> Option<Rect> {
        let NodeKind::Envelope { content, kind, frame, options, .. } = &self.kind else { return None };
        crate::live::envelope_drawn_bounds(content, kind, **frame, *options, symbols)
    }

    /// The corners of [`Node::drawn_corners`] before the projection.
    fn flat_corners(&self, symbols: &SymbolBoxes) -> Option<[Point; 4]> {
        match &self.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                let art = symbols.instance_art_box(self, symbol).unwrap_or(SYMBOL_SQUARE);
                Some([(art.x0, art.y0), (art.x1, art.y0), (art.x1, art.y1), (art.x0, art.y1)].map(|(x, y)| *xf * Point::new(x, y)))
            }
            NodeKind::Text(t) => t.flat_corners(),
            _ => None,
        }
    }

    /// `flat` through the projection, unchanged without one. `None` when a corner does not project to
    /// a point in front of the viewer.
    fn project_corners(&self, flat: [Point; 4]) -> Option<[Point; 4]> {
        let Some(h) = self.projection() else { return Some(flat) };
        let [a, b, c, d] = flat.map(|p| h.apply(p));
        Some([a?, b?, c?, d?])
    }

    /// Keep a projection drawing the same picture moved by `a` (the flat art moves by `a` too). An
    /// invertible `a` that the projection cannot follow removes it, and the art is drawn flat.
    pub fn transform_projection(&mut self, a: craft_geom::Affine) {
        if let Some(p) = self.extras_if_any().and_then(|e| e.perspective.as_deref_mut())
            && let Some(h) = p.homography()
            && Homography::affine_is_invertible(a)
        {
            p.projection = h.conjugated(a).map(|h| h.to_array());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, shapes};

    use super::*;
    use crate::{Appearance, Document, NodeId, Symbol, TextKind, TextObject};

    /// The box in text space of the type that [`typed`] makes.
    const LOCAL: Rect = Rect::new(0.0, -30.0, 100.0, 10.0);

    /// Type whose own box is [`LOCAL`], placed by `xf`: laid out from a point, or in or on `outline`.
    fn typed(outline: Option<TextKind>, xf: Affine) -> Node {
        let mut t = TextObject::point(Point::ORIGIN, "Type", Default::default());
        t.cached_bounds = Some(LOCAL);
        if let Some(kind) = outline {
            t.kind = kind;
        }
        t.xf = xf;
        Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
    }

    /// `n` drawn through the projection whose `w` row is `w`.
    fn drawn_through(mut n: Node, w: [f64; 3]) -> Node {
        let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, w[0], w[1], w[2]]);
        n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..PerspectiveAttachment::new("left", 0.0) }));
        n
    }

    /// The box around `corners`.
    fn around(corners: [Point; 4]) -> Rect {
        corners.iter().fold(Rect::from_points(corners[0], corners[0]), |r, p| r.union_pt(*p))
    }

    #[track_caller]
    fn assert_near(got: [Point; 4], want: [Point; 4], what: &str) {
        for (g, w) in got.iter().zip(want) {
            assert!(g.distance(w) < 1e-9, "{what}: {got:?}, not {want:?}");
        }
    }

    /// The box of turned, slanted or mirrored type is its own box placed by its transform, flat and in
    /// perspective: it has the corners of an instance placed the same way of a symbol as large as that
    /// box. Its geometric bounds in perspective are the box around those corners, and leave out part of
    /// the projection of the box the type has on the flat page.
    #[test]
    fn turned_type_is_drawn_in_its_own_box() {
        let mut d = Document::new(500.0, 500.0);
        let art = Arc::new(Node::path(d.alloc_id(), shapes::rectangle(LOCAL), Appearance::default_art()));
        d.symbols.push(Symbol { dynamic: false, name: "Box".into(), art });
        let symbols = d.symbol_boxes();
        let turn = Affine::rotate(30f64.to_radians());
        let mirrored = turn * Affine::scale_non_uniform(-1.0, 1.0);
        let placements = [("turned", turn), ("slanted", Affine::skew(0.5, 0.0)), ("mirrored and turned", mirrored)];
        for (how, placed) in placements {
            let xf = Affine::translate((200.0, 300.0)) * placed;
            let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Box".into(), xf });
            let flat = [(0.0, -30.0), (100.0, -30.0), (100.0, 10.0), (0.0, 10.0)].map(|p| xf * Point::from(p));
            let outline = shapes::rectangle(LOCAL);
            let kinds = [
                ("point type", None),
                ("area type", Some(TextKind::Area { frame: outline.clone() })),
                ("type on a path", Some(TextKind::OnPath { path: outline, start: 0.0, end: None })),
            ];
            for (kind, outline) in kinds {
                let what = format!("{kind}, {how}");
                let n = typed(outline, xf);
                assert_near(n.drawn_corners(&symbols).unwrap(), flat, &what);
                assert_near(instance.drawn_corners(&symbols).unwrap(), flat, "an instance");
                let page = n.geometric_bounds().unwrap();
                let w = [0.002, 0.0, 1.0];
                let (n, instance) = (drawn_through(n, w), drawn_through(instance.clone(), w));
                let h = n.projection().unwrap();
                let want = flat.map(|p| h.apply(p).unwrap());
                assert_near(n.drawn_corners(&symbols).unwrap(), want, &what);
                assert_near(instance.drawn_corners(&symbols).unwrap(), want, "an instance in perspective");
                let (got, want) = (n.geometric_bounds().unwrap(), around(want));
                for (a, b) in [(got.x0, want.x0), (got.y0, want.y0), (got.x1, want.x1), (got.y1, want.y1)] {
                    assert!((a - b).abs() < 1e-9, "{what}: {got:?}, not {want:?}");
                }
                let page = h.map_rect_bbox(page).unwrap();
                assert!(page.height() > got.height() + 5.0, "{what}: {page:?} covers more than {got:?}");
            }
        }
    }

    /// Type that is only moved and scaled has the corners of its bounds, from the top left round to the
    /// bottom left, and mirrored type has the same corners from the top right. Type without characters
    /// placed by a transform that flattens it has finite corners.
    #[test]
    fn upright_type_has_the_corners_of_its_bounds() {
        let d = Document::new(500.0, 500.0);
        let symbols = d.symbol_boxes();
        let place = Affine::translate((200.0, 300.0));
        let n = typed(None, place * Affine::scale_non_uniform(2.0, 0.5));
        assert_eq!(n.geometric_bounds(), Some(Rect::new(200.0, 285.0, 400.0, 305.0)));
        assert_eq!(n.drawn_corners(&symbols), Some([(200.0, 285.0), (400.0, 285.0), (400.0, 305.0), (200.0, 305.0)].map(Point::from)));
        let mirrored = typed(None, place * Affine::scale_non_uniform(-1.0, 1.0));
        assert_eq!(mirrored.geometric_bounds(), Some(Rect::new(100.0, 270.0, 200.0, 310.0)));
        assert_eq!(mirrored.drawn_corners(&symbols), Some([(200.0, 270.0), (100.0, 270.0), (100.0, 310.0), (200.0, 310.0)].map(Point::from)));
        let mut empty = TextObject::point(Point::ORIGIN, "", Default::default());
        empty.xf = Affine::new([0.0, 0.0, 0.0, 0.0, 20.0, 30.0]);
        let empty = Node::new(NodeId(1), NodeKind::Text(Box::new(empty)));
        assert_eq!(empty.drawn_corners(&symbols), Some([Point::new(20.0, 30.0); 4]));
    }

    /// Turned type whose own box lies in front of the viewer is bounded by it as drawn, although a corner
    /// of its box on the flat page lies behind the viewer.
    #[test]
    fn turned_type_is_bounded_as_drawn_near_the_horizon() {
        let d = Document::new(500.0, 500.0);
        let n = typed(None, Affine::translate((200.0, 300.0)) * Affine::rotate(30f64.to_radians()));
        let page = n.geometric_bounds().unwrap();
        // The bottom right corner of the type's own box is at x + y = 640.3, that of the page box at 660.3.
        let n = drawn_through(n, [-1.0 / 650.0, -1.0 / 650.0, 1.0]);
        assert_eq!(n.projection().unwrap().map_rect_bbox(page), None);
        let corners = n.projected_corners(&d.symbol_boxes()).unwrap();
        assert_eq!(n.geometric_bounds(), Some(around(corners)));
    }

    /// The visual bounds of slanted type in perspective hold its character strokes, which are drawn
    /// through the projection with the glyphs, all round its own box.
    #[test]
    fn strokes_of_slanted_type_stay_in_its_visual_bounds() {
        let turn = Affine::rotate(-30f64.to_radians());
        let mut n = typed(None, Affine::translate((200.0, 300.0)) * turn * Affine::scale_non_uniform(0.5, 1.0));
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs[0].style.stroke = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        t.runs[0].style.stroke_width = 12.0;
        let (corners, margins) = (t.placed_corners().unwrap(), t.char_stroke_outsets());
        let projection = Some([1.0, 0.0, 0.0, -1.0, 1.0, 0.0, -0.0015, -0.0015, 1.0]);
        n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..PerspectiveAttachment::new("left", 0.0) }));
        let h = n.projection().unwrap();
        let visual = n.visual_bounds().unwrap().inflate(1e-6, 1e-6);
        for c in corners {
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let p = h.apply(c + craft_geom::Vec2::new(x * margins.x, y * margins.y)).unwrap();
                assert!(visual.contains(p), "{p:?} is not in {visual:?}");
            }
        }
    }

    /// Type in a turned round frame is drawn in the upright box around the frame, which is tight around
    /// its curves, also when an empty corner of the frame's own box lies behind the viewer. Type on a
    /// turned straight path, whose own box is a line, keeps the upright box around the path.
    #[test]
    fn a_turned_round_frame_is_drawn_in_its_upright_box() {
        let d = Document::new(500.0, 500.0);
        let symbols = d.symbol_boxes();
        let frame = shapes::ellipse(Rect::new(0.0, -30.0, 40.0, 10.0));
        let xf = Affine::translate((200.0, 300.0)) * Affine::rotate(45f64.to_radians());
        let n = typed(Some(TextKind::Area { frame }), xf);
        let b = n.geometric_bounds().unwrap();
        let flat = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(Point::from);
        assert_eq!(n.drawn_corners(&symbols), Some(flat));
        // The frame reaches x = 241.2, the right corner of its own box x = 249.5.
        for w in [[0.002, 0.0, 1.0], [-1.0 / 245.0, 0.0, 1.0]] {
            let n = drawn_through(n.clone(), w);
            let h = n.projection().unwrap();
            let want = flat.map(|p| h.apply(p).unwrap());
            assert_eq!(n.projected_corners(&symbols), Some(want));
            assert_eq!(n.geometric_bounds(), Some(around(want)));
        }
        let path = craft_geom::PathData::single(craft_geom::SubPath::polyline(&[Point::ORIGIN, Point::new(100.0, 0.0)], false));
        let n = typed(Some(TextKind::OnPath { path, start: 0.0, end: None }), xf);
        let b = n.geometric_bounds().unwrap();
        assert!(b.height() > 70.0, "{b:?} is as tall as the turned path");
        let upright = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(Point::from);
        assert_eq!(n.drawn_corners(&symbols), Some(upright));
    }
}
