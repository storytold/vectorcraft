use std::borrow::Cow;

use super::{Affine, Arc, BezPath, FillRule, Ink, Node, Pixmap, Shape, images, ink, paint};
use craft_geom::{Line, PathEl, Point, Rect, Vec2};
use vectorcraft_doc::{AppearanceItem, NodeKind};

/// `key`'s pixels in the shared image store; `touch` marks them used.
pub(crate) fn lookup(key: &images::ImageKey, touch: bool) -> Option<Arc<Pixmap>> {
    let mut s = images::store();
    if touch { s.get(key) } else { s.peek(key) }
}

/// The key of `blob`'s decoded pixels in the shared store, the display table a CMYK image's inks
/// show through for working-profile images, and the pixels' size once decoded. Embedded
/// conversions live in the key and sample their table only when needed.
pub(crate) fn blob_key(blob: &vectorcraft_doc::ImageBlob) -> (images::ImageKey, Option<Arc<ink::InkLut>>, Option<(u16, u16)>) {
    blob_key_with(blob, false)
}

/// [`blob_key`] of the image of an image object; with `embedded`
/// ([`vectorcraft_doc::NodeExtras::embedded_profile`]) a CMYK image's inks show through the CMYK
/// profile it embeds ([`ink::source_profile`]) when it has a usable one.
pub(crate) fn blob_key_with(blob: &vectorcraft_doc::ImageBlob, embedded: bool) -> (images::ImageKey, Option<Arc<ink::InkLut>>, Option<(u16, u16)>) {
    let id = images::blob_id(blob);
    let source = (id.cmyk && embedded).then(|| ink::source_profile(blob, &id.content)).flatten();
    let lut = (id.cmyk && source.is_none()).then(ink::display_lut);
    let key = images::ImageKey {
        content: id.content,
        adjust: None,
        grey: false,
        tint: None,
        ink: Ink::Display,
        luts: (source.as_ref().map_or_else(|| lut.as_ref().map_or(0, |l| l.1), |s| s.generation()), 0),
        source,
        plates: 0,
        mip: 0,
        tile: None,
        stack: 0,
        own_grid: false,
        raw_inks: false,
    };
    (key, lut.map(|l| l.0), id.size)
}

/// Whether the inks of a `w`×`h` CMYK image and the pixels shown from them may be held at once: a
/// pixmap holds its sides, and both buffers fit together. [`paint::Undecoded::Unreadable`] when
/// the image is over those limits, [`paint::Undecoded::NoRoom`] when only the images paints hold
/// now leave no room for it.
pub(crate) fn inks_fit(w: u32, h: u32) -> Result<(), paint::Undecoded> {
    if w.max(h) > u32::from(u16::MAX) {
        return Err(paint::Undecoded::Unreadable);
    }
    paint::within_allowance(w, h, 2)
}

/// Whether the inks of `blob` can be read beside the images paints hold. Reading those of a deeper
/// TIFF, or of one with alpha, can hold more than the `buffers` of four bytes a pixel already counted
/// (the two [`inks_fit`] counts, or the inks alone when they are read again); the others always pass.
/// Inks past the limit for one image never fit.
pub(crate) fn deep_inks_fit(blob: &vectorcraft_doc::ImageBlob, buffers: u64) -> bool {
    if blob.inks_past_limit() {
        return false;
    }
    let counted = |(w, h): (u32, u32)| (u64::from(w) * u64::from(h)).saturating_mul(4 * buffers);
    let held = blob.inks_memory().filter(|held| blob.header_size().is_some_and(|size| *held > counted(size)));
    held.is_none_or(paint::fits_beside_pinned)
}

/// The decoded pixels of `blob` (a CMYK image's inks shown through the working CMYK profile, again
/// when the colour settings change), from the shared store, and their key there. An image whose
/// pixels can't be decoded is noted in the store and not decoded again; each request for it counts
/// a failure in [`decode_failures`]. An image there is no room for now is counted too, and nothing
/// is kept for it.
pub(crate) fn blob_pixmap(blob: &vectorcraft_doc::ImageBlob, touch: bool) -> Option<(images::ImageKey, Arc<Pixmap>)> {
    blob_pixmap_with(blob, false, touch, 0)
}

