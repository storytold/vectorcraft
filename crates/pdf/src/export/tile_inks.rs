//! How the tiles of an overprinting pattern fill are written.
//!
//! A tiling pattern's cell starts in the graphics state its parent content stream begins with (ISO
//! 32000-1, 8.7.3.1), not in the one that is current where the pattern paints, so the cell sets
//! overprinting itself ([`crate::forms::mark_cell`]). On the canvas a tile's own objects cover
//! each other, and the finished tiling then overprints what is below the fill. Objects that all
//! overprint would mix their inks where they overlap in the tile. A non-isolated knockout group around
//! them gives the canvas's result: each object overprints what is below the fill, and the topmost one
//! shows.

use vectorcraft_doc::PatternDef;

use super::nodes::opaque_paint;
use super::paint::{may_move_object, tile_origin, writes_tiling};
use super::{Affine, AppearanceItem, BlendMode, Color, Exporter, HashMap, Node, NodeKind, Paint, Rect};

/// The warning for an overprinting pattern whose tiles knock out.
pub(crate) const TILES_KNOCK_OUT: &str = concat!(
    "some overprinting patterns knock out what is below them: objects in their tiles overlap, blend, are translucent, ",
    "or contain painted text paths or frames, images, rasterized gradients, live art, effects or brushes"
);

/// The most objects a pattern's tiles are compared by, over the tile instances that reach into one
/// cell. Tiles with more knock out.
const MAX_PAINTED: usize = 512;
/// The most fills, strokes and objects of a brush stroke or of tiles that are compared to find a
/// gradient that covers another.
const MAX_PIECES: usize = 2048;
/// The most objects looked at in a pattern's art, those in its symbols included.
const MAX_VISITED: usize = 1 << 14;
/// The deepest groups and symbols are looked into.
const MAX_LEVELS: usize = 32;
/// How far the boxes of two objects reach into each other before the objects overlap: more than
/// rounding moves the shared side of two boxes. A pattern can be placed at a large scale.
const TOUCHING: f64 = 1e-9;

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

