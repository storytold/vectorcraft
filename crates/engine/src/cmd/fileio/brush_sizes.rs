//! The art of brushes that the strokes of a document draw with, and the size at which they draw it. A 3D effect in
//! Rendered mode draws its shaded faces when its image is too large, which depends on the size and the angle of the
//! object, so the check for that ([`super::export`]) looks at the copy of each tile that needs the largest image.

use std::cell::{OnceCell, RefCell};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use craft_geom::{Affine, BezPath};
use vectorcraft_brush::{Brush, BrushLookup};
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeKind, StrokeLayer, SymbolBoxes};
use vectorcraft_render::effects::rendered::{can_render, estimated_pixels};
use vectorcraft_render::effects::{Carry, GeomContext, apply_geometry_bez_carrying, has_geometry};

use super::super::clipboard::resources::ArtUsers;
use super::super::object::can_draw_brush_art;
use super::export::{Around, HiddenArtwork, SeenMasks, piece_art, shown_node, walk_drawn};

/// A tile of a brush: the address of the brush and the number of the tile ([`Brush::numbered_art`]).
type Tile = (*const Brush, usize);

/// Whether an object in `art`, those in opacity masks included, can have a 3D effect in Rendered mode ([`can_render`]).
pub(super) fn holds_rendered(art: &Node) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| found = found || can_render(n));
    found
}

/// Finds the brushes of `doc` whose art shows a 3D effect in Rendered mode.
pub(super) struct RenderedBrushes<'a> {
    doc: &'a Document,
    lookup: BrushLookup,
    /// The objects that show such an effect through a symbol or pattern.
    users: OnceCell<ArtUsers>,
    /// Each brush looked at, which keeps its address in use, and whether it shows one.
    found: RefCell<HashMap<*const Brush, (Arc<Brush>, bool)>>,
}

impl<'a> RenderedBrushes<'a> {
    pub(super) fn of(doc: &'a Document) -> Self {
        Self { doc, lookup: BrushLookup::default(), users: OnceCell::new(), found: RefCell::default() }
    }

    fn can_render(&self, brush: &Arc<Brush>) -> bool {
        if let Some((_, found)) = self.found.borrow().get(&Arc::as_ptr(brush)) {
            return *found;
        }
        let found = brush.art().into_iter().any(|art| holds_rendered(art) || self.shown_by_others(art));
        self.found.borrow_mut().insert(Arc::as_ptr(brush), (brush.clone(), found));
        found
    }

    /// Whether `art` shows such an effect through a symbol or pattern.
    fn shown_by_others(&self, art: &Node) -> bool {
        self.users.get_or_init(|| ArtUsers::of(self.doc, holds_rendered)).includes(art)
    }

    /// Whether `n` has a stroke with such a brush.
    pub(super) fn drawn_by(&self, n: &Node) -> bool {
        n.appearance.items.iter().any(|item| {
            let AppearanceItem::Stroke(stroke) = item else { return false };
            stroke.brush.is_some() && self.lookup.stroke(self.doc, stroke).is_some_and(|brush| self.can_render(&brush))
        })
    }
}

/// A brush whose pieces tell which tile each is made of.
struct Marked {
    /// This keeps the address of the brush in use.
    _brush: Arc<Brush>,
    /// The brush with the number of each tile as the name of its art ([`tile_name`]). `None` when its art is too large
    /// to make pieces of.
    copy: Option<Brush>,
}

/// The name of the art of tile `tile` in the copy of a brush. No art of a document has a name that starts like this.
fn tile_name(tile: usize) -> String {
    format!("{TILE_MARK}{tile}")
}

const TILE_MARK: &str = "\0tile ";

/// The path along which `item`, a stroke of the path or compound path `n`, draws its brush: that of the object after the
/// geometry effects of the object and then those of the stroke. `None` for other objects.
fn drawn_path(doc: &Document, n: &Node, item: &AppearanceItem) -> Option<BezPath> {
    let reshaped = |effects: &[Effect], path: BezPath, context: &GeomContext| {
        if !has_geometry(effects) || path.elements().is_empty() {
            return (path, Carry::default());
        }
        let bounds = craft_geom::path::anchored_curve_bounds(&path).unwrap_or_default();
        apply_geometry_bez_carrying(effects, &path, bounds, context)
    };
    let context = GeomContext { doc: Some(doc), ..GeomContext::of(n) };
    let (path, carry) = reshaped(&n.appearance.effects, n.stroke_path()?, &context);
    Some(reshaped(item.effects(), path, &context.after(&carry).item(item)).0)
}

