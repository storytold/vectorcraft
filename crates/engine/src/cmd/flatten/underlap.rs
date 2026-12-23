//! Flattened areas reach under the ones painted over them.
//!
//! Two areas that only touch share the pixels along their edge: a renderer that antialiases each
//! one lets the paper show through there, as a light line. Each region and the image therefore go a
//! little way under the opaque regions painted after them, so those pixels are covered.

use std::cmp::Reverse;
use std::ops::RangeInclusive;

use craft_geom::{Anchor, Point, SubPath};

use super::super::pathops::{offset_threads, ordered_map};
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

/// The miter limit of the offsets that find the outer edge: how many times its distance a corner
/// reaches at most.
const MITER: f64 = 4.0;

/// The most work [`underlap`] does for one group, in comparisons of bounds: the path operations of
/// about a million segments. The regions with the most anchors come first, and those that need more
/// than what is left keep their outlines.
const MAX_WORK: usize = 1 << 28;

/// The comparisons that count as much work as one path segment in the path operations.
const SEGMENT_WORK: usize = 256;

/// One region takes at most one part in this many of the work left to find its edges near others.
const SHARE: usize = 8;

/// The regions [`underlap`] extends at once for each thread.
const BATCH: usize = 4;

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
    underlap_within(regions, MAX_WORK, offset_threads());
}

/// [`underlap`] with at most `work` on `threads` threads. The outlines don't depend on `threads`.
fn underlap_within(regions: &mut Regions, mut work: usize, threads: usize) {
    regions.sort_by_key(|(path, fill)| (fill.covers(), Reverse(path.anchor_count())));
    let first_opaque = regions.partition_point(|(_, fill)| !fill.covers());
    if first_opaque == regions.len() {
        return;
    }
    let bounds: Vec<Option<Rect>> = regions.iter().map(|(path, _)| path.bounds()).collect();
    let index = Columns::new(&bounds, first_opaque);
    let batch = threads.max(1).saturating_mul(BATCH);
    let mut next = 0;
    let cancelled = vectorcraft_doc::cancel::is_cancelled;
    while next < regions.len() && work > 0 && !cancelled() {
        // The work is counted here, region by region, so the same ones are extended on any machine.
        let mut jobs: Vec<(usize, &PathData, PathData)> = vec![];
        while next < regions.len() && work > 0 && jobs.len() < batch && !cancelled() {
            let k = next;
            next += 1;
            let (Some((path, fill)), Some(Some(own))) = (regions.get(k), bounds.get(k)) else { continue };
            // The opaque regions after this one, which still have their own outlines.
            let near = index.near(own.inflate(REACH, REACH), first_opaque.max(k + 1), &bounds, &mut work);
            let over = near.into_iter().filter_map(|(i, b)| regions.get(i).filter(|(_, f)| f.line == fill.line).map(|(p, _)| (p, b)));
            if let Some(over) = beside(path, over, INSIDE, &mut work, SHARE) {
                jobs.push((k, path, over));
            }
        }
        let extend = |(k, path, over): &(usize, &PathData, PathData)| (*k, if cancelled() { None } else { widened(path, over, INSIDE) });
        let (wide, _) = ordered_map(&jobs, threads, extend, |_| false);
        for (k, wide) in wide.into_iter().flatten() {
            let (Some(wide), Some((path, fill))) = (wide, regions.get_mut(k)) else { continue };
            // A spread gradient can need more runs over the larger area than a file holds.
            if let Paint::Gradient(g) = &fill.paint
                && !wide.bounds().is_some_and(|b| spread_fits(g, b))
            {
                continue;
            }
            *path = wide;
        }
    }
}

/// The bounds of regions, or of the segments of one, in columns or rows of the area they take up,
/// each listed in every column it reaches, to find those near a place without comparing all of
/// them.
struct Columns {
    rows: bool,
    start: f64,
    width: f64,
    lists: Vec<Vec<usize>>,
    /// Those that reach more than [`Self::LONG`] columns, which are in none of the `lists`.
    long: Vec<usize>,
}

