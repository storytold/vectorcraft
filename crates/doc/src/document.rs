use super::artboard::{Artboard, LockedArtboards};
use super::graphic_style::default_graphic_styles;
use super::guides::{GridPrefs, RulerMode};
use super::id_index::{IdMap, IdSet};
use super::limits::{DocError, FORMAT_VERSION, MAX_NEXT_ID};
use super::units::{ColorMode, Unit};
use super::{
    Arc, BTreeMap, CanvasKind, ColorProfiles, DocMetadata, DocSetup, Document, LAYER_COLORS, LayerColor, Node, NodeId, NodeKind, PatternDef, Places,
    Point, RasterEffectsSettings, Rect, Shared, SvgSourceId, Vec2,
};

pub(super) fn read_svg_source_ids<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Shared<Vec<SvgSourceId>>, D::Error> {
    // The writer keeps at most one assignment per live node. Bound the metadata separately so
    // assignments for a full drawing, including hidden art, fit alongside the drawing itself.
    crate::node::with_separate_node_budget(|| crate::node::counted_list(d).map(sorted_svg_source_ids))
}

fn sorted_svg_source_ids(mut ids: Vec<SvgSourceId>) -> Shared<Vec<SvgSourceId>> {
    ids.sort_by_key(|entry| entry.node);
    ids.dedup_by_key(|entry| entry.node);
    ids.into()
}

/// The Template Repeaters that [`Document::wrap`] and [`Document::keep_template_sources`] checked.
/// Two documents that differ only in these are equal.
#[derive(Clone, Debug, Default)]
pub(super) struct CheckedTemplates(Vec<NodeId>);

impl PartialEq for CheckedTemplates {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Whether `n` holds the appearance that draws its members. Compound paths and compound shapes do.
pub fn owns_members_appearance(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Compound { .. }) || n.is_compound_shape()
}

