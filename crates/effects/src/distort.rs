//! Distort & Transform effects.

use craft_geom::kurbo::ParamCurveDeriv;
use craft_geom::{Affine, Anchor, CubicBez, ParamCurve, PathData, PathSeg, Point, Rect, SubPath, Vec2};
use craft_pathops::addons::pathtools::insert_at;
use serde_json::{Map, Value};
use vectorcraft_doc::random_transform::share;
pub(crate) use vectorcraft_doc::random_transform::{MAX_MOVE, MAX_SCALE, SCALE_SHARES_SWAPPED};
use vectorcraft_doc::segment_length::{segment_length, segment_param, segment_point};
use vectorcraft_doc::{Appearance, Effect};

use crate::util::{
    catmull_rom, fit_piece, flag, map_handles_within, map_nonlinear_within, mean_size, noise, nonlinear_anchors, normal_at, num, pieces, seed,
    smooth_points,
};
use crate::warp::map_version;

fn diag(b: Rect) -> f64 {
    b.width().hypot(b.height()).max(1e-6)
}

/// Free Distort: bilinear map of the bounding box onto four new corners (unit box coordinates).
/// With map `version` 1 ([`map_version`]) each anchor and each handle is moved by itself: no anchor
/// is added, and a side without handles stays straight. Without it the whole outline follows the
/// map in short pieces, making at most `max` anchors ([`map_nonlinear_within`]).
pub fn free_distort(path: &PathData, b: Rect, p: &Value, max: usize) -> PathData {
    let c = free_distort_corners(b, p);
    let (w, h) = (b.width().max(1e-9), b.height().max(1e-9));
    let f = |q: Point| {
        let u = (q.x - b.x0) / w;
        let v = (q.y - b.y0) / h;
        let top = c[0].lerp(c[1], u);
        let bot = c[3].lerp(c[2], u);
        top.lerp(bot, v)
    };
    if map_version(p) > 0 {
        let mut out = path.clone();
        for an in out.subpaths.iter_mut().flat_map(|sp| &mut sp.anchors) {
            *an = Anchor::with_handles(f(an.p), f(an.h_in), f(an.h_out));
        }
        return out;
    }
    map_nonlinear_within(path, free_distort_piece(b), max, f)
}

/// About how long the pieces are that Free Distort splits a path into for bounding box `b`.
fn free_distort_piece(b: Rect) -> f64 {
    diag(b) / 16.0
}

/// How many anchors Distort & Transform effect `id` with params `p` makes of `path`, whose reference
/// box is `b`, within `max`: counted, without making them. `None` for an effect that doesn't add
/// anchors.
pub(crate) fn counted_anchors(id: &str, p: &Value, path: &PathData, b: Rect, seed: u64, max: usize) -> Option<usize> {
    match id {
        "distort.freeDistort" => (map_version(p) == 0).then(|| nonlinear_anchors(path, free_distort_piece(b))),
        "distort.roughen" => {
            let (lens, spacing) = roughen_pieces(path, p, max);
            Some(lens.iter().map(|&len| pieces(len, spacing, MAX_ROUGHEN_POINTS) - 1).fold(path.anchor_count(), usize::saturating_add))
        }
        "distort.transform" => Some(path.anchor_count().saturating_mul(transform_map(b, p, seed).1.saturating_add(1))),
        "distort.twist" => {
            let ang = twist_angle(num(p, "angle", 10.0));
            (ang != 0.0).then(|| nonlinear_anchors(path, twist_piece(b, ang)))
        }
        "distort.zigZag" => {
            let (segs, ends, ridges) = zig_zag_points(path, p, max);
            Some(segs.saturating_mul(ridges + 1).saturating_add(ends))
        }
        _ => None,
    }
}

/// The four corners (top left, top right, bottom right, bottom left) Free Distort with params `p`
/// moves bounding box `b`'s corners to, in the document.
pub(crate) fn free_distort_corners(b: Rect, p: &Value) -> [Point; 4] {
    let mut c = [Point::new(0.0, 0.0), Point::new(1.0, 0.0), Point::new(1.0, 1.0), Point::new(0.0, 1.0)];
    if let Some(arr) = p.get("corners").and_then(Value::as_array) {
        for (i, v) in arr.iter().take(4).enumerate() {
            if let Some(a) = v.as_array()
                && let (Some(x), Some(y)) = (a.first().and_then(Value::as_f64), a.get(1).and_then(Value::as_f64))
                && x.is_finite()
                && y.is_finite()
            {
                c[i] = Point::new(x, y);
            }
        }
    }
    let (w, h) = (b.width().max(1e-9), b.height().max(1e-9));
    c.map(|q| Point::new(b.x0 + q.x * w, b.y0 + q.y * h))
}

/// Pucker & Bloat: each anchor moves `amount` percent of its way to the center of `b` (away from it
/// for a negative amount, Pucker), and each handle as far the other way. A straight segment's
/// handles lie on its anchors, so it bends too.
pub fn pucker_bloat(path: &PathData, b: Rect, amount: f64) -> PathData {
    let a = amount.clamp(-200.0, 200.0) / 100.0;
    if a == 0.0 {
        return path.clone();
    }
    let c = b.center();
    let mut res = path.clone();
    for an in res.subpaths.iter_mut().flat_map(|sp| &mut sp.anchors) {
        *an = Anchor::with_handles(an.p.lerp(c, a), an.h_in.lerp(c, -a), an.h_out.lerp(c, -a));
    }
    res
}

/// `sp` with anchors added at `places` ([`insert_at`]). A subpath within a factor 1024 of the
/// largest number is cut on a copy 1024 times smaller, as sums of its coordinates would pass it.
fn cut_at(sp: &SubPath, places: &[(usize, f64)]) -> SubPath {
    const ROOM: f64 = 1.0 / 1024.0;
    let far = sp.anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]).fold(0.0, |far: f64, q| far.max(q.x.abs()).max(q.y.abs()));
    if far <= f64::MAX * ROOM || !far.is_finite() {
        return insert_at(sp, places).0;
    }
    let scaled = |sp: &SubPath, scale: f64| SubPath::new(sp.anchors.iter().map(|a| a.transform(Affine::scale(scale))).collect(), sp.closed);
    scaled(&insert_at(&scaled(sp, ROOM), places).0, 1.0 / ROOM)
}

/// Most points Roughen resamples one segment into.
const MAX_ROUGHEN_POINTS: usize = 2000;

/// The length of each segment of `path`, and how far apart [`roughen`] with params `p` spaces its
/// points on them to make at most `max` anchors.
fn roughen_pieces(path: &PathData, p: &Value, max: usize) -> (Vec<f64>, f64) {
    let detail = num(p, "detail", 10.0).clamp(0.0, 100.0);
    let spacing = if detail > 0.0 { 72.0 / detail } else { f64::INFINITY };
    // A segment of k points adds k - 1 anchors to the path.
    let lens: Vec<f64> =
        path.subpaths.iter().flat_map(|sp| (0..sp.segment_count()).map(|i| segment_length(&PathSeg::Cubic(sp.segment(i)), 0.1))).collect();
    let spacing = fit_piece(&lens, spacing, MAX_ROUGHEN_POINTS, max.saturating_sub(path.anchor_count()));
    (lens, spacing)
}

