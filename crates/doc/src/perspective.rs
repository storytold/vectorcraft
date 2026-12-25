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

    /// `b` (flat bounds) as drawn: the box of its projection for type and symbols in perspective.
    pub(crate) fn projected(&self, b: Option<Rect>) -> Option<Rect> {
        match (self.projection(), b) {
            (Some(h), Some(b)) => h.map_rect_bbox(b).or(Some(b)),
            (_, b) => b,
        }
    }

    /// The corners of the box a symbol instance or type is drawn in, on the page (top left, top
    /// right, bottom right, bottom left): an instance's art box (measured from `symbols`, or
    /// `SYMBOL_SQUARE` when it has none) placed by its transform, and type's flat bounds, both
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
            NodeKind::Text(t) => {
                let b = t.bounds()?;
                Some([(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(|(x, y)| Point::new(x, y)))
            }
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