impl Columns {
    /// The most columns that list the same bounds.
    const LONG: usize = 8;

    /// The columns of `bounds` from index `from` on: across the shorter side when long ones along the
    /// longer side make that the cheaper way.
    fn new(bounds: &[Option<Rect>], from: usize) -> Self {
        let all = bounds.iter().skip(from).flatten().copied().reduce(|a, b| a.union(b)).unwrap_or_default();
        let rows = all.height() > all.width();
        let columns = Self::along(rows, all, bounds, from);
        if columns.long.is_empty() {
            return columns;
        }
        let other = Self::along(!rows, all, bounds, from);
        if other.cost() < columns.cost() { other } else { columns }
    }

    /// About how many comparisons it takes to find what is near each of the bounds in turn.
    fn cost(&self) -> u64 {
        let long = self.long.len() as u64;
        let lists = self.lists.iter().map(|list| list.len() as u64);
        let (all, each) = lists.fold((long, 0), |(all, each), n| (all + n, each + n * (n + long)));
        each + long * all
    }

    /// The columns (or `rows`) of `bounds` from index `from` on, which lie in `all`.
    fn along(rows: bool, all: Rect, bounds: &[Option<Rect>], from: usize) -> Self {
        let listed = || bounds.iter().enumerate().skip(from).filter_map(|(i, b)| b.map(|b| (i, b)));
        let count = listed().count().isqrt().max(1);
        let (start, length) = if rows { (all.y0, all.height()) } else { (all.x0, all.width()) };
        let mut columns = Self { rows, start, width: length / count as f64, lists: vec![vec![]; count], long: vec![] };
        for (i, b) in listed() {
            let reached = columns.reached(b);
            if reached.end() - reached.start() >= Self::LONG {
                columns.long.push(i);
                continue;
            }
            for list in columns.lists.get_mut(reached).into_iter().flatten() {
                list.push(i);
            }
        }
        columns
    }

    /// The columns that `r` reaches: the first or the last one for what lies outside of them.
    fn reached(&self, r: Rect) -> RangeInclusive<usize> {
        let (lo, hi) = if self.rows { (r.y0, r.y1) } else { (r.x0, r.x1) };
        let last = self.lists.len().saturating_sub(1);
        let column = |v: f64| if self.width > 0.0 { (((v - self.start) / self.width).max(0.0) as usize).min(last) } else { 0 };
        column(lo)..=column(hi).max(column(lo))
    }

    /// The indices from `from` on whose bounds in `bounds` meet `reach`, in ascending order, with
    /// these bounds. Each one looked at takes one of `work`: when that is too little, it is used up
    /// and none are found.
    fn near(&self, reach: Rect, from: usize, bounds: &[Option<Rect>], work: &mut usize) -> Vec<(usize, Rect)> {
        let mut found = vec![];
        for list in self.lists.get(self.reached(reach)).into_iter().flatten().chain([&self.long]) {
            let later = list.get(list.partition_point(|i| *i < from)..).unwrap_or_default();
            let Some(left) = work.checked_sub(later.len()) else {
                *work = 0;
                return vec![];
            };
            *work = left;
            found.extend(later.iter().filter_map(|&i| bounds.get(i).copied().flatten().filter(|b| meet(reach, *b)).map(|b| (i, b))));
        }
        found.sort_unstable_by_key(|(i, _)| *i);
        found.dedup_by_key(|(i, _)| *i);
        found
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
            (n > 0.0).then(|| sum / n)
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
/// left.
fn extended<'a>(path: &PathData, over: impl Iterator<Item = (&'a PathData, Rect)>, margin: f64, work: &mut usize) -> Option<PathData> {
    let over = beside(path, over, margin, work, 1)?;
    widened(path, &over, margin)
}

