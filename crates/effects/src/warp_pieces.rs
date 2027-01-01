//! The pieces of a mesh-warped image ([`vectorcraft_doc::NodeExtras::warp_piece`]) with a wider
//! overlap.
//!
//! A pixel shows none of the page below the image only when one piece covers it whole. The pieces
//! are stored with an overlap that is a share of their size, which can be much less than a pixel.
//! What draws them widens each one by the size of its pixels: the piece that holds a pixel's center
//! then covers that pixel whole. On the image's outer edge several widened pieces fill part of the
//! same pixel and add up to more than the image covers, so a renderer lets the pieces run past the
//! edge ([`spread_warp_piece`]) and cuts them together by [`warp_pieces_outline`].

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Shape, Size, SubPath, Vec2, shapes};
use craft_pathops::BoolOp;
use vectorcraft_doc::color::{BlendMode, Paint};
use vectorcraft_doc::image_quad::Density;
use vectorcraft_doc::{Appearance, AppearanceItem, ImageObject, Node, NodeKind, OpacityMask};

use crate::clip::{clip_outline_for_output, convex_intersection, signed_area};

/// Piece `n` of a mesh-warped image with the triangle that cuts its image (a clipping path or the
/// art of an opacity mask) widened by `reach` points along both axes, each way. It reaches past the
/// image's own frame only as far as the triangle does, so the image's outer edges stay. `None` when
/// `n` is not such a piece, its image or the triangle has been changed, or it holds other art too.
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
    // A wider triangle would show more of the other art.
    let t = piece_triangle(n).filter(|_| !holds_other_art(n))?;
    let reach = reach(&t.map(|p| page * p));
    let wide = convex_intersection(&around(&t, page, reach), &piece_frame(n, &t)?);
    with_shape(n, &wide)
}