/// Roughen: resample at `detail` points per inch and jitter each point by up to `size`. Where
/// that would make more than `max` anchors, the points are spaced further apart until it doesn't
/// (stacked Roughens multiply their points, #3578). At size 0 no point moves: each segment is
/// split into its pieces, evenly along its length, and the outline stays as it is.
pub fn roughen(path: &PathData, b: Rect, p: &Value, max: usize) -> PathData {
    let size = num(p, "size", 5.0).clamp(0.0, 1e4);
    let amp = if flag(p, "relative", true) { size / 100.0 * mean_size(b) } else { size };
    let (lens, spacing) = roughen_pieces(path, p, max);
    let mut lens = lens.iter();
    if amp == 0.0 {
        // Each segment's pieces, cut at equal lengths as `pathtools::add_points` cuts them.
        let mut subs = Vec::with_capacity(path.subpaths.len());
        for sp in &path.subpaths {
            let mut places = vec![];
            for (i, &coarse) in (0..sp.segment_count()).zip(&mut lens) {
                let k = pieces(coarse, spacing, MAX_ROUGHEN_POINTS);
                if k <= 1 {
                    continue;
                }
                let c = PathSeg::Cubic(sp.segment(i));
                let len = segment_length(&c, ROUGHEN_ARCLEN_ACCURACY);
                if len > 1e-9 {
                    // The share comes first: `len * j` can pass the largest number.
                    places.extend((1..k).map(|j| (i, segment_param(&c, len, len * (j as f64 / k as f64), ROUGHEN_ARCLEN_ACCURACY))));
                }
            }
            subs.push(cut_at(sp, &places));
        }
        return PathData::new(subs);
    }
    let smooth = smooth_points(p);
    let seed = seed(p);
    let mut subs = vec![];
    for (si, sp) in path.subpaths.iter().enumerate() {
        let mut pts = vec![];
        for (i, &len) in (0..sp.segment_count()).zip(&mut lens) {
            let c = PathSeg::Cubic(sp.segment(i));
            let k = pieces(len, spacing, MAX_ROUGHEN_POINTS);
            for j in 0..k {
                pts.push(segment_point(&c, j as f64 / k as f64));
            }
        }
        if !sp.closed
            && let Some(l) = sp.anchors.last()
        {
            pts.push(l.p);
        }
        if pts.is_empty() {
            pts.extend(sp.anchors.iter().map(|a| a.p));
        }
        for (k, q) in pts.iter_mut().enumerate() {
            q.x += amp * noise(seed, si as u64, k as u64, 1);
            q.y += amp * noise(seed, si as u64, k as u64, 2);
        }
        subs.push(if smooth { catmull_rom(&pts, sp.closed, 1.0) } else { SubPath::polyline(&pts, sp.closed) });
    }
    PathData::new(subs)
}

const ROUGHEN_ARCLEN_ACCURACY: f64 = 1e-4;

/// The move and the number of copies of a Transform effect with params `p` that only moves what
/// it applies to, as [`transform_map`] reads them; `None` when it also scales, rotates or reflects,
/// or moves by a random share, or moves pattern paints along (Transform Patterns), or scales
/// strokes while leaving the geometry (Scale Strokes & Effects with Transform Objects off).
pub fn transform_move(p: &Value) -> Option<(Vec2, usize)> {
    let (m, copies) = transform_map(Rect::ZERO, p, 0);
    let [a, b, c, d, x, y] = m.as_coeffs();
    // Transform Patterns moves the patterns along; with Transform Objects off, Scale Strokes &
    // Effects still scales the strokes by the map the geometry doesn't take.
    let o = TransformOptions::of(p);
    let plain = !is_random(p) && !o.patterns && (o.objects || !o.strokes);
    (plain && [a, b, c, d] == [1.0, 0.0, 0.0, 1.0]).then_some((Vec2::new(x, y), copies))
}

/// The displacement and copy count of a visible Transform that only translates its artwork.
pub fn transform_translation(effect: &vectorcraft_doc::Effect) -> Option<(Vec2, usize)> {
    (effect.visible && effect.id == "distort.transform")
        .then(|| crate::merged_params(&effect.id, &effect.params))
        .and_then(|params| transform_move(&params))
}

/// Whether a visible Transform effect in `effects` moves the patterns of the paints it is on along
/// (Transform Patterns).
pub fn moves_patterns(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id == "distort.transform" && TransformOptions::of(&e.params).patterns)
}

/// Returns the offsets of successive translation-only Transform effects, with the original first.
/// Tracks bounds, anchors, and nonempty subpaths to check copy limits without building outlines.
/// Returns `None` for an unsupported transform or a copy that exceeds the anchor, placement work, or reach limit.
pub(crate) fn transform_offsets(ps: &[Value], path: &PathData) -> Option<Vec<Vec2>> {
    let mut offsets = vec![Vec2::ZERO];
    let mut anchors = path.anchor_count();
    let mut subpaths = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count();
    let mut bounds = path.bounds();
    for p in ps {
        let (v, copies) = transform_move(p)?;
        if copies == 0 {
            offsets.iter_mut().for_each(|o| *o += v);
            bounds = bounds.map(|b| b + v);
            continue;
        }
        if anchors > 0 {
            let mut moved = bounds;
            for k in 1..=copies {
                if anchors.saturating_mul(k + 1) > MAX_COPY_ANCHORS
                    || !vectorcraft_doc::live::fits_copied_path(subpaths.saturating_mul(k + 1))
                    || !vectorcraft_doc::live::reserve_copy_work(subpaths)
                {
                    return None;
                }
                moved = moved.map(|b| b + v);
                if !moved.is_some_and(within_reach) {
                    return None;
                }
            }
            bounds = bounds.zip(moved).map(|(b, moved)| b.union(moved));
            anchors = anchors.saturating_mul(copies + 1);
            subpaths = subpaths.saturating_mul(copies + 1);
        }
        let from = offsets.clone();
        offsets.extend((1..=copies).flat_map(|k| from.iter().map(move |o| *o + v * k as f64)));
    }
    Some(offsets)
}

/// The Transform effect's copies stop before one reaches further than this (pt) from the origin.
pub(crate) const MAX_REACH: f64 = 1.0e9;
/// Most anchors a Transform effect's copies make of a path, the original included: 1000 copies of
/// a 2000-anchor path. Stacked Transform effects multiply their copies (three of 1000 copies make
/// a thousand million of one square), so the limit is on the result, not on each effect's count.
pub(crate) const MAX_COPY_ANCHORS: usize = 2_000_000;
/// Most nodes a Transform effect's copies of objects make of an art, the originals, the art of
/// opacity masks and the groups that hold the copies included: about 1000 copies of 2000 images.
/// Stacked Transform effects multiply their copies (three of 1000 copies make a thousand million of
/// one image), so the limit is on the result, not on each effect's count.
pub(crate) const MAX_COPY_OBJECTS: usize = 2_000_000;

/// [`MAX_COPY_OBJECTS`], or less when a test runs with a lower limit on generated objects
/// ([`vectorcraft_doc::live::max_generated`]).
pub(crate) fn max_copy_objects() -> usize {
    MAX_COPY_OBJECTS.min(vectorcraft_doc::live::max_generated())
}

