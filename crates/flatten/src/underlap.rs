//! Flattened areas reach under the ones painted over them.
//!
//! Two areas that only touch share the pixels along their edge: a renderer that antialiases each
//! one lets the paper show through there, as a light line. Each region and the image therefore go a
//! little way under the opaque regions painted after them, so those pixels are covered.

use std::cmp::Reverse;

use super::apply::{RegionFill, Regions, spread_fits};
use super::reach::{Areas, CLOSE, REACH, meet};
use super::{Appearance, Color, Document, FillRule, Node, Paint, PathData, Rect, isolated_doc, po, shapes};

/// How far inside the outer edge of the regions over it an area stops, in points, so that its color
/// does not show along that edge.
const INSIDE: f64 = 0.25;

/// The most work [`underlap`] does for one group, in comparisons with a line or with the bounds of a
/// region. The regions with the fewest anchors are extended first, and those left when it runs out
/// keep their outlines.
const MAX_WORK: usize = 1 << 30;

/// A region gets at most one part in this many of the work that is left, or an even share of it when
/// fewer regions are left. One that needs more keeps its outline.
const SHARE: usize = 8;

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
/// Regions of wrap objects ([`RegionFill::wraps`]) go only under each other, and the others go under
/// them too: type runs around the area the former cover together, which stays as it is.
/// Stops where it is when the operation is cancelled.
pub(super) fn underlap(regions: &mut Regions) {
    let (mut wrapped, others): (Regions, Regions) = std::mem::take(regions).into_iter().partition(|(_, fill)| fill.wraps);
    let both = !wrapped.is_empty() && !others.is_empty();
    let work = if both { MAX_WORK / 2 } else { MAX_WORK };
    if both {
        underlap_within(&mut wrapped, work);
    }
    *regions = others;
    regions.append(&mut wrapped);
    underlap_within(regions, work);
}

