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

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape, SubPath, Vec2, shapes};
use vectorcraft_doc::color::{BlendMode, Paint};
use vectorcraft_doc::image_quad::Density;
use vectorcraft_doc::{Appearance, AppearanceItem, ImageObject, Node, NodeKind, OpacityMask};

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
/// ([`warp_pieces_edge_over`]). A piece whose image is placed too small to widen comes back as it is,
/// so it is drawn with the others.
pub fn spread_warp_piece(n: &Node, reach: f64, within: Sides) -> Option<Node> {
    let NodeKind::Image(im) = &n.warp_piece_image()?.kind else { return None };
    if too_small_to_widen(im.xf) {
        // Wound as the wider pieces are.
        let mut t = stored_triangle(n)?;
        if (signed_area(&t) > 0.0) != (signed_area(&around(&t, Affine::IDENTITY, reach)) > 0.0) {
            t.reverse();
        }
        return with_shape(n, &t);
    }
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
        if collapsed_image(n) {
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
    // The union drops slivers thinner than its precision, so an image smaller than a point is united
    // enlarged.
    let area = edge.iter().filter_map(|(p, _)| p.control_bounds()).reduce(|a, b| a.union(b)).unwrap_or_default();
    let size = area.width().max(area.height());
    let enlarge = if size > 0.0 && size < 1.0 { Affine::scale(100.0 / size) * Affine::translate(-area.origin().to_vec2()) } else { Affine::IDENTITY };
    for (p, _) in &mut edge {
        p.transform(enlarge);
    }
    let paths: Vec<_> = edge.iter().map(|(p, rule)| (p, *rule)).collect();
    let mut out = match craft_pathops::try_unite_all_with(&paths, 1e-3) {
        Ok(united) => united.to_bezpath(),
        Err(_) => PathData::new(edge.into_iter().flat_map(|(p, _)| p.subpaths).collect()).to_bezpath(),
    };
    out.apply_affine(enlarge.inverse());
    if out.area() < 0.0 {
        out = out.reverse_subpaths();
    }
    out.extend(PathData::new(inner.into_iter().flat_map(|p| p.subpaths).collect()).to_bezpath());
    out
}

/// The bounds of points `p`.
fn bounds(p: &[Point]) -> Rect {
    p.iter().skip(1).fold(p.first().map_or(Rect::ZERO, |p| Rect::from_points(*p, *p)), |r, p| r.union_pt(*p))
}

/// The mesh-warped image that each of `pieces` is cut from, counted from 0. `None` for a piece whose
/// image the warp squeezed to a line or a point. A piece whose image was replaced with other art
/// counts with the piece before it. A piece from the same place in the same pixels as
/// the first piece of an image starts another copy of it.
pub fn warp_piece_images(pieces: &[Arc<Node>]) -> Vec<Option<usize>> {
    /// An image's pixels: its key, width and height.
    type Source<'a> = (&'a str, u32, u32);
    // The images met so far, and the middle of each one's first piece in image pixels.
    let mut images: Vec<(Source, Option<Point>)> = vec![];
    // The middle and the size of a piece in image pixels.
    let place = |n: &Node| {
        let t = Pixels::new(n, &piece_triangle(n)?)?.t;
        let size = bounds(&t);
        Some((t[0].lerp(t[1].midpoint(t[2]), 2.0 / 3.0), size.width().max(size.height())))
    };
    // The image of the piece before.
    let mut before = None;
    pieces
        .iter()
        .map(|n| {
            if collapsed_image(n) {
                return None;
            }
            let Some(NodeKind::Image(im)) = n.warp_piece_image().map(|i| &i.kind) else { return before };
            let source = (im.key.as_str(), im.width, im.height);
            let at = place(n);
            let last = images.iter().rposition(|(s, _)| *s == source);
            let copy = |first: Option<Point>| first.zip(at).is_some_and(|(first, (middle, size))| first.distance(middle) <= 1e-2 * size);
            let image = last.filter(|i| !copy(images[*i].1)).unwrap_or(images.len());
            let middle = at.map(|(middle, _)| middle);
            match images.get_mut(image) {
                Some((_, first)) => *first = first.or(middle),
                None => images.push((source, middle)),
            }
            before = Some(image);
            before
        })
        .collect()
}