#[cfg(test)]
thread_local! {
    /// The copies Transform effects have made on this thread.
    pub(crate) static COPIES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The opacity masks moved with images and symbol instances, their copies included, on this thread.
    pub(crate) static MASKS_MOVED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Does `r` stay within [`MAX_REACH`] of the origin? A Transform effect's copies stop before one
/// doesn't.
pub(crate) fn within_reach(r: Rect) -> bool {
    [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.abs() <= MAX_REACH)
}

/// Transform effect: scale, rotate and reflect about reference point `reference` of the bounds
/// (the 9-point grid, 4 = centre), then move; `copies` more times, each from the last. With
/// `random`, each scale goes a random share of the way from 100 % to its value and each move and
/// the angle a share of theirs, drawn from `seed` (the object's), so an object keeps its result
/// on every redraw while each object varies its own way. With Transform Objects off the path stays
/// as it is; Transform Patterns and Scale Strokes & Effects reach the appearance through the
/// object's art ([`crate::has_transform_art`]).
pub fn transform(path: &PathData, b: Rect, p: &Value, seed: u64) -> PathData {
    transform_within(path, b, p, seed, MAX_COPY_ANCHORS)
}

/// Remove the subpaths of `path` that have no anchors. They draw nothing, and a limit on anchors does
/// not count them, so a Transform effect that makes copies leaves them out of the path and of each
/// copy. Roughen and Tweak number the subpaths, so they give a copy the shape they give the original.
pub(crate) fn drop_empty_subpaths(path: &mut PathData) {
    path.subpaths.retain(|sp| !sp.anchors.is_empty());
}

/// [`transform`] whose copies make at most `max` anchors of the path, the original included, and
/// stop once the placement limit refuses one ([`vectorcraft_doc::live::reserve_copy_work`],
/// [`vectorcraft_doc::live::fits_copied_path`]) or there
/// is no room for one ([`vectorcraft_doc::live::with_copy_room`]). With copies, the result has no
/// subpath without anchors ([`drop_empty_subpaths`]).
pub(crate) fn transform_within(path: &PathData, b: Rect, p: &Value, seed: u64, max: usize) -> PathData {
    let (m, copies) = transform_map(b, p, seed);
    if copies == 0 {
        return path.transformed(m);
    }
    // Each copy adds the path once more, and a Transform after this one copies the lot again:
    // copies stop where the result would pass [`MAX_COPY_ANCHORS`] (#1705).
    let each = path.anchor_count();
    let mut anchors = each;
    let mut out = path.clone();
    drop_empty_subpaths(&mut out);
    let mut cur = out.clone();
    let mut taken = vectorcraft_doc::live::EffectCopies::default();
    for _ in 0..copies {
        anchors = anchors.saturating_add(each);
        if anchors > max || vectorcraft_doc::live::copies_left_out() {
            break;
        }
        let more = cur.subpaths.len();
        if !vectorcraft_doc::live::fits_copied_path(out.subpaths.len() + more) || !vectorcraft_doc::live::reserve_copy_work(more) {
            break;
        }
        #[cfg(test)]
        COPIES_MADE.with(|n| n.set(n.get() + 1));
        cur = cur.transformed(m);
        if !cur.bounds().is_some_and(within_reach) || !taken.take(each) {
            break;
        }
        out.subpaths.extend(cur.subpaths.iter().cloned());
    }
    out
}

/// The Transform effect's options beyond its geometry (#885).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransformOptions {
    /// Transform Objects (default on): the geometry transforms and is copied. Off, it stays where
    /// it is and only the two options below apply, once.
    pub objects: bool,
    /// Transform Patterns (default off): pattern fills and strokes transform along.
    pub patterns: bool,
    /// Scale Strokes & Effects (default off): stroke weights and dashes, and the distances of the
    /// effects on the fills and strokes, scale by the map's mean scale (`√|det|`).
    pub strokes: bool,
    /// Stack each copy above the previous one (`"stackOrder": "above"`, default `"below"`):
    /// off keeps the original on top with copies below (#6316); on puts the original at the bottom
    /// with each copy on top of the one before.
    pub copies_above: bool,
}

impl TransformOptions {
    /// The options of a Transform effect with params `p`. Missing keys take their defaults, so
    /// effects saved before the options existed draw as they did.
    pub fn of(p: &Value) -> Self {
        Self {
            objects: flag(p, "objects", true),
            patterns: flag(p, "patterns", false),
            strokes: flag(p, "strokes", false),
            copies_above: matches!(p.get("stackOrder").and_then(Value::as_str), Some("above")),
        }
    }

    /// Do they reach past the geometry (Transform Patterns or Scale Strokes & Effects)?
    pub fn reach_appearance(self) -> bool {
        self.patterns || self.strokes
    }
}

/// Does `p` (the unmerged parameters of a Transform effect) explicitly specify `stackOrder`?
pub(crate) fn has_stack_order(p: &Value) -> bool {
    matches!(p.get("stackOrder").and_then(Value::as_str), Some("below" | "above"))
}

/// The Transform effect's map and how many copies of what it is applied to it makes, for bounds
/// `b` (the reference point lies on them), params `p` and the object's `seed` for Random: the map
/// applies to the object itself when `copies` is 0, and once more to each of `copies` copies
/// otherwise (see [`transform_within`], and images, whose copies count nodes against
/// [`MAX_COPY_OBJECTS`]). With Transform Objects off the geometry stays: the identity and no
/// copies ([`transform_affine`] is the map its other options still use).
pub(crate) fn transform_map(b: Rect, p: &Value, seed: u64) -> (Affine, usize) {
    if !TransformOptions::of(p).objects {
        return (Affine::IDENTITY, 0);
    }
    (transform_affine(b, p, seed), num(p, "copies", 0.0).clamp(0.0, 1000.0) as usize)
}

/// The one transformation of the Transform effect with params `p` on an object of bounds `b`
/// (the reference point lies on them, with the room of the raster effects before the effect that `p`
/// holds, [`crate::raster::reference_box`], unless [`pin_reference`] found it; `seed` for Random),
/// whatever Transform Objects says. Each copy applies it once more to the last.
pub(crate) fn transform_affine(b: Rect, p: &Value, seed: u64) -> Affine {
    let random = flag(p, "random", false);
    // The share (0..1) of value `k` applied.
    let share = |k: u64| if random { share(seed, k) } else { 1.0 };
    let scale = |key: &str, k: u64| 1.0 + (num(p, key, 100.0).clamp(-MAX_SCALE, MAX_SCALE) / 100.0 - 1.0) * share(k);
    let reflect = |key: &str| if flag(p, key, false) { -1.0 } else { 1.0 };
    let on_box = || craft_geom::reference_point(crate::raster::reference_box(b, p, seed, Affine::IDENTITY), reference(p));
    let o = pinned_reference(p).unwrap_or_else(on_box).to_vec2();
    let m = move_values(p);
    let mut moved = Vec2::new(m.x * share(2), m.y * share(3));
    if let Some(map) = move_map(p) {
        moved = mapped_move(map, moved);
    }
    let (h, v) = if flag(p, SCALE_SHARES_SWAPPED, false) { (1, 0) } else { (0, 1) };
    // Reflect X flips the x coordinates (left to right), Reflect Y the y coordinates.
    Affine::translate(moved + o)
        * Affine::rotate(-(num(p, "rotate", 0.0) * share(4)).to_radians())
        * Affine::scale_non_uniform(scale("scaleH", h) * reflect("reflectX"), scale("scaleV", v) * reflect("reflectY"))
        * Affine::translate(-o)
}

/// The places where the visible Transform effects of `n` draw it: the map that takes `n` to each, and
/// what its strokes scale by there. A Transform with copies draws the original where it is and maps
/// each copy once more than the one before; a later Transform does so with all that those before it
/// draw, about the box round all of it, so there are as many places as the effects' copies multiply to.
/// `None` when that is more than `most`, when another geometry effect of `n` shows, or when `n` isn't a
/// path or compound path and an effect does more than move it.
pub fn transform_places(n: &vectorcraft_doc::Node, most: usize) -> Option<Vec<(Affine, f64)>> {
    let path = crate::reshape::leaf_geometry(n).map(|(path, _)| path);
    let effects = &n.appearance.effects;
    let mut places = vec![(Affine::IDENTITY, 1.0)];
    for e in effects.iter().filter(|e| e.visible && crate::is_geometry(&e.id)) {
        if e.id != "distort.transform" {
            return None;
        }
        // The box round all that the effects so far draw, moved by `back`.
        let drawn = |back: Affine| match &path {
            Some(path) => places.iter().filter_map(|(at, _)| path.transformed(back * *at).bounds()).reduce(|a, b| a.union(b)),
            // Where the reference point is makes no difference to a move.
            None => Some(Rect::ZERO),
        };
        let bounds = drawn(Affine::IDENTITY)?;
        let mut p = crate::raster::geometry_params(effects, e, None, n.id.0);
        pin_reference(&e.id, &mut p, n.id.0, drawn);
        let options = TransformOptions::of(&p);
        let (map, copies) = transform_map(bounds, &p, n.id.0);
        if places.len().saturating_mul(copies.saturating_add(1)) > most {
            return None;
        }
        let mut steps = vec![];
        if copies == 0 {
            steps.push((map, crate::geometry::stroke_scale(transform_affine(bounds, &p, n.id.0), options)));
        } else {
            let mut at = Affine::IDENTITY;
            steps.push((at, 1.0));
            for _ in 0..copies {
                at *= map;
                steps.push((at, crate::geometry::stroke_scale(at, options)));
            }
        }
        if path.is_none() && !steps.iter().all(|(map, scale)| map.with_translation(Vec2::ZERO) == Affine::IDENTITY && *scale == 1.0) {
            return None;
        }
        let mut next = Vec::with_capacity(steps.len().saturating_mul(places.len()));
        for (step, by) in steps {
            next.extend(places.iter().map(|(at, scale)| (step * *at, scale * by)));
        }
        places = next;
    }
    Some(places)
}

