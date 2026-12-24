//! Flattened areas reach under the ones painted over them.
//!
//! Two areas that only touch share the pixels along their edge: a renderer that antialiases each
//! one lets the paper show through there, as a light line. Each region and the image therefore go a
//! little way under the opaque regions painted after them, so those pixels are covered.

use std::cmp::Reverse;

use super::apply::{RegionFill, Regions, spread_fits};
use super::compose::grown_clip;
use super::{Appearance, Color, Document, FillRule, Node, Paint, PathData, Rect, isolated_doc, po, shapes};

/// How far an area goes under the regions over it, in points: a pixel at 72 ppi.
const REACH: f64 = 1.0;

/// How far inside the outer edge of the regions over it an area stops, in points, so that its color
/// does not show along that edge.
const INSIDE: f64 = 0.25;

/// Gaps up to twice this wide, in points, between areas that share an edge count as closed: their
/// outlines are fitted one by one to the arrangement's precision.
const CLOSE: f64 = 0.02;

/// The most work [`underlap`] does for one group, in comparisons of bounds. The regions with the
/// most anchors come first, and those left when it runs out keep their outlines.
const MAX_WORK: usize = 1 << 30;

/// The comparisons that count as much work as one path segment in the path operations.
const SEGMENT_WORK: usize = 256;

impl RegionFill {
    /// Whether it hides everything under it.
    fn covers(&self) -> bool {
        const OPAQUE: f32 = 1.0 - 1e-4;
        !self.overprint
            && self.alpha >= OPAQUE
            && match &self.paint {
                Paint::Solid { .. } => true,
                Paint::Gradient(g) => g.gradient.stops.iter().all(|s| s.opacity >= OPAQUE),
                _ => false,
            }
    }
}

/// Extends each of `regions` under the opaque regions of its line painted after it, and puts them
/// in the order this needs: the regions that don't hide what is under them first, then those with
/// the most anchors. The regions share no area, so the order alone changes nothing they show.
/// Stops where it is when the operation is cancelled.
pub(super) fn underlap(regions: &mut Regions) {
    regions.sort_by_key(|(path, fill)| (fill.covers(), Reverse(path.anchor_count())));
    let first_opaque = regions.partition_point(|(_, fill)| !fill.covers());
    let bounds: Vec<Option<Rect>> = regions.iter().map(|(path, _)| path.bounds()).collect();
    let mut work = MAX_WORK;
    for k in 0..regions.len() {
        // The opaque regions after this one, which still have their own outlines.
        let start = first_opaque.max(k + 1);
        if start >= regions.len() {
            return;
        }
        work = work.saturating_sub(regions.len() - start);
        if work == 0 || vectorcraft_doc::cancel::is_cancelled() {
            return;
        }
        let (done, rest) = regions.split_at_mut(start);
        let Some((path, fill)) = done.get_mut(k) else { return };
        let over = rest.iter().zip(&bounds[start..]).filter(|((_, f), _)| f.line == fill.line).filter_map(|((p, _), b)| b.map(|b| (p, b)));
        let Some(wide) = extended(path, over, INSIDE, &mut work) else { continue };
        // A spread gradient can need more runs over the larger area than a file holds.
        if let Paint::Gradient(g) = &fill.paint
            && !wide.bounds().is_some_and(|b| spread_fits(g, b))
        {
            continue;
        }
        *path = wide;
    }
}

