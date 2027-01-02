//! What the raster effects around the art of an object go by besides its pixels: the room that the art
//! takes, and the box of what it paints. And the guides and template layers that are drawn beside the
//! picture that raster filters make of it.

use std::collections::BTreeMap;

use super::bounds::{
    cull_bounds, dotted, drawn_box, draws_in_outline, export_cull_bounds, holds_outlined_layer, holds_view_items, node_bezpath, node_holds,
    paints_by_box, tight_bounds_each,
};
use super::brush_reach::{before_raster, brush_art_bounds_each};
use super::entries::Content;
use super::predicates::{has_object_fx, is_container, keeps_undrawn};
use super::{Affine, Arc, Node, NodeKind, PixelFx, RasterFx, Rect, SymbolBoxes, effects};
use crate::node_checks::may_draw;
use crate::placed_document::{LayerMode, enter_layer};
use crate::view_items::ViewItems;
use craft_geom::union_opt;
use vectorcraft_doc::color::{BlendMode, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem};
use vectorcraft_effects::preview::clip_region_box;

/// How many device pixels the raster of a chain of effects goes past what they can paint.
pub(super) const AROUND_REACH: f64 = 2.0;

/// The last part number, reserved for view items. Art that needs another part stays whole.
const LAST_PART: usize = 31;

/// The paths made into guides and the template layers that a frame shows in art with raster filters. The
/// filters run on the art without them, as in an export, and they are drawn beside the picture. Each part is
/// a copy of the art that holds only some of its members.
pub(super) struct ShownItems {
    /// The ones below all other members. The picture covers them.
    pub(super) under: Option<Arc<Node>>,
    /// The others, from the bottom up: a part with some of them, then one with the members that lie above
    /// those and cover them, and so on.
    pub(super) over: Vec<Arc<Node>>,
}

impl ShownItems {
    /// The view items in `art` that `opts` shows, with knockout state `enclosing` around the art.
    /// `None` when there are no visible items, taking them out would change the picture, or
    /// the art needs more parts than [`LAST_PART`] allows. The filters then run on the whole art.
    pub(super) fn of(symbols: &SymbolBoxes, art: &Node, opts: &crate::RenderOptions, enclosing: bool) -> Option<Self> {
        let undrawn = ViewItems::left_out(opts);
        let shown = ViewItems { templates: !undrawn.templates, guides: !undrawn.guides };
        if !holds_view_items(symbols, art, shown) {
            return None;
        }
        let mut parts = Parts { symbols, undrawn, shown, at: 0, art: false, over_art: vec![] }.split(art, enclosing, false)?;
        let under = if parts.contains_key(&0) { None } else { parts.remove(&1) };
        let first = parts.keys().copied().find(|part| part % 2 == 1);
        let over = first.map(|first| parts.split_off(&first)).unwrap_or_default();
        // View items in the isolated overlay lose the picture as a backdrop, and cover parts in the
        // picture lose the view items under them.
        if over.len() > 1 && over.values().any(|n| n.blends_through_in(symbols)) {
            return None;
        }
        if under.is_none() && over.is_empty() {
            return None;
        }
        Some(Self { under: under.map(Arc::new), over: over.into_values().map(Arc::new).collect() })
    }
}

/// Takes art apart, from the bottom up, where it changes between view items and other members.
struct Parts<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    /// The view items that the frame leaves out.
    undrawn: ViewItems,
    /// The view items that it shows.
    shown: ViewItems,
    /// The number of the part that holds the member reached last. Those of view items are odd.
    at: usize,
    /// Whether a member that is no view item was reached.
    art: bool,
    /// The boxes of the view items reached so far that lie above such a member.
    over_art: Vec<Rect>,
}

/// Can what `n` paints itself, its members left out, show what lies under it? An image, a placed file, a pattern
/// and a brush count, since their art is not read here. So does a symbol instance that changes the look of its art,
/// since only the art of the symbol is read.
fn shows_below(n: &Node) -> bool {
    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
    let changes_art = || {
        let extras = n.extras();
        matches!(n.kind, NodeKind::SymbolInstance { .. }) && (!extras.symbol_overrides.is_empty() || extras.repeater_color.is_some())
    };
    n.shows_own_transparency()
        || n.visible
            && (matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_))
                || changes_art()
                || n.appearance.items.iter().any(|i| i.visible() && (matches!(i.paint(), Paint::Pattern { .. }) || brushed(i))))
}

impl Parts<'_, '_> {
    /// The part number for the view item `c`, the next member. See [`Self::part_of`].
    fn part_of_item(&mut self, c: &Node) -> Option<usize> {
        let part = self.part_of(true)?;
        if self.art {
            self.over_art.extend(cull_bounds(self.symbols, c));
        }
        Some(part)
    }

    /// The part number for `c`, the next member, which is no view item. See [`Self::part_of`]. `None` also when
    /// `c` can show a view item under it that lies above other members: the picture of the members alone
    /// shows those there.
    fn part_of_art(&mut self, c: &Node) -> Option<usize> {
        let part = self.part_of(false)?;
        self.art = true;
        let meets = |b: Rect| self.over_art.iter().any(|o| o.x0 <= b.x1 && b.x0 <= o.x1 && o.y0 <= b.y1 && b.y0 <= o.y1);
        let shows = || node_holds(self.symbols, "see-through art", c, shows_below) && cull_bounds(self.symbols, c).is_some_and(meets);
        if !self.over_art.is_empty() && shows() { None } else { Some(part) }
    }