/// The map of the Transform effect at `at` of `effects`, worked out from the art as the effect leaves
/// it: `measure` gives the bounds of that art moved by a map. Its reference point lies on the bounds of
/// the art before the effect. `None` when the effect moves at random, when its reference point is of
/// art that a placement turned ([`REFERENCE_MAP`]), when it flattens the art, and without art.
pub fn transform_from_result(effects: &[Effect], at: usize, measure: impl FnOnce(Affine) -> Option<Rect>) -> Option<Affine> {
    let e = effects.get(at).filter(|e| e.id == "distort.transform")?;
    let p = crate::raster::geometry_params(effects, e, None, 0);
    if is_random(&p) || p.get(REFERENCE_MAP).is_some() {
        return None;
    }
    let turn = transform_affine(Rect::ZERO, &p, 0).with_translation(Vec2::ZERO);
    if vectorcraft_doc::node::flattens(turn) {
        return None;
    }
    // The art before the effect, moved: the reference point of these bounds is where `turn` takes from
    // the effect's own reference point with the effect's move added.
    let bounds = measure(turn.inverse())?;
    let map = transform_affine(bounds, &p, 0);
    if pinned_reference(&p).is_some() {
        return Some(map).filter(Affine::is_finite);
    }
    let point = craft_geom::reference_point(crate::raster::reference_box(bounds, &p, 0, Affine::IDENTITY), reference(&p));
    let moved = map * point - point;
    let own = turn * point - moved;
    Some(transform_affine(bounds + (own - point), &p, 0)).filter(Affine::is_finite)
}

/// How much the visible Transform effects in a list can grow an object, each by its largest copy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformGrowth {
    /// How many times wider its strokes get: the mean scale with Scale Strokes & Effects on.
    pub strokes: f64,
    /// How many times longer its paths get in the direction that grows most.
    pub paths: f64,
    /// Whether its paths can change direction.
    pub turned: bool,
}

/// The [`TransformGrowth`] of `effects`. `seed` is the object's for Random, or `None` when the effects
/// apply to several objects, each with its own: any share of each value then counts. Neither number
/// passes [`MAX_REACH`], and an effect shrinks what those before it grew in full.
pub fn transform_growth(effects: &[vectorcraft_doc::Effect], seed: Option<u64>) -> TransformGrowth {
    let transforms = effects.iter().filter(|e| e.visible && e.id == "distort.transform");
    let grown = transforms.fold(TransformGrowth { strokes: 1.0, paths: 1.0, turned: false }, |acc, e| {
        let p = crate::merged_params(&e.id, &e.params);
        let options = TransformOptions::of(&p);
        let (strokes, paths, turned) = if seed.is_none() && flag(&p, "random", false) {
            let axis = |key: &str| (num(&p, key, 100.0).clamp(-MAX_SCALE, MAX_SCALE) / 100.0).abs().max(1.0);
            let (h, v) = (axis("scaleH"), axis("scaleV"));
            ((h * v).sqrt(), h.max(v), true)
        } else {
            let m = transform_affine(Rect::ZERO, &p, seed.unwrap_or_default());
            let [a, b, c, d, _, _] = m.as_coeffs();
            let turned = b.abs().max(c.abs()) > 1e-9 || (a.abs() - d.abs()).abs() > 1e-9;
            // The largest stretch of any direction, which a turn leaves at 1 however often it repeats.
            let (squares, det) = (a * a + b * b + c * c + d * d, m.determinant());
            let paths = ((squares + (squares * squares - 4.0 * det * det).max(0.0).sqrt()) / 2.0).sqrt();
            (det.abs().sqrt(), paths, turned)
        };
        // Each copy applies the map once more to the last, and the object stays. The copies stop before
        // one grows more than `most` times.
        let copies = if options.objects { num(&p, "copies", 0.0).clamp(0.0, 1000.0) as i32 } else { 0 };
        let grown = |by: f64, most: f64| if copies > 0 { by.max(1.0).powi(copies).min(most) } else { by };
        // With Transform Objects off, a map that flattens leaves the strokes as they are.
        let scaled = options.strokes && (options.objects || strokes > 0.0);
        // Finite, so that a scale of 0 after it gives 0.
        let after = |before: f64, by: f64| (before * by).min(f64::MAX);
        TransformGrowth {
            strokes: after(acc.strokes, if scaled { grown(strokes, crate::reshape::MAX_STROKE_SCALE) } else { 1.0 }),
            paths: after(acc.paths, if options.objects { grown(paths, MAX_REACH) } else { 1.0 }),
            turned: acc.turned || (options.objects && turned),
        }
    });
    TransformGrowth { strokes: grown.strokes.min(MAX_REACH), paths: grown.paths.min(MAX_REACH), ..grown }
}

/// The parameter of a Transform effect in placed art that holds the linear map `[a, b, c, d]` its
/// move goes through once Random has taken its shares ([`crate::placed`]).
pub(crate) const MOVE_MAP: &str = "moveMap";

/// The parameter of a Transform effect whose values are the ones that Random took
/// ([`settle_random`]). Placements treat it as one with Random on ([`is_random`]), so that the art
/// looks as it did, until the effect is edited ([`edit_settled`]).
pub(crate) const RANDOM_SETTLED: &str = "randomSettled";

/// Prepares the stored params `cur` of effect `id` for the values `new`: a Transform effect that
/// gets another value has values of its own, no longer the ones Random took, so
/// [`RANDOM_SETTLED`] goes, also from `new`. It stays with the values that the effect has already,
/// the defaults that `cur` leaves out included.
pub fn edit_settled(id: &str, cur: &mut Map<String, Value>, new: &mut Map<String, Value>) {
    if id != "distort.transform" {
        return;
    }
    let was = crate::merged_params(id, &Value::Object(cur.clone()));
    if new.iter().any(|(key, v)| key != RANDOM_SETTLED && !was.get(key).is_some_and(|was| same_value(was, v))) {
        cur.remove(RANDOM_SETTLED);
        new.remove(RANDOM_SETTLED);
    }
}

/// Whether effect values `a` and `b` are the same, their numbers compared as an effect reads them:
/// 1 is 1.0, in the four numbers of a placement's map too.
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b)),
        _ => a == b || a.as_f64().is_some_and(|a| b.as_f64() == Some(a)),
    }
}

/// Whether the Transform effect with params `p` moves at random, or did when its values were
/// settled ([`RANDOM_SETTLED`]).
pub(crate) fn is_random(p: &Value) -> bool {
    flag(p, "random", false) || flag(p, RANDOM_SETTLED, false)
}