impl Document {
    /// Is everything but the layers the same in `other`, as the next version of the document after
    /// an edit of its art? The id counter and the caches are left out, and art outside the layers
    /// (symbols, patterns, graph designs, the art given to placed files by [`Self::set_placed_art`])
    /// compares by identity, which an edit keeps for what it doesn't change: quick for every frame of
    /// an animation.
    pub fn same_outside_layers(&self, other: &Self) -> bool {
        let same_art = |a: &[Arc<Node>], b: &[Arc<Node>]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b));
        let same_pattern = |a: &PatternDef, b: &PatternDef| {
            same_art(&a.art, &b.art) && PatternDef { art: Vec::new(), ..a.clone() } == PatternDef { art: Vec::new(), ..b.clone() }
        };
        let Self {
            version,
            title,
            template,
            units,
            ruler_origin,
            rulers,
            artboard_ruler_origins,
            color_mode,
            normal_char_default_color,
            canvas,
            canvas_center,
            artboards,
            layers: _,
            swatches,
            swatch_groups,
            tint_sources,
            graphic_styles,
            materials,
            char_styles,
            para_styles,
            composite_fonts,
            kinsoku_sets,
            mojikumi_sets,
            text_threads,
            symbols,
            graph_designs,
            saved_guides,
            views,
            saved_selections,
            variables,
            grid,
            raster_effects_ppi,
            images,
            patterns,
            pattern_edit,
            mask_edit,
            symbol_edit,
            next_id: _,
            unknown,
            repeater_styles,
            page_isolate,
            page_knockout,
            spot_use_lab,
            setup,
            paste_remembers_layers,
            metadata,
            raster_effects,
            last_view,
            transparency_grid,
            layers_open,
            color_profiles,
            profile_owners: _,
            export_settings,
            large_canvas,
            extra,
            slices,
            slices_clip_to_artboard,
            print_setup,
            assets,
            svg_scripts,
            svg_source_ids,
            svg_filters,
            puppet,
            new_art,
            dimensions,
            svg_size_in_points,
            connectors,
            retired_artboard_id: _,
            type_measured: _,
            unresolved_fonts: _,
            plugins_evaluated: _,
            opened_artboard: _,
            units_from_file: _,
            text_shown: _,
            index: _,
            checked_templates: _,
            guide_cache: _,
            open_fill_cache: _,
            open_fills_hidden: _,
            inline_cycles: _,
            kept_inline_sizes: _,
            kept_slice_boxes: _,
            mounted_art: _,
            clipping_replacements: _,
            clipping_copies: _,
            numbered_starts: _,
            link_given: _,
            prepared_placed: _,
            editable_read: _,
            placed_preview_keys: _,
            placed_preview_read_limit: _,
            image_preview_read_limit: _,
            placed_reads: _,
            brush_plate,
            dimension_measurement,
        } = self;
        *dimension_measurement == other.dimension_measurement
            && *brush_plate == other.brush_plate
            && *version == other.version
            && *title == other.title
            && *template == other.template
            && *units == other.units
            && *ruler_origin == other.ruler_origin
            && *rulers == other.rulers
            && *artboard_ruler_origins == other.artboard_ruler_origins
            && *color_mode == other.color_mode
            && *normal_char_default_color == other.normal_char_default_color
            && *canvas == other.canvas
            && *canvas_center == other.canvas_center
            && *artboards == other.artboards
            && *swatches == other.swatches
            && *swatch_groups == other.swatch_groups
            && *tint_sources == other.tint_sources
            && *graphic_styles == other.graphic_styles
            && *materials == other.materials
            && *char_styles == other.char_styles
            && *para_styles == other.para_styles
            && *composite_fonts == other.composite_fonts
            && *kinsoku_sets == other.kinsoku_sets
            && *mojikumi_sets == other.mojikumi_sets
            && *text_threads == other.text_threads
            && symbols.len() == other.symbols.len()
            && symbols.iter().zip(&other.symbols).all(|(a, b)| a.name == b.name && Arc::ptr_eq(&a.art, &b.art))
            && graph_designs.len() == other.graph_designs.len()
            && graph_designs.iter().zip(&other.graph_designs).all(|(a, b)| a.name == b.name && Arc::ptr_eq(&a.art, &b.art))
            && *saved_guides == other.saved_guides
            && *views == other.views
            && *saved_selections == other.saved_selections
            && *variables == other.variables
            && *grid == other.grid
            && *raster_effects_ppi == other.raster_effects_ppi
            && *images == other.images
            && patterns.len() == other.patterns.len()
            && patterns.iter().zip(&other.patterns).all(|(a, b)| same_pattern(a, b))
            && match (pattern_edit, &other.pattern_edit) {
                (Some(a), Some(b)) => {
                    a.pattern == b.pattern
                        && a.layer == b.layer
                        && match (&a.original, &b.original) {
                            (Some(a), Some(b)) => same_pattern(a, b),
                            (a, b) => a.is_none() && b.is_none(),
                        }
                }
                (a, b) => a.is_none() && b.is_none(),
            }
            && *mask_edit == other.mask_edit
            && *symbol_edit == other.symbol_edit
            && *unknown == other.unknown
            && *repeater_styles == other.repeater_styles
            && *page_isolate == other.page_isolate
            && *page_knockout == other.page_knockout
            && *spot_use_lab == other.spot_use_lab
            && *setup == other.setup
            && *paste_remembers_layers == other.paste_remembers_layers
            && *metadata == other.metadata
            && *raster_effects == other.raster_effects
            && *last_view == other.last_view
            && *transparency_grid == other.transparency_grid
            && *layers_open == other.layers_open
            && *color_profiles == other.color_profiles
            && *export_settings == other.export_settings
            && *large_canvas == other.large_canvas
            && *extra == other.extra
            && *slices == other.slices
            && *slices_clip_to_artboard == other.slices_clip_to_artboard
            && *print_setup == other.print_setup
            && *assets == other.assets
            && *svg_scripts == other.svg_scripts
            && *svg_source_ids == other.svg_source_ids
            && *svg_filters == other.svg_filters
            && match (puppet, &other.puppet) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
            && *new_art == other.new_art
            && *dimensions == other.dimensions
            && *svg_size_in_points == other.svg_size_in_points
            && *connectors == other.connectors
            && self.same_replaced_placed_art(other)
    }

    /// Is this document, which an edit made from `before`, the same as `before`? Besides what `==`
    /// compares, an ID taken for a new object, a link given to an object again
    /// ([`crate::links::LinksGiven::new_since`]) and art given to a placed file ([`Self::set_placed_art`])
    /// count as changes. Objects and resources that the two versions share are not read, and the first
    /// part that differs ends the comparison.
    pub fn unchanged_since(&self, before: &Self) -> bool {
        self.next_id == before.next_id
            && self.link_given.new_since(&before.link_given).is_empty()
            && self.same_replaced_placed_art(before)
            && *self == *before
    }

    /// The retained ID for this node while its name or custom ID still yields `base`.
    pub fn svg_source_id(&self, node: NodeId, base: &str) -> Option<&str> {
        let index = self.svg_source_ids.binary_search_by_key(&node, |entry| entry.node).ok()?;
        self.svg_source_ids.get(index).filter(|entry| entry.base == base).map(|entry| entry.id.as_str())
    }

    /// Keeps SVG Source's current ID assignments with the document and its Undo snapshot.
    pub fn retain_svg_source_ids(&mut self, ids: Vec<SvgSourceId>) {
        self.svg_source_ids = sorted_svg_source_ids(ids);
    }

    /// Omits removed objects' assignments when writing the native document.
    pub fn prune_svg_source_ids(&mut self) {
        if self.svg_source_ids.is_empty() {
            return;
        }
        let live = self.index_paths(self.svg_source_ids.iter().map(|entry| entry.node));
        if live.len() != self.svg_source_ids.len() {
            self.svg_source_ids.retain(|entry| live.contains_key(&entry.node));
        }
    }

    /// Document Raster Effects Settings › Resolution in ppi, 1 to 2400 (72 when the stored value
    /// isn't a number).
    pub fn raster_ppi(&self) -> f64 {
        Some(self.raster_effects_ppi).filter(|v| v.is_finite()).unwrap_or(72.0).clamp(1.0, 2400.0)
    }

    /// How far from the origin this document's coordinates may lie (points): [`crate::MAX_COORD`] on a
    /// standard canvas, [`crate::MAX_COORD_INFINITE`] on an infinite one.
    pub fn coord_limit(&self) -> f64 {
        self.canvas.coord_limit()
    }

    /// Is `p` finite and within [`Self::coord_limit`] of the origin on both axes?
    pub fn within_limit(&self, p: Point) -> bool {
        let limit = self.coord_limit();
        p.is_finite() && p.x.abs() <= limit && p.y.abs() <= limit
    }

    /// The ruler zero point, or zero on both axes when either stored coordinate is invalid.
    /// Rulers, coordinate fields and guide snapping use the same supported range.
    pub fn ruler_origin_or_zero(&self) -> Point {
        let origin = self.ruler_origin;
        if self.within_limit(origin) { origin } else { Point::ZERO }
    }

    /// Where the rulers measure from with artboard `index` active: [`Self::ruler_origin_or_zero`]
    /// with global rulers; with artboard rulers that artboard's top-left corner moved by its own
    /// offset (the first artboard's when `index` is out of range, the global zero point when the
    /// document has no artboard or the result is out of the supported range).
    pub fn ruler_origin_for(&self, index: usize) -> Point {
        if self.rulers == RulerMode::Global {
            return self.ruler_origin_or_zero();
        }
        let Some(ab) = self.artboards.get(index).or_else(|| self.artboards.first()) else { return self.ruler_origin_or_zero() };
        let corner = Point::new(ab.rect.x0, ab.rect.y0);
        let origin = self.stored_ruler_origin_for(index);
        if self.within_limit(origin) {
            origin
        } else if self.within_limit(corner) {
            corner
        } else {
            Point::ZERO
        }
    }

    /// The zero point the document stores for artboard `index`, also one out of the supported range, where
    /// [`Self::ruler_origin_for`] gives another point.
    pub fn stored_ruler_origin_for(&self, index: usize) -> Point {
        let artboard = if self.rulers == RulerMode::Global { None } else { self.artboards.get(index).or_else(|| self.artboards.first()) };
        let Some(ab) = artboard else { return self.ruler_origin };
        Point::new(ab.rect.x0, ab.rect.y0) + self.artboard_ruler_origins.get(&ab.id).copied().unwrap_or(Vec2::ZERO)
    }

    /// Center of the union of all artboards (or [`Point::ORIGIN`] when there are none).
    pub fn artboards_center(&self) -> Point {
        self.artboards.iter().map(|a| a.rect).reduce(|a, b| a.union(b)).map_or(Point::ORIGIN, |r| r.center())
    }

    /// Sets [`Self::canvas_center`] to the center of all current artboards, and switches to Large
    /// Canvas mode when the union of those artboards exceeds [`crate::DRAWING_AREA_SIDE`].
    pub fn recenter_canvas(&mut self) {
        if let Some(u) = self.artboards.iter().map(|a| a.rect).reduce(|a, b| a.union(b)) {
            self.canvas_center = Some(u.center());
            if !self.canvas.is_infinite() && (u.width() > crate::DRAWING_AREA_SIDE || u.height() > crate::DRAWING_AREA_SIDE) {
                self.large_canvas = true;
            }
        } else {
            self.canvas_center = Some(Point::ORIGIN);
        }
    }

    /// Ensure the document has a fixed canvas center, initializing it from the artboards if unset.
    pub fn ensure_canvas_center(&mut self) {
        if self.canvas_center.is_none() {
            self.recenter_canvas();
        }
    }

    /// A new RGB document with one artboard of `size` and one layer ("Layer 1").
    pub fn new(width: f64, height: f64) -> Self {
        Self::new_with_mode(width, height, ColorMode::Rgb)
    }

    /// [`Document::new`] in colour `mode`, with that mode's default swatches.
    pub fn new_with_mode(width: f64, height: f64, mode: ColorMode) -> Self {
        let (swatches, swatch_groups) = vectorcraft_color::default_swatches(mode.model());
        let mut d = Self {
            version: FORMAT_VERSION,
            title: "Untitled-1".into(),
            template: false,
            units: Unit::Points,
            dimension_measurement: None,
            ruler_origin: Point::ZERO,
            rulers: RulerMode::Artboard,
            artboard_ruler_origins: BTreeMap::new(),
            color_mode: mode,
            normal_char_default_color: None,
            canvas: CanvasKind::Standard,
            canvas_center: Some(Point::new(width / 2.0, height / 2.0)),
            artboards: vec![Artboard {
                id: 1,
                name: "Artboard 1".into(),
                rect: Rect::new(0.0, 0.0, width, height),
                locked: false,
                show_center_mark: false,
                show_cross_hairs: false,
                show_video_safe_areas: false,
                video_ruler_pixel_aspect_ratio: 1.0,
                color: None,
                guide_label: None,
            }],
            layers: vec![],
            swatches: swatches.into(),
            swatch_groups: swatch_groups.into(),
            tint_sources: Default::default(),
            graphic_styles: default_graphic_styles(mode).into(),
            materials: Vec::new().into(),
            char_styles: Default::default(),
            para_styles: Default::default(),
            composite_fonts: Default::default(),
            kinsoku_sets: Default::default(),
            mojikumi_sets: Default::default(),
            text_threads: vec![],
            symbols: vec![],
            graph_designs: vec![],
            saved_guides: vec![],
            views: vec![],
            saved_selections: Default::default(),
            variables: Default::default(),
            grid: GridPrefs::default(),
            raster_effects_ppi: 72.0,
            images: BTreeMap::new(),
            patterns: vec![],
            pattern_edit: None,
            mask_edit: None,
            symbol_edit: None,
            next_id: 1,
            unknown: Default::default(),
            repeater_styles: Default::default(),
            page_isolate: false,
            page_knockout: false,
            spot_use_lab: true,
            setup: DocSetup::default(),
            paste_remembers_layers: false,
            metadata: DocMetadata::default(),
            raster_effects: RasterEffectsSettings::default(),
            last_view: None,
            transparency_grid: None,
            layers_open: None,
            color_profiles: ColorProfiles::default(),
            profile_owners: Default::default(),
            export_settings: Default::default(),
            large_canvas: width > crate::DRAWING_AREA_SIDE || height > crate::DRAWING_AREA_SIDE,
            extra: Default::default(),
            slices: vec![],
            slices_clip_to_artboard: true,
            print_setup: None,
            assets: vec![],
            svg_scripts: vec![],
            svg_source_ids: Default::default(),
            svg_filters: vec![],
            puppet: None,
            new_art: Default::default(),
            dimensions: false,
            svg_size_in_points: false,
            connectors: false,
            retired_artboard_id: Default::default(),
            type_measured: Default::default(),
            unresolved_fonts: Default::default(),
            plugins_evaluated: Default::default(),
            opened_artboard: None,
            units_from_file: false,
            text_shown: BTreeMap::new(),
            index: Default::default(),
            checked_templates: Default::default(),
            guide_cache: Default::default(),
            open_fill_cache: Default::default(),
            open_fills_hidden: false,
            inline_cycles: Default::default(),
            kept_inline_sizes: Default::default(),
            kept_slice_boxes: Default::default(),
            mounted_art: vec![],
            clipping_replacements: vec![],
            clipping_copies: vec![],
            numbered_starts: vec![],
            link_given: Default::default(),
            prepared_placed: Default::default(),
            editable_read: None,
            placed_preview_keys: Default::default(),
            placed_preview_read_limit: Default::default(),
            image_preview_read_limit: Default::default(),
            placed_reads: Default::default(),
            brush_plate: None,
        };
        let id = d.alloc_id();
        d.layers.push(Arc::new(Node::layer(id, "Layer 1", LayerColor::Preset(0))));
        d
    }

    /// Allocate a fresh node id.
    pub fn alloc_id(&mut self) -> NodeId {
        let id = NodeId(self.next_id);
        // Never reached from a counter [`Self::fix_next_id`] has seen (it stays under
        // [`MAX_NEXT_ID`]); saturating so that no counter can overflow.
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Gives `n`, a copy of an object, a fresh id, not those inside it. A copy that links to a file has
    /// a new link ([`Self::link_given`]).
    pub fn set_fresh_id(&mut self, n: &mut Node) {
        n.id = self.alloc_id();
        // Only art with the id 0 uses the flags.
        if let Some(extras) = n.extras_if_any() {
            (extras.clip_apart, extras.solid_art) = (false, false);
        }
        let linked = match &n.kind {
            NodeKind::Image(im) => im.link.is_some(),
            NodeKind::PlacedDocument(_) => true,
            _ => false,
        };
        if linked {
            self.link_given.set(n.id, crate::links::LinkGiven::new());
        }
    }

    pub fn peek_next_id(&self) -> u64 {
        self.next_id
    }

    /// How many ids are left to give out.
    pub fn ids_left(&self) -> u64 {
        MAX_NEXT_ID.saturating_sub(self.next_id)
    }

    /// Makes the next id at least `id`, so ids below it are not given out again.
    pub fn raise_next_id(&mut self, id: u64) {
        self.next_id = self.next_id.max(id);
    }

    /// Makes the next id at most `id`, what [`Self::peek_next_id`] gave before art was made that is
    /// now dropped, so the ids of that art are given out again. Art that is kept must not have them.
    pub fn take_back_ids(&mut self, id: u64) {
        self.next_id = self.next_id.min(id);
    }

    /// Ensure `next_id` is above every id in the tree (after deserializing foreign data), then give
    /// the objects whose id is missing or already taken a new one, so each stored object has an id
    /// of its own. The objects in the layer tree keep theirs before the art outside it
    /// (opacity-mask art, symbols, graph designs and patterns), and the document's own objects before
    /// the art of placed documents that a file saved for an older version holds as groups.
    pub fn fix_next_id(&mut self) {
        // Ids from [`MAX_NEXT_ID`] up (a damaged or hand-made file: #1718) are left out, as is a
        // counter up there: new ids start under them and never reach them, where counting on from
        // the largest would run out and hand out ids the document already uses.
        let mut max = 0;
        let mut see = |id: u64| {
            if id < MAX_NEXT_ID {
                max = max.max(id);
            }
        };
        let mut has_art_outside_layers = false;
        let mut layer_ids = vec![];
        self.visit_stored(|n, place| {
            see(n.id.0);
            if place.in_layers() {
                layer_ids.push(n.id.0);
            } else {
                has_art_outside_layers = true;
            }
        });
        self.slices.iter().for_each(|s| see(s.id.0));
        self.saved_guides.iter().filter_map(|g| g.id).for_each(|id| see(id.0));
        self.assets.iter().for_each(|a| see(a.id));
        let counter = Some(self.next_id).filter(|n| *n <= MAX_NEXT_ID).unwrap_or(0);
        self.next_id = counter.max(max.saturating_add(1));
        // With no other stored artwork and a different ID on every layer object there is nothing to
        // repair, so avoid visiting every object again.
        let mut repeated = || {
            layer_ids.sort_unstable();
            layer_ids.first() == Some(&0) || layer_ids.windows(2).any(|ids| ids[0] == ids[1])
        };
        if has_art_outside_layers || repeated() {
            self.renumber_stored_duplicates();
        }
    }

    /// Find a node anywhere in the tree. With the lookup cache built, the node comes from the place the cache has for
    /// it, read once and without copying its index path; otherwise, and when that place no longer holds it, as
    /// [`Document::index_path`] finds it.
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        if let Some(n) = self.index.get().and_then(|cached| cached.node_in(&self.layers, id).or_else(|| cached.added_node_in(&self.layers, id))) {
            crate::id_index::note_path_lookup();
            return Some(n);
        }
        self.index_path(id).and_then(|p| self.node_at(&p))
    }

    /// [`Document::node`] without building the lookup cache when there is none: for a look at a
    /// document kept in the undo history ([`Document::drop_lookup_cache`]).
    pub fn node_uncached(&self, id: NodeId) -> Option<&Node> {
        match self.index.is_built() {
            true => self.node(id),
            false => self.walk_index_path(id).and_then(|p| self.node_at(&p)),
        }
    }

    /// Let go of the lookup cache ([`id_index`]), as a document kept in the undo history does: a
    /// table per step would add up. Lookups still work; the first one builds the cache again.
    pub fn drop_lookup_cache(&self) {
        self.index.clear();
    }

    /// Whether the lookup cache ([`id_index`]) is built (see [`Document::drop_lookup_cache`]).
    pub fn has_lookup_cache(&self) -> bool {
        self.index.is_built()
    }

    /// Index path from the top-level layer list to `id` (e.g. `[0, 3, 1]`): the first place in
    /// tree order where `id` appears.
    pub fn index_path(&self, id: NodeId) -> Option<Vec<usize>> {
        crate::id_index::note_path_lookup();
        // No cache yet: build it, and answer from it (an id it doesn't have is not in the tree; one
        // that appears more than once is walked to, as below).
        let Some(cached) = self.index.get() else {
            let fresh = self.index.rebuild(&self.layers);
            return match fresh.get(&id) {
                Some(Some(p)) => Some(p),
                _ if fresh.contains_key(&id) => self.walk_index_path(id),
                _ => None,
            };
        };
        // The cached path, while the node there still has the id ([`id_index`]).
        match cached.get(&id) {
            Some(Some(p)) if self.node_at(&p).is_some_and(|n| n.id == id) => return Some(p),
            Some(None) => return self.walk_index_path(id),
            _ => {}
        }
        let stale = cached.contains_key(&id);
        // An id the table doesn't have, at the path an earlier walk found for it, while the node
        // there still has the id.
        if !stale
            && let Some(p) = cached.added(&id)
            && self.node_at(&p).is_some_and(|n| n.id == id)
        {
            return Some(p);
        }
        // A stale path (the tree changed) or an id the cache doesn't have (deleted or added
        // since): walk, and rebuild now and then.
        let found = self.walk_index_path(id);
        if !stale && let Some(p) = &found {
            cached.note_added(id, p);
        }
        if (stale || found.is_some()) && self.index.missed() {
            self.index.rebuild(&self.layers);
        }
        found
    }

    /// [`Document::index_path`] by walking the tree.
    pub(crate) fn walk_index_path(&self, id: NodeId) -> Option<Vec<usize>> {
        fn find(nodes: &[Arc<Node>], id: NodeId, path: &mut Vec<usize>) -> bool {
            for (i, n) in nodes.iter().enumerate() {
                path.push(i);
                if n.id == id {
                    return true;
                }
                if let Some(ch) = n.children()
                    && find(ch, id, path)
                {
                    return true;
                }
                path.pop();
            }
            false
        }
        crate::id_index::note_tree_walk();
        let mut p = vec![];
        find(&self.layers, id, &mut p).then_some(p)
    }

    /// [`Document::index_path`] of every id in `ids` that is in the tree, in one walk of it: an
    /// edit of many objects looks them all up for the cost of one search instead of one each. Like
    /// `index_path`, an id that appears twice maps to its first place in tree order.
    pub fn index_paths(&self, ids: impl IntoIterator<Item = NodeId>) -> IdMap<Vec<usize>> {
        fn walk(nodes: &[Arc<Node>], want: &IdSet, path: &mut Vec<usize>, out: &mut IdMap<Vec<usize>>) -> bool {
            for (i, n) in nodes.iter().enumerate() {
                path.push(i);
                if want.contains(&n.id) && !out.contains_key(&n.id) {
                    out.insert(n.id, path.clone());
                    if out.len() == want.len() {
                        return true;
                    }
                }
                if let Some(ch) = n.children()
                    && walk(ch, want, path, out)
                {
                    return true;
                }
                path.pop();
            }
            false
        }
        let mut want: IdSet = ids.into_iter().collect();
        let mut out = IdMap::with_capacity_and_hasher(want.len(), Default::default());
        // Cached paths that still check out ([`id_index`]); the rest take one walk. For a good
        // share of the document, one walk is quicker than checking each cached path.
        if let Some(cache) = self.index.get().filter(|c| want.len().saturating_mul(8) < c.len()) {
            want.retain(|id| match self.cached_path(&cache, *id) {
                Some(p) => {
                    out.insert(*id, p);
                    false
                }
                None => true,
            });
        }
        if !want.is_empty() {
            crate::id_index::note_tree_walk();
            let mut rest = IdMap::with_capacity_and_hasher(want.len(), Default::default());
            walk(&self.layers, &want, &mut Vec::new(), &mut rest);
            // The cache keeps the paths of found ids it doesn't have, for the next lookup.
            if let Some(cache) = self.index.get().filter(|_| rest.len() <= crate::id_index::ADDED_PATHS) {
                rest.iter().for_each(|(id, p)| cache.note_added(*id, p));
            }
            if out.is_empty() {
                return rest;
            }
            out.extend(rest);
        }
        out
    }

    /// The path the lookup cache `cache` has for `id`, while the node there has the id: the table's
    /// path, or for an id the table doesn't have, the path an earlier walk found ([`id_index`]).
    fn cached_path(&self, cache: &crate::id_index::Paths, id: NodeId) -> Option<Vec<usize>> {
        let p = match cache.get(&id) {
            Some(p) => p?,
            None => cache.added(&id)?,
        };
        self.node_at(&p).is_some_and(|n| n.id == id).then_some(p)
    }

    /// Every node whose id is in `ids`, in tree order (the order of [`Document::walk`]): unlike
    /// [`Document::index_paths`], an id that appears more than once (a damaged file) gives every
    /// node that has it. When the cache ([`id_index`]) holds each id once, at a path that still
    /// checks out, the nodes are found along those paths; otherwise one walk of the tree finds
    /// them. As for every cached lookup, a second node given an existing id after the cache was
    /// built is not found while the first one's cached path checks out (see [`id_index`]).
    pub fn nodes_in_order(&self, ids: impl IntoIterator<Item = NodeId>) -> Vec<&Node> {
        let want: IdSet = ids.into_iter().collect();
        // As in `index_paths`, one walk is quicker than checking the cached paths of a good share
        // of the document.
        let cache = self.index.get().filter(|c| want.len().saturating_mul(8) < c.len());
        if let Some(cache) = &cache {
            let mut paths = Vec::with_capacity(want.len());
            let cached = want.iter().all(|id| match cache.get(id) {
                Some(Some(p)) if self.node_at(&p).is_some_and(|n| n.id == *id) => {
                    paths.push(p);
                    true
                }
                _ => false,
            });
            if cached {
                // A node's path sorts after the paths of the nodes before it in tree order, its
                // ancestors included.
                paths.sort_unstable();
                return paths.iter().filter_map(|p| self.node_at(p)).collect();
            }
        }
        let mut out = Vec::new();
        if !want.is_empty() {
            crate::id_index::note_tree_walk();
            self.walk(|n| {
                if want.contains(&n.id) {
                    out.push(n);
                }
            });
            // Found ids the table doesn't have count toward a rebuild for later ordered lookups.
            if cache.is_some_and(|cache| out.iter().any(|n| !cache.contains_key(&n.id))) && self.index.missed() {
                self.index.rebuild(&self.layers);
            }
        }
        out
    }

    /// The nodes of the ids in `ids` that are in the tree, in no set order, each as
    /// [`Document::node`] finds it: for many ids of which some or all may be gone. The lookup cache
    /// ([`id_index`]), which this builds when there is none, answers for the ids it places, and one
    /// walk of the tree looks for all the others, however many are missing. Give each id once: how
    /// often the node of a repeated one comes is not set.
    pub fn nodes_present(&self, ids: impl IntoIterator<Item = NodeId>) -> Vec<&Node> {
        let mut ids = ids.into_iter().peekable();
        let mut out = Vec::new();
        if ids.peek().is_none() {
            return out;
        }
        let built = self.index.get();
        let fresh = built.is_none();
        let cache = built.unwrap_or_else(|| self.index.rebuild(&self.layers));
        let mut rest = IdSet::default();
        for id in ids {
            crate::id_index::note_path_lookup();
            let placed = cache.node_in(&self.layers, id).or_else(|| cache.added_node_in(&self.layers, id));
            match placed.or_else(|| self.node_at(&self.cached_path(&cache, id)?)) {
                Some(n) => out.push(n),
                // A cache built from this tree has every id in it.
                None if fresh && !cache.contains_key(&id) => {}
                None => {
                    rest.insert(id);
                }
            }
        }
        if rest.is_empty() {
            return out;
        }
        let found = self.index_paths(rest.iter().copied());
        out.extend(found.values().filter_map(|p| self.node_at(p)));
        // The walk counts toward a rebuild as the one of `index_path` does: for an id whose place in the
        // table is stale, and for a found one that the table doesn't have.
        let missed = |id: &NodeId| cache.entry(id).map_or_else(|| found.contains_key(id), |entry| entry.is_some());
        if rest.iter().any(missed) && self.index.missed() {
            self.index.rebuild(&self.layers);
        }
        out
    }

    /// The node at index path `path` (as [`Document::index_path`] gives it).
    pub fn node_at(&self, path: &[usize]) -> Option<&Node> {
        self.node_arc_at(path).map(Arc::as_ref)
    }

    /// The node `id` as the document holds it. Pointer identity tracks copy-on-write edits.
    pub fn node_arc(&self, id: NodeId) -> Option<&Arc<Node>> {
        self.node_arc_at(&self.index_path(id)?)
    }

    fn node_arc_at(&self, path: &[usize]) -> Option<&Arc<Node>> {
        let (first, rest) = path.split_first()?;
        let mut cur = self.layers.get(*first)?;
        for &i in rest {
            cur = cur.children()?.get(i)?;
        }
        Some(cur)
    }

    /// Mutable access to the node at index path `path`; clones the Arc path (copy-on-write), as
    /// [`Document::node_mut`] does.
    pub fn node_mut_at(&mut self, path: &[usize]) -> Option<&mut Node> {
        let (first, rest) = path.split_first()?;
        let mut cur: &mut Arc<Node> = self.layers.get_mut(*first)?;
        for &i in rest {
            cur = Arc::make_mut(cur).children_mut()?.get_mut(i)?;
        }
        Some(Arc::make_mut(cur))
    }

    /// [`Document::ancestry`] of the node at index path `path`.
    pub fn ancestry_at(&self, path: &[usize]) -> Option<Vec<NodeId>> {
        let mut out = Vec::with_capacity(path.len());
        let mut nodes = &self.layers;
        for &i in path {
            let n = nodes.get(i)?;
            out.push(n.id);
            if let Some(ch) = n.children() {
                nodes = ch;
            }
        }
        Some(out)
    }

    /// Ids from the top-level layer down to `id` inclusive.
    pub fn ancestry(&self, id: NodeId) -> Option<Vec<NodeId>> {
        let path = self.index_path(id)?;
        let mut out = Vec::with_capacity(path.len());
        let mut nodes = &self.layers;
        for &i in &path {
            let n = &nodes[i];
            out.push(n.id);
            if let Some(ch) = n.children() {
                nodes = ch;
            }
        }
        Some(out)
    }

    /// The outermost compound path or compound shape containing `n`, whose appearance draws it.
    /// Returns `n` itself when it is outside any compound.
    pub fn appearance_owner<'a>(&'a self, n: &'a Node) -> &'a Node {
        let Some(up) = self.ancestry(n.id) else { return n };
        up.iter().filter_map(|id| self.node(*id)).find(|p| p.id != n.id && owns_members_appearance(p)).unwrap_or(n)
    }

    /// The node that holds `id`: `None` for a top-level layer and for an id that is not in the tree. The lookup cache
    /// answers without copying the index path, as in [`Document::node`].
    pub fn parent_of(&self, id: NodeId) -> Option<NodeId> {
        if let Some(parent) = self.index.get().and_then(|cached| cached.parent_in(&self.layers, id)) {
            crate::id_index::note_path_lookup();
            return parent;
        }
        let a = self.ancestry(id)?;
        (a.len() >= 2).then(|| a[a.len() - 2])
    }

    /// The top-level layer that contains `id`.
    pub fn layer_of(&self, id: NodeId) -> Option<NodeId> {
        self.ancestry(id).and_then(|a| a.first().copied())
    }

    /// Mutable access to a node; clones the Arc path (copy-on-write).
    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        let path = self.index_path(id)?;
        let mut cur: &mut Arc<Node> = &mut self.layers[path[0]];
        for &i in &path[1..] {
            cur = &mut Arc::make_mut(cur).children_mut()?[i];
        }
        Some(Arc::make_mut(cur))
    }

    /// Children list of a container (or the top-level layer list for `None`).
    pub fn children_mut(&mut self, parent: Option<NodeId>) -> Result<&mut Vec<Arc<Node>>, DocError> {
        match parent {
            None => Ok(&mut self.layers),
            Some(p) => self.node_mut(p).ok_or(DocError::NoNode(p))?.children_mut().ok_or(DocError::NotContainer(p)),
        }
    }

    pub fn children(&self, parent: Option<NodeId>) -> Option<&Vec<Arc<Node>>> {
        match parent {
            None => Some(&self.layers),
            Some(p) => self.node(p)?.children(),
        }
    }

    /// Insert `node` into `parent` at `index` (clamped; `usize::MAX` = top). In a layer, art goes
    /// below the layer's ruler guides and a ruler guide among them ([`Node::insert_index`]). A
    /// node that is or holds a dimension (a pasted one) sets [`Document::dimensions`].
    pub fn insert(&mut self, parent: Option<NodeId>, index: usize, node: Node) -> Result<NodeId, DocError> {
        let id = node.id;
        self.check_ruler_guide_place(&node, parent)?;
        let index = if parent.and_then(|p| self.node(p)).is_some_and(|n| matches!(&n.kind, NodeKind::Repeat(r) if r.boundary().is_some())) {
            index.min(self.children(parent).map_or(0, |c| c.len().saturating_sub(1)))
        } else {
            index
        };
        let node = Arc::new(node);
        let ch = self.children_mut(parent)?;
        let i = Node::insert_index(ch, index, &node);
        ch.insert(i, node.clone());
        self.note_links(&node);
        Ok(id)
    }

    /// Sets [`Document::dimensions`] and [`Document::connectors`] when `node`, which goes into the
    /// document, is or holds one, so edits keep it up to date.
    pub fn note_links(&mut self, node: &Node) {
        fn holds_dimension(n: &Node) -> bool {
            n.extras().dimension.is_some() || n.children().into_iter().flatten().any(|c| holds_dimension(c))
        }
        fn holds_connector(n: &Node) -> bool {
            n.extras().connector.is_some() || n.children().into_iter().flatten().any(|c| holds_connector(c))
        }
        self.dimensions = self.dimensions || holds_dimension(node);
        self.connectors = self.connectors || holds_connector(node);
    }

    /// Remove a node and return it.
    pub fn remove(&mut self, id: NodeId) -> Result<Arc<Node>, DocError> {
        let path = self.index_path(id).ok_or(DocError::NoNode(id))?;
        self.remove_at(id, &path, false)
    }

    /// Remove the node at `path`, the index path [`Document::index_path`] gave for `id`, and return it.
    fn remove_at(&mut self, id: NodeId, path: &[usize], keeps_compound_member: bool) -> Result<Arc<Node>, DocError> {
        let (&idx, up) = path.split_last().ok_or(DocError::NoNode(id))?;
        if self.removes_repeater_boundary(up, &[(idx, 0)], |_| keeps_compound_member) {
            return Err(DocError::Invalid("release the Repeater before removing its boundary".into()));
        }
        let ch = self.children_at(up).ok_or(DocError::NoNode(id))?;
        if idx >= ch.len() {
            return Err(DocError::NoNode(id));
        }
        Ok(ch.remove(idx))
    }

    /// Move a node to `parent` at `index` (index measured after removal), clamped as
    /// [`Document::insert`] clamps it.
    pub fn move_node(&mut self, id: NodeId, parent: Option<NodeId>, index: usize) -> Result<(), DocError> {
        if let Some(p) = parent
            && self.ancestry(p).is_some_and(|a| a.contains(&id))
        {
            return Err(DocError::Invalid("cannot move an object into itself".into()));
        }
        let path = self.index_path(id).ok_or(DocError::NoNode(id))?;
        if let Some(n) = self.node_at(&path) {
            self.check_ruler_guide_place(n, parent)?;
        }
        let same_parent = parent.is_some() && parent == path.split_last().and_then(|(_, up)| self.node_at(up)).map(|n| n.id);
        let n = self.remove_at(id, &path, same_parent)?;
        let index = if parent.and_then(|p| self.node(p)).is_some_and(|n| matches!(&n.kind, NodeKind::Repeat(r) if r.boundary().is_some())) {
            index.min(self.children(parent).map_or(0, |c| c.len().saturating_sub(1)))
        } else {
            index
        };
        let ch = self.children_mut(parent)?;
        let i = Node::insert_index(ch, index, &n);
        ch.insert(i, n);
        Ok(())
    }

    /// An error when `n` is a ruler guide and `parent` is not a layer or sublayer: a ruler guide is
    /// always a direct child of one ([`NodeKind::RulerGuide`]).
    fn check_ruler_guide_place(&self, n: &Node, parent: Option<NodeId>) -> Result<(), DocError> {
        if n.is_ruler_guide() && !parent.and_then(|p| self.node(p)).is_some_and(Node::is_layer) {
            return Err(DocError::Invalid("a ruler guide goes only directly in a layer or sublayer".into()));
        }
        Ok(())
    }

    /// Position of `id` within its parent: (parent, index, sibling count).
    pub fn position(&self, id: NodeId) -> Option<(Option<NodeId>, usize, usize)> {
        let path = self.index_path(id)?;
        let (&idx, up) = path.split_last()?;
        let (parent, n) = match up {
            [] => (None, self.layers.len()),
            _ => {
                let parent = self.node_at(up)?;
                (Some(parent.id), parent.children()?.len())
            }
        };
        Some((parent, idx, n))
    }

    /// Remove the nodes `ids` names and return them in the order of `ids`, in one pass over the
    /// children of each parent. Each id is listed once and none lies inside another listed node, as
    /// in a list of top-level objects. For an id that is not in the tree, is listed twice or lies
    /// inside another listed node, it fails with `NoNode` and leaves the document as it was.
    ///
    /// The lookup cache ([`id_index`]) is kept, with the listed nodes taken out of it, while it has
    /// each listed node where it is, until the nodes removed since it was built are half its
    /// entries; otherwise it is cleared.
    pub fn remove_many(&mut self, ids: &[NodeId]) -> Result<Vec<Arc<Node>>, DocError> {
        let places = self.places(ids, true, |_| false)?;
        // Each listed node's place in the cache's table, while the cache has it where it is.
        let gone = self.index.get().and_then(|cache| {
            let listed = places.iter().flat_map(|(up, kids)| kids.iter().map(move |&(i, k)| (up, i, k)));
            listed
                .map(|(up, i, k)| {
                    let id = ids.get(k)?;
                    let path = cache.get(id)??;
                    (path.split_last() == Some((&i, up.as_slice()))).then(|| cache.table_place(id)).flatten()
                })
                .collect::<Option<Vec<_>>>()
        });
        let removed = self.take(places, ids.len())?;
        // The removed nodes, as the cache counts them (ruler guides included), up to `limit`.
        let count = |limit: usize| {
            let mut n = 0usize;
            let mut each = |_: &Node| {
                n += 1;
                if n >= limit { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
            };
            let _ = removed.iter().try_for_each(|r| r.try_walk(&mut each));
            n
        };
        match gone {
            Some(gone) if !self.index.removed(count) => self.index.take_out(&gone),
            _ => self.index.clear(),
        }
        Ok(removed)
    }

    /// Remove the nodes `ids` names, as [`Document::remove_many`] does, and put the node that `make`
    /// builds from them (in the order of `ids`) in the parent of the last of them, at that node's
    /// index less the number of listed nodes below it there. Returns the new node's id. A clipping
    /// path wrapped alone is recorded in [`Self::clipping_replacements`] as replaced by a new node
    /// that has a shape to clip by.
    ///
    /// It fails and leaves the document as it was when that takes the last source a Template
    /// Repeater around the listed nodes can place ([`crate::RepeatSpec::has_template_source`]).
    pub fn wrap(&mut self, ids: &[NodeId], make: impl FnOnce(Vec<Arc<Node>>) -> Node) -> Result<NodeId, DocError> {
        let places = self.places(ids, false, |_| false)?;
        let last = ids.len().checked_sub(1);
        let found = places.iter().find_map(|(up, kids)| kids.iter().find(|(_, k)| Some(*k) == last).map(|(i, _)| (up.clone(), *i)));
        let Some((up, i)) = found else { return Err(DocError::Invalid("nothing to wrap".into())) };
        // The replacement can keep a compound boundary valid only in its destination.
        if places.iter().any(|(parent, kids)| self.removes_repeater_boundary(parent, kids, |k| Some(k) == last)) {
            return Err(DocError::Invalid("release the Repeater before removing its boundary".into()));
        }
        let needs_path = places.get(&up).is_some_and(|kids| self.removes_repeater_boundary(&up, kids, |_| false));
        // The parent and each node it is in move down by the listed nodes before them.
        let below = |parent: &[usize], index: usize| places.get(parent).map_or(0, |kids| kids.partition_point(|(j, _)| *j < index));
        let to: Vec<usize> = up.iter().enumerate().map(|(l, &j)| j.saturating_sub(below(&up[..l], j))).collect();
        let at = i.saturating_sub(below(&up, i));
        let mask = self.node_at(&up).and_then(Node::clipping_path).map(|n| n.id).filter(|mask| ids == [*mask]);
        let before = self.before_losing_sources(places.keys().map(Vec::as_slice));
        let node = if needs_path {
            // Build from the original nodes before mutating the tree so a refused replacement is atomic.
            let mut inputs = vec![None; ids.len()];
            for (parent, kids) in &places {
                let children = if parent.is_empty() { Some(&self.layers) } else { self.node_at(parent).and_then(Node::children) };
                let children = children.ok_or(DocError::NoNode(ids[0]))?;
                for &(i, k) in kids {
                    inputs[k] = children.get(i).cloned();
                }
            }
            let inputs = inputs.into_iter().collect::<Option<Vec<_>>>().ok_or(DocError::NoNode(ids[0]))?;
            let node = make(inputs);
            if node.path_data().is_none() {
                return Err(DocError::Invalid("release the Repeater before removing its boundary".into()));
            }
            self.take(places, ids.len())?;
            node
        } else {
            make(self.take(places, ids.len())?)
        };
        let id = node.id;
        if let Some(mask) = mask.filter(|_| takes_clipping_role(&node)) {
            self.clipping_replacements.push((mask, id));
        }
        let children = self.children_at(&to).ok_or_else(|| DocError::Invalid("the container of the listed objects is gone".into()))?;
        let at = at.min(children.len());
        children.insert(at, Arc::new(node));
        self.index.clear();
        self.refuse_lost_sources(before)?;
        Ok(id)
    }

    /// Run `edit`, which takes the nodes `ids` names from where they are, under the rule of
    /// [`Document::wrap`]: when that takes the last source a Template Repeater around them can place,
    /// it fails and the document is as it was before `edit`. An error of `edit` is returned as it is,
    /// with what `edit` changed left in place.
    pub fn keep_template_sources<T, E: From<DocError>>(&mut self, ids: &[NodeId], edit: impl FnOnce(&mut Self) -> Result<T, E>) -> Result<T, E> {
        let paths = self.index_paths(ids.iter().copied());
        let before = self.before_losing_sources(paths.values().filter_map(|path| path.split_last()).map(|(_, up)| up));
        let made = edit(self)?;
        self.refuse_lost_sources(before)?;
        Ok(made)
    }

    /// The Template Repeaters at or above the index paths `parents` that have a source to place, with
    /// a copy of the document. `None` when there are none.
    fn before_losing_sources<'a>(&self, parents: impl Iterator<Item = &'a [usize]>) -> Option<(Vec<NodeId>, Self)> {
        let templates = self.templates_with_source(parents);
        (!templates.is_empty()).then(|| (templates, self.clone()))
    }

    /// Fail and restore the document of `before` ([`Self::before_losing_sources`]) when one of its
    /// Template Repeaters has no source to place now. Otherwise note them for
    /// [`Self::recheck_template_sources`].
    fn refuse_lost_sources(&mut self, before: Option<(Vec<NodeId>, Self)>) -> Result<(), DocError> {
        let Some((templates, before)) = before else { return Ok(()) };
        if let Err(e) = self.templates_keep_source(&templates) {
            *self = before;
            return Err(e);
        }
        self.checked_templates.0.extend(templates);
        Ok(())
    }

    /// Forget the Template Repeaters that earlier edits checked, before an edit that ends with
    /// [`Self::recheck_template_sources`].
    pub fn clear_checked_templates(&mut self) {
        self.checked_templates.0.clear();
    }

    /// Fail when a Template Repeater that [`Self::wrap`] or [`Self::keep_template_sources`] checked
    /// since [`Self::clear_checked_templates`] has no source to place now. Their own check measures
    /// live art as it was generated before the edit. This one is for after that art is generated
    /// again, which can empty or remove a source, as when a Shaper Group has lost its last original
    /// shape. The document stays as it is.
    pub fn recheck_template_sources(&self) -> Result<(), DocError> {
        if self.checked_templates.0.is_empty() {
            return Ok(());
        }
        self.templates_keep_source(&self.checked_templates.0)
    }

    /// The Template Repeaters at or above the index paths `parents` that have a source to place.
    fn templates_with_source<'a>(&self, parents: impl Iterator<Item = &'a [usize]>) -> Vec<NodeId> {
        let mut around = BTreeMap::new();
        for up in parents {
            let mut nodes = &self.layers;
            for &i in up {
                let Some(node) = nodes.get(i) else { break };
                if let NodeKind::Repeat(spec) = &node.kind
                    && spec.template_layout()
                {
                    around.insert(node.id, spec);
                }
                let Some(children) = node.children() else { break };
                nodes = children;
            }
        }
        let symbols = self.symbol_boxes();
        around.into_iter().filter(|(_, spec)| spec.has_template_source(&symbols)).map(|(id, _)| id).collect()
    }

    /// Fail when one of `ids` is a Template Repeater with no source to place. A Repeater that is gone
    /// or has another geometry now passes.
    fn templates_keep_source(&self, ids: &[NodeId]) -> Result<(), DocError> {
        let symbols = self.symbol_boxes();
        let lost = |id: &NodeId| match self.node(*id).map(|n| &n.kind) {
            Some(NodeKind::Repeat(spec)) => spec.template_layout() && !spec.has_template_source(&symbols),
            _ => false,
        };
        if ids.iter().any(lost) {
            return Err(DocError::Invalid("the Template Repeater around these objects needs a named source with positive width and height".into()));
        }
        Ok(())
    }

    /// Put each list of nodes in `items` directly above its anchor (`replace`: in its place), in
    /// list order, in one pass over the children of each parent. Each anchor is listed once and none
    /// lies inside another. For an anchor that is not in the tree, is listed twice or lies inside
    /// another listed anchor, it fails with `NoNode` and leaves the document as it was. A clipping
    /// path replaced by one node that has a shape to clip by, in a clip that keeps other members, is
    /// recorded in [`Self::clipping_replacements`].
    pub fn insert_beside(&mut self, items: Vec<(NodeId, Vec<Node>)>, replace: bool) -> Result<(), DocError> {
        let anchors: Vec<NodeId> = items.iter().map(|(id, _)| *id).collect();
        let places = self.places(&anchors, true, |k| !replace || items[k].1.iter().any(|n| n.path_data().is_some()))?;
        let mut lists: Vec<Vec<Node>> = items.into_iter().map(|(_, nodes)| nodes).collect();
        let listed: std::collections::HashSet<NodeId> = anchors.iter().copied().collect();
        let mut replaced = vec![];
        for (up, kids) in places.iter().filter(|_| replace) {
            let Some(clip) = self.node_at(up) else { continue };
            let Some(mask) = clip.clipping_path_index() else { continue };
            let removed = kids.iter().filter(|(_, k)| lists[*k].is_empty()).count();
            // With all the art removed beside the path, what replaces it would clip nothing.
            if let Some((_, k)) = kids.iter().find(|(i, _)| *i == mask)
                && let [new] = lists[*k].as_slice()
                && clip.children().is_some_and(|c| c.len() > removed + 1)
                && !listed.contains(&new.id)
                && takes_clipping_role(new)
            {
                replaced.push((anchors[*k], new.id));
            }
        }
        self.edit_children(places, |k, anchor, children| {
            if !replace {
                children.push(anchor);
            }
            let nodes = lists.get_mut(k).map(std::mem::take).unwrap_or_default();
            children.extend(nodes.into_iter().map(Arc::new));
        })?;
        self.clipping_replacements.append(&mut replaced);
        self.index.clear();
        Ok(())
    }

    /// Put each list of nodes in `items` directly below its anchor, in list order, in one pass over
    /// the children of each parent. It fails as [`Document::insert_beside`] does, except that
    /// a Repeater boundary is allowed: insertion below keeps that boundary last.
    pub fn insert_below(&mut self, items: Vec<(NodeId, Vec<Node>)>) -> Result<(), DocError> {
        let anchors: Vec<NodeId> = items.iter().map(|(id, _)| *id).collect();
        let places = self.places(&anchors, false, |_| true)?;
        let mut lists: Vec<Vec<Node>> = items.into_iter().map(|(_, nodes)| nodes).collect();
        self.edit_children(places, |k, anchor, children| {
            let nodes = lists.get_mut(k).map(std::mem::take).unwrap_or_default();
            children.extend(nodes.into_iter().map(Arc::new));
            children.push(anchor);
        })?;
        self.index.clear();
        Ok(())
    }

    /// Where each of `ids` is ([`Places`]). Fails with `NoNode` for an id that is not in the tree,
    /// is listed twice or lies inside another listed node. With `protect_boundary`, also
    /// refuse removing the boundary or its last path unless `keeps_compound_member` says the
    /// operation retains or replaces a compound member there.
    fn places(&self, ids: &[NodeId], protect_boundary: bool, keeps_compound_member: impl Fn(usize) -> bool) -> Result<Places, DocError> {
        let paths = self.index_paths(ids.iter().copied());
        let mut places = Places::new();
        for (k, id) in ids.iter().enumerate() {
            let (&i, up) = paths.get(id).and_then(|p| p.split_last()).ok_or(DocError::NoNode(*id))?;
            match places.get_mut(up) {
                Some(kids) => kids.push((i, k)),
                None => {
                    places.insert(up.to_vec(), vec![(i, k)]);
                }
            }
        }
        for kids in places.values_mut() {
            kids.sort_unstable();
        }
        // An id listed twice has one path, so its parent lists the same child twice. A listed node
        // lies inside another when its parent's path, or a part of it from the top, is the path of a
        // listed node.
        let twice = places.values().flat_map(|kids| kids.windows(2)).find(|w| w[0].0 == w[1].0).map(|w| w[1].1);
        let listed = |path: &[usize]| {
            path.split_last().is_some_and(|(i, up)| places.get(up).is_some_and(|kids| kids.binary_search_by_key(i, |(j, _)| *j).is_ok()))
        };
        let nested = places.iter().find(|(up, _)| (1..=up.len()).any(|l| listed(&up[..l])));
        let inner = nested.and_then(|(_, kids)| kids.first()).map(|(_, k)| *k);
        if let Some(id) = twice.or(inner).and_then(|k| ids.get(k)) {
            return Err(DocError::NoNode(*id));
        }
        if protect_boundary && places.iter().any(|(up, kids)| self.removes_repeater_boundary(up, kids, &keeps_compound_member)) {
            return Err(DocError::Invalid("release the Repeater before removing its boundary".into()));
        }
        Ok(places)
    }

    /// Protect a boundary itself and the last usable member of a compound boundary.
    fn removes_repeater_boundary(&self, up: &[usize], kids: &[(usize, usize)], keeps_compound_member: impl Fn(usize) -> bool) -> bool {
        let Some(parent) = self.node_at(up) else { return false };
        let removing = |i: &usize| kids.binary_search_by_key(i, |(j, _)| *j).is_ok();
        if let NodeKind::Repeat(r) = &parent.kind {
            return r.boundary().is_some() && removing(&r.source.len().saturating_sub(1));
        }
        let NodeKind::Compound { children, .. } = &parent.kind else { return false };
        let boundary = up.split_last().is_some_and(
            |(_, above)| matches!(self.node_at(above).map(|n| &n.kind), Some(NodeKind::Repeat(r)) if r.boundary().is_some_and(|b| b.id == parent.id)),
        );
        boundary
            && !kids.iter().any(|&(_, k)| keeps_compound_member(k))
            && !children.iter().enumerate().any(|(i, c)| c.path_data().is_some() && !removing(&i))
    }

    /// Take the nodes `places` lists out of their parents and return them in the order of the list,
    /// which is `len` long.
    fn take(&mut self, places: Places, len: usize) -> Result<Vec<Arc<Node>>, DocError> {
        let mut taken = vec![None; len];
        self.edit_children(places, |k, node, _| {
            if let Some(t) = taken.get_mut(k) {
                *t = Some(node);
            }
        })?;
        Ok(taken.into_iter().flatten().collect())
    }

    /// Rebuild the children of each parent in `places` once, the parents later in tree order
    /// first. `each` gets each listed child, its place in the list and the parent's new children,
    /// onto which it pushes what takes the child's place.
    fn edit_children(&mut self, places: Places, mut each: impl FnMut(usize, Arc<Node>, &mut Vec<Arc<Node>>)) -> Result<(), DocError> {
        for (up, kids) in places.into_iter().rev() {
            let children = self.children_at(&up).ok_or_else(|| DocError::Invalid("a container of the listed objects is gone".into()))?;
            let old = std::mem::take(children);
            children.reserve(old.len());
            let mut kids = kids.into_iter().peekable();
            for (i, node) in old.into_iter().enumerate() {
                match kids.next_if(|(j, _)| *j == i) {
                    Some((_, k)) => each(k, node, children),
                    None => children.push(node),
                }
            }
        }
        Ok(())
    }

    /// The children of the node at index path `path`, or the top-level layers for an empty path.
    fn children_at(&mut self, path: &[usize]) -> Option<&mut Vec<Arc<Node>>> {
        match path {
            [] => Some(&mut self.layers),
            _ => self.node_mut_at(path)?.children_mut(),
        }
    }

    /// Default target layer: the topmost visible, unlocked layer.
    pub fn default_layer(&self) -> Option<NodeId> {
        self.layers.iter().rev().find(|l| l.visible && !l.locked).or(self.layers.last()).map(|l| l.id)
    }

    /// Add a new top-level layer above all others.
    pub fn add_layer(&mut self, name: Option<&str>) -> NodeId {
        let id = self.alloc_id();
        let n = self.layers.len();
        let name = name.map(str::to_string).unwrap_or_else(|| self.next_layer_name());
        self.layers.push(Arc::new(Node::layer(id, &name, LayerColor::Preset((n % LAYER_COLORS.len()) as u8))));
        id
    }

    /// The default name of a new layer or sublayer, "Layer N". Layers and sublayers share the
    /// numbering: it starts after the number of layers there are and skips any layer's name.
    pub fn next_layer_name(&self) -> String {
        let (mut count, mut taken) = (0, std::collections::HashSet::new());
        self.walk(|n| {
            if n.is_layer() {
                count += 1;
                taken.extend(n.name.as_deref());
            }
        });
        (count + 1..).map(|i| format!("Layer {i}")).find(|name| !taken.contains(name.as_str())).unwrap_or_default()
    }

    /// Visit every node depth first in paint order (bottom to top).
    pub fn walk<'a>(&'a self, mut f: impl FnMut(&'a Node)) {
        for l in &self.layers {
            l.walk(&mut f);
        }
    }

    pub fn node_count(&self) -> usize {
        self.layers.iter().map(|l| l.count()).sum()
    }

    /// The object and anchor counts used when reading this document's saved form.
    pub fn native_read_size(&self) -> (usize, usize) {
        use crate::geom::path::PathData;
        use crate::{Appearance, AppearanceItem, Arrowhead, EnvelopeKind, LiveShape, RepeatKind, StoredRoot, text::TextKind};

        fn appearance_anchors(appearance: &Appearance) -> usize {
            appearance
                .items
                .iter()
                .filter_map(|item| match item {
                    AppearanceItem::Stroke(stroke) => Some([&stroke.start_arrow, &stroke.end_arrow]),
                    _ => None,
                })
                .flatten()
                .map(|arrow| match arrow {
                    Some(Arrowhead::Custom(head)) => head.path.anchor_count(),
                    _ => 0,
                })
                .sum()
        }

        let mut objects = self.saved_guides.len() + self.materials.len();
        let mut points = self.graphic_styles.iter().map(|style| appearance_anchors(&style.appearance)).sum::<usize>()
            + self.repeater_styles.values().map(|grid| grid.boundary_outline_anchors()).sum::<usize>();
        let mut count = |node: &Node| {
            let extras = node.extras();
            objects += 1
                + extras.intertwine_tiers.len()
                + extras.symbol_overrides.len()
                + extras.clip_paint_bounds.as_ref().map_or(0, |bounds| bounds.paint.len());
            points += appearance_anchors(&node.appearance)
                + extras.intertwine.as_deref().map_or(0, PathData::anchor_count)
                + extras.intertwine_tiers.iter().map(PathData::anchor_count).sum::<usize>()
                + extras.shaper.iter().flat_map(|shaper| shaper.looks()).map(appearance_anchors).sum::<usize>();
            points += match &node.kind {
                NodeKind::Path { path, live, .. } => {
                    let base = match live.as_deref() {
                        Some(LiveShape::Path { base, .. }) => base.anchor_count(),
                        _ => 0,
                    };
                    path.anchor_count() + base
                }
                NodeKind::Text(text) => {
                    let frame = match &text.kind {
                        TextKind::Area { frame } => frame.anchor_count(),
                        TextKind::OnPath { path, .. } => path.anchor_count(),
                        TextKind::Point => 0,
                    };
                    frame
                        + text.wrap.iter().map(|shape| shape.path.anchor_count()).sum::<usize>()
                        + text.type_path_paint.as_deref().map_or(0, appearance_anchors)
                }
                NodeKind::Blend { spec, .. } => spec.spine.as_ref().map_or(0, PathData::anchor_count),
                NodeKind::Envelope { kind, .. } => match kind.as_ref() {
                    EnvelopeKind::TopObject { path, .. } => path.anchor_count(),
                    _ => 0,
                },
                NodeKind::Repeat(repeat) => match &repeat.kind {
                    RepeatKind::Repeater(grid) => grid.boundary_outline_anchors(),
                    _ => 0,
                },
                _ => 0,
            };
        };
        self.visit_stored(|node, place| {
            if !matches!(place.root, StoredRoot::Mounted(_)) {
                count(node);
            }
        });
        if let Some(original) = self.pattern_edit.as_ref().and_then(|edit| edit.original.as_ref()) {
            for root in &original.art {
                crate::swatches::walk_with_masks(root, &mut count);
            }
        }
        (objects, points)
    }

    /// Is the node (and every ancestor) visible and unlocked, and not on a locked artboard
    /// ([`Document::on_locked_artboard`])?
    pub fn is_editable(&self, id: NodeId) -> bool {
        self.is_editable_with(&self.locked_artboards(), id)
    }

    /// Check visibility and node locks in this document, and artboard locks with `locks`, which
    /// measures the art once for many ids.
    pub fn is_editable_with(&self, locks: &LockedArtboards, id: NodeId) -> bool {
        self.ancestry(id).is_some_and(|a| a.iter().all(|i| self.node(*i).is_some_and(|n| n.visible && !n.locked))) && !locks.holds_id(id)
    }

    /// [`Document::is_editable`] for many ids: the art on the locked artboards is measured once
    /// for all of them, a group once for all its members.
    pub fn editable(&self) -> impl Fn(NodeId) -> bool + '_ {
        let locks = self.locked_artboards();
        move |id| self.is_editable_with(&locks, id)
    }

    /// The locked artboards, for asking which art is on them ([`LockedArtboards::holds`]).
    pub fn locked_artboards(&self) -> LockedArtboards<'_> {
        self.locked_artboards_except(usize::MAX)
    }

    /// Measure this document's art against the locked `artboards` from another document state.
    pub fn locked_artboards_from(&self, artboards: &[Artboard]) -> LockedArtboards<'_> {
        self.locks_except(artboards, usize::MAX, false)
    }

    /// [`Document::locked_artboards`] leaving out artboard `index`.
    pub fn locked_artboards_except(&self, index: usize) -> LockedArtboards<'_> {
        self.locks_except(&self.artboards, index, false)
    }

    /// [`Document::locked_artboards`] starting with the symbol art boxes earlier hit tests kept
    /// ([`Document::kept_symbol_boxes`]). Kept boxes made after it keep its measurements too
    /// ([`crate::symbols::KeptBoxes::keeping`]).
    pub(crate) fn locked_artboards_kept(&self) -> LockedArtboards<'_> {
        self.locks_except(&self.artboards, usize::MAX, true)
    }

    /// [`Document::locked_artboards_except`], with `kept` measuring with kept art boxes.
    fn locks_except(&self, artboards: &[Artboard], index: usize, kept: bool) -> LockedArtboards<'_> {
        // Art flush with an edge from outside can overlap it by a rounding error, as in
        // `art_bounds_on` (#1295).
        let rects: Vec<Rect> =
            artboards.iter().enumerate().filter(|(i, a)| a.locked && *i != index).map(|(_, a)| a.rect.inflate(-1e-6, -1e-6)).collect();
        // The objects of pattern editing mode's layer, a sublayer's objects included.
        fn objects(n: &Node, out: &mut std::collections::HashSet<NodeId>) {
            for c in n.children().into_iter().flatten() {
                if c.is_layer() {
                    objects(c, out);
                } else if !c.is_ruler_guide() {
                    out.insert(c.id);
                }
            }
        }
        let mut pattern_art = std::collections::HashSet::new();
        if let Some(layer) = self.pattern_edit.as_ref().filter(|_| !rects.is_empty()).and_then(|e| self.layers.iter().find(|l| l.id == e.layer)) {
            objects(layer, &mut pattern_art);
        }
        // Nothing is measured without a locked artboard.
        let symbols = if kept && !rects.is_empty() { self.symbol_boxes_from_kept() } else { self.symbol_boxes() };
        LockedArtboards { rects, symbols, new_art: self.new_art.get(), pattern_art, held: Default::default() }
    }

    /// Is `id` on a locked artboard ([`LockedArtboards::holds_id`])? A layer or sublayer is on none.
    pub fn on_locked_artboard(&self, id: NodeId) -> bool {
        self.locked_artboards().holds_id(id)
    }

    /// The object of a layer or sublayer that holds node `id`: `id` itself when it is one, else
    /// the group or other object around it right inside a layer. None for a layer, a sublayer or a
    /// ruler guide.
    pub fn layer_object(&self, id: NodeId) -> Option<&Node> {
        self.layer_object_at(&self.index_path(id)?)
    }

    /// [`Document::layer_object`] for the node at index path `path`.
    pub fn layer_object_at(&self, path: &[usize]) -> Option<&Node> {
        // Down the path to the first node that isn't a layer.
        let mut nodes = &self.layers;
        for &i in path {
            let n = nodes.get(i)?;
            if n.is_ruler_guide() {
                return None;
            }
            if !n.is_layer() {
                return Some(n.as_ref());
            }
            nodes = n.children()?;
        }
        None
    }

    pub fn is_visible(&self, id: NodeId) -> bool {
        self.ancestry(id).is_some_and(|a| a.iter().all(|i| self.node(*i).is_some_and(|n| n.visible)))
    }

    /// The innermost layer or sublayer containing `id` (`id` itself when it is a layer).
    pub fn layer_containing(&self, id: NodeId) -> Option<NodeId> {
        let a = self.ancestry(id)?;
        a.iter().rev().copied().find(|i| self.node(*i).is_some_and(Node::is_layer))
    }

    /// Every art object the Selection tool can reach (Select All): the visible, unlocked objects
    /// of the visible, unlocked, non-template layers, looking through sublayers (bottom first),
    /// except those on a locked artboard.
    pub fn selectable_art(&self) -> Vec<NodeId> {
        let locks = self.locked_artboards();
        self.layers
            .iter()
            .filter(|l| l.visible && !l.locked && !l.is_template())
            .flat_map(|l| l.layer_art(true))
            .filter(|id| locks.is_empty() || !self.node(*id).is_some_and(|n| locks.holds(n)))
            .collect()
    }

    /// Colour of the innermost layer or sublayer containing `id` (selection highlight colour).
    pub fn layer_color(&self, id: NodeId) -> [u8; 3] {
        let l = self.layer_containing(id).and_then(|l| self.node(l));
        match l.map(|n| &n.kind) {
            Some(NodeKind::Layer { color, .. }) => color.rgb(),
            _ => LAYER_COLORS[0].1,
        }
    }
}

