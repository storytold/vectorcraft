//! What the raster effects around the art of an object go by besides its pixels: the room that the art
//! takes, and the box of what it paints.

use super::bounds::{cull_bounds, dotted, drawn_box, draws_in_outline, holds_outlined_layer, holds_view_items, node_bezpath, tight_bounds_each};
use super::brush_reach::{before_raster, brush_art_bounds_each};
use super::entries::Content;
use super::predicates::{has_object_fx, is_container, keeps_undrawn};
use super::{Affine, Arc, Node, NodeKind, PixelFx, RasterFx, Rect, SymbolBoxes, effects};
use crate::node_checks::may_draw;
use crate::placed_document::{LayerMode, enter_layer};
use crate::view_items::ViewItems;
use craft_geom::union_opt;
use vectorcraft_effects::preview::clip_region_box;

/// How many device pixels the raster of a chain of effects goes past what they can paint.
pub(super) const AROUND_REACH: f64 = 2.0;

/// `n`, a group or layer, without the members that paint nothing in it and in the groups and layers in
/// it: those that are hidden, ruler guides, and those at 0% opacity or without paint ([`may_draw`]). In a
/// group with effects or paint of its own, and where a layer with its Preview off draws outlines, which
/// need no paint, only the first two go. Paths made into guides and template layers stay, also where the
/// frame leaves them out, so that an export draws the patterns as the screen does. `None` when `n` keeps
/// all members, as one whose own effects read them does ([`keeps_undrawn`]).
pub(super) fn without_idle(symbols: &SymbolBoxes, n: &Node) -> Option<Node> {
    if !is_container(n) || n.is_compound_shape() || n.extras().trace.is_some() || keeps_undrawn(n) {
        return None;
    }
    let _mode = enter_layer(n);
    let (clip, all) = (n.clipping_path_index(), has_object_fx(n) || draws_in_outline());
    let outlined = |c: &Node| LayerMode::now().is_some_and(|m| m.options) && holds_outlined_layer(symbols, c);
    let idle = |c: &Node| if all || outlined(c) { !c.visible || c.is_ruler_guide() } else { !may_draw(c, false, &Node::is_ruler_guide) };
    let members = n.children()?;
    // The members kept so far, from the first one that goes or changes on.
    let mut kept: Option<Vec<Arc<Node>>> = None;
    for (i, c) in members.iter().enumerate() {
        let goes = Some(i) != clip && idle(c);
        let part = if goes || Some(i) == clip { None } else { without_idle(symbols, c) };
        if goes || part.is_some() {
            kept.get_or_insert_with(|| members[..i].to_vec());
        }
        if let Some(kept) = kept.as_mut().filter(|_| !goes) {
            kept.push(part.map_or_else(|| c.clone(), Arc::new));
        }
    }
    let kept = kept?;
    let mut out = n.clone();
    *out.children_mut()? = kept;
    Some(out)
}

/// Does an effect in `chain` lie in the box of all the members of a group? The Blur Center of Radial Blur
/// is a place in it, also beside members that paint nothing.
pub(super) fn centers_on_all(chain: &[RasterFx]) -> bool {
    chain.iter().any(|fx| matches!(fx, RasterFx::Pixel(PixelFx::RadialBlur { .. })))
}

/// The room that `shown`, the `art` of `a` or that art without what paints nothing in it
/// ([`without_idle`]), takes with the raster effects of `a`. The patterns of those lie about its center.
/// All of `art` counts when nothing in it paints. The room of a path that a Transform effect copies with
/// its raster effects holds that of the path alone ([`lone_path_room`]), so the patterns lie on the copies
/// as on the path.
pub(super) fn art_room(symbols: &SymbolBoxes, a: &Node, art: &Node, shown: &Node) -> Option<Rect> {
    let room = cull_bounds(symbols, shown).or_else(|| cull_bounds(symbols, art))?;
    Some(lone_path_room(a, art).map_or(room, |alone| room.union(alone)))
}