/// Gives the Transform effect with params `p`, and those it stores
/// ([`vectorcraft_doc::random_transform::RASTER_BEFORE`]), the values that Random takes for `seed`,
/// with Random off and [`RANDOM_SETTLED`] on: [`transform_affine`] of it is the same, whatever the
/// seed. Without Random an effect stays.
pub(crate) fn settle_random(p: &mut Value, seed: u64) {
    let stored = p.get_mut(vectorcraft_doc::random_transform::RASTER_BEFORE).and_then(Value::as_array_mut);
    for e in stored.into_iter().flatten().filter(|e| e.get("id").and_then(Value::as_str) == Some("distort.transform")) {
        if let Some(p) = e.get_mut("params") {
            settle_random(p, seed);
        }
    }
    if !flag(p, "random", false) {
        return;
    }
    let m = move_values(p);
    let (h, v) = if flag(p, SCALE_SHARES_SWAPPED, false) { (1, 0) } else { (0, 1) };
    let scale = |key: &str, k: u64| 100.0 + (num(p, key, 100.0).clamp(-MAX_SCALE, MAX_SCALE) - 100.0) * share(seed, k);
    let settled = [
        ("scaleH", scale("scaleH", h)),
        ("scaleV", scale("scaleV", v)),
        ("moveH", m.x * share(seed, 2)),
        ("moveV", m.y * share(seed, 3)),
        ("rotate", num(p, "rotate", 0.0) * share(seed, 4)),
    ];
    for (key, value) in settled {
        if p.get(key).is_some() {
            p[key] = value.into();
        }
    }
    p["random"] = false.into();
    p[RANDOM_SETTLED] = true.into();
}

/// The move of the Transform effect with params `p`, within the largest it takes, before its
/// [`MOVE_MAP`].
pub(crate) fn move_values(p: &Value) -> Vec2 {
    Vec2::new(num(p, "moveH", 0.0).clamp(-MAX_MOVE, MAX_MOVE), num(p, "moveV", 0.0).clamp(-MAX_MOVE, MAX_MOVE))
}

/// The [`MOVE_MAP`] of params `p`, its coefficients small enough that what it gives of a move
/// within [`MAX_MOVE`] is finite. `None` when there is none or it is not four numbers.
pub(crate) fn move_map(p: &Value) -> Option<Affine> {
    let [a, b, c, d] = numbers(p.get(MOVE_MAP)?)?;
    Some(Affine::new([a, b, c, d, 0.0, 0.0]))
}

/// The `N` numbers of `v`, each at most 1e290 from 0. `None` when it is not `N` numbers.
fn numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    const LARGEST: f64 = 1.0e290;
    let v: &[Value; N] = v.as_array()?.as_slice().try_into().ok()?;
    let mut out = [0.0; N];
    for (out, v) in out.iter_mut().zip(v) {
        *out = v.as_f64()?.clamp(-LARGEST, LARGEST);
    }
    Some(out)
}

/// The parameter of a Transform effect in placed art that holds the linear map `[a, b, c, d]` of a
/// placement that does not keep the corners of the art's bounds: a turn by other than a quarter, or
/// a skew. The effect's `reference` is then one of the nine points on the bounds of the art as its
/// file has it ([`pin_reference`]).
pub(crate) const REFERENCE_MAP: &str = "referenceMap";
/// The parameter in which [`pin_reference`] keeps the point `[x, y]` it finds. It is only in the
/// params an effect runs with.
const REFERENCE_POINT: &str = "referencePoint";

/// Which of the nine reference points the Transform effect with params `p` is about.
pub(crate) fn reference(p: &Value) -> usize {
    num(p, "reference", 4.0).clamp(0.0, 8.0) as usize
}

/// The [`REFERENCE_MAP`] of params `p`, at its own scale: a raster effect whose distance is at the
/// end of its range adds to the bounds what it adds in the file. One with extreme coefficients is
/// scaled so that the largest is 1, to have a finite inverse. `None` when there is none, or it has no
/// inverse: its determinant is no more than the rounding of the two products it is the difference of.
/// A turn after a long stretch has a small determinant too, but its products do not cancel.
pub(crate) fn reference_map(p: &Value) -> Option<Affine> {
    const ROUNDING: f64 = 1.0e-12;
    let m: [f64; 4] = numbers(p.get(REFERENCE_MAP)?)?;
    let largest = m.iter().fold(0.0, |most: f64, v| most.max(v.abs()));
    let [a, b, c, d] = m.map(|v| v / largest);
    let map = Affine::new([a, b, c, d, 0.0, 0.0]);
    let invertible = map.determinant().abs() > ROUNDING * ((a * d).abs() + (b * c).abs());
    let own = Affine::new([m[0], m[1], m[2], m[3], 0.0, 0.0]);
    let sized = if (1e-100..1e100).contains(&largest) && own.inverse().is_finite() { own } else { map };
    (map.is_finite() && invertible && map.inverse().is_finite()).then_some(sized)
}

/// Finds the reference point of effect `id` with merged params `p` when it is a Transform effect in
/// art that a placement turned or skewed ([`REFERENCE_MAP`]). `measure` gives the reference box of
/// the geometry the effect takes, moved by the map it is given, which turns the geometry back to
/// how its file has it. What the raster effects before the effect add to that box
/// ([`crate::raster::reference_box`], on the object `seed` names) is turned back too. The point goes
/// in `p` in place of the map, and [`transform_affine`] uses it.
pub(crate) fn pin_reference(id: &str, p: &mut Value, seed: u64, measure: impl FnOnce(Affine) -> Option<Rect>) {
    if id != "distort.transform" {
        return;
    }
    let Some(map) = reference_map(p) else { return };
    let back = map.inverse();
    let Some(b) = measure(back) else { return };
    let at = map * craft_geom::reference_point(crate::raster::reference_box(b, p, seed, back), reference(p));
    if at.is_finite()
        && let Some(p) = p.as_object_mut()
    {
        p.remove(REFERENCE_MAP);
        p.insert(REFERENCE_POINT.into(), serde_json::json!([at.x, at.y]));
    }
}

/// Keeps in Transform effect `e` of the object `seed` names the reference point it has on the geometry
/// that `measure` gives the bounds of, moved by the map it is given ([`pin_reference`]): the effect then
/// turns about that point after other effects reshape or move the geometry first. `None`, with `e` as
/// it was, when the geometry is empty or the point is not a number.
pub(crate) fn fix_reference(e: &mut Effect, seed: u64, measure: impl Fn(Affine) -> Option<Rect>) -> Option<()> {
    let mut p = crate::merged_params(&e.id, &e.params);
    pin_reference(&e.id, &mut p, seed, &measure);
    let on_box = || {
        let b = crate::raster::reference_box(measure(Affine::IDENTITY)?, &p, seed, Affine::IDENTITY);
        Some(craft_geom::reference_point(b, reference(&p)))
    };
    let at = pinned_reference(&p).or_else(on_box).filter(|at| at.is_finite())?;
    if !e.params.is_object() {
        e.params = Value::Object(Map::new());
    }
    let params = e.params.as_object_mut()?;
    params.remove(REFERENCE_MAP);
    params.insert(REFERENCE_POINT.into(), serde_json::json!([at.x, at.y]));
    Some(())
}

/// Leaves out of Transform effect `e` the reference point ([`fix_reference`]) and the raster effects
/// ([`crate::raster::pin_transforms`]) stored on it, so that it measures its reference point on the
/// object it is on.
pub(crate) fn forget_measured(e: &mut Effect) {
    if let Some(p) = e.params.as_object_mut() {
        p.remove(REFERENCE_POINT);
        p.remove(vectorcraft_doc::random_transform::RASTER_BEFORE);
    }
}