/// The parts of `over` (each with its bounds) that [`widened`] needs to extend `path` under them by
/// `margin`: each one near its edge, cut to what can change the result ([`cut`]). `None` when none
/// is near, or when there is less than the `work` left that finding and using them needs: what using
/// them needs is then left for other paths. Finding the edges near the neighbors takes at most one
/// part in `share` of the work.
fn beside<'a>(path: &PathData, over: impl Iterator<Item = (&'a PathData, Rect)>, margin: f64, work: &mut usize, share: usize) -> Option<PathData> {
    let spend = |work: &mut usize, n: usize| work.checked_sub(n).map(|left| *work = left).is_some();
    let reach = path.bounds()?.inflate(REACH, REACH);
    let near: Vec<(&PathData, Rect)> = over.filter(|(_, b)| meet(reach, *b)).collect();
    if near.is_empty() {
        return None;
    }
    let edges: Vec<Option<Rect>> = path.to_bezpath().segments().map(|s| Some(craft_geom::path::segment_bounds(s))).collect();
    let anchors = near.iter().map(|(p, _)| p.anchor_count()).sum::<usize>();
    if !spend(work, edges.len().saturating_add(anchors)) {
        return None;
    }
    let index = Columns::new(&edges, 0);
    // What lies further from an edge of `path` changes nothing within its reach: the corners of the
    // two offsets that find the outer edge reach no further than their miter limit.
    let far = REACH + MITER * (2.0 * CLOSE + margin);
    let mut look = *work / share.max(1);
    *work -= look;
    let mut over = PathData::default();
    for (p, b) in near {
        let within = index.near(b.inflate(far, far), 0, &edges, &mut look);
        if look == 0 {
            return None;
        }
        if within.iter().any(|(_, e)| meet(*e, b.inflate(REACH, REACH)))
            && let Some(window) = within.into_iter().map(|(_, e)| e).reduce(|a, b| a.union(b))
        {
            over.subpaths.extend(cut(p, window.inflate(far, far)).subpaths);
        }
    }
    *work += look;
    let segments = over.anchor_count().saturating_add(edges.len());
    (!over.is_empty() && spend(work, segments.saturating_mul(SEGMENT_WORK))).then_some(over)
}

/// `path` with each run of segments that lies beyond one side of `window` replaced by a straight
/// line, which lies beyond that side too: inside `window` it covers the same area with fewer
/// anchors. Outside of it the area can differ, within the bounds of `path`.
fn cut(path: &PathData, window: Rect) -> PathData {
    let left = |sp| shortened(sp, |p| p.x < window.x0);
    let right = |sp| shortened(sp, |p| p.x > window.x1);
    let above = |sp| shortened(sp, |p| p.y < window.y0);
    let below = |sp| shortened(sp, |p| p.y > window.y1);
    PathData::new(path.subpaths.iter().cloned().filter_map(|sp| left(sp).and_then(right).and_then(above).and_then(below)).collect())
}

/// The closed `sp` with a straight line for each run of segments whose points are all `beyond` a
/// line, or `None` when all of them are. An open one stays as it is.
fn shortened(sp: SubPath, beyond: impl Fn(Point) -> bool) -> Option<SubPath> {
    if !sp.closed || sp.anchors.is_empty() {
        return Some(sp);
    }
    let gone: Vec<bool> = (0..sp.anchors.len())
        .map(|i| {
            let c = sp.segment(i);
            [c.p0, c.p1, c.p2, c.p3].into_iter().all(&beyond)
        })
        .collect();
    if !gone.contains(&true) {
        return Some(sp);
    }
    if !gone.contains(&false) {
        return None;
    }
    // Whether the segment before each anchor goes, and the one after it.
    let before = gone.last().into_iter().chain(&gone);
    let anchors = sp.anchors.iter().zip(before.zip(&gone)).filter_map(|(a, (before, after))| match (*before, *after) {
        (true, true) => None,
        (true, false) => Some(Anchor::with_handles(a.p, a.p, a.h_out)),
        (false, true) => Some(Anchor::with_handles(a.p, a.h_in, a.p)),
        (false, false) => Some(*a),
    });
    Some(SubPath::new(anchors.collect(), true))
}