    /// The part number for the next member, a view item when `item`. `None` if it needs a new part
    /// past [`LAST_PART`].
    fn part_of(&mut self, item: bool) -> Option<usize> {
        if (self.at % 2 == 1) != item {
            if self.at == LAST_PART {
                return None;
            }
            self.at += 1;
        }
        Some(self.at)
    }

    /// The copies of group or layer `n` that each hold its members of one part, by the number of the part.
    /// `None` when a view item can't be taken out of `n`.
    fn split(&mut self, n: &Node, enclosing: bool, nested: bool) -> Option<BTreeMap<usize, Node>> {
        let plain = is_container(n)
            && !has_object_fx(n)
            && !effects::has_pathfinder(n)
            && !n.is_compound_shape()
            && n.extras().shaper.is_none()
            && n.extras().trace.is_none();
        if !plain {
            return None;
        }
        let knockout = n.knocks_out(enclosing);
        let (at, clip) = (n.clipping_path_index(), n.clipping_path());
        let painted = clip.filter(|clip| clip.visible && clip.paints_as_clip());
        let (bare, paint) = match painted {
            Some(clip)
                if matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                    && clip.appearance.effects.is_empty()
                    && !clip.strokes_as_clip() =>
            {
                let mut bare = Node::clone(clip);
                bare.appearance = Appearance::default().into();
                // The fill of the clipping path paints below what it clips.
                (Some(Arc::new(bare)), Some(self.part_of_art(clip)?))
            }
            Some(_) => return None,
            None => (None, None),
        };
        let mut members: BTreeMap<usize, Vec<Arc<Node>>> = BTreeMap::new();
        if let Some(part) = paint {
            members.entry(part).or_default();
        }
        for (i, c) in n.children()?.iter().enumerate() {
            if Some(i) == at || !c.visible || c.is_ruler_guide() || self.undrawn.hold(c) {
                continue;
            }
            let item = self.shown.hold(c);
            if !item && holds_view_items(self.symbols, c, self.shown) {
                for (part, copy) in self.split(c, knockout, true)? {
                    members.entry(part).or_default().push(Arc::new(copy));
                }
            } else {
                let part = if item { self.part_of_item(c)? } else { self.part_of_art(c)? };
                members.entry(part).or_default().push(c.clone());
            }
        }
        // The outer transparency group applies opacity, blend mode, isolation and mask to the picture
        // and view items together.
        let composites_together =
            nested && (n.opacity < 1.0 || n.blend != BlendMode::Normal || n.isolate || n.extras().mask.as_deref().is_some_and(|mask| !mask.disabled));
        if members.len() > 1 && (knockout || composites_together) {
            return None;
        }
        let mut empty = n.clone();
        *empty.children_mut()? = vec![];
        let mut parts = BTreeMap::new();
        for (part, mut members) in members {
            // The mark of the clipping path, or its place as the first member, tells that it clips.
            if let Some(clip) = bare.as_ref().filter(|_| Some(part) != paint).or(clip) {
                members.insert(0, clip.clone());
            }
            let mut copy = empty.clone();
            *copy.children_mut()? = members;
            parts.insert(part, copy);
        }
        Some(parts)
    }
}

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

/// Does a filter in `chain` lay a pattern about the center of the art? No chain counts that holds an effect
/// placed by the layout box of type ([`paints_by_box`]).
pub(super) fn lays_patterns(chain: &[RasterFx]) -> bool {
    let plain =
        |fx: &PixelFx| matches!(fx, PixelFx::UnsharpMask { .. } | PixelFx::SmartBlur { .. } | PixelFx::DeInterlace { .. } | PixelFx::NtscColors);
    !paints_by_box(chain) && chain.iter().any(|fx| matches!(fx, RasterFx::Pixel(fx) if !plain(fx)))
}

/// The room that `shown`, the `art` of `a` or that art without what paints nothing in it
/// ([`without_idle`]), takes with the raster effects of `a`. The patterns of those lie about its center.
/// All of `art` counts when nothing in it paints. With `letters`, type is measured by its outlines, so the
/// patterns lie on it as on those. The room of a path that a Transform effect copies with its raster
/// effects holds that of the path alone ([`lone_path_room`]), so the patterns lie on the copies as on the
/// path.
pub(super) fn art_room(symbols: &SymbolBoxes, a: &Node, (art, shown): (&Node, &Node), letters: bool) -> Option<Rect> {
    let outlined = |n: &Node| letters.then(|| export_cull_bounds(symbols, n)).flatten();
    let measure = |n: &Node| outlined(n).or_else(|| cull_bounds(symbols, n));
    let room = measure(shown).or_else(|| measure(art))?;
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
/// their room: the screen shows those in the picture that [`ShownItems`] can't take out of it, and an export
/// draws the rest of it the same.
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
mod tests;
