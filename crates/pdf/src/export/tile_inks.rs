//! How the tiles of an overprinting pattern fill are written.
//!
//! A tiling pattern's cell starts in the graphics state its parent content stream begins with (ISO
//! 32000-1, 8.7.3.1), not in the one that is current where the pattern paints, so the cell sets
//! overprinting itself ([`crate::forms::mark_cell`]). On the canvas a tile's own objects cover
//! each other, and the finished tiling then overprints what is below the fill. Objects that all
//! overprint would mix their inks where they overlap in the tile. A non-isolated knockout group around
//! them gives the canvas's result: each object overprints what is below the fill, and the topmost one
//! shows. Tiles that can't be a tiling pattern are drawn one by one in the content that holds the fill,
//! in a group of the same kind. The opacity of an overprinting fill is a mask, since a group at that
//! opacity is isolated and holds nothing to overprint (ISO 32000-1, 11.4.5).

use std::sync::Arc;
use vectorcraft_doc::{Knockout, PatternDef};
// Objects are compared over the tile instances that reach into one cell. Tiles with more knock out.
use vectorcraft_doc::pattern::{
    MAX_COMPARED_TILE_OBJECTS as MAX_PAINTED, MAX_SEARCHED_TILE_LEVELS as MAX_LEVELS, MAX_SEARCHED_TILE_OBJECTS as MAX_VISITED,
    TOUCHING_TILE_OBJECTS as TOUCHING, TileType, touching_tile_objects,
};

use super::covered_spots::{CoveredSpots, InkSet, SpotInks, draws_as_clip};
use super::nodes::opaque_paint;
use super::paint::{may_move_object, may_move_tiles, tile_origin, writes_tiling};
use super::{Affine, AppearanceItem, BlendMode, Color, Exporter, HashMap, Node, NodeKind, Paint, Rect, Vec2};

/// The warning for an overprinting pattern whose tiles knock out.
pub(crate) const TILES_KNOCK_OUT: &str = concat!(
    "some overprinting patterns knock out what is below them: objects in their tiles overlap, blend, are translucent, ",
    "or contain painted text paths or frames, images, rasterized gradients, live art, effects or brushes"
);

/// The most fills, strokes and objects of a brush stroke or of tiles that are compared to find a
/// gradient that covers another.
const MAX_PIECES: usize = 2048;

/// How the objects in a pattern's tiles overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TileInks {
    /// Overprinting objects show the same as on the canvas: they don't overlap, or only in one color, or
    /// under an object that overprints on its own.
    Apart,
    /// Opaque objects cover others: the tiles overprint in a knockout group.
    Covered,
    /// Neither, or not known.
    Mixed,
}

/// Where the instances of a pattern's tile are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum TilePlace {
    /// In the cell of a tiling pattern. `touching` is the bits of what [`touching_tile_objects`] gives for
    /// the placement of the pattern.
    Cell { touching: u64 },
    /// One by one in the content that holds the fill. `moved` is whether the placement of the pattern may
    /// have all of them drawn already placed ([`may_move_tiles`]). `touching` is as for a cell.
    Content { moved: bool, touching: u64 },
}

/// The bits of what [`touching_tile_objects`] gives for tiles placed by `at`.
fn touching_bits(at: Affine) -> u64 {
    touching_tile_objects(vectorcraft_doc::image_quad::max_stretch(at)).to_bits()
}

impl TilePlace {
    /// In the cell of a tiling pattern that `at` places on the page.
    fn cell(at: Affine) -> Self {
        Self::Cell { touching: touching_bits(at) }
    }

    /// One by one, placed by `at` in the space of the fill and by `on_page` in all.
    fn content(at: Affine, on_page: Affine) -> Self {
        Self::Content { moved: may_move_tiles(at), touching: touching_bits(on_page) }
    }

    fn in_cell(self) -> bool {
        matches!(self, Self::Cell { .. })
    }

    /// How far the boxes of two objects reach into each other before the objects overlap.
    fn touching(self) -> f64 {
        let (Self::Cell { touching } | Self::Content { touching, .. }) = self;
        f64::from_bits(touching)
    }
}

/// What a fill, a stroke or a type object in a tile paints.
struct Painted {
    /// The box of the object.
    area: Rect,
    overprint: bool,
    opaque: Option<OpaquePaint>,
    /// Whether the object can't be compared with others: where it shows, the tiles knock out.
    unknown: bool,
    /// Whether the object can be thinner than one device pixel, which it still prints ([`Self::placed`]).
    thin: bool,
}

impl Painted {
    /// The box of the object moved by `shift`, enlarged by twice `touching` where it can be too thin to reach
    /// over anything. It is enlarged once moved, as so little rounds away far from the origin.
    fn placed(&self, shift: Vec2, touching: f64) -> Rect {
        let around = if self.thin { 2.0 * touching } else { 0.0 };
        (self.area + shift).inflate(around, around)
    }
}

/// The part of pattern space that shows every way in which the tiles of `def`, drawn one by one with art in
/// `reach`, lie over one another: a period of the tiling. Columns staggered by an offset that never repeats
/// have none. Any two of them lie apart by one stagger or by a tile less, which can turn their paint order
/// around, and column 0 has neighbors of both kinds, so there it is the area of that column's art.
fn compared_region(def: &PatternDef, reach: Rect) -> Rect {
    let (width, height) = def.period();
    if def.repeats() || !matches!(def.tile_type, TileType::BrickByColumn { .. }) {
        return Rect::new(0.0, 0.0, width, height);
    }
    let left = def.tile.x0;
    Rect::new(reach.x0 - left, 0.0, reach.x1 - left, height)
}

/// Opaque paint retains its identity only for solid colors.
#[derive(Clone, PartialEq)]
enum OpaquePaint {
    Solid { color: Color, swatch: Option<String>, tint: f32 },
    Other,
}

