//! The pieces of a mesh-warped image ([`vectorcraft_doc::NodeExtras::warp_piece`]) with a wider
//! overlap.
//!
//! A pixel shows none of the page below the image only when one piece covers it whole. The pieces
//! are stored with an overlap that is a share of their size, which can be much less than a pixel.
//! What draws them widens each one by the size of its pixels: the piece that holds a pixel's center
//! then covers that pixel whole. On the image's outer edge several widened pieces fill part of the
//! same pixel and add up to more than the image covers, so a renderer lets the pieces run past the
//! edge ([`spread_warp_piece`]) and cuts them together by [`warp_pieces_outline`].

use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape, SubPath, shapes};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::image_quad::Density;
use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeKind};

use crate::clip::{clip_outline_for_output, convex_intersection, signed_area};

/// Piece `n` of a mesh-warped image with the triangle that cuts its image (a clipping path or the
/// art of an opacity mask) widened by `reach` points along both axes, each way. It reaches past the
/// image's own frame only as far as the triangle does, so the image's outer edges stay. `None` when
/// `n` is not such a piece, or its image or the triangle has been changed.
pub fn widened_warp_piece(n: &Node, reach: f64) -> Option<Node> {
    widened(n, Affine::IDENTITY, |_| reach)
}

/// [`widened_warp_piece`] for a file, whose viewing size is not known: the piece reaches
/// [`Density::PAGE`]'s overlap past its triangle along both axes of the page. `placed` maps the
/// piece's coordinates to the page's. In a partly `translucent` image each piece is drawn through a
/// mask of the pieces above it that reach it, so there a piece reaches no further than its
/// triangle's shortest height, and a mask holds only near neighbors.
pub fn page_warp_piece(n: &Node, placed: Affine, translucent: bool) -> Option<Node> {
    let [a, b, c, d, ..] = placed.as_coeffs();
    let det = placed.determinant();
    let page = if det.is_finite() && det.abs() > 1e-12 { Affine::new([a, b, c, d, 0.0, 0.0]) } else { Affine::IDENTITY };
    let reach = Density::PAGE.overlap;
    widened(n, page, |t| if translucent { reach.min(shortest_height(t)) } else { reach })
}

/// The shortest height of triangle `t`: its area over half its longest side.
fn shortest_height(t: &[Point; 3]) -> f64 {
    let longest = t[0].distance(t[1]).max(t[1].distance(t[2])).max(t[2].distance(t[0]));
    if longest > 0.0 { (t[1] - t[0]).cross(t[2] - t[0]).abs() / longest } else { 0.0 }
}

/// [`widened_warp_piece`] along the axes of the space that the invertible linear map `page` leads
/// to, by the distance there that `reach` gives for the piece's triangle in it.
fn widened(n: &Node, page: Affine, reach: impl Fn(&[Point; 3]) -> f64) -> Option<Node> {
    let t = piece_triangle(n)?;
    let reach = reach(&t.map(|p| page * p));
    let wide = convex_intersection(&around(&t, page, reach), &piece_frame(n, &t)?);
    with_shape(n, &wide)
}

/// [`widened_warp_piece`] reaching past the image's own frame too. For drawing pieces whose image's
/// edge pixels go on past its frame and that [`warp_pieces_outline`] cuts together afterwards: each
/// piece that meets a pixel on the image's outer edge fills that pixel, and the outline alone gives
/// the edge its coverage. It stops at the sides of the frame that `within` names
/// ([`warp_pieces_edge_over`]).
pub fn spread_warp_piece(n: &Node, reach: f64, within: Sides) -> Option<Node> {
    let t = piece_triangle(n)?;
    let wide = around(&t, Affine::IDENTITY, reach);
    if within == Sides::default() {
        return with_shape(n, &wide);
    }
    let p = Pixels::new(n, &t)?;
    let frame = p.t.iter().fold(p.frame(), |r, q| r.union_pt(*q));
    let to_pixels = p.xf.inverse();
    let mut part = wide.iter().fold(frame, |r, q| r.union_pt(to_pixels * *q));
    if within.left {
        part.x0 = frame.x0;
    }
    if within.right {
        part.x1 = frame.x1;
    }
    if within.top {
        part.y0 = frame.y0;
    }
    if within.bottom {
        part.y1 = frame.y1;
    }
    with_shape(n, &convex_intersection(&wide, &frame_corners(p.xf, part)))
}