/// For each of `pieces` of mesh-warped images (`images`, [`warp_piece_images`]), the sides of its
/// image that it stops at when it is drawn `reach` past its triangle ([`spread_warp_piece`]). It
/// stops at a side where it would cover another part of the same image, as where a bend folds the
/// image or brings two of its edges together, and at a side that a piece beside it holds and it does
/// not: that piece fills the pixels there. The outline of its own image keeps a piece out of other
/// images.
pub fn warp_pieces_edge_over(pieces: &[Arc<Node>], images: &[Option<usize>], reach: f64) -> Vec<Sides> {
    struct Shown {
        /// The image this piece is cut from.
        image: usize,
        triangle: [Point; 3],
        at: Pixels,
        /// Whether it holds a corner on the left, right, top and bottom side of the image.
        on: [bool; 4],
        bounds: Rect,
        /// What it shows on the page, and its bounds.
        page: Vec<Point>,
        page_bounds: Rect,
    }
    let all: Vec<Option<Shown>> = pieces
        .iter()
        .zip(images)
        .map(|(n, image)| {
            let triangle = piece_triangle(n)?;
            let at = Pixels::new(n, &triangle)?;
            let page = in_frame(n, &triangle)?;
            let on = at.on_sides().map(|corners| !corners.is_empty());
            Some(Shown { image: (*image)?, triangle, on, bounds: bounds(&at.t), page_bounds: bounds(&page), page, at })
        })
        .collect();
    // How far `reach` goes in the pixels of each image, on average over the area it shows, so a part
    // that the warp squeezed thin does not count for more than it shows: the sums of the pixels along
    // both axes and of the areas.
    let mut reaches = vec![(Vec2::ZERO, 0.0); images.iter().flatten().max().map_or(0, |last| last + 1)];
    for s in all.iter().flatten() {
        let [a, b, c, d, ..] = s.at.xf.inverse().as_coeffs();
        let area = signed_area(&s.page).abs();
        if let Some((sum, whole)) = reaches.get_mut(s.image) {
            *sum += Vec2::new(a.abs() + c.abs(), b.abs() + d.abs()) * reach * area;
            *whole += area;
        }
    }
    let over = |s: &Shown| {
        let Pixels { xf, w, h, .. } = s.at;
        let wide = around(&s.triangle, Affine::IDENTITY, reach);
        let to_pixels = xf.inverse();
        let all_px = bounds(&wide.iter().map(|p| to_pixels * *p).collect::<Vec<_>>());
        // Whether piece `o` is no further away than the cell beside this one, and `along` as much
        // further.
        let near = |o: &Shown, along: Vec2| {
            let v = s.bounds.center() - o.bounds.center();
            v.x.abs() <= 1.5 * s.bounds.width().max(o.bounds.width()) + along.x
                && v.y.abs() <= 1.5 * s.bounds.height().max(o.bounds.height()) + along.y
        };
        let twice = reaches.get(s.image).filter(|(_, whole)| *whole > 0.0).map_or(Vec2::ZERO, |(sum, whole)| *sum * 2.0 / *whole);
        // Whether the piece stops at side `side` of the image (as in `on`): `past` is what it reaches
        // of the image's plane past that side.
        let stops = |side: usize, past: Rect| {
            if past.width() <= 0.0 || past.height() <= 0.0 {
                return false;
            }
            // Pieces within twice the image's reach are one stretch of it with this piece, as where
            // the edge curves inward. A piece turned over lies across a fold from this one, and
            // counts so along the side only.
            let along = if side < 2 { Vec2::new(0.0, twice.y) } else { Vec2::new(twice.x, 0.0) };
            if !s.on[side] {
                let across = if side < 2 { Vec2::new(f64::INFINITY, 0.0) } else { Vec2::new(0.0, f64::INFINITY) };
                return all.iter().flatten().any(|o| o.image == s.image && o.on[side] && near(o, across));
            }
            let part = convex_intersection(&wide, &frame_corners(xf, past));
            let part_bounds = bounds(&part);
            let touching = (1e-6 * reach * reach).max(1e-9);
            part.len() > 2
                && all.iter().flatten().any(|o| {
                    o.image == s.image
                        && o.page_bounds.overlaps(part_bounds)
                        && !near(o, if (o.at.xf.determinant() > 0.0) == (xf.determinant() > 0.0) { twice } else { along })
                        && signed_area(&convex_intersection(&part, &o.page)).abs() > touching
                })
        };
        Sides {
            left: stops(0, Rect { x1: 0.0, ..all_px }),
            right: stops(1, Rect { x0: w, ..all_px }),
            top: stops(2, Rect { y1: 0.0, ..all_px }),
            bottom: stops(3, Rect { y0: h, ..all_px }),
        }
    };
    all.iter().map(|s| s.as_ref().map(over).unwrap_or_default()).collect()
}