/// The area `rect` of an image under `regions`, and the outline it is clipped to if `clip` clips it,
/// extended under the opaque ones. An image without a clip grows only when all of them are opaque.
/// Both stop `px`, the size of the image's pixels, inside the outer edge of the regions if that is
/// more than [`INSIDE`]: the image and its clip are drawn that much larger.
pub(super) fn image_underlap(rect: Rect, clip: Option<PathData>, regions: &Regions, px: f64) -> (Rect, Option<PathData>) {
    if clip.is_none() && !regions.iter().all(|(_, fill)| fill.covers()) {
        return (rect, None);
    }
    let over = regions.iter().filter(|(_, fill)| fill.covers()).filter_map(|(path, _)| path.bounds().map(|b| (path, b)));
    let margin = INSIDE.max(px);
    let wide = match &clip {
        Some(clip) => extended(clip, over, margin, &mut { MAX_WORK }),
        None => extended(&shapes::rectangle(rect), over, margin, &mut { MAX_WORK }),
    };
    let Some(wide) = wide else { return (rect, clip) };
    let rect = wide.bounds().map_or(rect, |b| rect.union(b));
    (rect, clip.map(|_| wide))
}

/// The pixels of a group's image that lie across the edges it shares with the opaque regions over it.
///
/// The image is drawn from the art itself, whose objects each antialias the edge where they meet, so
/// those pixels hold some of the paper, and the part of them beside the region shows it.
pub(super) struct SharedEdges {
    /// The outline of the image's own area.
    own: PathData,
    /// The opaque regions near it, which share no area.
    over: PathData,
}

impl SharedEdges {
    /// The edges between `own`, the area of an image, and the opaque ones of `regions`. `None` when
    /// none of them is near it.
    pub(super) fn new(own: PathData, regions: &Regions) -> Option<Self> {
        let reach = own.bounds()?.inflate(REACH, REACH);
        let near = regions.iter().filter(|(path, fill)| fill.covers() && path.bounds().is_some_and(|b| meet(reach, b)));
        let over = PathData::new(near.flat_map(|(path, _)| path.subpaths.iter().cloned()).collect());
        (!over.is_empty()).then_some(Self { own, over })
    }