/// [`widened_warp_piece`] reaching past the image's own frame too. For drawing pieces whose image's
/// edge pixels go on past its frame and that [`warp_pieces_outline`] cuts together afterwards: each
/// piece that meets a pixel on the image's outer edge fills that pixel, and the outline alone gives
/// the edge its coverage. It stops at the sides of the frame that `within` names
/// ([`warp_pieces_edge_over`]). A piece whose image is placed too small to widen comes back as it is,
/// so it is drawn with the others. `None` for the pieces that [`widened_warp_piece`] leaves alone too.
pub fn spread_warp_piece(n: &Node, reach: f64, within: Sides) -> Option<Node> {
    let NodeKind::Image(im) = &n.warp_piece_image()?.kind else { return None };
    if holds_other_art(n) {
        return None;
    }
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
/// or the shape that cuts a piece whose triangle has been changed, whole when it is given with
/// `true`, else inside its image's own frame. A renderer adds up what each contour covers of a
/// pixel, so overlapping contours would cover the image's outer edge twice where two pieces meet on
/// it: the pieces that touch the edge are united.
pub fn warp_pieces_outline<'a>(pieces: impl IntoIterator<Item = (&'a Node, bool)>) -> BezPath {
    let (mut edge, mut inner) = (vec![], vec![]);
    // The shapes of changed pieces, each with the frame of the image it shows.
    let mut framed = vec![];
    for (n, whole) in pieces {
        if collapsed_image(n) {
            continue;
        }
        let Some((t, p)) = piece_triangle(n).and_then(|t| Some((t, Pixels::new(n, &t)?))) else {
            let Some((shape, rule)) = n.knockout_outline().and_then(|o| clip_outline_for_output(o)) else { continue };
            let shape = PathData::from_bezpath(&shape);
            match n.warp_piece_image().filter(|_| !whole).and_then(Node::image_frame) {
                Some(frame) => framed.push((shape, rule, PathData::from_bezpath(&frame))),
                None => edge.push((shape, rule)),
            }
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
    let in_frames = framed.iter().filter_map(|(p, _, frame)| Some(p.control_bounds()?.intersect(frame.control_bounds()?)));
    let area = edge.iter().filter_map(|(p, _)| p.control_bounds()).chain(in_frames).reduce(|a, b| a.union(b)).unwrap_or_default();
    let size = area.width().max(area.height());
    let enlarge = if size > 0.0 && size < 1.0 { Affine::scale(100.0 / size) * Affine::translate(-area.origin().to_vec2()) } else { Affine::IDENTITY };
    for (p, _) in &mut edge {
        p.transform(enlarge);
    }
    for (mut shape, rule, mut frame) in framed {
        shape.transform(enlarge);
        frame.transform(enlarge);
        edge.push(match craft_pathops::try_boolean(&shape, rule, &frame, FillRule::NonZero, BoolOp::Intersect, 1e-3) {
            Ok(shown) => (shown, FillRule::NonZero),
            Err(_) => (shape, rule),
        });
    }
    let paths: Vec<_> = edge.iter().map(|(p, rule)| (p, *rule)).collect();
    let mut out = match craft_pathops::try_unite_all_with(&paths, 1e-3) {
        Ok(united) => united.to_bezpath(),
        Err(_) => PathData::new(edge.into_iter().flat_map(|(p, _)| p.subpaths).collect()).to_bezpath(),
    };
    // Before it goes back to its place: far from the origin a small area is lost to rounding.
    if out.area() < 0.0 {
        out = out.reverse_subpaths();
    }
    out.apply_affine(enlarge.inverse());
    out.extend(PathData::new(inner.into_iter().flat_map(|p| p.subpaths).collect()).to_bezpath());
    out
}

/// The bounds of points `p`.
fn bounds(p: &[Point]) -> Rect {
    p.iter().skip(1).fold(p.first().map_or(Rect::ZERO, |p| Rect::from_points(*p, *p)), |r, p| r.union_pt(*p))
}

/// The mesh-warped image that each of `pieces` is cut from, counted from 0. `None` for a piece whose
/// image the warp squeezed to a line or a point. A piece whose image was replaced with other art
/// counts with the piece before it. Another copy of the same pixels starts where the pieces go back
/// over the image, when they then reach the place of a piece drawn before that: some pieces of
/// either copy can be missing. A piece repeated on top of itself stays in its image.
pub fn warp_piece_images(pieces: &[Arc<Node>]) -> Vec<Option<usize>> {
    let places: Vec<Option<Place>> = pieces.iter().map(|n| Place::of(n)).collect();
    let cells = cell_sizes(pieces, &places);
    let mut images: Vec<ImageCopy> = vec![];
    let mut image_of: Vec<Option<usize>> = Vec::with_capacity(pieces.len());
    // The image of the piece before.
    let mut before = None;
    for (i, (n, place)) in pieces.iter().zip(&places).enumerate() {
        if collapsed_image(n) {
            image_of.push(None);
            continue;
        }
        let Some(NodeKind::Image(im)) = n.warp_piece_image().map(|i| &i.kind) else {
            image_of.push(before);
            continue;
        };
        let source = source_of(im);
        let cell = cells.get(&source).copied().unwrap_or(Size::ZERO);
        let last = images.iter().rposition(|c| c.source == source);
        let mut image = last.unwrap_or(images.len());
        match images.get_mut(image) {
            None => images.push(ImageCopy::new(source, cell)),
            Some(kept) => {
                if let Some(from) = place.as_ref().and_then(|at| kept.next_copy(i, at)) {
                    let mut copy = ImageCopy::new(source, cell);
                    let next = images.len();
                    for (j, (moved, at)) in image_of.iter_mut().zip(&places).enumerate().skip(from).filter(|(_, (moved, _))| **moved == Some(image)) {
                        *moved = Some(next);
                        if let Some(at) = at {
                            copy.add(j, at);
                        }
                    }
                    images.push(copy);
                    image = next;
                }
            }
        }
        if let (Some(kept), Some(at)) = (images.get_mut(image), place) {
            kept.add(i, at);
        }
        before = Some(image);
        image_of.push(before);
    }
    image_of
}

/// An image's pixels: its key, width and height.
type Source<'a> = (&'a str, u32, u32);

fn source_of(im: &ImageObject) -> Source<'_> {
    (im.key.as_str(), im.width, im.height)
}