/// The room that the path in `art` takes when it is drawn with raster effects as an object of its own, for
/// `a`, a copy that a Transform effect makes of a path: a group around it ([`effects::is_piece_of`]).
/// `None` for any other object.
fn lone_path_room(a: &Node, art: &Node) -> Option<Rect> {
    let NodeKind::Group { children, clip: false } = &art.kind else { return None };
    let [piece] = children.as_slice() else { return None };
    if !is_container(a) || !effects::is_piece_of(art, piece) {
        return None;
    }
    let outset = piece.appearance.outset();
    drawn_box(&node_bezpath(piece)?, piece.appearance.painted_strokes().any(dotted)).map(|b| b.inflate(outset, outset))
}

/// The box of what `art` paints, as far as its clips show it, with type measured by its letters, strokes
/// by the spikes and corners they draw, and brush art as it is made. Guides and template layers count with
/// their room: the screen shows them in the picture, and an export draws the rest of it the same.
pub(super) fn painted_box(symbols: &SymbolBoxes, art: &Node) -> Option<Rect> {
    let plain = crate::brush_fx::without_brush_art(|| tight_bounds_each(&symbols.unmeasured(), |measure| box_in_clips(measure, art, None)));
    let brushed = brush_art_bounds_each(symbols, |measure| box_in_clips(measure, &before_raster(art), None));
    let holds_view_items = |n: &Node| holds_view_items(symbols, n, ViewItems::EXPORT);
    let room = |n: &Node| if holds_view_items(n) { cull_bounds(symbols, n) } else { None };
    let view_items = if holds_view_items(art) { box_in_clips(&room, art, None) } else { None };
    [plain, brushed, view_items].into_iter().flatten().reduce(|a, b| a.union(b))
}

/// The box that `measure` gives for `n` as far as it lies in `shown`, the box of the clips around it, and as
/// far as the clips in it show their members.
fn box_in_clips(measure: &dyn Fn(&Node) -> Option<Rect>, n: &Node, shown: Option<Rect>) -> Option<Rect> {
    let in_clips = |n: &Node| {
        let b = measure(n)?;
        shown.map_or(Some(b), |shown| Some(b.intersect(shown)).filter(|b| b.area() > 0.0))
    };
    let _mode = enter_layer(n);
    let plain = is_container(n)
        && !ViewItems::EXPORT.hold(n)
        && !has_object_fx(n)
        && !effects::has_pathfinder(n)
        && !n.is_compound_shape()
        && n.extras().shaper.is_none()
        && n.extras().trace.is_none()
        // Outline view draws the members of a clip whole.
        && !draws_in_outline();
    if !plain {
        return in_clips(n);
    }
    let (at, clip) = (n.clipping_path_index(), n.clipping_path());
    // A clip without a region shows none of its members.
    let region = clip.map(|clip| effects::measuring_effects(|| clip_region_box(clip)).unwrap_or(Rect::ZERO));
    let inside = match (shown, region) {
        (Some(shown), Some(region)) => Some(shown.intersect(region)),
        (shown, region) => shown.or(region),
    };
    let members = n.children()?.iter().enumerate().filter(|(i, c)| Some(*i) != at && c.visible);
    let boxes = members.filter_map(|(_, c)| box_in_clips(measure, c, inside)).reduce(|a, b| a.union(b));
    let paint = clip.filter(|clip| clip.visible).map(|clip| clip.clip_paint()).unwrap_or_default();
    [paint.background, paint.fill, paint.stroke].iter().flatten().fold(boxes, |acc, part| union_opt(acc, in_clips(part)))
}

/// Where the effects `chain` can paint over content that reaches `reach`: each one spreads what the ones
/// before it painted.
pub(super) fn spread_over(chain: &[&RasterFx], reach: Rect) -> Rect {
    chain.iter().fold(reach, |r, fx| {
        let o = fx.outset(r);
        r.inflate(o, o)
    })
}

/// [`spread_over`] the box `painted` of what `content` paints, which goes as far past it as the reach of a
/// later part of a split stack goes past the object.
pub(super) fn spread_over_paint(content: &Content, chain: &[&RasterFx], painted: Rect) -> Rect {
    let past = 0.5 * (content.reach.width() - content.object.width());
    spread_over(chain, painted.inflate(past, past))
}