/// The overlap of `painted`, in paint order.
fn overlap(painted: &[Painted]) -> TileInks {
    let (mut covers, mut mixes) = (false, false);
    for (i, above) in painted.iter().enumerate() {
        for below in painted.iter().take(i) {
            let shared = above.area.intersect(below.area);
            if shared.width() <= TOUCHING || shared.height() <= TOUCHING {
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
}

/// Whether a gradient of `pieces`, in paint order, reaches over an earlier piece.
fn gradient_covers(pieces: &[Piece]) -> bool {
    pieces.iter().enumerate().any(|(i, above)| {
        above.gradient
            && pieces.iter().take(i).any(|below| {
                let shared = above.area.intersect(below.area);
                shared.width() > TOUCHING && shared.height() > TOUCHING
            })
    })
}

impl Exporter<'_> {
    /// Whether a gradient in the `pieces` of one brush stroke covers art drawn before it in that stroke, by
    /// the boxes of the objects. Also true when the art can't be compared: it holds type, live art, effects
    /// or too many objects. In an overprinting form, a gradient written in only its own inks would mix with
    /// that art.
    #[inline(never)]
    pub(super) fn gradient_covers_pieces(&mut self, pieces: &[Node]) -> bool {
        let (mut found, mut drawn) = (Found::default(), vec![]);
        pieces.iter().any(|n| self.find_pieces(n, (&mut found, &mut drawn), 0).is_none()) || gradient_covers(&drawn)
    }

    /// [`Self::gradient_covers_pieces`] for the tiles of `def`, over the instances that reach into one
    /// period.
    #[inline(never)]
    pub(super) fn gradient_covers_tiles(&mut self, def: &PatternDef) -> bool {
        let (mut found, mut drawn) = (Found::default(), vec![]);
        if def.art.iter().any(|n| self.find_pieces(n, (&mut found, &mut drawn), 0).is_none()) {
            return true;
        }
        if !drawn.iter().any(|p| p.gradient) {
            return false;
        }
        let (width, height) = def.period();
        let cell = Rect::new(0.0, 0.0, width, height);
        let offsets = def.offsets_covering(cell);
        if offsets.is_empty() || offsets.len().saturating_mul(drawn.len()) > MAX_PIECES {
            return true;
        }
        let mut placed = vec![];
        for o in offsets {
            let shift = def.instance_xf(o).translation();
            placed.extend(drawn.iter().map(|p| Piece { area: (p.area + shift).intersect(cell), ..*p }));
        }
        gradient_covers(&placed)
    }

    /// Adds what `n` paints to `drawn`, in paint order. `None` when the art can't be compared by the boxes
    /// of its objects, and past the limits.
    #[inline(never)]
    fn find_pieces(&mut self, n: &Node, (found, drawn): (&mut Found, &mut Vec<Piece>), level: usize) -> Option<()> {
        found.visit(1)?;
        if !n.visible || n.is_template() || n.is_guide() {
            return Some(());
        }
        if level > MAX_LEVELS || !n.appearance.effects.is_empty() {
            return None;
        }
        let painted = n.appearance.items.iter().any(paints);
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                let Some(area) = self.painted_box(n).filter(|_| painted) else { return Some(()) };
                for i in n.appearance.items.iter().filter(|i| paints(i)) {
                    if !i.effects().is_empty() {
                        return None;
                    }
                    let brushed = matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some());
                    let solid = matches!(i.paint(), Paint::Solid { .. }) && !brushed;
                    drawn.push(Piece { area, gradient: !solid && !self.overprints(i.overprint(), i.paint()) });
                }
            }
            NodeKind::Mesh(_) | NodeKind::Image(_) if !painted => {
                let Some(area) = self.painted_box(n) else { return Some(()) };
                drawn.push(Piece { area, gradient: matches!(n.kind, NodeKind::Mesh(_)) });
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if !painted => {
                // A clipping path's stroke is painted over the art it clips.
                if n.clips() && children.first().is_some_and(|c| c.clip_paint().stroke.is_some()) {
                    return None;
                }
                children.iter().try_for_each(|c| self.find_pieces(c, (&mut *found, &mut *drawn), level + 1))?;
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let art = self.instance(n, symbol, *xf, found)?;
                self.find_pieces(&art, (found, &mut *drawn), level + 1)?;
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
        let key = (std::ptr::from_ref(def).addr(), self.pattern_depth);
        let known = self.tile_inks.get(&key).copied();
        let inks = known.unwrap_or_else(|| self.inks_of_tiles(def));
        self.tile_inks.insert(key, inks);
        let groups = !self.pdf13 && !self.flattened;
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

    /// The overlap of the objects that the instances of `def`'s tile paint in one cell.
    #[inline(never)]
    fn inks_of_tiles(&mut self, def: &PatternDef) -> TileInks {
        let mut found = Found::default();
        for n in &def.art {
            let origin = tile_origin(def.tile, n, &self.symbols);
            found.paint_frame = (!may_move_object(def, n, origin, true, &self.symbols)).then(|| Affine::translate(-origin));
            if self.find_painted(n, &mut found, 0).is_none() {
                return TileInks::Mixed;
            }
        }
        let (width, height) = def.period();
        let cell = Rect::new(0.0, 0.0, width, height);
        let mut placed: Vec<Painted> = vec![];
        for o in def.offsets_covering(cell) {
            let shift = def.instance_xf(o).translation();
            for p in &found.painted {
                let area = (p.area + shift).intersect(cell);
                if area.width() <= TOUCHING || area.height() <= TOUCHING {
                    continue;
                }
                if placed.len() == MAX_PAINTED {
                    return TileInks::Mixed;
                }
                placed.push(Painted { area, overprint: p.overprint, opaque: p.opaque.clone() });
            }
        }
        overlap(&placed)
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

/// The overlaps known so far, by the address of the pattern and the level its tiles are nested at: the
/// patterns in them are written as one paint past the deepest level.
pub(super) type KnownTiles = HashMap<(usize, u32), TileInks>;

/// Whether the one paint of a pattern nested too deep has a blend mode, by the address of the pattern and
/// whether it is written on a plate. Many patterns can be painted with the same one.
pub(super) type BlendingStandIns = HashMap<(usize, bool), bool>;
