//! The region of all that art paints, for the raster effects around it: the art of the symbol instances
//! in it, type with its underline and strikethrough bars, painted frame and inline graphics, and the boxes
//! of the images that Rasterize effects on white make. A clipping path clips by its glyphs and shapes alone
//! ([`effects::clip_outline`]).

use std::cell::RefCell;
use std::collections::HashSet;

use craft_geom::PathData;
use vectorcraft_doc::Appearance;
use vectorcraft_doc::MAX_SYMBOL_NODES;
use vectorcraft_doc::symbol_overrides::instance_art;

use super::nodes::{Snapping, raster_ppi_bits, resolved_art};
use super::{Affine, AntiAlias, Arc, BezPath, FillRule, Frame, Node, NodeKind, RenderOptions, Renderer, SymbolBoxes, effects, fx, lru};
use crate::frame::{ArtInTypeGrid, FoundGrids, InlineSizes, MemberGrids, SnappedClipEntry, art_in_type_grid, art_in_view, text_snap};
use crate::node_checks::{holds_painted_parts, holds_white_image, paints_past_clip, place, rasterizes_on_white, rasterizes_row_on_white, shows_type};
use crate::view_items::ViewItems;

/// The symbols whose art is being outlined, and what the region has taken for symbol art.
#[derive(Default)]
struct OutlinedSymbols {
    /// How many regions are being made inside one another.
    regions: usize,
    /// The addresses of the symbols' art.
    open: Vec<usize>,
    objects: u64,
}

thread_local! {
    static OUTLINED_SYMBOLS: RefCell<OutlinedSymbols> = RefCell::default();
}

/// While the outermost one lives, the symbol art in the region being made is counted together
/// ([`InSymbol::enter`]).
struct InRegion;

impl InRegion {
    fn enter() -> Self {
        OUTLINED_SYMBOLS.with_borrow_mut(|s| s.regions += 1);
        Self
    }
}

impl Drop for InRegion {
    fn drop(&mut self) {
        OUTLINED_SYMBOLS.with_borrow_mut(|s| {
            s.regions -= 1;
            if s.regions == 0 {
                s.objects = 0;
            }
        });
    }
}

/// While it lives, the art of a symbol is being outlined for an instance.
struct InSymbol;

impl InSymbol {
    /// `None` for an instance inside the art of its own symbol, which draws nothing, and when `objects`
    /// more do not fit in the [`MAX_SYMBOL_NODES`] that the symbol art in one region can have.
    fn enter(art: &Arc<Node>, objects: u64) -> Option<Self> {
        let art = Arc::as_ptr(art) as usize;
        OUTLINED_SYMBOLS.with_borrow_mut(|s| {
            let objects = s.objects.saturating_add(objects);
            if s.open.contains(&art) || objects > MAX_SYMBOL_NODES {
                return None;
            }
            s.objects = objects;
            s.open.push(art);
            Some(Self)
        })
    }
}

impl Drop for InSymbol {
    fn drop(&mut self) {
        OUTLINED_SYMBOLS.with_borrow_mut(|s| s.open.pop());
    }
}

/// Whether a drawing with the view and edge smoothing `grid` puts type on whole pixels.
fn snaps(grid: &(Affine, AntiAlias)) -> bool {
    grid.1 == AntiAlias::Type
}

/// Frame `f` drawn through `view` with `opts`.
fn frame_on<'a>(f: &Frame<'a>, opts: &'a RenderOptions, view: Affine) -> Frame<'a> {
    let to_view = if f.view.determinant() == 0.0 { Affine::IDENTITY } else { f.view.inverse() * view };
    Frame { opts, view, ..f.placed_by(to_view) }
}

/// Whether `snap` counts images on white that `art` has of its own fills and strokes.
fn counts_row_images(snap: &Snapping, art: &Node) -> bool {
    snap.rows.images && !snap.cut && rasterizes_row_on_white(art)
}

/// [`fx::path_outline_with_images`] of `art` as `snap` counts its fills and strokes.
fn outline_with_images(snap: &Snapping, art: &Node) -> Option<(BezPath, FillRule)> {
    fx::path_outline_with_images(snap.symbols, art, snap.rows)
}

/// `outline` as a path that stands for `art` in a region.
pub(super) fn outline_node(art: &Node, (outline, rule): (BezPath, FillRule)) -> Node {
    let mut path = Node::path(art.id, PathData::from_bezpath(&outline), Appearance::default());
    if let NodeKind::Path { rule: fill_rule, .. } = &mut path.kind {
        *fill_rule = rule;
    }
    path.visible = art.visible;
    path.set_clipping_path(art.is_clipping_path());
    path
}