/// [`blob_pixmap`] of the image of an image object, its inks shown as [`blob_key_with`] says.
pub(crate) fn blob_pixmap_with(
    blob: &vectorcraft_doc::ImageBlob,
    embedded: bool,
    touch: bool,
    threads: u16,
) -> Option<(images::ImageKey, Arc<Pixmap>)> {
    let (key, lut, size) = blob_key_with(blob, embedded);
    let pm = match lookup(&key, touch) {
        Some(pm) => pm,
        None => {
            if images::store().is_undecodable(&key.content) {
                paint::add_decode_failures(1);
                return None;
            }
            // Decoded outside the lock: other renderers carry on meanwhile. The inks and the pixels
            // shown from them are admitted together, as other images are, before either is made:
            // past the allowance of one image, or with a side too long for a pixmap, the image is
            // read as other images are. See `paint::reduced_size` for which images are reduced.
            let lut = key.source.as_ref().map(|s| s.table()).or(lut);
            // Those whose inks can be read in parts show them at that size.
            let parts = lut.as_ref().and_then(|lut| paint::decode_inks(&blob.bytes, Some(lut)));
            // Without room or memory for the inks it isn't drawn: its RGB would show other colors,
            // and would be kept under this key once there is room.
            let sized = lut.and_then(|lut| Some((lut, blob.header_size()?)));
            let shown = match sized.map(|(lut, (w, h))| (lut, inks_fit(w, h))) {
                _ if parts.is_some() => None,
                None | Some((_, Err(paint::Undecoded::Unreadable))) => None,
                Some((lut, Ok(()))) if deep_inks_fit(blob, 2) => {
                    ink::cmyk_pixmap(blob, &lut, threads).inspect_err(|_| paint::refuse_inks(&key.content)).ok()?
                }
                Some(_) => {
                    paint::refuse_inks_for_room(&key);
                    return None;
                }
            };
            let note = if parts.is_some() { paint::note_undecoded_inks } else { paint::note_undecoded };
            let pm = match shown {
                Some(pm) => pm,
                None => match parts.unwrap_or_else(|| paint::decode_pixmap_or_why(&blob.bytes)) {
                    Ok(pm) => pm,
                    Err(why) => {
                        note(&key, why);
                        return None;
                    }
                },
            };
            images::store().insert(key.clone(), Arc::new(pm))
        }
    };
    let decoded = (pm.width(), pm.height());
    if size != Some(decoded) {
        images::remember_size(blob, decoded);
    }
    Some((key, pm))
}

/// How many times to halve image pixels of `w`×`h` drawn through `m` (unit square → device
/// pixels): [`images::mip_level`].
pub(crate) fn mip_level(m: Affine, w: impl Into<u32>, h: impl Into<u32>) -> u8 {
    let (w, h) = (w.into(), h.into());
    images::mip_level(m * Affine::scale_non_uniform(1.0 / f64::from(w.max(1)), 1.0 / f64::from(h.max(1))), w, h)
}

/// Image pixels `pm` (stored as `key`) to draw through `m` (unit square → device pixels), shrunk
/// by halves while still at least as fine as the device pixels ([`images::mip_level`]), and their
/// key; the pixels drawn are marked used in the store.
pub(crate) fn image_mip(key: images::ImageKey, pm: Arc<Pixmap>, m: Affine) -> (images::ImageKey, Arc<Pixmap>) {
    let level = mip_level(m, pm.width(), pm.height());
    let mut s = images::store();
    if level == 0 {
        let _ = s.get(&key); // Marks the full pixels used (they were only looked at).
        return (key, pm);
    }
    let at = |l: u8| images::ImageKey { mip: l, ..key.clone() };
    if let Some(p) = s.get(&at(level)) {
        return (at(level), p);
    }
    // From the finest level kept below it.
    let (mut l, mut cur) = (1..level).rev().find_map(|l| s.peek(&at(l)).map(|p| (l, p))).unwrap_or((0, pm));
    drop(s);
    while l < level {
        l += 1;
        let half = Arc::new(images::half(&cur));
        cur = images::store().insert(at(l), half);
    }
    (at(level), cur)
}

/// Can image node `n` (`im`) clipped by `region` be painted straight into the region: visible,
/// with no transparency, effects or paint of its own, and the region inside the image's frame
/// (within one of its own pixels), as for a piece of a mesh-warped image, whose triangle ends close to
/// the frame? A clip of any size is for [`image_clip_area`]. Without a `region`, whether the image
/// can be painted into one that something else keeps from showing past the frame.
pub(crate) fn plain_image(n: &Node, im: &vectorcraft_doc::ImageObject, region: Option<&BezPath>) -> bool {
    if !(n.visible && n.has_default_transparency() && n.appearance.items.is_empty() && n.appearance.effects.is_empty()) {
        return false;
    }
    region.is_none_or(|r| inside_frame(im, r, Vec2::new(1.0, 1.0)))
}