/// The tile that `piece` is made of. The art of a tile can be in a clip group that cuts it.
fn tile_of(piece: &Node) -> Option<usize> {
    let marked = piece.try_walk(&mut |n| {
        let tile = n.name.as_deref().and_then(|name| name.strip_prefix(TILE_MARK)).and_then(|tile| tile.parse().ok());
        tile.map_or(ControlFlow::Continue(()), ControlFlow::Break)
    });
    marked.break_value()
}

/// The largest copy that strokes draw of each tile of the brushes with a 3D effect in Rendered mode: the one for which
/// such an effect needs the image with the most pixels.
pub(super) struct BrushSizes<'a> {
    rendered: RenderedBrushes<'a>,
    symbols: SymbolBoxes<'a>,
    marked: HashMap<*const Brush, Marked>,
    /// The place of each tile in `largest`.
    places: HashMap<Tile, usize>,
    /// The largest copy of each tile, without the hidden objects in it, and the pixels of its largest image.
    largest: Vec<(f64, Arc<Node>)>,
    /// How many objects and anchors the copies made from now on may have.
    left: usize,
    /// How many objects and anchors of symbols may be looked at from now on for the copies that show them.
    left_in_symbols: usize,
}

impl<'a> BrushSizes<'a> {
    /// The most objects and anchors in the copies that all strokes make.
    const MOST: usize = 200_000;
    /// The most of them for one stroke, so that one with many copies leaves room for others.
    const MOST_IN_STROKE: usize = 20_000;

    pub(super) fn of(doc: &'a Document) -> Self {
        Self {
            rendered: RenderedBrushes::of(doc),
            symbols: doc.symbol_boxes(),
            marked: HashMap::new(),
            places: HashMap::new(),
            largest: vec![],
            left: Self::MOST,
            left_in_symbols: Self::MOST,
        }
    }

    /// About how many pixels the largest image needs that a 3D effect in Rendered mode draws in `art` where `to` places it
    /// ([`estimated_pixels`]), also in the symbols that it shows. `depth` is how many symbols `art` is in. `left` counts down
    /// the objects and anchors of the symbols looked at, and no other symbol counts once it is 0.
    fn pixels(&self, art: &Node, to: Affine, depth: usize, left: &mut usize) -> f64 {
        let (doc, mut most) = (self.rendered.doc, 0.0_f64);
        walk_drawn(art, (depth > 0, Around::default()), &mut SeenMasks::new(), &mut |n, _| {
            most = most.max(estimated_pixels(doc, &self.symbols, n, to));
            if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
                && depth < vectorcraft_doc::MAX_DEPTH
                && *left > 0
                && self.rendered.shown_by_others(n)
                && let Some(symbol) = self.symbols.symbol(symbol)
            {
                *left = left.saturating_sub(vectorcraft_brush::piece_size(&symbol.art));
                if *left > 0 {
                    most = most.max(self.pixels(&symbol.art, to * *xf, depth + 1, left));
                }
            }
        });
        most
    }

    /// Looks at the copies that `stroke` draws of the art of `brush` along `path`. Returns the tiles that it found a copy
    /// of: none for a brush without a 3D effect in Rendered mode, without a path, or when the limits are used up.
    fn add(&mut self, brush: &Arc<Brush>, stroke: &StrokeLayer, path: impl FnOnce() -> Option<BezPath>) -> HashSet<usize> {
        let mut found = HashSet::new();
        if self.left == 0 || !self.rendered.can_render(brush) {
            return found;
        }
        let Some(path) = path() else { return found };
        let key = Arc::as_ptr(brush);
        let marked = self.marked.entry(key).or_insert_with(|| {
            // Each copy of the art has its own copies of the opacity masks that its objects share.
            let fits = brush.art().iter().all(|art| art.count_with_masks() <= Self::MOST_IN_STROKE);
            let copy = fits.then(|| {
                let tiles: Vec<usize> = brush.numbered_art().into_iter().map(|(tile, _)| tile).collect();
                let mut copy = Brush::clone(brush);
                for (tile, art) in tiles.into_iter().zip(copy.art_mut()) {
                    art.name = Some(tile_name(tile));
                }
                copy
            });
            Marked { _brush: brush.clone(), copy }
        });
        let Some(copy) = &marked.copy else { return found };
        let given = self.left.min(Self::MOST_IN_STROKE);
        let mut room = given;
        let doc = self.rendered.doc;
        let pieces = vectorcraft_brush::without_counting_cuts(|| vectorcraft_brush::stroke_pieces_within(doc, copy, &path, stroke, &mut room));
        self.left -= given - room;
        let mut left = self.left_in_symbols;
        for piece in pieces {
            let Some(tile) = tile_of(&piece) else { continue };
            found.insert(tile);
            let Some(piece) = shown_node(&Arc::new(piece), HiddenArtwork::Omitted) else { continue };
            let pixels = self.pixels(&piece, Affine::IDENTITY, 0, &mut left);
            match self.places.entry((key, tile)) {
                Entry::Vacant(place) => {
                    place.insert(self.largest.len());
                    self.largest.push((pixels, piece));
                }
                Entry::Occupied(place) => {
                    if let Some(largest) = self.largest.get_mut(*place.get())
                        && pixels > largest.0
                    {
                        *largest = (pixels, piece);
                    }
                }
            }
        }
        self.left_in_symbols = left;
        found
    }
}