/// Whether `n`, put in the place of a clipping path, clips in its place: it has a shape to clip by
/// and is not a layer.
fn takes_clipping_role(n: &Node) -> bool {
    !n.is_layer() && n.has_clip_shapes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_source_id_budget_rejects_excess_entries_before_deduplication() {
        let data = r#"[{"node":1,"base":"shape","id":"shape-2"},{"node":1,"base":"shape","id":"shape-3"}]"#;
        let read = |limit| crate::node::with_node_budget(limit, || read_svg_source_ids(&mut serde_json::Deserializer::from_str(data)));
        assert_eq!(read(2).unwrap().len(), 1);
        assert!(read(1).is_err(), "duplicate metadata entries still count against the assignment limit");
    }

    /// Reading the saved form counts the anchors of a custom arrowhead on an edited Shaper edge or face.
    #[test]
    fn the_read_size_counts_the_arrowheads_of_shaper_edits() {
        use crate::shaper::{EdgeEdit, FaceEdit, FaceSelector, ShaperSpec};
        use crate::{AppearanceItem, Arrowhead, CustomArrowhead, StrokeLayer};
        use vectorcraft_color::Paint;

        let anchor = Point::new(0.5, 0.5);
        let points = [Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)];
        let head = CustomArrowhead::new("Wedge".into(), craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, true)));
        let mut stroke = StrokeLayer::new(Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        stroke.end_arrow = Some(Arrowhead::Custom(Arc::new(head)));
        let mut look = crate::Appearance::default_art();
        look.items = vec![AppearanceItem::Stroke(stroke)];
        let edge = EdgeEdit { source: 0, sides: [vec![], vec![]], anchor, erase: false, paint: Some(look.clone()) };
        let face = FaceEdit {
            selector: FaceSelector { sources: vec![0], anchor },
            erase: false,
            erase_edges: false,
            paint_source: None,
            merge: None,
            paint: Some(look),
        };

        let mut doc = Document::new(100., 100.);
        let layer = doc.layers[0].id;
        let plain = doc.native_read_size();
        doc.node_mut(layer).unwrap().extras_mut().shaper = Some(Box::new(ShaperSpec { faces: vec![face], edges: vec![edge] }));
        assert_eq!(doc.native_read_size(), (plain.0, plain.1 + 2 * points.len()));
    }

    #[test]
    fn pruning_svg_source_ids_checks_deleted_assignments_together() {
        let mut doc = Document::new(120., 100.);
        let layer = doc.layers[0].id;
        let path = craft_geom::shapes::rectangle(Rect::new(5., 5., 15., 15.));
        let ids: Vec<_> = (0..8)
            .map(|index| {
                let id = doc.alloc_id();
                doc.insert(Some(layer), index, Node::path(id, path.clone(), crate::Appearance::default_art())).unwrap();
                id
            })
            .collect();
        doc.retain_svg_source_ids(ids.iter().copied().map(|node| SvgSourceId { node, base: "path".into(), id: format!("path{}", node.0) }).collect());
        doc.remove_many(&ids[1..]).unwrap();
        assert!(doc.node(ids[0]).is_some());

        let lookups = crate::id_index::path_lookups();
        let walks = crate::id_index::tree_walks();
        doc.prune_svg_source_ids();
        assert_eq!(crate::id_index::path_lookups(), lookups, "pruning should not look up each retained ID separately");
        assert_eq!(crate::id_index::tree_walks() - walks, 1);
        let retained = format!("path{}", ids[0].0);
        assert_eq!(doc.svg_source_id(ids[0], "path"), Some(retained.as_str()));
        assert!(ids[1..].iter().all(|&id| doc.svg_source_id(id, "path").is_none()));
    }
}
