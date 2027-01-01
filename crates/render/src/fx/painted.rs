//! What the raster effects around the art of an object go by besides its pixels: the room that the art
//! takes, and the box of what it paints.

use super::bounds::{cull_bounds, dotted, drawn_box, draws_in_outline, holds_outlined_layer, node_bezpath, tight_bounds_each};
use super::brush_reach::brush_art_bounds_before_raster;
use super::entries::Content;
use super::predicates::{has_object_fx, is_container, keeps_undrawn};
use super::{Affine, Arc, Node, NodeKind, PixelFx, RasterFx, Rect, SymbolBoxes, effects};
use crate::node_checks::may_draw;
use crate::placed_document::{LayerMode, enter_layer};
use craft_geom::union_opt;
use vectorcraft_effects::preview::clip_region_box;

/// How many device pixels the raster of a chain of effects goes past what they can paint.
pub(super) const AROUND_REACH: f64 = 2.0;

/// `n`, a group or layer, without the members that paint nothing in it and in the groups and layers in
/// it: those that are hidden, `left_out` of the frame, at 0% opacity or without paint ([`may_draw`]). In a
/// group with effects or paint of its own, and where a layer with its Preview off draws outlines, which
/// need no paint, only the first two go. `None` when `n` keeps all of them, as one whose own effects read
/// them does ([`keeps_undrawn`]).
pub(super) fn without_idle(symbols: &SymbolBoxes, n: &Node, left_out: &impl Fn(&Node) -> bool) -> Option<Node> {
    if !is_container(n) || n.is_compound_shape() || n.extras().trace.is_some() || keeps_undrawn(n) {
        return None;
    }
    let _mode = enter_layer(n);
    let (clip, all) = (n.clipping_path_index(), has_object_fx(n) || draws_in_outline());
    let outlined = |c: &Node| LayerMode::now().is_some_and(|m| m.options) && holds_outlined_layer(symbols, c);
    let idle = |c: &Node| if all || outlined(c) { !c.visible || left_out(c) } else { !may_draw(c, false, left_out) };
    let members = n.children()?;
    // The members kept so far, from the first one that goes or changes on.
    let mut kept: Option<Vec<Arc<Node>>> = None;
    for (i, c) in members.iter().enumerate() {
        let goes = Some(i) != clip && idle(c);
        let part = if goes || Some(i) == clip { None } else { without_idle(symbols, c, left_out) };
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
/// by the spikes and corners they draw, and brush art as it is made.
pub(super) fn painted_box(symbols: &SymbolBoxes, art: &Node) -> Option<Rect> {
    let plain = crate::brush_fx::without_brush_art(|| tight_bounds_each(&symbols.unmeasured(), |measure| box_in_clips(measure, art)));
    union_opt(plain, brush_art_bounds_before_raster(symbols, art))
}

/// The box that `measure` ([`tight_bounds_each`]) gives for `n`, with each member of the clips in it as far
/// as those show it.
fn box_in_clips(measure: &dyn Fn(&Node) -> Option<Rect>, n: &Node) -> Option<Rect> {
    let _mode = enter_layer(n);
    let plain = is_container(n)
        && !has_object_fx(n)
        && !effects::has_pathfinder(n)
        && !n.is_compound_shape()
        && n.extras().shaper.is_none()
        && n.extras().trace.is_none()
        // Outline view draws the members of a clip whole.
        && !draws_in_outline();
    if !plain {
        return measure(n);
    }
    let clip = n.clipping_path_index();
    let members = n.children()?.iter().enumerate().filter(|(i, _)| Some(*i) != clip);
    let boxes = members.filter_map(|(_, c)| box_in_clips(measure, c));
    let Some(path) = n.clipping_path() else { return boxes.reduce(|a, b| a.union(b)) };
    let shown = effects::measuring_effects(|| clip_region_box(path))
        .and_then(|region| boxes.map(|b| b.intersect(region)).filter(|b| b.area() > 0.0).reduce(|a, b| a.union(b)));
    let paint = if path.visible { path.clip_paint() } else { Default::default() };
    [paint.background, paint.fill, paint.stroke].iter().flatten().fold(shown, |acc, part| union_opt(acc, measure(part)))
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
/// art along its sides.
pub(super) fn filter_art(
    filter: &PixelFx,
    data: &mut [u8],
    (w, h): (usize, usize),
    space: &effects::PixelSpace,
    tight: Option<Rect>,
    art: effects::ArtBounds,
) {
    let tight = tight.filter(|_| !matches!(filter, PixelFx::RadialBlur { .. } | PixelFx::Svg(_)));
    let Some([x0, y0, x1, y1]) = tight.and_then(|tight| part_with_art(data, (w, h), space, tight)) else {
        return filter.apply_to(data, (w, h), space, Some(art));
    };
    let row = |y: usize| 4 * (y * w + x0)..4 * (y * w + x1);
    let mut part = Vec::with_capacity(4 * (x1 - x0) * (y1 - y0));
    for y in y0..y1 {
        part.extend_from_slice(&data[row(y)]);
    }
    let to_doc = space.to_doc * Affine::translate((x0 as f64, y0 as f64));
    filter.apply_to(&mut part, (x1 - x0, y1 - y0), &effects::PixelSpace { to_doc, ..*space }, Some(art));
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
    let shown = |p: &[u8]| p[3] > 0;
    for (y, row) in data.chunks_exact(4 * w).enumerate() {
        if let (Some(first), Some(last)) = (row.chunks_exact(4).position(shown), row.chunks_exact(4).rposition(shown)) {
            let [x0, y0, x1, y1] = part;
            part = [x0.min(first), y0.min(y), x1.max(last + 1), y1.max(y + 1)];
        }
    }
    let [x0, y0, x1, y1] = part;
    (part != whole && x0 < x1 && y0 < y1).then_some(part)
}

#[cfg(test)]
mod tests;
