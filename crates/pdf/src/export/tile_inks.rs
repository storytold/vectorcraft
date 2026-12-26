//! How the tiles of an overprinting pattern fill are written.
//!
//! A tiling pattern's cell starts in the graphics state its parent content stream begins with (ISO
//! 32000-1, 8.7.3.1), not in the one that is current where the pattern paints, so the cell sets
//! overprinting itself ([`crate::forms::mark_cell`]). On the canvas a tile's own objects cover
//! each other, and the finished tiling then overprints what is below the fill. Objects that all
//! overprint would mix their inks where they overlap in the tile. A non-isolated knockout group around
//! them gives the canvas's result: each object overprints what is below the fill, and the topmost one
//! shows. Tiles that can't be a tiling pattern are drawn one by one in the content that holds the fill,
//! in a group of the same kind.

use vectorcraft_doc::PatternDef;
// Objects are compared over the tile instances that reach into one cell. Tiles with more knock out.
use vectorcraft_doc::pattern::{
    MAX_COMPARED_TILE_OBJECTS as MAX_PAINTED, MAX_SEARCHED_TILE_LEVELS as MAX_LEVELS, MAX_SEARCHED_TILE_OBJECTS as MAX_VISITED,
    TOUCHING_TILE_OBJECTS as TOUCHING, touching_tile_objects,
};

use super::nodes::opaque_paint;
use super::paint::{may_move_object, may_move_tiles, tile_origin, writes_tiling};
use super::{Affine, AppearanceItem, BlendMode, Color, Exporter, HashMap, Node, NodeKind, Paint, Rect};

/// The warning for an overprinting pattern whose tiles knock out.
pub(crate) const TILES_KNOCK_OUT: &str = concat!(
    "some overprinting patterns knock out what is below them: objects in their tiles overlap, blend, are translucent, ",
    "or contain painted text paths or frames, images, rasterized gradients, live art, effects or brushes"
);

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
    /// In the cell of a tiling pattern.
    Cell,
    /// One by one in the content that holds the fill. `moved` is whether the placement of the pattern may
    /// have all of them drawn already placed ([`may_move_tiles`]). `touching` is the bits of what
    /// [`touching_tile_objects`] gives for it.
    Content { moved: bool, touching: u64 },
}

impl TilePlace {
    /// One by one, placed by `at`.
    fn content(at: Affine) -> Self {
        let touching = touching_tile_objects(vectorcraft_doc::image_quad::max_stretch(at)).to_bits();
        Self::Content { moved: may_move_tiles(at), touching }
    }

    /// How far the boxes of two objects reach into each other before the objects overlap.
    fn touching(self) -> f64 {
        match self {
            Self::Cell => TOUCHING,
            Self::Content { touching, .. } => f64::from_bits(touching),
        }
    }
}