/// Run `filter` on `data`, the `w` × `h` pixels of a raster that lies in the document as `space` says, of
/// art that covers `art`. A filter that paints only where its input does runs on the part that holds paint
/// or the rectangle `tight` ([`spread_over_paint`]) with [`AROUND_REACH`] pixels around it. Its blurs take
/// the tones past its pixels from the outermost ones, so the empty room beyond that part would change the
/// art along its sides. Only the pixels between the sides `shown` (left, top, right and bottom) are used
/// afterwards ([`PixelFx::apply_shown`]); `None` when all of them are.
pub(super) fn filter_art(
    filter: &PixelFx,
    data: &mut [u8],
    (w, h): (usize, usize),
    space: &effects::PixelSpace,
    tight: Option<Rect>,
    art: effects::ArtBounds,
    shown: Option<[usize; 4]>,
) {
    let shown = shown.unwrap_or([0, 0, w, h]);
    #[cfg(test)]
    FILTERED.set((shown, (w, h)));
    let tight = tight.filter(|_| !matches!(filter, PixelFx::RadialBlur { .. } | PixelFx::Svg(_)));
    let Some([x0, y0, x1, y1]) = tight.and_then(|tight| part_with_art(data, (w, h), space, tight)) else {
        return filter.apply_shown(data, (w, h), space, Some(art), shown);
    };
    let [left, top, right, bottom] = shown;
    let shown = [left.saturating_sub(x0), top.saturating_sub(y0), right.saturating_sub(x0), bottom.saturating_sub(y0)];
    let row = |y: usize| 4 * (y * w + x0)..4 * (y * w + x1);
    let mut part = Vec::with_capacity(4 * (x1 - x0) * (y1 - y0));
    for y in y0..y1 {
        part.extend_from_slice(&data[row(y)]);
    }
    let to_doc = space.to_doc * Affine::translate((x0 as f64, y0 as f64));
    filter.apply_shown(&mut part, (x1 - x0, y1 - y0), &effects::PixelSpace { to_doc, ..*space }, Some(art), shown);
    for (y, pixels) in (y0..y1).zip(part.chunks_exact(4 * (x1 - x0))) {
        data[row(y)].copy_from_slice(pixels);
    }
}

/// The part of `data` that [`filter_art`] runs a filter on: its left, top, right and bottom. `None` when
/// that is all of `data` or holds no pixel.
fn part_with_art(data: &[u8], (w, h): (usize, usize), space: &effects::PixelSpace, tight: Rect) -> Option<[usize; 4]> {
    let tight = space.to_doc.inverse().transform_rect_bbox(tight).inflate(AROUND_REACH, AROUND_REACH);
    if !tight.is_finite() {
        return None;
    }
    // A side on the edge of a pixel takes no pixel more for a rounding error.
    let round = |v: f64| (v * 1_048_576.0).round() / 1_048_576.0;
    let inside = |v: f64, most: usize| v.clamp(0.0, most as f64) as usize;
    let (x0, y0) = (inside(round(tight.x0).floor(), w), inside(round(tight.y0).floor(), h));
    let (x1, y1) = (inside(round(tight.x1).ceil(), w), inside(round(tight.y1).ceil(), h));
    let whole = [0, 0, w, h];
    let mut part = [x0, y0, x1, y1];
    if part == whole {
        return None;
    }
    let shown = |p: &[u8; 4]| p[3] > 0;
    for (y, row) in data.chunks_exact(4 * w).enumerate() {
        let pixels = row.as_chunks::<4>().0;
        if let (Some(first), Some(last)) = (pixels.iter().position(shown), pixels.iter().rposition(shown)) {
            let [x0, y0, x1, y1] = part;
            part = [x0.min(first), y0.min(y), x1.max(last + 1), y1.max(y + 1)];
        }
    }
    let [x0, y0, x1, y1] = part;
    (part != whole && x0 < x1 && y0 < y1).then_some(part)
}

#[cfg(test)]
thread_local! {
    /// The pixels shown of the last raster that [`filter_art`] got on this thread, and its size.
    static FILTERED: std::cell::Cell<([usize; 4], (usize, usize))> = const { std::cell::Cell::new(([0; 4], (0, 0))) };
}

#[cfg(test)]
mod tests;