/// The size of the cells that each mesh-warped image among `pieces` was cut into, as many along each
/// side, in image pixels: the whole image when only one can be told. `places` are the places of the
/// pieces.
fn cell_sizes<'a>(pieces: &'a [Arc<Node>], places: &[Option<Place>]) -> HashMap<Source<'a>, Size> {
    // Where the last two pieces of each image lie across it, and the steps between every other one.
    let mut last: HashMap<Source, [Option<f64>; 2]> = HashMap::new();
    let mut steps: HashMap<Source, Vec<f64>> = HashMap::new();
    for (n, at) in pieces.iter().zip(places) {
        let (Some(NodeKind::Image(im)), Some(at)) = (n.warp_piece_image().map(|i| &i.kind), at) else { continue };
        let (source, across) = (source_of(im), at.middle.x);
        let last = last.entry(source).or_default();
        let two_before = std::mem::replace(last, [last[1], Some(across)])[0];
        let steps = steps.entry(source).or_default();
        steps.extend(two_before.map(|x| (across - x).abs()).filter(|step| *step > 1e-2 * at.size));
    }
    // A cell has two pieces, so every other piece lies a cell further, however far the pieces reach
    // past their cells. A row's end and a changed piece are the exceptions.
    let size = |(source, mut steps): (Source<'a>, Vec<f64>)| {
        steps.sort_by(f64::total_cmp);
        let (width, height) = (f64::from(source.1), f64::from(source.2));
        let cell = steps.get(steps.len() / 2).map_or(1.0, |step| step / width);
        (source, Size::new(width * cell, height * cell))
    };
    steps.into_iter().map(size).collect()
}

/// Where a piece lies in its image, in image pixels: the middle of its triangle, and the longer side
/// of that triangle's bounding box.
struct Place {
    middle: Point,
    size: f64,
}

impl Place {
    fn of(n: &Node) -> Option<Self> {
        let t = Pixels::new(n, &piece_triangle(n)?)?.t;
        let size = bounds(&t).size();
        Some(Self { middle: t[0].lerp(t[1].midpoint(t[2]), 2.0 / 3.0), size: size.width.max(size.height) })
    }
}

/// One copy of an image and the places of its pieces met so far ([`warp_piece_images`]).
struct ImageCopy<'a> {
    source: Source<'a>,
    /// The size of the cells the image was cut into, in image pixels.
    cell: Size,
    /// The piece at which its pieces last went back over the image.
    from: Option<usize>,
    /// Its pieces and their middles, by the square of side `side` that each middle lies in.
    middles: HashMap<(i64, i64), Vec<(usize, Point)>>,
    side: f64,
    /// Its last piece and that piece's middle.
    last: Option<(usize, Point)>,
    /// How many more times its pieces went on along the image's rows than back.
    along: i64,
}

impl<'a> ImageCopy<'a> {
    fn new(source: Source<'a>, cell: Size) -> Self {
        Self { source, cell, from: None, middles: HashMap::new(), side: 0.0, last: None, along: 0 }
    }

    /// Add piece `i`, which lies at `at`.
    fn add(&mut self, i: usize, at: &Place) {
        if self.side <= 0.0 {
            self.side = at.size;
        }
        self.middles.entry(self.square(at.middle)).or_default().push((i, at.middle));
        self.along += self.step(at);
        self.last = Some((i, at.middle));
    }