/// Sides of an image, as its pixels lie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Sides {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

/// Where the triangle of a piece lies in its image.
struct Pixels {
    /// The image's placement and size.
    xf: Affine,
    w: f64,
    h: f64,
    /// The triangle in image pixels.
    t: [Point; 3],
}

impl Pixels {
    /// For piece `n` cut by triangle `t`.
    fn new(n: &Node, t: &[Point; 3]) -> Option<Self> {
        let NodeKind::Image(im) = &n.warp_piece_image()?.kind else { return None };
        let to_pixels = im.xf.inverse();
        Some(Self { xf: im.xf, w: f64::from(im.width), h: f64::from(im.height), t: t.map(|p| to_pixels * p) })
    }

    fn frame(&self) -> Rect {
        Rect::new(0.0, 0.0, self.w, self.h)
    }

    /// The triangle's corners on or past each side of the image: left, right, top, bottom.
    fn on_sides(&self) -> [Vec<Point>; 4] {
        let (w, h) = (self.w, self.h);
        let on = |past: &dyn Fn(&Point) -> bool| self.t.iter().copied().filter(|p| past(p)).collect::<Vec<Point>>();
        [on(&|p| p.x <= w * 1e-6), on(&|p| p.x >= w * (1.0 - 1e-6)), on(&|p| p.y <= h * 1e-6), on(&|p| p.y >= h * (1.0 - 1e-6))]
    }
}

/// The outline of the area that `pieces` of a mesh-warped image show together: each one's triangle,
/// whole when it is given with `true`, else inside its image's own frame, and the shape that cuts a
/// piece whose triangle has been changed. A renderer adds up what each contour covers of a pixel, so
/// overlapping contours would cover the image's outer edge twice where two pieces meet on it: the
/// pieces that touch the edge are united.
pub fn warp_pieces_outline<'a>(pieces: impl IntoIterator<Item = (&'a Node, bool)>) -> BezPath {
    let (mut edge, mut inner) = (vec![], vec![]);
    for (n, whole) in pieces {
        if collapsed_warp_piece(n) {
            continue;
        }
        let Some((t, p)) = piece_triangle(n).and_then(|t| Some((t, Pixels::new(n, &t)?))) else {
            edge.extend(n.knockout_outline().and_then(|o| clip_outline_for_output(o)).map(|(p, rule)| (PathData::from_bezpath(&p), rule)));
            continue;
        };
        let mut shown = if whole { t.to_vec() } else { in_frame(n, &t).unwrap_or_default() };
        // All wound the same way, so the nonzero rule fills where the image folds over itself.
        if signed_area(&shown) < 0.0 {
            shown.reverse();
        }
        if shown.len() > 2 {
            let shape = PathData::single(SubPath::polyline(&shown, true));
            if p.on_sides().iter().all(Vec::is_empty) { inner.push(shape) } else { edge.push((shape, FillRule::NonZero)) }
        }
    }
    let paths: Vec<_> = edge.iter().map(|(p, rule)| (p, *rule)).collect();
    let mut out = match craft_pathops::try_unite_all_with(&paths, 1e-3) {
        Ok(united) => united.to_bezpath(),
        Err(_) => PathData::new(edge.into_iter().flat_map(|(p, _)| p.subpaths).collect()).to_bezpath(),
    };
    if out.area() < 0.0 {
        out = out.reverse_subpaths();
    }
    out.extend(PathData::new(inner.into_iter().flat_map(|p| p.subpaths).collect()).to_bezpath());
    out
}