/// The area that image node `n` (`im`), clipped by `region` and drawn with `view`, can be painted
/// straight into, when it is a [`plain_image`]: the region itself where the frame holds it, or the
/// region cut to the frame ([`cut_to_frame`]). A region with curves that can't be cut may end up to
/// half a pixel of the output past the frame. The paint repeats the image's edge
/// pixels past the frame, and an image pixel can cover any length of the page. `None` where a clip
/// layer draws it.
///
/// `around` is a clip that the paint is clipped by besides. Where it ends at the frame too, at most
/// half a point or half a pixel of the output past it, the region isn't cut: two edges in one place would
/// smooth the image's edge twice. Less than a point from the two ends of the region's side, `around`
/// may go on. The box of what the region has farther out than that must lie outside `around` everywhere,
/// its separate parts included. The pieces of a mesh-warped image in a file have such a
/// clip around them, the outline of the whole image ([`crate::joined_warp_pieces`]), where a piece's
/// neighbors show beside it.
pub(crate) fn image_clip_area<'a>(
    n: &Node,
    im: &vectorcraft_doc::ImageObject,
    region: &'a (BezPath, FillRule),
    around: Option<&(BezPath, FillRule)>,
    view: Affine,
) -> Option<Cow<'a, (BezPath, FillRule)>> {
    if !plain_image(n, im, Some(&region.0)) {
        return None;
    }
    if inside_frame(im, &region.0, Vec2::new(1e-6, 1e-6)) {
        return Some(Cow::Borrowed(region));
    }
    // Half a pixel of the output, and at most one of the image.
    let half = across_sides(view * im.xf, 0.5);
    let slack = Vec2::new(half.x.min(1.0), half.y.min(1.0));
    // The pieces of a mesh-warped image, and so their outline, reach past the image by as much as they overlap.
    let overlap = across_sides(im.xf, vectorcraft_doc::image_quad::Density::PAGE.overlap);
    let shows = |ring: &[Point], crossings: &[Point], side: Vec2| {
        let (Some(around), Some(&edge)) = (around, crossings.first()) else { return true };
        let beside = Vec2::new(side.x * slack.x.max(overlap.x), side.y * slack.y.max(overlap.y));
        crossings.windows(2).any(|c| fills_between(around, Line::new(im.xf * (c[0] + beside), im.xf * (c[1] + beside))))
            || farther_out(ring, edge, side, beside.hypot()).is_some_and(|area| fills_in(around, im.xf, area))
    };
    if let Some(area) = cut_to_frame(im, &region.0, &shows) {
        return Some(Cow::Owned((area, region.1)));
    }
    inside_frame(im, &region.0, slack).then_some(Cow::Borrowed(region))
}

/// Does `area` fill any part of `line` but [`LINE_ENDS`] at each end, a quarter of it at most? An area
/// that crosses the line more than [`MAX_CROSSINGS`] times counts as one that does.
fn fills_between((path, rule): &(BezPath, FillRule), line: Line) -> bool {
    /// In points: what the neighbors of a mesh-warped image's piece can take of the side that the piece
    /// has in common with the image, as they overlap it.
    const LINE_ENDS: f64 = 1.5 * vectorcraft_doc::image_quad::Density::PAGE.overlap;
    /// Each part between two crossings is looked up in the whole path.
    const MAX_CROSSINGS: usize = 32;
    let length = line.p0.distance(line.p1);
    let end = if length > 0.0 { (LINE_ENDS / length).min(0.25) } else { 0.25 };
    let crossings = path.segments().flat_map(|s| s.intersect_line(line)).map(|hit| hit.line_t);
    let mut at: Vec<f64> = crossings.filter(|t| *t > end && *t < 1.0 - end).take(MAX_CROSSINGS + 1).collect();
    if at.len() > MAX_CROSSINGS {
        return true;
    }
    at.extend([end, 1.0 - end]);
    at.sort_by(f64::total_cmp);
    at.windows(2).any(|part| {
        // Crossings in one place, as at a corner, have nothing between them.
        part[1] - part[0] > 1e-9 && fills(path, *rule, line.p0.lerp(line.p1, 0.5 * (part[0] + part[1])))
    })
}