/// Is `n` a piece of a mesh-warped image that shows nothing: the warp squeezed its image to a line
/// or a point, and its clipping path has no paint of its own?
pub fn collapsed_warp_piece(n: &Node) -> bool {
    collapsed_image(n)
        && n.children().and_then(|c| c.first()).is_none_or(|clip| {
            let paint = clip.clip_paint();
            paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none()
        })
}

/// Did the warp squeeze the image of piece `n` to a line or a point?
fn collapsed_image(n: &Node) -> bool {
    n.warp_piece_image().filter(|i| !i.is_distorted_image()).is_some_and(|i| matches!(&i.kind, NodeKind::Image(im) if collapsed(im)))
}

/// Does `im`'s placement squeeze it to a line or a point? How thick the image is across is compared
/// with its length and with where it lies, which bound how exactly its corners are known. An image
/// that is only small is not squeezed: it shows when the view is enlarged enough.
fn collapsed(im: &ImageObject) -> bool {
    let [a, b, c, d, e, f] = im.xf.as_coeffs();
    let size = f64::from(im.width.max(im.height));
    let length = a.hypot(b).max(c.hypot(d));
    let det = im.xf.determinant();
    !(det.is_finite() && det.abs() * size > 1e-12 * length * (length * size + e.abs() + f.abs()))
}

/// Does a piece of a mesh-warped image keep its stored triangle because `xf` places its image too
/// small to widen it?
fn too_small_to_widen(xf: Affine) -> bool {
    xf.determinant().abs() <= 1e-12
}

/// Does the opacity mask that cuts piece `n` of a mesh-warped image show the image less than whole
/// inside its art?
pub(crate) fn mask_dims(n: &Node) -> bool {
    n.extras().mask.as_deref().is_some_and(|m| !m.disabled && !opaque_white(m))
}

/// Does opacity mask `m` show the art whole inside its own art and hide it outside: one opaque white
/// fill, with Clip on and Invert off?
fn opaque_white(m: &OpacityMask) -> bool {
    let a = &m.art;
    let shows = |p: &Paint| !matches!(p, Paint::None);
    let white = |p: &Paint| matches!(p, Paint::Solid { color, .. } if color.to_rgb_uncalibrated().iter().all(|c| *c > 0.999));
    let mut fills = 0;
    for i in &a.appearance.items {
        match i {
            AppearanceItem::Fill(f) if f.visible && shows(&f.paint) => {
                if !(white(&f.paint) && f.opacity >= 1.0 && f.blend == BlendMode::Normal && f.effects.is_empty()) {
                    return false;
                }
                fills += 1;
            }
            AppearanceItem::Stroke(s) if s.visible && shows(&s.paint) => return false,
            _ => {}
        }
    }
    m.clip && !m.invert && fills > 0 && a.visible && a.has_default_transparency() && a.appearance.effects.is_empty()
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
    if collapsed(im) || too_small_to_widen(im.xf) { None } else { stored_triangle(n) }
}