/// What a fill, a stroke or a type object in a tile paints.
struct Painted {
    /// The box of the object.
    area: Rect,
    overprint: bool,
    opaque: Option<OpaquePaint>,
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
    /// The transform of document-anchored paints in the current tile object. None if it can vary by instance.
    paint_frame: Option<Affine>,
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
fn paints(i: &AppearanceItem) -> bool {
    let width = !matches!(i, AppearanceItem::Stroke(st) if st.width <= 0.0);
    i.visible() && width && !i.paint().is_none()
}

/// A translucent pattern may be isolated by the writer. Path gradient slices and separate stroke
/// outlines for the line and its arrowheads can also take their opacity in an isolated group.
fn may_isolate_row(i: &AppearanceItem) -> bool {
    i.opacity() < 1.0
        && (matches!(i.paint(), Paint::Pattern { .. })
            || matches!(i, AppearanceItem::Stroke(st) if st.path_gradient().is_some() || st.start_arrow.is_some() || st.end_arrow.is_some()))
}

/// The overlap of `painted`, in paint order. Objects that reach no more than `touching` into each other
/// lie side by side.
fn overlap(painted: &[Painted], touching: f64) -> TileInks {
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

impl Exporter<'_> {
    /// How the tiles of pattern `name`, placed by `at`, are written to overprint in a fill at `opacity`
    /// and `mode`. `None` when they knock out: the fill doesn't overprint or blends, or the file can't
    /// hold what the tiles need. Also `None` when they aren't written as a tiling pattern.
    pub(super) fn overprinted_tiles(&mut self, (name, at): (&str, Affine), (opacity, mode): (f32, BlendMode)) -> Option<TileInks> {
        if !(self.tiles_overprint && self.overprint) || mode != BlendMode::Normal {
            return None;
        }
        let doc = self.doc;
        let def = doc.pattern(name).filter(|def| writes_tiling(def, at))?;
        let inks = self.known_inks(def, TilePlace::Cell);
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
    /// the fill, are written in a fill at `mode`. [`TileInks::Apart`] draws them in the graphics state of
    /// the fill, as those of a fill that knocks out are drawn. `None` when they knock out: their objects
    /// overlap in a fill that blends, or the file can't hold what they need.
    pub(super) fn instance_inks(&mut self, def: &PatternDef, at: Affine, mode: BlendMode, area: Rect) -> Option<TileInks> {
        if !(self.tiles_overprint && self.overprint) {
            return Some(TileInks::Apart);
        }
        let place = TilePlace::content(at);
        let inks = self.known_inks(def, place);
        if inks == TileInks::Apart {
            return Some(inks);
        }
        if mode != BlendMode::Normal {
            return None;
        }
        let held = inks == TileInks::Covered && self.holds_groups();
        if !held {
            let area = at.inverse().transform_rect_bbox(area);
            if self.inks_of_tiles(def, place, Some(area)) == TileInks::Apart {
                return Some(TileInks::Apart);
            }
            self.warn(TILES_KNOCK_OUT);
        }
        held.then_some(inks)
    }

    /// Whether the file can hold transparency groups.
    fn holds_groups(&self) -> bool {
        !self.pdf13 && !self.flattened
    }

    /// [`Self::inks_of_tiles`], found once for a pattern, the level its tiles are nested at and place.
    fn known_inks(&mut self, def: &PatternDef, place: TilePlace) -> TileInks {
        let key = (std::ptr::from_ref(def).addr(), self.pattern_depth, place);
        if let Some(inks) = self.tile_inks.get(&key) {
            return *inks;
        }
        let inks = self.inks_of_tiles(def, place, None);
        self.tile_inks.insert(key, inks);
        inks
    }

    /// The overlap of the objects that the instances of `def`'s tile paint in one period of the tiling,
    /// or in the fill's bounds in pattern space when `area` is given.
    #[inline(never)]
    fn inks_of_tiles(&mut self, def: &PatternDef, place: TilePlace, area: Option<Rect>) -> TileInks {
        let mut found = Found::default();
        for n in &def.art {
            let origin = tile_origin(def.tile, n, &self.symbols);
            let all_move = matches!(place, TilePlace::Content { moved: true, .. });
            let moved = all_move || may_move_object(def, n, origin, place == TilePlace::Cell, &self.symbols);
            found.paint_frame = (!moved).then(|| Affine::translate(-origin));
            if self.find_painted(n, &mut found, 0).is_none() {
                return TileInks::Mixed;
            }
        }
        let (width, height) = def.period();
        let region = area.unwrap_or_else(|| Rect::new(0.0, 0.0, width, height));
        let mut placed: Vec<Painted> = vec![];
        let offsets = if area.is_some() || place == TilePlace::Cell {
            def.offsets_covering(region)
        } else {
            // The art of a symbol can reach farther than the pattern measures it.
            let Some(reach) = found.painted.iter().map(|p| p.area).reduce(|a, b| a.union(b)) else { return TileInks::Apart };
            // Search the tile origins from which the art box can intersect the region.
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
        let touching = place.touching();
        for o in offsets {
            let shift = def.instance_xf(o).translation();
            for p in &found.painted {
                let area = (p.area + shift).intersect(region);
                if area.width() <= touching || area.height() <= touching {
                    continue;
                }
                if placed.len() == MAX_PAINTED {
                    return TileInks::Mixed;
                }
                placed.push(Painted { area, overprint: p.overprint, opaque: p.opaque.clone() });
            }
        }
        overlap(&placed, touching)
    }

    /// Adds what `n` paints to `found`, including areas drawn at zero row opacity.
    /// Returns `None` when the scan cannot classify the art or exceeds its limits.
    #[inline(never)]
    fn find_painted(&mut self, n: &Node, found: &mut Found, level: usize) -> Option<()> {
        found.visit(1)?;
        if !n.visible || n.is_template() || n.is_guide() {
            return Some(());
        }
        if level > MAX_LEVELS || !n.appearance.effects.is_empty() {
            return None;
        }
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => self.find_rows(n, found),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }
                if n.has_default_transparency() && !n.appearance.items.iter().any(paints) =>
            {
                // A clipping path's stroke is painted over the art it clips.
                if n.clips() && children.first().is_some_and(|c| c.clip_paint().stroke.is_some()) {
                    return None;
                }
                children.iter().try_for_each(|c| self.find_painted(c, found, level + 1))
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
                let alike = |s: &vectorcraft_doc::CharStyle| s.fill == first.style.fill && s.overprint_fill == first.style.overprint_fill;
                if t.runs.iter().any(|r| r.inline.is_some() || r.style.has_stroke() || !alike(&r.style)) {
                    return None;
                }
                let (text, layout) = super::text_layout(self.doc, t);
                if text.xf.determinant().abs() > 0.0
                    && layout.glyphs.iter().any(|g| g.placed_image().is_some() || g.placed_colour(Affine::IDENTITY).is_some())
                {
                    return None;
                }
                let Some(area) = self.painted_box(n).filter(|_| !first.style.fill.is_none()) else { return Some(()) };
                found.add(Painted { area, overprint: self.overprints(first.style.overprint_fill, &first.style.fill), opaque: None })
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
        // A translucent object is drawn in an isolated group, which has no inks to leave, and a blend
        // mode would reach the art below the fill instead of the tile's own.
        let plain = |i: &&AppearanceItem| {
            i.effects().is_empty()
                && i.blend() == BlendMode::Normal
                && !matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some())
                && !may_isolate_row(i)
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
            found.add(Painted { area, overprint, opaque })?;
        }
        Some(())
    }

    /// Area gradients can paint every process ink as images. Pattern tiles drawn inline can mix their own inks.
    /// The one paint of a pattern nested too deep ([`Self::one_paint_pattern`]) is drawn in the cell itself,
    /// so its blend mode would reach the art below the fill.
    fn paint_may_mix(&mut self, paint: &Paint, fill: bool, frame: Option<Affine>) -> bool {
        let Paint::Pattern { pattern, xf } = paint else {
            return matches!(paint, Paint::Gradient(_)) && self.area_paint(paint, fill);
        };
        let doc = self.doc;
        let Some(def) = doc.pattern(pattern) else { return false };
        // The objects of a tile are drawn one level below the fill that the tile is for.
        if !def.nests_too_deep(*xf, self.pattern_depth + 1) {
            return frame.is_none_or(|at| !writes_tiling(def, at * *xf));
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

/// The overlaps known so far, by the address of the pattern, the level its tiles are nested at and where
/// they are drawn: the patterns in them are written as one paint past the deepest level.
pub(super) type KnownTiles = HashMap<(usize, u32, TilePlace), TileInks>;

/// Whether the one paint of a pattern nested too deep has a blend mode, by the address of the pattern and
/// whether it is written on a plate. Many patterns can be painted with the same one.
pub(super) type BlendingStandIns = HashMap<(usize, bool), bool>;