    /// Which way the pieces go to the one at `at`: 1 along the image's rows, from left to right and
    /// from top to bottom, -1 back, 0 to the same place. The first triangle of a cell is its upper
    /// right half, the second one its lower left half.
    fn step(&self, at: &Place) -> i64 {
        let Some((_, last)) = self.last.filter(|_| self.cell.width > 0.0 && self.cell.height > 0.0) else { return 0 };
        let (right, down) = ((at.middle.x - last.x) / self.cell.width, (at.middle.y - last.y) / self.cell.height);
        let way = if down.abs() <= 0.5 && right.abs() > 0.5 { right } else { down };
        if way.abs() < 0.1 { 0 } else { way.signum() as i64 }
    }

    fn square(&self, p: Point) -> (i64, i64) {
        ((p.x / self.side).floor() as i64, (p.y / self.side).floor() as i64)
    }

    /// The first piece of the copy after this one, when piece `i`, at `at`, shows that there is one:
    /// the piece at which the pieces last went back, when a piece before that one has the place `at`.
    fn next_copy(&mut self, i: usize, at: &Place) -> Option<usize> {
        let step = self.step(at);
        // A piece at the place of the one that went back is another start.
        let again = step == 0 && self.from.is_some() && self.from == self.last.map(|(last, _)| last);
        if step * self.along < 0 || again {
            self.from = Some(i);
        }
        self.from.filter(|from| self.holds(at, *from))
    }

    /// Does this copy have a piece at the place `at` that comes before piece `end`?
    fn holds(&self, at: &Place, end: usize) -> bool {
        // At most one square further each way.
        let near = (1e-2 * at.size).min(self.side);
        let ((x0, y0), (x1, y1)) = (self.square(at.middle - Vec2::new(near, near)), self.square(at.middle + Vec2::new(near, near)));
        (y0..=y1)
            .flat_map(|y| (x0..=x1).map(move |x| (x, y)))
            .filter_map(|square| self.middles.get(&square))
            .flatten()
            .any(|(i, p)| *i < end && p.distance(at.middle) <= near)
    }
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
/// or a point, its clipping path has no paint of its own, and it holds no other art?
pub fn collapsed_warp_piece(n: &Node) -> bool {
    collapsed_image(n)
        && !holds_other_art(n)
        && n.clipping_path().is_none_or(|clip| {
            let paint = clip.clip_paint();
            paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none()
        })
}

/// Does the clip group of piece `n` of a mesh-warped image show more than its image, as when art was
/// moved into it?
fn holds_other_art(n: &Node) -> bool {
    n.children().is_some_and(|c| c.iter().skip(2).any(|c| c.visible))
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

/// The corners of path `n` when it is one closed triangle with straight sides. `None` when they lie
/// on a line: that path clips everything away. How thick the triangle is compares with its length
/// and with where it lies, as in [`collapsed`].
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
    let t = [corner(0)?, corner(1)?, corner(2)?];
    let length = t[0].distance(t[1]).max(t[1].distance(t[2])).max(t[2].distance(t[0]));
    (signed_area(&t).abs() > 1e-12 * length * (length + t[0].x.abs() + t[0].y.abs())).then_some(t)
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

    /// A black square that reaches past the triangles of [`pieces`] around it.
    fn square() -> Node {
        let paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(NodeId(90), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), paint)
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
            let cut: Vec<&Node> = group.children().unwrap().iter().map(|c| &**c).collect();
            let wide: Vec<Node> = cut.iter().map(|c| page_warp_piece(c, Affine::IDENTITY, true).unwrap()).collect();
            assert_eq!(wide.len(), 32);
            let seams = crate::WarpSeams::new(&doc, &cut, false).drawn_as(&wide.iter().collect::<Vec<_>>());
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
            assert_eq!(edges(&ring, 0.5), vec![Sides::default(); 32], "masked {masked}");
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
        // So does other art that was moved into the piece.
        let mut filled = (*bent(&|p| Point::new(p.x, 3.0), Affine::scale(5.0), false)[0]).clone();
        filled.children_mut().unwrap().push(Arc::new(square()));
        assert!(!collapsed_warp_piece(&filled));
    }