/// The painted areas found in a pattern's art.
#[derive(Default)]
struct Found {
    painted: Vec<Painted>,
    visited: usize,
    /// How far two objects reach into each other before they overlap ([`TilePlace::touching`]).
    touching: f64,
    /// The transform of document-anchored paints in the current tile object. None if it can vary by instance.
    paint_frame: Option<Affine>,
    /// The spot inks of the pieces ([`Piece::inks`]).
    spots: SpotInks,
}

impl Found {
    /// Counts `objects` more, `None` past the limit.
    fn visit(&mut self, objects: usize) -> Option<()> {
        self.visited = self.visited.saturating_add(objects);
        (self.visited <= MAX_VISITED).then_some(())
    }

    /// Adds `painted`, `None` past the limit.
    fn add(&mut self, painted: Painted) -> Option<()> {
        self.painted.push(painted);
        (self.painted.len() <= MAX_PAINTED).then_some(())
    }
}

/// Whether `i` is drawn. A row at zero opacity can still knock out paint below it.
pub(super) fn paints(i: &AppearanceItem) -> bool {
    let width = !matches!(i, AppearanceItem::Stroke(st) if st.width <= 0.0);
    i.visible() && width && !i.paint().is_none()
}

/// Whether the members of group or layer `n` in a tile draw as they do without it. Tiles take no part in a
/// knockout group around the fill, so Knockout Group Off, which the art of a geometry effect has, draws as
/// Neutral does.
fn only_holds_members(n: &Node) -> bool {
    n.opacity >= 1.0 && n.blend == BlendMode::Normal && !n.isolate && n.knockout != Knockout::On && !n.knockout_shape && n.extras().mask.is_none()
}

/// Whether a row below full opacity may use an isolated group. Patterns, path gradient slices, and
/// strokes with arrowheads may need a group when the file cannot hold masks. Path gradients with
/// translucent stops always apply the row opacity in a group.
fn may_isolate_row(i: &AppearanceItem, holds_groups: bool) -> bool {
    if i.opacity() >= 1.0 {
        return false;
    }
    if holds_groups {
        return matches!(i, AppearanceItem::Stroke(st) if st.path_gradient().is_some() && !opaque_paint(&st.paint));
    }
    matches!(i.paint(), Paint::Pattern { .. })
        || matches!(i, AppearanceItem::Stroke(st) if st.path_gradient().is_some() || st.start_arrow.is_some() || st.end_arrow.is_some())
}

/// The overlap of `painted`, in paint order. Objects that reach no more than `touching` into each other
/// lie side by side.
fn overlap(painted: &[Painted], touching: f64) -> TileInks {
    if painted.iter().any(|p| p.unknown) {
        return TileInks::Mixed;
    }
    let (mut covers, mut mixes) = (false, false);
    for (i, above) in painted.iter().enumerate() {
        for below in painted.iter().take(i) {
            let shared = above.area.intersect(below.area);
            if shared.width() <= touching || shared.height() <= touching {
                continue;
            }
            if above.overprint {
                mixes = true;
            } else if above.opaque.is_none() {
                return TileInks::Mixed;
            } else if !matches!(above.opaque, Some(OpaquePaint::Solid { .. })) || above.opaque != below.opaque {
                covers = true;
            }
        }
    }
    match (covers, mixes) {
        (false, _) => TileInks::Apart,
        (true, false) => TileInks::Covered,
        (true, true) => TileInks::Mixed,
    }
}

/// A fill, a stroke or an object of brush art or pattern tiles that are drawn in one overprinting
/// form.
#[derive(Clone, Copy)]
struct Piece {
    /// The box of the object.
    area: Rect,
    /// Whether it can hold a gradient that does not overprint on its own.
    gradient: bool,
    /// The spot inks it prints, as a set of [`SpotInks`].
    inks: InkSet,
}

/// The spot inks of the pieces that a gradient of `pieces`, in paint order, reaches over. `None` when no
/// gradient reaches over an earlier piece.
fn gradient_covers(pieces: &[Piece]) -> Option<InkSet> {
    let all = pieces.iter().fold(0, |inks, p| inks | p.inks);
    let mut covered = None;
    for (i, above) in pieces.iter().enumerate().filter(|(_, above)| above.gradient) {
        for below in pieces.iter().take(i) {
            if covered.is_some_and(|inks: InkSet| below.inks & !inks == 0) {
                continue;
            }
            let shared = above.area.intersect(below.area);
            if shared.width() > TOUCHING && shared.height() > TOUCHING {
                let inks = covered.unwrap_or(0) | below.inks;
                if inks == all {
                    return Some(inks);
                }
                covered = Some(inks);
            }
        }
    }
    covered
}