/// [`underlap`] with at most `work`, in comparisons. The regions of wrap objects keep their outlines
/// when there are others.
fn underlap_within(regions: &mut Regions, mut work: usize) {
    let others = regions.iter().any(|(_, fill)| !fill.wraps);
    // The regions of wrap objects reach under each other in the order they have next to others.
    let count = |path: &PathData, wraps: bool| if others && wraps { 0 } else { path.anchor_count() };
    regions.sort_by_key(|(path, fill)| (fill.covers(), fill.wraps, Reverse(count(path, fill.wraps))));
    let first_opaque = regions.partition_point(|(_, fill)| !fill.covers());
    if first_opaque == regions.len() {
        return;
    }
    let mut areas = Areas::new(regions.iter().map(|(path, fill)| (path, fill.line)), first_opaque, INSIDE);
    // Each one is extended under the outlines the regions have now, so the ones that take the least
    // work can go first.
    for (k, (path, fill)) in regions.iter_mut().enumerate().rev() {
        if work == 0 || vectorcraft_doc::cancel::is_cancelled() {
            return;
        }
        if others && fill.wraps {
            continue;
        }
        // One that takes a lot leaves most of the work to the others, if there are any left.
        let share = work.div_ceil(SHARE.min(k + 1));
        let mut rest = share;
        let wide = areas.extended(k, path, &mut rest);
        work -= share - rest;
        let Some(wide) = wide else { continue };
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
/// more than [`INSIDE`]: the image and its clip are drawn that much larger. The image starts a whole
/// number of its pixels before `rect`, so growing it moves none of them: art whose edges lie between
/// two pixels keeps its sharp edges.
pub(super) fn image_underlap(rect: Rect, clip: Option<PathData>, regions: &Regions, px: f64) -> (Rect, Option<PathData>) {
    if clip.is_none() && !regions.iter().all(|(_, fill)| fill.covers()) {
        return (rect, None);
    }
    extended_image(rect, clip.as_ref(), regions, px).unwrap_or((rect, clip))
}

/// [`image_underlap`], `None` when nothing is added or the clip is too complex to resolve.
fn extended_image(rect: Rect, clip: Option<&PathData>, regions: &Regions, px: f64) -> Option<(Rect, Option<PathData>)> {
    if !regions.iter().any(|(_, fill)| fill.covers()) {
        return None;
    }
    // A clip can be made of several areas that share edges, or cross itself. What it is made into
    // is resolved as well, since the clip is still grown by a pixel.
    let resolved = |path: &PathData| po::try_unite_all(&[(path, FillRule::NonZero)]).ok();
    let own = match clip {
        Some(clip) => resolved(clip)?,
        None => shapes::rectangle(rect),
    };
    let over = regions.iter().filter(|(_, fill)| fill.covers()).map(|(path, _)| path);
    let mut areas = Areas::new([&own].into_iter().chain(over).map(|path| (path, 0)), 1, INSIDE.max(px));
    let wide = areas.extended(0, &own, &mut { MAX_WORK })?;
    // Rounded down to whole pixels: the image is drawn a pixel larger, which covers the rest.
    let start = |own: f64, wide: f64| own - ((own - wide) / px + 1e-6).floor() * px;
    let rect = wide.bounds().map_or(rect, |b| {
        let b = rect.union(b);
        Rect::new(start(rect.x0, b.x0), start(rect.y0, b.y0), b.x1, b.y1)
    });
    Some((rect, if clip.is_some() { Some(resolved(&wide)?) } else { None }))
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
            alphas(&vectorcraft_render::Renderer::for_pictures().render_region_with(&isolated_doc(&d, vec![n]), area, scale, &opts).pixels).collect()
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

#[cfg(test)]
mod tests {
    use craft_geom::{Anchor, Point, SubPath, Vec2};

    use super::*;

    fn fill() -> RegionFill {
        RegionFill { paint: Paint::solid(Color::BLACK), alpha: 1.0, overprint: false, line: 0, wraps: false, changes: false, mesh_inks: None }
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

    /// The regions of a wrap object keep the area type runs around: other regions reach under them,
    /// whatever the order they come in, and those of wrap objects reach only under each other.
    #[test]
    fn regions_of_wrap_objects_keep_their_area() {
        let (left, right) = (rect(0.0, 0.0, 50.0, 40.0), rect(50.0, 0.0, 100.0, 40.0));
        let wrapped = || RegionFill { wraps: true, ..fill() };
        for swapped in [false, true] {
            let mut regions = vec![(left.clone(), wrapped()), (right.clone(), fill())];
            if swapped {
                regions.reverse();
            }
            underlap(&mut regions);
            assert!(is(&regions[0].0, [49.0, 0.0, 100.0, 40.0], 2000.0 + 39.5), "{:?}", regions[0].0);
            assert_eq!((&regions[1].0, regions[1].1.wraps), (&left, true));
        }
        let see_through = || RegionFill { alpha: 0.5, ..wrapped() };
        let mut regions = vec![(left.clone(), see_through()), (right.clone(), fill())];
        underlap(&mut regions);
        assert_eq!((&regions[0].0, &regions[1].0), (&left, &right));
        // It still reaches under an opaque one of a wrap object next to other art.
        let far = rect(200.0, 0.0, 250.0, 40.0);
        let mut regions = vec![(right.clone(), see_through()), (left.clone(), wrapped()), (far.clone(), fill())];
        underlap(&mut regions);
        assert!(is(&regions[0].0, [49.0, 0.0, 100.0, 40.0], 2000.0 + 39.5), "{:?}", regions[0].0);
        assert_eq!((&regions[1].0, &regions[2].0), (&far, &left));
        // Each one stays under the ones it reaches under, whatever anchors it gets there.
        let (middle, right) = (rect(50.0, 0.0, 100.0, 40.0), rect(100.0, 0.0, 150.0, 40.0));
        let below = rect(50.0, 40.0, 90.0, 80.0);
        let opaque = [&left, &middle, &right, &below].map(|path| (path.clone(), wrapped()));
        let mut regions: Regions = opaque.into_iter().chain([(far, fill())]).collect();
        underlap(&mut regions);
        let corners: Vec<(f64, f64)> = regions.iter().filter_map(|(path, _)| path.bounds()).map(|b| (b.x0.round(), b.y0.round())).collect();
        assert_eq!(corners, [(200.0, 0.0), (0.0, 0.0), (50.0, 0.0), (100.0, 0.0), (50.0, 40.0)]);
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

    fn holds(path: &PathData, x: f64, y: f64) -> bool {
        craft_geom::Shape::winding(&path.to_bezpath(), Point::new(x, y)) != 0
    }

    fn polygon(points: impl IntoIterator<Item = (f64, f64)>) -> PathData {
        let points: Vec<_> = points.into_iter().map(|(x, y)| Point::new(x, y)).collect();
        PathData::single(SubPath::polyline(&points, true))
    }

    /// A region reaches under several thin ones side by side as far as under a wide one.
    #[test]
    fn a_region_reaches_across_thin_ones() {
        let strips = (0..5).map(|i| 50.0 + 0.3 * f64::from(i)).map(|x| (rect(x, 0.0, x + 0.3, 40.0), fill()));
        let mut regions: Regions = [(rect(0.0, 0.0, 50.0, 40.0), fill())].into_iter().chain(strips).collect();
        underlap(&mut regions);
        assert!(is(&regions[0].0, [0.0, 0.0, 51.0, 40.0], 2000.0 + 39.5), "{:?}", regions[0].0);
    }

    /// In a sharp notch the two sides reach further out than anywhere else. A hole in the region that
    /// fills it stays free there as well.
    #[test]
    fn a_region_stays_out_of_a_hole_above_a_sharp_notch() {
        let notch = [(-10.0, 0.0), (10.0, 0.0), (10.0, 20.0), (2.7, 20.0), (0.0, 10.0), (-2.7, 20.0), (-10.0, 20.0)];
        let mut hole = rect(-0.2, 13.7, 0.2, 14.1);
        hole.reverse();
        let filled = polygon([(-2.7, 20.0), (0.0, 10.0), (2.7, 20.0)]);
        let filled = PathData::new(filled.subpaths.into_iter().chain(hole.subpaths).collect());
        for (over, free) in [(filled, true), (polygon([(-2.7, 20.0), (0.0, 10.0), (2.7, 20.0)]), false)] {
            let notched = polygon(notch);
            let mut areas = Areas::new([(&notched, 0), (&over, 0)].into_iter(), 1, INSIDE);
            let wide = areas.extended(0, &notched, &mut { MAX_WORK }).unwrap();
            // A little beside the middle, where the two sides meet.
            assert!(holds(&wide, 0.05, 11.5), "{wide:?}");
            assert_eq!(holds(&wide, 0.05, 13.6), !free, "{wide:?}");
            assert!(!holds(&wide, 0.05, 14.2), "{wide:?}");
        }
    }

    /// `outer` with the outline `hole` cut out of it.
    fn with_hole(mut outer: PathData, hole: &PathData) -> PathData {
        let mut turned = hole.clone();
        turned.reverse();
        outer.subpaths.extend(turned.subpaths);
        outer
    }

    /// A hole whose sides meet under the region that fills it is gone, with its anchors. One that is
    /// wider than they go stays, and so does one that is filled with a see-through region, one that is
    /// filled except for a small place in the middle, and one with an island in it.
    #[test]
    fn a_hole_that_closes_under_others_is_gone() {
        // The region around a hole after it went under the one in the hole.
        let extended = |around: &PathData, inner: PathData, filled: RegionFill| {
            let mut regions = vec![(around.clone(), fill()), (inner, filled)];
            underlap(&mut regions);
            regions.into_iter().map(|(path, _)| path).find(|path| path.bounds().is_some_and(|b| b.height() > 30.0)).unwrap()
        };
        let all = rect(0.0, 0.0, 60.0, 40.0);
        let square = rect(10.0, 10.0, 11.6, 11.6);
        let bent = polygon([(10.0, 10.0), (18.0, 10.0), (18.0, 11.6), (11.6, 11.6), (11.6, 18.0), (10.0, 18.0)]);
        let see_through = RegionFill { alpha: 0.5, ..fill() };
        for (what, hole, filled, closes) in [
            ("a square", square.clone(), fill(), true),
            ("a bar", rect(10.0, 10.0, 11.6, 35.0), fill(), true),
            ("a bent bar", bent, fill(), true),
            ("a triangle", polygon([(10.0, 10.0), (12.0, 10.0), (11.0, 12.0)]), fill(), true),
            ("a bar of 2 pt", rect(10.0, 10.0, 12.0, 35.0), fill(), true),
            ("a bar of 2.02 pt", rect(10.0, 10.0, 12.02, 35.0), fill(), true),
            ("a bar of 2 pt with a slanted end", polygon([(10.0, 10.0), (12.0, 11.0), (12.0, 35.0), (10.0, 35.0)]), fill(), true),
            ("a dot of 2 pt", shapes::ellipse(Rect::new(10.0, 10.0, 12.0, 12.0)), fill(), true),
            ("a dot of 1.6 pt", shapes::ellipse(Rect::new(10.0, 10.0, 11.6, 11.6)), fill(), true),
            ("a dot of 1.2 pt", shapes::ellipse(Rect::new(10.2, 10.2, 11.4, 11.4)), fill(), true),
            ("a dot of 1.8 pt", shapes::ellipse(Rect::new(10.0, 10.0, 11.8, 11.8)), fill(), true),
            ("an oval", shapes::ellipse(Rect::new(10.0, 10.0, 12.0, 16.0)), fill(), true),
            ("a short oval", shapes::ellipse(Rect::new(10.0, 10.0, 11.6, 12.0)), fill(), true),
            ("a wide square", rect(8.0, 8.0, 14.0, 14.0), fill(), false),
            ("a see-through square", square, see_through, false),
        ] {
            let around = with_hole(all.clone(), &hole);
            let wide = extended(&around, hole, filled);
            assert_eq!(wide.subpaths.len(), if closes { 1 } else { 2 }, "{what}: {wide:?}");
            assert!(wide.anchor_count() <= around.anchor_count(), "{what}: {wide:?}");
            assert_eq!(holds(&wide, 10.9, 10.75), closes, "{what}: {wide:?}");
        }
        // The part of a bar in the middle that the sides don't reach stays.
        let bar = rect(10.0, 10.0, 12.1, 35.0);
        let wide = extended(&with_hole(all.clone(), &bar), bar, fill());
        assert!(holds(&wide, 10.9, 20.0) && !holds(&wide, 11.05, 20.0), "{wide:?}");
        let bar = rect(10.0, 10.0, 11.6, 35.0);
        let open = with_hole(bar.clone(), &rect(10.5, 22.0, 11.1, 22.6));
        let wide = extended(&with_hole(all.clone(), &bar), open, fill());
        assert!(holds(&wide, 10.9, 15.0) && !holds(&wide, 10.8, 22.3), "{wide:?}");
        // A pinhole right where the sides of a dot end without it.
        let dot = shapes::ellipse(Rect::new(10.0, 10.0, 11.6, 11.6));
        let open = with_hole(dot.clone(), &shapes::ellipse(Rect::new(10.77, 10.77, 10.83, 10.83)));
        let wide = extended(&with_hole(all, &dot), open, fill());
        assert!(holds(&wide, 10.2, 10.8) && !holds(&wide, 10.8, 10.8), "{wide:?}");
        // A long hole around an island that has an open hole of its own.
        let long = rect(10.0, 10.0, 410.0, 11.8);
        let island = with_hole(rect(209.0, 10.6, 211.0, 11.2), &rect(209.5, 10.75, 210.5, 11.05));
        let holed = with_hole(rect(0.0, 0.0, 420.0, 40.0), &long);
        let around = PathData::new(holed.subpaths.into_iter().chain(island.subpaths).collect());
        let wide = extended(&around, with_hole(long, &rect(209.0, 10.6, 211.0, 11.2)), fill());
        assert!(holds(&wide, 100.0, 10.95) && holds(&wide, 209.2, 10.9) && !holds(&wide, 210.0, 10.9), "{wide:?}");
        // Two parts that are as far apart go no further than the reach.
        let parts = PathData::new([rect(0.0, 0.0, 20.0, 40.0), rect(22.02, 0.0, 40.0, 40.0)].into_iter().flat_map(|p| p.subpaths).collect());
        let wide = extended(&parts, rect(20.0, 0.0, 22.02, 40.0), fill());
        assert!(holds(&wide, 20.999, 20.0) && !holds(&wide, 21.001, 20.0), "{wide:?}");
        assert!(holds(&wide, 21.021, 20.0) && !holds(&wide, 21.019, 20.0), "{wide:?}");
    }

    /// A small island of a region stays, also one with so many teeth that its sides meet all around.
    #[test]
    fn an_island_stays_in_a_cutout() {
        // Another part, with which the region has more anchors than the one around the island and goes
        // under that.
        let other = polygon((0..12).map(|i| (50.0 + f64::from(i), f64::from(i * i))));
        for (teeth, size, lean, inner) in [(24_u32, 0.1, 0.5, 0.7), (40, 0.3, 0.95, 0.7), (64, 0.2, 0.0, 0.9), (64, 0.4, 0.5, 0.9)] {
            let at = |turn: f64, r: f64| {
                let (sin, cos) = (turn * std::f64::consts::TAU / f64::from(teeth)).sin_cos();
                (20.0 + r * size * cos, 20.0 + r * size * sin)
            };
            let island = polygon((0..teeth).map(f64::from).flat_map(|i| [at(i, inner), at(i + lean, 1.0), at(i + 0.4, inner)]));
            let around = with_hole(rect(0.0, 0.0, 40.0, 40.0), &island);
            let parts = PathData::new(island.subpaths.into_iter().chain(other.subpaths.clone()).collect());
            let mut regions = vec![(parts, fill()), (around, fill())];
            underlap(&mut regions);
            let parts = regions.iter().map(|(path, _)| path).find(|path| path.bounds().is_some_and(|b| b.x1 > 45.0)).unwrap();
            assert_eq!(parts.subpaths.len(), 2, "{teeth} teeth: {parts:?}");
        }
    }

    /// A sliver of a region painted before it that lies between a region and the one over it keeps
    /// its color.
    #[test]
    fn a_sliver_beside_a_region_keeps_its_color() {
        let sliver = (rect(50.0, 0.0, 50.035, 40.0), RegionFill { alpha: 0.5, ..fill() });
        let mut regions = vec![sliver, (rect(0.0, 0.0, 50.0, 40.0), fill()), (rect(50.035, 0.0, 100.0, 40.0), fill())];
        underlap(&mut regions);
        assert!(holds(&regions[1].0, 49.99, 20.0) && !holds(&regions[1].0, 50.015, 20.0), "{:?}", regions[1].0);
    }

    /// The clip of an image that is made of two areas goes under a region around them at the corner
    /// where they meet, as it does along their edges, and its contours don't cross.
    #[test]
    fn the_clip_of_an_image_reaches_around_a_corner_that_two_areas_share() {
        let halves = [polygon([(0.0, 0.0), (40.0, 0.0), (40.0, 40.0)]), polygon([(0.0, 0.0), (40.0, 40.0), (0.0, 40.0)])];
        let clip = PathData::new(halves.into_iter().flat_map(|p| p.subpaths).collect());
        let shape = |p: PathData, key| po::Shape::new(p, FillRule::NonZero, key);
        let around = po::regions(&[shape(rect(-20.0, -20.0, 60.0, 60.0), 0), shape(rect(0.0, 0.0, 40.0, 40.0), 1)]);
        let over: Regions = around.into_iter().map(|r| r.path).filter(|p| p.bounds().unwrap().x0 < -1.0).map(|p| (p, fill())).collect();
        let (_, clip) = image_underlap(Rect::new(0.0, 0.0, 40.0, 40.0), Some(clip), &over, 0.1);
        let clip = clip.unwrap();
        assert!(holds(&clip, 40.6, 40.6) && holds(&clip, -0.6, -0.6) && holds(&clip, 40.9, 20.0), "{clip:?}");
        assert_eq!(clip.subpaths.len(), 1, "{clip:?}");
    }

    /// A gap in the art that runs away from a region's edge, and a region painted before it there,
    /// stay free of its color.
    #[test]
    fn a_region_stays_out_of_a_gap_between_the_ones_over_it() {
        for before in [None, Some((rect(50.0, 20.0, 90.0, 20.1), RegionFill { alpha: 0.5, ..fill() }))] {
            let mut regions =
                vec![(rect(0.0, 0.0, 50.0, 40.0), fill()), (rect(50.0, 0.0, 90.0, 20.0), fill()), (rect(50.0, 20.1, 90.0, 40.0), fill())];
            regions.splice(0..0, before);
            let k = regions.len() - 3;
            underlap(&mut regions);
            let wide = &regions[k].0;
            assert!(holds(wide, 50.5, 19.7) && holds(wide, 50.5, 20.4), "{wide:?}");
            for y in [19.8, 20.05, 20.3] {
                assert!(!holds(wide, 50.05, y) && !holds(wide, 50.5, y), "{y}: {wide:?}");
            }
        }
    }

    /// A gap in the art no wider than the outlines can be off doesn't hold back a region that it ends
    /// at, nor does a hole that small beside its edge.
    #[test]
    fn a_region_reaches_across_the_end_of_a_hairline_gap() {
        let crack = vec![rect(50.0, 0.0, 90.0, 20.0), rect(50.0, 20.03, 90.0, 40.0)];
        let dent = vec![polygon([(50.0, 0.0), (90.0, 0.0), (90.0, 40.0), (50.0, 40.0), (50.0, 20.03), (50.05, 20.015), (50.0, 20.0)])];
        // Two gaps, nearer to each other than one of them may be wide, can count as one that is too
        // wide. The region still reaches right up to them.
        let cracks = vec![rect(50.0, 0.0, 90.0, 20.0), rect(50.0, 20.02, 90.0, 20.045), rect(50.0, 20.065, 90.0, 40.0)];
        for (over, places) in [(crack, &[19.95, 20.015, 20.1][..]), (dent, &[19.95, 20.015, 20.1]), (cracks, &[19.95, 20.1])] {
            let left = rect(0.0, 0.0, 50.0, 40.0);
            let mut areas = Areas::new([&left].into_iter().chain(&over).map(|path| (path, 0)), 1, INSIDE);
            let wide = areas.extended(0, &left, &mut { MAX_WORK }).unwrap();
            for &y in places {
                assert!(holds(&wide, 50.1, y) && holds(&wide, 50.9, y), "{y}: {wide:?}");
            }
        }
    }

    /// A hairline region between two others that ends with them stays off the paper there.
    #[test]
    fn a_hairline_region_stays_inside_the_outer_edge() {
        let hairline = rect(50.0, 0.0, 50.03, 40.0);
        let beside = [rect(0.0, 0.0, 50.0, 40.0), rect(50.03, 0.0, 100.0, 40.0)];
        let mut areas = Areas::new([&hairline].into_iter().chain(&beside).map(|path| (path, 0)), 1, INSIDE);
        let wide = areas.extended(0, &hairline, &mut { MAX_WORK }).unwrap();
        assert!(holds(&wide, 49.1, 20.0) && holds(&wide, 50.9, 20.0), "{wide:?}");
        let b = wide.bounds().unwrap();
        assert!(b.y0 >= 0.0 && b.y1 <= 40.0, "{b:?}");
    }

    /// A detailed region doesn't hold back those in a hole of it, away from its edges.
    #[test]
    fn a_detailed_region_holds_back_only_what_it_touches() {
        // The way around takes far more looks than the two squares in the hole.
        let mut hole = rect(4000.0, 4000.0, 4100.0, 4100.0);
        hole.reverse();
        let around = PathData::new([rect(0.0, 0.0, 9000.0, 9000.0), hole].into_iter().flat_map(|p| p.subpaths).collect());
        let (left, right) = (rect(4040.0, 4040.0, 4050.0, 4050.0), rect(4050.0, 4040.0, 4060.0, 4050.0));
        let mut areas = Areas::new([(&left, 0), (&right, 0), (&around, 0)].into_iter(), 1, INSIDE);
        let wide = areas.extended(0, &left, &mut 20_000).unwrap();
        assert!(holds(&wide, 4050.5, 4045.0) && !holds(&wide, 4039.5, 4045.0), "{wide:?}");
    }

    /// A simple region that a detailed one left too little work to look at is looked at again for the
    /// next one.
    #[test]
    fn a_simple_region_is_looked_at_again_when_the_work_ran_out() {
        let strip = rect(0.0, 0.0, 1000.0, 10.0);
        let (small, see_through) = (rect(1000.0, 0.0, 1010.0, 10.0), rect(1010.0, 0.0, 1020.0, 10.0));
        let areas = || Areas::new([(&strip, 0), (&see_through, 0), (&small, 0)].into_iter(), 2, INSIDE);
        let needed = (0..).map(|i| i * 200).find(|n| areas().extended(0, &strip, &mut { *n }).is_some()).unwrap();
        for part in 90..100 {
            let mut areas = areas();
            assert!(areas.extended(0, &strip, &mut { needed * part / 100 }).is_none(), "{part}% of {needed}");
            assert!(areas.extended(1, &see_through, &mut { MAX_WORK }).is_some(), "after {part}% of {needed}");
        }
    }

    /// The last region gets all of the work that is left.
    #[test]
    fn the_last_region_can_use_up_the_work() {
        let regions = || -> Regions { vec![(rect(0.0, 0.0, 100.0, 40.0), fill()), (rect(100.0, 0.0, 110.0, 40.0), fill())] };
        let [(left, _), (right, _)] = &regions()[..] else { panic!("two regions") };
        let needs = |n: usize| Areas::new([(left, 0), (right, 0)].into_iter(), 0, INSIDE).extended(0, left, &mut { n }).is_some();
        let needed = (0..).map(|i| i * 50).find(|n| needs(*n)).unwrap();
        let mut found = regions();
        underlap_within(&mut found, needed * 5 / 4);
        assert_ne!(found[0].0, *left, "with a little more than the {needed} it takes");
    }

    /// Where a region too thin for the margin lies along the outer edge, the ones beside it still
    /// reach under each other, and it does too.
    #[test]
    fn a_thin_region_on_the_outer_edge_reaches_under_its_neighbor() {
        let mut regions = vec![(rect(49.9, 0.0, 50.0, 40.0), fill()), (rect(50.0, 0.0, 100.0, 40.0), fill())];
        underlap(&mut regions);
        assert!(is(&regions[0].0, [49.9, 0.0, 51.0, 40.0], 4.0 + 39.5), "{:?}", regions[0].0);
    }

    /// A region around a small one keeps all of its own paint, also where its edges are nearer to each
    /// other than it reaches, and covers what the small one hides.
    #[test]
    fn a_region_keeps_its_paint_around_small_ones() {
        let ellipse = |rx: f64, ry: f64| shapes::ellipse(Rect::new(50.0 - rx, 50.0 - ry, 50.0 + rx, 50.0 + ry));
        // A wide body with a tail 0.3 pt wide.
        let tailed = [(48.0, 48.0), (52.0, 48.0), (52.0, 51.0), (50.15, 51.0), (50.15, 55.0), (49.85, 55.0), (49.85, 51.0), (48.0, 51.0)];
        let small = [ellipse(0.1, 0.1), ellipse(0.5, 0.5), ellipse(1.5, 0.2), rect(49.75, 49.75, 50.25, 50.25), polygon(tailed)];
        for small in small {
            let shape = |p: PathData, key| po::Shape::new(p, FillRule::NonZero, key);
            let parts = po::regions(&[shape(rect(0.0, 0.0, 100.0, 100.0), 0), shape(small.clone(), 1)]);
            let mut around = parts.into_iter().map(|r| r.path).find(|p| p.bounds().unwrap().x0 < 1.0).unwrap();
            let before = around.clone();
            let mut areas = Areas::new([(&around, 0), (&small, 0)].into_iter(), 1, INSIDE);
            around = areas.extended(0, &before, &mut { MAX_WORK }).unwrap();
            let (mut hidden, mut missing) = (0, 0);
            for i in 0..14_400 {
                let (x, y) = (44.003 + 0.1 * f64::from(i % 120), 44.007 + 0.1 * f64::from(i / 120));
                if holds(&before, x, y) {
                    assert!(holds(&around, x, y), "({x}, {y}) is lost around {small:?}");
                } else if small.nearest(Point::new(x, y)).unwrap().4 < 0.95 {
                    hidden += 1;
                    missing += usize::from(!holds(&around, x, y));
                }
            }
            // The edges can leave a hair where they meet.
            assert!(20 * missing <= hidden, "{missing} of {hidden} aren't covered under {small:?}");
        }
    }

    /// Overlapping disks and rings, each a little further along, cut each other into many small
    /// regions with curved edges.
    fn cut_disks() -> Regions {
        let ring = |i: i32| {
            let c = 0.7 * f64::from(i);
            let circle = |r: f64| shapes::ellipse(Rect::new(20.0 + c - r, 20.0 + c / 2.0 - r, 20.0 + c + r, 20.0 + c / 2.0 + r));
            let mut hole = circle(6.0);
            hole.reverse();
            PathData::new(circle(12.0).subpaths.into_iter().chain(hole.subpaths).collect())
        };
        let shapes: Vec<_> = (0..6).map(|i| po::Shape::new(ring(i), FillRule::NonZero, i as u64)).collect();
        po::regions(&shapes).into_iter().map(|r| (r.path, fill())).collect()
    }

    /// In art cut into many small regions, one gains only what regions painted after it hide, and
    /// covers all of that beside its edges but for what is near an outer edge.
    #[test]
    fn small_regions_reach_under_every_one_beside_them() {
        let mut regions = cut_disks();
        assert!(regions.len() > 30, "{} regions", regions.len());
        regions.sort_by_key(|(path, _)| Reverse(path.anchor_count()));
        let before: Vec<_> = regions.iter().map(|(path, _)| (path.to_bezpath(), path.bounds().unwrap())).collect();
        underlap(&mut regions);
        let after: Vec<_> = regions.iter().map(|(path, _)| path.to_bezpath()).collect();
        let owner = |p: Point| before.iter().position(|(path, b)| meet(*b, Rect::from_points(p, p)) && craft_geom::Shape::winding(path, p) != 0);
        let around = |p: Point, r: f64| (0..16).map(move |i| p + craft_geom::Vec2::from_angle(f64::from(i) * std::f64::consts::TAU / 16.0) * r);
        let (mut added, mut beside) = (0, 0);
        for i in 0..28_900 {
            let p = Point::new(7.0 + 0.2 * f64::from(i % 170) + 0.013, 7.0 + 0.2 * f64::from(i / 170) + 0.017);
            let Some(own) = owner(p) else {
                // On the outer edge itself the outlines can be a little off.
                assert!(
                    around(p, 0.05).any(|q| owner(q).is_some()) || after.iter().all(|path| craft_geom::Shape::winding(path, p) == 0),
                    "paper at {p:?}"
                );
                continue;
            };
            let near: Vec<_> = around(p, 0.1).map(&owner).collect();
            let wider: Vec<_> = around(p, 0.4).chain(around(p, 0.25)).map(&owner).collect();
            for (k, path) in after.iter().enumerate().filter(|(k, _)| *k != own) {
                let covered = craft_geom::Shape::winding(path, p) != 0;
                if covered {
                    added += 1;
                    assert!(k < own || near.contains(&Some(k)), "region {k} over {own} at {p:?}");
                }
                if k < own && near.contains(&Some(k)) && wider.iter().all(|o| o.is_some_and(|o| o >= k)) {
                    beside += 1;
                    assert!(covered, "region {k} doesn't reach under {own} at {p:?}");
                }
            }
        }
        assert!(added > 1000 && beside > 200, "{added} added, {beside} beside");
    }

    /// Small regions beside one with 2,000 corners take the work that the stretch beside each of
    /// them does, and don't go over its whole outline each.
    #[test]
    fn a_detailed_neighbor_costs_only_its_part_beside_a_region() {
        let work_for = |small: i32| {
            let zigzag = (0..2000).map(|i| (100.0 + f64::from(i % 2), f64::from(i)));
            let detailed = polygon([(50.0, 0.0)].into_iter().chain(zigzag).chain([(50.0, 1999.0)]));
            let beside = |i: i32| rect(45.0, 10.0 * f64::from(i) + 50.0, 50.0, 10.0 * f64::from(i) + 55.0);
            let mut regions: Regions = (0..small).map(|i| (beside(i), RegionFill { alpha: 0.5, ..fill() })).collect();
            regions.push((detailed.clone(), fill()));
            let mut work = MAX_WORK;
            let mut areas = Areas::new(regions.iter().map(|(path, _)| (path, 0)), small as usize, INSIDE);
            for (k, (path, _)) in regions.iter().enumerate().take(small as usize) {
                let wide = areas.extended(k, path, &mut work).unwrap();
                assert!(is(&wide, [45.0, path.bounds().unwrap().y0, 51.0, path.bounds().unwrap().y1], 25.0 + 5.0), "{k}: {wide:?}");
            }
            MAX_WORK - work
        };
        // The first one works out what lies beside the detailed region, once for all of them.
        let each = (work_for(190) - work_for(90)) / 100;
        assert!(each < 10_000, "{each} comparisons for each");
    }

    /// The work that many small regions take grows with their number, and not with its square.
    #[test]
    fn many_small_regions_take_work_in_proportion() {
        let work_for = |n: i32| {
            let regions: Regions =
                (0..n * n).map(|i| (f64::from(i % n), f64::from(i / n))).map(|(x, y)| (rect(x, y, x + 1.0, y + 1.0), fill())).collect();
            let mut areas = Areas::new(regions.iter().map(|(path, _)| (path, 0)), 0, INSIDE);
            let mut work = MAX_WORK;
            let found = regions.iter().enumerate().filter(|(k, (path, _))| areas.extended(*k, path, &mut work).is_some()).count();
            assert_eq!(found, regions.len() - 1, "all but the last one reach under another");
            (MAX_WORK - work) / regions.len()
        };
        let (few, many) = (work_for(10), work_for(40));
        assert!(many < 2 * few, "{few} for each of 100, {many} for each of 1,600");
    }

    /// A gentle curve 40 points wide, and the direction across it.
    fn arch(t: f64) -> (Point, Vec2) {
        let (x, y) = (40.0 * t, 3.0 * t * (1.0 - t));
        let slope = 3.0 * (1.0 - 2.0 * t) / 40.0;
        (Point::new(x, y), Vec2::new(-slope, 1.0) / slope.hypot(1.0))
    }

    /// The area between two copies of the part `t` of [`arch`], moved up by `up.0` and `up.1`.
    fn step(t: (f64, f64), up: (f64, f64)) -> PathData {
        let [from, to] = [t.0, t.1].map(|t| arch(t).0);
        let tangent = |t: f64| Vec2::new(40.0, 3.0 * (1.0 - 2.0 * t)) * ((to.x - from.x) / 120.0);
        let (after, before) = (from + tangent(t.0), to - tangent(t.1));
        let [low, high] = [up.0, up.1].map(|y| Vec2::new(0.0, y));
        PathData::single(SubPath::new(
            vec![
                Anchor::with_handles(from + low, from + low, after + low),
                Anchor::with_handles(to + low, before + low, to + low),
                Anchor::with_handles(to + high, to + high, before + high),
                Anchor::with_handles(from + high, after + high, from + high),
            ],
            true,
        ))
    }

    /// The steps of a blend go a point under those after them, and less where the last one ends before
    /// that. Beside an opaque object that touches the last step, all of them go a point.
    #[test]
    fn the_steps_of_a_blend_go_under_the_ones_after_them() {
        let mut regions: Vec<_> = (0..5).map(|i| step((0.0, 1.0), (0.4 * f64::from(i), 0.4 * f64::from(i + 1)))).collect();
        regions.push(step((0.25, 0.5), (2.0, 5.0)));
        let mut areas = Areas::new(regions.iter().map(|path| (path, 0)), 0, INSIDE);
        for (k, free) in [1.0, 0.95, 0.55, 0.15, 0.0].into_iter().enumerate() {
            let wide = areas.extended(k, &regions[k], &mut { MAX_WORK }).unwrap();
            for (t, depth) in [(0.375, 1.0), (0.12, free), (0.8, free)] {
                let (p, out) = arch(t);
                let at = |away: f64| p + Vec2::new(0.0, 0.4 * (k + 1) as f64) + out * away;
                let [inside, outside] = [at(depth - 0.04), at(depth + 0.04)];
                assert!(holds(&wide, inside.x, inside.y) && !holds(&wide, outside.x, outside.y), "step {k} at {t} goes {depth} points");
            }
        }
    }

    /// Each of 400 slanted steps of a blend takes about as much work as each of 100 does, although the bounds of
    /// all of them overlap. The last ones have too little over them to go under it.
    #[test]
    fn the_steps_of_a_long_blend_take_work_in_proportion() {
        let side = |i: i32| (0..=100).map(move |k| 2.0 * f64::from(k)).map(move |y| Point::new(0.5 * f64::from(i) + y, y));
        let slanted = |i: i32| PathData::single(SubPath::polyline(&side(i).chain(side(i + 1).rev()).collect::<Vec<_>>(), true));
        let work_for = |n: i32| {
            let regions: Vec<_> = (0..n).map(slanted).collect();
            let mut areas = Areas::new(regions.iter().map(|path| (path, 0)), 0, INSIDE);
            let mut work = MAX_WORK;
            let found = regions.iter().enumerate().filter(|(k, path)| areas.extended(*k, path, &mut work).is_some()).count();
            assert!(found >= regions.len() - 4, "{found} of {n} steps go under others");
            (MAX_WORK - work) / regions.len()
        };
        let (few, many) = (work_for(100), work_for(400));
        assert!(4 * many < 5 * few, "{few} for each of 100, {many} for each of 400");
    }

    /// A rectangle of `size` points with the outlines `holes` cut out of it.
    fn around<'a>(size: f64, holes: impl IntoIterator<Item = &'a PathData>) -> PathData {
        holes.into_iter().fold(rect(0.0, 0.0, size, size), with_hole)
    }

    /// `back` extended under `over`, and the work that takes.
    fn under(back: &PathData, over: &[PathData]) -> (PathData, usize) {
        let mut areas = Areas::new([back].into_iter().chain(over).map(|path| (path, 0)), 1, INSIDE);
        let mut work = MAX_WORK;
        let wide = areas.extended(0, back, &mut work).unwrap();
        (wide, MAX_WORK - work)
    }

    /// What a region with many small ones on it takes grows with their number: neither its lines nor
    /// the regions on it are compared with every stretch of its edges.
    #[test]
    fn a_region_with_many_others_on_it_takes_work_in_proportion() {
        let work_for = |n: i32| {
            let dots: Vec<_> = (0..n * n)
                .map(|i| (4.0 * f64::from(i % n) + 2.0, 4.0 * f64::from(i / n) + 2.0))
                .map(|(x, y)| shapes::ellipse(Rect::new(x - 1.25, y - 1.25, x + 1.25, y + 1.25)))
                .collect();
            let size = 4.0 * f64::from(n);
            let (wide, work) = under(&around(size, &dots), &dots);
            assert!(holds(&wide, 3.1, 2.0) && holds(&wide, size - 3.1, size - 2.0), "it goes under the dots");
            work / dots.len()
        };
        let (few, many) = (work_for(10), work_for(40));
        assert!(many < 2 * few, "{few} for each of 100, {many} for each of 1,600");
    }

    /// A hole keeps the part of its outline around what its sides don't reach, around an opening in the
    /// region that fills it, along a gap beside that region, and around a slit at its end. The slit is so
    /// thin that the region around it is also what lies beyond each of its edges.
    #[test]
    fn a_hole_stays_open_where_the_region_around_it_does_not_reach() {
        let (wide_hole, hole) = (rect(48.0, 48.0, 52.0, 52.0), rect(49.1, 40.0, 50.9, 60.0));
        let with_opening = with_hole(hole.clone(), &rect(49.95, 49.0, 50.05, 51.0));
        let beside_a_gap = rect(49.13, 40.0, 50.9, 60.0);
        let slit = [(50.015, 60.0), (50.015, 62.0), (49.985, 62.0), (49.985, 60.0)];
        let with_slit = polygon([(49.1, 60.0), (49.1, 40.0), (50.9, 40.0), (50.9, 60.0)].into_iter().chain(slit));
        for (name, hole, over, open, covered) in [
            ("a wide hole", &wide_hole, &wide_hole, (50.0, 50.0), (48.5, 50.0)),
            ("an opening", &hole, &with_opening, (50.0, 50.0), (49.5, 42.0)),
            ("a gap", &hole, &beside_a_gap, (49.115, 50.0), (49.5, 50.0)),
            ("a slit", &with_slit, &hole, (50.0, 61.0), (49.5, 50.0)),
        ] {
            let (wide, _) = under(&around(100.0, [hole]), std::slice::from_ref(over));
            assert!(!holds(&wide, open.0, open.1), "{name}: {wide:?}");
            assert!(holds(&wide, covered.0, covered.1), "{name}: {wide:?}");
        }
    }

    /// A cut in a part of the region that lies in a narrow hole stays open, also one that is too thin to
    /// have nothing beyond its edges.
    #[test]
    fn a_thin_cut_in_an_island_in_a_narrow_hole_stays_open() {
        let (hole, island) = (rect(49.1, 40.0, 50.9, 60.0), rect(49.6, 45.0, 50.4, 55.0));
        let (mut cut, mut inside) = (rect(49.985, 48.0, 50.015, 52.0), island.clone());
        cut.reverse();
        inside.reverse();
        let joined = |parts: Vec<PathData>| PathData::new(parts.into_iter().flat_map(|p| p.subpaths).collect());
        let (wide, _) = under(&joined(vec![around(100.0, [&hole]), island, cut]), &[joined(vec![hole, inside])]);
        assert!(!holds(&wide, 50.0, 50.0), "{wide:?}");
        assert!(holds(&wide, 49.25, 50.0) && holds(&wide, 49.7, 50.0), "{wide:?}");
    }

    /// A narrow part of a region is not taken for a hole: it stays, and goes under the region around it.
    #[test]
    fn a_narrow_part_of_a_region_inside_another_stays() {
        let part = rect(49.5, 40.0, 50.5, 60.0);
        let (wide, _) = under(&part, &[around(100.0, [&part])]);
        assert!(holds(&wide, 50.0, 50.0) && holds(&wide, 48.6, 50.0), "{wide:?}");
    }

    /// A narrow hole takes less work than one that keeps a part of its outline, for which each edge
    /// looks at what lies ahead of it.
    #[test]
    fn a_narrow_hole_closes_without_looking_ahead() {
        let work_for = |size: f64| {
            let holes: Vec<_> = (0..400)
                .map(|i| (4.0 * f64::from(i % 20) + 2.0, 4.0 * f64::from(i / 20) + 2.0))
                .map(|(x, y)| rect(x - size / 2.0, y - size / 2.0, x + size / 2.0, y + size / 2.0))
                .collect();
            let (wide, work) = under(&around(80.0, &holes), &holes);
            (wide.subpaths.len(), work)
        };
        let ((closed, less), (open, more)) = (work_for(1.9), work_for(2.1));
        assert_eq!((closed, open), (1, 401));
        assert!(2 * less < more, "{less} for narrow holes, {more} for wider ones");
    }

    /// A disc that only just goes under the ring around it keeps all of its own paint: the straight
    /// lines under the ring don't cut off any of it.
    #[test]
    fn a_region_keeps_its_paint_under_a_narrow_ring() {
        let circle = |r: f64| shapes::ellipse(Rect::new(-r, -r, r, r));
        for radius in [88.0, 93.0, 98.0] {
            let disc = circle(radius);
            let mut inner = disc.clone();
            inner.reverse();
            let ring = PathData::new([circle(radius + 0.275), inner].into_iter().flat_map(|p| p.subpaths).collect());
            let mut areas = Areas::new([(&disc, 0), (&ring, 0)].into_iter(), 1, INSIDE);
            let wide = areas.extended(0, &disc, &mut { MAX_WORK }).unwrap();
            let (mut lost, mut gained) = (0, 0);
            for i in 0..10_000 {
                // Places around the edge, from a little inside of it to a little outside.
                let v = Vec2::from_angle(0.00628 * f64::from(i / 10)) * (radius - 0.005 + 0.0025 * f64::from(i % 10));
                match (holds(&disc, v.x, v.y), holds(&wide, v.x, v.y)) {
                    (true, false) => lost += 1,
                    (false, true) => gained += 1,
                    _ => {}
                }
            }
            assert_eq!(lost, 0, "of the paint of a disc of radius {radius}");
            assert!(gained > 1000, "{gained} places under the ring around a disc of radius {radius}");
        }
    }

    /// A region that takes more than its part of the work keeps its outline, and so do those beside
    /// it that need its edges. The others are extended all the same.
    #[test]
    fn a_region_that_takes_too_much_leaves_work_to_the_others() {
        // The edges of the triangle take far more looks than those of the squares.
        let triangle = polygon([(0.0, 0.0), (10_000.0, 0.0), (0.0, 10_000.0)]);
        let square = |x: f64| rect(x, 20_000.0, x + 10.0, 20_010.0);
        let beside = rect(-10.0, 0.0, 0.0, 10.0);
        // The triangle has the fewest anchors, so it is over the square beside it, which comes before
        // the others in taking its part of the work.
        let paths = (0..10).map(|i| square(10.0 * f64::from(i))).chain([beside.clone(), triangle.clone()]);
        let mut regions: Regions = paths.map(|path| (path, fill())).collect();
        underlap_within(&mut regions, 400_000);
        let extended = |old: &PathData| !regions.iter().any(|(path, _)| path == old);
        assert!(!extended(&triangle) && !extended(&beside));
        assert_eq!((0..10).filter(|i| extended(&square(10.0 * f64::from(*i)))).count(), 9, "all but the last one");
        let mut regions = vec![(beside.clone(), fill()), (triangle, fill())];
        underlap(&mut regions);
        assert_ne!(regions[0].0, beside, "with enough work for it");
    }

    /// The regions left when the work runs out keep their outlines, those with the most anchors
    /// first, and so do all of them when the operation is cancelled.
    #[test]
    fn regions_past_the_work_limit_keep_their_outlines() {
        let row = || -> Regions {
            let zigzag = (0..2000).map(|i| (-1.0 - f64::from(i % 2), 0.005 * f64::from(i)));
            let detailed = polygon([(0.0, 0.0)].into_iter().chain(zigzag).chain([(0.0, 10.0)]));
            let squares = (0..10).map(|i| f64::from(i) * 10.0).map(|x| rect(x, 0.0, x + 10.0, 10.0));
            [detailed].into_iter().chain(squares).map(|path| (path, fill())).collect()
        };
        let mut all = row();
        underlap(&mut all);
        assert!(all.iter().zip(row()).take(10).all(|((a, _), (b, _))| *a != b));
        let mut regions = row();
        underlap_within(&mut regions, 100_000);
        assert_eq!(regions[0].0, row()[0].0);
        assert_eq!(regions[9].0, all[9].0);
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        let mut regions = row();
        vectorcraft_doc::cancel::scope(&token, None, || underlap(&mut regions));
        assert!(regions.iter().zip(row()).all(|((a, _), (b, _))| *a == b));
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

    /// An image that grows under regions to its left and above it starts whole pixels before its own
    /// area, no further than its outline reaches, so its pixels stay where they are. Pixels wider
    /// than the reach leave the start in place.
    #[test]
    fn an_image_that_reaches_under_regions_keeps_its_pixels_in_place() {
        let area = Rect::new(40.0, 40.0, 160.0, 100.0);
        let regions = vec![(rect(0.0, 40.0, 40.0, 100.0), fill()), (rect(40.0, 0.0, 160.0, 40.0), fill())];
        // The pixels at 150, 300 and 36 ppi, and how many of them fit in the reach.
        for (px, pixels) in [(0.48, 2.0), (0.24, 4.0), (2.0, 0.0)] {
            for clip in [None, Some(shapes::rectangle(area))] {
                let clipped = clip.is_some();
                let (r, _) = image_underlap(area, clip, &regions, px);
                for grown in [area.x0 - r.x0, area.y0 - r.y0] {
                    assert!((grown / px - pixels).abs() < 1e-6, "{px} pt pixels, clipped {clipped}: {r:?}");
                }
            }
        }
    }
}