/// The art of the brushes that the strokes of `doc` draw with, while a walk visits the strokes.
pub(super) struct BrushTiles<'a> {
    doc: &'a Document,
    lookup: BrushLookup,
    /// The sizes at which strokes draw the art. Without them, each tile counts as it is stored.
    sizes: Option<BrushSizes<'a>>,
    /// The tiles that a stroke draws with.
    drawn: HashSet<Tile>,
    /// The tiles that `art` has as they are stored.
    stored: HashSet<Tile>,
    art: Vec<Arc<Node>>,
}

impl<'a> BrushTiles<'a> {
    pub(super) fn of(doc: &'a Document, sizes: Option<BrushSizes<'a>>) -> Self {
        Self { doc, lookup: BrushLookup::default(), sizes, drawn: HashSet::new(), stored: HashSet::new(), art: vec![] }
    }

    /// Adds the art of the tiles that `item`, a stroke of `n`, draws with. Returns that of the tiles that no stroke
    /// before it draws with, as it is stored. `around` is what the objects around `n` can change in how it is drawn, and
    /// `in_layers` whether it is in the layers of the document.
    pub(super) fn drawn_by(&mut self, n: &Node, item: &AppearanceItem, around: Around, in_layers: bool) -> Vec<Arc<Node>> {
        let AppearanceItem::Stroke(stroke) = item else { return vec![] };
        let Some((brush, stroke)) = self.lookup.resolved_stroke(self.doc, stroke) else { return vec![] };
        let key = |tile| (Arc::as_ptr(&brush), tile);
        // Another stroke that draws with the brush makes the art count, unless each stroke counts at its own size.
        let looks_at_stroke = in_layers && (self.sizes.is_some() || !self.drawn.contains(&key(0)));
        if looks_at_stroke && !can_draw_brush_art(self.doc, n, &brush, &stroke) {
            return vec![];
        }
        let sized = match &mut self.sizes {
            Some(sizes) if !around.resized => sizes.add(&brush, &stroke, || drawn_path(self.doc, n, item)),
            _ => HashSet::new(),
        };
        let path = || (!around.resized && matches!(n.kind, NodeKind::Path { .. })).then(|| n.stroke_path()).flatten();
        let mut first_drawn = vec![];
        for (tile, art) in brush.drawn_art(n, &stroke, path) {
            let first = self.drawn.insert(key(tile));
            let as_stored = !sized.contains(&tile) && self.stored.insert(key(tile));
            if !first && !as_stored {
                continue;
            }
            let Some(art) = piece_art(self.doc, art).and_then(|art| shown_node(&Arc::new(art), HiddenArtwork::Omitted)) else { continue };
            if as_stored {
                self.art.push(art.clone());
            }
            if first {
                first_drawn.push(art);
            }
        }
        first_drawn
    }

    /// The art of each tile, without the hidden objects in it: the largest copy of it that a stroke draws, and the tile
    /// as it is stored when a stroke draws it at a size that is not found.
    pub(super) fn into_art(self) -> Vec<Arc<Node>> {
        let mut art = self.art;
        art.extend(self.sizes.into_iter().flat_map(|sizes| sizes.largest).map(|(_, piece)| piece));
        art
    }
}