impl Exporter<'_> {
    /// Whether a gradient in the `pieces` of one brush stroke covers art drawn before it in that stroke, by
    /// the boxes of the objects: the spot inks of the covered art, or `None` when no gradient does. When the
    /// art can't be compared, because it holds type, live art, effects or too many objects, a gradient counts
    /// as covering all of it. In an overprinting form, a gradient written in only its own inks would mix with
    /// that art.
    #[inline(never)]
    pub(super) fn gradient_covers_pieces(&mut self, pieces: &[Node]) -> Option<CoveredSpots> {
        let (mut found, mut drawn) = (Found::default(), vec![]);
        let compared = pieces.iter().all(|n| self.find_pieces(n, (&mut found, &mut drawn), 0, true).is_some());
        let inks = if compared { gradient_covers(&drawn)? } else { found.spots.art(self, pieces) };
        Some(found.spots.named(inks))
    }

    /// [`Self::gradient_covers_pieces`] for the tiles of `def`, over the instances that reach into
    /// [`compared_region`].
    #[inline(never)]
    pub(super) fn gradient_covers_tiles(&mut self, def: &PatternDef) -> Option<CoveredSpots> {
        let (mut found, mut drawn) = (Found::default(), vec![]);
        if !def.art.iter().all(|n| self.find_pieces(n, (&mut found, &mut drawn), 0, true).is_some()) {
            let inks = found.spots.art(self, def.art.iter().map(|n| &**n));
            return Some(found.spots.named(inks));
        }
        if !drawn.iter().any(|p| p.gradient) {
            return None;
        }
        let reach = drawn.iter().map(|p| p.area).reduce(|a, b| a.union(b))?;
        let cell = compared_region(def, reach);
        let offsets = def.offsets_covering(cell);
        if offsets.is_empty() || offsets.len().saturating_mul(drawn.len()) > MAX_PIECES {
            return Some(found.spots.named(drawn.iter().fold(0, |inks, p| inks | p.inks)));
        }
        let mut placed = vec![];
        for o in offsets {
            let shift = def.instance_xf(o).translation();
            placed.extend(drawn.iter().map(|p| Piece { area: (p.area + shift).intersect(cell), ..*p }));
        }
        gradient_covers(&placed).map(|inks| found.spots.named(inks))
    }

    /// Adds what `n` paints to `drawn`, in paint order. `None` when the art can't be compared by the boxes
    /// of its objects, and past the limits. Fully transparent art and a clipping path that paints nothing
    /// ([`draws_as_clip`]) keep their boxes and add no ink.
    #[inline(never)]
    fn find_pieces(&mut self, n: &Node, (found, drawn): (&mut Found, &mut Vec<Piece>), level: usize, parent_prints: bool) -> Option<()> {
        found.visit(1)?;
        if !n.visible || n.is_template() || n.is_guide() {
            return Some(());
        }
        if level > MAX_LEVELS || !n.appearance.effects.is_empty() {
            return None;
        }
        let painted = n.appearance.items.iter().any(paints);
        let prints = parent_prints && n.opacity > 0.0;
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                let Some(area) = self.painted_box(n).filter(|_| painted) else { return Some(()) };
                for i in n.appearance.items.iter().filter(|i| paints(i)) {
                    if !i.effects().is_empty() {
                        return None;
                    }
                    let brushed = matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some());
                    let solid = matches!(i.paint(), Paint::Solid { .. }) && !brushed;
                    let gradient = !solid && !self.item_overprints(n, i);
                    let inks = if prints { found.spots.item(self, i) } else { 0 };
                    drawn.push(Piece { area, gradient, inks });
                }
            }
            NodeKind::Mesh(_) | NodeKind::Image(_) if !painted => {
                let Some(area) = self.painted_box(n) else { return Some(()) };
                let inks = if prints { found.spots.art(self, [n]) } else { 0 };
                drawn.push(Piece { area, gradient: matches!(n.kind, NodeKind::Mesh(_)), inks });
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } if !painted => {
                // A clipping path's stroke is painted over the art it clips, and its fill under it.
                if n.clipping_path().is_some_and(|c| c.clip_paint().stroke.is_some()) {
                    return None;
                }
                let clip = n.clipping_path();
                n.children_over_clipping_path().try_for_each(|c| {
                    let drawn_there = !clip.is_some_and(|clip| Arc::ptr_eq(clip, c)) || draws_as_clip(c);
                    self.find_pieces(c, (&mut *found, &mut *drawn), level + 1, prints && drawn_there)
                })?;
            }
            // Two objects can meet anywhere in the warp, so only one alone, or no gradient, can be compared.
            NodeKind::Envelope { content, .. } if !painted => {
                let mut inside = vec![];
                content.iter().try_for_each(|c| self.find_pieces(c, (&mut *found, &mut inside), level + 1, prints))?;
                let gradient = inside.iter().any(|p| p.gradient);
                if gradient && inside.len() > 1 {
                    return None;
                }
                let Some(area) = self.painted_box(n).filter(|_| !inside.is_empty()) else { return Some(()) };
                drawn.push(Piece { area, gradient, inks: inside.iter().fold(0, |inks, p| inks | p.inks) });
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let art = self.instance(n, symbol, *xf, found)?;
                self.find_pieces(&art, (found, &mut *drawn), level + 1, prints)?;
            }
            _ => return None,
        }
        (drawn.len() <= MAX_PIECES).then_some(())
    }

    /// How the tiles of pattern `name`, placed by `at`, are written to overprint in a fill at `opacity`
    /// and `mode`. `None` when they knock out: the fill doesn't overprint or blends, or the file can't
    /// hold what the tiles need. Also `None` when they aren't written as a tiling pattern.
    pub(super) fn overprinted_tiles(&mut self, (name, at): (&str, Affine), (opacity, mode): (f32, BlendMode)) -> Option<TileInks> {
        if !(self.tiles_overprint && self.overprint) || mode != BlendMode::Normal {
            return None;
        }
        let doc = self.doc;
        let def = doc.pattern(name).filter(|def| writes_tiling(def, at))?;
        let inks = self.known_inks(def, TilePlace::cell(self.tile_placement * at));
        let groups = self.holds_groups();
        let held = match inks {
            TileInks::Apart => groups || opacity >= 1.0,
            TileInks::Covered => groups,
            TileInks::Mixed => false,
        };
        if !held {
            self.warn(TILES_KNOCK_OUT);
        }
        held.then_some(inks)
    }

    /// How the instances of `def`'s tile, placed by `at` and drawn one by one in the content that holds
    /// the fill, are written in a fill at `opacity` and `mode`. [`TileInks::Apart`] draws them in the
    /// graphics state of the fill, as those of a fill that knocks out are drawn. `None` when they knock
    /// out: the overprinting fill blends, the file or the tiles' own objects can't hold the overprint, or
    /// blending in the tiles of a see-through fill would reach the art below it.
    pub(super) fn instance_inks(&mut self, def: &PatternDef, at: Affine, (opacity, mode): (f32, BlendMode), area: Rect) -> Option<TileInks> {
        if !(self.tiles_overprint && self.overprint) {
            return Some(TileInks::Apart);
        }
        if mode != BlendMode::Normal {
            return None;
        }
        let place = TilePlace::content(at, self.tile_placement * at);
        let mut inks = self.known_inks(def, place);
        let groups = self.holds_groups();
        let area = def.surely_in(at.inverse().transform_rect_bbox(area));
        if inks == TileInks::Mixed || (inks == TileInks::Covered && !groups) {
            // What the fill leaves out of the tiles doesn't matter.
            let shown = self.inks_of_tiles(def, place, Some(area));
            if shown != TileInks::Mixed {
                inks = shown;
            }
        }
        let see_through = opacity < 1.0;
        let held = match inks {
            TileInks::Apart => groups || !see_through,
            TileInks::Covered => groups,
            TileInks::Mixed => false,
        };
        let held = held && !(see_through && self.tiles_blend(def, place) && self.shown_tiles_blend(def, place, area));
        if !held {
            self.warn(TILES_KNOCK_OUT);
        }
        held.then_some(inks)
    }

    /// Whether tiles drawn one by one as `inks` says ([`Self::instance_inks`]), in a fill at `opacity`,
    /// need that opacity as a mask around them: a group at the fill's opacity is isolated, and nothing is
    /// left to overprint in it.
    pub(super) fn masks_instances(&self, inks: Option<TileInks>, opacity: f32) -> bool {
        self.tiles_overprint && self.overprint && inks.is_some() && opacity < 1.0
    }

    /// Whether blending in the instances of `def`'s tile reaches the art below a fill that doesn't
    /// isolate them, found once for each key of [`BlendingTiles`]. The patterns in the tiles can blend.
    fn tiles_blend(&mut self, def: &PatternDef, place: TilePlace) -> bool {
        let moved = matches!(place, TilePlace::Content { moved: true, .. });
        let key = (std::ptr::from_ref(def).addr(), self.pattern_depth, self.inline_depth, moved);
        if let Some(blends) = self.blending_tiles.get(&key) {
            return *blends;
        }
        let blends = self.instances_blend(def, moved);
        self.blending_tiles.insert(key, blends);
        blends
    }

    /// [`Self::tiles_blend`] for the objects of the tile that show in `area`, the fill's bounds in pattern
    /// space.
    #[inline(never)]
    fn shown_tiles_blend(&self, def: &PatternDef, place: TilePlace, area: Rect) -> bool {
        let corner = area.origin().to_vec2();
        let shifts: Vec<Vec2> = def.offsets_covering(area).into_iter().map(|o| def.instance_xf(o).translation() - corner).collect();
        let area = area - corner;
        // Where the writer draws an object, and whether it may move it, depends on all of the object's members.
        let drawn_at = |n: &Node| {
            let origin = tile_origin(def.tile, n, &self.symbols);
            (origin, may_move_object(def, n, origin, false, &self.symbols))
        };
        let shown = |n: &Arc<Node>| {
            let part = self.shown_in_tiles(n, &shifts, area, 0)?;
            Some(if drawn_at(&part) == drawn_at(n) { part } else { n.clone() })
        };
        let art: Vec<Arc<Node>> = def.art.iter().filter_map(shown).collect();
        let shown = PatternDef { art, ..def.clone() };
        self.instances_blend(&shown, matches!(place, TilePlace::Content { moved: true, .. }))
    }

    /// Object `n` of a tile without the members of its groups that miss `area` in every instance of the tile
    /// moved by one of `shifts`. `None` when all of it does. Art whose box isn't known is kept, and so are
    /// placed documents, whose art can paint past their frame.
    fn shown_in_tiles(&self, n: &Arc<Node>, shifts: &[Vec2], area: Rect, level: usize) -> Option<Arc<Node>> {
        if let NodeKind::Group { children, clip: false } = &n.kind
            && level < MAX_LEVELS
            && n.has_default_transparency()
            && n.appearance.effects.is_empty()
            && !n.appearance.items.iter().any(paints)
        {
            let children: Vec<Arc<Node>> = children.iter().filter_map(|c| self.shown_in_tiles(c, shifts, area, level + 1)).collect();
            return (!children.is_empty()).then(|| Arc::new(Node { kind: NodeKind::Group { children, clip: false }, ..Node::clone(n) }));
        }
        let reaches = |b: Rect| {
            shifts.iter().any(|&shift| {
                let b = b + shift;
                // A stroke with zero width or height can still reach inside the fill.
                b.x0 < area.x1 && b.x1 > area.x0 && b.y0 < area.y1 && b.y1 > area.y0
            })
        };
        let shows = self.brushed(n) || self.places_document(n) || self.painted_box(n).is_none_or(reaches);
        shows.then(|| n.clone())
    }

    /// Whether the file can hold transparency groups.
    pub(super) fn holds_groups(&self) -> bool {
        !self.pdf13 && !self.flattened
    }

    /// [`Self::inks_of_tiles`], found once per pattern, nesting level, tile placement, and transparency group support.
    fn known_inks(&mut self, def: &PatternDef, place: TilePlace) -> TileInks {
        let key = (std::ptr::from_ref(def).addr(), self.pattern_depth, place, self.holds_groups());
        if let Some(inks) = self.tile_inks.get(&key) {
            return *inks;
        }
        let inks = self.inks_of_tiles(def, place, None);
        self.tile_inks.insert(key, inks);
        inks
    }

    /// The overlap of the objects that the instances of `def`'s tile paint in a cell of the tiling pattern,
    /// in [`compared_region`] for tiles drawn one by one, or in the fill's bounds in pattern space when
    /// `area` is given.
    #[inline(never)]
    fn inks_of_tiles(&mut self, def: &PatternDef, place: TilePlace, area: Option<Rect>) -> TileInks {
        let touching = place.touching();
        let mut found = Found { touching, ..Found::default() };
        for n in &def.art {
            let origin = tile_origin(def.tile, n, &self.symbols);
            let all_move = matches!(place, TilePlace::Content { moved: true, .. });
            let moved = all_move || may_move_object(def, n, origin, place.in_cell(), &self.symbols);
            found.paint_frame = (!moved).then(|| Affine::translate(-origin));
            if self.find_painted(n, &mut found, 0).is_none() {
                return TileInks::Mixed;
            }
        }
        // Every object of the tile shows somewhere in a whole tiling.
        if area.is_none() && found.painted.iter().any(|p| p.unknown) {
            return TileInks::Mixed;
        }
        let boxes = found.painted.iter().map(|p| p.placed(Vec2::ZERO, touching));
        let Some(reach) = boxes.reduce(|a, b| a.union(b)) else { return TileInks::Apart };
        let region = area.unwrap_or_else(|| {
            let (width, height) = def.period();
            if place.in_cell() { Rect::new(0.0, 0.0, width, height) } else { compared_region(def, reach) }
        });
        let mut placed: Vec<Painted> = vec![];
        let offsets = if area.is_some() || place.in_cell() {
            def.offsets_covering(region)
        } else {
            // The art of a symbol can reach farther than the pattern measures it, so search the tile origins
            // from which the art box can intersect the region.
            let near = Rect::new(
                region.x0 - (reach.x1 - def.tile.x0),
                region.y0 - (reach.y1 - def.tile.y0),
                region.x1 - (reach.x0 - def.tile.x0),
                region.y1 - (reach.y0 - def.tile.y0),
            );
            let offsets = def.offsets_covering(near);
            // Tiles too many to place there can still be few in the area of the fill.
            if offsets.is_empty() {
                return TileInks::Mixed;
            }
            offsets
        };
        // Compared about the corner of the region, where the boxes keep their size however far the tiles are.
        let corner = region.origin().to_vec2();
        let region = region - corner;
        for o in offsets {
            let shift = def.instance_xf(o).translation() - corner;
            for p in &found.painted {
                let area = p.placed(shift, touching).intersect(region);
                if area.width() <= touching || area.height() <= touching {
                    continue;
                }
                if placed.len() == MAX_PAINTED {
                    return TileInks::Mixed;
                }
                placed.push(Painted { area, overprint: p.overprint, opaque: p.opaque.clone(), unknown: p.unknown, thin: false });
            }
        }
        overlap(&placed, touching)
    }

    /// Adds what `n` paints to `found`, including areas drawn at zero row opacity. Art that the scan can't
    /// classify is added as one [`Painted::unknown`] object. Returns `None` when its box isn't known either,
    /// and past the limits.
    #[inline(never)]
    fn find_painted(&mut self, n: &Node, found: &mut Found, level: usize) -> Option<()> {
        found.visit(1)?;
        if !n.visible || n.is_template() || n.is_guide() {
            return Some(());
        }
        let before = found.painted.len();
        if level <= MAX_LEVELS && n.appearance.effects.is_empty() && self.classify_painted(n, found, level).is_some() {
            return Some(());
        }
        // The art of a placed document can paint past its frame.
        if found.visited > MAX_VISITED || self.brushed(n) || self.places_document(n) {
            return None;
        }
        found.painted.truncate(before);
        let area = self.painted_box(n)?;
        // It can hold strokes too thin to have a box of their own.
        found.add(Painted { area, overprint: false, opaque: None, unknown: true, thin: true })
    }

    /// [`Self::find_painted`] of visible object `n` without effects. `None` when it can't be classified and
    /// past the limits.
    fn classify_painted(&mut self, n: &Node, found: &mut Found, level: usize) -> Option<()> {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => self.find_rows(n, found),
            NodeKind::Group { .. } | NodeKind::Layer { .. } if only_holds_members(n) && !n.appearance.items.iter().any(paints) => {
                // A clipping path's stroke is painted over the art it clips, and its fill under it.
                if n.clipping_path().is_some_and(|c| c.clip_paint().stroke.is_some()) {
                    return None;
                }
                n.children_over_clipping_path().try_for_each(|c| self.find_painted(c, found, level + 1))
            }
            NodeKind::SymbolInstance { symbol, xf } if n.has_default_transparency() => {
                let art = self.instance(n, symbol, *xf, found)?;
                self.find_painted(&art, found, level + 1)
            }
            NodeKind::Text(t) if n.has_default_transparency() && !n.appearance.items.iter().any(paints) => {
                if n.type_path_shape().is_some_and(|shape| shape.appearance.items.iter().any(paints)) {
                    return None;
                }
                let first = t.runs.first()?;
                if self.paint_may_mix(&first.style.fill, true, Some(Affine::IDENTITY)) {
                    return None;
                }
                let fill = |s: &vectorcraft_doc::CharStyle| (s.fill.clone(), s.fill_opacity, s.overprint_fill);
                let alike = |s: &vectorcraft_doc::CharStyle| fill(s) == fill(&first.style);
                if t.runs.iter().any(|r| r.inline.is_some() || r.style.has_stroke() || !alike(&r.style)) {
                    return None;
                }
                let (text, layout) = super::text_layout(self.doc, t);
                if text.xf.determinant().abs() > 0.0
                    && layout.glyphs.iter().any(|g| g.placed_image().is_some() || g.placed_colour(Affine::IDENTITY).is_some())
                {
                    return None;
                }
                // Like a row, a fill at zero opacity is written and can knock out paint below it.
                let Some(area) = self.painted_box(n).filter(|_| !first.style.fill.is_none()) else {
                    return Some(());
                };
                let overprint = self.overprints(first.style.overprint_fill, &first.style.fill);
                found.add(Painted { area, overprint, opaque: None, unknown: false, thin: false })
            }
            _ => None,
        }
    }

    /// [`Self::find_painted`] of the fills and strokes of path or compound path `n`.
    fn find_rows(&mut self, n: &Node, found: &mut Found) -> Option<()> {
        let rows: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|i| paints(i)).collect();
        if rows.is_empty() {
            return Some(());
        }
        // An isolated group knocks out the inks below it, and a blend mode reaches the art below the fill.
        let groups = self.holds_groups();
        let plain = |i: &&AppearanceItem| {
            i.effects().is_empty()
                && i.blend() == BlendMode::Normal
                && !matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some())
                && !may_isolate_row(i, groups)
        };
        if !n.has_default_transparency() || !rows.iter().all(plain) {
            return None;
        }
        let Some(area) = self.painted_box(n) else { return Some(()) };
        for i in rows {
            let paint = i.paint();
            if self.paint_may_mix(paint, matches!(i, AppearanceItem::Fill(_)), found.paint_frame) {
                return None;
            }
            let overprint = self.overprints(i.overprint(), paint);
            let opaque = (i.opacity() >= 1.0 && opaque_paint(paint)).then(|| match paint {
                Paint::Solid { color, swatch, tint } => OpaquePaint::Solid { color: *color, swatch: swatch.clone(), tint: *tint },
                _ => OpaquePaint::Other,
            });
            // A stroke too thin to reach over anything still prints as a line of one device pixel.
            let thin = matches!(i, AppearanceItem::Stroke(st) if st.width <= 2.0 * found.touching);
            found.add(Painted { area, overprint, opaque, unknown: false, thin })?;
        }
        Some(())
    }

    /// Area gradients can paint every process ink as images. Pattern tiles drawn inline can mix their own inks.
    /// The one paint of a pattern nested too deep, or that may have too much in its period
    /// ([`Self::one_paint_pattern`]), is drawn in the cell itself, so its blend mode would reach the art
    /// below the fill.
    fn paint_may_mix(&mut self, paint: &Paint, fill: bool, frame: Option<Affine>) -> bool {
        let Paint::Pattern { pattern, xf } = paint else {
            return matches!(paint, Paint::Gradient(_)) && self.area_paint(paint, fill);
        };
        let doc = self.doc;
        let Some(def) = doc.pattern(pattern) else { return false };
        // The objects of a tile are drawn one level below the fill that the tile is for.
        if !def.nests_too_deep(*xf, self.pattern_depth + 1) {
            let instances = frame.is_none_or(|at| !writes_tiling(def, at * *xf));
            if instances || !self.may_be_one_paint(def) {
                return instances;
            }
        }
        let (plate, brushes) = (self.brush_plate.is_some(), &self.brushes);
        *self.blending_stand_ins.entry((std::ptr::from_ref(def).addr(), plate)).or_insert_with(|| {
            let one = def.stand_in_paint(plate, &|st| brushes.stroke(doc, st).is_some());
            one.is_some_and(|one| !one.paint.is_none() && one.blend != BlendMode::Normal)
        })
    }

    /// The art that instance `n` of `symbol` draws, placed by `xf`. `None` for one that 9-slice guides
    /// cut, for a missing symbol, and past the objects `found` may hold.
    fn instance(&self, n: &Node, symbol: &str, xf: Affine, found: &mut Found) -> Option<Box<Node>> {
        let sym = self.symbols.symbol(symbol)?;
        found.visit(sym.art.count())?;
        if self.doc.symbol_slice_map(symbol, xf).is_some() {
            return None;
        }
        let mut art = Box::new(vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n));
        art.transform(xf, false);
        // An instance shows its symbol's art whether or not the art itself is hidden.
        art.visible = true;
        Some(art)
    }
}