/// [`piece_triangle`] whatever the size of the piece.
fn stored_triangle(n: &Node) -> Option<[Point; 3]> {
    n.warp_piece_image().filter(|i| !i.is_distorted_image())?;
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
    use crate::warp_pieces_translucent;
    use vectorcraft_doc::color::Color;
    use vectorcraft_doc::live::mesh_warp_image;
    use vectorcraft_doc::{Document, ImageBlob, NodeId};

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
            assert!(edges(&pieces, 0.5).iter().all(|over| *over == Sides::default()), "masked {masked}");
            // The edges of a copy of the image, moved by half a cell, lie over the first one, which
            // is another image.
            let moved = |p: Point| Point::new(p.x + 5.0, p.y + 5.0);
            let mut copies: Vec<Arc<Node>> = mesh_warp_image(&n, &im, &|p| p, 4, false, masked).children().unwrap().to_vec();
            copies.extend(mesh_warp_image(&n, &im, &moved, 4, false, masked).children().unwrap().iter().cloned());
            let images = warp_piece_images(&copies);
            assert!(images[..32].iter().all(|i| *i == Some(0)) && images[32..].iter().all(|i| *i == Some(1)), "masked {masked}: {images:?}");
            assert!(edges(&copies, 0.5).iter().all(|over| *over == Sides::default()), "masked {masked}");
            // The order the pieces are drawn in does not split an image.
            copies.reverse();
            let images = warp_piece_images(&copies);
            assert!(images[..32].iter().all(|i| *i == Some(0)) && images[32..].iter().all(|i| *i == Some(1)), "masked {masked}: {images:?}");
            // The triangle of an image's first piece was reshaped, and the image of another replaced.
            copies.reverse();
            for copy in 0..2 {
                let quad = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (4.0, 6.0)].map(|(x, y)| Point::new(x, y));
                copies[32 * copy] = Arc::new(with_shape(&copies[32 * copy], &quad).unwrap());
            }
            if !masked {
                let art = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default());
                Arc::make_mut(&mut copies[9]).children_mut().unwrap()[1] = Arc::new(art);
            }
            let images = warp_piece_images(&copies);
            assert!(images[..32].iter().all(|i| *i == Some(0)) && images[33..].iter().all(|i| *i == Some(1)), "masked {masked}: {images:?}");
            // Folded at 28 pt, the left edge lies over the image at 56 pt less its right part.
            let fold = |p: Point| Point::new(if p.x < 28.0 { 28.0 - (28.0 - p.x) * 0.3 } else { 28.0 - (p.x - 28.0) }, p.y);
            let folded = mesh_warp_image(&n, &im, &fold, 4, false, masked).children().unwrap().to_vec();
            let over = edges(&folded, 0.1);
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

    /// The sides that `pieces` stop at drawn `reach` past their triangles.
    fn edges(pieces: &[Arc<Node>], reach: f64) -> Vec<Sides> {
        warp_pieces_edge_over(pieces, &warp_piece_images(pieces), reach)
    }

    /// The image of [`pieces`] pushed through `f`, as 4 × 4 cells.
    fn bent(f: &dyn Fn(Point) -> Point, xf: Affine, masked: bool) -> Vec<Arc<Node>> {
        let im = ImageObject { key: "k".into(), width: 8, height: 8, xf, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        mesh_warp_image(&n, &im, f, 4, false, masked).children().unwrap().to_vec()
    }

    #[test]
    fn a_piece_stops_where_its_reach_meets_another_part_of_the_image() {
        // The image bent into a ring whose ends are about 4 pt apart.
        let ring = |p: Point| {
            let (angle, r) = (p.x / 40.0 * 0.98 * std::f64::consts::TAU, 40.0 - p.y / 4.0);
            Point::new(r * angle.cos(), r * angle.sin())
        };
        for masked in [false, true] {
            let ring = bent(&ring, Affine::scale(5.0), masked);
            assert!(edges(&ring, 0.5).iter().all(|over| *over == Sides::default()), "masked {masked}");
            let over = edges(&ring, 6.0);
            assert!(over.iter().any(|o| o.left) && over.iter().any(|o| o.right), "masked {masked}: {over:?}");
        }
        // The first column is squeezed to a tenth of a point and its left edge folded over the third,
        // which is within twice the longer reach.
        let fold = |p: Point| {
            let x = match p.x {
                x if x < 10.0 => 25.0 + (10.0 - x) * 0.01,
                x if x < 20.0 => 25.0 - (x - 10.0) * 0.5,
                x => x,
            };
            Point::new(x, p.y)
        };
        for masked in [false, true] {
            let folded = bent(&fold, Affine::scale(5.0), masked);
            for reach in [0.5, 6.0] {
                let mut first = 0;
                for (p, over) in folded.iter().zip(edges(&folded, reach)) {
                    let at = Pixels::new(p, &piece_triangle(p).unwrap()).unwrap();
                    if !at.on_sides()[0].is_empty() {
                        first += 1;
                        assert!(over.left, "masked {masked}, reach {reach}: {:?}", at.t);
                    }
                }
                assert_eq!(first, 8, "masked {masked}");
            }
        }
        // The first column is squeezed to a line, so the second one is the edge that shows.
        let pinch = |p: Point| Point::new(p.x.max(10.0), p.y);
        for masked in [false, true] {
            assert!(edges(&bent(&pinch, Affine::scale(5.0), masked), 12.0).iter().all(|o| !o.left), "masked {masked}");
            let whole = edges(&bent(&|p| p, Affine::scale(5.0), masked), 12.0);
            assert!(whole.iter().any(|o| o.left), "masked {masked}");
        }
    }

    #[test]
    fn only_an_image_squeezed_to_a_line_shows_nothing() {
        for masked in [false, true] {
            // 8 pixels over 4 millionths of a point: its area in points is below the limit for
            // widening, and it shows in an enlarged view.
            for p in bent(&|p| p, Affine::scale(5e-7), masked) {
                assert!(!collapsed_warp_piece(&p), "masked {masked}");
                assert!(widened_warp_piece(&p, 1.0).is_none(), "masked {masked}");
                // It is drawn with the other pieces, its triangle as it is.
                let drawn = spread_warp_piece(&p, 1.0, Sides::default()).unwrap();
                assert_eq!(triangle(drawn.knockout_outline().unwrap()), triangle(p.knockout_outline().unwrap()), "masked {masked}");
            }
            let small = bent(&|p| p, Affine::scale(5e-6), masked);
            let b = warp_pieces_outline(small.iter().map(|p| (&**p, false))).bounding_box();
            assert!((b.width() - 4e-5).abs() < 1e-7 && (b.height() - 4e-5).abs() < 1e-7, "masked {masked}: {b:?}");
            assert!(bent(&|p| Point::new(p.x, 3.0), Affine::scale(5.0), masked).iter().all(|p| collapsed_warp_piece(p)), "masked {masked}");
            // Far from the origin the corners of a slanted line are rounded off it.
            let line = |p: Point| Point::new(1e4 + 0.37 * (p.x + p.y), 1e4 + 0.21 * (p.x + p.y));
            assert!(bent(&line, Affine::scale(5.0), masked).iter().all(|p| collapsed_warp_piece(p)), "masked {masked}");
        }
        // A clipping path that was given a paint shows it over a squeezed image too.
        let mut painted = (*bent(&|p| Point::new(p.x, 3.0), Affine::scale(5.0), false)[0]).clone();
        let paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Arc::make_mut(&mut painted.children_mut().unwrap()[0]).appearance = paint.into();
        assert!(!collapsed_warp_piece(&painted));
    }

    #[test]
    fn a_piece_whose_mask_is_not_opaque_white_is_translucent() {
        let doc = Document::new(100.0, 100.0);
        let piece = pieces(true).swap_remove(9);
        // The image has no pixels in the document, so only the masks can say that a piece is.
        assert!(!warp_pieces_translucent(&doc, &[&piece]));
        type Change = fn(&mut Node);
        let changes: [Change; 3] = [
            |art| art.opacity = 0.5,
            |art| art.appearance = Appearance::basic(Paint::solid(Color::rgb(0.5, 0.5, 0.5)), Paint::None, 0.0).into(),
            |art| {
                if let AppearanceItem::Fill(f) = &mut art.appearance.items[0] {
                    f.opacity = 0.5;
                }
            },
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut dim = (*piece).clone();
            change(Arc::make_mut(&mut dim.extras_mut().mask.as_deref_mut().unwrap().art));
            assert!(warp_pieces_translucent(&doc, &[&piece, &dim]), "change {i}");
            // A knockout group shows one piece at a pixel, so a renderer still widens it.
            assert!(widened_warp_piece(&dim, 1.0).is_some(), "change {i}");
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