/// For each of `pieces` of mesh-warped images, the sides of its image that it holds a part of where
/// they lie over or under another part of the image, as where a bend folds it, or another image. A
/// piece drawn past such a side would cover that other part.
pub fn warp_pieces_edge_over(pieces: &[Arc<Node>]) -> Vec<Sides> {
    struct Shown {
        /// The first piece of the image this one is cut from.
        first: usize,
        at: Pixels,
        bounds: Rect,
        /// What it shows on the page, and its bounds.
        page: Vec<Point>,
        page_bounds: Rect,
    }
    let bounds = |p: &[Point]| p.iter().skip(1).fold(p.first().map_or(Rect::ZERO, |p| Rect::from_points(*p, *p)), |r, p| r.union_pt(*p));
    let middle = |t: &[Point; 3]| Point::new((t[0].x + t[1].x + t[2].x) / 3.0, (t[0].y + t[1].y + t[2].y) / 3.0);
    // The images met so far: their pixels, and where in them their first piece is. A piece from the
    // same place starts another copy of the image.
    let mut images: Vec<((&str, u32, u32), Point, usize)> = vec![];
    let all: Vec<Option<Shown>> = pieces
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let t = piece_triangle(n)?;
            let NodeKind::Image(im) = &n.warp_piece_image()?.kind else { return None };
            let at = Pixels::new(n, &t)?;
            let page = in_frame(n, &t)?;
            let (from, m, bounds_px) = ((im.key.as_str(), im.width, im.height), middle(&at.t), bounds(&at.t));
            let known = images.iter().rev().find(|(k, ..)| *k == from);
            let first = match known {
                Some((_, start, first)) if start.distance(m) > 1e-2 * bounds_px.width().max(bounds_px.height()) => *first,
                _ => {
                    images.push((from, m, i));
                    i
                }
            };
            Some(Shown { first, bounds: bounds_px, page_bounds: bounds(&page), page, at })
        })
        .collect();
    // Pieces of one image that share a corner: their cells are at most one apart.
    let near = |a: &Shown, b: &Shown| {
        let d = a.bounds.center() - b.bounds.center();
        a.first == b.first && d.x.abs() <= 1.5 * a.bounds.width().max(b.bounds.width()) && d.y.abs() <= 1.5 * a.bounds.height().max(b.bounds.height())
    };
    let over = |s: &Shown| {
        let Pixels { xf, w, h, .. } = s.at;
        let (dx, dy) = (s.bounds.width() * 0.02, s.bounds.height() * 0.02);
        // Whether something else lies just past the image's edge along the corners `on` of it.
        let covered = |on: &[Point], past: &dyn Fn(Point) -> Point| {
            let middle = match on {
                [a, b] => Some(a.midpoint(*b)),
                _ => None,
            };
            on.iter().copied().chain(middle).any(|p| {
                let p = xf * past(Point::new(p.x.clamp(0.0, w), p.y.clamp(0.0, h)));
                all.iter().flatten().any(|o| o.page_bounds.contains(p) && !near(s, o) && polygon_contains(&o.page, p))
            })
        };
        let [left, right, top, bottom] = s.at.on_sides();
        Sides {
            left: covered(&left, &|p| Point::new(-dx, p.y)),
            right: covered(&right, &|p| Point::new(w + dx, p.y)),
            top: covered(&top, &|p| Point::new(p.x, -dy)),
            bottom: covered(&bottom, &|p| Point::new(p.x, h + dy)),
        }
    };
    all.iter().map(|s| s.as_ref().map(over).unwrap_or_default()).collect()
}

/// Is `p` inside convex polygon `poly`, wound either way?
fn polygon_contains(poly: &[Point], p: Point) -> bool {
    let sides = || poly.iter().zip(poly.iter().cycle().skip(1)).map(|(a, b)| (*b - *a).cross(p - *a));
    poly.len() > 2 && (sides().all(|c| c > 0.0) || sides().all(|c| c < 0.0))
}

/// Is `n` a piece of a mesh-warped image whose image the warp squeezed to a line or a point? It
/// shows nothing.
pub fn collapsed_warp_piece(n: &Node) -> bool {
    n.warp_piece_image().filter(|i| !i.is_distorted_image()).is_some_and(|i| matches!(&i.kind, NodeKind::Image(im) if collapsed(im.xf)))
}