/// The overlaps known so far, by pattern address, nesting level, tile placement, and transparency group support.
/// The patterns in the tiles are written as one paint past the deepest level.
pub(super) type KnownTiles = HashMap<(usize, u32, TilePlace, bool), TileInks>;

/// Whether blending in the tiles of patterns drawn one by one reaches the art below them, by the address of
/// the pattern, the levels of patterns and of inline graphics its tiles are nested at and whether they may
/// be drawn already placed.
pub(super) type BlendingTiles = HashMap<(usize, u32, u32, bool), bool>;

/// Whether the one paint of a pattern whose tiles aren't written has a blend mode, by the address of the pattern and
/// whether it is written on a plate. Many patterns can be painted with the same one.
pub(super) type BlendingStandIns = HashMap<(usize, bool), bool>;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::shapes;
    use vectorcraft_color::{Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop};
    use vectorcraft_doc::{Appearance, Document, NodeId, StrokeGradientMode};

    use super::*;

    /// A file without groups holds no mask for the opacity of a see-through fill, so its tiles knock out.
    #[test]
    fn see_through_tiles_that_lie_apart_knock_out_where_there_are_no_masks() {
        let square = Rect::new(0.0, 0.0, 5.0, 10.0);
        let look = Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0);
        let art = vec![Arc::new(Node::path(NodeId(0), shapes::rectangle(square), look))];
        let mut d = Document::new(100.0, 100.0);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("Tile", art) });
        let settings = crate::PdfSettings::default();
        let (half, whole) = ((0.5, BlendMode::Normal), (1.0, BlendMode::Normal));
        let cases = [
            ("a file with groups", (false, false), true, half, true, true),
            ("PDF 1.3", (true, false), true, half, false, false),
            ("a flattened page", (false, true), true, half, false, false),
            ("an opaque fill in PDF 1.3", (true, false), true, whole, true, false),
            ("a fill that does not overprint in PDF 1.3", (true, false), false, half, true, false),
            ("a blending fill", (false, false), true, (0.5, BlendMode::Multiply), false, false),
        ];
        for (case, (pdf13, flattened), overprints, style, held, masked) in cases {
            let mut ex = Exporter::new(&d, &settings);
            (ex.pdf13, ex.flattened, ex.overprint, ex.tiles_overprint) = (pdf13, flattened, true, overprints);
            for _ in 0..2 {
                let inks = ex.instance_inks(&d.patterns[0], Affine::translate((2e9, 0.0)), style, Rect::new(20.0, 20.0, 80.0, 80.0));
                assert_eq!(inks, held.then_some(TileInks::Apart), "{case}");
                assert_eq!(ex.masks_instances(inks, style.0), masked, "{case}");
            }
            // The canvas draws a blending fill without its overprint too.
            let warnings: &[&str] = if held || style.1 != BlendMode::Normal { &[] } else { &[TILES_KNOCK_OUT] };
            assert_eq!(ex.warnings, warnings, "{case}");
        }
    }

    #[test]
    fn known_inks_depends_on_transparency_group_support() {
        let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.25, 0.0, 0.0, 0.0))];
        let gradient = Gradient { method: GradientMethod::Classic, ..Gradient::new(GradientKind::Linear, stops) };
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        let mut look = Appearance::basic(Paint::None, paint, 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.opacity, stroke.gradient_mode) = (0.5, StrokeGradientMode::Along);
        let path = shapes::rectangle(Rect::new(2.0, 2.0, 8.0, 8.0));
        let art = vec![Arc::new(Node::path(NodeId(0), path, look))];
        let mut d = Document::new(100.0, 100.0);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("Tile", art) });
        let settings = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &settings);
        let cell = TilePlace::cell(Affine::IDENTITY);
        ex.flattened = true;
        assert_eq!(ex.known_inks(&d.patterns[0], cell), TileInks::Mixed);
        ex.flattened = false;
        assert_ne!(ex.known_inks(&d.patterns[0], cell), TileInks::Mixed);
    }

    fn cyan() -> Paint {
        Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))
    }

    fn magenta() -> Paint {
        Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0))
    }

    /// A rectangle from `x0` to `x1`, 10 high.
    fn bar(x0: f64, x1: f64, paint: Paint) -> Node {
        Node::path(NodeId(0), shapes::rectangle(Rect::new(x0, 0.0, x1, 10.0)), Appearance::basic(paint, Paint::None, 0.0))
    }

    /// A document with the pattern "Tile", 10 × 10, of `art`.
    fn tiled(art: Vec<Node>) -> Document {
        let mut d = Document::new(100.0, 100.0);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", art.into_iter().map(Arc::new).collect()) });
        d
    }

    /// How an overprinting fill of `area` at `opacity` draws the tiles of `d` one by one, and whether that
    /// warns.
    fn drawn(d: &Document, opacity: f32, area: Rect) -> (Option<TileInks>, bool) {
        let settings = crate::PdfSettings::default();
        let mut ex = Exporter::new(d, &settings);
        (ex.overprint, ex.tiles_overprint) = (true, true);
        let inks = ex.instance_inks(&d.patterns[0], Affine::IDENTITY, (opacity, BlendMode::Normal), area);
        (inks, ex.warnings.iter().any(|w| w == TILES_KNOCK_OUT))
    }

    /// The left half of a tile, and all of it.
    const AREAS: [Rect; 2] = [Rect::new(20.0, 20.0, 25.0, 30.0), Rect::new(20.0, 20.0, 30.0, 30.0)];

    /// A see-through object can't be compared with others.
    #[test]
    fn art_that_cannot_be_compared_knocks_out_only_where_it_shows() {
        let glass = || Node { opacity: 0.5, ..bar(6.0, 9.0, magenta()) };
        let grouped = || Node::group(NodeId(0), vec![Arc::new(bar(0.0, 5.0, cyan())), Arc::new(glass())]);
        let cases = [
            ("apart", vec![bar(0.0, 5.0, cyan()), glass()], TileInks::Apart),
            ("in a group", vec![grouped()], TileInks::Apart),
            ("covered", vec![bar(0.0, 5.0, cyan()), bar(1.0, 2.0, magenta()), glass()], TileInks::Covered),
        ];
        for (case, art, inks) in cases {
            let d = tiled(art);
            assert_eq!(AREAS.map(|area| drawn(&d, 1.0, area)), [(Some(inks), false), (None, true)], "{case}");
        }
    }

    /// The art of a placed document can paint past its frame, so it counts where the frame does not show too.
    #[test]
    fn a_placed_document_knocks_out_where_its_frame_does_not_show() {
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/placed.vectorcraft"),
            key: "placed-1".into(),
            bounding: false,
            page_box: vectorcraft_doc::placed_document::PageBox::Crop,
            width: 3.0,
            height: 10.0,
            xf: Affine::translate((6.0, 0.0)),
            placement: Default::default(),
        };
        let placed = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(placed)));
        let grouped = Node::group(NodeId(0), vec![Arc::new(bar(0.0, 5.0, cyan())), Arc::new(placed.clone())]);
        for (case, art) in [("side by side", vec![bar(0.0, 5.0, cyan()), placed.clone()]), ("in a group", vec![grouped])] {
            assert_eq!(AREAS.map(|area| drawn(&tiled(art.clone()), 1.0, area)), [(None, true); 2], "{case}");
        }
        let d = tiled(vec![placed]);
        let settings = crate::PdfSettings::default();
        let shown = Exporter::new(&d, &settings).shown_in_tiles(&d.patterns[0].art[0], &[Vec2::new(20.0, 20.0)], AREAS[0], 0);
        assert!(shown.is_some(), "its art can show in the left half of the tile");
    }

    /// Rounding puts the right edge of the first fill 3.7e-9 past the side of the see-through object that it
    /// touches, in the space of a pattern placed 1e8 pt away. The second fill shows 1 pt of that object.
    #[test]
    fn art_at_the_edge_of_a_far_fill_does_not_knock_out() {
        let d = tiled(vec![bar(0.0, 4.0, cyan()), Node { opacity: 0.5, ..bar(4.0, 8.0, magenta()) }]);
        let far = Affine::new([3.0, 0.0, 0.0, 3.0, 100_000_001.0, 0.0]);
        let settings = crate::PdfSettings::default();
        let inks = |right: f64| {
            let mut ex = Exporter::new(&d, &settings);
            (ex.overprint, ex.tiles_overprint) = (true, true);
            ex.instance_inks(&d.patterns[0], far, (1.0, BlendMode::Normal), Rect::new(11.0, 30.0, right, 60.0))
        };
        assert_eq!([inks(23.0), inks(26.0)], [Some(TileInks::Apart), None]);
    }

    #[test]
    fn a_blending_pattern_in_the_tiles_knocks_out_only_where_it_shows() {
        let inner = || bar(6.0, 9.0, vectorcraft_doc::pattern::pattern_paint("Inner"));
        let grouped = Node::group(NodeId(0), vec![Arc::new(bar(0.0, 5.0, cyan())), Arc::new(inner())]);
        for (case, art) in [("side by side", vec![bar(0.0, 5.0, cyan()), inner()]), ("in a group", vec![grouped])] {
            let mut d = tiled(art);
            let mut blending = bar(0.0, 1.0, magenta());
            blending.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
            let tile = Rect::new(0.0, 0.0, 2.0, 10.0);
            d.patterns.push(PatternDef { tile, ..PatternDef::new("Inner", vec![Arc::new(blending)]) });
            assert_eq!(AREAS.map(|area| drawn(&d, 0.5, area)), [(Some(TileInks::Apart), false), (None, true)], "{case}");
        }
    }

    /// Each column starts 0.1 pt below the one to its left, up to a column that starts 9.9 pt above it. There
    /// the cyan of the next row covers the magenta that covers it everywhere else.
    #[test]
    fn a_stagger_that_never_repeats_is_compared_where_it_wraps() {
        let mut inked = bar(-2.0, 5.0, magenta());
        inked.appearance.fill_mut().unwrap().overprint = true;
        let mut d = tiled(vec![bar(5.0, 10.0, cyan()), inked]);
        d.patterns[0].tile_type = TileType::BrickByColumn { offset: 0.01 };
        d.patterns[0].overlap = vectorcraft_doc::pattern::Overlap { right_in_front: true, bottom_in_front: false };
        let areas = [Rect::new(15.0, 0.0, 35.0, 10.0), Rect::new(-5.0, 0.0, 5.0, 10.0)];
        assert_eq!(areas.map(|area| drawn(&d, 1.0, area)), [(Some(TileInks::Apart), false), (None, true)]);
    }

    /// The placement of a tiling pattern can enlarge an overlap until it shows, and a stroke of any width
    /// shows.
    #[test]
    fn a_thin_overlap_in_a_cell_counts_where_it_shows() {
        let settings = crate::PdfSettings::default();
        let inks = |above: Node, scale: f64| {
            let d = tiled(vec![bar(0.0, 5.0, cyan()), above]);
            let mut ex = Exporter::new(&d, &settings);
            (ex.overprint, ex.tiles_overprint) = (true, true);
            let direct = ex.overprinted_tiles(("Tile", Affine::scale(scale)), (1.0, BlendMode::Normal));
            // In another pattern's tile.
            ex.tile_placement = Affine::scale(scale);
            assert_eq!(ex.overprinted_tiles(("Tile", Affine::IDENTITY), (1.0, BlendMode::Normal)), direct, "at {scale}");
            direct
        };
        let beside = |overlap: f64| bar(5.0 - overlap, 10.0, magenta());
        let (apart, covered) = (Some(TileInks::Apart), Some(TileInks::Covered));
        assert_eq!(
            [inks(beside(0.0), 1.0), inks(beside(5e-10), 1.0), inks(beside(0.0), 1e3), inks(beside(5e-10), 1e3)],
            [apart, apart, apart, covered]
        );
        let line = shapes::line(craft_geom::Point::new(1.0, 5.0), craft_geom::Point::new(4.0, 5.0));
        let hairline = Node::path(NodeId(0), line, Appearance::basic(Paint::None, magenta(), 1e-10));
        assert_eq!(inks(hairline.clone(), 1.0), covered);

        let d = tiled(vec![bar(0.0, 5.0, cyan()), Node { opacity: 0.5, ..hairline }]);
        assert_eq!(drawn(&d, 1.0, AREAS[0]), (None, true));

        // Far from the origin, where a box as thin as the stroke has no height of its own.
        let far = Rect::new(20.0, 1e8, 25.0, 1e8 + 10.0);
        assert_eq!(drawn(&d, 1.0, far), (None, true));

        let ex = Exporter::new(&d, &settings);
        let stroke = &d.patterns[0].art[1];
        // At this offset the two vertical bounds round to the same coordinate.
        let shifts = [Vec2::new(20.0, 1e8)];
        let area = Rect::new(20.0, 1e8, 25.0, 1e8 + 10.0);
        assert!(ex.shown_in_tiles(stroke, &shifts, area, 0).is_some());
    }

    /// The box of a thin stroke in a tile far from the origin has no height, and what makes it thicker would round
    /// away there.
    #[test]
    fn a_thin_stroke_in_a_far_tile_counts_where_it_shows() {
        let down = Affine::translate((0.0, 1e8));
        let moved = |mut n: Node| {
            n.transform(down, false);
            n
        };
        let line = shapes::line(craft_geom::Point::new(1.0, 5.0), craft_geom::Point::new(4.0, 5.0));
        let hairline = || moved(Node::path(NodeId(0), line.clone(), Appearance::basic(Paint::None, magenta(), 1e-9)));
        for (case, above, inks) in
            [("opaque", hairline(), (Some(TileInks::Covered), false)), ("see-through", Node { opacity: 0.5, ..hairline() }, (None, true))]
        {
            let mut d = tiled(vec![moved(bar(0.0, 5.0, cyan())), above]);
            d.patterns[0].tile = down.transform_rect_bbox(d.patterns[0].tile);
            assert_eq!(drawn(&d, 1.0, Rect::new(20.0, 1e8, 25.0, 1e8 + 10.0)), inks, "{case}");
        }
    }
}