impl Renderer {
    /// The kept region of all that art `a` paints, for the raster effects around it in frame `f`, without the
    /// guides and template layers that the frame leaves out. If `grid` is set, its type follows that grid and
    /// the grids of members drawn on their own pixels. Rasterize images on white contribute their boxes at
    /// any edge smoothing ([`Self::white_image`]).
    pub(crate) fn painted_region(&mut self, f: &Frame, a: &Arc<Node>, grid: Option<(Affine, AntiAlias)>) -> Option<Arc<(BezPath, FillRule)>> {
        let doc = f.doc;
        let undrawn = ViewItems::left_out(f.opts);
        if !paints_past_clip(a) && !fx::holds_view_items(f.symbols, a, undrawn) {
            return self.clip_on_grid(doc, a, grid);
        }
        let symbols = doc.symbol_boxes();
        let mut found = FoundGrids { frame: Some(f), anti_alias: grid.map(|grid| grid.1), ..Default::default() };
        let grid = grid.filter(|_| shows_type(&symbols, a)).filter(|grid| {
            self.find_member_grids(a, grid.0, &mut found);
            snaps(grid) || found.grids.values().any(snaps)
        });
        if grid.is_none() {
            found = FoundGrids::default();
        }
        // Without type on whole pixels, the region is the same in every view.
        let grid = grid.unwrap_or((Affine::IDENTITY, AntiAlias::None));
        // White image boxes depend on the raster resolution, visible guides and templates, and dash setting.
        // The type of a symbol depends on whether an image over the limits is drawn in bands.
        let key = (art_in_view(a, grid.0), raster_ppi_bits(&symbols), undrawn, f.opts.solid_dashes, self.draws_bands(f));
        if let Some((node, region, fallback, inlines, anti_alias, drawn)) = self.painted_clips.get(&key, self.stamp)
            && std::ptr::eq(node.as_ptr(), Arc::as_ptr(a))
            && inlines.hold_in(doc)
            && *anti_alias == grid.1
            && *drawn == found.grids
        {
            if *fallback {
                effects::stroke::note_lobe_fallback();
            }
            return region.clone();
        }
        let inlines = InlineSizes::of(doc, a);
        let art = resolved_art(doc, a, &inlines);
        let art = art.as_deref().unwrap_or(a);
        let (region, fallback) = effects::stroke::with_lobe_fallback(|| {
            let _region = InRegion::enter();
            let grids = Snapping::new(&symbols, Some(&found.grids));
            let boxes = doc.symbol_boxes().quick();
            let placed = Some(&found.placed);
            let rows = fx::Rows::drawn(f.opts.solid_dashes);
            let mut snap = Snapping { frame: Some(f), placed, slice_boxes: Some(&boxes), painted: true, rows, ..grids };
            match self.snapped_type(&mut snap, (art, a), grid).filter(|_| snap.left.is_some()) {
                Some(shape) => effects::clip_outline_for_output(&effects::without_carried_marks(&shape)).map(Arc::new),
                None => self.clip_of(doc, a),
            }
        });
        // Art whose images were refused is incomplete, and is made again in the next frame.
        if effects::render_allowance::refused() {
            return region;
        }
        let path = region.as_ref().map_or(0, |r| lru::path_bytes(&r.0));
        let members = found.grids.capacity() * size_of::<(ArtInTypeGrid, (Affine, AntiAlias))>();
        let bytes = size_of_val(&key) + size_of::<(SnappedClipEntry, Node)>() + path + inlines.bytes() + members;
        self.painted_clips.insert(key, (Arc::downgrade(a), region.clone(), fallback, inlines, grid.1, found.grids), bytes, self.stamp);
        region
    }

    /// `art` as the shapes of all that it paints, with its type where an image with the view and edge
    /// smoothing `grid` draws it when that is given. `rows` says what counts of its fills and strokes.
    /// `None` when that changes nothing.
    pub(crate) fn painted_shape(
        &mut self,
        symbols: &SymbolBoxes,
        art: &Arc<Node>,
        grid: Option<(Affine, AntiAlias)>,
        rows: fx::Rows,
    ) -> Option<Node> {
        let _region = InRegion::enter();
        let resolved = symbols.document().inline_resolved_art(art);
        // Without grids for its members, an image uses the grid of each Rasterize image in it.
        let still = MemberGrids::default();
        let boxes = symbols.document().symbol_boxes().quick();
        let mut snap = Snapping { slice_boxes: Some(&boxes), painted: true, rows, ..Snapping::new(symbols, grid.is_none().then_some(&still)) };
        let grid = grid.unwrap_or((Affine::IDENTITY, AntiAlias::None));
        self.snapped_type(&mut snap, (resolved.as_ref().unwrap_or(art), art), grid).filter(|_| snap.left.is_some())
    }