    /// Which pixels of an image of `region` at `scale` pixels per point the edges cross, `None` when
    /// they cross none. An edge is shared where the two areas fill the pixel between them.
    pub(super) fn pixels(&self, region: Rect, scale: f64) -> Option<SharedPixels> {
        // Only the pixels around where the two areas meet are looked at.
        let (width, height) = vectorcraft_render::region_pixels(region, scale);
        let near = self.own.bounds()?.intersect(self.over.bounds()?);
        let span = |lo: f64, hi: f64, start: f64, len: u32| {
            let pixel = |v: f64| (v - start) * scale;
            (((pixel(lo) - 2.0).floor().max(0.0)) as usize, ((pixel(hi) + 2.0).ceil().max(0.0) as usize).min(len as usize))
        };
        let (left, right) = span(near.x0, near.x1, region.x0, width);
        let (top, bottom) = span(near.y0, near.y1, region.y0, height);
        if left >= right || top >= bottom {
            return None;
        }
        let (x, y) = (|x: usize| region.x0 + x as f64 / scale, |y: usize| region.y0 + y as f64 / scale);
        let area = Rect::new(x(left), y(top), x(right), y(bottom));
        let coverage = |path: &PathData| -> Vec<u8> {
            let mut d = Document::new(1.0, 1.0);
            let id = d.alloc_id();
            let n = Node::path(id, path.clone(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let opts = vectorcraft_render::RenderOptions { background: None, ..Default::default() };
            alphas(&vectorcraft_render::Renderer::new().render_region_with(&isolated_doc(&d, vec![n]), area, scale, &opts).pixels).collect()
        };
        // What gaps that count as closed leave open of a pixel, and the rounding of the two.
        let open = (2.0 * CLOSE * scale * 255.0).min(127.0) as u16 + 2;
        let (over, own) = (coverage(&self.over), coverage(&self.own));
        let sides = over.iter().zip(&own).map(|(over, own)| match (*over, *own) {
            (0, 255) => Side::Clear,
            (255, _) => Side::Under,
            (over @ 1..=254, own @ 1..) if u16::from(over) + u16::from(own) + open >= 255 => Side::Shared { own: own.min(255 - over), over },
            _ => Side::Elsewhere,
        });
        let sides: Vec<Side> = sides.collect();
        let crosses = sides.iter().any(|side| matches!(side, Side::Shared { .. }));
        crosses.then(|| SharedPixels { area, sides, width: right - left, origin: (left, top), image_width: width as usize })
    }
}

/// The alpha of each pixel of `image`, which has it in the last of four channels.
pub(super) fn alphas(image: &[u8]) -> impl Iterator<Item = u8> {
    image.as_chunks::<4>().0.iter().map(|p| p[3])
}

/// Where a pixel of an image lies ([`SharedEdges`]).
#[derive(Clone, Copy, PartialEq)]
enum Side {
    /// Wholly in the image's area.
    Clear,
    /// Wholly under the regions over the image.
    Under,
    /// Partly in the image's area, with the regions over it covering the rest: how much of 255 is
    /// in each.
    Shared { own: u8, over: u8 },
    /// On an outer edge or a gap.
    Elsewhere,
}

/// What [`SharedEdges::pixels`] finds: the part of the image around the shared edges.
pub(super) struct SharedPixels {
    /// That part, in document space.
    pub(super) area: Rect,
    /// Its pixels, in rows of `width`.
    sides: Vec<Side>,
    width: usize,
    /// The column and row of the image it starts at.
    origin: (usize, usize),
    image_width: usize,
}

impl SharedPixels {
    /// Takes the paper that shows between two objects out of the shared pixels of `image`, whose
    /// four channels a pixel are all `paper` where nothing is drawn. `alpha` holds how much its art
    /// hides of the paper in each pixel of [`Self::area`].
    ///
    /// Objects that hide `a` and `b` of it and cover the parts `c` and `k` of a pixel hide
    /// `c * a + k * b` between them. Drawn one over the other, each antialiased, they hide
    /// `c * k * a * b` less. A pixel that lacks no more than that takes the colors the art gives it
    /// up to the full amount. Where more is missing, the art has a gap or a hole, which stays.
    pub(super) fn mend(&self, image: &mut [u8], paper: u8, alpha: &[u8]) {
        // How far the amounts can be off, each being rounded.
        const ROUNDING: f64 = 3.0;
        let paper = f64::from(paper);
        let pixels = image.as_chunks_mut::<4>().0;
        for (i, (side, drawn)) in self.sides.iter().zip(alpha).enumerate() {
            let Side::Shared { own, over } = side else { continue };
            let Some(pixel) = pixels.get_mut(self.in_image(i)) else { continue };
            let Some(a) = self.beside(i, Side::Clear, alpha) else { continue };
            let b = self.beside(i, Side::Under, alpha).unwrap_or(a);
            let (c, k, drawn) = (f64::from(*own) / 255.0, f64::from(*over) / 255.0, f64::from(*drawn));
            let whole = c * a + k * b;
            let lost = whole - drawn;
            if drawn > 0.0 && lost > 0.0 && lost <= c * k * a * b / 255.0 + ROUNDING {
                *pixel = pixel.map(|v| (paper + (f64::from(v) - paper) * whole / drawn).round() as u8);
            }
        }
    }

    /// The alpha of the pixels of [`Self::area`] in the whole `image`.
    pub(super) fn alpha_in(&self, image: &[u8]) -> Vec<u8> {
        let pixels = image.as_chunks::<4>().0;
        (0..self.sides.len()).map(|i| pixels.get(self.in_image(i)).map_or(0, |p| p[3])).collect()
    }

    /// Where pixel `i` of [`Self::area`] is in the image.
    fn in_image(&self, i: usize) -> usize {
        (self.origin.1 + i / self.width) * self.image_width + self.origin.0 + i % self.width
    }

    /// How much the art on `side` hides in pixel `i`: the mean of what it hides, by `alpha`, in the
    /// pixels beside, above and below it, or in those at its corners when there are none.
    fn beside(&self, i: usize, side: Side, alpha: &[u8]) -> Option<f64> {
        let at = |dx: isize, dy: isize| {
            let x = (i % self.width).checked_add_signed(dx).filter(|x| *x < self.width)?;
            let j = (i / self.width).checked_add_signed(dy)? * self.width + x;
            alpha.get(j).filter(|_| self.sides.get(j) == Some(&side)).map(|a| f64::from(*a))
        };
        let mean = |places: [(isize, isize); 4]| {
            let (mut sum, mut n) = (0.0, 0.0);
            for (dx, dy) in places {
                let Some(a) = at(dx, dy) else { continue };
                // Art that fades toward pixel `i` hides less there.
                let fade = at(2 * dx, 2 * dy).map_or(0.0, |before| (before - a).max(0.0));
                sum += (a - fade).max(0.0);
                n += 1.0;
            }
            (n > 0.0).then_some(sum / n)
        };
        mean([(-1, 0), (1, 0), (0, -1), (0, 1)]).or_else(|| mean([(-1, -1), (1, -1), (-1, 1), (1, 1)]))
    }
}

/// Whether `a` and `b` overlap or touch. Either can be a line or a point.
fn meet(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// `path` with what lies within [`REACH`] of it of those of `over` (each with its bounds) near its
/// edge, but for the last `margin` before the outer edge they make with it. `None` when that adds
/// no area, when the paths are too complex to resolve, or when there is less than the needed `work`
/// left, which is then used up.
fn extended<'a>(path: &PathData, over: impl Iterator<Item = (&'a PathData, Rect)>, margin: f64, work: &mut usize) -> Option<PathData> {
    let mut spend = |n: usize| {
        let enough = *work >= n;
        *work = work.saturating_sub(n);
        enough
    };
    let reach = path.bounds()?.inflate(REACH, REACH);
    let near: Vec<(&PathData, Rect)> = over.filter(|(_, b)| meet(reach, *b)).collect();
    if near.is_empty() {
        return None;
    }
    let edges: Vec<Rect> = path.to_bezpath().segments().map(craft_geom::path::segment_bounds).collect();
    if !spend(edges.len().saturating_mul(near.len())) {
        return None;
    }
    let near: Vec<&PathData> = near
        .into_iter()
        .filter(|(_, b)| {
            let b = b.inflate(REACH, REACH);
            edges.iter().any(|e| meet(*e, b))
        })
        .map(|(p, _)| p)
        .collect();
    let segments = near.iter().map(|p| p.anchor_count()).sum::<usize>().saturating_add(edges.len());
    if near.is_empty() || !spend(segments.saturating_mul(SEGMENT_WORK)) {
        return None;
    }
    // Round corners: a mitered one reaches further than the distance.
    let grown = grown_clip(path.clone(), REACH, po::Join::Round);
    let join = po::Join::Miter;
    // The area and the regions over it as one, with the gaps along their shared edges closed.
    let over = PathData::new(near.into_iter().flat_map(|p| p.subpaths.iter().cloned()).collect());
    let all = PathData::new(path.subpaths.iter().chain(&over.subpaths).cloned().collect());
    let whole = po::try_offset_path(&all, CLOSE, join, 4.0).or_else(|_| po::try_unite_all(&[(&all, FillRule::NonZero)])).ok()?;
    let inside = po::try_offset_path(&whole, -(CLOSE + margin), join, 4.0).ok()?;
    // Only what the regions over it hide is added: a gap the art has stays open.
    let parts = [path, &grown, &inside, &over].map(|p| (p, FillRule::NonZero));
    let wide = po::try_boolean_n(&parts, |c| c.contains(&0) || [1, 2, 3].iter().all(|i| c.contains(i))).ok()?;
    let area = |p: &PathData| p.subpaths.iter().map(|sp| sp.signed_area()).sum::<f64>().abs();
    (area(&wide) > area(path) + 1e-6).then_some(wide)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill() -> RegionFill {
        RegionFill { paint: Paint::solid(Color::BLACK), alpha: 1.0, overprint: false, line: 0 }
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PathData {
        shapes::rectangle(Rect::new(x0, y0, x1, y1))
    }

    /// Whether `path` has the bounds and area given, within a hundredth of a point and a tenth of
    /// a square point.
    fn is(path: &PathData, bounds: [f64; 4], area: f64) -> bool {
        let b = path.bounds().unwrap();
        [b.x0, b.y0, b.x1, b.y1].iter().zip(bounds).all(|(a, b)| (a - b).abs() < 0.01) && (po::area(path, FillRule::NonZero) - area).abs() < 0.1
    }

    /// The left one of two rectangles that share an edge goes a point under the right one, and
    /// stops a quarter of a point from the outer edge of the two. The right one stays as it is.
    #[test]
    fn a_region_reaches_under_the_opaque_one_painted_after_it() {
        let mut regions = vec![(rect(0.0, 0.0, 50.0, 40.0), fill()), (rect(50.0, 0.0, 100.0, 40.0), fill())];
        underlap(&mut regions);
        assert!(is(&regions[0].0, [0.0, 0.0, 51.0, 40.0], 2000.0 + 39.5), "{:?}", regions[0].0);
        assert_eq!(regions[1].0, rect(50.0, 0.0, 100.0, 40.0));
    }

    /// The tip of a triangle in a notch of the opaque region goes no further under it than the
    /// sides do, for a region and for an image.
    #[test]
    fn a_sharp_corner_reaches_no_further_than_an_edge() {
        let polygon = |points: &[(f64, f64)]| {
            let points: Vec<_> = points.iter().map(|&(x, y)| craft_geom::Point::new(x, y)).collect();
            PathData::single(craft_geom::SubPath::polyline(&points, true))
        };
        let triangle = polygon(&[(0.0, 0.0), (50.0, 20.0), (0.0, 40.0)]);
        let notched = polygon(&[(0.0, 0.0), (100.0, 0.0), (100.0, 40.0), (0.0, 40.0), (50.0, 20.0)]);
        let over = vec![(notched.clone(), fill())];
        let (_, clip) = image_underlap(triangle.bounds().unwrap(), Some(triangle.clone()), &over, 0.1);
        let mut regions = vec![(triangle, RegionFill { alpha: 0.5, ..fill() }), (notched, fill())];
        underlap(&mut regions);
        for wide in [&regions[0].0, &clip.unwrap()] {
            assert!((wide.bounds().unwrap().x1 - 51.0).abs() < 0.01, "{wide:?}");
        }
    }

    /// Nothing reaches under a see-through region or one that overprints, which go first and reach
    /// under the opaque one instead, or under a region of another line.
    #[test]
    fn regions_reach_only_under_what_hides_them() {
        let right = rect(50.0, 0.0, 100.0, 40.0);
        for see_through in [RegionFill { alpha: 0.5, ..fill() }, RegionFill { overprint: true, ..fill() }] {
            let mut regions = vec![(rect(0.0, 0.0, 50.0, 40.0), fill()), (right.clone(), see_through)];
            underlap(&mut regions);
            assert!(is(&regions[0].0, [49.0, 0.0, 100.0, 40.0], 2000.0 + 39.5), "{:?}", regions[0].0);
            assert_eq!(regions[1].0, rect(0.0, 0.0, 50.0, 40.0));
        }
        let mut regions = vec![(rect(0.0, 0.0, 50.0, 40.0), fill()), (right.clone(), RegionFill { line: 1, ..fill() })];
        underlap(&mut regions);
        assert_eq!((&regions[0].0, &regions[1].0), (&rect(0.0, 0.0, 50.0, 40.0), &right));
    }

    /// A gap narrower than the offsets that join the areas stays open: only what lies under the
    /// other region is added.
    #[test]
    fn a_narrow_gap_between_two_regions_stays_open() {
        let mut regions = vec![(rect(0.0, 0.0, 50.0, 40.0), fill()), (rect(50.03, 0.0, 100.0, 40.0), fill())];
        underlap(&mut regions);
        let bp = regions[0].0.to_bezpath();
        let inside = |x: f64| craft_geom::Shape::winding(&bp, craft_geom::Point::new(x, 20.0)) != 0;
        assert!(inside(49.9) && !inside(50.015) && inside(50.5), "{:?}", regions[0].0);
    }

    /// Under a region half a point wide, the one beside it goes half way, so its color does not
    /// show along the far edge.
    #[test]
    fn a_region_stops_before_the_far_edge_of_a_thin_one() {
        let mut regions = vec![(rect(0.0, 0.0, 50.0, 40.0), fill()), (rect(50.0, 0.0, 50.5, 40.0), fill())];
        underlap(&mut regions);
        assert!(is(&regions[0].0, [0.0, 0.0, 50.25, 40.0], 2000.0 + 0.25 * 39.5), "{:?}", regions[0].0);
    }

    /// Of a square and the region around it, the one with more anchors goes first, whichever way
    /// they come, and reaches a point under the square on every side.
    #[test]
    fn the_region_with_the_most_anchors_is_painted_first() {
        let shape = |p: PathData, key| po::Shape::new(p, FillRule::NonZero, key);
        let mut found = po::regions(&[shape(rect(0.0, 0.0, 100.0, 100.0), 0), shape(rect(40.0, 40.0, 60.0, 60.0), 1)]);
        assert_eq!(found.len(), 2);
        for _ in 0..2 {
            found.reverse();
            let mut regions: Regions = found.iter().map(|r| (r.path.clone(), fill())).collect();
            underlap(&mut regions);
            assert!(is(&regions[0].0, [0.0, 0.0, 100.0, 100.0], 10_000.0 - 18.0 * 18.0), "{:?}", regions[0].0);
            assert!(is(&regions[1].0, [40.0, 40.0, 60.0, 60.0], 400.0), "{:?}", regions[1].0);
        }
    }

    /// A pixel across an edge shared with an opaque region loses the paper that antialiasing leaves
    /// in it, and keeps its own colors. It stays where the art has a gap, where the art hides the
    /// paper whole, across a gap between the two areas and where the area is narrower than a pixel.
    /// A see-through region shares no edge.
    #[test]
    fn a_pixel_across_a_shared_edge_holds_no_paper() {
        let region = Rect::new(0.0, 0.0, 6.0, 3.0);
        let over = |f: RegionFill| vec![(rect(3.4, 0.0, 6.0, 3.0), f)];
        let shared = |own: PathData| SharedEdges::new(own, &over(fill())).unwrap().pixels(region, 1.0);
        // The fourth pixel of the middle row after mending an image of the color 100. The region
        // covers 0.6 of it. The art hides `clear` of the paper before it, `edge` in it and `under`
        // after it.
        let mended = |own: PathData, [clear, edge, under]: [u8; 3], paper: u8| {
            let art: Vec<u8> = [[clear, clear, clear, edge, under, under]; 3].as_flattened().iter().flat_map(|a| [*a; 4]).collect();
            let mut image = vec![100; 6 * 3 * 4];
            let shared = shared(own).unwrap();
            shared.mend(&mut image, paper, &shared.alpha_in(&art));
            for (i, p) in image.as_chunks::<4>().0.iter().enumerate() {
                assert!(i % 6 == 3 || *p == [100; 4], "only the pixels on the edge change");
            }
            image[9 * 4]
        };
        let own = || rect(0.0, 0.0, 3.4, 3.0);
        // Two objects at 50% hide 128 and leave 0.4 * 0.6 of 64 open, so 113 is drawn.
        assert_eq!(mended(own(), [128, 113, 128], 0), 113, "inks");
        assert_eq!(mended(own(), [128, 113, 128], 255), 79, "over white");
        // 0.4 * 200 + 0.6 * 50 is 110, less 0.24 * 200 * 50 / 255.
        assert_eq!(mended(own(), [200, 101, 50], 0), 109, "objects that differ");
        for (alpha, what) in [
            ([255; 3], "an opaque picture"),
            ([128, 104, 128], "a gap in the art"),
            ([20, 10, 20], "a gap in faint art"),
            ([0, 65, 128], "a hole beside it"),
        ] {
            assert_eq!(mended(own(), alpha, 0), 100, "{what}");
        }
        // Where the image's area ends 0.9 into the last row, what is open below it stays: the two
        // objects hide 0.36 * 128 + 0.6 * 128, or 123, and 109 is drawn.
        let mut image = vec![100; 6 * 3 * 4];
        let corner = shared(rect(0.0, 0.0, 3.4, 2.9)).unwrap();
        let art: Vec<u8> = [128, 128, 128, 109, 128, 128].repeat(3).iter().flat_map(|a| [*a; 4]).collect();
        corner.mend(&mut image, 0, &corner.alpha_in(&art));
        assert_eq!(image[15 * 4], 113, "the end of an edge");
        // Art that fades from 230 to 200 to 170 under an opaque object: 0.4 * 170 + 0.6 * 255 is 221.
        let mut image = vec![100; 6 * 3 * 4];
        let fading = shared(own()).unwrap();
        let art: Vec<u8> = [255, 230, 200, 221, 255, 255].repeat(3).iter().flat_map(|a| [*a; 4]).collect();
        fading.mend(&mut image, 0, &fading.alpha_in(&art));
        assert_eq!(image, vec![100; 6 * 3 * 4], "fading art");
        assert_eq!(mended(rect(3.0, 0.0, 3.4, 3.0), [128, 113, 128], 0), 100, "an area narrower than a pixel");
        assert!(shared(rect(0.0, 0.0, 3.0, 3.0)).is_none(), "a gap between the areas");
        for f in [RegionFill { alpha: 0.5, ..fill() }, RegionFill { overprint: true, ..fill() }] {
            assert!(SharedEdges::new(rect(0.0, 0.0, 3.4, 3.0), &over(f)).is_none());
        }
        assert!(SharedEdges::new(rect(0.0, 10.0, 3.0, 12.0), &over(fill())).is_none(), "away from the region");
    }

    /// An image's outline grows under an opaque region beside it, and its rectangle with it. Beside
    /// a see-through region both stay, and without a region over it nothing changes. Under a thin
    /// region it stops a pixel of the image before the far edge.
    #[test]
    fn an_image_reaches_under_opaque_regions() {
        let area = Rect::new(0.0, 0.0, 50.0, 40.0);
        let outline = shapes::rectangle(area);
        let beside = |f: RegionFill| vec![(rect(50.0, 0.0, 100.0, 40.0), f)];
        let (r, clip) = image_underlap(area, Some(outline.clone()), &beside(fill()), 0.1);
        assert!(is(&clip.unwrap(), [0.0, 0.0, 51.0, 40.0], 2000.0 + 39.5) && (r.x1 - 51.0).abs() < 0.01);
        let (r, clip) = image_underlap(area, None, &beside(fill()), 0.1);
        assert!(clip.is_none() && (r.x1 - 51.0).abs() < 0.01 && r.x0.abs() < 0.01);
        for regions in [beside(RegionFill { alpha: 0.5, ..fill() }), vec![]] {
            assert_eq!(image_underlap(area, Some(outline.clone()), &regions, 0.1), (area, Some(outline.clone())));
            assert_eq!(image_underlap(area, None, &regions, 0.1), (area, None));
        }
        let thin = vec![(rect(50.0, 0.0, 50.75, 40.0), fill())];
        let (_, clip) = image_underlap(area, Some(outline), &thin, 0.5);
        assert!(is(&clip.unwrap(), [0.0, 0.0, 50.25, 40.0], 2000.0 + 0.25 * 39.0));
    }
}