/// Adds `by` to the move of the Transform effect with params `p`, whose Random is off. `None`, with `p`
/// as it was, when the sum is longer than [`MAX_MOVE`] along an axis.
pub(crate) fn add_move(p: &mut Value, by: Vec2) -> Option<()> {
    /// The rounding of the two reference points that `by` comes from.
    const ROUNDING: f64 = 1e-9;
    if by.x.abs().max(by.y.abs()) <= ROUNDING {
        return Some(());
    }
    let own = move_values(p);
    let to = move_map(p).map_or(own, |map| mapped_move(map, own)) + by;
    if !to.is_finite() || to.x.abs().max(to.y.abs()) > MAX_MOVE {
        return None;
    }
    if !p.is_object() {
        *p = Value::Object(Map::new());
    }
    let p = p.as_object_mut()?;
    p.remove(MOVE_MAP);
    p.insert("moveH".into(), serde_json::json!(to.x));
    p.insert("moveV".into(), serde_json::json!(to.y));
    Some(())
}

/// The furthest (pt) from the origin that a stored reference point is used at, along each axis. Art within
/// [`MAX_REACH`] and the room of its raster effects have their reference points well inside it.
const MAX_REFERENCE: f64 = 1000.0 * MAX_REACH;

/// The point [`pin_reference`] found for params `p`, at most [`MAX_REFERENCE`] along each axis.
fn pinned_reference(p: &Value) -> Option<Point> {
    let [x, y] = numbers(p.get(REFERENCE_POINT)?)?.map(|v| v.clamp(-MAX_REFERENCE, MAX_REFERENCE));
    Some(Point::new(x, y))
}

/// The most Transform effects that [`pinned_transforms`] scales with, and the most it moves with.
const MOST_STEPS: i32 = 8;

/// Transform effects that together move an object by `map`, whatever its bounds, with Scale Strokes &
/// Effects as `strokes` says: one that scales and then turns it about the origin, after one that turns
/// it when `map` skews it, and more of them when `map` scales or moves it by more than one Transform
/// effect does. Returns `None` when `map` flattens the object, needs more than [`MOST_STEPS`] of either,
/// or either residual scale changes by more than `1e-3` relative error when read by [`transform_affine`].
pub(crate) fn pinned_transforms(map: Affine, strokes: bool) -> Option<Vec<Effect>> {
    let [a, b, c, d, x, y] = map.as_coeffs();
    if !map.is_finite() || !map.inverse().is_finite() || map.determinant().abs() <= 1e-12 {
        return None;
    }
    // Two sides at right angles stay so when the map scales along the axes and then turns.
    let square = (a * c + b * d).abs() <= 1e-12 * a.hypot(b) * c.hypot(d);
    let (first, scales, turn) = if square {
        let h = a.hypot(b);
        (0.0, (h, map.determinant() / h), b.atan2(a))
    } else {
        // `map` as a turn, scales along the axes and another turn.
        let (e, f, g, h) = ((a + d) / 2.0, (a - d) / 2.0, (b + c) / 2.0, (b - c) / 2.0);
        let (even, uneven) = (e.hypot(h), f.hypot(g));
        let (from, to) = (g.atan2(f), h.atan2(e));
        let scale = even + uneven;
        ((to - from) / 2.0, (scale, map.determinant() / scale), (to + from) / 2.0)
    };
    // What one Transform effect does not scale or move goes in steps before and after it.
    let (step, most) = (MAX_SCALE / 100.0, scales.0.abs().max(scales.1.abs()));
    let ups = (0..=MOST_STEPS).find(|n| most <= step.powi(*n))?.max(1) - 1;
    let moves = (1..=MOST_STEPS).find(|n| x.abs().max(y.abs()) <= MAX_MOVE * f64::from(*n))?;
    let rest = (scales.0 / step.powi(ups), scales.1 / step.powi(ups));
    if [rest.0, rest.1].into_iter().any(|s| ((1.0 + (s - 1.0)) - s).abs() > 1e-3 * s.abs()) {
        return None;
    }
    let to = (x / f64::from(moves), y / f64::from(moves));
    let transform = |turn: f64, scales: (f64, f64), to: (f64, f64)| {
        let mut params = serde_json::json!({
            "rotate": -turn.to_degrees(),
            "scaleH": scales.0 * 100.0,
            "scaleV": scales.1 * 100.0,
            "moveH": to.0,
            "moveV": to.1,
            "strokes": strokes,
        });
        params[REFERENCE_POINT] = serde_json::json!([0.0, 0.0]);
        Effect { id: "distort.transform".into(), params, visible: true }
    };
    let mut list: Vec<Effect> = (0..ups).map(|_| transform(0.0, (step, step), (0.0, 0.0))).collect();
    if first != 0.0 {
        list.push(transform(first, (1.0, 1.0), (0.0, 0.0)));
    }
    list.push(transform(turn, rest, to));
    list.extend((1..moves).map(|_| transform(0.0, (1.0, 1.0), to)));
    Some(list)
}

/// Prepares the stored params `cur` of effect `id` for the values `new`: another reference point for
/// a Transform effect is one of the nine on the object's own bounds, so the map that a placement
/// gave the effect ([`REFERENCE_MAP`]) goes, unless `new` gives another map. Two numbers that draw
/// about the same point ([`reference`]) are one point here too, and maps of equal numbers are one
/// map, however the numbers are written (`1` and `1.0`).
pub fn pick_reference(id: &str, cur: &mut Map<String, Value>, new: &mut Map<String, Value>) {
    let at = |p: &Map<String, Value>| reference(&serde_json::json!({ "reference": p.get("reference") }));
    let map = |p: &Map<String, Value>| p.get(REFERENCE_MAP).and_then(numbers::<4>);
    if id == "distort.transform" && new.contains_key("reference") && at(new) != at(cur) {
        if map(new) == map(cur) {
            new.remove(REFERENCE_MAP);
        }
        cur.remove(REFERENCE_MAP);
    }
}

/// Leaves out of `look`, copied from one object for others, the maps that a placement gave the
/// object's Transform effects ([`REFERENCE_MAP`]): the others were not placed with it.
pub fn forget_reference_maps(look: &mut Appearance) {
    let items = look.items.iter_mut().flat_map(|i| i.effects_mut().iter_mut());
    for e in look.effects.iter_mut().chain(items).filter(|e| e.id == "distort.transform") {
        if let Some(p) = e.params.as_object_mut() {
            p.remove(REFERENCE_MAP);
        }
    }
}

/// Whether a placement gave a Transform effect of `look` a map ([`REFERENCE_MAP`]).
pub fn has_reference_maps(look: &Appearance) -> bool {
    let items = look.items.iter().flat_map(|i| i.effects());
    look.effects.iter().chain(items).any(|e| e.id == "distort.transform" && e.params.get(REFERENCE_MAP).is_some())
}