    /// The shapes of `art` when it paints more than its glyphs and paths: type with its bars, frame and
    /// inline graphics, a symbol instance as its symbol's art, an envelope of such objects as the art
    /// it draws, and a path or type with the images on white of its fills and strokes. `None` for any other
    /// object.
    pub(super) fn painted_object(&mut self, snap: &mut Snapping, (art, source): (&Node, &Arc<Node>), grid: (Affine, AntiAlias)) -> Option<Node> {
        let images = counts_row_images(snap, art);
        match &art.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } if images => Some(outline_node(art, outline_with_images(snap, art)?)),
            NodeKind::Text(t) if images || effects::paints_beside_letters(art) => {
                // Type that is drawn as outlines stays off the whole pixels.
                let snap_to = text_snap(grid, t).filter(|_| !effects::outlines_type(art)).map(|_| grid.0);
                let rows = effects::TypeRowLayout { ink_links: false, snap: snap_to };
                let made = Arc::new(effects::reshape_type_rows_as(snap.symbols.document(), art, rows)?);
                // The inline graphics can hold instances of other symbols, and images on white.
                let holds = (holds_painted_parts(&made) || holds_white_image(&made)) && !matches!(made.kind, NodeKind::Text(_));
                let shape = if holds { self.snapped_type(snap, (&made, &made), (grid.0, AntiAlias::None)) } else { None };
                let mut shape = shape.unwrap_or_else(|| Arc::unwrap_or_clone(made));
                shape.visible = art.visible;
                Some(shape)
            }
            NodeKind::SymbolInstance { .. } => self.instance_shape(snap, art, grid),
            NodeKind::Envelope { .. } if holds_painted_parts(art) || holds_white_image(art) => {
                let made = if effects::has_geometry(&art.appearance.effects) || art.projection().is_some() {
                    self.fx_art(snap.symbols, source, false)
                } else {
                    // The members as the canvas draws them, with the art of symbol instances bent.
                    let members = self.live_expanded(snap.symbols, source, false);
                    Arc::new(Node::group(art.id, Arc::unwrap_or_clone(members)))
                };
                if matches!(made.kind, NodeKind::Envelope { .. }) {
                    return None;
                }
                let shape = self.snapped_type(snap, (&made, &made), grid);
                let mut shape = shape.unwrap_or_else(|| Arc::unwrap_or_clone(made));
                shape.visible = art.visible;
                Some(shape)
            }
            _ => None,
        }
    }

    /// The art of the symbol that instance `n` shows, where it places it, as the shapes of all that it
    /// paints. `None` when `n` draws nothing ([`InSymbol::enter`]).
    fn instance_shape(&mut self, snap: &mut Snapping, n: &Node, grid: (Affine, AntiAlias)) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        let (symbols, doc) = (snap.symbols, snap.symbols.document());
        let shown = &symbols.symbol(symbol).filter(|s| !self.is_in_symbol_art(&s.art))?.art;
        let art = instance_art(shown, n);
        let boxes = snap.slice_boxes.unwrap_or(symbols);
        let map = boxes.slice_map(symbol, *xf);
        let most = map.map_or_else(|| art.count() as u64, |map| map.most_placed_with(&art, boxes));
        let _symbol = InSymbol::enter(shown, most)?;
        let (mut placed, groups) = match map {
            Some(map) => map.place_with_clip_groups(&art, boxes),
            None => (Arc::unwrap_or_clone(place(&art, *xf, None, None)), Vec::new()),
        };
        // An instance draws the root of its symbol's art even when that is hidden.
        placed.visible = true;
        let placed = Arc::new(placed);
        let resolved = doc.inline_resolved_art(&placed);
        let cells: HashSet<_> = groups
            .iter()
            .filter_map(|path| path.iter().try_fold(placed.as_ref(), |node, &i| Some(node.children()?.get(i)?.as_ref())))
            .flat_map(|group| group.children().into_iter().flatten().map(Arc::as_ptr))
            .collect();
        // Each draw places the art again, so measure its Rasterize grids without member identities.
        let mut sliced = Snapping {
            symbols,
            grids: if snap.placed.is_some() { None } else { snap.grids },
            frame: snap.frame,
            placed: None,
            slice_boxes: snap.slice_boxes,
            slice_cells: Some(&cells),
            painted: snap.painted,
            rows: snap.rows,
            cut: snap.cut,
            left: snap.left,
        };
        let shape = self.snapped_part(&mut sliced, (resolved.as_ref().unwrap_or(&placed), &placed), grid, false);
        snap.left = sliced.left;
        let mut shape = shape.unwrap_or_else(|| Arc::unwrap_or_clone(placed));
        shape.visible = n.visible;
        Some(shape)
    }

    /// The painted members of a generated cell, cut to the cell's clipping path.
    pub(super) fn slice_cell_shape(&mut self, snap: &mut Snapping, (art, source): (&Node, &Arc<Node>), grid: (Affine, AntiAlias)) -> Option<Node> {
        let (cell, members) = vectorcraft_doc::split_clipping_path(art.children()?)?;
        let (_, sources) = vectorcraft_doc::split_clipping_path(source.children()?)?;
        let members = members
            .zip(sources)
            .filter(|(member, _)| member.visible)
            .map(|(member, source)| self.snapped_part(snap, (member, source), grid, false).map_or_else(|| member.clone(), Arc::new))
            .collect();
        let group = Node::group(art.id, members);
        let outline = effects::clip_outline_for_output(&effects::without_carried_marks(&group));
        let region = match (outline, effects::clip_outline(cell)) {
            (Some(outline), Some(cell)) => effects::intersect_regions(&[outline, cell]),
            _ => (BezPath::new(), FillRule::NonZero),
        };
        Some(outline_node(art, region))
    }

    /// The outline of member `art` as one path, when effects draw it as art of its own and it holds what
    /// [`Self::painted_object`] adds: an object whose geometry its effects change, and a symbol instance
    /// or live object with any visible effect. Also that of an object that holds images on white, when its
    /// effects change its geometry, and of one other than type whose own fills and strokes are such images
    /// ([`rasterizes_row_on_white`]), when no Pathfinder operation takes it as shapes ([`Snapping::cut`]).
    /// `None` for any other member.
    pub(super) fn reshaped_member(&self, snap: &Snapping, art: &Node) -> Option<Node> {
        if !snap.painted {
            return None;
        }
        let reshaped = effects::outlines_type(art);
        let own_path = matches!(art.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !fx::has_object_fx(art);
        if own_path && counts_row_images(snap, art) {
            return Some(outline_node(art, outline_with_images(snap, art)?));
        }
        // Type that is not outlined keeps its letters on whole pixels ([`Self::painted_object`]).
        let images_in_art = || {
            let rows = !matches!(art.kind, NodeKind::Text(_)) && counts_row_images(snap, art) && fx::has_object_fx(art);
            rows || (reshaped && holds_white_image(art))
        };
        let drawn_as_art = match &art.kind {
            _ if !snap.cut && images_in_art() => true,
            _ if !holds_painted_parts(art) => false,
            NodeKind::SymbolInstance { .. }
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Repeat(_)
            | NodeKind::Intertwine { .. } => fx::has_object_fx(art),
            _ => reshaped,
        };
        if !drawn_as_art {
            return None;
        }
        let outline = if snap.cut { fx::cut_outline_with } else { fx::drawn_outline_with };
        self.shown_outline(snap, art, |symbols, art| match snap.frame {
            Some(f) => fx::drawn_outline_in(symbols, art, ViewItems::left_out(f.opts), snap.rows, outline),
            None => outline(symbols, art, snap.rows),
        })
    }

    /// The box of the image on white that the effects of member `art` draw it as in the frame of `snap`, or
    /// without one in the measurement on this thread or in output ([`fx::white_box_without`]), as one path.
    /// `None` for any other member, for a clipping path, for a member that a Pathfinder operation takes as
    /// shapes ([`Snapping::cut`]), and in an outline of the shapes alone ([`fx::Rows::SHAPE`]).
    pub(super) fn white_image(&self, snap: &Snapping, art: &Node) -> Option<Node> {
        let outlined = || matches!(art.kind, NodeKind::Text(_)) && effects::outlines_type(art);
        if !snap.painted || snap.cut || !snap.rows.images || !(rasterizes_on_white(art) || outlined()) {
            return None;
        }
        let undrawn = snap.undrawn();
        if undrawn.hold(art) {
            return None;
        }
        self.shown_outline(snap, art, |symbols, art| fx::white_box_without(symbols, art, undrawn))
    }

    /// What `outline` gives for member `art`, as one path. `None` also for a symbol instance that draws
    /// nothing ([`InSymbol::enter`]).
    fn shown_outline(&self, snap: &Snapping, art: &Node, outline: impl FnOnce(&SymbolBoxes, &Node) -> Option<(BezPath, FillRule)>) -> Option<Node> {
        let _symbol = match &art.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                let shown = &snap.symbols.symbol(symbol).filter(|s| !self.is_in_symbol_art(&s.art))?.art;
                Some(InSymbol::enter(shown, shown.count() as u64)?)
            }
            _ => None,
        };
        Some(outline_node(art, outline(snap.symbols, art)?))
    }

    /// The outline of type `art`, a member drawn from `source`, in the places that Transform effects put
    /// its Rasterize image in, with the letters on the whole pixels of the image
    /// ([`FoundGrids::placed`]). A clipping path (`clip`) uses its glyphs alone. `None` for any other
    /// member.
    pub(super) fn placed_letters(&mut self, snap: &mut Snapping, (art, source): (&Node, &Arc<Node>), clip: bool) -> Option<Node> {
        let (_, stage, placed) = snap.placed?.get(&(Arc::as_ptr(source) as usize))?;
        let resolved = snap.symbols.document().inline_resolved_art(stage);
        let stage = resolved.as_ref().unwrap_or(stage);
        let painted = snap.painted;
        let mut placements = effects::OutlinePlacements::default();
        let mut outlines = Vec::with_capacity(placed.len());
        for (grid, maps) in placed {
            snap.painted = painted && !clip;
            let shape = self.snapped_type(snap, (stage, stage), *grid);
            snap.painted = painted;
            let outline = effects::clip_outline(shape.as_ref().unwrap_or(stage))?;
            outlines.push(placements.place(&outline, maps));
        }
        Some(outline_node(art, fx::united(art, &outlines)?))
    }

    /// The view and edge smoothing of the image of `n`'s Rasterize effect in frame `f`, where the raster
    /// around `n` has the view and edge smoothing `grid` ([`Self::type_image_grid`]).
    pub(super) fn image_grid_within(&mut self, f: &Frame, n: &Node, grid: (Affine, AntiAlias)) -> Option<(Affine, AntiAlias)> {
        let opts = RenderOptions { anti_alias: grid.1, ..f.opts.clone() };
        self.type_image_grid(&frame_on(f, &opts, grid.0), &Arc::new(n.clone()))
    }

    /// [`Self::placed_letters`] of type `art` in the art of a symbol that [`Snapping::frame`] draws, whose
    /// image is found now. `None` for any other member.
    pub(super) fn placed_in_symbol(
        &mut self,
        snap: &mut Snapping,
        (art, source): (&Node, &Arc<Node>),
        grid: (Affine, AntiAlias),
        clip: bool,
    ) -> Option<Node> {
        let frame = snap.frame.filter(|_| snap.grids.is_none())?;
        let mut found = FoundGrids { frame: Some(frame), anti_alias: Some(grid.1), ..Default::default() };
        if !self.find_placed_type(source, grid.0, &mut found, clip) {
            return None;
        }
        let mut inner = Snapping { placed: Some(&found.placed), ..*snap };
        let letters = self.placed_letters(&mut inner, (art, source), clip);
        snap.left = inner.left;
        letters
    }

    /// Adds to `found` the Rasterize image of type `c`, a member of art drawn through `view`, when
    /// Transform effects place that image and it puts the letters on whole pixels in one of the places.
    /// White image boxes are measured separately by [`Self::white_image`]. A clipping path (`clip`) draws
    /// its letters with its fills, or with its strokes when it has no fill. `false` when it adds nothing.
    pub(super) fn find_placed_type(&mut self, c: &Arc<Node>, view: Affine, found: &mut FoundGrids, clip: bool) -> bool {
        let Some(f) = found.frame.filter(|_| matches!(c.kind, NodeKind::Text(_)) && effects::outlines_type(c)) else { return false };
        let paint = if clip { self.clip_letters_paint(f, c) } else { Some(c.clone()) };
        let Some((stage, maps)) = paint.and_then(|paint| self.placed_type(f, &paint)) else { return false };
        // An image over the limits is drawn on the pixels of the raster around it.
        let opts = RenderOptions { anti_alias: found.anti_alias.unwrap_or(f.opts.anti_alias), ..f.opts.clone() };
        let Some(placed) = self.placed_type_grids(&frame_on(f, &opts, view), &stage, &maps) else { return false };
        if !placed.iter().any(|(grid, _)| snaps(grid)) {
            return false;
        }
        found.grids.extend(placed.iter().map(|(grid, _)| (art_in_type_grid(&stage, grid.0), *grid)));
        found.placed.insert(Arc::as_ptr(c) as usize, (c.clone(), stage, placed));
        true
    }
}