    #[test]
    fn copies_of_an_image_stay_apart_when_pieces_are_missing() {
        // GUARDS: a copy whose first piece was deleted counted as one image with the copy below it.
        for masked in [false, true] {
            for turned in [false, true] {
                let mut copies = bent(&|p| p, Affine::scale(5.0), masked);
                copies.extend(bent(&|p| Point::new(p.x + 5.0, p.y + 5.0), Affine::scale(5.0), masked));
                if turned {
                    copies.reverse();
                }
                // The first piece or the first row of either copy, and the pieces where they meet.
                for gone in [0..1, 0..8, 32..33, 32..40, 30..34] {
                    let first = 32 - gone.clone().filter(|i| *i < 32).count();
                    let mut left = copies.clone();
                    left.drain(gone.clone());
                    let expected: Vec<_> = (0..64 - gone.len()).map(|i| Some(usize::from(i >= first))).collect();
                    assert_eq!(warp_piece_images(&left), expected, "masked {masked}, turned {turned}, without {gone:?}");
                }
            }
        }
    }

    #[test]
    fn a_repeated_or_moved_piece_does_not_split_its_image() {
        // GUARDS: the pieces after a repeated one counted as another image, with a seam between, and a
        // piece brought to the front of its image counted in the copy above it.
        // The pieces of 2 pt cells with each side moved half a point outward, as a distorted image's are.
        let grown = |by: f64| -> Vec<Arc<Node>> {
            let grow = |n: &Arc<Node>| {
                let t = piece_triangle(n).unwrap();
                let side = [t[1].distance(t[2]), t[2].distance(t[0]), t[0].distance(t[1])];
                let around: f64 = side.iter().sum();
                let center = t.iter().zip(side).fold(Vec2::ZERO, |c, (p, side)| c + p.to_vec2() * (side / around)).to_point();
                let by = 1.0 + 0.5 * around / signed_area(&t).abs();
                Arc::new(with_shape(n, &t.map(|p| center + (p - center) * by)).unwrap())
            };
            bent(&|p| Point::new(p.x + by, p.y + by), Affine::scale(1.0), false).iter().map(grow).collect()
        };
        for (turned, wide) in [(false, false), (true, false), (false, true), (true, true)] {
            let copy = |by: f64| {
                let mut pieces = if wide { grown(by) } else { bent(&|p| Point::new(p.x + by, p.y + by), Affine::scale(5.0), false) };
                if turned {
                    pieces.reverse();
                }
                pieces
            };
            let pieces = copy(0.0);
            // Pieces 0 to 7 are one row. In place, then with a gap before it.
            for (i, gap) in [(0, 0..0), (5, 0..0), (13, 0..0), (22, 10..12), (30, 8..16)] {
                let mut twice = pieces.clone();
                twice.insert(i, pieces[i].clone());
                twice.drain(gap.clone());
                let expected = vec![Some(0); 33 - gap.len()];
                assert_eq!(warp_piece_images(&twice), expected, "turned {turned}, wide {wide}, piece {i}, without {gap:?}");
            }
            // A piece drawn last, under another copy of the image.
            for i in [0, 1, 2, 3, 5, 12, 30] {
                let mut both = pieces.clone();
                let moved = both.remove(i);
                both.push(moved);
                both.extend(copy(5.0));
                let expected: Vec<_> = (0..64).map(|i| Some(usize::from(i >= 32))).collect();
                assert_eq!(warp_piece_images(&both), expected, "turned {turned}, wide {wide}, piece {i}");
            }
        }
    }