/// Whether the Transform effects of `a` and `b`, in order, have the same reference point with maps of
/// a placement ([`REFERENCE_MAP`]) that place it alike on any art, or none.
pub fn same_reference_maps(a: &Appearance, b: &Appearance) -> bool {
    fn transforms(look: &Appearance) -> impl Iterator<Item = &Value> {
        let items = look.items.iter().flat_map(|i| i.effects());
        look.effects.iter().chain(items).filter(|e| e.id == "distort.transform").map(|e| &e.params)
    }
    // The bounds are taken along the axes that the map gives, so a stretch along these changes nothing,
    // and neither does a flip of one that the point is in the middle of. Swapped axes give the same
    // center, and the same corner when the point is as far along each as it was along the other.
    let side = |at: usize| if at == 0 { -1.0 } else { 1.0 };
    let alike = |u: Vec2, v: Vec2, middle: bool| u.cross(v).abs() <= 1e-9 * u.hypot() * v.hypot() && (middle || u.dot(v) > 0.0);
    let same = |a: &Value, b: &Value| {
        let at = reference(a);
        if at != reference(b) {
            return false;
        }
        let axes = |p| reference_map(p).map(|m| m.as_coeffs()).map(|[a, b, c, d, _, _]| (Vec2::new(a, b), Vec2::new(c, d)));
        let (column, row) = (at % 3, at / 3);
        let (x, y, x_middle, y_middle) = (side(column), side(row), column == 1, row == 1);
        match (axes(a), axes(b)) {
            (Some((ax, ay)), Some((bx, by))) => {
                let swapped = x_middle == y_middle && alike(ax * x, by * y, x_middle) && alike(ay * y, bx * x, x_middle);
                alike(ax, bx, x_middle) && alike(ay, by, y_middle) || swapped
            }
            (a, b) => a.is_none() && b.is_none(),
        }
    };
    let (mut a, mut b) = (transforms(a), transforms(b));
    loop {
        match (a.next(), b.next()) {
            (Some(a), Some(b)) if same(a, b) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// Gives the Transform effects of `look`, which an object takes in place of `was`, the maps that a
/// placement gave the object's own ([`REFERENCE_MAP`]), those of the fills and strokes apart. An
/// effect that `was` has with the same params keeps its own map, wherever it is in `look` now; when
/// `was` has several, one that is shown or hidden alike comes before the others. Of the changed
/// ones, the first takes the map of the first that is gone, and so on, or, when the number of
/// effects changes, each the map of the first about its reference point that has one. A changed
/// effect about another reference point than that one's is left without a map, as in
/// [`pick_reference`].
pub fn keep_reference_maps(was: &Appearance, look: &mut Appearance) {
    fn keep<'a>(was: impl Iterator<Item = &'a Effect>, now: impl Iterator<Item = &'a mut Effect>) {
        let is_transform = |e: &Effect| e.id == "distort.transform";
        // The params a Transform effect draws with, without its map, and the map. Equal numbers are
        // written alike, and defaults are written out.
        let parts = |e: &Effect| {
            fn alike(v: &mut Value) {
                match v {
                    Value::Number(n) => *v = serde_json::json!(n.as_f64()),
                    Value::Array(all) => all.iter_mut().for_each(alike),
                    _ => {}
                }
            }
            let mut p = crate::merged_params(&e.id, &e.params);
            p["reference"] = serde_json::json!(reference(&p));
            let map = p.as_object_mut().and_then(|p| {
                let map = p.remove(REFERENCE_MAP);
                p.values_mut().for_each(alike);
                map
            });
            ((p, e.visible), map)
        };
        let was: Vec<_> = was.filter(|e| is_transform(e)).map(parts).collect();
        let now: Vec<_> = now.filter(|e| is_transform(e)).map(|e| (parts(e).0, e)).collect();
        let same_count = was.len() == now.len();
        // The index in `was` of each effect that did not change, in its place or in another, then of
        // each that was only shown or hidden.
        let mut free = vec![true; was.len()];
        let mut same: Vec<Option<usize>> = (0..now.len()).map(|i| was.get(i).filter(|w| w.0 == now[i].0).map(|_| i)).collect();
        for i in same.iter().flatten() {
            free[*i] = false;
        }
        for shown_alike in [true, false] {
            for (same, ((params, visible), _)) in same.iter_mut().zip(&now).filter(|(same, _)| same.is_none()) {
                let is = |w: &(Value, bool)| w.0 == *params && (!shown_alike || w.1 == *visible);
                *same = (0..was.len()).find(|i| free[*i] && is(&was[*i].0));
                if let Some(i) = *same {
                    free[i] = false;
                }
            }
        }
        let mut changed = was.iter().zip(free).filter(|(_, free)| *free).map(|(w, _)| w);
        for (((params, _), e), same) in now.into_iter().zip(same) {
            let there = |w: &&((Value, bool), Option<Value>)| reference(&w.0.0) == reference(&params);
            let of = match same {
                Some(i) => was.get(i),
                None if same_count => changed.next().filter(there),
                None => was.iter().filter(|w| w.1.is_some()).find(there),
            };
            if let (Some((_, Some(map))), Some(p)) = (of, e.params.as_object_mut()) {
                p.insert(REFERENCE_MAP.into(), map.clone());
            }
        }
    }
    keep(was.effects.iter(), look.effects.iter_mut());
    keep(was.items.iter().flat_map(|i| i.effects()), look.items.iter_mut().flat_map(|i| i.effects_mut()));
}

/// Can a Transform effect read `v` as the map of a placement (`moveMap`, `referenceMap`): four
/// finite numbers?
pub fn valid_placement_map(v: &Value) -> bool {
    v.as_array().is_some_and(|m| m.len() == 4 && m.iter().all(|c| c.as_f64().is_some_and(f64::is_finite)))
}

/// Move `v` through the [`MOVE_MAP`] `map`, at most [`MAX_REACH`] along each axis.
pub(crate) fn mapped_move(map: Affine, v: Vec2) -> Vec2 {
    let to = map * v.to_point();
    Vec2::new(to.x.clamp(-MAX_REACH, MAX_REACH), to.y.clamp(-MAX_REACH, MAX_REACH))
}

/// Tweak: random displacement of anchors and/or control points.
pub fn tweak(path: &PathData, b: Rect, p: &Value) -> PathData {
    let rel = flag(p, "relative", true);
    let h = num(p, "h", 10.0);
    let v = num(p, "v", 10.0);
    let (ah, av) = if rel { (h / 100.0 * b.width().abs(), v / 100.0 * b.height().abs()) } else { (h, v) };
    let (anchors, ins, outs) = (flag(p, "anchors", true), flag(p, "in", true), flag(p, "out", true));
    let seed = seed(p);
    let mut out = path.clone();
    for (si, sp) in out.subpaths.iter_mut().enumerate() {
        for (ai, an) in sp.anchors.iter_mut().enumerate() {
            let key = ((si as u64) << 32) | ai as u64;
            let d = |c: u64| Vec2::new(ah * noise(seed, key, c, 1), av * noise(seed, key, c, 2));
            let (mut pp, mut hi, mut ho) = (an.p, an.h_in, an.h_out);
            if anchors {
                let dp = d(0);
                pp += dp;
                hi += dp;
                ho += dp;
            }
            if ins {
                hi += d(1);
            }
            if outs {
                ho += d(2);
            }
            *an = Anchor::with_handles(pp, hi, ho);
        }
    }
    out
}

/// The angle, in radians, that [`twist`] turns the center by for `angle` degrees.
fn twist_angle(angle: f64) -> f64 {
    angle.clamp(-3600.0, 3600.0).to_radians()
}

/// About how long the pieces are that [`twist`] splits a path into for box `b` and an angle of `ang`
/// radians.
fn twist_piece(b: Rect, ang: f64) -> f64 {
    let r = diag(b) / 2.0;
    (r / 8.0).min(r / (1.0 + ang.abs() * 2.0))
}

/// Twist: rotation that is strongest at the centre and fades to zero at the bounding circle,
/// clockwise on the page for a positive `angle`, making at most `max` anchors. Its handles follow
/// the rotation's directional derivative, including each side of the outer circle.
pub fn twist(path: &PathData, b: Rect, angle: f64, max: usize) -> PathData {
    let ang = twist_angle(angle);
    if ang == 0.0 {
        return path.clone();
    }
    let c = b.center();
    let r = diag(b) / 2.0;
    let half = Vec2::new(b.width() * 0.5, b.height() * 0.5);
    let boundary = move |p: Point, length: f64| {
        if length == r {
            return true;
        }
        if !r.is_finite() || (length - r).abs() > 8.0 * f64::EPSILON * r {
            return false;
        }
        // A bounds-relative distance identifies boundary points affected by center rounding.
        (Vec2::new(p.x - b.x0, p.y - b.y0) - half).hypot() == r
    };
    let f = move |q: Point| {
        let d = q - c;
        let length = d.hypot();
        let t = (1.0 - length / r).max(0.0);
        // y runs down, so a positive turn is clockwise on the page.
        let a = ang * t;
        if a == 0.0 {
            return q;
        }
        let (s, co) = a.sin_cos();
        c + Vec2::new(d.x * co - d.y * s, d.x * s + d.y * co)
    };
    map_handles_within(path, twist_piece(b, ang), max, f, |p, h| {
        let v = h - p;
        if !v.hypot().is_finite() {
            return f(p);
        }
        let d = p - c;
        let length = d.hypot();
        let radial = if length > 0.0 { (d / length).dot(v) } else { 0.0 };
        // The clamped rotation has different inward and outward derivatives at the circle.
        let inside = if boundary(p, length) { radial < 0.0 } else { length < r };
        let gradient = if inside { -ang / r * radial } else { 0.0 };
        let tangent = if gradient == 0.0 { v } else { v + Vec2::new(-d.y, d.x) * gradient };
        let a = ang * (1.0 - length / r).max(0.0);
        let (s, co) = a.sin_cos();
        f(p) + Vec2::new(tangent.x * co - tangent.y * s, tangent.x * s + tangent.y * co)
    })
}

const ZIGZAG_ARCLEN_ACCURACY: f64 = 1e-4;

/// Does `c` run straight from its start to its end: do its handles, if any, lie on the line between
/// them, within what a file's rounding to two decimals leaves?
fn is_straight(c: &CubicBez) -> bool {
    let d = c.p3 - c.p0;
    let len = d.hypot();
    let off = 0.02 * len.min(1.0);
    let on = |q: Point| {
        let v = q - c.p0;
        v.cross(d).abs() <= off * len && (-off * len..=(len + off) * len).contains(&v.dot(d))
    };
    len > 0.0 && on(c.p1) && on(c.p2)
}

/// A Zig Zag ridge: where it sits, the path's unit direction there, and how long its handles
/// toward the ridges before and after it are (zero at an open path's ends).
struct Ridge {
    p: Point,
    dir: Vec2,
    h_in: f64,
    h_out: f64,
}

/// The segments of `path`, the points [`zig_zag`] adds at the ends of its open subpaths, and the
/// ridges it gives each segment with params `p`: as many as make at most `max` anchors.
fn zig_zag_points(path: &PathData, p: &Value, max: usize) -> (usize, usize, usize) {
    // Each segment makes `ridges + 1` points, and an open path's end one more (all its anchors
    // when it has no segment). With no ridges, that is at most the path's own anchors.
    let segs = path.subpaths.iter().map(SubPath::segment_count).fold(0, usize::saturating_add);
    let ends: usize = path.subpaths.iter().filter(|sp| !sp.closed).map(|sp| if sp.segment_count() > 0 { 1 } else { sp.anchors.len() }).sum();
    let fit = (max.saturating_sub(ends) / segs.max(1)).saturating_sub(1);
    (segs, ends, (num(p, "ridges", 4.0).clamp(0.0, 100.0) as usize).min(fit))
}

/// Zig Zag: `ridges` extra points per segment, evenly spaced along its length and alternately
/// displaced along the normal. The ridge on a corner between straight segments stands square to the
/// line between the points one step before and after it, so it leans toward the segment with the
/// shorter steps. A curved segment counts with its direction at the corner instead, so the ridge on
/// a smooth point stands square to the path, however uneven the curves beside it are. Corner points
/// join the ridges with straight lines. Smooth points make a wave: every peak and valley is a smooth
/// point whose handles run along the path, whatever the size of the ridges (#2343). On a straight
/// segment they reach halfway to the next ridge; on a curve they are as long as those of the piece
/// of it between the two ridges, and at least a sixth of the step, so ridges of no size leave a
/// curve as it is except next to a short handle. Where `ridges` would make more than `max` anchors,
/// each segment gets as many as fit (stacked Zig Zags multiply their points, #3578).
pub fn zig_zag(path: &PathData, b: Rect, p: &Value, max: usize) -> PathData {
    let size = num(p, "size", 10.0).clamp(-1e4, 1e4);
    let amp = if flag(p, "relative", false) { size / 100.0 * mean_size(b) } else { size };
    let (_, _, ridges) = zig_zag_points(path, p, max);
    let smooth = smooth_points(p);
    let mut subs = vec![];
    for sp in &path.subpaths {
        let segs = sp.segment_count();
        let length = |i: usize| segment_length(&PathSeg::Cubic(sp.segment(i)), ZIGZAG_ARCLEN_ACCURACY);
        let gap = |i: usize| length(i) / (ridges + 1) as f64;
        let mut pts: Vec<Ridge> = vec![];
        let mut k = 0usize;
        // The length of the next ridge's handle toward the one before it.
        let mut h_in = 0.0;
        for i in 0..segs {
            let c = sp.segment(i);
            // Ridges are spaced by length, not by `t`: a line's retracted handles bunch `t` up
            // near the anchors, and so does any uneven curve.
            let len = length(i);
            let step = len / (ridges + 1) as f64;
            let line = is_straight(&c);
            // The length of the handle at `t` of the piece of `c` that spans `dt` from there, either
            // way. Next to a short or retracted handle of the curve it is a sixth of the step, so
            // that ridge is round as well. Where the curve is so long that its derivative passes the
            // largest number, it is a third of the step.
            let handle = |t: f64, dt: f64| {
                let along = c.deriv().eval(t).to_vec2().hypot() * dt / 3.0;
                if line {
                    step / 2.0
                } else if along.is_finite() {
                    along.max(step / 6.0)
                } else {
                    step / 3.0
                }
            };
            let mut t = 0.0;
            for j in 0..=ridges {
                let s = (j + 1) as f64 / (ridges + 1) as f64;
                let next = if j < ridges && len > 1e-9 { segment_param(&PathSeg::Cubic(c), len, s * len, ZIGZAG_ARCLEN_ACCURACY).max(t) } else { s };
                let nrm = if j == 0 {
                    // Average the normals of the segments meeting at the anchor, each weighted by
                    // its step.
                    let prev = if i > 0 {
                        Some(i - 1)
                    } else if sp.closed {
                        Some(segs - 1)
                    } else {
                        None
                    };
                    let n1 = normal_at(&c, 0.0);
                    match prev {
                        Some(pi) => {
                            let before = gap(pi);
                            let s = n1 * step + normal_at(&sp.segment(pi), 1.0) * before;
                            if s.hypot() > 1e-9 * (step + before) { s / s.hypot() } else { n1 }
                        }
                        None => n1,
                    }
                } else {
                    normal_at(&c, t)
                };
                let sign = if k.is_multiple_of(2) { 1.0 } else { -1.0 };
                let h_out = handle(t, next - t);
                let p = segment_point(&PathSeg::Cubic(c), t) + nrm * (amp * sign);
                pts.push(Ridge { p, dir: Vec2::new(-nrm.y, nrm.x), h_in, h_out });
                h_in = handle(next, next - t);
                t = next;
                k += 1;
            }
        }
        if sp.closed {
            // The last piece ends at the first ridge.
            if let Some(first) = pts.first_mut() {
                first.h_in = h_in;
            }
        } else if segs > 0 {
            let c = sp.segment(segs - 1);
            let sign = if k.is_multiple_of(2) { 1.0 } else { -1.0 };
            let nrm = normal_at(&c, 1.0);
            pts.push(Ridge { p: c.p3 + nrm * (amp * sign), dir: Vec2::new(-nrm.y, nrm.x), h_in, h_out: 0.0 });
        } else {
            pts.extend(sp.anchors.iter().map(|a| Ridge { p: a.p, dir: Vec2::ZERO, h_in: 0.0, h_out: 0.0 }));
        }
        subs.push(if smooth {
            let anchors = pts.iter().map(|r| Anchor::with_handles(r.p, r.p - r.dir * r.h_in, r.p + r.dir * r.h_out)).collect();
            SubPath::new(anchors, sp.closed)
        } else {
            SubPath::polyline(&pts.iter().map(|r| r.p).collect::<Vec<_>>(), sp.closed)
        });
    }
    PathData::new(subs)
}
