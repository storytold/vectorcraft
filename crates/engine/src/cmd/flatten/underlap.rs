//! Flattened areas reach under the ones painted over them.
//!
//! Two areas that only touch share the pixels along their edge: a renderer that antialiases each
//! one lets the paper show through there, as a light line. Each region and the image therefore go a
//! little way under the opaque regions painted after them, so those pixels are covered.

use std::cmp::Reverse;

use super::apply::{RegionFill, Regions, spread_fits};
use super::compose::grown_clip;
use super::{FillRule, Paint, PathData, Rect, po, shapes};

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
    use vectorcraft_color::Color;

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