    #[test]
    fn a_piece_whose_clip_lies_on_a_line_shows_nothing() {
        // GUARDS: a clip of three corners on a line was widened to a strip that showed the image.
        let lines = [[(1.0, 1.0), (4.0, 2.5), (7.0, 4.0)], [(1000.1, 1000.1), (1000.2, 1000.2), (1000.4, 1000.4)], [(2.0, 3.0); 3]];
        for masked in [false, true] {
            for line in lines {
                let line = line.map(|(x, y)| Point::new(x, y));
                let piece = with_shape(&pieces(masked)[0], &line).unwrap();
                assert!(widened_warp_piece(&piece, 1.0).is_none(), "masked {masked}: {line:?}");
                assert!(spread_warp_piece(&piece, 1.0, Sides::default()).is_none(), "masked {masked}: {line:?}");
                for whole in [false, true] {
                    let area = warp_pieces_outline([(&piece, whole)]).area();
                    assert!(area.abs() < 1e-6, "masked {masked}, whole {whole}: {line:?} shows {area}");
                }
            }
        }
    }

    #[test]
    fn the_clip_of_a_reshaped_piece_counts_inside_the_images_frame() {
        // GUARDS: a clip larger than the image let the pieces beside it show past the image's edge.
        for masked in [false, true] {
            let mut pieces = pieces(masked);
            let large = [(-50.0, -50.0), (90.0, -50.0), (90.0, 90.0), (-50.0, 90.0)].map(|(x, y)| Point::new(x, y));
            pieces[9] = Arc::new(with_shape(&pieces[9], &large).unwrap());
            let b = warp_pieces_outline(pieces.iter().map(|p| (&**p, false))).bounding_box();
            let off = [b.x0, b.y0, b.x1 - 40.0, b.y1 - 40.0];
            assert!(off.iter().all(|v| v.abs() < 1e-2), "masked {masked}: {b:?}");
            // Its image is painted into the whole clip.
            let b = warp_pieces_outline([(&*pieces[9], true)]).bounding_box();
            assert!((b.width() - 140.0).abs() < 1e-2, "masked {masked}: {b:?}");
        }
    }

    #[test]
    fn a_small_image_far_from_the_origin_keeps_its_outline() {
        // GUARDS: the area of a frame of 0.002 pt at a million points was rounded to 0, so nothing
        // of the image was in the outline.
        for masked in [false, true] {
            let far = bent(&|p| p, Affine::translate((1e6, 1e6)) * Affine::scale(2.5e-4), masked);
            let outline = warp_pieces_outline(far.iter().map(|p| (&**p, false)));
            let b = outline.bounding_box();
            assert!((b.width() - 0.002).abs() < 1e-6 && (b.height() - 0.002).abs() < 1e-6, "masked {masked}: {b:?}");
            assert!(outline.winding(Point::new(1e6 + 1e-3, 1e6 + 1e-3)) != 0, "masked {masked}");
        }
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
        // Other art in the piece would show past the triangle.
        let mut filled = (*piece).clone();
        filled.children_mut().unwrap().push(Arc::new(square()));
        assert!(widened_warp_piece(&filled, 1.0).is_none());
        assert!(spread_warp_piece(&filled, 1.0, Sides::default()).is_none());
        // Hidden art shows nothing there.
        Arc::make_mut(&mut filled.children_mut().unwrap()[2]).visible = false;
        assert!(widened_warp_piece(&filled, 1.0).is_some());
    }

    #[test]
    fn a_piece_that_holds_other_art_keeps_its_place_in_the_image() {
        // The first piece of the second copy starts that copy, and the pieces beside it stop there.
        let mut copies = pieces(false);
        copies.extend(pieces(false));
        let (images, sides) = (warp_piece_images(&copies), edges(&copies, 1.0));
        assert_eq!(images[32], Some(1));
        Arc::make_mut(&mut copies[32]).children_mut().unwrap().push(Arc::new(square()));
        assert_eq!(warp_piece_images(&copies), images);
        assert_eq!(edges(&copies, 1.0), sides);
    }
}
