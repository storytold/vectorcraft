//! The pieces of a mesh-warped image ([`vectorcraft_doc::NodeExtras::warp_piece`]) with a wider
//! overlap.
//!
//! A pixel shows none of the page below the image only when one piece covers it whole. The pieces
//! are stored with an overlap that is a share of their size, which can be much less than a pixel.
//! What draws them widens each one by the size of its pixels: the piece that holds a pixel's center
//! then covers that pixel whole.

use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, SubPath, Vec2, shapes};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeKind};

use crate::clip::convex_intersection;

/// Piece `n` of a mesh-warped image with the triangle that cuts its image (a clipping path or the
/// art of an opacity mask) widened by `reach` points along both axes, each way. It reaches past the
/// image's own frame only as far as the triangle does, so the image's outer edges stay. `None` when
/// `n` is not such a piece, or its image or the triangle has been changed.
pub fn widened_warp_piece(n: &Node, reach: f64) -> Option<Node> {
    let NodeKind::Image(im) = &n.warp_piece_image().filter(|i| !i.is_distorted_image())?.kind else { return None };
    let det = im.xf.determinant();
    if !(det.is_finite() && det.abs() > 1e-12) {
        return None;
    }
    let masked = n.extras().mask.is_some();
    // A piece with another mask than the triangle that cuts its image is drawn as it is.
    if masked && !matches!(n.kind, NodeKind::Image(_)) {
        return None;
    }
    let outline = n.knockout_outline()?;
    let plain = if masked { flat(&outline.appearance) } else { outline.appearance.items.is_empty() };
    if !(plain && outline.appearance.effects.is_empty()) {
        return None;
    }
    let t = triangle(outline)?;
    let around = t.iter().flat_map(|p| [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| *p + Vec2::new(x, y) * reach)).collect();
    let to_pixels = im.xf.inverse();
    let frame = t.iter().fold(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)), |r, p| r.union_pt(to_pixels * *p));
    let corners = [(frame.x0, frame.y0), (frame.x1, frame.y0), (frame.x1, frame.y1), (frame.x0, frame.y1)].map(|(x, y)| im.xf * Point::new(x, y));
    let wide = convex_intersection(&shapes::convex_hull(around), &corners);
    if wide.len() < 3 || wide.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let mut n = n.clone();
    let widen = |shape: &mut Arc<Node>| {
        if let Some(path) = Arc::make_mut(shape).path_data_mut() {
            *path = PathData::single(SubPath::polyline(&wide, true));
        }
    };
    if masked {
        widen(&mut n.extras_mut().mask.as_deref_mut()?.art);
    } else {
        widen(n.children_mut()?.first_mut()?);
    }
    Some(n)
}

/// Does `a` paint only fills of solid colors, which look the same over any shape?
fn flat(a: &Appearance) -> bool {
    a.items.iter().all(|i| match i {
        AppearanceItem::Fill(f) => matches!(f.paint, Paint::Solid { .. } | Paint::None) && f.effects.is_empty(),
        AppearanceItem::Stroke(s) => matches!(s.paint, Paint::None),
    })
}

/// The corners of path `n` when it is one closed triangle with straight sides.
fn triangle(n: &Node) -> Option<[Point; 3]> {
    let NodeKind::Path { path, live: None, guide: false, .. } = &n.kind else { return None };
    let [sp] = path.subpaths.as_slice() else { return None };
    if !sp.closed || sp.anchors.len() != 3 {
        return None;
    }
    let corner = |i: usize| {
        let a = &sp.anchors[i];
        (a.h_in == a.p && a.h_out == a.p && a.p.is_finite()).then_some(a.p)
    };
    Some([corner(0)?, corner(1)?, corner(2)?])
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Affine, Shape};
    use vectorcraft_doc::live::mesh_warp_image;
    use vectorcraft_doc::{ImageObject, NodeId};

    /// The pieces of a 40 × 40 pt image at (0, 0) cut into 4 × 4 cells.
    fn pieces(masked: bool) -> Vec<Arc<Node>> {
        let im =
            ImageObject { key: "k".into(), width: 8, height: 8, xf: Affine::scale(5.0), link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        mesh_warp_image(&n, &im, &|p| p, 4, false, masked).children().unwrap().to_vec()
    }

    #[test]
    fn a_widened_piece_reaches_past_its_triangle_inside_the_image() {
        for masked in [false, true] {
            let pieces = pieces(masked);
            assert_eq!(pieces.len(), 32);
            for p in &pieces {
                let c = triangle(p.knockout_outline().unwrap()).unwrap();
                let wide = widened_warp_piece(p, 1.0).unwrap();
                let shape = wide.knockout_outline().unwrap().path_data().unwrap().to_bezpath();
                // The pixels of 2 pt around the triangle's corners and its middle are covered, where
                // the image has them.
                let middle = Point::new((c[0].x + c[1].x + c[2].x) / 3.0, (c[0].y + c[1].y + c[2].y) / 3.0);
                for at in [c[0], c[1], c[2], middle] {
                    for (x, y) in [(-0.99, -0.99), (0.99, -0.99), (0.99, 0.99), (-0.99, 0.99)] {
                        let q = at + Vec2::new(x, y);
                        let inside = q.x > 0.0 && q.y > 0.0 && q.x < 40.0 && q.y < 40.0;
                        assert!(!inside || shape.contains(q), "masked {masked}: {q:?} by {at:?}");
                    }
                }
                let own = c.iter().fold(Rect::new(0.0, 0.0, 40.0, 40.0), |r, p| r.union_pt(*p));
                let b = shape.bounding_box();
                assert!(own.inflate(1e-9, 1e-9).contains_rect(b), "masked {masked}: {b:?} past the image");
            }
        }
    }

    #[test]
    fn other_objects_and_reshaped_pieces_are_not_widened() {
        let piece = pieces(false).swap_remove(0);
        let mut plain = (*piece).clone();
        plain.extras_mut().warp_piece = false;
        assert!(widened_warp_piece(&plain, 1.0).is_none());
        let mut reshaped = (*piece).clone();
        let clip = Arc::make_mut(&mut reshaped.children_mut().unwrap()[0]);
        let NodeKind::Path { path, .. } = &mut clip.kind else { panic!("a path") };
        *path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        assert!(widened_warp_piece(&reshaped, 1.0).is_none());
    }
}