/// Does `xf` map the plane to a line or a point?
fn collapsed(xf: Affine) -> bool {
    let det = xf.determinant();
    !(det.is_finite() && det.abs() > 1e-12)
}

/// The part of piece `n`'s triangle `t` inside its image's own frame.
fn in_frame(n: &Node, t: &[Point; 3]) -> Option<Vec<Point>> {
    let NodeKind::Image(im) = &n.warp_piece_image()?.kind else { return None };
    Some(convex_intersection(t, &frame_corners(im.xf, Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)))))
}

/// The corners of the triangle that cuts the image of piece `n`. `None` when `n` is not a piece of
/// a mesh-warped image, or its image or the triangle has been changed.
fn piece_triangle(n: &Node) -> Option<[Point; 3]> {
    let NodeKind::Image(im) = &n.warp_piece_image().filter(|i| !i.is_distorted_image())?.kind else { return None };
    if collapsed(im.xf) {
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
    triangle(outline)
}

/// Triangle `t` widened by `reach` along both axes, each way, of the space that the invertible
/// linear map `page` leads to.
fn around(t: &[Point; 3], page: Affine, reach: f64) -> Vec<Point> {
    let from_page = page.inverse();
    let steps = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| (from_page * Point::new(x * reach, y * reach)).to_vec2());
    shapes::convex_hull(t.iter().flat_map(|p| steps.map(|v| *p + v)).collect())
}

/// The corners of the frame of piece `n`'s image, made larger where the piece's triangle `t`
/// reaches past it.
fn piece_frame(n: &Node, t: &[Point; 3]) -> Option<[Point; 4]> {
    let NodeKind::Image(im) = &n.warp_piece_image()?.kind else { return None };
    let to_pixels = im.xf.inverse();
    let frame = t.iter().fold(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)), |r, p| r.union_pt(to_pixels * *p));
    Some(frame_corners(im.xf, frame))
}

/// The corners of `r`, in image pixels, where `xf` places them.
fn frame_corners(xf: Affine, r: Rect) -> [Point; 4] {
    [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| xf * Point::new(x, y))
}