/// Does `path` fill point `p`?
fn fills(path: &BezPath, rule: FillRule, p: Point) -> bool {
    let winding = path.winding(p);
    match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

/// The box of what the closed polygon `ring` has more than `distance` out of an image, on the side of its
/// frame through `edge` with the direction `side` out of the image. All of it is in the image's pixels.
/// `None` for a ring that ends there, give or take the rounding of a file's coordinates.
fn farther_out(ring: &[Point], edge: Point, side: Vec2, distance: f64) -> Option<Rect> {
    /// How much farther than `distance` a ring that ends there can reach, as a part of it.
    const ROUNDING: f64 = 0.1;
    let out = |p: Point| (p - edge).dot(side) - distance;
    if !ring.iter().any(|p| out(*p) > ROUNDING * distance) {
        return None;
    }
    let (past, _) = part_within(ring, out);
    let first = *past.first()?;
    Some(past.iter().fold(Rect::from_points(first, first), |area, p| area.union_pt(*p)))
}

/// Does `area`, a box that `xf` places, hold anything that the clip fills? An edge of the clip whose own box
/// reaches into the area counts as such.
fn fills_in((path, rule): &(BezPath, FillRule), xf: Affine, area: Rect) -> bool {
    let to_area = xf.inverse();
    let reaches_in = path.segments().any(|s| {
        let b = (to_area * s).bounding_box();
        b.x0 < area.x1 && b.x1 > area.x0 && b.y0 < area.y1 && b.y1 > area.y0
    });
    // Without an edge in it, the area is filled everywhere or nowhere.
    reaches_in || fills(path, *rule, xf * area.center())
}

/// Whether anything shows past a side of an image's frame: of a closed polygon that crosses the side, given
/// the points where it does, in order, and the direction out of the image. All of it is in the image's
/// pixels.
type ShowsPast<'a> = &'a dyn Fn(&[Point], &[Point], Vec2) -> bool;

/// `region` without what lies outside image `im`'s frame, for a region with straight sides only.
/// Both fill rules fill the result as they fill the region inside the frame. `None` for a region with
/// curves, and for one that lies outside the frame. A part of the region keeps what it has past a side
/// of the frame when nothing `shows` there.
fn cut_to_frame(im: &vectorcraft_doc::ImageObject, region: &BezPath, shows: ShowsPast) -> Option<BezPath> {
    let mut rings: Vec<Vec<Point>> = vec![];
    let mut closed = false;
    for el in (im.xf.inverse() * region).elements() {
        match *el {
            PathEl::MoveTo(p) => rings.push(vec![p]),
            // A line after a closed ring starts a new one at the first point of that ring.
            PathEl::LineTo(p) if closed => {
                let start = *rings.last()?.first()?;
                rings.push(vec![start, p]);
            }
            PathEl::LineTo(p) => rings.last_mut()?.push(p),
            PathEl::ClosePath => {}
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => return None,
        }
        closed = matches!(el, PathEl::ClosePath);
    }
    let (w, h) = (f64::from(im.width), f64::from(im.height));
    let mut area = BezPath::new();
    for mut ring in rings {
        ring = cut_ring(ring, |p| p.x, Vec2::new(-1.0, 0.0), shows);
        ring = cut_ring(ring, |p| w - p.x, Vec2::new(1.0, 0.0), shows);
        ring = cut_ring(ring, |p| p.y, Vec2::new(0.0, -1.0), shows);
        ring = cut_ring(ring, |p| h - p.y, Vec2::new(0.0, 1.0), shows);
        for (i, p) in ring.iter().enumerate() {
            if i == 0 { area.move_to(*p) } else { area.line_to(*p) }
        }
        if !ring.is_empty() {
            area.close_path();
        }
    }
    (!area.elements().is_empty()).then(|| im.xf * area)
}

/// The closed polygon `ring` without its part where `depth`, a distance from a line, is negative: the
/// part on `side` of the line. The whole `ring` when it crosses the line and nothing `shows` past it.
fn cut_ring(ring: Vec<Point>, depth: impl Fn(Point) -> f64, side: Vec2, shows: ShowsPast) -> Vec<Point> {
    let (kept, crossings) = part_within(&ring, depth);
    if crossings.is_empty() || shows(&ring, &crossings, side) { kept } else { ring }
}

/// The part of the closed polygon `ring` where `depth`, a distance from a line, isn't negative, and the
/// points where the ring crosses the line.
fn part_within(ring: &[Point], depth: impl Fn(Point) -> f64) -> (Vec<Point>, Vec<Point>) {
    let mut kept = Vec::with_capacity(ring.len() + 2);
    let mut crossings = vec![];
    let Some(mut from) = ring.last().copied() else { return (kept, crossings) };
    for &to in ring {
        let (a, b) = (depth(from), depth(to));
        if (a < 0.0) != (b < 0.0) {
            let crossing = from.lerp(to, a / (a - b));
            crossings.push(crossing);
            kept.push(crossing);
        }
        if b >= 0.0 {
            kept.push(to);
        }
        from = to;
    }
    (kept, crossings)
}

/// A `distance` measured square to the sides of an image that `m` places, in the image's own pixels:
/// across its left and right sides (`x`), and across its top and bottom (`y`).
fn across_sides(m: Affine, distance: f64) -> Vec2 {
    let [a, b, c, d, _, _] = m.as_coeffs();
    let det = (a * d - b * c).abs();
    Vec2::new(distance * c.hypot(d) / det, distance * a.hypot(b) / det)
}

/// Is `region` inside image `im`'s frame (within `slack` pixels of the image on each axis)?
fn inside_frame(im: &vectorcraft_doc::ImageObject, region: &BezPath, slack: Vec2) -> bool {
    let det = im.xf.determinant();
    if !(det.abs() > 1e-12 && det.is_finite()) {
        return false;
    }
    // The bounds in the image's own pixels: those on the page hold more than a sheared image's region.
    let b = (im.xf.inverse() * region).bounding_box();
    b.x0 >= -slack.x && b.y0 >= -slack.y && b.x1 <= im.width as f64 + slack.x && b.y1 <= im.height as f64 + slack.y
}

/// Can image node `n` (`im`), whose opacity mask is one plain white path with Clip on (see
/// [`white_shape_mask`]) shaped like `region`, be painted straight into the region: the mask shows
/// the image fully inside the shape and hides it outside, as a clipping path does. The region must
/// lie inside the image's frame, since outside the frame the mask shows nothing. Without a `region`
/// the same as [`plain_image`].
pub(crate) fn shape_masked_image(n: &Node, im: &vectorcraft_doc::ImageObject, region: Option<&BezPath>) -> bool {
    n.visible
        && n.opacity >= 1.0
        && n.blend == vectorcraft_color::BlendMode::Normal
        && !n.isolate
        && n.knockout == vectorcraft_doc::Knockout::Neutral
        && !n.knockout_shape
        && n.appearance.items.is_empty()
        && n.appearance.effects.is_empty()
        && region.is_none_or(|r| inside_frame(im, r, Vec2::new(1e-6, 1e-6)))
}

/// Is opacity mask `m` one path filled with opaque white and nothing else, with Clip on and
/// Invert off (each piece of an envelope's distorted image with Preserve Shape Using
/// Transparency)? The white can be in any color model, with or without a swatch: what counts is that
/// it shows as white in 8 bits per channel ([`crate::effects::shows_white`]), the depth that
/// [`mask_value`] reads.
pub(crate) fn white_shape_mask(m: &vectorcraft_doc::OpacityMask) -> bool {
    use vectorcraft_color::{BlendMode, Paint};
    let a = &m.art;
    let shows = |p: &Paint| !matches!(p, Paint::None);
    let mut fills = 0;
    for i in &a.appearance.items {
        match i {
            AppearanceItem::Fill(f) if f.visible && shows(&f.paint) => {
                if !(crate::effects::shows_white(&f.paint) && f.opacity >= 1.0 && f.blend == BlendMode::Normal && f.effects.is_empty()) {
                    return false;
                }
                fills += 1;
            }
            AppearanceItem::Stroke(s) if s.visible && shows(&s.paint) => return false,
            _ => {}
        }
    }
    m.clip
        && !m.invert
        && !m.disabled
        && fills == 1
        && a.visible
        && a.has_default_transparency()
        && a.appearance.effects.is_empty()
        && matches!(a.kind, NodeKind::Path { guide: false, .. })
}

/// Opacity-mask coverage of one premultiplied pixel: luminance, with the area outside the mask
/// art black (clip) or white (no clip), optionally inverted.
pub(crate) fn mask_value(r: u8, g: u8, b: u8, a: u8, clip: bool, invert: bool) -> u8 {
    let [kr, kg, kb] = vectorcraft_color::blend::MASK_LUM;
    let mut l = (kr * r as f32 + kg * g as f32 + kb * b as f32) / 255.0;
    if !clip {
        l += 1.0 - a as f32 / 255.0;
    }
    if invert {
        l = 1.0 - l;
    }
    (l.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}