/// `path` with what [`beside`] found of the regions over it, `over`, within [`REACH`] of its edge,
/// but for the last `margin` before the outer edge the two make. `None` when that adds no area or
/// when the paths are too complex to resolve.
fn widened(path: &PathData, over: &PathData, margin: f64) -> Option<PathData> {
    // Round corners: a mitered one reaches further than the distance.
    let grown = grown_clip(path.clone(), REACH, po::Join::Round);
    let join = po::Join::Miter;
    // The area and the regions over it as one, with the gaps along their shared edges closed.
    let all = PathData::new(path.subpaths.iter().chain(&over.subpaths).cloned().collect());
    let whole = po::try_offset_path(&all, CLOSE, join, MITER).or_else(|_| po::try_unite_all(&[(&all, FillRule::NonZero)])).ok()?;
    let inside = po::try_offset_path(&whole, -(CLOSE + margin), join, MITER).ok()?;
    // Only what the regions over it hide is added: a gap the art has stays open.
    let parts = [path, &grown, &inside, over].map(|p| (p, FillRule::NonZero));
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

    /// Ten squares side by side, each 10 points wide.
    fn row() -> Regions {
        (0..10).map(|i| f64::from(i) * 10.0).map(|x| (rect(x, 0.0, x + 10.0, 10.0), fill())).collect()
    }

    /// Small see-through regions along the straight side of an opaque one with 2,000 corners on
    /// its other side cost what the short stretch beside each of them does, and reach under it
    /// just as they do under the whole outline.
    #[test]
    fn a_detailed_neighbor_costs_only_its_part_beside_a_region() {
        let zigzag = (0..2000).map(|i| (100.0 + f64::from(i % 2), f64::from(i)));
        let points: Vec<_> = [(50.0, 0.0)].into_iter().chain(zigzag).chain([(50.0, 1999.0)]).map(|(x, y)| Point::new(x, y)).collect();
        let detailed = PathData::single(SubPath::polyline(&points, true));
        let small = |i: i32| rect(45.0, 100.0 * f64::from(i) + 50.0, 50.0, 100.0 * f64::from(i) + 55.0);
        let mut regions: Regions = (0..8).map(|i| (small(i), RegionFill { alpha: 0.5, ..fill() })).collect();
        regions.push((detailed.clone(), fill()));
        // A quarter of what the path operations on the whole outline take for one of them.
        underlap_within(&mut regions, detailed.anchor_count() * SEGMENT_WORK / 4, 1);
        assert_eq!(regions[8].0, detailed);
        for (i, (wide, _)) in (0..8).zip(&regions) {
            let whole = widened(&small(i), &detailed, INSIDE).unwrap();
            let b = whole.bounds().unwrap();
            assert!(b.x1 > 50.5 && is(wide, [b.x0, b.y0, b.x1, b.y1], po::area(&whole, FillRule::NonZero)), "{i}: {wide:?}");
        }
    }

    /// The area from x = 0 to a zigzag of 2,000 corners between x = 100 and x = 101.
    fn detailed() -> PathData {
        let zigzag = (0..2000).map(|i| (100.0 + f64::from(i % 2), f64::from(i)));
        let points: Vec<_> = [(0.0, 0.0)].into_iter().chain(zigzag).chain([(0.0, 1999.0)]).map(|(x, y)| Point::new(x, y)).collect();
        PathData::single(SubPath::polyline(&points, true))
    }

    /// Finding which segments of a detailed region lie near each of its many neighbors doesn't
    /// compare every segment with every neighbor.
    #[test]
    fn many_neighbors_are_not_compared_with_every_segment() {
        let path = detailed();
        let squares: Vec<PathData> = (0..100).map(|i| f64::from(i) * 20.0).map(|y| rect(101.0, y, 106.0, y + 5.0)).collect();
        let mut work = MAX_WORK;
        let over = beside(&path, squares.iter().map(|p| (p, p.bounds().unwrap())), INSIDE, &mut work, SHARE).unwrap();
        assert_eq!(over.subpaths.len(), squares.len());
        let compared = MAX_WORK - work - (over.anchor_count() + path.anchor_count()) * SEGMENT_WORK;
        assert!(compared < path.anchor_count() * squares.len() / 4, "{compared} comparisons");
    }

    /// A region whose path operations need more work than there is keeps its outline, and the ones
    /// after it still use what there is.
    #[test]
    fn a_region_past_the_work_limit_leaves_it_to_the_others() {
        let mut regions = vec![(detailed(), fill()), (rect(101.0, 0.0, 150.0, 1999.0), fill())];
        regions.extend((0..2).map(|i| f64::from(i) * 10.0 + 300.0).map(|x| (rect(x, 0.0, x + 10.0, 10.0), fill())));
        underlap_within(&mut regions, 100 * SEGMENT_WORK, 1);
        assert_eq!(regions[0].0, detailed());
        assert!((regions[2].0.bounds().unwrap().x1 - 311.0).abs() < 0.01, "{:?}", regions[2].0);
    }

    /// Cutting an outline leaves what it covers inside the window as it is: across a curve, around
    /// a hole, with the window wholly inside, and with the outline wholly beyond it.
    #[test]
    fn a_cut_outline_covers_the_same_inside_the_window() {
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut hole = shapes::ellipse(Rect::new(40.0, 40.0, 60.0, 60.0));
        hole.reverse();
        let ring = PathData::new(circle.subpaths.iter().chain(&hole.subpaths).cloned().collect());
        let covers = |p: &PathData, x: f64, y: f64| craft_geom::Shape::winding(&p.to_bezpath(), Point::new(x, y)) != 0;
        for window in [Rect::new(80.0, 10.0, 120.0, 30.0), Rect::new(30.0, 45.0, 50.0, 70.0), Rect::new(65.0, 45.0, 70.0, 50.0)] {
            let part = cut(&ring, window);
            for i in 0..100 {
                let x = window.x0 + window.width() * (f64::from(i % 10) + 0.5) / 10.0;
                let y = window.y0 + window.height() * (f64::from(i / 10) + 0.5) / 10.0;
                assert_eq!(covers(&part, x, y), covers(&ring, x, y), "{window:?} at {x}, {y}");
            }
        }
        assert!(cut(&ring, Rect::new(101.0, 0.0, 110.0, 100.0)).is_empty());
        assert_eq!(cut(&ring, ring.bounds().unwrap()), ring);
    }

    /// The outlines are the same on one thread and on several, with more regions than one batch.
    #[test]
    fn the_threads_do_not_change_the_outlines() {
        let on = |threads| {
            let mut regions = row();
            underlap_within(&mut regions, MAX_WORK, threads);
            regions.into_iter().map(|(path, _)| path).collect::<Vec<_>>()
        };
        let one = on(1);
        assert_eq!(on(2), one);
        for (i, path) in (0..10).zip(&one) {
            let reach = if i < 9 { 1.0 } else { 0.0 };
            assert!((path.bounds().unwrap().x1 - (f64::from(i) * 10.0 + 10.0 + reach)).abs() < 0.01, "{i}: {path:?}");
        }
    }

    /// The regions left when the work runs out keep their outlines, and so do all of them when the
    /// operation is cancelled.
    #[test]
    fn regions_past_the_work_limit_keep_their_outlines() {
        let mut regions = row();
        // Enough for the first squares, which take the path operations of a few segments each.
        underlap_within(&mut regions, 40 * SEGMENT_WORK, 1);
        assert!(regions[0].0.bounds().unwrap().x1 > 10.5, "{:?}", regions[0].0);
        assert_eq!(regions[8].0, row()[8].0);
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        let mut regions = row();
        vectorcraft_doc::cancel::scope(&token, None, || underlap(&mut regions));
        assert!(regions.iter().zip(row()).all(|((a, _), (b, _))| *a == b));
    }

    /// The regions near a place are the later ones whose bounds meet it, each once and in order,
    /// whether they lie side by side or one below the other. Looking them up takes fewer
    /// comparisons than there are regions.
    #[test]
    fn regions_near_a_place_are_found_without_comparing_all() {
        for down in [false, true] {
            let turned = |r: Rect| if down { Rect::new(r.y0, r.x0, r.y1, r.x1) } else { r };
            // A hundred squares in a row, one region with no bounds, and a strip along all of them.
            let squares = (0..100).map(|i| f64::from(i) * 10.0).map(|x| Some(turned(Rect::new(x, 0.0, x + 10.0, 10.0))));
            let bounds: Vec<Option<Rect>> = squares.chain([None, Some(turned(Rect::new(0.0, 10.0, 1000.0, 20.0)))]).collect();
            let columns = Columns::new(&bounds, 5);
            let near = |reach: Rect, from: usize| {
                let mut work = 1000;
                let found = columns.near(turned(reach), from, &bounds, &mut work);
                assert!(1000 - work < 50, "{} comparisons", 1000 - work);
                found.into_iter().map(|(i, _)| i).collect::<Vec<_>>()
            };
            assert_eq!(near(Rect::new(495.0, 5.0, 515.0, 15.0), 5), [49, 50, 51, 101], "down {down}");
            assert_eq!(near(Rect::new(495.0, 5.0, 515.0, 15.0), 51), [51, 101], "down {down}");
            assert_eq!(near(Rect::new(495.0, 5.0, 515.0, 8.0), 5), [49, 50, 51], "down {down}");
            assert!(near(Rect::new(2000.0, 5.0, 2010.0, 8.0), 5).is_empty(), "down {down}");
        }
    }

    /// Strips along the longer side of the area they take up are found by their place across it. Ones
    /// as large as the whole area are each looked at once, not once for every column they cross.
    #[test]
    fn long_regions_are_compared_at_most_once() {
        let near_within = |bounds: &[Option<Rect>], limit: usize| {
            let mut work = limit;
            let found = Columns::new(bounds, 0).near(Rect::new(0.0, 49.5, 1000.0, 50.5), 0, bounds, &mut work);
            (found.into_iter().map(|(i, _)| i).collect::<Vec<_>>(), limit - work)
        };
        let near = |bounds: &[Option<Rect>]| near_within(bounds, 1000);
        let strips: Vec<Option<Rect>> = (0..100).map(f64::from).map(|y| Some(Rect::new(0.0, y, 1000.0, y + 1.0))).collect();
        let (found, compared) = near(&strips);
        assert_eq!(found, [49, 50]);
        assert!(compared < strips.len() / 2, "{compared} comparisons");
        let large = [Some(Rect::new(0.0, 0.0, 1000.0, 100.0)); 100];
        let (found, compared) = near(&large);
        assert_eq!((found.len(), compared), (100, 100));
        // One comparison too few: none are found.
        assert_eq!(near_within(&large, 99), (vec![], 99));
    }

    /// A region that needs too many comparisons to find what lies beside it keeps its outline, and
    /// leaves some of the work for the others.
    #[test]
    fn looking_beside_a_region_leaves_work_for_the_others() {
        let path = detailed();
        // A hundred neighbors whose bounds meet those of all 2,000 segments: 200,000 comparisons.
        let whole = path.bounds().unwrap();
        let neighbor = shapes::rectangle(whole);
        let neighbors = || [(&neighbor, whole); 100].into_iter();
        let mut work = 1_000_000;
        assert!(beside(&path, neighbors(), INSIDE, &mut work, SHARE).is_none());
        assert!(work > 800_000, "{work} left");
        // An image has the work to itself.
        assert!(beside(&path, neighbors(), INSIDE, &mut 1_000_000, 1).is_some());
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