/// Piece `n` with polygon `wide` in place of the triangle that cuts its image.
fn with_shape(n: &Node, wide: &[Point]) -> Option<Node> {
    if wide.len() < 3 || wide.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let mut n = n.clone();
    let widen = |shape: &mut Arc<Node>| {
        if let Some(path) = Arc::make_mut(shape).path_data_mut() {
            *path = PathData::single(SubPath::polyline(wide, true));
        }
    };
    if n.extras().mask.is_some() {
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
    use craft_geom::Vec2;
    use vectorcraft_doc::live::mesh_warp_image;
    use vectorcraft_doc::{Document, ImageBlob, ImageObject, NodeId};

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

    /// How far past its triangle piece `p` reaches across and down when it is written for a page.
    fn page_reach(p: &Node, placed: Affine, translucent: bool) -> [f64; 2] {
        let bounds = |n: &Node| n.knockout_outline().unwrap().path_data().unwrap().to_bezpath().bounding_box();
        let (own, wide) = (bounds(p), bounds(&page_warp_piece(p, placed, translucent).unwrap()));
        [(own.x0 - wide.x0).max(wide.x1 - own.x1), (own.y0 - wide.y0).max(wide.y1 - own.y1)]
    }

    #[test]
    fn a_piece_for_a_page_reaches_half_a_point_on_the_page() {
        for masked in [false, true] {
            let all = pieces(masked);
            // A piece in the second row and column of cells, away from the image's edges.
            let p = &all[10];
            for translucent in [false, true] {
                let reach = |placed| page_reach(p, placed, translucent);
                for (placed, want) in [
                    (Affine::IDENTITY, [0.5, 0.5]),
                    (Affine::scale(0.25), [2.0, 2.0]),
                    (Affine::scale(5.0), [0.1, 0.1]),
                    // Drawn a quarter as wide, the piece still reaches half a point each way.
                    (Affine::scale_non_uniform(0.25, 1.0), [2.0, 0.5]),
                    (Affine::scale(0.0), [0.5, 0.5]),
                ] {
                    let [x, y] = reach(placed);
                    assert!((x - want[0]).abs() < 1e-3 && (y - want[1]).abs() < 1e-3, "masked {masked}, {placed:?}: {x}, {y}");
                }
            }
            // The cells are 10 pt: each triangle's shortest height is 10 / √2 pt.
            assert!((page_reach(p, Affine::scale(0.05), true)[0] - 50.0_f64.sqrt()).abs() < 0.5, "masked {masked}");
            assert!(page_reach(p, Affine::scale(0.05), false)[0] > 9.0, "masked {masked}");
        }
    }

    #[test]
    fn widened_pieces_show_through_only_near_clear_pixels() {
        // 40 × 40 pixels at a point each, clear in the top left corner.
        let pixels: Vec<u8> = (0..40 * 40).flat_map(|i| [0, 0, 0, if i % 40 < 3 && i / 40 < 3 { 0 } else { 255 }]).collect();
        let layout = craft_image_codecs::ChannelLayout::Rgba;
        let pixels = craft_image_codecs::Image::from_raw(40, 40, layout, craft_image_codecs::SampleType::U8, pixels).unwrap();
        let png = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert("k".into(), ImageBlob::png(png));
        let im =
            ImageObject { key: "k".into(), width: 40, height: 40, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        for masked in [false, true] {
            let group = mesh_warp_image(&n, &im, &|p| p, 4, false, masked);
            let wide: Vec<Node> = group.children().unwrap().iter().map(|c| page_warp_piece(c, Affine::IDENTITY, true).unwrap()).collect();
            assert_eq!(wide.len(), 32);
            let seams = crate::WarpSeams::new(&doc, &wide.iter().collect::<Vec<_>>());
            // The two triangles of the first cell, and those of the last one.
            assert!(seams.shows_through(0, 1), "masked {masked}");
            assert!(!seams.shows_through(30, 31), "masked {masked}");
        }
    }

    #[test]
    fn a_spread_piece_fills_every_pixel_it_touches_past_the_image_too() {
        for masked in [false, true] {
            for p in pieces(masked) {
                let c = triangle(p.knockout_outline().unwrap()).unwrap();
                let wide = spread_warp_piece(&p, 1.0, Sides::default()).unwrap();
                // Kept within the image's left side, it stops there and nowhere else.
                let kept = spread_warp_piece(&p, 1.0, Sides { left: true, ..Sides::default() }).unwrap();
                let (b, all) = [&kept, &wide].map(|n| n.knockout_outline().unwrap().path_data().unwrap().to_bezpath().bounding_box()).into();
                assert!(b.x0 >= all.x0.max(-0.5) - 1e-9, "masked {masked}: {b:?}");
                assert!((b.x1 - all.x1).abs() < 1e-9 && (b.y1 - all.y1).abs() < 1e-9, "masked {masked}: {b:?}, {all:?}");
                let shape = wide.knockout_outline().unwrap().path_data().unwrap().to_bezpath();
                for at in c {
                    for (x, y) in [(-0.99, -0.99), (0.99, -0.99), (0.99, 0.99), (-0.99, 0.99)] {
                        let q = at + Vec2::new(x, y);
                        assert!(shape.contains(q), "masked {masked}: {q:?} by {at:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_outline_of_the_pieces_is_the_image_where_they_overlap_too() {
        for masked in [false, true] {
            let mut pieces = pieces(masked);
            let bounds = Rect::new(0.0, 0.0, 40.0, 40.0);
            // Whole, the triangles reach a little past the image.
            let whole = warp_pieces_outline(pieces.iter().map(|p| (&**p, true))).bounding_box();
            assert!(whole.x0 < -0.05 && whole.y1 > 40.05 && bounds.inflate(0.5, 0.5).contains_rect(whole), "masked {masked}: {whole:?}");
            let outline = warp_pieces_outline(pieces.iter().map(|p| (&**p, false)));
            let b = outline.bounding_box();
            assert!((b.x0 - bounds.x0).abs() < 1e-3 && (b.y0 - bounds.y0).abs() < 1e-3, "masked {masked}: {b:?}");
            assert!((b.x1 - bounds.x1).abs() < 1e-3 && (b.y1 - bounds.y1).abs() < 1e-3, "masked {masked}: {b:?}");
            // The pieces' overlap is not counted twice along the image's edge.
            for i in 0..80 {
                let at = 0.23 + f64::from(i) * 0.5;
                for q in [Point::new(at, 0.01), Point::new(at, 39.99), Point::new(0.01, at), Point::new(39.99, at)] {
                    assert_eq!(outline.winding(q).abs(), 1, "masked {masked}: {q:?}");
                }
            }
            // The image folded over itself: its left half lies on its right half, turned over, so
            // those pieces' triangles run the other way around.
            let im = pieces[0].warp_piece_image().unwrap().clone();
            let NodeKind::Image(im) = im.kind else { panic!("an image") };
            let im = ImageObject { xf: Affine::scale(5.0), ..*im };
            let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
            let fold = |p: Point| Point::new(20.0 + (p.x - 20.0).abs(), p.y);
            pieces = mesh_warp_image(&n, &im, &fold, 4, false, masked).children().unwrap().to_vec();
            let outline = warp_pieces_outline(pieces.iter().map(|p| (&**p, false)));
            // The image's left edge lies along its right edge, not over another part of it.
            assert!(warp_pieces_edge_over(&pieces).iter().all(|over| *over == Sides::default()), "masked {masked}");
            // The edges of a copy of the image, moved by half a cell, lie over the first one.
            let moved = |p: Point| Point::new(p.x + 5.0, p.y + 5.0);
            let mut copies: Vec<Arc<Node>> = mesh_warp_image(&n, &im, &|p| p, 4, false, masked).children().unwrap().to_vec();
            copies.extend(mesh_warp_image(&n, &im, &moved, 4, false, masked).children().unwrap().iter().cloned());
            let over = warp_pieces_edge_over(&copies);
            assert!(over[..32].iter().any(|o| o.right) && over[..32].iter().all(|o| !o.left && !o.top), "masked {masked}: {over:?}");
            assert!(over[32..].iter().any(|o| o.left) && over[32..].iter().all(|o| !o.right && !o.bottom), "masked {masked}: {over:?}");
            // Folded at 28 pt, the left edge lies over the image at 56 pt less its right part.
            let fold = |p: Point| Point::new(if p.x < 28.0 { 28.0 - (28.0 - p.x) * 0.3 } else { 28.0 - (p.x - 28.0) }, p.y);
            let folded = mesh_warp_image(&n, &im, &fold, 4, false, masked).children().unwrap().to_vec();
            let over = warp_pieces_edge_over(&folded);
            for (p, over) in folded.iter().zip(over) {
                let NodeKind::Image(im) = &p.warp_piece_image().unwrap().kind else { panic!("an image") };
                let t = triangle(p.knockout_outline().unwrap()).unwrap().map(|q| im.xf.inverse() * q);
                let left = t.iter().filter(|q| q.x < 0.01).count();
                assert!(!over.right && !over.top && !over.bottom, "masked {masked}: {t:?}, {over:?}");
                assert!(!over.left || left > 0, "masked {masked}: {t:?} holds none of the left edge");
                assert!(over.left || left < 2, "masked {masked}: {t:?} lies over the image");
            }
            for i in 0..20 {
                for j in 0..40 {
                    let q = Point::new(20.51 + f64::from(i) * 0.97, 0.53 + f64::from(j) * 0.97);
                    assert!(outline.winding(q) != 0, "masked {masked}: {q:?}");
                }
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
        assert!(spread_warp_piece(&reshaped, 1.0, Sides::default()).is_none());
    }
}
