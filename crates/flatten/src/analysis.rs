use std::cell::{Cell, OnceCell};
use std::collections::{HashMap, HashSet};

use craft_geom::Vec2;
use vectorcraft_doc::SymbolBoxes;
use vectorcraft_doc::placed_document::PlacedSwatchLinks;

use super::apply::{clear_transparency, expand_transparent_tile_images};
use super::clear_art::draws_nothing;
use super::gradient_inks::{InkNotes, bake_noting_inks, in_one_set, note_inks, noting_inks};
use super::options::FlattenOptions;
use super::{
    Affine, Appearance, Arc, BTreeSet, Color, Document, Effect, EngineError, ImageBlob, Knockout, Node, NodeId, NodeKind, PathData, PlacedDocument,
    Rect, effects, isolated_doc, shapes, stroke_brush, try_outline_strokes_with_retry,
};
use crate::wraps::carry_wrap;

/// Clip and page checks for failed outlines. The prepared art has its own ancestors inside each
/// root. The original document supplies the enclosing groups and layers that isolation left out.
#[derive(Clone, Copy)]
pub struct OutlineOutput<'a> {
    /// The exported areas. With `None`, art shows wherever the clips around it let it.
    regions: Option<&'a [Rect]>,
    source: &'a Document,
    root: NodeId,
    parent: Option<&'a OutlineParent<'a>>,
    /// [`Self::enclosing`] of the root, found once for the checks of many objects.
    enclosing: Option<&'a [(&'a Node, NodeId)]>,
    /// Keeps [`Self::member_area`] of the root for the checks of many objects.
    root_area: Option<&'a OnceCell<MemberArea>>,
}

struct OutlineParent<'a> {
    node: &'a Node,
    child: NodeId,
    outer: Option<&'a Self>,
    /// Keeps where the members of `node` can show, for all of them.
    area: &'a OnceCell<MemberArea>,
}

/// Where the groups and layers around an object let it show.
#[derive(Clone, Copy, Debug)]
struct MemberArea {
    /// One of them can draw its members anywhere, so where the object is does not tell where it shows.
    anywhere: bool,
    /// The bounds of the clipping paths around the object, where the object is.
    clip: Option<Rect>,
    /// How far the effects around the object move it.
    shift: Vec2,
}

impl MemberArea {
    const WHOLE: Self = Self { anywhere: false, clip: None, shift: Vec2::ZERO };

    /// The area of the members of `parent`, which has this one itself, other than its clipping path.
    /// A live clipping path counts as hiding nothing: evaluating it takes work of its own.
    fn inside(self, parent: &Node) -> Self {
        use craft_geom::kurbo::Shape;

        let live = matches!(parent.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
        if self.anywhere || live || draws_member_shapes(parent) {
            return Self { anywhere: true, ..Self::WHOLE };
        }
        let moves = parent.appearance.effects.iter().filter(|e| changes_reach(e)).filter_map(effects::transform_translation);
        let moved = moves.fold(Vec2::ZERO, |moved, (delta, _)| moved + delta);
        let clip = parent.clipping_path().filter(|c| !vectorcraft_doc::live::subtree_has_live(c)).and_then(|c| effects::clip_outline(c));
        let (own, outer) = (clip.map(|(path, _)| path.bounding_box()), self.clip.map(|c| c - moved));
        Self { anywhere: false, clip: own.into_iter().chain(outer).reduce(|a, b| a.intersect(b)), shift: self.shift + moved }
    }

    /// Whether art inside `bounds` cannot show here in `regions`, or anywhere without them.
    fn hides(self, bounds: Rect, regions: Option<&[Rect]>) -> bool {
        if self.anywhere {
            return false;
        }
        let shown = self.clip.map_or(bounds, |c| bounds.intersect(c));
        shown.area() == 0.0 || regions.is_some_and(|regions| regions.iter().all(|r| (shown + self.shift).intersect(*r).area() == 0.0))
    }
}

impl<'a> OutlineOutput<'a> {
    pub fn new(regions: impl Into<Option<&'a [Rect]>>, source: &'a Document, root: NodeId) -> Self {
        Self { regions: regions.into(), source, root, parent: None, enclosing: None, root_area: None }
    }

    /// Where the groups and layers around the object let it show: those of the prepared art, then those
    /// around the root in the original document.
    fn member_area(self) -> MemberArea {
        fn inside(parent: &OutlineParent<'_>, root: &dyn Fn() -> MemberArea) -> MemberArea {
            *parent.area.get_or_init(|| parent.outer.map_or_else(root, |outer| inside(outer, root)).inside(parent.node))
        }
        let find = || self.enclosing().iter().rev().fold(MemberArea::WHOLE, |area, (parent, _)| area.inside(parent));
        let root = || self.root_area.map_or_else(find, |area| *area.get_or_init(find));
        self.parent.map_or_else(root, |parent| inside(parent, &root))
    }

    /// The groups and layers around the root in the original document, innermost first, each with
    /// the id of its member that leads to the root.
    fn enclosing(self) -> Vec<(&'a Node, NodeId)> {
        let ancestry = self.source.ancestry(self.root).unwrap_or_default();
        ancestry.windows(2).rev().filter_map(|pair| Some((self.source.node(pair[0])?, pair[1]))).collect()
    }

    /// Whether `n` is outside the clips around it or outside the exported areas. Without areas, art
    /// that cannot be measured counts as shown.
    pub fn misses(self, doc: &Document, n: &Node) -> bool {
        match vectorcraft_render::painted_bounds(doc, n) {
            None => self.regions.is_some(),
            Some(bounds) => self.misses_bounds(doc, vec![bounds], false),
        }
    }

    /// Checks the root against the output areas, including its own and enclosing clipping opacity masks.
    pub(super) fn misses_with_masks(self, doc: &Document, n: &Node) -> bool {
        let Some(bounds) = vectorcraft_render::painted_bounds(doc, n) else { return self.regions.is_some() };
        let mut bounds = vec![bounds];
        let enclosing = self.enclosing();
        let on_page = self.source.in_knockout_page(self.root);
        let knockout = enclosing.iter().rev().fold(on_page, |knockout, (parent, _)| parent.knocks_out(knockout));
        if !knockout && !enclosing.iter().any(|(parent, _)| draws_member_shapes(parent)) {
            keep_in_mask(n, &mut bounds, |art| vectorcraft_render::painted_bounds(doc, art));
        }
        OutlineOutput { enclosing: Some(&enclosing), ..self }.misses_bounds(doc, bounds, true)
    }

    /// [`Self::misses`] for the part of an object inside `bounds`, which `in_masks` also keeps inside the
    /// clipping opacity masks of the groups and layers around the object ([`keep_in_mask`]).
    fn misses_bounds(self, doc: &Document, mut bounds: Vec<Rect>, in_masks: bool) -> bool {
        let whole = bounds.clone();
        let within = |doc: &Document, parent: &Node, child: NodeId, bounds: Vec<Rect>| {
            // A Pathfinder effect also takes the art that a clip in its group hides. That art shows
            // where the group paints, after the effects around the art have moved it.
            if bounds.is_empty() && !whole.is_empty() && effects::has_pathfinder(parent) {
                return vectorcraft_render::painted_bounds(doc, parent).map_or_else(|| whole.clone(), |b| vec![b]);
            }
            outline_bounds_in(doc, parent, child, bounds, self.regions.is_none())
        };
        let found;
        let enclosing = match self.enclosing {
            Some(enclosing) => enclosing,
            None => {
                found = self.enclosing();
                found.as_slice()
            }
        };
        let inner = std::iter::successors(self.parent, |p| p.outer).map(|p| (doc, p.node, p.child));
        let around: Vec<_> = inner.chain(enclosing.iter().map(|(parent, child)| (self.source, *parent, *child))).collect();
        let on_page = in_masks && self.source.in_knockout_page(self.root);
        for (i, (doc, parent, child)) in around.iter().enumerate() {
            bounds = within(doc, parent, *child, bounds);
            let in_knockout = || around[i + 1..].iter().rev().fold(on_page, |knockout, (_, p, _)| p.knocks_out(knockout));
            let in_shapes = || around[i + 1..].iter().any(|(_, p, _)| draws_member_shapes(p));
            if in_masks && !in_knockout() && !in_shapes() {
                keep_in_mask(parent, &mut bounds, |art| vectorcraft_render::painted_bounds(doc, art));
            }
        }
        let Some(regions) = self.regions else { return bounds.is_empty() };
        bounds.iter().all(|b| regions.iter().all(|r| b.intersect(*r).area() == 0.0))
    }

    /// Whether art inside `bounds` can paint in a region. The clipping paths around it are not
    /// evaluated, and an effect around it that does more than change colors can draw it anywhere.
    /// Without areas, all art can paint.
    pub fn reaches(self, bounds: impl FnOnce() -> Option<Rect>) -> bool {
        let Some(regions) = self.regions else { return true };
        let found;
        let enclosing = match self.enclosing {
            Some(enclosing) => enclosing,
            None => {
                found = self.enclosing();
                found.as_slice()
            }
        };
        let mut around = std::iter::successors(self.parent, |p| p.outer).map(|p| p.node).chain(enclosing.iter().map(|(n, _)| *n));
        around.any(effects_change_reach) || bounds().is_some_and(|b| regions.iter().any(|r| b.intersect(*r).area() > 0.0))
    }
}

/// Whether `n` has visible effects that do more than change colors.
fn effects_change_reach(n: &Node) -> bool {
    n.appearance.effects.iter().any(changes_reach)
        || n.appearance.items.iter().any(|i| effects::draws_effects(n, i) && i.effects().iter().any(changes_reach))
}

/// Pass the failing artwork's bounds through clips, colour adjustments and translations. Effects
/// that can depend on other members use the enclosing painted bounds as a conservative estimate.
/// With `unmeasured_shows`, `bounds` stay when a parent has none.
fn outline_bounds_in(doc: &Document, parent: &Node, child: NodeId, bounds: Vec<Rect>, unmeasured_shows: bool) -> Vec<Rect> {
    let clipped = parent.clipping_path().is_some_and(|c| c.id != child);
    member_bounds_in(doc, parent, clipped, bounds, unmeasured_shows)
}

/// [`outline_bounds_in`] for bounds of members that the clipping path of `parent` clips, or of its
/// clipping path without `clipped`.
fn member_bounds_in(doc: &Document, parent: &Node, clipped: bool, mut bounds: Vec<Rect>, unmeasured_shows: bool) -> Vec<Rect> {
    use craft_geom::kurbo::Shape;

    // An inner clip can remove the failing stroke before any of this parent's effects see it.
    if bounds.is_empty() {
        return bounds;
    }
    let parent_bounds = |bounds: Vec<Rect>| match vectorcraft_render::painted_bounds(doc, parent) {
        Some(b) => vec![b],
        None if unmeasured_shows => bounds,
        None => vec![],
    };
    // A blend, envelope or repeat draws its members in other places too.
    if matches!(parent.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_)) {
        return parent_bounds(bounds);
    }
    if parent.appearance.items.iter().any(|i| effects::draws_effects(parent, i) && i.effects().iter().any(changes_reach)) {
        return parent_bounds(bounds);
    }
    let translations: Option<Vec<_>> = parent.appearance.effects.iter().filter(|e| changes_reach(e)).map(effects::transform_translation).collect();
    let cut_to_clip = |bounds: &mut Vec<Rect>| {
        let Some(clip) = parent.clipping_path().filter(|_| clipped) else { return };
        let Some((path, _)) = effects::clip_outline(clip) else {
            bounds.clear();
            return;
        };
        let clip = path.bounding_box();
        bounds.retain_mut(|b| {
            *b = b.intersect(clip);
            b.area() > 0.0
        });
    };
    let Some(translations) = translations else {
        // Image effects draw from what the clipping path leaves, so art that it hides reaches nothing.
        let on_clipped = |e: &Effect| effects::is_raster(&e.id) || effects::transform_translation(e).is_some();
        if parent.appearance.effects.iter().filter(|e| changes_reach(e)).all(on_clipped) {
            cut_to_clip(&mut bounds);
            if bounds.is_empty() {
                return bounds;
            }
        }
        return parent_bounds(bounds);
    };
    cut_to_clip(&mut bounds);
    for (delta, copies) in translations {
        translate_outline_bounds(&mut bounds, delta, copies);
    }
    bounds
}

/// Whether `n` can draw with the shapes of its members, which their opacity masks do not change: a fill
/// or stroke of a group does, and so does an effect such as Pathfinder.
fn draws_member_shapes(n: &Node) -> bool {
    n.appearance.paints_members() || effects_mix_members(n)
}

/// Keep of `bounds` what the clipping opacity mask of `n` can show: nothing that `n` draws, its effects
/// included, shows outside the art of that mask, which `painted` measures. An unlinked mask keeps all of
/// them: effects, copies and envelopes around `n` can move `n` under it. In a knockout group `n` still
/// removes the art below it outside the mask, and an object around `n` can draw with its shape
/// ([`draws_member_shapes`]), so the caller leaves out an object in one.
fn keep_in_mask(n: &Node, bounds: &mut Vec<Rect>, painted: impl FnOnce(&Node) -> Option<Rect>) {
    if bounds.is_empty() {
        return;
    }
    let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled && m.clip && !m.invert && m.linked) else { return };
    let Some(shown) = painted(&mask.drawn_art()) else { return bounds.clear() };
    bounds.retain_mut(|b| {
        *b = b.intersect(shown);
        b.area() > 0.0
    });
}

/// Whether `n` has visible effects that do more than change colors or move the whole art, so that
/// where one member of `n` is does not tell where it shows. The copies of a Transform count: a copy
/// of a clipping path can show art that the original hides.
pub(super) fn effects_mix_members(n: &Node) -> bool {
    let moves = |e: &Effect| effects::transform_translation(e).is_some_and(|(_, copies)| copies == 0);
    n.appearance.items.iter().any(|i| effects::draws_effects(n, i) && i.effects().iter().any(changes_reach))
        || n.appearance.effects.iter().any(|e| changes_reach(e) && !moves(e))
}

/// Whether effect `e` shows and does more than change colors.
fn changes_reach(e: &Effect) -> bool {
    e.visible && !effects::is_adjustment(&e.id)
}

fn translate_outline_bounds(bounds: &mut Vec<Rect>, delta: craft_geom::Vec2, copies: usize) {
    // Stacked Transform effects multiply the rectangles. Keep a conservative envelope if
    // their product exceeds the page check's budget.
    const MAX_REGIONS: usize = 4096;
    if delta == craft_geom::Vec2::ZERO || bounds.is_empty() {
        return;
    }
    if copies == 0 {
        bounds.iter_mut().for_each(|b| *b = *b + delta);
    } else if bounds.len() > MAX_REGIONS / (copies + 1) {
        if let Some(b) = bounds.drain(..).reduce(|all, b| all.union(b)) {
            bounds.push(b.union(b + delta * copies as f64));
        }
    } else {
        let originals = bounds.len();
        for k in 1..=copies {
            let shift = delta * k as f64;
            bounds.extend_from_within(..originals);
            bounds[k * originals..].iter_mut().for_each(|b| *b = *b + shift);
        }
    }
}

// ---------- plain art ----------

/// Why a live object past the shared budget of [`Scratch`] is not flattened.
pub(super) const TOO_MANY_LIVE_OBJECTS: &str = "Flatten Transparency: the blends, envelopes and repeats make too many objects";

/// Why a symbol instance whose art is past that budget is not flattened.
pub const TOO_MANY_SYMBOL_OBJECTS: &str = "Flatten Transparency: the symbol instances make too many objects";

/// Why type with inline graphics past the limit on their art is not outlined ([`LiveClipWork::graphics_stay`]).
pub(super) const TOO_MANY_GRAPHICS: &str = "Flatten Transparency: the inline graphics of type make too many objects";

/// Why a placed file's art with more in its opacity masks than that budget is not flattened.
pub const TOO_MANY_MASK_OBJECTS: &str = "Flatten Transparency: the opacity masks in a placed file make too many objects";

/// Converts art into what the compositor works on.
pub struct Scratch {
    /// A copy of the document the art comes from (outlining allocates ids in it).
    pub doc: Document,
    pub brushes: Vec<vectorcraft_brush::Brush>,
    /// The first error in outlining a stroke or expanding a live object or symbol instance that
    /// reaches the output since this field was last cleared.
    /// Planning takes it after each root and checks it when that root contributes to a flattened group.
    pub outline_error: Option<EngineError>,
    /// The pages whose strokes give ink notes ([`note_inks`]); anywhere when `None`.
    pub(super) note_regions: Option<Vec<Rect>>,
    /// A stroke that shows on none of [`Self::note_regions`] changed its inks when it was outlined.
    pub(super) inks_elsewhere: bool,
    /// A live object, the art in a placed file's opacity mask or, outside preparation, a symbol
    /// instance that can show in the output could not be expanded.
    pub live_refused: bool,
    /// A symbol instance whose art is past the object limit was left as it is, whether or not it can
    /// show in the output, or a placed file that cannot show has such a tile ([`Self::unfit_tiles`]).
    /// What the symbol draws wasn't looked at.
    pub symbols_refused: bool,
    /// The patterns of placed files whose tiles hold such an instance.
    refused_tiles: BTreeSet<String>,
    /// The patterns of placed files whose tiles do not fit in the budget of art that cannot show. A
    /// placement that can show prepares them again.
    unfit_tiles: BTreeSet<String>,
    /// The patterns of placed files whose tiles hold a geometry effect that could not be applied in
    /// full, in an evaluation that requires whole effects ([`effects::try_whole_effects`]).
    incomplete_tiles: BTreeSet<String>,
    /// What counts as transparency in the tiles of a placed document's patterns.
    pub o: FlattenOptions,
    alpha: ImageAlpha,
    /// Resource tiles already prepared in this scratch, including active nested placements.
    pub prepared_placements: BTreeSet<String>,
    /// Symbols on the current expansion path, and the shared budget for all instances and live objects.
    symbols: BTreeSet<String>,
    pub symbol_nodes_left: u64,
    /// The budget for the work of art that cannot show ([`Self::cannot_show`]), which takes nothing
    /// from the art that can. While such art is converted (`apart`), it is swapped with `symbol_nodes_left`.
    pub unshown_nodes_left: u64,
    apart: bool,
    /// The clip groups and clipping layers that paint around them paints ([`painted_clips`]), found
    /// before baking turned that paint into members.
    pub painted_clips: HashSet<NodeId>,
    /// Nested artwork calls, including groups inside symbol definitions.
    depth: usize,
    /// Preparation preserves live painting until rendering.
    preparing: bool,
    /// The prepared art is only inspected, never drawn: brush strokes under live parents become
    /// their art too.
    inspecting: bool,
    /// Prepared placed art has live effects under a placement that turns, reflects or unevenly scales
    /// them: scaling their distances by one factor doesn't draw them as the canvas does.
    pub effects_follow_axes: bool,
    pub preserve_strokes: bool,
    /// What the objects around the art being converted make of 3D effects in Rendered mode.
    faces: Faces,
    /// Fresh ids of nodes whose appearance could not be baked before bending in the current live object.
    failed_bakes: BTreeSet<NodeId>,
    /// The art being converted is in the clipping path of a clip group or clipping layer.
    pub clipping: bool,
    /// A live object in the current clipping path could not be expanded.
    clip_refused: bool,
    ancestor_opacity: f32,
    parent_knockout: bool,
    /// An object around the art being converted draws with its shapes ([`draws_member_shapes`]), or the
    /// page is a knockout group for it.
    in_shapes: bool,
    /// The transform from the coordinates of the placed file whose art is being converted to the
    /// document: the art of its symbols is stored in the file's.
    placed_xf: Affine,
    /// The art being converted is a placed file's, whatever its transform.
    in_placed: bool,
    /// Private names retain each placed file's definition until actual output regions choose it.
    pub placed_swatches: std::collections::BTreeMap<String, vectorcraft_color::Swatch>,
    /// Keep placed definitions distinct while planning destination regions.
    pub alias_swatches: bool,
}

/// Images in a scratch document are immutable: baking inserts generated pixels under new keys.
/// Remember opaque images too, so each image's pixels are classified only once per plan.
#[derive(Default)]
struct ImageAlpha {
    checked: BTreeSet<String>,
    /// The keys of the images checked by the pixels they hold themselves ([`Self::extend_made`]).
    made: BTreeSet<String>,
    #[cfg(test)]
    scanned: usize,
}

impl ImageAlpha {
    fn extend(&mut self, d: &Document, o: &mut FlattenOptions, mut classify: impl FnMut(&ImageBlob) -> bool) {
        if let Some(over_white) = &mut o.over_white {
            over_white.extend(d);
        }
        let Some(keys) = &mut o.no_transparency else { return };
        // Scratch only adds image keys; unchanged length means every entry was visited.
        if self.checked.len() == d.images.len() {
            return;
        }
        for (key, blob) in &d.images {
            #[cfg(test)]
            {
                self.scanned += 1;
            }
            if !self.checked.contains(key) {
                self.checked.insert(key.clone());
                if classify(blob) {
                    keys.insert(key.clone());
                }
            }
        }
    }

    /// [`Self::extend`] for the visible images in `art` with pixels of their own, except the color
    /// glyphs of type in it.
    fn extend_made(&mut self, art: &Node, o: &mut FlattenOptions, classify: &mut dyn FnMut(&ImageBlob) -> bool) {
        let (keys, over_white) = (&mut o.no_transparency, &mut o.over_white);
        if keys.is_none() && over_white.is_none() {
            return;
        }
        // Each object with whether it is a piece of outlined type. An inline graphic is not.
        let mut pending = vec![(art, false)];
        while let Some((n, in_type)) = pending.pop() {
            if !n.visible {
                continue;
            }
            let in_type = (in_type || n.extras().type_outlines) && !n.extras().inline_art;
            if let NodeKind::Image(im) = &n.kind
                && !in_type
                && let Some(blob) = &im.pixels
                && self.made.insert(im.key.clone())
            {
                if let Some(over_white) = over_white {
                    over_white.look_at(&im.key, blob);
                }
                if let Some(keys) = keys
                    && classify(blob)
                {
                    keys.insert(im.key.clone());
                }
            }
            pending.extend(n.children().into_iter().flatten().map(|c| (c.as_ref(), in_type)));
        }
    }
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    pub static SCRATCH_CONSTRUCTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The object limit each new [`Scratch`] starts with.
    pub static OBJECT_LIMIT: std::cell::Cell<u64> = const { std::cell::Cell::new(vectorcraft_doc::MAX_SYMBOL_NODES) };
}

#[cfg(test)]
thread_local! {
    /// The objects that [`Scratch::shown_in`] has read.
    static FAILED_BAKE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Scratch {
    pub fn new(doc: Document, o: FlattenOptions) -> Self {
        #[cfg(any(test, feature = "test-access"))]
        SCRATCH_CONSTRUCTIONS.with(|count| count.set(count.get() + 1));
        let mut sc = Self {
            brushes: vectorcraft_brush::library(&doc),
            outline_error: None,
            note_regions: None,
            inks_elsewhere: false,
            live_refused: false,
            symbols_refused: false,
            refused_tiles: BTreeSet::new(),
            unfit_tiles: BTreeSet::new(),
            incomplete_tiles: BTreeSet::new(),
            doc,
            o,
            alpha: ImageAlpha::default(),
            prepared_placements: BTreeSet::new(),
            symbols: BTreeSet::new(),
            #[cfg(not(any(test, feature = "test-access")))]
            symbol_nodes_left: vectorcraft_doc::MAX_SYMBOL_NODES,
            #[cfg(any(test, feature = "test-access"))]
            symbol_nodes_left: OBJECT_LIMIT.get(),
            unshown_nodes_left: vectorcraft_doc::MAX_SYMBOL_NODES,
            apart: false,
            painted_clips: HashSet::new(),
            depth: 0,
            preparing: false,
            inspecting: false,
            effects_follow_axes: false,
            preserve_strokes: false,
            faces: Faces::default(),
            failed_bakes: BTreeSet::new(),
            clipping: false,
            clip_refused: false,
            ancestor_opacity: 1.0,
            parent_knockout: false,
            in_shapes: false,
            placed_xf: Affine::IDENTITY,
            in_placed: false,
            placed_swatches: Default::default(),
            alias_swatches: false,
        };
        sc.refresh_image_alpha();
        sc
    }

    pub fn refresh_image_alpha(&mut self) {
        self.alpha.extend(&self.doc, &mut self.o, see_through);
    }

    /// Classify the images in `art` that hold their own pixels, as the 3D effects in it make them:
    /// the document has no entry for these.
    fn note_made_images(&mut self, art: &Node) {
        self.alpha.extend_made(art, &mut self.o, &mut see_through);
    }

    /// Prepare art for inspection or raster coverage with shared resources and expansion budget.
    /// Keep strokes as paths under live parents and where they supply clipping geometry.
    pub fn prepared_art(&mut self, n: &Node, preserve_strokes: bool) -> Node {
        let previous = (self.preparing, self.preserve_strokes);
        (self.preparing, self.preserve_strokes) = (true, preserve_strokes);
        let art = self.plain(n);
        (self.preparing, self.preserve_strokes) = previous;
        art
    }

    /// [`Self::prepared_art`] under objects that make `faces` of 3D effects.
    pub fn prepared_art_under(&mut self, n: &Node, preserve_strokes: bool, faces: Faces) -> Node {
        let previous = std::mem::replace(&mut self.faces, faces);
        let art = self.prepared_art(n, preserve_strokes);
        self.faces = previous;
        art
    }

    /// [`Self::prepared_art`] to look for transparency in: strokes under live parents show the art
    /// of their brushes too, unevaluated by those parents, so the result is not what they draw.
    pub fn inspected_art(&mut self, n: &Node) -> Node {
        let previous = std::mem::replace(&mut self.inspecting, true);
        let art = self.prepared_art(n, false);
        self.inspecting = previous;
        art
    }

    /// Expose resource art without expanding the repeated tiles over their painted areas. The art
    /// converted later has the budget that the tiles had.
    pub fn prepare_patterns(&mut self) {
        let symbol_nodes_left = self.symbol_nodes_left;
        let outline_error = self.outline_error.take();
        let live_refused = std::mem::take(&mut self.live_refused);
        let symbols_refused = std::mem::take(&mut self.symbols_refused);
        let clip_refused = std::mem::take(&mut self.clip_refused);
        let mut i = 0;
        while i < self.doc.patterns.len() {
            let art = self.doc.patterns[i].art.clone();
            self.doc.patterns[i].art = art.iter().map(|n| Arc::new(self.prepared_art(n, false))).collect();
            i += 1;
        }
        self.symbol_nodes_left = symbol_nodes_left;
        self.outline_error = outline_error;
        self.live_refused = live_refused;
        self.symbols_refused = symbols_refused;
        self.clip_refused = clip_refused;
    }

    /// [`Self::prepare_patterns`] to look for transparency in, as [`Self::inspected_art`] prepares
    /// art: the tiles are then not what the patterns draw.
    pub fn inspect_patterns(&mut self) {
        let previous = std::mem::replace(&mut self.inspecting, true);
        self.prepare_patterns();
        self.inspecting = previous;
    }

    /// `n` as plain filled shapes: type outlined, symbol instances and placed documents replaced by
    /// their art, live objects evaluated and strokes outlined (brush strokes as their art), each keeping the
    /// object's transparency.
    /// A path or compound clipping path stays intact: outlining its
    /// strokes would change the clip region and lose which paint belongs inside or outside it. One with
    /// a brush stroke becomes its region, with what it paints as art beside it
    /// ([`Self::separate_brushed_clip`]).
    /// A path whose strokes cannot be outlined keeps them. If the outline is required, record the error in `outline_error`.
    pub fn plain(&mut self, n: &Node) -> Node {
        self.plain_in(n, None)
    }

    /// [`Self::plain_in`] for `root` of `source`, with the opacity, knockout, effects and paint of the
    /// groups and layers around it that isolation leaves out, and with their effects' use of 3D art
    /// ([`Faces`]). `n` is baked, with the 3D art those groups and layers ask for
    /// ([`effects::bake_isolated_document`]). What is still live in it, such as a symbol instance without
    /// geometry effects, draws its 3D art as [`Faces`] gives it.
    pub fn plain_root(&mut self, n: &Node, source: &Document, root: NodeId, output: Option<OutlineOutput<'_>>) -> Node {
        let previous = (self.ancestor_opacity, self.parent_knockout, self.in_shapes, self.faces);
        (self.ancestor_opacity, self.parent_knockout) = enclosing_transparency(source, root);
        self.faces = Faces::around(source, root);
        let _marks = crate::intertwine::marks_around(source, root);
        let ancestry = source.ancestry(root).unwrap_or_default();
        let mut around = ancestry.iter().filter(|id| **id != root).filter_map(|id| source.node(*id));
        self.in_shapes = around.clone().fold(source.in_knockout_page(root), |knockout, a| a.knocks_out(knockout)) || around.any(draws_member_shapes);
        let _shapes = effects::TypeOnOnePath::under_ancestors_of(source, root);
        let area = OnceCell::new();
        let plain = self.plain_in(n, output.map(|o| OutlineOutput { root_area: Some(&area), ..o }));
        (self.ancestor_opacity, self.parent_knockout, self.in_shapes, self.faces) = previous;
        plain
    }

    pub fn plain_in(&mut self, n: &Node, output: Option<OutlineOutput<'_>>) -> Node {
        Arc::unwrap_or_clone(self.plain_shared(n, output))
    }

    /// [`Self::plain_in`] for a member. Its callers are on the stack once for each level of the art, so
    /// they hold what it gives by its address, not as a whole node.
    fn plain_shared(&mut self, n: &Node, output: Option<OutlineOutput<'_>>) -> Arc<Node> {
        // Symbol instances do not clip.
        if !n.visible || self.depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH || (self.clipping && matches!(n.kind, NodeKind::SymbolInstance { .. }))
        {
            return shared_copy(n);
        }
        // Keep unresolved instances live, as the renderer does. Readers remove cycles from
        // files, but callers can also supply an in-memory document. A path guard alone does
        // not bound the repeated expansion of shared symbols in an acyclic graph.
        let symbol = if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            if !self.symbols.insert(symbol.clone()) {
                return shared_copy(n);
            }
            Some(symbol)
        } else {
            None
        };
        self.depth += 1;
        // A clipping path takes from the budget of the group or layer it clips.
        let apart = self.set_apart(self.apart || (!self.clipping && self.cannot_show(n, output)));
        // An effect that can't be applied in full does not count in art that shows nothing and whose
        // shape nothing uses.
        let unused = || !self.clipping && !self.in_shapes && (self.ancestor_opacity <= 0.0 || !may_draw(n, self.parent_knockout));
        let plain = if effects::requires_whole_effects() && unused() {
            effects::measuring_effects(|| self.plain_inner(n, output))
        } else {
            self.plain_inner(n, output)
        };
        self.set_apart(apart);
        self.depth -= 1;
        if let Some(symbol) = symbol {
            self.symbols.remove(symbol);
        }
        if self.depth == 0 {
            self.note_made_images(&plain);
        }
        plain
    }

    /// Take from the budget of the art that cannot show from here on, or from the other one. Returns
    /// which one was in use.
    fn set_apart(&mut self, apart: bool) -> bool {
        if self.apart != apart {
            std::mem::swap(&mut self.symbol_nodes_left, &mut self.unshown_nodes_left);
        }
        std::mem::replace(&mut self.apart, apart)
    }

    /// Whether nothing of `n` can show for its opacity. An enclosing group at 0% opacity hides the
    /// whole subtree, knockout groups inside it included.
    fn transparent(&self, n: &Node) -> bool {
        self.ancestor_opacity <= 0.0 || (n.opacity <= 0.0 && !self.parent_knockout)
    }

    /// Whether nothing of `n` can show: it is transparent, or it is a flattened object or a clip
    /// group or clipping layer in one, and paints outside `output`. Only art that expands is measured.
    fn cannot_show(&self, n: &Node, output: Option<OutlineOutput<'_>>) -> bool {
        let expands = || {
            let mut any = false;
            n.walk(&mut |c| any |= matches!(c.kind, NodeKind::SymbolInstance { .. }) || holds_graphics(c) || vectorcraft_doc::live::is_live(c));
            any
        };
        self.transparent(n)
            || output
                .is_some_and(|o| (o.parent.is_none() || n.clips()) && expands() && !o.reaches(|| vectorcraft_render::painted_bounds(&self.doc, n)))
    }

    /// Which members of `m`, by index, are art that expands itself and lies outside the clipping paths
    /// around it or outside `output`, so that nothing of it can show ([`MemberArea`], kept in `area`).
    /// A member that cannot be measured counts as shown. None where nothing depends on it: in art that
    /// takes nothing from the shared budget already, in a clipping path and once a refusal is recorded.
    fn hidden_members(&self, m: &Node, area: &OnceCell<MemberArea>, output: Option<OutlineOutput<'_>>) -> HashSet<usize> {
        let mut hidden = HashSet::new();
        let Some(output) = output.filter(|_| !self.apart && !self.clipping && !self.refusal_recorded()) else { return hidden };
        let expands = |c: &Node| {
            use NodeKind::{Blend, Envelope, PlacedDocument, Repeat, SymbolInstance};
            c.visible
                && (matches!(c.kind, SymbolInstance { .. } | Blend { .. } | Envelope { .. } | Repeat(_) | PlacedDocument(_)) || holds_graphics(c))
        };
        let clip_at = m.clipping_path_index();
        let mut members = m.children().into_iter().flatten().enumerate().filter(|(i, c)| clip_at != Some(*i) && expands(c)).peekable();
        if members.peek().is_none() {
            return hidden;
        }
        let parent = OutlineParent { node: m, child: m.id, outer: output.parent, area };
        // The conversion reports the effects that can't be applied in full.
        effects::measuring_effects(|| {
            let shown = OutlineOutput { parent: Some(&parent), ..output }.member_area();
            if shown.anywhere || (shown.clip.is_none() && output.regions.is_none()) {
                return;
            }
            let boxes = self.doc.symbol_boxes();
            hidden.extend(members.filter_map(|(i, c)| {
                let bounds = vectorcraft_render::painted_bounds_with(&boxes, c)?;
                shown.hides(bounds, output.regions).then_some(i)
            }));
        });
        hidden
    }

    /// Clip group or clipping layer `n` with its clipping path separated from what that path paints
    /// ([`effects::expand_clipping`]) when one of the strokes it paints has a brush: brush art can
    /// reach past the path's own bounds and have transparency of its own. `None` for any other.
    fn separate_brushed_clip(&self, n: &Node) -> Option<Node> {
        let clip = n.clipping_path().filter(|c| c.visible)?;
        let mut brushed = false;
        clip.walk(&mut |c| {
            brushed |= c.appearance.items.iter().any(|i| {
                matches!(i, super::AppearanceItem::Stroke(s) if crate::outline::outlinable(s) && stroke_brush(&self.doc, &self.brushes, s).is_some())
            });
        });
        if brushed && clip.clip_paint().stroke.is_some() { effects::expand_clipping(n) } else { None }
    }

    /// Clip group or clipping layer `n` with the glyph clip separate from the frame and run artwork,
    /// before they are outlined, or with the brushed strokes its clipping path paints separate from
    /// that path ([`Self::separate_brushed_clip`]) unless strokes are kept. `None` for any other, and
    /// in a clipping path, where a clip group gives only its region.
    fn separate_painted_clip(&self, n: &Node) -> Option<Node> {
        if self.clipping {
            return None;
        }
        effects::separate_type_clip(n).or_else(|| if self.preserve_strokes { None } else { self.separate_brushed_clip(n) })
    }

    /// Live object `placed` evaluated into a group as the canvas draws it: an envelope bends the art of
    /// the symbol instances in it, and with its options the strokes, effects and pattern tiles.
    /// Return the fresh ids of paths, compounds, groups and layers that could not be baked before
    /// bending, so the caller can keep their strokes and report the failure. In a clipping path only the
    /// shapes count: strokes and symbol instances do not clip, and an envelope drops the opacity
    /// masks of its contents and with Distort Appearance bends its paths with their geometry effects
    /// applied. The work counts toward the budget that symbol instances share. `None`
    /// past it.
    fn live_art(&mut self, placed: &Node, output: Option<OutlineOutput<'_>>) -> Option<(Node, BTreeSet<NodeId>)> {
        use vectorcraft_doc::live::{expanded_group_charged, generation_refusals};

        let xf = self.placed_xf;
        let effect_scale = effects::effect_reach(xf);
        let in_file = art_in_file(placed, xf, effect_scale);
        let moved = in_file.is_some();
        // What the object's own mask draws is counted with the art around the object. The caller
        // carries the mask and the object's effects from the placed object.
        let unmasked = self.in_placed.then(|| {
            let mut n = in_file.unwrap_or_else(|| placed.clone());
            n.extras_mut().mask = None;
            n
        });
        let n = unmasked.as_ref().unwrap_or(placed);
        let before = generation_refusals();
        let finish = |sc: &mut Self, mut art: Node, failures| {
            if generation_refusals() != before {
                return None;
            }
            if sc.in_placed {
                let place = |art: &mut Node| {
                    if moved {
                        effects::place_from_file(art, xf, effect_scale);
                    }
                };
                // Only an envelope draws the instances in the masks it bends. Those in other masks are
                // still there, in every copy and step.
                let mut left = sc.symbol_nodes_left;
                let masks_fit = sc.draw_mask_art(&mut art, &mut left, false, output, &placed.appearance.effects, &|art| {
                    place(art);
                    // A distorted Repeater's boundary effects run before its own effects.
                    let first = std::mem::take(&mut art.appearance.effects);
                    art.take_effects_as_group(placed);
                    art.appearance.effects.splice(0..0, first);
                });
                sc.symbol_nodes_left = left;
                if !masks_fit {
                    return None;
                }
                place(&mut art);
            }
            Some((art, failures))
        };
        let doc = &self.doc;
        let mut left = usize::try_from(self.symbol_nodes_left).unwrap_or(usize::MAX);
        if self.clipping {
            let art = expanded_group_charged(n, effects::clip_region_hooks(Some(doc)), &mut left);
            self.symbol_nodes_left = left as u64;
            return art.and_then(|(art, _)| finish(self, art, BTreeSet::new()));
        }
        let failed_bakes = std::cell::RefCell::new(BTreeSet::new());
        let next_id = std::cell::Cell::new(doc.peek_next_id());
        let bake = |c: &Node| {
            if failed_bakes.borrow().contains(&c.id) {
                return None;
            }
            let try_bake = |c: &Node| match bake_noting_inks(doc, c)? {
                None => effects::try_live_outlines(|| effects::bake_container_appearance(Some(doc), c, true)),
                baked => Ok(baked),
            };
            let baked = try_bake(c).or_else(|error| match crate::outline::without_transparent_strokes(c) {
                std::borrow::Cow::Owned(shown) => try_bake(&shown),
                std::borrow::Cow::Borrowed(_) => Err(error),
            });
            match baked {
                Ok(art) => art,
                Err(_) => {
                    let id = NodeId(next_id.get());
                    next_id.set(id.0.saturating_add(1));
                    failed_bakes.borrow_mut().insert(id);
                    Some(Node { id, ..c.clone() })
                }
            }
        };
        let (art, inks) = noting_inks(|| effects::expanded_live_group_charged_with(Some(doc), n, &bake, &mut left));
        self.doc.raise_next_id(next_id.get());
        self.symbol_nodes_left = left as u64;
        let art = finish(self, art?.0, failed_bakes.into_inner())?;
        self.note_output_inks(placed, output, inks);
        Some(art)
    }

    /// Keeps the ink notes of art that shows on [`Self::note_regions`] through its clipping masks.
    fn note_output_inks(&mut self, n: &Node, output: Option<OutlineOutput<'_>>, inks: InkNotes) {
        if inks == InkNotes::default() {
            return;
        }
        if self.shows_on_note_regions(n, output) {
            note_inks(inks);
        } else {
            self.inks_elsewhere = true;
        }
    }

    /// Whether `n` shows on [`Self::note_regions`] through its clipping masks.
    fn shows_on_note_regions(&self, n: &Node, output: Option<OutlineOutput<'_>>) -> bool {
        output.is_none_or(|o| !OutlineOutput { regions: self.note_regions.as_deref(), ..o }.misses_with_masks(&self.doc, n))
    }

    /// Count an effect left incomplete in `art`, the brush art made of the strokes of `n`, when `n` shows in
    /// the output. Art that is only looked at is drawn by its writer, which counts it, and art that is set
    /// apart, such as a pattern tile that nothing paints with, cannot show.
    fn note_brush_effects(&self, n: &Node, output: Option<OutlineOutput<'_>>, art: &Node) {
        if !self.inspecting && !self.apart && self.ancestor_opacity > 0.0 {
            crate::outline::note_incomplete_brush_art(&self.doc, art, || self.shows_on_note_regions(n, output));
        }
    }

    /// [`effects::draw_rendered_mask_art`] for `n` where the art is being converted, which `place` moves from
    /// its file's coordinates to the document's, with the effects around it. An enclosing group at 0%
    /// opacity hides `n`, and masks do not change a clipping region, so the masks stay as they are there.
    /// The masks of objects that miss `output` do too.
    /// The masks in a blend, envelope or repeat stay as they are too, for [`Self::live_art`] to draw in
    /// the copies that reach `output`, unless `live_members` or preparation, which keeps live objects.
    ///
    /// `after` is the effects applied to `n` later.
    fn draw_mask_art(
        &self,
        n: &mut Node,
        left: &mut u64,
        live_members: bool,
        output: Option<OutlineOutput<'_>>,
        after: &[Effect],
        place: &dyn Fn(&mut Node),
    ) -> bool {
        if self.ancestor_opacity <= 0.0 || self.clipping {
            return true;
        }
        let draw = |n: &mut Node, left: &mut u64, shown: &dyn Fn(&[usize]) -> bool| {
            effects::draw_rendered_mask_art(&self.doc, n, left, self.parent_knockout, after, shown)
        };
        let live_members = live_members || self.preparing;
        if live_members && output.is_none() {
            return draw(n, left, &|_| true);
        }
        let art = n.clone();
        // Looked for only when there is a mask to draw.
        let in_output = std::cell::OnceCell::new();
        let shown = |at: &[usize]| {
            let find = || {
                let mut found = BTreeSet::new();
                let Some(output) = output else {
                    self.masks_in_output(&art, None, live_members, &mut vec![], &mut found);
                    return found;
                };
                let mut placed = art.clone();
                place(&mut placed);
                let enclosing = output.enclosing();
                let output = OutlineOutput { enclosing: Some(&enclosing), ..output };
                // Effects around the art, other than color changes and moves, can draw any of it anywhere they reach.
                let mut outer = std::iter::successors(output.parent, |p| p.outer).map(|p| p.node).chain(enclosing.iter().map(|(n, _)| *n));
                if !outer.any(effects_mix_members) {
                    self.masks_in_output(&placed, Some(output), live_members, &mut vec![], &mut found);
                } else if !output.misses(&self.doc, &placed) {
                    self.masks_in_output(&placed, None, live_members, &mut vec![], &mut found);
                }
                found
            };
            in_output.get_or_init(find).contains(at)
        };
        draw(n, left, &shown)
    }

    /// Add to `found` where in the art the objects of `n` with an opacity mask that reach `output` are,
    /// all of them without `output`: `at` is where `n` is, as the index of a member at each level. A
    /// live object or an object with effects ([`effects_mix_members`]) can draw its members elsewhere,
    /// so they count wherever it reaches. Those of a blend, envelope or repeat count only with `live_members`.
    fn masks_in_output(
        &self,
        n: &Node,
        output: Option<OutlineOutput<'_>>,
        live_members: bool,
        at: &mut Vec<usize>,
        found: &mut BTreeSet<Vec<usize>>,
    ) {
        let output = match output {
            Some(o) if vectorcraft_doc::live::is_live(n) || effects_mix_members(n) => {
                let mut any = false;
                n.walk(&mut |c| any |= masked(c));
                if !any || o.misses(&self.doc, n) {
                    return;
                }
                None
            }
            output => output,
        };
        if masked(n) && output.is_none_or(|o| !o.misses(&self.doc, n)) {
            found.insert(at.clone());
        }
        if !live_members && matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_)) {
            return;
        }
        let area = OnceCell::new();
        for (i, c) in n.children().into_iter().flatten().enumerate().filter(|(_, c)| c.visible) {
            let parent = OutlineParent { node: n, child: c.id, outer: output.and_then(|o| o.parent), area: &area };
            at.push(i);
            self.masks_in_output(c, output.map(|o| OutlineOutput { parent: Some(&parent), ..o }), live_members, at, found);
            at.pop();
        }
    }

    /// [`live_clip_region`], counted toward the budget that symbol instances and live objects share.
    pub fn live_clip_region(&mut self, n: &Node) -> Result<Option<Node>, TooManyLiveObjects> {
        live_clip_region(n, &mut self.symbol_nodes_left)
    }

    /// Keep the first error that reaches the output, including requested stroke outlines.
    /// Return whether `n` can show, independently of which error is kept.
    fn report(&mut self, n: &Node, output: Option<OutlineOutput<'_>>, error: EngineError) -> bool {
        self.report_in(n, None, output, error)
    }

    /// [`Self::report`] for a fault in the part of `n` inside `bounds`, or in all of `n`.
    fn report_in(&mut self, n: &Node, bounds: Option<Vec<Rect>>, output: Option<OutlineOutput<'_>>, error: EngineError) -> bool {
        let transparent = self.transparent(n);
        let misses = |o: OutlineOutput<'_>| {
            let painted = |n: &Node| vectorcraft_render::painted_bounds(&self.doc, n);
            let mut bounds = bounds.unwrap_or_else(|| painted(n).into_iter().collect());
            // Outlining every stroke also needs the strokes that masks hide.
            let in_masks = !self.o.strokes_to_outlines;
            if in_masks && !self.parent_knockout && !self.in_shapes {
                keep_in_mask(n, &mut bounds, painted);
            }
            o.misses_bounds(&self.doc, bounds, in_masks)
        };
        if (transparent && !self.o.strokes_to_outlines) || output.is_some_and(misses) {
            return false;
        }
        if self.outline_error.is_none() {
            self.outline_error = Some(error);
        }
        !transparent
    }

    /// [`Self::report`] when `n` is a group or layer whose appearance could not be baked before an
    /// envelope bent it. It counts wherever the group or layer paints, also when a single stroke in it
    /// is at fault: its effects and its own fills and strokes then apply to the bent art instead of
    /// bending with it, which puts every member in the wrong place.
    fn report_failed_container(&mut self, n: &Node, output: Option<OutlineOutput<'_>>) {
        let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        if container && !self.preserve_strokes && !self.preparing && self.failed_bakes.contains(&n.id) {
            self.report(n, output, EngineError::Other(crate::outline::OUTLINE_TOO_COMPLEX.into()));
        }
    }

    /// The art that instance `n` of `symbol` shows, in one group. `None` when it shows none or when the
    /// art does not fit in the object limit. `faces` is that of [`instance_group_as_drawn`].
    fn instance_art(&mut self, n: &Node, symbol: &str, output: Option<OutlineOutput<'_>>, faces: bool) -> Option<Node> {
        if self.symbol_nodes_left == 0 {
            // A missing symbol draws nothing.
            if self.doc.symbols.iter().any(|s| s.name == symbol) {
                self.refuse_symbol(n, None, output);
            }
            return None;
        }
        // The canvas draws the instance in the placed file's coordinates, then places it: the
        // strokes, effects, pattern tiles and unlinked masks of the symbol's art go along.
        let effect_scale = effects::effect_reach(self.placed_xf);
        let in_file = art_in_file(n, self.placed_xf, effect_scale);
        let (mut group, _) = instance_group_as_drawn(&self.doc, in_file.as_ref().unwrap_or(n), faces)?;
        // What the instance's own mask draws is counted with the art around the instance.
        let mut own_mask = if self.in_placed { group.extras_mut().mask.take() } else { None };
        let mut count = group.count_with_masks() as u64;
        if self.in_placed {
            count = self.draw_instance_masks(n, &mut group, count, in_file.is_some(), output)?;
        }
        let fits = count <= self.symbol_nodes_left;
        self.symbol_nodes_left = self.symbol_nodes_left.saturating_sub(count);
        if !fits {
            self.refuse_symbol(n, None, output);
            return None;
        }
        if self.in_placed {
            if in_file.is_some() {
                if self.preparing && !vectorcraft_doc::node::keeps_gradient_fit(self.placed_xf) && holds_visible_effects(&group) {
                    self.effects_follow_axes = true;
                }
                effects::place_from_file(&mut group, self.placed_xf, effect_scale);
                // The instance's own mask is already placed.
                own_mask = n.extras().mask.clone();
            }
            group.extras_mut().mask = own_mask;
        }
        Some(group)
    }

    /// Draw the opacity masks in `group`, the art of symbol instance `n`, and return how many objects
    /// `group` counts with them, where `count` is its count before. `from_file` says that the art still
    /// has the coordinates of the placed file. `None` when the masks do not fit in the object limit.
    fn draw_instance_masks(&mut self, n: &Node, group: &mut Node, count: u64, from_file: bool, output: Option<OutlineOutput<'_>>) -> Option<u64> {
        let limit = self.symbol_nodes_left;
        // Taken from the budget with the rest of the art by the caller.
        let mut left = limit;
        let (xf, effect_scale) = (self.placed_xf, effects::effect_reach(self.placed_xf));
        let masks_fit = self.draw_mask_art(group, &mut left, false, output, &[], &|art| {
            if from_file {
                effects::place_from_file(art, xf, effect_scale);
            }
        });
        let drawn = count.saturating_add(limit - left);
        // Art that fits without what its masks draw is past the limit because of them.
        if !masks_fit || count <= limit && drawn > limit {
            self.symbol_nodes_left = left;
            self.live_refused |= self.report(n, output, EngineError::Other(TOO_MANY_MASK_OBJECTS.into()));
            return None;
        }
        Some(drawn)
    }

    /// Record that symbol instance `n`, or one in a pattern tile that placed document `n` paints with
    /// inside `bounds`, stays as it is because its art is past the object limit. Preparation only looks
    /// for transparency, which `symbols_refused` answers.
    fn refuse_symbol(&mut self, n: &Node, bounds: Option<Vec<Rect>>, output: Option<OutlineOutput<'_>>) {
        // Many instances can follow the first one past the limit, and measuring each takes time. One that
        // cannot show counts only where every stroke is outlined.
        if !self.preparing && !self.refusal_recorded() && (!self.apart || self.o.strokes_to_outlines) {
            self.live_refused |= self.report_in(n, bounds, output, EngineError::Other(TOO_MANY_SYMBOL_OBJECTS.into()));
        }
        self.symbols_refused = true;
    }

    /// Whether another object past the limit adds nothing to what the root being converted reports.
    fn refusal_recorded(&self) -> bool {
        self.live_refused && self.outline_error.is_some()
    }

    /// The patterns `names` and those that show one of them in their tiles.
    fn with_tiles_showing(&self, mut names: BTreeSet<String>) -> BTreeSet<String> {
        while !names.is_empty() {
            let shows = |a: &Arc<Node>| !self.tile_bounds(&names, a, false).is_empty();
            let patterns = self.doc.patterns.iter().filter(|p| !names.contains(&p.name));
            let more: Vec<String> = patterns.filter(|p| p.art.iter().any(shows)).map(|p| p.name.clone()).collect();
            if more.is_empty() {
                break;
            }
            names.extend(more);
        }
        names
    }

    /// Where plain art `n` shows a pattern of [`Self::refused_tiles`].
    fn refused_tile_bounds(&self, n: &Node, parent_knockout: bool) -> Vec<Rect> {
        self.tile_bounds(&self.refused_tiles, n, parent_knockout)
    }

    /// Where plain art `n` shows a pattern of `names`.
    fn tile_bounds(&self, names: &BTreeSet<String>, n: &Node, parent_knockout: bool) -> Vec<Rect> {
        if names.is_empty() {
            return vec![];
        }
        let counts = |c: &Node, drawn: Drawn| paints_pattern_of(c, names, drawn);
        self.shown_bounds(&Sought { symbols: &self.doc.symbol_boxes(), counts: &counts, in_shapes: self.in_shapes }, n, parent_knockout)
    }

    /// Whether `art`, the plain art of a pattern tile, shows a symbol instance that was left as it is.
    fn shows_instance(&self, art: &[Arc<Node>]) -> bool {
        let instance =
            |n: &Node, _: Drawn| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.doc.symbols.iter().any(|s| s.name == *symbol));
        let sought = Sought { symbols: &self.doc.symbol_boxes(), counts: &instance, in_shapes: false };
        art.iter().any(|n| !self.shown_bounds(&sought, n, false).is_empty())
    }

    /// Where the opacity mask of `n` shows art that could not be baked before the current live
    /// object bent it. Masks are drawn whole, so [`Self::plain_in`] does not visit their art.
    fn failed_mask_bounds(&self, n: &Node) -> Vec<Rect> {
        if self.failed_bakes.is_empty() {
            return vec![];
        }
        let counts = |c: &Node, _: Drawn| self.failed_bakes.contains(&c.id);
        self.shown_mask_bounds(&Sought { symbols: &self.doc.symbol_boxes(), counts: &counts, in_shapes: false }, n)
    }

    /// Where the opacity mask of `n` shows the objects that are `sought` ([`Self::shown_bounds`]), inside
    /// what `n` paints. A path without paint and effects shows nothing through its mask. Nor does an
    /// object at 0% opacity: in a knockout group its shape removes the art below it without the mask.
    /// Outlining every stroke still needs the strokes in that mask. The art of a mask draws even when it
    /// is hidden, the objects in it only when they are visible.
    fn shown_mask_bounds(&self, sought: &Sought<'_, '_>, n: &Node) -> Vec<Rect> {
        if n.opacity <= 0.0 && !self.o.strokes_to_outlines {
            return vec![];
        }
        let paints = || {
            !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || has_effects(n) || n.appearance.items.iter().any(effects::paints)
        };
        let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled && paints()) else { return vec![] };
        // The objects around `n` do not draw with the shapes in its mask.
        let mut bounds = self.shown_bounds(&Sought { in_shapes: false, ..*sought }, &mask.drawn_art(), false);
        if !bounds.is_empty() {
            let painted = vectorcraft_render::painted_bounds_with(sought.symbols, n).unwrap_or(Rect::ZERO);
            bounds.retain_mut(|b| {
                *b = b.intersect(painted);
                b.area() > 0.0
            });
        }
        bounds
    }

    /// Report the art in the opacity mask of `n` that could not be baked ([`Self::failed_mask_bounds`]).
    /// Masks do not change a clipping region.
    fn report_failed_mask(&mut self, n: &Node, output: Option<OutlineOutput<'_>>) {
        if self.clipping {
            return;
        }
        let failed = self.failed_mask_bounds(n);
        if !failed.is_empty() {
            self.report_in(n, Some(failed), output, EngineError::Other(crate::outline::OUTLINE_TOO_COMPLEX.into()));
        }
    }

    /// Where `n` shows art that could not be baked.
    #[cfg(test)]
    fn failed_bake_bounds(&self, n: &Node, parent_knockout: bool) -> Vec<Rect> {
        let counts = |c: &Node, _: Drawn| self.failed_bakes.contains(&c.id);
        self.shown_bounds(&Sought { symbols: &self.doc.symbol_boxes(), counts: &counts, in_shapes: false }, n, parent_knockout)
    }

    /// Where `n` shows the objects in it that are `sought`, inside the clip groups and the clipping opacity
    /// masks of `n`, and in its opacity masks. Art at 0% opacity shows only in a knockout group
    /// (`parent_knockout`), where it removes the art below it, also outside its mask. A live object can
    /// draw its members anywhere it paints.
    fn shown_bounds(&self, sought: &Sought<'_, '_>, n: &Node, parent_knockout: bool) -> Vec<Rect> {
        self.shown_in(sought, n, parent_knockout).0
    }

    /// [`Self::shown_bounds`], and whether `n` holds such objects, whatever its clip groups hide.
    /// Both come from one pass: a second one would double the work at every level of nested masks.
    fn shown_in(&self, sought: &Sought<'_, '_>, n: &Node, parent_knockout: bool) -> (Vec<Rect>, bool) {
        let (mut bounds, holds) = self.unmasked_bounds(sought, n, parent_knockout);
        // Outlining every stroke also needs the strokes that masks hide.
        if !parent_knockout && !sought.in_shapes && !self.o.strokes_to_outlines {
            keep_in_mask(n, &mut bounds, |art| vectorcraft_render::painted_bounds_with(sought.symbols, art));
        }
        (bounds, holds)
    }

    /// [`Self::shown_in`], also outside the clipping opacity mask of `n` itself.
    fn unmasked_bounds(&self, sought: &Sought<'_, '_>, n: &Node, parent_knockout: bool) -> (Vec<Rect>, bool) {
        #[cfg(test)]
        FAILED_BAKE_VISITS.with(|count| count.set(count.get() + 1));
        if !n.visible || (n.opacity <= 0.0 && !parent_knockout) {
            return (vec![], false);
        }
        let painted = || -> Vec<Rect> { vectorcraft_render::painted_bounds_with(sought.symbols, n).into_iter().collect() };
        if (sought.counts)(n, if parent_knockout { Drawn::Knockout } else { Drawn::Plain }) {
            return (painted(), true);
        }
        let mut bounds = self.shown_mask_bounds(sought, n);
        let mut holds = !bounds.is_empty();
        // The members of a compound path only shape it.
        if matches!(n.kind, NodeKind::Compound { .. }) {
            return (bounds, holds);
        }
        let members = n.children().map_or(&[][..], |ch| ch.as_slice());
        let knockout = n.knocks_out(parent_knockout);
        let sought = &Sought { in_shapes: sought.in_shapes || draws_member_shapes(n), ..*sought };
        if vectorcraft_doc::live::is_live(n) {
            for c in members {
                let (shows, held) = if matches!(n.kind, NodeKind::Blend { .. }) {
                    let shows = any_with_drawn_masks(c, &|c| (sought.counts)(c, Drawn::InBlend));
                    (shows, shows)
                } else {
                    let (inner, held) = self.shown_in(sought, c, knockout);
                    (!inner.is_empty(), held)
                };
                if shows {
                    return (painted(), true);
                }
                holds |= held;
            }
            return (bounds, holds);
        }
        // The members that the clipping path clips go through the clip and the effects of `n` together:
        // each pass can measure all of `n`.
        let paints = |c: &Node| {
            let paint = c.clip_paint();
            paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()
        };
        // A clipping path without paint gives only its region.
        if let Some(c) = n.clipping_path().filter(|c| paints(c)) {
            let (inner, held) = self.shown_in(sought, c, knockout);
            holds |= held;
            bounds.extend(member_bounds_in(&self.doc, n, false, inner, false));
        }
        let mut shown = vec![];
        for c in members_beside_clip(n) {
            let (inner, held) = self.shown_in(sought, c, knockout);
            holds |= held;
            shown.extend(inner);
        }
        bounds.extend(member_bounds_in(&self.doc, n, n.clips(), shown, false));
        // A Pathfinder effect also takes the art that a clip in its group hides
        // ([`OutlineOutput::misses_bounds`]).
        if bounds.is_empty() && holds && effects::has_pathfinder(n) {
            bounds = painted();
        }
        (bounds, holds)
    }

    /// The knockout setting of `m`, the evaluated group of object `n`. The steps of a blend object
    /// knock each other out as its setting and the group around it say; the pieces of any other
    /// object never do. The object stays one element of the group around it, as on the canvas, so
    /// `m` is never neutral.
    fn pieces_knockout(&self, n: &Node, m: &Node) -> Knockout {
        let blend = matches!(n.kind, NodeKind::Blend { .. });
        if blend && m.knockout.resolve(self.parent_knockout) && vectorcraft_doc::blend::knockout_shows(m) { Knockout::On } else { Knockout::Off }
    }

    /// Type `n` as [`outlined_text_as_drawn`] gives it. The art of its inline graphics counts toward
    /// the limit on symbol art. Past it, they are instances of their symbols.
    fn outlined_type(&mut self, n: &Node, faces: bool) -> Option<Node> {
        if !holds_graphics(n) || n.projection().is_some() {
            return outlined_text_as_drawn(&self.doc, n, faces);
        }
        let left = self.symbol_nodes_left;
        let art = (left > 0).then(|| with_three_d_art(faces, || outlined_text_with_marked_graphics(&self.doc, n))).flatten();
        let Some((count, mut art)) = art.map(|art| (art.count_with_masks() as u64, art)).filter(|(count, _)| *count <= left) else {
            return outlined_text_with_instances(&self.doc, n);
        };
        self.symbol_nodes_left -= count;
        // The marks tell the images of the graphics from the color glyphs of the type.
        self.note_made_images(&art);
        effects::unmark_inlines(&mut art);
        Some(art)
    }

    /// `art`, which object `n` is drawn as, with the text wrap options of `n` ([`carry_wrap`]). Art
    /// prepared as editable objects keeps those it was made with.
    fn with_wrap_of(&self, n: &Node, mut art: Node) -> Node {
        if !self.preparing {
            carry_wrap(n, &mut art);
        }
        art
    }

    fn plain_inner(&mut self, n: &Node, output: Option<OutlineOutput<'_>>) -> Arc<Node> {
        match self.plain_start(n, output) {
            PlainStart::Done(plain) => plain,
            PlainStart::Instead(art) => self.plain_shared(&art, output),
            PlainStart::Members(m, failed_bakes) => self.with_plain_members(n, m, failed_bakes, output),
        }
    }

    /// What `n` itself becomes, before its members are converted ([`Self::with_plain_members`]).
    #[inline(never)]
    fn plain_start(&mut self, n: &Node, output: Option<OutlineOutput<'_>>) -> PlainStart {
        if let Some(group) = self.separate_painted_clip(n) {
            return PlainStart::Instead(Arc::new(group));
        }
        if self.clipping {
            match self.live_clip_region(n) {
                Ok(Some(region)) => return PlainStart::Done(Arc::new(region)),
                Ok(None) => {}
                Err(TooManyLiveObjects) => {
                    self.clip_refused = true;
                    return PlainStart::Done(shared_copy(n));
                }
            }
        }
        self.report_failed_mask(n, output);
        let mut failed_bakes = None;
        let faces = self.faces.inside(n).any();
        let made = match &n.kind {
            NodeKind::Text(_) if self.clipping => outlined_clipping_text(&self.doc, n),
            NodeKind::Text(_) => self.outlined_type(n, faces),
            NodeKind::SymbolInstance { symbol, .. } => self.instance_art(n, symbol, output, faces),
            NodeKind::PlacedDocument(p) => self.placed_art(n, p, output),
            // Its members are converted next, so a live object that reads them as they are is
            // evaluated first.
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_)
                if !self.preparing || (!self.inspecting && reads_source_kinds(n)) =>
            {
                let Some((expanded, failures)) = self.live_art(n, output) else {
                    if self.clipping {
                        self.clip_refused = true;
                    } else {
                        self.live_refused |= self.report(n, output, EngineError::Other(TOO_MANY_LIVE_OBJECTS.into()));
                    }
                    return PlainStart::Done(shared_copy(n));
                };
                failed_bakes = Some(failures);
                Some(carried_live_art(&self.doc, n, expanded, self.clipping))
            }
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
                let brushed = n
                    .appearance
                    .items
                    .iter()
                    .any(|i| matches!(i, super::AppearanceItem::Stroke(s) if s.brush.is_some() && crate::outline::outlinable(s)));
                if self.preserve_strokes || (self.preparing && !brushed) {
                    None
                } else if self.failed_bakes.contains(&n.id) {
                    self.report(n, output, EngineError::Other(crate::outline::OUTLINE_TOO_COMPLEX.into()));
                    None
                } else {
                    let (outlined, inks) = noting_inks(|| in_one_set(|| try_outline_strokes_with_retry(&mut self.doc, &self.brushes, n)));
                    self.note_output_inks(n, output, inks);
                    match outlined {
                        // A brush can paint a single piece that stands for the path itself: a symbol
                        // instance, type or live object, which needs converting like any other art.
                        Ok((Some(art), _)) if brushed => {
                            self.note_brush_effects(n, output, &art);
                            let art = self.with_wrap_of(n, art);
                            let knockout = if art.is_container() { Knockout::Off } else { art.knockout };
                            return PlainStart::Instead(Arc::new(Node { knockout, ..art }));
                        }
                        Ok((outlined, filtered)) => outlined.or(filtered),
                        Err(error) => {
                            self.report(n, output, error);
                            None
                        }
                    }
                }
            }
            _ => {
                self.report_failed_container(n, output);
                None
            }
        };
        let made = made.map(|m| self.with_wrap_of(n, m));
        let placed_preparation = self.preparing && matches!(n.kind, NodeKind::PlacedDocument(_));
        let mut m = match made {
            // The pieces of any object but a blend never knock each other out. Coverage retains a
            // placement's existing compositing boundary instead of creating a new one.
            Some(m) if m.is_container() && !placed_preparation => Node { knockout: self.pieces_knockout(n, &m), ..m },
            Some(m) => m,
            None => n.clone(),
        };
        // What a clipping path becomes (type's outlines, outlined strokes, expanded art) stays its
        // clip's clipping path, wherever it lies among the members.
        if n.is_clipping_path() {
            m.set_clipping_path(true);
        }
        PlainStart::Members(Arc::new(m), failed_bakes)
    }

    /// `m`, which `n` became ([`Self::plain_start`]), with its members as plain art. `failed_bakes` are the
    /// objects in it that could not be baked. It is on the stack once for each level of the art.
    fn with_plain_members(
        &mut self,
        n: &Node,
        mut m: Arc<Node>,
        failed_bakes: Option<BTreeSet<NodeId>>,
        output: Option<OutlineOutput<'_>>,
    ) -> Arc<Node> {
        let previous = self.preserve_strokes;
        let outer_faces = self.faces;
        self.faces = outer_faces.inside_made(n, &m);
        let _shapes = effects::TypeOnOnePath::in_members_of(&m);
        let preserve_strokes = previous || (self.preparing && !self.inspecting && vectorcraft_doc::live::is_drawn_live(&m));
        let (boundary, undrawn_boundary) = repeater_boundary(&m);
        let clip_at = m.clipping_path_index();
        let clipping = self.clipping;
        if !matches!(m.kind, NodeKind::Compound { .. })
            && let Some(ch) = m.children()
        {
            let previous_failed_bakes = failed_bakes.map(|failures| std::mem::replace(&mut self.failed_bakes, failures));
            let (ancestor_opacity, parent_knockout) = (self.ancestor_opacity, self.parent_knockout);
            let (in_shapes, shapes) = (self.in_shapes, self.in_shapes || draws_member_shapes(&m));
            // A live clipping path paints nothing itself, so without other art that can show its work
            // takes nothing from the art that shows, and its refusal is no error.
            let knockout = m.knocks_out(parent_knockout);
            let clips_nothing = clip_at.is_some() && !clipping && !self.painted_clips.contains(&n.id) && !region_shows(&m, parent_knockout);
            // A clip container with nothing visible in it does not need its region, unless it is in a
            // clipping path itself or paints in the region.
            let region_used = !clips_nothing || ch.iter().any(|c| c.visible);
            let mut unused_refused = false;
            let area = OnceCell::new();
            let hidden = self.hidden_members(&m, &area, output);
            // The art made for a member stays marked for the operation, which takes its shapes later.
            let _marks = effects::holds_pathfinder(&m).then(vectorcraft_doc::intertwine::MarkRaised::enter);
            let mut children: Vec<Arc<Node>> = Vec::with_capacity(ch.len());
            for (i, c) in ch.iter().enumerate() {
                let is_clip = clip_at == Some(i);
                // Only the clipping path of a nested clip group gives its region: the others do not show.
                if clipping && matches!(m.kind, NodeKind::Group { clip: true, .. }) && !is_clip {
                    children.push(c.clone());
                    continue;
                }
                if self.inspecting && boundary && i + 1 == ch.len() {
                    children.push(unpainted_boundary(c, undrawn_boundary));
                    continue;
                }
                if !parent_knockout {
                    self.ancestor_opacity *= m.opacity;
                }
                (self.parent_knockout, self.in_shapes) = (knockout, shapes);
                self.preserve_strokes = preserve_strokes || is_clip || (boundary && i + 1 == ch.len());
                self.clipping = clipping || is_clip;
                let parent = OutlineParent { node: &m, child: c.id, outer: output.and_then(|o| o.parent), area: &area };
                let output_here = output.map(|o| OutlineOutput { parent: Some(&parent), ..o });
                if is_clip && !clipping {
                    self.report_painted_clip(c, output_here);
                }
                let apart = self.set_apart(self.apart || hidden.contains(&i) || (clips_nothing && is_clip));
                let child = if is_clip && matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
                    // The clipping path stays intact. The region that its effects leave is only
                    // looked at to find one that can't be applied in full, where the region shows
                    // or something around it takes its shape.
                    if effects::requires_whole_effects() && (!clips_nothing || shapes) && effects::needs_bake(c) {
                        effects::clip_outline(c);
                    }
                    shared_copy(c)
                } else if is_clip && !c.visible && vectorcraft_doc::live::subtree_has_live(c) {
                    self.hidden_clip(c, region_used)
                } else {
                    self.plain_shared(c, output_here)
                };
                self.set_apart(apart);
                self.clipping = clipping;
                (self.ancestor_opacity, self.parent_knockout, self.in_shapes) = (ancestor_opacity, parent_knockout, in_shapes);
                // Report against the outermost clip container before visiting its other children.
                if !self.clipping && std::mem::take(&mut self.clip_refused) {
                    if clips_nothing {
                        unused_refused = true;
                    } else {
                        self.live_refused |= self.report(n, output, EngineError::Other(TOO_MANY_LIVE_OBJECTS.into()));
                    }
                }
                children.push(child);
            }
            if unused_refused && let Some(at) = clip_at {
                clip_around_art(&mut children, at);
            }
            if let Some(previous) = previous_failed_bakes {
                self.failed_bakes = previous;
            }
            let made = Arc::make_mut(&mut m);
            // An envelope maps from the box of its content, and the members as art can have another one.
            let source = vectorcraft_doc::live::envelope_source(made);
            if let Some(ch) = made.children_mut() {
                *ch = children;
            }
            vectorcraft_doc::live::keep_envelope_source(made, source);
        }
        self.preserve_strokes = previous;
        self.faces = outer_faces;
        self.clipping = clipping;
        m
    }

    /// Report the strokes of the opacity masks that could not be outlined where `c`, a clipping path, paints:
    /// what it paints, as a path or in pieces, shows through its mask.
    #[inline(never)]
    fn report_painted_clip(&mut self, c: &Node, output: Option<OutlineOutput<'_>>) {
        let (failed, paint) = (self.failed_mask_bounds(c), c.clip_paint());
        if !failed.is_empty() && (paint.fill.is_some() || paint.stroke.is_some()) {
            self.report_in(c, Some(failed), output, EngineError::Other(crate::outline::OUTLINE_TOO_COMPLEX.into()));
        }
    }

    /// Hidden live clipping path `c` as plain art. It supplies only the geometry it clips by. Without
    /// `region_used` it is an empty path, so nothing evaluates it later either.
    #[inline(never)]
    fn hidden_clip(&mut self, c: &Node, region_used: bool) -> Arc<Node> {
        let outline = if region_used {
            clip_outline_path(c, &mut self.symbol_nodes_left)
        } else {
            Ok(Some(Arc::new(Node::path(c.id, PathData::default(), Appearance::default()))))
        };
        match outline {
            Ok(Some(mut path)) => {
                let own = Arc::make_mut(&mut path);
                own.visible = false;
                own.name = c.name.clone();
                own.set_clipping_path(c.is_clipping_path());
                path
            }
            Ok(None) => shared_copy(c),
            Err(TooManyLiveObjects) => {
                self.clip_refused = true;
                shared_copy(c)
            }
        }
    }

    /// Prepare the pattern tiles `names` of the placed file that keeps its resources under `prefix` and
    /// is drawn as `g`. A tile that the file does not paint with cannot show, and none can where this
    /// placement cannot. One that does not fit in the budget then stays as it is, for a placement of
    /// the file that can show.
    fn prepare_tiles(&mut self, g: &Node, prefix: &str, names: Vec<String>) {
        // Every placement of the file paints with these tiles, so their type does not follow what
        // takes the paths of the groups around this one.
        let _shapes = effects::TypeOnOnePath::separate();
        // Resource tiles have their own coordinates and transparency context.
        let preserve_strokes = std::mem::replace(&mut self.preserve_strokes, false);
        let faces = std::mem::take(&mut self.faces);
        let ancestor_opacity = std::mem::replace(&mut self.ancestor_opacity, 1.0);
        let parent_knockout = std::mem::take(&mut self.parent_knockout);
        let in_shapes = std::mem::take(&mut self.in_shapes);
        let placed_xf = std::mem::replace(&mut self.placed_xf, Affine::IDENTITY);
        let in_placed = std::mem::take(&mut self.in_placed);
        // Another placement of the file, outside the clipping path, paints with these tiles too.
        let clipping = std::mem::take(&mut self.clipping);
        let outline_error = self.outline_error.take();
        let live_refused = std::mem::take(&mut self.live_refused);
        let symbols_refused = std::mem::take(&mut self.symbols_refused);
        let clip_refused = std::mem::take(&mut self.clip_refused);
        let apart = self.apart;
        let painted = if apart { BTreeSet::new() } else { self.painted_tiles(g, prefix) };
        for name in names {
            self.set_apart(apart || !painted.contains(&name));
            self.prepare_tile(name, apart);
            self.set_apart(apart);
        }
        let (refused, incomplete) = (std::mem::take(&mut self.refused_tiles), std::mem::take(&mut self.incomplete_tiles));
        self.refused_tiles = self.with_tiles_showing(refused);
        self.incomplete_tiles = self.with_tiles_showing(incomplete);
        self.outline_error = outline_error;
        self.live_refused = live_refused;
        self.symbols_refused = symbols_refused;
        self.clip_refused = clip_refused;
        self.clipping = clipping;
        self.preserve_strokes = preserve_strokes;
        self.faces = faces;
        (self.placed_xf, self.in_placed) = (placed_xf, in_placed);
        (self.ancestor_opacity, self.parent_knockout, self.in_shapes) = (ancestor_opacity, parent_knockout, in_shapes);
    }

    /// Replace the tile of the placed file's pattern `name` with its plain art. With `retry`, one past
    /// the object limit stays as it is and is noted in [`Self::unfit_tiles`].
    fn prepare_tile(&mut self, name: String, retry: bool) {
        let art = self.doc.patterns.iter().find(|p| p.name == name).map(|p| p.art.clone()).unwrap_or_default();
        (self.live_refused, self.symbols_refused) = (false, false);
        let mut plain_tile = || -> Vec<_> {
            art.iter()
                .map(|a| {
                    let baked = if self.preparing { None } else { bake_shown(&mut self.doc, a, ClearShape::default()) };
                    let tile = self.plain(baked.as_ref().unwrap_or(a));
                    // The fills of the placed art look for see-through images in the tiles.
                    self.note_made_images(&tile);
                    Arc::new(tile)
                })
                .collect()
        };
        // An effect that can't be applied in full counts where art shows the tile. An image
        // draws the tile from its live art, which finds the effect again, and
        // `tiles_expanded` looks for the tiles it takes apart.
        let (art, incomplete) =
            if effects::requires_whole_effects() { effects::noting_incomplete_effects(plain_tile) } else { (plain_tile(), false) };
        let symbols_refused = std::mem::take(&mut self.symbols_refused);
        if retry && (symbols_refused || self.live_refused) {
            self.unfit_tiles.insert(name);
            return;
        }
        if incomplete {
            self.incomplete_tiles.insert(name.clone());
        }
        if symbols_refused && self.shows_instance(&art) {
            self.refused_tiles.insert(name.clone());
        }
        if let Some(pattern) = self.doc.patterns.iter_mut().find(|p| p.name == name) {
            pattern.art = art;
        }
    }

    /// The patterns under `prefix` that `g`, the art of a placed file, can paint with, itself or through
    /// the file's brushes, symbols and other patterns. Hidden art counts too, but not a disabled opacity
    /// mask, which draws nothing.
    fn painted_tiles(&self, g: &Node, prefix: &str) -> BTreeSet<String> {
        use std::borrow::Cow;
        use vectorcraft_doc::placed_document::brushed_strokes;
        use vectorcraft_doc::swatches::{graph_paints, node_paints, override_paints};

        use crate::outline::StrokeBrush;
        use crate::spots::{own_symbols, walk_with_enabled_masks};

        let mut pattern_art = HashMap::new();
        for pattern in &self.doc.patterns {
            pattern_art.entry(pattern.name.as_str()).or_insert(pattern.art.as_slice());
        }
        let mut symbol_art = HashMap::new();
        for symbol in &self.doc.symbols {
            symbol_art.entry(symbol.name.as_str()).or_insert(&*symbol.art);
        }
        let mut brush_art = HashMap::new();
        for brush in &self.brushes {
            brush_art.entry(brush.name.as_str()).or_insert_with(|| brush.art());
        }

        let mut names = BTreeSet::new();
        let (mut symbols, mut brushes) = (HashSet::new(), HashSet::new());
        let mut pending = vec![Cow::Borrowed(g)];
        while let Some(n) = pending.pop() {
            walk_with_enabled_masks(&n, &mut |c| {
                for paint in node_paints(c).chain(override_paints(c)).chain(graph_paints(c)) {
                    if let super::Paint::Pattern { pattern, .. } = paint
                        && pattern.starts_with(prefix)
                        && names.insert(pattern.clone())
                    {
                        pending.extend(pattern_art.get(pattern.as_str()).copied().into_iter().flatten().map(|a| Cow::Borrowed(&**a)));
                    }
                }
                for name in own_symbols(c) {
                    if symbols.insert(name.to_owned()) {
                        pending.extend(symbol_art.get(name).copied().map(Cow::Borrowed));
                    }
                }
                for stroke in brushed_strokes(c) {
                    let Some(name) = &stroke.brush else { continue };
                    if !brushes.insert((stroke.brush_placement.clone(), name.clone())) {
                        continue;
                    }
                    match stroke_brush(&self.doc, &self.brushes, stroke) {
                        // Borrow this art from the library independently of the stroke.
                        Some((StrokeBrush::Own(brush), _)) => {
                            pending.extend(brush_art.get(brush.name.as_str()).into_iter().flatten().copied().map(Cow::Borrowed));
                        }
                        Some((StrokeBrush::File(brush), _)) => pending.extend(brush.art().into_iter().map(|art| Cow::Owned(art.clone()))),
                        None => {}
                    }
                }
            });
        }
        names
    }

    /// The art placed document `n` (`p`) shows as plain art in one group with `n`'s transparency,
    /// its resources named as [`Document::with_placed_art`] names them in `doc`. A color linked to
    /// a swatch that `doc` defines differently keeps its look, unlinked.
    /// `None` when there is no art to show. In a clipping path, it is the frame `n` clips by. A placed
    /// document draws only its file's art, so the art has none of the fills and strokes of `n`.
    fn placed_art(&mut self, n: &Node, p: &PlacedDocument, output: Option<OutlineOutput<'_>>) -> Option<Node> {
        if self.clipping {
            return n.placed_frame();
        }
        // Resource preparation supplies the read.
        let read = p.art_read(Some(&self.doc)).0?;
        let placed_xf = p.art_xf(read.frame)?;
        // Expand at the file's size and origin so the art stays in file coordinates.
        let copy = Node {
            kind: NodeKind::PlacedDocument(Box::new(PlacedDocument {
                width: read.frame.width(),
                height: read.frame.height(),
                xf: Affine::translate(read.frame.origin().to_vec2()),
                ..p.clone()
            })),
            ..n.clone()
        };
        let hooks = vectorcraft_doc::live::Hooks { symbols: Some(&self.doc), ..Default::default() };
        let mut g = carry(&self.doc, n, vectorcraft_doc::live::expanded_group_hooks(&copy, hooks), false);
        g.children().filter(|c| !c.is_empty())?;
        // Its type is set in the file's composite fonts and its strokes are painted with the file's
        // brushes.
        let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&read.doc.composite_fonts);
        let brushes = std::mem::replace(&mut self.brushes, vectorcraft_brush::library(&read.doc));
        let prefix = self.doc.placed_prefix_of(&p.key, &read);
        for b in &mut self.brushes {
            for a in b.art_mut() {
                vectorcraft_doc::placed_document::rename(a, &prefix);
            }
        }
        let prepare = self.prepared_placements.insert(p.key.clone());
        // A plan also keeps the links to swatches that `doc` defines differently
        // ([`Document::separate_all_placed_swatches`]).
        let conflicts = self.alias_swatches && self.doc.separates_all_placed_swatches();
        let agrees = |w: &vectorcraft_color::Swatch| self.doc.swatch(&w.name).map(|ours| ours == w).filter(|same| *same || !conflicts);
        let links = PlacedSwatchLinks::new(&read.doc, &p.key, &self.doc, self.alias_swatches, agrees);
        if links.changes() {
            let mut relink = |_: &mut Color, link: &mut Option<String>, _: &mut f32| links.relink(link);
            // Dependencies use this file's aliases and conflict policy too, never the mounted
            // table's definitions from an unrelated placement.
            self.placed_swatches.extend(links.private_swatches(&read.doc));
            // The placement's own opacity mask names the swatches of the document that holds it.
            let own_mask = g.extras_mut().mask.take();
            vectorcraft_doc::swatches::map_node_solid_paints(&mut g, &mut relink);
            g.extras_mut().mask = own_mask;
            if prepare {
                // The symbols and pattern tiles its art uses are the document's under this prefix;
                // nested placements check their own definitions.
                vectorcraft_doc::placed_document::relink_resources(&mut self.doc, &prefix, &links);
            }
            for b in &mut self.brushes {
                for a in b.art_mut() {
                    vectorcraft_doc::swatches::map_node_solid_paints(a, &mut relink);
                }
            }
        }
        // Tile art can contain symbols and brushed strokes too. Classify and expand the art
        // they actually paint, with this file's brushes and composite fonts still in effect.
        // Later placements prepare the tiles that did not fit in the budget of one that cannot show.
        let again = !self.apart && !self.unfit_tiles.is_empty();
        if prepare || again {
            let mut tiles: Vec<String> = read.doc.patterns.iter().map(|p| format!("{prefix}{}", p.name)).collect();
            tiles.retain(|name| prepare || self.unfit_tiles.remove(name));
            if !tiles.is_empty() {
                self.prepare_tiles(&g, &prefix, tiles);
            }
        }
        // A tile that holds this placement also stays unfit if the placement uses an unfit tile.
        if self.apart
            && self.unfit_tiles.iter().any(|name| name.starts_with(&prefix))
            && self.painted_tiles(&g, &prefix).iter().any(|name| self.unfit_tiles.contains(name))
        {
            self.symbols_refused = true;
        }
        let masks_fit;
        (g, masks_fit) = self.effects_in_file(g, placed_xf, output);
        if !masks_fit {
            self.live_refused |= self.report(n, output, EngineError::Other(TOO_MANY_MASK_OBJECTS.into()));
        }
        self.refresh_image_alpha();
        let outer = (self.placed_xf, self.in_placed);
        (self.placed_xf, self.in_placed) = (placed_xf, true);
        g = self.plain_in(&g, output);
        if !self.preserve_strokes
            && let Some(expanded) = self.tiles_expanded(&g)
        {
            g = self.plain_in(&expanded, output);
        }
        // Clipping paths clip by their shapes, whatever paints them.
        if !self.clipping && !(self.symbols_refused && (self.preparing || self.refusal_recorded())) {
            let refused = self.refused_tile_bounds(&g, self.parent_knockout);
            if !refused.is_empty() {
                self.refuse_symbol(n, Some(refused), output);
            }
        }
        (self.placed_xf, self.in_placed) = outer;
        self.brushes = brushes;
        Some(g)
    }

    /// Place `g`, a placed document's art in file coordinates, by `xf`, baking the effects in the
    /// art at the file's size as the canvas draws them. Geometry effects there draw symbol
    /// instances as their art, whose strokes, pattern tiles and unlinked masks are
    /// stored in those coordinates. The placed document's own effects, on `g`, reshape the art as
    /// placed.
    ///
    /// Inspection counts live effects as transparency. Coverage removes opacity before rendering.
    /// Baking effects while preparing can freeze translucent source paint into generated art that
    /// `opaque()` cannot reach, so they stay live there.
    /// → the placed art, and whether the art in its masks that can show in `output` fit the shared budget.
    fn effects_in_file(&mut self, mut g: Node, xf: Affine, output: Option<OutlineOutput<'_>>) -> (Node, bool) {
        let bakes = !self.preparing && g.children().is_some_and(|ch| ch.iter().any(|c| effects::needs_bake(c)));
        let bakes_own = !self.preparing && {
            let mut own = g.clone();
            if let Some(children) = own.children_mut() {
                children.clear();
            }
            effects::needs_bake(&own)
        };
        // These are the placement's, in the document's coordinates.
        let own_effects = std::mem::take(&mut g.appearance.effects);
        let own_mask = g.extras_mut().mask.take();
        if bakes {
            g = self.bake_in_file(&g).unwrap_or(g);
        }
        // Masks are drawn whole, not taken apart as the art is: the symbols and geometry effects in
        // them, in the file's coordinates, are placed with it too. Baking the placement's own effects
        // can evaluate the live objects, so what their masks show is drawn before that.
        let mut left = self.symbol_nodes_left;
        let masks_fit = self.draw_mask_art(&mut g, &mut left, bakes_own, output, &own_effects, &|art| {
            effects::place_from_file(art, xf, effects::effect_reach(xf));
            art.appearance.effects.clone_from(&own_effects);
        });
        self.symbol_nodes_left = left;
        if self.preparing
            && !vectorcraft_doc::node::keeps_gradient_fit(xf)
            && g.children().is_some_and(|ch| ch.iter().any(|c| holds_visible_effects(c)))
        {
            self.effects_follow_axes = true;
        }
        effects::place_from_file(&mut g, xf, effects::effect_reach(xf));
        g.appearance.effects = own_effects;
        g.extras_mut().mask = own_mask;
        if bakes_own {
            g = self.bake_in_file(&g).unwrap_or(g);
        }
        (g, masks_fit)
    }

    /// [`bake_shown`] for a placed document's art `g`. In a clipping path all of it counts, since art
    /// clips at any opacity.
    fn bake_in_file(&mut self, g: &Node) -> Option<Node> {
        let clear = ClearShape { knockout: self.parent_knockout, painted: false, effects: self.in_shapes };
        if self.clipping { effects::bake_art(&mut self.doc, g) } else { bake_shown(&mut self.doc, g, clear) }
    }

    /// `n` with its pattern fills whose tile art has transparency expanded; `None` when it has
    /// none. A geometry effect in a tile that could not be applied in full fails the enclosing
    /// evaluation that requires whole effects.
    fn tiles_expanded(&mut self, n: &Node) -> Option<Node> {
        if self.doc.patterns.is_empty() || !shows_transparent_tiles(&self.doc, n, &self.o) {
            return None;
        }
        if !self.tile_bounds(&self.incomplete_tiles, n, self.parent_knockout).is_empty() {
            effects::note_incomplete_effect();
        }
        // Each shape is found by an id of its own.
        let n = self.doc.reid(n);
        let tmp = expand_transparent_tile_images(&isolated_doc(&self.doc, vec![n]), &self.o).ok()??;
        // The tiles can paint with copies of the patterns that the expansion added.
        self.doc.patterns.clone_from(&tmp.patterns);
        tmp.layers.first()?.children()?.first().map(|n| (**n).clone())
    }
}

/// Move a copy of placed artwork back to the file's coordinates.
fn art_in_file(n: &Node, xf: Affine, effect_scale: f64) -> Option<Node> {
    (xf != Affine::IDENTITY).then(|| xf.inverse()).filter(|xf| xf.is_finite()).map(|to_file| {
        let mut n = n.clone();
        effects::place_from_file(&mut n, to_file, 1.0 / effect_scale);
        n
    })
}

/// How an object that [`Scratch::shown_bounds`] visits is drawn.
#[derive(Clone, Copy, PartialEq)]
enum Drawn {
    Plain,
    /// In a knockout group, where art at 0% opacity removes the art below it.
    Knockout,
    /// In a blend, whose steps can show the object's paint when it is hidden, a guide, at 0% opacity or
    /// on a stroke without weight.
    InBlend,
}

/// The objects that [`Scratch::shown_bounds`] looks for.
struct Sought<'a, 's> {
    /// The boxes of the document's symbols, which measure each symbol once.
    symbols: &'a SymbolBoxes<'s>,
    /// Whether an object is one of them, given how it is drawn.
    counts: &'a dyn Fn(&Node, Drawn) -> bool,
    /// An object around them draws with its shapes ([`draws_member_shapes`]).
    in_shapes: bool,
}

/// Whether `f` holds for `n` or an object in it, hidden ones and those in its opacity masks included. The
/// art of a disabled mask does not draw.
fn any_with_drawn_masks(n: &Node, f: &dyn Fn(&Node) -> bool) -> bool {
    f(n) || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && any_with_drawn_masks(&m.art, f))
        || n.children().into_iter().flatten().any(|c| any_with_drawn_masks(c, f))
}

/// Whether `n`, drawn as `drawn`, paints with a pattern of `names`.
fn paints_pattern_of(n: &Node, names: &BTreeSet<String>, drawn: Drawn) -> bool {
    use vectorcraft_color::Paint;

    if drawn == Drawn::InBlend {
        return names.iter().any(|name| vectorcraft_doc::pattern::uses_pattern(n, Some(name.as_str())));
    }
    let named = |p: &Paint| matches!(p, Paint::Pattern { pattern, .. } if names.contains(pattern));
    let (type_path, runs) = match &n.kind {
        NodeKind::Path { guide: true, .. } => return false,
        NodeKind::Text(t) => (t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice()), t.runs.as_slice()),
        _ => (&[][..], &[][..]),
    };
    let shows = |opacity: f32| opacity > 0.0 || drawn == Drawn::Knockout;
    n.appearance.items.iter().chain(type_path).any(|i| effects::paints(i) && shows(i.opacity()) && named(i.paint()))
        || runs.iter().any(|r| named(&r.style.fill) || (r.style.stroke_width > 0.0 && named(&r.style.stroke)))
}

/// Whether art contains visible object or paint effects, including in enabled opacity masks.
fn holds_visible_effects(n: &Node) -> bool {
    any_with_drawn_masks(n, &|n| visible_fx(&n.appearance.effects) || n.appearance.items.iter().any(|i| visible_fx(i.effects())))
}

/// Whether `n`, art of `d`, has pattern fills whose tile art has transparency that `o`
/// flattens.
pub(super) fn shows_transparent_tiles(d: &Document, n: &Node, o: &FlattenOptions) -> bool {
    if d.patterns.is_empty() {
        return false;
    }
    let empty = BTreeSet::new();
    let keys = o.see_through_keys().unwrap_or(&empty);
    crate::expand::holds_transparent_image_patterns(d, n, keys, &|d, n| o.counts_colorize(d, n), true)
}

/// The art symbol instance `n` of `d` shows, with `n`'s transparency.
pub fn instance_group(d: &Document, n: &Node) -> Option<Node> {
    instance_group_with_wrap(d, n).map(|(art, _)| art)
}

/// [`instance_group`], and whether the outline limit drops the text wrap options of `n`.
fn instance_group_with_wrap(d: &Document, n: &Node) -> Option<(Node, bool)> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let art = d.symbols.iter().find(|s| &s.name == symbol).map(|s| vectorcraft_render::instance_art(&s.art, n));
    art.and_then(|a| effects::outline_art(Some(d), n, Some(&a))).map(|g| {
        let (mut g, wrap_dropped) = carry_with_wrap(d, n, g, false);
        // The effects of `n` count: under a hidden Pathfinder effect the copies stay marked.
        effects::settle_raised_copies(&mut g);
        (g, wrap_dropped)
    })
}

/// [`instance_group`], except that an instance on a perspective plane gives the art drawn for it
/// ([`drawn_in_perspective`]). Groups in the art that the effects of `n` evaluate give the image of
/// a member with a 3D effect in Rendered mode, as on the canvas, or its shaded faces with `faces`
/// ([`draws_faces`]). Also whether the outline limit drops the text wrap options of `n`.
pub fn instance_group_as_drawn(d: &Document, n: &Node, faces: bool) -> Option<(Node, bool)> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    if n.projection().is_none() {
        return with_three_d_art(faces, || instance_group_with_wrap(d, n));
    }
    let art = d.symbols.iter().find(|s| &s.name == symbol).map(|s| vectorcraft_render::instance_art(&s.art, n));
    art.and_then(|a| drawn_in_perspective_with_wrap(d, n, Some(&a), faces))
}

/// Run `f`, which evaluates groups: a member with a 3D effect in Rendered mode gives its image
/// ([`effects::drawing_three_d_members`]), or its shaded faces with `faces`.
pub fn with_three_d_art<T>(faces: bool, f: impl FnOnce() -> T) -> T {
    if faces { f() } else { effects::drawing_three_d_members(false, f) }
}

/// Whether 3D effects in Rendered mode give their shaded faces, for the objects around the art they are
/// in.
#[derive(Clone, Copy, Default)]
pub struct Faces {
    /// An object around the art takes the paths in it, whatever is between them.
    taken: bool,
    /// The effects of a group or layer around the art reshape paths only and reach the 3D effects in it.
    reached: bool,
    /// An object around the art has a geometry effect.
    reshaped: bool,
    /// The art is in a group or layer that keeps its members' 3D effects past the geometry effects on it
    /// or around it. They run after those of the groups inside it too.
    kept: bool,
    /// The effects of an object around the art make art of the symbol instances in it
    /// ([`effects::reaches_instances`]).
    art: bool,
}

impl Faces {
    /// For art in object `id` of `d`, without that object.
    fn around(d: &Document, id: NodeId) -> Self {
        let around = d.ancestry(id).into_iter().flatten().filter(|a| *a != id);
        around.filter_map(|a| d.node(a)).fold(Self::default(), Self::inside)
    }

    /// Do the effects around `n` stop at it ([`effects::keeps_members_three_d`])? Those that make art of
    /// symbol instances go on into it.
    fn stop_at(self, n: &Node) -> bool {
        let art = self.art && matches!(n.kind, NodeKind::SymbolInstance { .. }) && !effects::has_solid(n) && !effects::has_revolve(n);
        effects::keeps_members_three_d(n) && !art
    }

    /// Without the effects of groups and layers that stop at `n` ([`Self::stop_at`]). An instance that
    /// they leave live draws its art as if they were not there.
    fn past(self, n: &Node) -> Self {
        if !self.stop_at(n) {
            self
        } else if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            Self { taken: self.taken, ..Self::default() }
        } else {
            Self { reached: false, ..self }
        }
    }

    /// For the art in `n`, itself drawn with `self`.
    pub(super) fn inside(self, n: &Node) -> Self {
        let (outer, faces) = (self.past(n), draws_faces(n));
        // The art of an instance follows its effects as the members of a group do.
        let instance = matches!(n.kind, NodeKind::SymbolInstance { .. }) && !effects::has_solid(n) && !effects::has_revolve(n);
        let by_effects = instance || effects::reshapes_three_d_members(n);
        let reshaped = outer.reshaped || effects::has_geometry(&n.appearance.effects);
        let kept = outer.kept || reshaped && outer.stop_at(n);
        let art = outer.art || effects::reaches_instances(&n.appearance.effects);
        Self { taken: outer.taken || faces && !by_effects, reached: outer.reached || faces && by_effects && !kept, reshaped, kept, art }
    }

    /// [`Self::inside`] for `made`, `n` itself or the art made of it. The effects of a live object take
    /// the paths in the group it becomes.
    fn inside_made(self, n: &Node, made: &Node) -> Self {
        let inner = self.past(n).inside(made);
        let live = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::PlacedDocument(_));
        Self { taken: inner.taken || live && draws_faces(n), ..inner }
    }

    pub(super) fn any(self) -> bool {
        self.taken || self.reached
    }
}

/// Whether the 3D effects in object `n` of `d` that are in Rendered mode give their shaded faces, for
/// `n` and the objects around it ([`Faces`]).
pub fn shows_faces(d: &Document, n: &Node) -> bool {
    Faces::around(d, n.id).inside(n).any()
}

/// Whether the art in `n` draws 3D effects in Rendered mode as their shaded faces: `n` reshapes,
/// combines or extrudes the paths in it, which leaves an image as it is. Transform and Warp effects
/// reshape images too. Placed documents, blends, repeats and groups with a fill or stroke of their own
/// draw the objects in them as they are, apart from the effects of a distorted Repeater's boundary. The
/// effects of such a group leave the objects' 3D effects as they are too, except Pathfinder effects. The
/// inline graphics of type are drawn before its geometry effects, so only its 3D effects count.
pub fn draws_faces(n: &Node) -> bool {
    let distorts = match &n.kind {
        NodeKind::Envelope { .. } => true,
        // The copies of a distorted Repeater take the effects kept from its boundary.
        NodeKind::Repeat(r) if r.distorted() => match &r.kind {
            vectorcraft_doc::RepeatKind::Repeater(grid) => {
                grid.boundary_distortion.as_ref().is_some_and(|d| effects::reshapes_paths_only(&d.effects))
            }
            _ => false,
        },
        _ => false,
    };
    // A Pathfinder effect combines the paths of members whose 3D effects the other effects leave.
    let reaches = || !matches!(n.kind, NodeKind::Text(_)) && (effects::has_pathfinder(n) || !effects::keeps_members_three_d(n));
    distorts
        || n.is_compound_shape()
        || effects::has_solid(n)
        || effects::has_revolve(n)
        || effects::reshapes_paths_only(&n.appearance.effects) && reaches()
}

/// The art drawn for type or a symbol instance `n` of `d` on a perspective plane
/// ([`effects::reshape`]): its geometry effects applied, then projected onto the plane, keeping
/// its transparency, opacity mask, text wrap options and raster effects. `faces` is that of
/// [`with_three_d_art`].
fn drawn_in_perspective(d: &Document, n: &Node, symbol_art: Option<&Node>, faces: bool) -> Option<Node> {
    drawn_in_perspective_with_wrap(d, n, symbol_art, faces).map(|(art, _)| art)
}

/// [`drawn_in_perspective`], with the wrap handoff's limit result.
fn drawn_in_perspective_with_wrap(d: &Document, n: &Node, symbol_art: Option<&Node>, faces: bool) -> Option<(Node, bool)> {
    let drawn = with_three_d_art(faces, || {
        let mut art = effects::reshape(Some(d), n, symbol_art)?;
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            effects::draw_three_d_on_page(d, &mut art);
        }
        Some(art)
    });
    drawn.map(|mut g| {
        effects::settle_raised_copies(&mut g);
        g.set_clipping_path(n.is_clipping_path());
        let dropped = g.take_text_wrap(n);
        (g, dropped)
    })
}

/// Type as outlines painted like it ([`effects::outline_text_to_paint`], or
/// [`effects::outline_text`] for a region to clip by), keeping its transparency. Its inline graphics
/// are left out: they add nothing to a region. `clipping`: [`carry`].
pub fn outlined_text(doc: &Document, n: &Node, clipping: bool) -> Option<Node> {
    let outlines = if clipping { effects::outline_text(n) } else { effects::outline_text_to_paint(n) };
    outlines.map(|g| Node { knockout: Knockout::Off, ..carry(doc, n, g, clipping) })
}

/// Whether `n` is type with inline graphics.
pub fn holds_graphics(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
}

/// Whether `n` is type with inline graphics that becomes outlines only with their art: it is on a
/// perspective plane and has a shape effect, which does not reach the art of instances.
pub fn needs_graphics_art(n: &Node) -> bool {
    holds_graphics(n) && n.projection().is_some() && effects::has_geometry(&n.appearance.effects)
}

/// [`outlined_text`] with the art of the type's inline graphics
/// ([`effects::outline_text_with_complete_graphics`]). When a limit leaves some of that art out, the
/// graphics are instances of the symbols of `doc` instead ([`outlined_text_with_instances`]).
pub fn outlined_text_with_graphics(doc: &Document, n: &Node) -> Option<Node> {
    let mut art = outlined_text_with_marked_graphics(doc, n)?;
    if holds_graphics(n) {
        effects::unmark_inlines(&mut art);
    }
    Some(art)
}

/// [`outlined_text_with_graphics`] with the art of each graphic in a group marked
/// [`vectorcraft_doc::NodeExtras::inline_art`].
pub fn outlined_text_with_marked_graphics(doc: &Document, n: &Node) -> Option<Node> {
    outlined_text_with_marked_graphics_and_wrap(doc, n).map(|(art, _)| art)
}

/// [`outlined_text_with_marked_graphics`], with the wrap handoff's limit result.
fn outlined_text_with_marked_graphics_and_wrap(doc: &Document, n: &Node) -> Option<(Node, bool)> {
    let art = effects::outline_text_with_complete_graphics(doc, n).or_else(|| effects::outline_text_with_instances(doc, n))?;
    let (art, dropped) = carry_with_wrap(doc, n, art, false);
    Some((Node { knockout: Knockout::Off, ..art }, dropped))
}

/// [`outlined_text`] with the type's inline graphics as instances of the symbols of `doc`
/// ([`effects::outline_text_with_instances`]).
fn outlined_text_with_instances(doc: &Document, n: &Node) -> Option<Node> {
    effects::outline_text_with_instances(doc, n).map(|g| Node { knockout: Knockout::Off, ..carry(doc, n, g, false) })
}

/// [`outlined_text_with_graphics`], except that type on a perspective plane becomes the art drawn
/// for it, with the swatches and symbols of `doc` ([`drawn_in_perspective`]). Its inline graphics
/// have the image of a member with a 3D effect in Rendered mode, or its shaded faces with `faces`
/// ([`draws_faces`]).
pub(crate) fn outlined_text_as_drawn(doc: &Document, n: &Node, faces: bool) -> Option<Node> {
    if n.projection().is_some() {
        return drawn_in_perspective(doc, n, None, faces);
    }
    with_three_d_art(faces, || outlined_text_with_graphics(doc, n))
}

/// [`outlined_text_as_drawn`], where the art of the type's inline graphics takes the objects it makes
/// from `graphics`. Type whose graphics do not fit in that, or pass a limit of their own, gets them as
/// instances of the symbols of `doc`, and counts as [`effects::SYMBOL_ART_MAX_NODES`] objects or more.
/// Shape effects of type on a perspective plane do not reach the art of instances, so that type gets
/// the art of the graphics that a limit of its own has room for. When that art does not fit in
/// `graphics` either, it spends the rest. Once `graphics` is spent, no more art is built, and that type
/// ([`needs_graphics_art`]) gives nothing.
fn outlined_text_within(doc: &Document, n: &Node, graphics: &Cell<u64>, faces: bool) -> Option<(Node, bool)> {
    use vectorcraft_doc::live::with_placement_work;

    if !holds_graphics(n) {
        return if n.projection().is_some() {
            drawn_in_perspective_with_wrap(doc, n, None, faces)
        } else {
            with_three_d_art(faces, || outlined_text_with_marked_graphics_and_wrap(doc, n))
        };
    }
    let on_plane = n.projection().is_some();
    if graphics.get() > 0 {
        let mut left = usize::try_from(graphics.get()).unwrap_or(usize::MAX);
        let art = with_placement_work(&mut left, || {
            let art = with_three_d_art(faces, || {
                if on_plane {
                    effects::reshape_with_complete_inlines(Some(doc), n, None)
                } else {
                    effects::outline_text_with_complete_graphics(doc, n)
                }
            });
            let made = art.as_ref().map_or(effects::SYMBOL_ART_MAX_NODES as usize, Node::count_with_masks);
            (art, made)
        });
        // Work that a limit refused is not all in `left`.
        let refused = if art.is_none() { effects::SYMBOL_ART_MAX_NODES } else { 0 };
        graphics.set((left as u64).saturating_sub(refused));
        if let Some((Some(mut art), _)) = art {
            effects::unmark_inlines(&mut art);
            if !on_plane {
                let (art, dropped) = carry_with_wrap(doc, n, art, false);
                return Some((Node { knockout: Knockout::Off, ..art }, dropped));
            }
            art.set_clipping_path(n.is_clipping_path());
            let dropped = art.take_text_wrap(n);
            return Some((art, dropped));
        }
    }
    if needs_graphics_art(n) {
        let (art, dropped) = if graphics.get() > 0 { drawn_in_perspective_with_wrap(doc, n, None, faces)? } else { return None };
        let left = graphics.get().checked_sub(art.count_with_masks() as u64);
        graphics.set(left.unwrap_or(0));
        return left.map(|_| (art, dropped));
    }
    let (art, dropped) = with_three_d_art(faces, || {
        let art = effects::outline_text_with_instances(doc, n)?;
        let (art, dropped) = carry_with_wrap(doc, n, art, false);
        Some((Node { knockout: Knockout::Off, ..art }, dropped))
    })?;
    if on_plane { drawn_in_perspective_with_wrap(doc, n, Some(&art), faces) } else { Some((art, dropped)) }
}

/// Type `n` in a clipping path as a path of the region the canvas clips by
/// ([`effects::clip_outline`]): its letters, without what else the type paints. Type that gives no
/// region gives its outlines, which then hold nothing to clip by, or without letters an empty path.
pub(super) fn outlined_clipping_text(doc: &Document, n: &Node) -> Option<Node> {
    let Some(mut region) = effects::clip_region_path(n) else {
        let outlines = outlined_text(doc, n, true)?;
        if outlines.children().is_none_or(|pieces| !pieces.is_empty()) {
            return Some(outlines);
        }
        return Some(carry(doc, n, Node::path(n.id, PathData::default(), Appearance::default()), true));
    };
    region.set_clipping_path(n.is_clipping_path());
    Some(region)
}

/// Clipping type `n` of `d` without the fills and strokes of its characters, when it has no glyphs,
/// underline or strikethrough bars or inline graphics that they draw: [`Node::clip_paint`] then gives
/// no part for them, which would become a group without objects. The type keeps its frame's paint and
/// its effects, and its Crop Marks go around the paint it had ([`vectorcraft_doc::NodeExtras::marks_around`]).
/// `None` for type that keeps its fills and strokes and for other objects.
fn without_undrawn_paint(d: &Document, n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    if !n.paints_as_clip() {
        return None;
    }
    let fonts = vectorcraft_text::FontDb::global();
    let resolved = d.inline_resolved(t);
    let layout = vectorcraft_text::layout(fonts, &resolved);
    // A graphic whose symbol the document lacks draws nothing.
    let holds_graphic = || {
        let placed = layout.inlines.iter().filter_map(|inline| resolved.runs.get(inline.run)?.inline.as_ref());
        let names: HashSet<&str> = placed.map(|graphic| graphic.symbol.as_str()).collect();
        !names.is_empty() && d.symbols.iter().any(|s| names.contains(s.name.as_str()))
    };
    let draws = layout.glyphs.iter().chain(&layout.ruby).any(|g| !g.outline.elements().is_empty() || g.image.is_some() || g.colour.is_some())
        || holds_graphic()
        || !vectorcraft_text::decorations(&layout, fonts, &resolved).is_empty();
    if draws {
        return None;
    }
    let mut unpainted = n.clone();
    effects::clear_clipping_text_paint(&mut unpainted);
    if let NodeKind::Text(unpainted) = &mut unpainted.kind {
        unpainted.type_path_paint.clone_from(&t.type_path_paint);
    }
    unpainted.extras_mut().marks_around = Some(Arc::new(marked_paint(n)));
    Some(unpainted)
}

/// Clipping type `n` with the paint that its Crop Marks go around on the canvas: the marks are drawn with
/// its strokes when it has some, without the fills of its characters and the paint of its frame, and
/// otherwise go around all that it paints ([`Node::clip_paint`]).
fn marked_paint(n: &Node) -> Node {
    let mut marked = n.clone();
    if n.strokes_as_clip()
        && let NodeKind::Text(t) = &mut marked.kind
    {
        t.type_path_paint = None;
        for r in &mut t.runs {
            r.style.fill = vectorcraft_doc::color::Paint::None;
        }
    }
    marked
}

/// Whether object `root` of `source` is at 0% opacity, or in a group or layer that is, and knocks
/// nothing out.
pub(super) fn fully_transparent(source: &Document, root: NodeId) -> bool {
    let (opacity, knockout) = enclosing_transparency(source, root);
    opacity <= 0.0 || (!knockout && source.node(root).is_some_and(|n| n.opacity <= 0.0))
}

/// Whether nothing of object `root` of `source`, whose plain art is `plain`, can show: it is
/// [`fully_transparent`] or hidden, or it is a group of such art.
pub(super) fn shows_nothing(source: &Document, root: NodeId, plain: &Node) -> bool {
    fully_transparent(source, root) || !can_show(plain, enclosing_transparency(source, root).1)
}

/// Whether object `id` of `d` is in the clipping path of a group or layer that holds no other art
/// that can show, so nothing uses the region. The outermost such clipping path counts.
pub(super) fn clips_nothing_shown(d: &Document, id: NodeId) -> bool {
    let ancestry = d.ancestry(id).unwrap_or_default();
    let holder = ancestry.windows(2).find_map(|pair| {
        let above = d.node(pair[0]).filter(|n| n.clips())?;
        (above.clipping_path()?.id == pair[1]).then_some(above)
    });
    holder.is_some_and(|holder| !paint_around(d, holder.id) && !region_shows(holder, enclosing_transparency(d, holder.id).1))
}

/// Whether object `id` of `d` or a group or layer around it paints the shapes of its members.
fn paint_around(d: &Document, id: NodeId) -> bool {
    d.ancestry(id).into_iter().flatten().filter_map(|id| d.node(id)).any(|n| n.appearance.paints_members())
}

/// What around an object uses its shape also at 0% opacity.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ClearShape {
    /// The object is in a knockout group or page, where it removes the art below it.
    pub(super) knockout: bool,
    /// A group or layer around it paints the shapes of its members with fills or strokes. In a clip group,
    /// they paint the region of the clipping path instead.
    pub(super) painted: bool,
    /// The effects of a group or layer around it work on the shapes of its members ([`effects_use_shapes`]).
    pub(super) effects: bool,
}

impl ClearShape {
    /// For object `id` of `d` drawn without the layers and groups around it: only a knockout group or page
    /// around it uses its shape.
    pub(crate) fn drawn_alone(d: &Document, id: NodeId) -> Self {
        Self { knockout: crate::envelope::in_knockout_group(d, id), ..Self::default() }
    }
    pub(super) fn shows(self) -> bool {
        self.knockout || self.in_shapes()
    }
    fn in_shapes(self) -> bool {
        self.painted || self.effects
    }
}

/// What around object `id` of `d` uses its shape also at 0% opacity. A knockout does not where the
/// opacity is part of the knockout shape ([`draws_nothing_at_opacity`]), nor does a group or layer that
/// draws nothing itself. The object's own fills, strokes and effects do not count.
pub(super) fn clear_shape(d: &Document, id: NodeId) -> ClearShape {
    let ancestry = d.ancestry(id).unwrap_or_default();
    let around = ancestry.iter().filter(|holder| **holder != id).filter_map(|holder| d.node(*holder));
    let knockout = around.fold(d.in_knockout_page(id), |knockout, a| a.knocks_out(knockout)) && !draws_nothing_at_opacity(d, id);
    let mut clear = ClearShape { knockout, ..Default::default() };
    let mut clipped = false;
    for pair in ancestry.windows(2).rev() {
        let Some(holder) = d.node(pair[0]) else { continue };
        clipped |= holder.clipping_path().is_some_and(|clip| clip.id != pair[1]);
        let (painted, effects) = (!clipped && holder.appearance.paints_members(), effects_use_shapes(holder));
        if (painted || effects) && !draws_nothing_at_opacity(d, holder.id) {
            clear.painted |= painted;
            clear.effects |= effects;
        }
    }
    clear
}

/// Whether the effects of group or layer `n` itself draw with the shapes of its members, those at 0%
/// opacity included. The shadow, glow, feather and blur effects take only what the members paint, and an
/// effect that only moves `n` does not count.
fn effects_use_shapes(n: &Node) -> bool {
    let of_paint =
        |e: &Effect| matches!(e.id.as_str(), "stylize.dropShadow" | "stylize.innerGlow" | "stylize.outerGlow" | "stylize.feather" | "blur.gaussian");
    let moves = |e: &Effect| effects::transform_translation(e).is_some_and(|(_, copies)| copies == 0);
    n.appearance.effects.iter().any(|e| changes_reach(e) && !of_paint(e) && !moves(e))
}

/// The clip groups and clipping layers in objects `roots` of `d` that a fill or stroke of their own
/// or of a group or layer around them paints: it paints the region of their clipping path, whatever
/// their members show.
pub(super) fn painted_clips(d: &Document, roots: &[NodeId]) -> HashSet<NodeId> {
    fn visit(n: &Node, around: bool, found: &mut HashSet<NodeId>) {
        if !n.visible {
            return;
        }
        let painted = around || n.appearance.paints_members();
        if painted && n.clips() {
            found.insert(n.id);
        }
        n.children().into_iter().flatten().for_each(|c| visit(c, painted, found));
    }
    let mut found = HashSet::new();
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        visit(n, paint_around(d, n.id), &mut found);
    }
    found
}

/// Whether clip group or clipping layer `n` can show something in the region of its clipping path:
/// paint or effects of its own, or a member other than the clipping path ([`can_show`]) that has something
/// to draw ([`has_nothing_to_draw`]).
fn region_shows(n: &Node, parent_knockout: bool) -> bool {
    let knockout = n.knocks_out(parent_knockout);
    has_own_look(n) || members_beside_clip(n).any(|c| can_show(c, knockout) && !has_nothing_to_draw(c, knockout))
}

/// Whether `n` is a Repeater with a boundary, its last source node, which it does not paint, and
/// whether the opacity, mask and effects of that boundary draw nothing either: they do when it clips
/// or distorts the copies.
fn repeater_boundary(n: &Node) -> (bool, bool) {
    let NodeKind::Repeat(r) = &n.kind else { return (false, false) };
    (r.boundary().is_some(), !r.expands_to_one_group())
}

/// Put a path around the other `children` of a clip in place of its clipping path at `at`. Any region
/// serves art that cannot show, and such a path is not evaluated again.
fn clip_around_art(children: &mut [Arc<Node>], at: usize) {
    let art = children.iter().enumerate().filter(|(i, _)| *i != at);
    let around = art.filter_map(|(_, c)| reach(c)).reduce(|a, b| a.union(b));
    let clip = &mut children[at];
    let mut path = Node::path(clip.id, around.map(super::shapes::rectangle).unwrap_or_default(), Appearance::default());
    (path.visible, path.name) = (clip.visible, clip.name.clone());
    path.set_clipping_path(clip.is_clipping_path());
    *clip = Arc::new(path);
}

/// Returns whether the live object can draw differently depending on the kinds of its sources.
/// A blend uses the kinds of its keys. A Repeat other than a Mirror places copies by the bounds of its source.
pub(super) fn depends_on_source_kinds(n: &Node) -> bool {
    use vectorcraft_doc::pattern::RepeatKind;

    match &n.kind {
        NodeKind::Blend { .. } => true,
        NodeKind::Repeat(spec) => !matches!(spec.kind, RepeatKind::Mirror { .. }),
        _ => false,
    }
}

/// Returns whether replacing the source with its art can change how a live object uses it.
pub(super) fn source_kind_matters(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
}

/// Returns whether a live object has type, symbol instances, or placed documents in its sources
/// and can draw differently when those sources are replaced by their art.
pub(super) fn reads_source_kinds(n: &Node) -> bool {
    let mut pending: Vec<&Node> = n.children().filter(|_| depends_on_source_kinds(n)).into_iter().flatten().map(Arc::as_ref).collect();
    while let Some(n) = pending.pop() {
        if source_kind_matters(n) {
            return true;
        }
        pending.extend(n.children().into_iter().flatten().map(Arc::as_ref));
    }
    false
}

/// What [`Scratch::plain_start`] makes of an object before its members are converted.
enum PlainStart {
    /// The object as plain art.
    Done(Arc<Node>),
    /// Art that is converted in the object's place.
    Instead(Arc<Node>),
    /// The art whose members are converted next, and the objects in it that could not be baked.
    Members(Arc<Node>, Option<BTreeSet<NodeId>>),
}

/// A copy of `n` for a caller that is on the stack once for each level of the art: the copy is never in the
/// caller's frame.
#[inline(never)]
fn shared_copy(n: &Node) -> Arc<Node> {
    Arc::new(n.clone())
}

/// `c`, the boundary of a Repeater ([`repeater_boundary`]), without its paint. An `undrawn` one keeps its
/// paint and loses its transparency.
#[inline(never)]
fn unpainted_boundary(c: &Node, undrawn: bool) -> Arc<Node> {
    let mut unpainted = c.clone();
    if undrawn {
        clear_transparency(&mut unpainted);
    } else {
        unpainted.appearance.items.clear();
    }
    Arc::new(unpainted)
}

/// The members of `n` without its clipping path, or all of them when it does not clip.
pub(super) fn members_beside_clip(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    let clip_at = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().filter(move |(i, _)| clip_at != Some(*i)).map(|(_, c)| c)
}

/// Whether `n` is a path that paints nothing, or a group or layer without a look of its own
/// ([`has_own_look`]) whose visible members are such objects and whose clipping path paints nothing. Paint
/// at 0% opacity counts as none ([`effects::is_clear_path`]) unless `n` is in a knockout group
/// (`parent_knockout`), where its shape removes the art below it.
fn has_nothing_to_draw(n: &Node, parent_knockout: bool) -> bool {
    // An Image Trace object can show its hidden source image.
    // The effects of a fill at 0% opacity can paint, as Rasterize's white background does.
    let row_effects = n.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(|e| e.visible));
    let plain = n.extras().trace.is_none() && !uses_hidden_members(n) && !has_own_look(n) && !row_effects;
    let group = plain && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    let (clip_at, knockout) = (n.clipping_path_index(), n.knocks_out(parent_knockout));
    let paints_nothing = if parent_knockout { effects::is_unpainted_path } else { effects::is_clear_path };
    paints_nothing(n)
        || (group
            && n.children().into_iter().flatten().enumerate().all(|(i, c)| {
                if clip_at == Some(i) {
                    let paint = c.clip_paint();
                    !c.visible || [paint.background, paint.fill, paint.stroke].iter().flatten().all(|part| has_nothing_to_draw(part, knockout))
                } else {
                    !c.visible || has_nothing_to_draw(c, knockout)
                }
            }))
}

/// Whether group or layer `n` draws paint of its own, or has visible effects and visible art under
/// them: an effect such as Rasterize can paint behind art at 0% opacity. Crop Marks go around hidden art too.
fn has_own_look(n: &Node) -> bool {
    let art = || members_beside_clip(n).any(|c| c.visible || effects::has_crop_marks(n));
    n.appearance.paints_members() || (n.appearance.effects.iter().any(|e| e.visible) && art())
}

/// Whether `n` can show, in a parent that is a knockout group or not (`parent_knockout`), going by
/// visibility and opacity: art at 0% opacity directly in a knockout group removes the art below it.
/// A group or layer without paint or effects of its own shows when a member does, and its clipping
/// path counts for what it paints.
fn can_show(n: &Node, parent_knockout: bool) -> bool {
    if !n.visible || (n.opacity <= 0.0 && !parent_knockout) {
        return false;
    }
    let group = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    if !group || has_own_look(n) {
        return true;
    }
    let (clip_at, knockout) = (n.clipping_path_index(), n.knocks_out(parent_knockout));
    n.children().into_iter().flatten().enumerate().any(|(i, c)| {
        if clip_at == Some(i) {
            let paint = c.clip_paint();
            [paint.background, paint.fill, paint.stroke].iter().flatten().any(|part| can_show(part, knockout))
        } else {
            can_show(c, knockout)
        }
    })
}

/// A live object in a clipping path makes more objects than its evaluation may, so the region it
/// clips to is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooManyLiveObjects;

/// The unpainted clipping path, marked as one and evaluated against the shared live-object budget.
pub(super) fn clip_outline_path(clip: &Node, left: &mut u64) -> std::result::Result<Option<Arc<Node>>, TooManyLiveObjects> {
    use vectorcraft_doc::live::{generation_refusals, with_placement_work};

    let outline = if vectorcraft_doc::live::subtree_has_live(clip) {
        let before = generation_refusals();
        let mut nodes = usize::try_from(*left).unwrap_or(usize::MAX);
        let outline = with_placement_work(&mut nodes, || (effects::clip_outline(clip), 0));
        *left = nodes as u64;
        outline.filter(|_| generation_refusals() == before).ok_or(TooManyLiveObjects)?.0
    } else {
        effects::clip_outline(clip)
    };
    Ok(outline.map(|(outline, rule)| {
        let mut path = Node::path(clip.id, PathData::from_bezpath(&outline), Appearance::default());
        if let NodeKind::Path { rule: r, .. } = &mut path.kind {
            *r = rule;
        }
        path.set_clipping_path(true);
        Arc::new(path)
    }))
}

/// Whether `n` is a live object that holds type.
pub(super) fn holds_live_type(n: &Node) -> bool {
    let mut text = false;
    if vectorcraft_doc::live::is_live(n) {
        n.walk(&mut |c| text |= matches!(c.kind, NodeKind::Text(_)));
    }
    text
}

/// Live object `n` in a clipping path as a path of the region the canvas clips by, when it holds
/// type: the box of the type, its underline included, lays out the object's copies, so the type in
/// it cannot become its letters alone. The evaluation takes the objects it makes from `left`. An
/// error past that budget or past the limit of live evaluation, `None` when `n` gives no region.
fn live_clip_region(n: &Node, left: &mut u64) -> Result<Option<Node>, TooManyLiveObjects> {
    use vectorcraft_doc::live::{generation_refusals, with_placement_work};

    if !holds_live_type(n) {
        return Ok(None);
    }
    let before = generation_refusals();
    let mut nodes = usize::try_from(*left).unwrap_or(usize::MAX);
    let region = with_placement_work(&mut nodes, || {
        let region = effects::clip_region_path(n);
        let made = usize::from(region.is_some());
        (region, made)
    });
    *left = nodes as u64;
    let (region, _) = region.filter(|_| generation_refusals() == before).ok_or(TooManyLiveObjects)?;
    Ok(region.map(|mut region| {
        region.set_clipping_path(n.is_clipping_path());
        region
    }))
}

/// How the layers of a document show while type in them becomes outlines.
#[derive(Clone, Copy, Default)]
pub enum LayersShow {
    /// They are the layers of the page, which can be hidden.
    #[default]
    AsLayers,
    /// They are the art of an opacity mask or a definition, whose root draws also when it is hidden
    /// ([`vectorcraft_doc::OpacityMask::drawn_art`]).
    Drawn,
    /// They are the art of an opacity mask that does not show, such as that of a hidden object.
    Hidden,
}

/// What evaluating the live clipping objects of one edit, and the inline graphics of the type it
/// outlines, may still make. Each live object that is refused is evaluated once, however much type it
/// holds.
pub struct LiveClipWork {
    /// Objects left for the ones that show.
    shown: u64,
    /// Objects left for the ones that are hidden or clip nothing that shows, which do not take from
    /// the others.
    hidden: u64,
    /// Objects left for the outlines of type with inline graphics that shows ([`outlined_text_within`]).
    graphics: Cell<u64>,
    /// Objects left for the outlines of the other type with inline graphics.
    hidden_graphics: Cell<u64>,
    /// Whether visible paint copies in the current separation stay live because of their graphics.
    separated_graphics_stay: Option<bool>,
    refused: HashSet<NodeId>,
    /// How the layers of the document show.
    layers: LayersShow,
    /// Where the output shows art: everywhere without them.
    regions: Option<Vec<Rect>>,
    /// Whether each object measured so far lies outside `regions`.
    off: HashMap<NodeId, bool>,
}

/// A [`LiveClipWork`] with `graphics` objects left for the outlines of type with inline graphics
/// that shows.
#[cfg(feature = "test-access")]
pub fn live_clip_work(graphics: u64) -> LiveClipWork {
    LiveClipWork { graphics: Cell::new(graphics), ..Default::default() }
}

/// The objects left for the outlines of type with inline graphics: that shows, and other type.
#[cfg(feature = "test-access")]
pub fn graphics_left(work: &LiveClipWork) -> (u64, u64) {
    (work.graphics.get(), work.hidden_graphics.get())
}

impl Default for LiveClipWork {
    fn default() -> Self {
        Self::for_output(None)
    }
}

impl LiveClipWork {
    /// The work of an edit for output that shows only `regions`.
    pub fn for_output(regions: Option<Vec<Rect>>) -> Self {
        let limit = vectorcraft_doc::MAX_SYMBOL_NODES;
        Self {
            shown: limit,
            hidden: limit,
            graphics: Cell::new(limit),
            hidden_graphics: Cell::new(limit),
            separated_graphics_stay: None,
            refused: HashSet::new(),
            layers: LayersShow::default(),
            regions,
            off: HashMap::new(),
        }
    }

    /// Tell how the layers of the document show from now on, when other art takes their place.
    pub fn set_layers_show(&mut self, layers: LayersShow) {
        self.layers = layers;
    }

    /// Whether object `id` of `d` and the objects around it are visible, as the layers show.
    fn visible(&self, d: &Document, id: NodeId) -> bool {
        match self.layers {
            LayersShow::AsLayers => d.is_visible(id),
            LayersShow::Drawn => d.ancestry(id).is_some_and(|around| around.iter().skip(1).all(|i| d.node(*i).is_some_and(|n| n.visible))),
            LayersShow::Hidden => false,
        }
    }

    /// The objects left for the inline graphics of type that does not show ([`Self::shows`]), and of
    /// type that does.
    pub fn graphics_budget(&self) -> [u64; 2] {
        [self.hidden_graphics.get(), self.graphics.get()]
    }

    /// Put back what [`Self::graphics_budget`] gave, when the outlines made since are not kept.
    pub fn set_graphics_budget(&self, [hidden, shown]: [u64; 2]) {
        self.hidden_graphics.set(hidden);
        self.graphics.set(shown);
    }

    /// The objects left for the inline graphics of type `id` of `d`. Type that does not show
    /// ([`Self::shows`]) does not take from the type that does.
    fn graphics_left(&self, d: &Document, id: NodeId) -> &Cell<u64> {
        if !d.node(id).is_some_and(holds_graphics) || self.shows(d, id) { &self.graphics } else { &self.hidden_graphics }
    }

    /// Whether type `id` of `d` is visible, draws at its opacity ([`type_unpainted`]) and is in the output.
    /// Without output regions, a clipping path around the type can hide it too ([`clipped_away`]).
    pub fn shows(&self, d: &Document, id: NodeId) -> bool {
        let Some(n) = d.node(id) else { return false };
        let reaches = || match self.regions.as_deref() {
            Some(regions) => OutlineOutput::new(regions, d, id).reaches(|| vectorcraft_render::painted_bounds(d, n)),
            None => !clipped_away(d, n),
        };
        self.visible(d, id) && !type_unpainted(d, id) && reaches()
    }

    /// Whether visible copies of what a clipping group paints stayed type for their inline graphics, when
    /// the last [`outline_text_in_place`] moved that paint out of the clipping path.
    pub fn separated_graphics_stay(&self) -> Option<bool> {
        self.separated_graphics_stay
    }

    /// Whether type `id` of `d`, which [`outline_text_in_place`] made `out` of, still paints as type: no
    /// objects are left for its inline graphics, which its shape effect would miss as instances.
    /// For separated paint, check all the copies. Otherwise, `showed` tells whether `id` showed
    /// ([`Self::shows`]) before outlining.
    pub fn graphics_stay(&self, d: &Document, id: NodeId, showed: bool, out: Option<&OutlinedInPlace>) -> bool {
        if let Some(stays) = self.separated_graphics_stay {
            return stays;
        }
        showed
            && self.graphics.get() == 0
            && match out {
                Some(out) => out.painted.iter().any(needs_graphics_art),
                None => d.node(id).is_some_and(needs_graphics_art),
            }
    }

    /// Whether the clip group or clipping layer `holder` of `d`, or an object around it, lies outside
    /// the output, as [`Scratch::cannot_show`] measures it for the plan. A group that neither clips
    /// nor paints or has effects shows only what is in it, so it is not measured. What is in a live
    /// object is not either, since its copies and bent art show elsewhere than their source, nor what
    /// is in a group with a fill or stroke of its own, which paints around the regions in it.
    fn off_output(&mut self, d: &Document, holder: NodeId) -> bool {
        let Some(regions) = &self.regions else { return false };
        for n in d.ancestry(holder).unwrap_or_default().into_iter().filter_map(|id| d.node(id)) {
            let decides = vectorcraft_doc::live::is_live(n) || n.appearance.paints_members();
            let off = (decides || n.clips() || effects_change_reach(n))
                && *self
                    .off
                    .entry(n.id)
                    .or_insert_with(|| !OutlineOutput::new(regions.as_slice(), d, n.id).reaches(|| vectorcraft_render::painted_bounds(d, n)));
            if off || decides {
                return off;
            }
        }
        false
    }

    /// The region of live object `live` of `d` ([`live_clip_region`]), with the object. It is in the
    /// clipping path of `holder`.
    fn region(&mut self, d: &Document, holder: NodeId, live: NodeId) -> Result<Option<(Node, Node)>, TooManyLiveObjects> {
        if self.refused.contains(&live) {
            return Err(TooManyLiveObjects);
        }
        let Some(n) = d.node(live) else { return Ok(None) };
        let shows = self.visible(d, live) && !region_unpainted(d, holder) && !clips_nothing_shown(d, live) && !self.off_output(d, holder);
        let left = if shows { &mut self.shown } else { &mut self.hidden };
        let region = live_clip_region(n, left);
        if region.is_err() {
            self.refused.insert(live);
        }
        Ok(region?.map(|region| (region, n.clone())))
    }
}

/// What [`outline_text_in_place`] put in a document for type.
pub struct OutlinedInPlace {
    /// Whether the replacement loses its source's text wrap options to the outline limit.
    pub wrap_dropped: bool,
    /// The object that stands for the type, or for the live object that held it in a clipping path.
    pub id: NodeId,
    /// The art that paints as the type did.
    pub painted: Vec<Node>,
    /// The group or layer that the type clips and the clip group in it that now has its fills and
    /// strokes, when they moved.
    pub moved: Option<(NodeId, NodeId)>,
}

/// Replace type `id` of `d` by its outlines ([`outlined_text_as_drawn`]), shown and locked as the
/// type is, each piece of them passed to `finish` first. Type in a clipping path becomes the region
/// it clips to ([`outlined_clipping_text`]), and so does a live object there that holds it
/// ([`live_clip_region`]). When the type is itself the clipping path of a group or layer that is not
/// in another clipping path, what it paints becomes art of that group or layer
/// ([`effects::separate_type_clip`]). So does what a group of type that is the clipping path paints,
/// with the paint of type outside `outlined` kept in the clipping path ([`separate_clipping_pieces`]).
/// If that paint cannot stay in place or a seeded mask cannot be baked in full, the type stays in
/// place and this returns `Ok(None)`.
/// The art of the type's inline graphics counts toward `work` ([`outlined_text_within`]).
/// An error, with `d` unchanged, when that live object makes too many objects for `work` to know its region.
pub fn outline_text_in_place(
    d: &mut Document,
    id: NodeId,
    work: &mut LiveClipWork,
    outlined: &dyn Fn(NodeId) -> bool,
    finish: &dyn Fn(&mut Node),
) -> Result<Option<OutlinedInPlace>, TooManyLiveObjects> {
    work.separated_graphics_stay = None;
    let Ok(pieces) = separate_clipping_pieces(d, id, &|other| other == id || outlined(other)) else { return Ok(None) };
    // The copies are ordinary art, in no clipping path. One that can't be outlined is among what the type
    // paints, as type.
    let mut stayed = vec![];
    let mut visible_graphics_stay = false;
    for (_, copy) in pieces.iter().flat_map(|p| &p.copies) {
        let graphics = work.graphics_left(d, *copy);
        if outline_text_as(d, *copy, Clips::Nothing, None, graphics, finish).is_none() {
            visible_graphics_stay |= graphics.get() == 0 && d.node(*copy).is_some_and(needs_graphics_art) && work.shows(d, *copy);
            stayed.extend(d.node(*copy).cloned());
        }
    }
    work.separated_graphics_stay = pieces.as_ref().map(|_| visible_graphics_stay);
    let clips = clips_by(d, id);
    let live = match clips {
        Clips::Part { holder, live: Some(live) } => work.region(d, holder, live)?,
        _ => None,
    };
    let graphics = work.graphics_left(d, id);
    let mut out = outline_text_as(d, id, clips, live, graphics, finish);
    if let (Some(out), Some(pieces)) = (&mut out, pieces) {
        for art in pieces.art {
            let Some(n) = d.node_mut(art) else { continue };
            finish(n);
            out.painted.push(n.clone());
        }
        out.painted.append(&mut stayed);
        out.moved = pieces.moved;
    }
    Ok(out)
}

/// [`outline_text_in_place`], for type that clips as `clips` tells, with the region and the source
/// of the live object that holds it in a clipping path (`live`), and the objects left for its inline
/// graphics (`graphics`).
fn outline_text_as(
    d: &mut Document,
    id: NodeId,
    clips: Clips,
    live: Option<(Node, Node)>,
    graphics: &Cell<u64>,
    finish: &dyn Fn(&mut Node),
) -> Option<OutlinedInPlace> {
    let text = d.node(id).filter(|n| matches!(n.kind, NodeKind::Text(_)))?.clone();
    let _marks = crate::intertwine::marks_around(d, id);
    let faces = (text.projection().is_some() || holds_graphics(&text)) && shows_faces(d, &text);
    let _shapes = effects::TypeOnOnePath::under_ancestors_of(d, id);
    let piece = |d: &mut Document, n: &Node| {
        let art = if matches!(n.kind, NodeKind::Text(_)) { outlined_text_within(d, n, graphics, faces).map(|(art, _)| art) } else { None };
        // A piece that stays as it is, such as the frame, gets an id of its own. Its random Transform
        // effects keep the values that the id of the type gives them.
        art.or_else(|| {
            let mut piece = crate::expand::has_seeded(n).then(|| n.clone())?;
            settle_objects(&mut piece).then_some(piece)
        })
    };
    if let Clips::Holder(holder) = clips {
        let unpainted = without_undrawn_paint(d, &text);
        if let Some(out) = separate_in_place(d, holder, unpainted.as_ref().unwrap_or(&text), &piece, finish) {
            return Some(out);
        }
    }
    let region = !matches!(clips, Clips::Nothing);
    let (outlines, from, wrap_dropped) = match live {
        Some((mut art, from)) => {
            let dropped = art.take_text_wrap(&from);
            (art, from, dropped)
        }
        None if region => {
            let mut art = outlined_clipping_text(d, &text)?;
            let dropped = art.take_text_wrap(&text);
            (art, text, dropped)
        }
        None => {
            let (art, dropped) = outlined_text_within(d, &text, graphics, faces)?;
            (art, text, dropped)
        }
    };
    let mut outlines = Node { visible: from.visible, locked: from.locked, ..d.reid_drawn(outlines) };
    // A clip finds the object that replaces its clipping path by the mark.
    if d.parent_of(from.id).and_then(|parent| d.node(parent)).is_some_and(|parent| parent.clips_by(&from)) {
        outlines.set_clipping_path(true);
    }
    let painted = if region { vec![] } else { vec![outlines.clone()] };
    finish(&mut outlines);
    let out = OutlinedInPlace { wrap_dropped, id: outlines.id, painted, moved: None };
    *d.node_mut(from.id)? = outlines;
    Some(out)
}

/// Put type `id` of `d`, when it is the clipping path of a group or layer that is in no other
/// clipping path and it paints, in pieces ([`effects::separate_type_clip`]): a path of the region it
/// clips to, and its frame and its fills and strokes as art of that group or layer. Hidden type is
/// put in pieces by its stored paint, the pieces staying hidden. Art with a random Transform effect
/// is baked here while it still has the source id that seeds the effect, except characters of type
/// on a plane (`on_plane`), which the caller outlines through the checked path with that seed. The
/// other characters of that art stay type for the caller to outline. Type without letters gives no
/// art of its fills and strokes ([`without_undrawn_paint`]). Returns `None` for other type and an
/// error if a piece's geometry cannot be baked in full.
pub fn separate_clipping_type(d: &mut Document, id: NodeId, on_plane: bool) -> Result<Option<OutlinedInPlace>, effects::IncompleteEffect> {
    let Clips::Holder(holder) = clips_by(d, id) else { return Ok(None) };
    let Some(text) = d.node(id).filter(|n| matches!(n.kind, NodeKind::Text(_))).cloned() else { return Ok(None) };
    let paint = Node { visible: true, ..text.clone() }.clip_paint();
    if paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none() {
        return Ok(None);
    }
    let failed = std::cell::Cell::new(None);
    let seeded = |d: &mut Document, n: &Node| {
        if !crate::expand::has_seeded(n) {
            return None;
        }
        let mut painted = n.clone();
        let masks = match bake_seeded_masks(d, &mut painted) {
            Ok(changed) => changed,
            Err(error) => {
                failed.set(Some(error));
                return None;
            }
        };
        // Projected text is still laid out and reshaped through the plane-specific path.
        if on_plane && matches!(n.kind, NodeKind::Text(_)) {
            return masks.then_some(painted);
        }
        if !crate::expand::has_seeded(&painted) {
            return masks.then_some(painted);
        }
        let mut for_bake = painted.clone();
        clear_nonpainting_row_effects(&mut for_bake, false);
        if !crate::expand::has_seeded(&for_bake) {
            return masks.then_some(painted);
        }
        match effects::try_live_outlines(|| effects::try_whole_effects(|| effects::bake_art(d, &for_bake))) {
            Ok(Ok(baked)) => baked.or_else(|| masks.then_some(painted)),
            _ => {
                failed.set(Some(effects::IncompleteEffect));
                None
            }
        }
    };
    let unpainted = without_undrawn_paint(d, &text);
    let outlines = separate_in_place(d, holder, unpainted.as_ref().unwrap_or(&text), &seeded, &|_| {});
    if let Some(out) = &outlines
        && let Some((wrapper, clip)) = out.moved
        && let Some(node) = d.node_mut(wrapper)
    {
        let paint =
            out.painted.iter().filter(|part| node.children().into_iter().flatten().any(|child| child.id == part.id)).map(|part| part.id).collect();
        node.extras_mut().clip_paint_bounds = Some(Box::new(vectorcraft_doc::ClipPaintBounds { clip, paint }));
    }
    failed.into_inner().map_or(Ok(outlines), Err)
}

/// Bake the seed-sensitive art of enabled masks before separating paint gives it new IDs.
/// Disabled masks stay live, including those nested in art that needs evaluation.
fn bake_seeded_masks(d: &mut Document, n: &mut Node) -> Result<bool, effects::IncompleteEffect> {
    fn visit(d: &mut Document, n: &mut Node, masking: bool) -> Result<bool, effects::IncompleteEffect> {
        use vectorcraft_render::effects::is_id_seeded as seeded;

        let mut changed = false;
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| !m.disabled) {
            changed |= visit(d, Arc::make_mut(&mut mask.art), true)?;
        }
        for child in n.children_mut().into_iter().flatten() {
            changed |= visit(d, Arc::make_mut(child), masking)?;
        }
        let seeded_here = n.appearance.effects.iter().any(seeded)
            || n.appearance.items.iter().any(|row| row.visible() && !row.paint().is_none() && row.effects().iter().any(seeded));
        if !masking || !seeded_here {
            return Ok(changed);
        }
        clear_nonpainting_row_effects(n, false);
        let evaluated =
            effects::try_live_outlines(|| effects::try_whole_effects(|| effects::bake_art(d, n))).map_err(|_| effects::IncompleteEffect)??;
        *n = evaluated.ok_or(effects::IncompleteEffect)?;
        Ok(true)
    }

    visit(d, n, false)
}

/// Clear effects on rows that cannot draw while preserving appearance order and row identities. With
/// `keep_clips`, clipping paths in `n` keep theirs, which reshape the clip whatever the rows paint.
fn clear_nonpainting_row_effects(n: &mut Node, keep_clips: bool) {
    let symbol = matches!(n.kind, NodeKind::SymbolInstance { .. });
    for row in n.appearance.items.iter_mut().filter(|row| !row.visible() || (!symbol && row.paint().is_none())) {
        row.effects_mut().clear();
    }
    let kept = n.clipping_path_index().filter(|_| keep_clips);
    for (_, child) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| kept != Some(*i)) {
        clear_nonpainting_row_effects(Arc::make_mut(child), keep_clips);
    }
    if n.extras().mask.is_some()
        && let Some(mask) = n.extras_mut().mask.as_mut().filter(|mask| !mask.disabled)
    {
        clear_nonpainting_row_effects(Arc::make_mut(&mut mask.art), keep_clips);
    }
}

/// Whether `n` uses the shapes of members that do not show: a compound shape does, and a Shaper Group
/// holds its original shapes at 0% opacity.
pub(super) fn uses_hidden_members(n: &Node) -> bool {
    n.is_compound_shape() || n.extras().shaper.is_some()
}

/// [`can_show`], where a compound shape or Shaper Group ([`uses_hidden_members`]) goes by its own
/// visibility and opacity.
fn may_draw(n: &Node, parent_knockout: bool) -> bool {
    if uses_hidden_members(n) { n.visible && (n.opacity > 0.0 || parent_knockout) } else { can_show(n, parent_knockout) }
}

/// Clear the effects of `n`, of its fills and strokes, of the frame of type, and of the art in it and in
/// its opacity masks.
fn clear_all_effects(n: &mut Node) {
    let clear = |a: &mut Appearance| {
        a.effects.clear();
        a.items.iter_mut().for_each(|row| row.effects_mut().clear());
    };
    clear(&mut n.appearance);
    if let NodeKind::Text(t) = &mut n.kind {
        t.type_path_paint.as_deref_mut().into_iter().for_each(clear);
    }
    n.children_mut().into_iter().flatten().for_each(|c| clear_all_effects(Arc::make_mut(c)));
    if n.extras().mask.is_some()
        && let Some(mask) = n.extras_mut().mask.as_mut()
    {
        clear_all_effects(Arc::make_mut(&mut mask.art));
    }
}

/// What keeps the size of `n`, art that does not show, for the effects around it, without effects of its
/// own: `n` itself, or a path of its visual bounds when a live object in it would be evaluated. `None`
/// when it has no size.
fn unpainted_stand_in(n: &Node) -> Option<Node> {
    if !vectorcraft_doc::live::subtree_has_live(n) {
        let mut n = n.clone();
        clear_all_effects(&mut n);
        return Some(n);
    }
    let mut stand_in = Node::path(n.id, shapes::rectangle(n.visual_bounds()?), Appearance::default());
    (stand_in.visible, stand_in.opacity) = (n.visible, n.opacity);
    Some(stand_in)
}

/// Take the art out of `n` that cannot draw, with its effects: the objects in it that are hidden or at 0%
/// opacity, the groups and layers that show nothing, a clipping path that paints nothing included, and the
/// effects of rows that do not paint, but for those of clipping paths. The clipping path of a group that
/// shows something stays, and so do the members of compound shapes and live objects. An object at 0%
/// opacity stays as it is in a knockout group, where it removes the art below it, and in an object that
/// draws with its shape, where a row at 0% opacity stays too. `clear` tells whether `n` is in one of
/// those. When `n` itself or the art of an opacity mask cannot draw, it stays without its effects, and so
/// does art without paint ([`has_nothing_to_draw`]). In a group or layer whose effects measure its members,
/// such as Crop Marks, what is taken out leaves an unpainted object of its size ([`unpainted_stand_in`]).
pub(crate) fn drop_hidden_art(n: &mut Node, clear: ClearShape) {
    fn visit_root(n: &mut Node, clear: ClearShape) {
        let draws = clear.shows() || may_draw(n, false);
        if draws {
            visit(n, clear, true, false);
        }
        if !draws || (!clear.shows() && has_nothing_to_draw(n, false)) {
            clear_all_effects(n);
        }
    }
    // `drawn`: nothing around `n` keeps what it draws at 0% opacity. `measured`: the effects of a group or
    // layer around `n` measure it.
    fn visit(n: &mut Node, clear: ClearShape, drawn: bool, measured: bool) {
        // The knockout shape of an object is what its rows paint.
        if !clear.in_shapes() {
            for row in n.appearance.items.iter_mut().filter(|row| row.opacity() <= 0.0 && !row.effects().iter().any(effects::paints_without_art)) {
                row.effects_mut().clear();
            }
        }
        if n.extras().mask.is_some()
            && let Some(mask) = n.extras_mut().mask.as_mut().filter(|mask| !mask.disabled)
        {
            // A mask draws its root object also when that is hidden.
            let art = Arc::make_mut(&mut mask.art);
            let visible = std::mem::replace(&mut art.visible, true);
            visit_root(art, ClearShape::default());
            art.visible = visible;
        }
        // A live object can use the shapes of members that do not show too.
        if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || uses_hidden_members(n) {
            return;
        }
        let clip_at = n.clipping_path_index();
        let drawn = drawn && (n.opacity > 0.0 || (clear.knockout && !n.knockout_shape));
        let clear = ClearShape {
            knockout: n.knocks_out(clear.knockout),
            painted: clip_at.is_none() && (clear.painted || n.appearance.paints_members()),
            effects: clear.effects || effects_use_shapes(n),
        };
        let measured = measured || effects_mix_members(n);
        let Some(children) = n.children_mut() else { return };
        let mut places = 0..;
        children.retain_mut(|c| {
            // What is in a clipping path clips at any opacity.
            if clip_at.is_some() && clip_at == places.next() {
                return true;
            }
            // A knockout shape that follows the opacity removes nothing at 0%.
            let removes = c.opacity > 0.0 || !c.knockout_shape;
            let shows = if clear.in_shapes() { c.visible } else { drawn && removes && may_draw(c, clear.knockout) };
            if shows && !clear.shows() && has_nothing_to_draw(c, false) {
                clear_all_effects(Arc::make_mut(c));
            } else if shows {
                visit(Arc::make_mut(c), clear, drawn, measured);
            } else if measured && let Some(stand_in) = unpainted_stand_in(c) {
                *c = Arc::new(stand_in);
                return true;
            }
            shows
        });
    }
    visit_root(n, clear);
    clear_nonpainting_row_effects(n, true);
}

/// The art of `nodes`, objects of `d` drawn without the layers and groups around them, that shows
/// ([`drop_hidden_art`]). In a knockout group or page, art at 0% opacity still removes the art below it,
/// so it stays unless its knockout shape follows its opacity. The commands draw an object of `nodes` that
/// is hidden too, so it counts as visible.
pub fn shown_art(d: &Document, nodes: &[Node]) -> Vec<Node> {
    let shows = |n: &Node, clear: ClearShape| n.opacity > 0.0 || (!n.knockout_shape && clear.knockout);
    let with_clear = nodes.iter().map(|n| (n, ClearShape::drawn_alone(d, n.id)));
    with_clear
        .filter(|(n, clear)| shows(n, *clear))
        .map(|(n, clear)| {
            let mut n = n.clone();
            n.visible = true;
            drop_hidden_art(&mut n, clear);
            n
        })
        .collect()
}

/// [`effects::bake_art`], where an effect that could not be applied in full fails the enclosing
/// evaluation that requires whole effects ([`effects::try_whole_effects`]) only in art that shows
/// ([`drop_hidden_art`], which takes `clear`). When one fails, `n` is baked again without its
/// other art, and without its effects where it does not show itself.
fn bake_shown(d: &mut Document, n: &Node, clear: ClearShape) -> Option<Node> {
    if !effects::requires_whole_effects() {
        return effects::bake_art(d, n);
    }
    let (baked, incomplete) = effects::noting_incomplete_effects(|| effects::bake_art(d, n));
    if !incomplete {
        return baked;
    }
    let mut shown = n.clone();
    drop_hidden_art(&mut shown, clear);
    let baked = effects::bake_art(d, &shown);
    baked.or(Some(shown))
}

/// Whether `id` is in a clipping group marked to paint as its type does.
pub fn painted_clipping_piece(d: &Document, id: NodeId) -> bool {
    painted_piece_holder(d, id).is_some()
}

/// The group or layer that clips to the marked group that `id` is in ([`painted_clipping_piece`]).
pub fn painted_piece_holder(d: &Document, id: NodeId) -> Option<NodeId> {
    let Clips::Part { holder, live: None } = clips_by(d, id) else { return None };
    d.node(holder)?.clipping_path()?.extras().clip_pieces.then_some(holder)
}

/// What [`separate_clipping_pieces`] put in a document for a group of clipping type.
pub struct SeparatedPieces {
    /// Each separated type object's id and the id of its copy with fills or strokes.
    pub copies: Vec<(NodeId, NodeId)>,
    /// The objects that paint: the group of the type's frames, of its fills and of its strokes.
    pub art: Vec<NodeId>,
    /// The group or layer that the type clips and the clip group in it that now has its fills and
    /// strokes, when they moved.
    pub moved: Option<(NodeId, NodeId)>,
}

/// Why [`separate_clipping_pieces`] leaves a document as it is.
pub enum SeparateClippingPiecesError {
    /// The paint of other type in the group would look different.
    KeepLinkedPaint,
    /// A seeded mask could not be baked in full, or a blend with random keys makes too many objects.
    IncompleteEffect,
}

/// When type `id` of `d` is in a group of type that is the clipping path of a group or layer and
/// paints ([`Node::clips_as_type`]), put what the group paints beside the region it clips to
/// ([`effects::separate_clipping_text_paint`]): its frames and its strokes around the clip group, its
/// fills behind the clipped art. The type stays in the clipping path without paint, and the copies
/// that paint stay type for the caller to outline. The paint of hidden type and groups stays hidden.
/// Type that `outlined` does not hold for stays in the group with its paint. Returns an error if that
/// changes how the group looks ([`stays_apart`], [`keep_clip_paint`]) or a seeded mask cannot be baked in full.
/// Returns `Ok(None)` if the target type has no paint to separate.
/// In either case `d` stays unchanged.
pub fn separate_clipping_pieces(
    d: &mut Document,
    id: NodeId,
    outlined: &dyn Fn(NodeId) -> bool,
) -> Result<Option<SeparatedPieces>, SeparateClippingPiecesError> {
    let Clips::Part { holder, live: None } = clips_by(d, id) else { return Ok(None) };
    let Some(holder_node) = d.node(holder) else { return Ok(None) };
    let (Some(at), Some(source)) = (holder_node.clipping_path_index(), holder_node.clipping_path()) else { return Ok(None) };
    if !matches!(source.kind, NodeKind::Group { .. }) || !source.clips_as_type() {
        return Ok(None);
    }
    // Skip laying out the group when the target type has no paint to separate.
    if d.node(id).and_then(|n| without_undrawn_paint(d, n)).is_some_and(|unpainted| !effects::clip_paints(&Node { visible: true, ..unpainted })) {
        return Ok(None);
    }
    let mut shown = holder_node.clone();
    let Some(first) = shown.children_mut().and_then(|children| children.get_mut(at)) else { return Ok(None) };
    let first = Arc::make_mut(first);
    let mut stays = false;
    let mut hidden = HashSet::new();
    let mut progresses = false;
    let mut extracts = |n: &Node| {
        let selected = outlined(n.id);
        if selected && n.id == id {
            let paint = Node { visible: true, ..n.clone() }.clip_paint();
            progresses = paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some();
        }
        selected
    };
    prepare_clipping_pieces(d, first, &mut extracts, &mut stays, &mut hidden);
    if !progresses {
        return Ok(None);
    }
    let (clip, visible, locked) = (first.id, source.visible, first.locked);
    let paint = first.clip_paint();
    let mut copied = HashSet::new();
    for piece in paint.fill.iter().chain(paint.stroke.iter()) {
        piece.walk(&mut |n| {
            copied.insert(n.id);
        });
    }
    let Some(mut separated) = effects::separate_clipping_text_paint(&shown, true) else { return Ok(None) };
    let region = clipping_group_mut(&mut separated, clip).ok_or(SeparateClippingPiecesError::KeepLinkedPaint)?;
    if (stays && !stays_apart(d, source, outlined)) || !keep_clip_paint(region, source, outlined, &copied, stays) {
        return Err(SeparateClippingPiecesError::KeepLinkedPaint);
    }
    region.extras_mut().clip_pieces = stays;
    keep_sublayers(&mut separated);
    let mut out = SeparatedPieces { copies: vec![], art: vec![], moved: None };
    let clips = separated.clipping_path_index();
    // Baking and copying pieces can change the document's ids and resources.
    let mut staged = d.clone();
    for (i, c) in separated.children_mut().into_iter().flatten().enumerate() {
        let c = Arc::make_mut(c);
        if c.id == holder {
            let clips = c.clipping_path_index();
            for (i, c) in c.children_mut().into_iter().flatten().enumerate().filter(|(_, c)| c.id == clip) {
                settle_piece(&mut staged, Arc::make_mut(c), Some(i) == clips, (visible, locked), &hidden, &mut out)
                    .map_err(|_| SeparateClippingPiecesError::IncompleteEffect)?;
            }
            c.id = staged.alloc_id();
            out.moved = Some((holder, c.id));
        } else if c.id == clip {
            settle_piece(&mut staged, c, Some(i) == clips, (visible, locked), &hidden, &mut out)
                .map_err(|_| SeparateClippingPiecesError::IncompleteEffect)?;
        }
    }
    if let Some((_, inner)) = out.moved {
        let paint = separated.children().into_iter().flatten().map(|c| c.id).filter(|id| out.art.contains(id)).collect();
        separated.extras_mut().clip_paint_bounds = Some(Box::new(vectorcraft_doc::ClipPaintBounds { clip: inner, paint }));
    }
    // The region is made under the art; an open document keeps clipping paths on top of theirs.
    separated.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    let Some(node) = staged.node_mut(holder) else { return Ok(None) };
    *node = separated;
    *d = staged;
    Ok(Some(out))
}

/// Show the type to extract and the groups around it. Leave the other type and the paint that type
/// has no letters for ([`without_undrawn_paint`]) out of the paint.
fn prepare_clipping_pieces(
    d: &Document,
    n: &mut Node,
    selected: &mut dyn FnMut(&Node) -> bool,
    stays: &mut bool,
    hidden: &mut HashSet<NodeId>,
) -> bool {
    let extracts = match &mut n.kind {
        NodeKind::Text(_) => {
            let extracts = selected(n);
            if extracts {
                if let Some(unpainted) = without_undrawn_paint(d, n) {
                    *n = unpainted;
                }
            } else {
                effects::clear_clipping_text_paint(n);
                *stays = true;
            }
            extracts
        }
        NodeKind::Group { children, clip: false } => {
            let mut extracts = false;
            for child in children {
                extracts |= prepare_clipping_pieces(d, Arc::make_mut(child), selected, stays, hidden);
            }
            extracts
        }
        _ => false,
    };
    if extracts && !std::mem::replace(&mut n.visible, true) {
        hidden.insert(n.id);
    }
    extracts
}

/// Whether the paint that moves out of `group` stays clear of the type that remains.
fn stays_apart(d: &Document, group: &Node, outlined: &dyn Fn(NodeId) -> bool) -> bool {
    let (mut moves, mut stays) = (vec![], vec![]);
    let mut known = true;
    group.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Group { clip: false, .. }) && (has_effects(n) || n.appearance.paints_members() || !n.has_default_transparency())
        {
            known = false;
        }
        if !known || !n.visible || n.opacity <= 0.0 || n.is_ruler_guide() {
            return;
        }
        let is_type = matches!(n.kind, NodeKind::Text(_));
        let paint;
        let parts = if is_type {
            paint = without_undrawn_paint(d, n).as_ref().unwrap_or(n).clip_paint();
            [paint.background.as_ref(), paint.fill.as_ref(), paint.stroke.as_ref()]
        } else {
            [n.appearance.paints_members().then_some(n), None, None]
        };
        let mut drawn = None;
        for part in parts.into_iter().flatten() {
            let Some(bounds) = vectorcraft_render::painted_bounds(d, part).filter(finite) else {
                known = false;
                return;
            };
            drawn = craft_geom::union_opt(drawn, Some(bounds));
        }
        let boxes: &mut Vec<Rect> = if !is_type || outlined(n.id) { &mut moves } else { &mut stays };
        boxes.extend(drawn);
    });
    known && !moves.iter().any(|a| stays.iter().any(|b| a.overlaps(*b)))
}

/// The clipping path `clip` in `n`, a group or layer that clips to it or that holds the clip group that
/// does.
fn clipping_group_mut(n: &mut Node, clip: NodeId) -> Option<&mut Node> {
    if let Some(at) = n.clipping_path_index() {
        return n.children_mut()?.get_mut(at).map(Arc::make_mut);
    }
    let group = n.children_mut()?.iter_mut().find(|c| c.clipping_path().is_some_and(|m| m.id == clip)).map(Arc::make_mut)?;
    let at = group.clipping_path_index()?;
    group.children_mut()?.get_mut(at).map(Arc::make_mut)
}

/// Restore the other type's paint and remove copied non-type paint while keeping its region effects.
fn keep_clip_paint(region: &mut Node, source: &Node, outlined: &dyn Fn(NodeId) -> bool, copied: &HashSet<NodeId>, stays: bool) -> bool {
    match &source.kind {
        NodeKind::Text(_) if outlined(source.id) => {
            // The Crop Marks have left the region.
            if region.extras().marks_around.is_some() {
                region.extras_mut().marks_around = None;
            }
            !stays || matches!(region.kind, NodeKind::Text(_))
        }
        NodeKind::Text(_) => {
            *region = source.clone();
            true
        }
        NodeKind::Group { children, clip: false } => region.children_mut().is_some_and(|members| {
            members.iter_mut().zip(children).all(|(member, source)| keep_clip_paint(Arc::make_mut(member), source, outlined, copied, stays))
        }),
        NodeKind::Path { .. } | NodeKind::Compound { .. } if copied.contains(&source.id) => {
            for item in &mut region.appearance.items {
                *item.paint_mut() = vectorcraft_doc::color::Paint::None;
            }
            true
        }
        _ if copied.contains(&source.id) => {
            region.appearance.items.clear();
            region.appearance.contents_index = None;
            true
        }
        _ => true,
    }
}

/// Give what is in `n` with a random Transform effect the values it draws with under its own id, so
/// that a copy under another id draws the same. A blend whose keys take random values becomes the group
/// of its keys and steps ([`settle_for_new_ids`](vectorcraft_doc::random_transform::settle_for_new_ids)).
/// An error when that makes too many objects, or when a seeded mask cannot be baked in full.
fn settle_random(d: &mut Document, n: &mut Node) -> Result<(), effects::IncompleteEffect> {
    // The steps of a blend that becomes a group have masks of their own to bake.
    if !vectorcraft_doc::random_transform::settle_for_new_ids(n) {
        return Err(effects::IncompleteEffect);
    }
    bake_seeded_masks(d, n)?;
    // A disabled mask is not baked.
    if settle_masks(n) { Ok(()) } else { Err(effects::IncompleteEffect) }
}

/// Give `n` and the objects in it and in its opacity masks the values that their random Transform
/// effects draw with under their own ids
/// ([`settle_for_new_ids`](vectorcraft_doc::random_transform::settle_for_new_ids)). `false` when that makes
/// too many objects.
#[must_use]
fn settle_objects(n: &mut Node) -> bool {
    vectorcraft_doc::random_transform::settle_for_new_ids(n) && settle_masks(n)
}

/// [`settle_objects`] for the art of the opacity masks of `n` and of the objects in it.
#[must_use]
fn settle_masks(n: &mut Node) -> bool {
    n.extras_if_any().and_then(|e| e.mask.as_mut()).is_none_or(|mask| settle_objects(Arc::make_mut(&mut mask.art)))
        && n.children_mut().into_iter().flatten().all(|c| settle_masks(Arc::make_mut(c)))
}

/// Show and lock `piece`, a part of a group of clipping type, as that group is, and give one that
/// paints (not the `region`) ids of its own, noted in `out`. Its type is laid out as part of the
/// original paragraphs. A group in the region around type that keeps strokes gets an id of its own.
fn settle_piece(
    d: &mut Document,
    piece: &mut Node,
    region: bool,
    (visible, locked): (bool, bool),
    hidden: &HashSet<NodeId>,
    out: &mut SeparatedPieces,
) -> Result<(), effects::IncompleteEffect> {
    fn restore_visibility(n: &mut Node, hidden: &HashSet<NodeId>) {
        let id = n.id;
        if hidden.contains(&id) {
            n.visible = false;
        }
        for child in n.children_mut().into_iter().flatten().filter(|c| c.id != id) {
            restore_visibility(Arc::make_mut(child), hidden);
        }
    }
    /// A type object: its id, whether its first paragraph goes on from another frame, and its
    /// [`vectorcraft_doc::TextObject::first_para_lead`].
    type Source = (NodeId, bool, Option<char>);
    fn pair(n: &mut Node, sources: &mut impl Iterator<Item = Source>, copies: &mut Vec<(NodeId, NodeId)>) {
        let id = n.id;
        if let NodeKind::Text(t) = &mut n.kind
            && let Some((source, continues, lead)) = sources.next()
        {
            (t.first_para_continues, t.first_para_lead) = (continues, lead);
            copies.push((source, id));
        }
        for c in n.children_mut().into_iter().flatten() {
            pair(Arc::make_mut(c), sources, copies);
        }
    }
    fn own_ids(d: &mut Document, n: &mut Node) {
        let id = n.id;
        let Some(children) = n.children_mut() else { return };
        let shared = children.iter().any(|c| c.id == id);
        children.iter_mut().for_each(|c| own_ids(d, Arc::make_mut(c)));
        if shared {
            n.id = d.alloc_id();
        }
    }
    if !hidden.is_empty() {
        restore_visibility(piece, hidden);
    }
    (piece.visible, piece.locked) = (visible, locked);
    if region {
        own_ids(d, piece);
        return Ok(());
    }
    settle_random(d, piece)?;
    let mut sources = vec![];
    piece.walk(&mut |c| {
        if let NodeKind::Text(t) = &c.kind {
            sources.push((c.id, t.first_para_continues, t.first_para_lead));
        }
    });
    *piece = d.reid_drawn(piece.clone());
    pair(piece, &mut sources.into_iter(), &mut out.copies);
    out.art.push(piece.id);
    Ok(())
}

/// Put `text`, the clipping path of group or layer `holder`, in pieces
/// ([`effects::separate_type_clip`]), each that paints replaced by what `outline` makes of it.
fn separate_in_place(
    d: &mut Document,
    holder: NodeId,
    text: &Node,
    outline: &dyn Fn(&mut Document, &Node) -> Option<Node>,
    finish: &dyn Fn(&mut Node),
) -> Option<OutlinedInPlace> {
    let mut shown = d.node(holder)?.clone();
    let at = shown.clipping_path_index()?;
    let first = Arc::make_mut(shown.children_mut()?.get_mut(at)?);
    // Hidden type gives its frame only while it is shown: the pieces are hidden again below.
    *first = Node { visible: true, ..text.clone() };
    // Retrying without effects always gives a glyph region, empty when there are no letters.
    let region = effects::clip_region_path(text).is_some();
    let frame = first.clip_paint().background;
    let marks = first.clip_crop_marks();
    if !region {
        // The Crop Marks stay, so that they are a piece of their own.
        first.appearance.effects.retain(|e| marks.is_some() && e.id == effects::CROP_MARKS);
    }
    let mut separated = effects::separate_type_clip(&shown)?;
    if !region {
        clip_all_away(&mut separated, text, frame.as_ref(), marks.as_ref());
    }
    keep_sublayers(&mut separated);
    let mut out = OutlinedInPlace { wrap_dropped: false, id: text.id, painted: vec![], moved: None };
    outline_parts(d, &mut separated, text, outline, finish, &mut out);
    effects::settle_object_pieces(d, &mut separated, in_clipping_path(d, holder));
    // The region is made under the art; an open document keeps clipping paths on top of theirs.
    separated.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    *d.node_mut(holder)? = separated;
    Some(out)
}

/// Empty the region in `n`, the group or layer that `text` clipped, put in pieces without its
/// effects but Crop Marks, and give the pieces that paint those effects: `frame` is the type's frame with
/// them, below the clip group in `n`, and `marks` the box of its Crop Marks, above it.
fn clip_all_away(n: &mut Node, text: &Node, frame: Option<&Node>, marks: Option<&Node>) {
    let (holder, clip_at) = (n.id, n.clipping_path_index());
    let mut above = false;
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        if c.id == holder {
            clip_all_away(Arc::make_mut(c), text, frame, marks);
            above = true;
        } else if c.id == text.id {
            let c = Arc::make_mut(c);
            match (&mut c.kind, if above { marks } else { frame }) {
                (NodeKind::Path { path, .. }, _) if clip_at == Some(i) => *path = Default::default(),
                (NodeKind::Text(_), _) => {
                    c.appearance.effects = text.appearance.effects.clone();
                    if !above {
                        // The fills are in the clip group, and the marks draw over it.
                        c.appearance.effects.retain(|e| !e.visible || e.id != effects::CROP_MARKS);
                    }
                }
                (_, Some(piece)) => *c = piece.clone(),
                _ => {}
            }
        }
    }
}

/// Make the clip group in `n` ([`effects::separate_type_clip`]) a sublayer like `n` when it holds
/// layers, which no group can.
fn keep_sublayers(n: &mut Node) {
    let (id, name, mut kind) = (n.id, n.name.clone(), n.kind.clone());
    let Some(inner) = n.children_mut().into_iter().flatten().find(|c| c.id == id) else { return };
    let inner = Arc::make_mut(inner);
    let members = inner.children().cloned().unwrap_or_default();
    if members.iter().any(|c| c.is_layer())
        && let NodeKind::Layer { children, clip, .. } = &mut kind
    {
        (*children, *clip) = (members, true);
        (inner.name, inner.kind) = (name, kind);
    }
}

/// Give the pieces of type `text` in `n`, the group or layer it clipped
/// ([`effects::separate_type_clip`]), ids of their own, those that paint replaced by what `outline`
/// makes of them, each shown and locked as the type is. The other art keeps its ids.
fn outline_parts(
    d: &mut Document,
    n: &mut Node,
    text: &Node,
    outline: &dyn Fn(&mut Document, &Node) -> Option<Node>,
    finish: &dyn Fn(&mut Node),
    out: &mut OutlinedInPlace,
) {
    let (holder, clip_at) = (n.id, n.clipping_path_index());
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        if c.id == holder {
            let inner = Arc::make_mut(c);
            outline_parts(d, inner, text, outline, finish, out);
            inner.id = d.alloc_id();
            out.moved = Some((holder, inner.id));
        } else if c.id == text.id {
            let region = clip_at == Some(i);
            let outlines = if region { None } else { outline(d, c) };
            let outlines = outlines.unwrap_or_else(|| Node::clone(c));
            let mut piece = Node { visible: text.visible, locked: text.locked, ..d.reid_drawn(outlines) };
            // Lay out the text piece as part of the original paragraph.
            if let (NodeKind::Text(source), NodeKind::Text(t)) = (&c.kind, &mut piece.kind) {
                (t.first_para_continues, t.first_para_lead) = (source.first_para_continues, source.first_para_lead);
            }
            if region {
                out.wrap_dropped |= piece.take_text_wrap(text);
                out.id = piece.id;
            } else {
                piece.set_clipping_path(false);
                out.painted.push(piece.clone());
            }
            finish(&mut piece);
            *c = Arc::new(piece);
        }
    }
}

/// What an object clips ([`clips_by`]).
pub enum Clips {
    Nothing,
    /// It is the clipping path of this group or layer, which is in no other clipping path.
    Holder(NodeId),
    /// It is in the clipping path of the group or layer `holder`, which is in no other clipping
    /// path, and in the outermost live object `live` there if any.
    Part {
        holder: NodeId,
        live: Option<NodeId>,
    },
}

/// Whether type `id` of `d` is in the clipping path of a group or layer that paints nothing
/// ([`region_unpainted`]). The opacity of what is in the clipping path does not count: it clips at
/// any opacity.
pub(super) fn clips_unpainted_art(d: &Document, id: NodeId) -> bool {
    matches!(clips_by(d, id), Clips::Part { holder, .. } if region_unpainted(d, holder))
}

/// Whether nothing paints object `holder` of `d`, or the region of that clip group or clipping layer,
/// for its opacity: it [`draws_nothing_at_opacity`], and no fill or stroke of a group or layer around it
/// that draws paints its shape ([`ClearShape::painted`]).
pub(super) fn region_unpainted(d: &Document, holder: NodeId) -> bool {
    draws_nothing_at_opacity(d, holder) && !clear_shape(d, holder).painted
}

/// Whether type `id` of `d` draws nothing for its opacity or that of the groups and layers around it
/// ([`draws_nothing_at_opacity`]), and no group or layer around it that shows has a fill or stroke of
/// its own, which would paint the shapes of the type. For type in a live object, or in one with effects
/// that can draw with its shapes ([`effects_mix_members`]), the outermost of those objects decides: a
/// step of a blend shows between type at 0% opacity and other type.
fn type_unpainted(d: &Document, id: NodeId) -> bool {
    let around = d.ancestry(id).unwrap_or_default();
    let decides = |n: &Node| vectorcraft_doc::live::is_live(n) || effects_mix_members(n);
    let outer = around.into_iter().find(|a| *a != id && d.node(*a).is_some_and(decides)).unwrap_or(id);
    let painted = |id: &NodeId| d.node(*id).is_some_and(|n| n.appearance.paints_members()) && !draws_nothing_at_opacity(d, *id);
    draws_nothing_at_opacity(d, outer) && !d.ancestry(outer).unwrap_or_default().iter().any(painted)
}

/// Whether the clipping paths around type `n` of `d` hide all it paints ([`OutlineOutput::misses`]). In a
/// group or layer with a fill or stroke of its own it counts as shown: a stroke there can reach into
/// the clip from the shapes of the type. The type is measured only when a group or layer around it clips.
pub fn clipped_away(d: &Document, n: &Node) -> bool {
    let ancestry = d.ancestry(n.id).unwrap_or_default();
    let around = || ancestry.iter().filter(|id| **id != n.id).filter_map(|id| d.node(*id));
    around().any(Node::clips) && !around().any(|a| a.appearance.paints_members()) && OutlineOutput::new(None::<&[Rect]>, d, n.id).misses(d, n)
}

/// Whether object `id` of `d`, or a group or layer around it, is at 0% opacity and removes no art below
/// it ([`draws_nothing`]).
pub(super) fn draws_nothing_at_opacity(d: &Document, id: NodeId) -> bool {
    let mut in_knockout = d.in_knockout_page(id);
    d.ancestry(id).into_iter().flatten().filter_map(|id| d.node(id)).any(|n| {
        let nothing = draws_nothing(n, in_knockout);
        in_knockout = n.knocks_out(in_knockout);
        nothing
    })
}

/// What object `id` of `d` clips as the clipping path of a clip group or clipping layer, or in it.
pub fn clips_by(d: &Document, id: NodeId) -> Clips {
    let mut nodes = &d.layers;
    // The clip whose member the next object on the way down is, and the index of its clipping path.
    let mut holder: Option<(NodeId, usize)> = None;
    // `part` is the group or layer whose clipping path holds the objects reached.
    let (mut part, mut live) = (None, None);
    for i in d.index_path(id).unwrap_or_default() {
        let Some(n) = nodes.get(i) else { break };
        // The clip whose clipping path `n` is.
        let clipped = holder.filter(|(_, at)| *at == i).map(|(id, _)| id);
        // A clip group clips by its clipping path alone: its other art is no part of a region.
        part = part.filter(|_| live.is_some() || holder.is_none() || clipped.is_some());
        if n.id == id {
            return match (part, clipped) {
                (Some(holder), _) => Clips::Part { holder, live },
                (None, Some(holder)) => Clips::Holder(holder),
                (None, None) => Clips::Nothing,
            };
        }
        part = part.or(clipped);
        if part.is_some() && live.is_none() && vectorcraft_doc::live::is_live(n) {
            live = Some(n.id);
        }
        holder = n.clipping_path_index().map(|at| (n.id, at));
        let Some(children) = n.children() else { break };
        nodes = children;
    }
    Clips::Nothing
}

/// Whether object `id` of `d` is the clipping path of a clip group or clipping layer, or in it.
pub fn in_clipping_path(d: &Document, id: NodeId) -> bool {
    !matches!(clips_by(d, id), Clips::Nothing)
}

/// `to` (art made from `from`, which is no group or layer) with `from`'s name, transparency, opacity
/// mask, text wrap options ([`Node::take_text_wrap`]) and effects, without the visible Pathfinder
/// effects, which do nothing on `from` and would combine its art, unless its 3D effect builds faces
/// for them ([`effects::take_group_effects`]). `to` also has `from`'s attributes and mode in a
/// compound shape ([`Node::stand_in_for`]). `clipping` tells whether `from`, an object for `doc`, is
/// in a clipping path there.
pub fn carry(doc: &Document, from: &Node, to: Node, clipping: bool) -> Node {
    carry_with_wrap(doc, from, to, clipping).0
}

/// [`carry`], with the wrap handoff's limit result.
pub fn carry_with_wrap(doc: &Document, from: &Node, mut to: Node, clipping: bool) -> (Node, bool) {
    to.set_clipping_path(from.is_clipping_path());
    to.name = from.name.clone();
    to.opacity = from.opacity;
    to.blend = from.blend;
    to.isolate = from.isolate;
    to.knockout_shape = from.knockout_shape;
    to.extras_mut().mask = from.extras().mask.clone();
    let dropped = to.take_text_wrap(from);
    to.stand_in_for(from);
    effects::take_group_effects(doc, &mut to, from, || clipping || from.is_clipping_path());
    (to, dropped)
}

/// `expanded`, the group that live object `n` of `doc` is evaluated into, with what [`carry`] gives it. A
/// distorted Repeater expands to the group carrying its boundary's effects, which run before the
/// Repeater's own. `clipping` is that of [`carry`].
pub(super) fn carried_live_art(doc: &Document, n: &Node, expanded: Node, clipping: bool) -> Node {
    let distortion = expanded.appearance.effects.clone();
    let mut carried = carry(doc, n, expanded, clipping);
    if !distortion.is_empty() {
        carried.appearance.effects = distortion;
        effects::take_live_effects(doc, &mut carried, n, clipping || n.is_clipping_path());
    }
    // As in [`instance_group`].
    effects::settle_raised_copies(&mut carried);
    carried
}

/// The keys of `doc`'s images that have see-through pixels (an alpha channel that isn't opaque
/// everywhere), those of the visible images in its art that hold their own pixels included. The root of
/// a symbol's art and of an enabled opacity mask is drawn when it is hidden too, and a disabled mask is
/// not drawn. The color glyphs of outlined type are left out.
pub fn see_through_images(doc: &Document) -> BTreeSet<String> {
    let mut keys: BTreeSet<String> = doc.images.iter().filter(|(_, b)| see_through(b)).map(|(k, _)| k.clone()).collect();
    let mut checked = BTreeSet::new();
    // The images that are pieces of outlined type, the inline graphics in it left out. A group is
    // visited before the objects in it.
    let mut glyphs: HashSet<*const Node> = HashSet::new();
    let drawn =
        |n: &Node, mask: Option<&vectorcraft_doc::OpacityMask>, symbol_root: bool| mask.map_or(n.visible || symbol_root, |mask| !mask.disabled);
    doc.visit_stored_where(drawn, |n, _| {
        if n.extras().type_outlines {
            let mut pieces = vec![n];
            while let Some(piece) = pieces.pop() {
                if piece.extras().inline_art {
                    continue;
                }
                if matches!(piece.kind, NodeKind::Image(_)) {
                    glyphs.insert(std::ptr::from_ref(piece));
                }
                pieces.extend(piece.children().into_iter().flatten().map(|c| c.as_ref()));
            }
        }
        if let NodeKind::Image(im) = &n.kind
            && !glyphs.contains(&std::ptr::from_ref(n))
            && let Some(blob) = &im.pixels
            && checked.insert(im.key.clone())
            && see_through(blob)
        {
            keys.insert(im.key.clone());
        }
    });
    keys
}

/// Whether `art` shows an image with see-through pixels of its own, as a 3D effect in Rendered mode
/// makes, where `o` counts see-through pixels as transparency.
pub(super) fn shows_see_through_pixels(art: &Node, o: &FlattenOptions) -> bool {
    let mut found = FlattenOptions {
        no_transparency: o.no_transparency.as_ref().map(|_| BTreeSet::new()),
        over_white: o.over_white.as_ref().map(super::options::OverWhite::unlooked),
        ..Default::default()
    };
    ImageAlpha::default().extend_made(art, &mut found, &mut see_through);
    found.draws_see_through_image(art)
}

/// Whether image `b` has see-through pixels.
pub(super) fn see_through(b: &ImageBlob) -> bool {
    b.mime != "image/jpeg" && b.has_transparency()
}

/// `n` shows an image of `keys` (itself or inside), a color-masked image's masked pixels counted as
/// what it shows.
pub fn draws_image(n: &Node, keys: &BTreeSet<String>) -> bool {
    !keys.is_empty()
        && n.visible
        && match &n.kind {
            NodeKind::Image(im) => keys.contains(&im.key) || Document::color_mask_of(n).is_some_and(|m| m.made_for(im) && keys.contains(&m.key)),
            _ => n.children().is_some_and(|ch| ch.iter().any(|c| draws_image(c, keys))),
        }
}

fn visible_fx(fx: &[Effect]) -> bool {
    fx.iter().any(|e| e.visible)
}

/// The opacity of the groups and layers around object `id` of `d`, multiplied, leaving out those that
/// are members of a knockout group, and whether the innermost one is a knockout group.
pub(super) fn enclosing_transparency(d: &Document, id: NodeId) -> (f32, bool) {
    let ancestry = d.ancestry(id).unwrap_or_default();
    let around = ancestry.iter().take(ancestry.len().saturating_sub(1)).filter_map(|id| d.node(*id));
    around.fold((1.0, false), |(opacity, knockout), a| (if knockout { opacity } else { opacity * a.opacity }, a.knocks_out(knockout)))
}

/// Effects on the object or on one of its fills or strokes that draws them, not a hidden one
/// (raster effects, once baked).
pub(super) fn has_effects(n: &Node) -> bool {
    visible_fx(&n.appearance.effects) || n.appearance.items.iter().any(|i| effects::draws_effects(n, i) && visible_fx(i.effects()))
}

pub fn masked(n: &Node) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
}

pub(super) fn has_outward_contour(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| effects::paints(i) && i.opacity() > 0.0 && i.paint().contour_outset() > 0.0)
}

/// Where `n` paints: its visual bounds grown by its effects.
pub fn painted(n: &Node) -> Option<Rect> {
    if !n.visible || n.is_guide() {
        return None;
    }
    let b = match n.children() {
        Some(ch) if !n.clips() && !matches!(n.kind, NodeKind::Compound { .. }) => {
            let own = has_outward_contour(n);
            ch.iter()
                .filter_map(|c| {
                    let from_container = if own { c.painted_by_container(&n.appearance, None) } else { None };
                    craft_geom::union_opt(painted(c), from_container)
                })
                .reduce(|a, b| a.union(b))?
        }
        _ => {
            let b = n.visual_bounds()?;
            // The box of a clip group leaves out the effects of its clipping path, whose frame and
            // strokes paint outside the clip with them.
            let clip = n.clipping_path().filter(|clip| effects::clip_has_effects(clip));
            let paint = clip.map(|clip| clip.clip_paint()).unwrap_or_default();
            [paint.background, paint.stroke].iter().flatten().filter_map(painted).fold(b, |a, b| a.union(b))
        }
    };
    let rows = n.appearance.items.iter().filter(|i| effects::draws_effects(n, i));
    let fx = rows.map(|i| effects::outset(i.effects(), b, n.id.0)).fold(effects::outset(&n.appearance.effects, b, n.id.0), f64::max);
    let b = b.inflate(fx, fx);
    // Baking leaves the copies of a distorted Repeater past the export's allowance to be drawn
    // with the boundary's geometry effects. Its symbol instances are placed as art already. No
    // document is at hand to find brushes in, so the box leaves room for brush art.
    if !effects::has_geometry(&n.appearance.effects) {
        return Some(b);
    }
    let no_symbols = Document::new(0.0, 0.0);
    let symbols = no_symbols.symbol_boxes();
    let brushed = vectorcraft_brush::reach_within(&symbols, n) > 0.0;
    let drawn = if brushed {
        vectorcraft_render::painted_bounds_within_limit(&symbols, n)
    } else {
        vectorcraft_render::bounds_within_limit(&symbols, n, vectorcraft_render::effect_bounds)
    };
    craft_geom::union_opt(Some(b), drawn)
}

/// Returns the painted bounds after applying each effect in order with raster grid spacing `line`.
fn effects_spread(fx: &[effects::RasterFx], bounds: Rect, line: f64) -> Rect {
    fx.iter().fold(bounds, |b, fx| fx.spread(b, line))
}

/// The largest pixels that the effects `fx` on art over `bounds` run on when it is drawn on `grid`:
/// larger ones than its own on a large object.
fn effects_pixels(fx: &[effects::RasterFx], bounds: Rect, grid: effects::PixelGrid) -> effects::PixelGrid {
    if fx.is_empty() {
        return grid;
    }
    effects::PixelGrid { px: vectorcraft_render::effect_pixel(effects_spread(fx, bounds, grid.line), grid.px), ..grid }
}

/// The largest pixels that art over `bounds` with the effects `fx` is drawn in on `grid`: a
/// Rasterize image's too.
pub(super) fn effects_grid(fx: &[effects::RasterFx], bounds: Rect, grid: effects::PixelGrid) -> effects::PixelGrid {
    effects_pixels(fx, bounds, grid).before(fx)
}

/// How far each of the effects `fx` on art over `bounds`, drawn on `grid`, carries what it runs on
/// ([`effects::RasterFx::carries_on`]).
pub(super) fn effects_carry(fx: &[effects::RasterFx], bounds: Rect, grid: effects::PixelGrid) -> Vec<f64> {
    each_effect(fx, bounds, grid, effects::RasterFx::carries_on)
}

/// How far each of the effects `fx` on art over `bounds`, drawn on `grid`, reads around what it
/// paints ([`effects::RasterFx::reads_on`]).
fn effects_reads(fx: &[effects::RasterFx], bounds: Rect, grid: effects::PixelGrid) -> Vec<f64> {
    each_effect(fx, bounds, grid, effects::RasterFx::reads_on)
}

/// `far` of each of the effects `fx` on art over `bounds`, drawn on `grid`: with what the ones
/// before it paint, and the pixels it runs on.
fn each_effect(
    fx: &[effects::RasterFx],
    bounds: Rect,
    grid: effects::PixelGrid,
    far: impl Fn(&effects::RasterFx, Rect, effects::PixelGrid) -> f64,
) -> Vec<f64> {
    let grid = effects_pixels(fx, bounds, grid);
    fx.iter().enumerate().map(|(i, one)| far(one, effects_spread(&fx[..i], bounds, grid.line), grid.before(&fx[i + 1..]))).collect()
}

/// How far the raster effects of the group or layer `n`, drawn on `grid`, and those of its fills and
/// strokes carry what its members paint, and the pixels its members are drawn in. `None` when it
/// paints nothing.
pub(super) fn container_carry(symbols: &SymbolBoxes, n: &Node, grid: effects::PixelGrid) -> Option<(f64, effects::PixelGrid)> {
    let bounds = n.visual_bounds()?;
    let whole = effects_bounds(symbols, n, bounds);
    let own = effects::raster_effects_of(&n.appearance.effects, n.id.0);
    let own_carry = effects_carry(&own, whole, grid).iter().sum::<f64>();
    let grid = effects_grid(&own, whole, grid);
    let rows = n.appearance.items.iter().filter(|i| effects::draws_effects(n, i));
    // Each effect runs on what the ones before it in its list paint. Those of a fill or stroke of
    // `n` run on that paint alone, so they add nothing to how far the effects of `n` carry.
    let carried = |fx: &[Effect]| effects_carry(&effects::raster_effects_of(fx, n.id.0), bounds, grid).iter().sum::<f64>();
    Some((rows.map(|i| carried(i.effects())).fold(own_carry, f64::max), grid))
}

/// What the raster effects of `n` itself run on, `bounds` being its visual bounds: also what the
/// effects of its members and those of its fills and strokes paint past them. Those of a fill or
/// stroke run on `bounds`.
pub(super) fn effects_bounds(symbols: &vectorcraft_doc::SymbolBoxes, n: &Node, bounds: Rect) -> Rect {
    vectorcraft_render::bounds_within_limit(symbols, n, vectorcraft_render::effect_source_bounds).filter(finite).map_or(bounds, |b| bounds.union(b))
}

/// Where art in `n` can lie that `n` or its effects and those of its fills and strokes paint on
/// `shown`. `bounds` is where `n` paints without its effects, and `whole` what its own effects run
/// on ([`effects_bounds`]). A shadow is also cast by the effects before it in the list, and the
/// effects of `n` apply to what its fills and strokes paint with theirs. An effect whose pixels
/// anything in the object can decide reads all of it when it paints on `shown`. `n` is drawn on `grid`.
pub(super) fn effects_source(n: &Node, shown: Rect, (bounds, whole): (Rect, Rect), grid: effects::PixelGrid) -> Rect {
    let own = effects_grid(&effects::raster_effects_of(&n.appearance.effects, n.id.0), whole, grid);
    let before = |shown: Rect, fx: &[Effect], bounds: Rect, grid: effects::PixelGrid| {
        let fx = effects::raster_effects_of(fx, n.id.0);
        let reads = effects_reads(&fx, bounds, grid);
        // The edge of what an effect paints can color a pixel in part.
        let edge = effects_grid(&fx, bounds, grid).px.max(1.0);
        fx.iter().zip(reads).enumerate().rev().fold(shown, |shown, (i, (one, reads))| {
            shown.union(match one {
                _ if one.reads_whole_object(grid.line) => {
                    let on_shown = touch(&shown, &effects_spread(&fx[..=i], bounds, grid.line).inflate(edge, edge));
                    if on_shown { effects_spread(&fx[..i], bounds, grid.line) } else { shown }
                }
                effects::RasterFx::DropShadow { dx, dy, .. } => {
                    let reach = reads - dx.abs().max(dy.abs());
                    (shown - craft_geom::Vec2::new(*dx, *dy)).inflate(reach, reach)
                }
                _ => shown.inflate(reads, reads),
            })
        })
    };
    let shown = before(shown, &n.appearance.effects, whole, grid);
    let rows = n.appearance.items.iter().filter(|i| effects::draws_effects(n, i));
    rows.map(|i| before(shown, i.effects(), bounds, own)).fold(shown, |a, b| a.union(b))
}

/// Where `n` can paint: where it paints ([`painted`]) and a margin of 1 pt for antialiasing,
/// once, however deep its groups nest.
pub fn reach(n: &Node) -> Option<Rect> {
    painted(n).map(|b| b.inflate(1.0, 1.0))
}

type Cancelled = vectorcraft_doc::cancel::Cancelled;

/// Whether `b` has finite coordinates and isn't inside out.
pub(super) fn finite(b: &Rect) -> bool {
    [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) && b.x0 <= b.x1 && b.y0 <= b.y1
}

/// Whether boxes `a` and `b` overlap or touch.
fn touch(a: &Rect, b: &Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Indices joined into sets, each set knowing whether it holds an object with transparency.
struct Sets {
    parent: Vec<usize>,
    seeded: Vec<bool>,
    /// How many open boxes the sweep's boxes met.
    #[cfg(test)]
    meets: usize,
}

impl Sets {
    fn find(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    /// Joins the sets of `a` and `b`: → the set they are now, named by its lowest index.
    fn join(&mut self, a: usize, b: usize) -> usize {
        let (a, b) = (self.find(a), self.find(b));
        let (lo, hi) = (a.min(b), a.max(b));
        self.parent[hi] = lo;
        self.seeded[lo] |= self.seeded[hi];
        lo
    }

    /// The sets, each in index order, by their first index.
    fn groups(&mut self) -> Vec<Vec<usize>> {
        let mut groups: Vec<Vec<usize>> = vec![];
        let mut slot: Vec<Option<usize>> = vec![None; self.parent.len()];
        for i in 0..self.parent.len() {
            let r = self.find(i);
            match slot[r] {
                Some(g) => groups[g].push(i),
                None => {
                    slot[r] = Some(groups.len());
                    groups.push(vec![i]);
                }
            }
        }
        groups
    }
}

/// Indices of `bounds` grouped by overlap (transitively), each group in index order. Boxes that
/// only touch overlap; a box with a coordinate that isn't finite overlaps none.
///
/// A sweep left to right keeps the boxes still open at the current left edge in a tree by their
/// tops that knows the lowest bottom below each of its branches, so each box meets only the open
/// boxes it overlaps, not every open one (many objects stacked in a column, sharing their
/// horizontal extent, would otherwise compare every pair). An open box inside a later box of
/// its group, ending no further right, is closed early, and a box inside an open box of its group,
/// ending no further right, isn't opened: whatever overlaps it overlaps that box. An open box that
/// a later box of its group overlaps and ends no further right than keeps only the part the later
/// box doesn't cover: its part above the later box's top when the later box starts lower and ends
/// no higher than it, and its part below the later box's bottom when the later box starts no lower
/// and ends higher than it. The open box's top then moves down in the tree, so boxes staggered right
/// and down, or right and up, each meet only the one before. Fails only when cancelled
/// ([`vectorcraft_doc::cancel`]).
pub(super) fn overlapping(bounds: &[Option<Rect>]) -> Result<Vec<Vec<usize>>, Cancelled> {
    Ok(sweep(bounds, None)?.groups())
}

/// [`overlapping`]'s sweep. With `see_through`, two boxes are joined only when one of them is
/// see-through, an open box is closed early, or a box isn't opened, only inside a see-through box,
/// and an open box is cut short only by a see-through box that is opened. The open
/// see-through boxes and the open boxes without transparency are then in trees of their own, and
/// a box without transparency meets only the see-through ones.
fn sweep(bounds: &[Option<Rect>], see_through: Option<&[bool]>) -> Result<Sets, Cancelled> {
    let mut sets = Sets {
        parent: (0..bounds.len()).collect(),
        seeded: (0..bounds.len()).map(|i| see_through.is_some_and(|s| s[i])).collect(),
        #[cfg(test)]
        meets: 0,
    };
    let boxes: Vec<(usize, Rect)> = bounds.iter().enumerate().filter_map(|(i, b)| b.filter(finite).map(|b| (i, b))).collect();
    let n = boxes.len();
    // The places an open box's top can be at in the tree: a box's top, or just below a box's
    // bottom, where a later box cuts it short (`-0.0` as `0.0`).
    let mut places: Vec<f64> = boxes.iter().flat_map(|(_, b)| [b.y0 + 0.0, b.y1.next_up() + 0.0]).collect();
    places.sort_by(f64::total_cmp);
    places.dedup_by(|a, b| a.total_cmp(b).is_eq());
    let place = |y: f64| {
        let y = y + 0.0;
        let p = places.partition_point(|t| t.total_cmp(&y).is_lt());
        places.get(p).is_some_and(|t| t.total_cmp(&y).is_eq()).then_some(p)
    };
    // Each box's part still open, from its top to its bottom, and the place of its top while it
    // is open.
    let mut top: Vec<f64> = boxes.iter().map(|(_, b)| b.y0).collect();
    let mut bottom: Vec<f64> = boxes.iter().map(|(_, b)| b.y1).collect();
    let mut open: Vec<Option<usize>> = vec![None; n];
    // The tree of the open boxes without transparency (every box without `see_through`) and the
    // see-through boxes'.
    let mut trees = [Open::new(places.len()), Open::new(if see_through.is_some() { places.len() } else { 0 })];
    let tree = |k: usize| usize::from(see_through.is_some_and(|s| s[boxes[k].0]));
    let mut by_left: Vec<usize> = (0..n).collect();
    by_left.sort_by(|&a, &b| boxes[a].1.x0.total_cmp(&boxes[b].1.x0));
    let mut by_right: Vec<usize> = (0..n).collect();
    by_right.sort_by(|&a, &b| boxes[a].1.x1.total_cmp(&boxes[b].1.x1));
    let mut closing = 0;
    let mut stack: Vec<(usize, usize, usize)> = vec![];
    let mut met = vec![];
    let mut work = 0usize;
    for &k in &by_left {
        let b = boxes[k].1;
        // Close the boxes that end left of this one.
        while let Some(&c) = by_right.get(closing)
            && boxes[c].1.x1 < b.x0
        {
            if let Some(p) = open[c].take() {
                trees[tree(c)].take(p, c, &bottom);
            }
            closing += 1;
        }
        // The open boxes it joins with their top at most this bottom and their bottom at least
        // this top: every one, or with `see_through` the see-through ones and, for a see-through
        // box, the others too.
        let shadows = see_through.is_none_or(|s| s[boxes[k].0]);
        let looks: &[usize] = match see_through {
            None => &[0],
            Some(_) if shadows => &[0, 1],
            Some(_) => &[1],
        };
        let below = places.partition_point(|t| *t <= b.y1);
        met.clear();
        for &t in looks {
            let tr = &trees[t];
            stack.clear();
            stack.push((1, 0, tr.size));
            while let Some((node, lo, hi)) = stack.pop() {
                work += 1;
                if work.is_multiple_of(4096) {
                    vectorcraft_doc::cancel::check()?;
                }
                if lo >= below || tr.low[node] < b.y0 {
                    continue;
                }
                if hi - lo == 1 {
                    // The boxes with their top here, lowest bottom first.
                    for &(_, o) in tr.at[lo].iter().rev() {
                        if bottom[o] < b.y0 {
                            break;
                        }
                        work += 1;
                        if work.is_multiple_of(4096) {
                            vectorcraft_doc::cancel::check()?;
                        }
                        met.push(o);
                    }
                    continue;
                }
                let mid = (lo + hi) / 2;
                stack.push((2 * node + 1, mid, hi));
                stack.push((2 * node, lo, mid));
            }
        }
        #[cfg(test)]
        {
            sets.meets += met.len();
        }
        // An open box it met that holds it, ending no further right, and that joins whatever it
        // overlaps: whatever later overlaps this box overlaps that one and joins it, so this box
        // isn't opened.
        let holder = met.iter().copied().find(|&o| {
            let ob = boxes[o].1;
            see_through.is_none_or(|s| s[boxes[o].0]) && b.x1 <= ob.x1 && ob.y0 <= b.y0 && b.y1 <= ob.y1
        });
        // Whatever overlaps the open part of a box inside this one overlaps this one, and joins it
        // when this one is see-through. Likewise, whatever later overlaps the part of an open box
        // this one covers, when that box ends no further right than this one, overlaps this one:
        // the open box then keeps only the part above this one's top, when this one reaches its
        // bottom, or only the part below this one's bottom, when this one reaches its top.
        for &o in &met {
            sets.join(boxes[k].0, boxes[o].0);
            let Some(p) = open[o] else { continue };
            if !shadows || Some(o) == holder || b.x1 < boxes[o].1.x1 {
                continue;
            }
            let (t, u) = (top[o], bottom[o]);
            let tr = &mut trees[tree(o)];
            if b.y0 <= t && u <= b.y1 {
                tr.take(p, o, &bottom);
                open[o] = None;
                continue;
            }
            if holder.is_some() || (b.y1 < u && t < b.y0) {
                continue;
            }
            let (t, u) = if u <= b.y1 { (t, b.y0.next_down()) } else { (b.y1.next_up(), u) };
            // Every top it can get has a place; one without stays as it is.
            let Some(q) = place(t) else { continue };
            tr.take(p, o, &bottom);
            (top[o], bottom[o]) = (t, u);
            open[o] = (t <= u).then_some(q);
            if t <= u {
                tr.put(q, o, &bottom);
            }
        }
        if holder.is_none()
            && let Some(p) = place(b.y0)
        {
            open[k] = Some(p);
            trees[tree(k)].put(p, k, &bottom);
        }
    }
    Ok(sets)
}

/// The open boxes of [`sweep`] by the place of their tops, in a tree that knows the lowest bottom
/// below each of its branches.
struct Open {
    size: usize,
    /// The lowest bottom of the open boxes below each node (−∞: none open).
    low: Vec<f64>,
    /// The open boxes at each place, by bottom ([`order`]) and then index.
    at: Vec<BTreeSet<(i64, usize)>>,
}

impl Open {
    fn new(places: usize) -> Self {
        let size = places.next_power_of_two().max(1);
        Self { size, low: vec![f64::NEG_INFINITY; 2 * size], at: vec![BTreeSet::new(); places] }
    }

    /// Opens box `k` at place `p`, with its bottom `bottom[k]`.
    fn put(&mut self, p: usize, k: usize, bottom: &[f64]) {
        self.at[p].insert((order(bottom[k]), k));
        self.fix(p, bottom);
    }

    /// Closes box `k` at place `p`, while its bottom is still `bottom[k]`.
    fn take(&mut self, p: usize, k: usize, bottom: &[f64]) {
        self.at[p].remove(&(order(bottom[k]), k));
        self.fix(p, bottom);
    }

    fn fix(&mut self, p: usize, bottom: &[f64]) {
        let mut i = p + self.size;
        self.low[i] = self.at[p].last().map_or(f64::NEG_INFINITY, |&(_, k)| bottom[k]);
        while i > 1 {
            i /= 2;
            self.low[i] = self.low[2 * i].max(self.low[2 * i + 1]);
        }
    }
}

/// `v` as an integer in the same order as [`f64::total_cmp`].
fn order(v: f64) -> i64 {
    let b = v.to_bits() as i64;
    b ^ (((b >> 63) as u64) >> 1) as i64
}

/// Boxes in blocks of nearby ones, each block with the box around it, to find the boxes a box
/// touches.
struct Blocks {
    order: Vec<usize>,
    boxes: Vec<Option<Rect>>,
    around: Vec<Rect>,
}

impl Blocks {
    const SIZE: usize = 32;

    /// The finite boxes of `boxes`, in vertical strips by their centers and in blocks down each
    /// strip.
    fn new(boxes: &[Option<Rect>]) -> Self {
        let boxes: Vec<Option<Rect>> = boxes.iter().map(|b| b.filter(finite)).collect();
        let mut order: Vec<usize> = (0..boxes.len()).filter(|&i| boxes[i].is_some()).collect();
        let center = |i: usize| boxes[i].map_or_else(Default::default, |b| b.center());
        order.sort_by(|&a, &b| center(a).x.total_cmp(&center(b).x));
        let strip = ((order.len() as f64 / Self::SIZE as f64).sqrt().ceil() as usize).max(1) * Self::SIZE;
        for s in order.chunks_mut(strip) {
            s.sort_by(|&a, &b| center(a).y.total_cmp(&center(b).y));
        }
        let around = order.chunks(Self::SIZE).filter_map(|c| c.iter().filter_map(|&i| boxes[i]).reduce(|a, b| a.union(b))).collect();
        Self { order, boxes, around }
    }

    /// Puts the indices of the boxes that touch `q` in `out`. `work` counts the boxes looked at;
    /// fails only when cancelled.
    fn touching(&self, q: &Rect, out: &mut Vec<usize>, work: &mut usize) -> Result<(), Cancelled> {
        out.clear();
        for (b, around) in self.around.iter().enumerate() {
            *work += 1;
            if work.is_multiple_of(4096) {
                vectorcraft_doc::cancel::check()?;
            }
            if !touch(around, q) {
                continue;
            }
            for &i in &self.order[b * Self::SIZE..((b + 1) * Self::SIZE).min(self.order.len())] {
                *work += 1;
                if self.boxes[i].is_some_and(|r| touch(&r, q)) {
                    out.push(i);
                }
            }
        }
        Ok(())
    }
}

/// Objects (in paint order) grouped for flattening, each group in paint order and the groups by
/// their first object, as if a group took the place of its topmost object. `reach` is where each
/// object can paint ([`reach`]), `painted` where it paints ([`painted`]), and `see_through` whether
/// it has transparency. An object whose box is missing or not finite is a group of its own.
///
/// An object joins every see-through object its reach touches. An object without transparency
/// that touches only others without transparency stays a group of its own, unless a group would
/// change its stacking order with it: it joins (and groups join each other) where its reach
/// touches a member's and moving the members to their group's top would put the two the other way
/// round. With a `fringe` (how far a group's image can reach past
/// its art and cover what is under it), an object or group under a group's top whose painted box
/// that far around a member's touches joins it too. Fails only when cancelled
/// ([`vectorcraft_doc::cancel`]).
pub(super) fn flatten_groups(
    reach: &[Option<Rect>],
    painted: &[Option<Rect>],
    see_through: &[bool],
    fringe: f64,
) -> Result<Vec<Vec<usize>>, Cancelled> {
    let n = reach.len();
    let mut sets = sweep(reach, Some(see_through))?;
    let mut members: Vec<Vec<usize>> = vec![vec![]; n];
    for i in 0..n {
        let r = sets.find(i);
        members[r].push(i);
    }
    // The topmost object of each set (by its name).
    let mut top: Vec<usize> = (0..n).map(|r| members[r].last().copied().unwrap_or(r)).collect();
    let index = Blocks::new(reach);
    // Each member of a set with transparency is looked at.
    let mut work: Vec<usize> = vec![];
    for i in 0..n {
        let r = sets.find(i);
        if sets.seeded[r] {
            work.push(i);
        }
    }
    let (mut near, mut looked) = (vec![], 0usize);
    while let Some(i) = work.pop() {
        let Some(q) = reach[i].filter(finite) else { continue };
        // Painted boxes within the fringe have reaches within it too.
        index.touching(&q.inflate(fringe, fringe), &mut near, &mut looked)?;
        for &k in &near {
            let (ri, rk) = (sets.find(i), sets.find(k));
            if ri == rk {
                continue;
            }
            let (ti, tk) = (top[ri], top[rk]);
            let crossed = reach[k].is_some_and(|b| touch(&q, &b)) && (i < k) != (ti < tk);
            let covered = fringe > 0.0 && tk < ti && painted[i].zip(painted[k]).is_some_and(|(a, b)| touch(&a.inflate(fringe, fringe), &b));
            if !crossed && !covered {
                continue;
            }
            // The members of a set whose top moves are looked at again, from there.
            let t = ti.max(tk);
            if ti != t {
                work.extend_from_slice(&members[ri]);
            }
            if tk != t {
                work.extend_from_slice(&members[rk]);
            }
            let r = sets.join(ri, rk);
            let moved = std::mem::take(&mut members[if r == ri { rk } else { ri }]);
            members[r].extend(moved);
            top[r] = t;
        }
    }
    Ok(sets.groups())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blurred_clip_group_shows_nothing_of_a_member_its_clip_hides() {
        let mut d = Document::new(200.0, 200.0);
        let mut clip = black_square(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0));
        clip.set_clipping_path(true);
        let shown = black_square(&mut d, Rect::new(5.0, 5.0, 15.0, 15.0));
        let hidden = Rect::new(100.0, 100.0, 120.0, 120.0);
        let member = black_square(&mut d, hidden);
        let child = member.id;
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(shown), Arc::new(member)]);
        group.set_clips(true);
        let measured = |group: &Node, bounds| outline_bounds_in(&d, group, child, vec![bounds], true);
        assert_eq!(measured(&group, hidden), []);
        group.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 4}), visible: true });
        assert_eq!(measured(&group, hidden), [], "the blur acts on the clipped art");
        let part = measured(&group, Rect::new(10.0, 10.0, 120.0, 120.0));
        assert_eq!(part.len(), 1);
        assert!(part[0].contains_rect(Rect::new(0.0, 0.0, 20.0, 20.0)), "art in the clip can reach all of the blurred group: {part:?}");
    }

    fn costly_wrap_outline(d: &mut Document) -> Node {
        let square = Arc::new(black_square(d, Rect::new(0.0, 0.0, 4.0, 4.0)));
        Node::group(d.alloc_id(), vec![square; vectorcraft_doc::text::MAX_TAKEN_WRAP / 5 + 1])
    }

    #[test]
    fn perspective_type_with_inline_art_keeps_its_wrap_or_reports_the_limit_drop() {
        use vectorcraft_doc::{CharStyle, InlineArt, PerspectiveAttachment, Symbol, TextObject, TextRun};

        for costly in [false, true] {
            let mut d = Document::new(40.0, 40.0);
            let art = if costly { costly_wrap_outline(&mut d) } else { black_square(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0)) };
            d.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(art), dynamic: false });
            let mut text = TextObject::point(craft_geom::Point::new(2.0, 15.0), "", CharStyle::default());
            text.runs.push(TextRun::inline(InlineArt::new("Dot"), CharStyle::default()));
            let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            text.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
            text.extras_mut().perspective =
                Some(Box::new(PerspectiveAttachment { projection: Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]), ..Default::default() }));
            let id = text.id;
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, text).unwrap();
            let out = outline_text_in_place(&mut d, id, &mut LiveClipWork::default(), &|_| false, &|_| {}).unwrap().unwrap();
            let art = d.node(out.id).unwrap();
            assert_eq!(art.extras().wrap, (!costly).then(vectorcraft_doc::TextWrap::default));
            assert_eq!(vectorcraft_doc::text::wrap_outline_units(art) > vectorcraft_doc::text::MAX_TAKEN_WRAP, costly);
            assert_eq!(out.wrap_dropped, costly);
        }
    }

    #[test]
    fn outlining_clipping_type_reports_only_the_regions_wrap_loss() {
        for costly_region in [false, true] {
            let mut d = Document::new(40.0, 40.0);
            let mut text = black_square(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0));
            text.extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
            let mut region = if costly_region { costly_wrap_outline(&mut d) } else { text.clone() };
            region.id = text.id;
            assert_eq!(region.take_text_wrap(&text), costly_region);
            let mut paint = costly_wrap_outline(&mut d);
            paint.id = text.id;
            let mut separated = Node::group(d.alloc_id(), vec![Arc::new(region), Arc::new(paint)]);
            separated.set_clips(true);
            let mut out = OutlinedInPlace { wrap_dropped: false, id: text.id, painted: vec![], moved: None };
            outline_parts(&mut d, &mut separated, &text, &|_, _| None, &|_| {}, &mut out);
            assert_eq!(out.wrap_dropped, costly_region);
            assert_eq!(out.painted.len(), 1);
            assert!(out.painted.iter().all(|n| n.extras().wrap.is_none()));
            assert!(
                out.painted.iter().all(|n| vectorcraft_doc::text::wrap_outline_units(n) > vectorcraft_doc::text::MAX_TAKEN_WRAP),
                "paint alone exceeds the wrap limit"
            );
            assert_eq!(separated.children().unwrap()[0].extras().wrap.is_some(), !costly_region);
        }
    }

    #[test]
    fn outlining_type_in_a_live_clip_reports_the_live_sources_wrap_loss() {
        use vectorcraft_doc::{CharStyle, TextObject};

        for wrapped_live in [false, true] {
            let mut d = Document::new(40.0, 40.0);
            let text = TextObject::point(craft_geom::Point::new(2.0, 15.0), "A", CharStyle::default());
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            let id = text.id;
            let mut live = Node::group(d.alloc_id(), vec![Arc::new(text)]);
            live.extras_mut().wrap = wrapped_live.then(vectorcraft_doc::TextWrap::default);
            let mut region = costly_wrap_outline(&mut d);
            assert_eq!(region.take_text_wrap(&live), wrapped_live);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, live.clone()).unwrap();
            let out = outline_text_as(&mut d, id, Clips::Part { holder: layer, live: Some(live.id) }, Some((region, live)), &Cell::new(0), &|_| {})
                .unwrap();
            assert_eq!(out.wrap_dropped, wrapped_live);
            assert!(d.node(id).is_none());
            assert!(d.node(out.id).unwrap().extras().wrap.is_none());
        }
    }

    /// A Shaper Group keeps its original shapes, which it holds at 0% opacity and its effects count on.
    #[test]
    fn art_that_does_not_show_stays_in_a_shaper_group() {
        for shaper in [false, true] {
            let mut sources = Node::group(NodeId(2), vec![]);
            sources.opacity = 0.0;
            let shown = Node::path(NodeId(3), PathData::default(), Appearance::default());
            let mut n = Node::group(NodeId(1), vec![Arc::new(sources), Arc::new(shown)]);
            n.extras_mut().shaper = shaper.then(Default::default);
            drop_hidden_art(&mut n, ClearShape::default());
            assert_eq!(n.children().unwrap().len(), if shaper { 2 } else { 1 }, "shaper: {shaper}");
        }
    }

    /// A clipping path clips by what the effects of its fills give, whatever they paint, so it keeps the
    /// effects that unpainted fills of the art it clips lose.
    #[test]
    fn a_clipping_path_keeps_the_effects_of_its_unpainted_fills() {
        use vectorcraft_doc::appearance::{AppearanceItem, FillLayer};

        let effect = Effect { id: "distort.roughen".into(), params: serde_json::json!({}), visible: true };
        let fill = FillLayer { effects: vec![effect], ..FillLayer::new(vectorcraft_color::Paint::None) };
        let path = |id| {
            let look = Appearance { items: vec![AppearanceItem::Fill(fill.clone())], ..Default::default() };
            Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
        };
        let mut n = Node::group(NodeId(1), vec![]);
        n.kind = NodeKind::Group { children: vec![path(2), path(3)], clip: true };
        drop_hidden_art(&mut n, ClearShape::default());
        let left: Vec<usize> = n.children().unwrap().iter().map(|c| c.appearance.items[0].effects().len()).collect();
        assert_eq!(left, [1, 0], "the clipping path, then the art it clips");
    }

    /// A fill around a clip group at 0% opacity paints the region of the clipping path, so the clipped
    /// art shows nothing there. An effect around the clip group uses that art too.
    #[test]
    fn clipped_art_of_a_clear_clip_group_goes_unless_an_effect_uses_it() {
        let path = |id| Arc::new(Node::path(NodeId(id), PathData::default(), Appearance::default()));
        for (opacity, painted, effects, kept) in [(0.0, true, false, 1), (1.0, true, false, 2), (0.0, false, true, 2)] {
            let mut n = Node::group(NodeId(1), vec![path(2), path(3)]);
            let NodeKind::Group { clip, .. } = &mut n.kind else { panic!("a group") };
            *clip = true;
            n.opacity = opacity;
            drop_hidden_art(&mut n, ClearShape { knockout: false, painted, effects });
            assert_eq!(n.children().unwrap().len(), kept, "{opacity} {painted} {effects}");
        }
    }

    /// The copy of a piece draws each key of a blend in it with the random move of the key's own id, and
    /// each step with that of id 0. A blend without Random stays live.
    #[test]
    fn a_copied_piece_keeps_the_random_moves_of_a_blend() {
        use vectorcraft_doc::{BlendSpacing, BlendSpec};

        let moves = |art: &[Node]| -> Vec<f64> {
            let settled = art.iter().cloned().map(|mut n| {
                vectorcraft_doc::random_transform::settle_own(&mut n);
                n.appearance.effects[0].params["moveH"].as_f64().unwrap()
            });
            settled.collect()
        };
        for random in [true, false] {
            let key = |id, x: f64| {
                let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
                let mut n = Node::path(NodeId(id), path, Appearance::default_art());
                let params = serde_json::json!({"moveH": 30, "random": random});
                n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
                Arc::new(n)
            };
            let spec = BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() };
            let blend = Node::new(NodeId(903), NodeKind::Blend { children: vec![key(904, 0.0), key(905, 90.0)], spec: Box::new(spec) });
            let drawn = moves(&vectorcraft_doc::live::expand_live(&blend));
            assert_eq!(drawn.len(), 4);
            let mut piece = Node::group(NodeId(901), vec![Arc::new(blend)]);
            let mut out = SeparatedPieces { copies: vec![], art: vec![], moved: None };
            settle_piece(&mut Document::new(100.0, 100.0), &mut piece, false, (true, false), &HashSet::new(), &mut out).unwrap();
            assert_eq!(out.art, [piece.id]);
            let copy = &piece.children().unwrap()[0];
            assert!(copy.children().unwrap().iter().all(|c| ![0, 904, 905].contains(&c.id.0)), "ids of their own");
            assert_eq!(matches!(copy.kind, NodeKind::Blend { .. }), !random);
            let shown: Vec<Node> = match &copy.kind {
                NodeKind::Blend { .. } => vectorcraft_doc::live::expand_live(copy),
                _ => copy.children().unwrap().iter().map(|c| Node::clone(c)).collect(),
            };
            assert_eq!(moves(&shown), drawn, "random: {random}");
        }
    }

    /// The members of a group and of an Intertwine group take the values of their ids, as do the keys of
    /// a blend, which becomes a group. The copies of a repeat draw with id 0, so its sources keep Random on.
    #[test]
    fn random_values_are_set_on_all_objects_but_the_sources_of_a_repeat() {
        let square = |id| {
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            let params = serde_json::json!({"moveH": 30, "random": true});
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            Arc::new(n)
        };
        let children = vec![square(4), square(5)];
        for (kind, stays) in [
            (NodeKind::Group { children: children.clone(), clip: false }, false),
            (NodeKind::Blend { children: children.clone(), spec: Default::default() }, false),
            (NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(children.clone(), 5.0, 5.0)), true),
            (NodeKind::Intertwine { children }, false),
        ] {
            let mut n = Node::group(NodeId(1), vec![Arc::new(Node::new(NodeId(3), kind))]);
            settle_random(&mut Document::new(40.0, 40.0), &mut n).unwrap();
            let holder = &n.children().unwrap()[0];
            let members = holder.children().unwrap();
            assert!(members.len() >= 2);
            assert!(members.iter().all(|c| c.appearance.effects[0].params["random"] == stays), "{:?}", holder.kind);
        }
    }

    /// A disabled opacity mask is not baked, so a blend with random keys in it becomes a group, whose keys
    /// keep the values of their ids.
    #[test]
    fn a_random_blend_in_a_disabled_mask_becomes_a_group() {
        let square = |id, params| {
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            n
        };
        for random in [true, false] {
            let key = |id| Arc::new(square(id, serde_json::json!({"moveH": 30, "random": random})));
            let blend = Node::new(NodeId(3), NodeKind::Blend { children: vec![key(4), key(5)], spec: Default::default() });
            let mut mask = vectorcraft_doc::OpacityMask::new(blend, false);
            mask.disabled = true;
            let mut n = square(2, serde_json::json!({"moveH": 10}));
            n.extras_mut().mask = Some(Box::new(mask));
            let mut n = Node::group(NodeId(1), vec![Arc::new(n)]);
            settle_random(&mut Document::new(40.0, 40.0), &mut n).unwrap();
            let extras = n.children().unwrap()[0].extras();
            let art = &extras.mask.as_ref().unwrap().art;
            assert_eq!(matches!(art.kind, NodeKind::Blend { .. }), !random);
            let first = &art.children().unwrap()[0].appearance.effects[0].params;
            let moved = if random { 30.0 * vectorcraft_doc::random_transform::share(4, 2) } else { 30.0 };
            assert!((first["moveH"].as_f64().unwrap() - moved).abs() < 1e-9, "random: {random}, {first}");
            assert_eq!(first["random"], false, "random: {random}");
        }
    }

    /// A group whose effects measure its members keeps its bounds when a hidden member loses its effects.
    /// A hidden live object is not evaluated: a path of its size takes its place.
    #[test]
    fn hidden_members_keep_the_size_of_a_group_with_crop_marks() {
        let square = |id, x: f64| {
            let path = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
            Arc::new(Node::path(NodeId(id), path, Appearance::default_art()))
        };
        let effect = |id: &str| Effect { id: id.into(), params: serde_json::json!({}), visible: true };
        for live in [false, true] {
            let mut hidden = if live {
                Node::new(NodeId(3), NodeKind::Blend { children: vec![square(4, 80.0), square(5, 200.0)], spec: Default::default() })
            } else {
                (*square(3, 200.0)).clone()
            };
            hidden.visible = false;
            hidden.appearance.effects.push(effect("distort.roughen"));
            let mut n = Node::group(NodeId(1), vec![square(2, 0.0), Arc::new(hidden)]);
            n.appearance.effects.push(effect("cropMarks"));
            let bounds = n.visual_bounds();
            drop_hidden_art(&mut n, ClearShape::default());
            assert_eq!(n.visual_bounds(), bounds, "live: {live}");
            let hidden = &n.children().unwrap()[1];
            assert!(!hidden.visible && hidden.appearance.effects.is_empty() && !vectorcraft_doc::live::subtree_has_live(hidden), "live: {live}");
        }
    }

    /// A fill at 0% opacity keeps all of its effects when one of them paints without art, so a Transform
    /// after it still moves what it paints. A deleted SVG filter paints nothing.
    #[test]
    fn a_clear_fill_keeps_its_effects_when_one_paints_without_art() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let flood = r##"<filter id="Flood"><feFlood flood-color="#ff0000"/></filter>"##;
        for (paints, kept) in [
            (effect(effects::RASTERIZE, serde_json::json!({"background": "white"})), 2),
            (effect(effects::RASTERIZE, serde_json::json!({})), 0),
            (effect(effects::SVG_FILTER, serde_json::json!({"xml": flood})), 2),
            (effect(effects::SVG_FILTER, serde_json::json!({"xml": ""})), 0),
        ] {
            let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            let name = format!("{} {}", paints.id, paints.params);
            let fill = n.appearance.fill_mut().unwrap();
            fill.opacity = 0.0;
            fill.effects = vec![paints, effect("distort.transform", serde_json::json!({"moveH": 20}))];
            drop_hidden_art(&mut n, ClearShape::default());
            assert_eq!(n.appearance.fill().unwrap().effects.len(), kept, "{name}");
        }
    }

    /// The art of an opacity mask keeps its effects when its root object is hidden, which the mask still
    /// draws, and loses them at 0% opacity.
    #[test]
    fn mask_art_loses_its_effects_only_when_the_mask_does_not_draw_it() {
        for (visible, opacity, kept) in [(true, 1.0, 1), (false, 1.0, 1), (true, 0.0, 0), (false, 0.0, 0)] {
            let mut art = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            (art.visible, art.opacity) = (visible, opacity);
            art.appearance.effects = vec![Effect { id: "distort.roughen".into(), params: serde_json::json!({}), visible: true }];
            let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            drop_hidden_art(&mut n, ClearShape::default());
            let art = &n.extras().mask.as_ref().unwrap().art;
            assert_eq!((art.visible, art.opacity, art.appearance.effects.len()), (visible, opacity, kept));
        }
    }

    /// The frame that clipping type paints is an object with an id of its own once the type is
    /// outlined. Its random Transform effect keeps the move that the id of the type gives it, and the
    /// art of its opacity mask keeps its own, also while the mask is disabled.
    #[test]
    fn the_frame_of_outlined_clipping_type_keeps_its_random_move() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::random_transform::share;
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};

        for disabled in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let style = CharStyle { fill: Paint::None, ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::ZERO, "", style);
            text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0)) };
            let mut look = Appearance::default_art();
            look.effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30, "random": true}), visible: true }];
            text.type_path_paint = Some(Box::new(look.clone()));
            let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            text.set_clipping_path(true);
            let id = text.id;
            let mut mask = black_square(&mut d, Rect::new(0.0, 0.0, 50.0, 50.0));
            mask.appearance.effects = look.effects;
            let mask_id = mask.id;
            let mut mask = vectorcraft_doc::OpacityMask::new(mask, true);
            mask.disabled = disabled;
            text.extras_mut().mask = Some(Box::new(mask));
            let art = black_square(&mut d, Rect::new(0.0, 0.0, 50.0, 50.0));
            let mut holder = Node::group(d.alloc_id(), vec![Arc::new(text), Arc::new(art)]);
            holder.set_clips(true);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, holder).unwrap();

            let out = outline_text_in_place(&mut d, id, &mut LiveClipWork::default(), &|_| false, &|_| {}).unwrap().unwrap();
            let [frame] = out.painted.as_slice() else { panic!("the frame is all that the type paints: {:?}", out.painted) };
            assert_ne!(frame.id, id);
            let frame = d.node(frame.id).unwrap();
            for (drawn, seed) in [(frame, id), (&*frame.extras().mask.as_ref().unwrap().art, mask_id)] {
                let [effect] = drawn.appearance.effects.as_slice() else { panic!("the frame and its mask keep their effect") };
                let moved = effect.params["moveH"].as_f64().unwrap();
                assert!((moved - 30.0 * share(seed.0, 2)).abs() < 1e-9, "disabled mask: {disabled}, {}", effect.params);
                assert_eq!(effect.params["random"], serde_json::json!(false), "disabled mask: {disabled}");
            }
        }
    }

    #[test]
    fn clipping_type_cannot_move_apart_when_a_frame_shadow_reaches_another_frame() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};

        let mut d = Document::new(100.0, 100.0);
        let mut frame = |x| {
            let style = CharStyle { fill: Paint::None, ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::ZERO, "A", style);
            text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 20.0)) };
            text.type_path_paint = Some(Box::new(Appearance::default_art()));
            Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))
        };
        let first = frame(0.0);
        let second = Arc::new(frame(30.0));
        let group = Node::group(d.alloc_id(), vec![Arc::new(first.clone()), second]);
        let outlined = |id: NodeId| id == first.id;
        assert!(stays_apart(&d, &group, &outlined));

        let mut shadowed = group.clone();
        Arc::make_mut(&mut shadowed.children_mut().unwrap()[0]).appearance.effects.push(Effect {
            id: "stylize.dropShadow".into(),
            params: serde_json::json!({"x": 30, "y": 0, "blur": 0}),
            visible: true,
        });
        assert!(!stays_apart(&d, &shadowed, &outlined));
    }

    #[test]
    fn clipping_type_cannot_move_apart_when_copied_path_paint_reaches_a_remaining_frame() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{TextKind, TextObject};

        let frame = |id: u64, x: f64| {
            let mut text = TextObject::point(craft_geom::Point::ZERO, "", Default::default());
            text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 20.0)) };
            text.type_path_paint = Some(Box::new(Appearance::default_art()));
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(text))))
        };
        let d = Document::new(100.0, 100.0);
        let outlined = |id: NodeId| id == NodeId(1);
        let path = Node::path(NodeId(3), craft_geom::shapes::rectangle(Rect::new(42.0, 5.0, 48.0, 15.0)), Appearance::default());
        let mut group = Node::group(NodeId(4), vec![frame(1, 0.0), Arc::new(path), frame(2, 30.0)]);
        assert!(stays_apart(&d, &group, &outlined));
        Arc::make_mut(&mut group.children_mut().unwrap()[1]).appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0).into();
        assert!(!stays_apart(&d, &group, &outlined));
    }

    #[test]
    fn clipping_type_cannot_move_apart_across_group_appearance() {
        use vectorcraft_doc::{TextKind, TextObject};

        let frame = |id, x| {
            let mut text = TextObject::point(craft_geom::Point::ZERO, "", Default::default());
            text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 20.0)) };
            text.type_path_paint = Some(Box::new(Appearance::default_art()));
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(text))))
        };
        let d = Document::new(100.0, 100.0);
        let outlined = |id: NodeId| id == NodeId(1);
        let inner = Node::group(NodeId(3), vec![frame(1, 0.0)]);
        let group = Node::group(NodeId(4), vec![Arc::new(inner), frame(2, 30.0)]);
        assert!(stays_apart(&d, &group, &outlined));

        for nested in [false, true] {
            let mut group = group.clone();
            let target = if nested { Arc::make_mut(&mut group.children_mut().unwrap()[0]) } else { &mut group };
            target.appearance.effects.push(Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveH": 30, "copies": 1}),
                visible: true,
            });
            assert!(!stays_apart(&d, &group, &outlined));
        }
        let mut painted = group.clone();
        painted.appearance = Appearance::default_art().into();
        assert!(!stays_apart(&d, &painted, &outlined));
        let mut translucent = group;
        translucent.opacity = 0.5;
        assert!(!stays_apart(&d, &translucent, &outlined));
    }

    #[test]
    fn the_source_of_glass_reaches_as_far_as_it_shifts() {
        let page = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut n = Node::group(vectorcraft_doc::NodeId(1), vec![]);
        n.appearance.effects = vec![Effect { id: "distort.glass".into(), params: serde_json::json!({"distortion": 20}), visible: true }];
        let source = effects_source(&n, page, (page, page), effects::PixelGrid { px: 0.0, line: 1.0 });
        // Its pixels are too small to add a hundredth of a point.
        assert!((60.0..60.01).contains(&-source.x0) && (70.0..70.01).contains(&source.y1), "{source:?}");
        // A thin line in pixels 3 pt across reads the whole pixel beside it, which art may cover in
        // part, and the coverage up to 2.5 pixels each way from there.
        n.appearance.effects =
            vec![Effect { id: "stylize.glowingEdges".into(), params: serde_json::json!({"edgeWidth": 1, "smoothness": 1}), visible: true }];
        let source = effects_source(&n, page, (page, page), effects::PixelGrid { px: 3.0, line: 1.0 });
        let far = 7.0 + 7.5 * std::f64::consts::SQRT_2;
        assert!((source.x0 + far).abs() < 1e-9 && (source.y1 - 10.0 - far).abs() < 1e-9, "{source:?}");
    }

    #[test]
    fn the_source_of_a_narrow_shadow_reaches_the_adjacent_pixel() {
        let page = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut n = Node::group(vectorcraft_doc::NodeId(1), vec![]);
        let grid = effects::PixelGrid { px: 3.0, line: 1.0 };
        let shifted = page - craft_geom::Vec2::new(8.0, -12.0);
        for (blur, reach) in [(0.5, grid.px), (4.0, 6.0)] {
            n.appearance.effects =
                vec![Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 8, "y": -12, "blur": blur}), visible: true }];
            let source = effects_source(&n, page, (page, page), grid);
            assert_eq!(source, page.union(shifted.inflate(reach, reach)));
        }
    }

    /// Feather, Unsharp Mask and Mosaic Tiles paint nothing past the art, but read what lies around
    /// it: the adjacent pixel at least.
    #[test]
    fn the_source_of_an_effect_that_only_reads_around_the_art_holds_what_it_reads() {
        let page = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut n = Node::group(vectorcraft_doc::NodeId(1), vec![]);
        for (id, radius, px, reach) in [
            ("stylize.feather", 0.5, 1.0, 1.0),
            ("stylize.feather", 4.0, 1.0, 6.0),
            ("sharpen.unsharpMask", 0.5, 1.0, 1.5),
            ("sharpen.unsharpMask", 0.5, 4.0, 4.0),
            // Mosaic Tiles has no radius: its light reaches 3 pt.
            ("texture.mosaicTiles", 0.0, 1.0, 3.0),
            ("texture.mosaicTiles", 0.0, 4.0, 4.0),
        ] {
            let grid = effects::PixelGrid { px, line: 1.0 };
            n.appearance.effects = vec![Effect { id: id.into(), params: serde_json::json!({"radius": radius}), visible: true }];
            let source = effects_source(&n, page, (page, page), grid);
            assert_eq!(source, page.inflate(reach, reach), "{id} with radius {radius} on {px} pt pixels");
            // Feather takes no colors from there.
            let carries = effects_carry(&effects::raster_effects(&n.appearance.effects), page, grid);
            assert_eq!(carries, [if id == "stylize.feather" { 0.0 } else { reach }], "{id} with radius {radius} on {px} pt pixels");
        }
        // Inner Glow blurs the outline around the art, unless it is at zero opacity. Outer Glow also grows it by
        // a quarter of a grid pixel, which reads the whole pixels that this reaches into.
        for (id, opacity, blur, px, reach) in [
            ("stylize.innerGlow", 75, 4.0, 1.0, 6.0),
            ("stylize.innerGlow", 75, 0.5, 3.0, 3.0),
            ("stylize.innerGlow", 0, 4.0, 1.0, 0.0),
            ("stylize.outerGlow", 75, 4.0, 1.0, 7.0),
            ("stylize.outerGlow", 75, 4.0, 0.125, 6.25),
            ("stylize.outerGlow", 75, 0.5, 3.0, 6.0),
        ] {
            let params = serde_json::json!({"blur": blur, "opacity": opacity});
            n.appearance.effects = vec![Effect { id: id.into(), params, visible: true }];
            let source = effects_source(&n, page, (page, page), effects::PixelGrid { px, line: 1.0 });
            assert_eq!(source, page.inflate(reach, reach), "{id} at {opacity}% with blur {blur} on {px} pt pixels");
        }
    }

    /// Filters that turn a share of the object's tones black, or cut it in flat pieces, read the art
    /// that lies far past the page, with what a blur before them paints around it.
    #[test]
    fn the_source_of_an_effect_that_reads_the_whole_object_is_the_whole_object() {
        let page = Rect::new(0.0, 0.0, 10.0, 10.0);
        let object = Rect::new(-50.0, -20.0, 900.0, 300.0);
        let grid = effects::PixelGrid { px: 1.0, line: 1.0 };
        let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let source_in = |object: Rect, list: Vec<Effect>, grid: effects::PixelGrid| {
            let mut n = Node::group(vectorcraft_doc::NodeId(1), vec![]);
            n.appearance.effects = list;
            effects_source(&n, page, (object, object), grid)
        };
        let source = |list: Vec<Effect>| source_in(object, list, grid);
        for id in ["brushStrokes.darkStrokes", "brushStrokes.sumiE", "artistic.cutout", "artistic.fresco", "artistic.smudgeStick", "sketch.chrome"] {
            let filter = effect(id, serde_json::json!({}));
            assert_eq!(source(vec![filter.clone()]), object, "{id}");
            let blur = effect("blur.gaussian", serde_json::json!({"radius": 10}));
            // An object beside the page paints nothing on it, unless a blur after the filter spreads it there.
            let beside = Rect::new(20.0, 0.0, 90.0, 10.0);
            assert_eq!(source_in(beside, vec![filter.clone()], grid), page, "{id} beside the page");
            assert_eq!(source_in(beside, vec![filter.clone(), blur.clone()], grid).x1, beside.x1, "{id} beside the page before a blur");
            assert_eq!(source(vec![filter, blur.clone()]), object.union(page.inflate(15.0, 15.0)), "{id} before a blur");
            let filter = effect(id, serde_json::json!({}));
            assert_eq!(source(vec![blur, filter]), object.inflate(30.0, 30.0), "{id} after a blur");
        }
        // Without an intensity, Smudge Stick takes its tones from nearby.
        let near = source(vec![effect("artistic.smudgeStick", serde_json::json!({"intensity": 0}))]);
        assert!(near.x1 > page.x1 && near.x1 < 100.0, "{near:?}");

        // Each glow extends the painted bounds by 3 pt for blur and 2 pt for silhouette growth (one quarter of 8 pt).
        // After five glows, Cutout's left edge is at 34 - 5 * 5 = 9 pt, inside the page. Blur alone and the 8 pt
        // allowance for partial pixel coverage would give 34 - 5 * 3 - 8 = 11 pt, outside the page.
        // Local reads include one 8 pt pixel for blur and one for growth per glow, so the right edge is only 10 + 5 * 16 = 90 pt.
        let beside = Rect::new(34.0, 0.0, 200.0, 10.0);
        let coarse = effects::PixelGrid { px: 8.0, line: 8.0 };
        let mut list = vec![effect("stylize.outerGlow", serde_json::json!({"blur": 2, "opacity": 75})); 5];
        list.push(effect("artistic.cutout", serde_json::json!({})));
        let glowed = source_in(beside, list, coarse);
        assert_eq!(glowed.union(beside), glowed);
    }

    /// The renderer filters what a member's blurs and a fill's paint past the object too, so the
    /// object's own effects run on the larger pixels of that raster.
    #[test]
    fn effects_run_on_what_the_effects_inside_the_object_paint() {
        let blur = |radius: f64| Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": radius}), visible: true };
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 2800.0, 2800.0));
        let black = Appearance::basic(vectorcraft_color::Paint::solid(Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let member = Node::path(NodeId(1), square, black.clone());
        let mut blurred = member.clone();
        blurred.appearance.effects = vec![blur(900.0), blur(200.0)];
        let on_member = Node::group(NodeId(2), vec![Arc::new(blurred)]);
        let mut on_fill = Node::group(NodeId(2), vec![Arc::new(member)]);
        on_fill.appearance = black.into();
        if let vectorcraft_doc::AppearanceItem::Fill(fill) = &mut on_fill.appearance.items[0] {
            fill.effects = vec![blur(900.0), blur(200.0)];
        }
        let glass = effects::raster_effects(&[Effect { id: "distort.glass".into(), params: serde_json::json!({}), visible: true }]);
        let (doc, grid) = (Document::new(0.0, 0.0), effects::PixelGrid { px: 1.0, line: 1.0 });
        for (at, n) in [("a member", on_member), ("a fill", on_fill)] {
            let bounds = n.visual_bounds().unwrap();
            assert!((bounds.width() - 2800.0).abs() < 1.0, "{at}: {bounds:?}");
            assert_eq!(effects_pixels(&glass, bounds, grid).px, 1.0, "{at}: the object alone fits");
            let whole = effects_bounds(&doc.symbol_boxes(), &n, bounds);
            assert!(whole.width() >= 2800.0 + 2.0 * 1650.0 - 1.0, "blurs on {at}: {whole:?}");
            assert!(effects_pixels(&glass, whole, grid).px > 2.0, "blurs on {at}");
        }
    }

    /// A zoomed Radial Blur of 100 paints half the diagonal of what it runs on past it, so each one
    /// makes a square 1 + √2 times as wide, and the next one paints that much farther. Each distance
    /// also holds the √2 pixels that the blur interpolates across and one pixel for the art's edge.
    #[test]
    fn effects_are_measured_around_what_the_ones_before_them_paint() {
        let zoom = Effect { id: "blur.radial".into(), params: serde_json::json!({"amount": 100, "method": "zoom"}), visible: true };
        let fx = effects::raster_effects(&[zoom.clone(), zoom]);
        let (side, grid) = (4000.0, effects::PixelGrid { px: 1.0, line: 1.0 });
        let square = |side: f64| Rect::new(0.0, 0.0, side, side);
        let wider = 1.0 + std::f64::consts::SQRT_2;
        let carries = effects_carry(&fx, square(side), grid);
        let first = side * std::f64::consts::FRAC_1_SQRT_2;
        let px = vectorcraft_render::effect_pixel(square(side * wider * wider), grid.px);
        assert!(px > grid.px, "the art is drawn in larger pixels");
        let beside = (std::f64::consts::SQRT_2 + 1.0) * px;
        assert!((carries[0] - first - beside).abs() < 1e-6 && (carries[1] - first * wider - beside).abs() < 1e-6, "{carries:?}");
        assert!((effects_pixels(&fx, square(side), grid).px - px).abs() < 1e-9, "the pixels of what both paint: {px}");
    }

    #[test]
    fn translated_outline_bounds_keep_the_outer_copies_at_the_region_budget() {
        use craft_geom::{Point, Vec2};

        let original = Rect::new(0.0, 0.0, 1.0, 1.0);
        let mut bounds = vec![original];
        translate_outline_bounds(&mut bounds, Vec2::new(10.0, 0.0), 4);
        assert!(bounds.iter().all(|b| !b.contains(Point::new(5.0, 0.5))));

        translate_outline_bounds(&mut bounds, Vec2::new(0.0, -10.0), 1000);
        assert!(bounds.len() < 5005);
        for p in [Point::new(0.5, 0.5), Point::new(40.5, -9999.5)] {
            assert!(bounds.iter().any(|b| b.contains(p)), "copy at {p:?}");
        }
    }

    fn instance(d: &mut Document, name: &str) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Default::default() })
    }

    fn holds_instance(n: &Node) -> bool {
        matches!(n.kind, NodeKind::SymbolInstance { .. }) || n.children().into_iter().flatten().any(|c| holds_instance(c))
    }

    /// The opacities around an object multiply, but for those of the members of a knockout group. The
    /// innermost group or layer decides whether the object is in a knockout group.
    #[test]
    fn enclosing_transparency_leaves_out_knockout_members() {
        for (outer_knockout, inner_knockout, expected) in [
            (Knockout::Off, Knockout::Off, (0.25, false)),
            (Knockout::Off, Knockout::On, (0.25, true)),
            (Knockout::On, Knockout::Off, (0.5, false)),
            (Knockout::On, Knockout::Neutral, (0.5, true)),
        ] {
            let mut d = Document::new(40.0, 40.0);
            let mut art = black_square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
            // The object's own opacity is not around it.
            art.opacity = 0.1;
            let id = art.id;
            let mut inner = Node::group(d.alloc_id(), vec![Arc::new(art)]);
            (inner.opacity, inner.knockout) = (0.5, inner_knockout);
            let l = Arc::make_mut(&mut d.layers[0]);
            (l.opacity, l.knockout) = (0.5, outer_knockout);
            *l.children_mut().unwrap() = vec![Arc::new(inner)];
            assert_eq!(enclosing_transparency(&d, id), expected, "{outer_knockout:?}, {inner_knockout:?}");
        }
    }

    #[test]
    fn flatten_symbol_unpainted_row_effects_count_as_transparency() {
        use vectorcraft_color::{BlendMode, Paint};
        use vectorcraft_doc::{Appearance, AppearanceItem};

        for effect in ["blur.gaussian", "stylize.dropShadow", "stylize.feather"] {
            for stroke in [false, true] {
                for (symbol, painted, row_visible, effect_visible, node_visible) in [
                    (true, false, true, true, true),
                    (true, false, false, true, true),
                    (true, false, true, false, true),
                    (true, false, true, true, false),
                    (false, false, true, true, true),
                    (false, true, true, true, true),
                ] {
                    let mut d = Document::new(20.0, 20.0);
                    let mut n = if symbol {
                        instance(&mut d, "Ink")
                    } else {
                        Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0)), Default::default())
                    };
                    n.visible = node_visible;
                    n.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
                    let row = &mut n.appearance.items[usize::from(stroke)];
                    if painted {
                        *row.paint_mut() = Paint::solid(Color::BLACK);
                    }
                    match row {
                        AppearanceItem::Fill(f) => f.visible = row_visible,
                        AppearanceItem::Stroke(s) => s.visible = row_visible,
                    }
                    row.effects_mut().push(Effect { id: effect.into(), params: serde_json::json!({"radius": 2}), visible: effect_visible });
                    let expected = (symbol || painted) && row_visible && effect_visible && node_visible;
                    assert_eq!(has_effects(&n), (symbol || painted) && row_visible && effect_visible, "effect evaluator: {effect}, stroke={stroke}");
                    assert_eq!(n.shows_transparency(), expected, "{effect}, stroke={stroke}, symbol={symbol}");
                    assert_eq!(n.shows_own_transparency(), expected);
                    assert_eq!(n.shows_transparency_with(&|_| false), expected);
                    // Row opacity and blending without paint do not transfer to symbol art.
                    let row = &mut n.appearance.items[usize::from(stroke)];
                    row.effects_mut().clear();
                    *row.paint_mut() = Paint::None;
                    match row {
                        AppearanceItem::Fill(f) => {
                            f.opacity = 0.25;
                            f.blend = BlendMode::Multiply;
                        }
                        AppearanceItem::Stroke(s) => {
                            s.opacity = 0.25;
                            s.blend = BlendMode::Multiply;
                        }
                    }
                    assert!(!n.shows_transparency(), "unpainted row opacity and blend: {effect}, stroke={stroke}");
                }
            }
        }
    }

    #[test]
    fn flatten_export_preserves_symbol_unpainted_row_effects() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::Appearance;

        for effect in ["blur.gaussian", "stylize.dropShadow", "stylize.feather"] {
            for stroke in [false, true] {
                let mut d = Document::new(20.0, 20.0);
                let art = Node::path(
                    d.alloc_id(),
                    craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0)),
                    Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0),
                );
                d.symbols.push(vectorcraft_doc::Symbol { name: "Ink".into(), art: Arc::new(art), dynamic: false });
                let mut n = instance(&mut d, "Ink");
                n.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
                n.appearance.items[usize::from(stroke)].effects_mut().push(Effect {
                    id: effect.into(),
                    params: serde_json::json!({"radius": 2, "blur": 2, "x": 2, "y": 2}),
                    visible: true,
                });
                d.insert(Some(d.layers[0].id), 0, n).unwrap();
                let flat = crate::apply::flatten_expanded(&d, &Default::default()).unwrap();
                let flat = flat.expect("export must flatten the symbol's row effect even without placed documents");
                assert!(!flat.images.is_empty(), "{effect}, stroke={stroke}: raster effect must be baked");
                let rendered = vectorcraft_render::Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 20.0, 20.0), 1.0, false);
                assert!(rendered.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0), "flattened symbol remains visible");
            }
        }
    }

    #[test]
    fn flatten_tile_transparency_uses_the_painted_row() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Appearance, AppearanceItem, PatternDef};
        for (painted, visible, missing, node_opacity, transparent) in [
            (false, true, false, 1.0, false),
            (true, true, false, 1.0, true),
            (true, false, false, 1.0, false),
            (true, true, true, 1.0, false),
            (false, true, false, 0.5, true),
            (false, false, false, 0.5, false),
        ] {
            let mut d = Document::new(10.0, 10.0);
            let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
            let mut tile = Node::path(
                d.alloc_id(),
                craft_geom::shapes::rectangle(rect),
                Appearance::basic(Paint::solid(Color::BLACK), if painted { Paint::solid(Color::BLACK) } else { Paint::None }, 1.0),
            );
            tile.visible = visible;
            tile.opacity = node_opacity;
            for row in &mut tile.appearance.items {
                if let AppearanceItem::Stroke(stroke) = row {
                    stroke.opacity = 0.25;
                }
            }
            assert_eq!(tile.shows_transparency(), visible && (painted || node_opacity < 1.0), "painted rows and node opacity count separately");
            if !missing {
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
            }
            let path = Node::path(
                d.alloc_id(),
                craft_geom::shapes::rectangle(rect),
                Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0),
            );
            assert_eq!(shows_transparent_tiles(&d, &path, &Default::default()), transparent);
        }
    }

    #[test]
    fn transparent_stroke_rows_are_kept_only_with_visible_effects() {
        use crate::outline::without_transparent_strokes;
        use vectorcraft_color::Paint;
        use vectorcraft_doc::Appearance;

        let mut n = Node::path(
            super::super::NodeId(1),
            craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0)),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
        );
        n.appearance.stroke_mut().unwrap().opacity = 0.0;
        assert!(without_transparent_strokes(&n).appearance.stroke().is_none());

        let effect = Effect { id: "rasterize".into(), params: serde_json::json!({"background": "white"}), visible: true };
        n.appearance.stroke_mut().unwrap().effects.push(effect.clone());
        assert_eq!(without_transparent_strokes(&n).as_ref(), &n);

        n.appearance.stroke_mut().unwrap().effects[0].visible = false;
        assert!(without_transparent_strokes(&n).appearance.stroke().is_none());

        n.appearance.effects.push(effect);
        assert_eq!(without_transparent_strokes(&n).as_ref(), &n);

        n.appearance.effects[0].visible = false;
        assert!(without_transparent_strokes(&n).appearance.stroke().is_none());
    }

    #[test]
    fn transparent_stroke_rows_are_kept_for_row_effects_that_read_them() {
        use crate::outline::without_transparent_strokes;
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Appearance, AppearanceItem, StrokeLayer};

        let filled = || {
            let mut n = Node::path(
                super::super::NodeId(1),
                craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0),
            );
            n.appearance.stroke_mut().unwrap().opacity = 0.0;
            n
        };
        let outline = Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true };

        // A fill's Outline Stroke takes its settings from the topmost stroke.
        let mut n = filled();
        n.appearance.items[0].effects_mut().push(outline.clone());
        assert_eq!(without_transparent_strokes(&n).as_ref(), &n);
        n.appearance.items[0].effects_mut()[0].visible = false;
        assert!(without_transparent_strokes(&n).appearance.stroke().is_none());

        // With an opaque stroke on top, the effect reads that stroke, and the lower one can go.
        let mut n = filled();
        n.appearance.items[0].effects_mut().push(outline);
        let top = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        n.appearance.items.push(AppearanceItem::Stroke(top.clone()));
        let filtered = without_transparent_strokes(&n);
        assert_eq!(filtered.appearance.items.len(), 2);
        assert_eq!(filtered.appearance.stroke(), Some(&top));

        // An unpainted stroke on top gives the effect its 1 pt default with or without the rows.
        let mut n = filled();
        n.appearance.items[0].effects_mut().push(Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true });
        let mut unpainted = StrokeLayer::new(Paint::None, 2.0);
        unpainted.opacity = 0.0;
        n.appearance.items.push(AppearanceItem::Stroke(unpainted));
        let filtered = without_transparent_strokes(&n);
        assert_eq!(filtered.appearance.items.len(), 1);

        // A plug-in effect on a fill or on another stroke is given every row.
        for row in [0, 2] {
            let mut n = filled();
            n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)));
            n.appearance.items[row].effects_mut().push(Effect { id: "plugin.reads-rows".into(), params: serde_json::json!({}), visible: true });
            assert_eq!(without_transparent_strokes(&n).as_ref(), &n);
            n.appearance.items[row].effects_mut()[0].visible = false;
            assert_eq!(without_transparent_strokes(&n).appearance.items.len(), 2);
        }
    }

    #[test]
    fn expanded_tiles_keep_their_pattern_definitions() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::pattern::{PatternDef, pattern_paint};

        let mut d = Document::new(40.0, 40.0);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut path = black_square(&mut d, tile);
        for level in 1..=5 {
            let name = format!("Level {level}");
            let mut art = vec![Arc::new(path)];
            if level == 5 {
                let mut strip = black_square(&mut d, Rect::new(0.0, 0.0, 10.0, 2.0));
                strip.opacity = 0.5;
                art.push(Arc::new(strip));
            }
            d.patterns.push(PatternDef { tile, ..PatternDef::new(&name, art) });
            path = Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(pattern_paint(&name), Paint::None, 0.0));
        }
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, path.clone()).unwrap();
        let mut sc = Scratch::new(d, Default::default());

        let expanded = sc.tiles_expanded(&path).unwrap();

        let mut names = vec![];
        vectorcraft_doc::swatches::walk_with_masks(&expanded, &mut |n| {
            for i in &n.appearance.items {
                if let Paint::Pattern { pattern, .. } = i.paint() {
                    names.push(pattern.as_str());
                }
            }
        });
        assert!(!names.is_empty());
        assert!(names.iter().all(|name| sc.doc.pattern(name).is_some()), "tile patterns: {names:?}");
    }

    #[test]
    fn plain_symbols_share_a_budget_and_release_the_current_path() {
        let mut d = Document::new(10.0, 10.0);
        let art = Node::group(d.alloc_id(), vec![]);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Leaf".into(), art: Arc::new(art), dynamic: false });
        let leaf = instance(&mut d, "Leaf");
        let missing = instance(&mut d, "Missing");
        let siblings = Node::group(d.alloc_id(), vec![Arc::new(leaf.clone()), Arc::new(missing), Arc::new(leaf.clone())]);
        let mut sc = Scratch::new(d, Default::default());
        let plain = sc.plain(&siblings);
        let children = plain.children().unwrap();
        assert!(!holds_instance(&children[0]));
        assert!(holds_instance(&children[1]), "a missing definition stays live");
        assert!(!holds_instance(&children[2]), "repeated siblings are not cycles");
        let cost = instance_group(&sc.doc, &leaf).unwrap().count_with_masks() as u64;
        sc.symbol_nodes_left = cost;
        assert!(!holds_instance(&sc.plain(&leaf)), "art within budget expands");
        assert!(holds_instance(&sc.plain(&leaf)), "later roots share the spent budget");
        sc.symbol_nodes_left = cost - 1;
        assert!(holds_instance(&sc.plain(&leaf)), "art exceeding the remaining budget stays live");
        assert!(holds_instance(&sc.plain(&leaf)), "a refused expansion cannot restart the budget");
    }

    #[test]
    fn plain_symbols_bound_acyclic_depth_and_skip_hidden_cycles() {
        let mut d = Document::new(10.0, 10.0);
        let depth = vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
        for i in 0..=depth {
            let art = if i == depth { Node::group(d.alloc_id(), vec![]) } else { instance(&mut d, &(i + 1).to_string()) };
            d.symbols.push(vectorcraft_doc::Symbol { name: i.to_string(), art: Arc::new(art), dynamic: false });
        }
        let root = instance(&mut d, "0");
        let mut sc = Scratch::new(d, Default::default());
        let plain = sc.plain(&root);
        assert!(holds_instance(&plain), "overdeep art stays live");
        let within = instance(&mut sc.doc, &(depth / 2).to_string());
        assert!(!holds_instance(&sc.plain(&within)), "valid chains within the drawn-depth limit still expand");
        let groups = depth / vectorcraft_doc::depth::MAX_DEPTH;
        for i in 0..=groups {
            let mut art = if i == groups { Node::group(sc.doc.alloc_id(), vec![]) } else { instance(&mut sc.doc, &format!("Grouped{}", i + 1)) };
            for _ in 0..vectorcraft_doc::depth::MAX_DEPTH {
                art = Node::group(sc.doc.alloc_id(), vec![Arc::new(art)]);
            }
            sc.doc.symbols.push(vectorcraft_doc::Symbol { name: format!("Grouped{i}"), art: Arc::new(art), dynamic: false });
        }
        let grouped = instance(&mut sc.doc, "Grouped0");
        assert!(holds_instance(&sc.plain(&grouped)), "groups across definitions share the recursion limit");
        let last = instance(&mut sc.doc, &depth.to_string());
        assert!(!holds_instance(&sc.plain(&last)), "a short path after the deep path still expands");
        let mut hidden = instance(&mut sc.doc, "Hidden");
        hidden.visible = false;
        sc.doc.symbols.push(vectorcraft_doc::Symbol { name: "Hidden".into(), art: Arc::new(hidden.clone()), dynamic: false });
        let left = sc.symbol_nodes_left;
        assert!(!sc.plain(&hidden).visible);
        assert_eq!(sc.symbol_nodes_left, left, "hidden art does not consume expansion work");
    }

    /// An envelope that arches `content` inside a 40 pt square, which is wider than the placeholder
    /// box of a symbol instance.
    fn arched(d: &mut Document, content: Vec<Node>, options: vectorcraft_doc::live::EnvelopeOptions) -> Node {
        let frame = black_square(d, Rect::new(-20.0, -20.0, 20.0, 20.0));
        let content = std::iter::once(frame).chain(content).map(Arc::new).collect();
        let kind = vectorcraft_doc::live::EnvelopeKind::Warp { style: "arc".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        Node::new(d.alloc_id(), NodeKind::Envelope { content, kind: Box::new(kind), fidelity: 50.0, editing: false, options, frame: Box::default() })
    }

    fn black_square(d: &mut Document, r: Rect) -> Node {
        use vectorcraft_color::Paint;

        let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), look)
    }

    /// The group that stands for an instance leaves out the instance's visible Pathfinder effect and
    /// keeps the hidden one. A group in the symbol keeps its own.
    #[test]
    fn the_art_of_an_instance_is_not_combined_by_the_instances_effect() {
        use vectorcraft_doc::{Effect, Symbol};

        let effect = |id: &str, visible| Effect { id: id.into(), params: Default::default(), visible };
        let mut d = Document::new(200.0, 200.0);
        let squares = [0.0, 50.0].map(|x| Arc::new(black_square(&mut d, Rect::new(x, 0.0, x + 80.0, 80.0))));
        let mut inner = Node::group(d.alloc_id(), squares.into());
        inner.appearance.effects = vec![effect("pathfinder.add", true)];
        let beside = black_square(&mut d, Rect::new(100.0, 0.0, 180.0, 80.0));
        let art = Node::group(d.alloc_id(), vec![Arc::new(inner), Arc::new(beside)]);
        d.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(art) });
        let mut n = instance(&mut d, "S");
        let combining = |art: &Node| {
            let mut count = 0;
            art.walk(&mut |c| count += usize::from(effects::has_pathfinder(c)));
            count
        };
        let plain = combining(&instance_group(&d, &n).unwrap());
        let hidden = effect("pathfinder.divide", false);
        n.appearance.effects = vec![effect("pathfinder.add", true), hidden.clone()];
        let made = instance_group(&d, &n).unwrap();
        assert_eq!(made.appearance.effects, [hidden]);
        assert_eq!(combining(&made), plain, "only the symbol's own group combines its members");
    }

    /// The art of a symbol keeps the marks on the copies of raised members. The group that stands for an
    /// instance of it, or for a repeat of such art, keeps them under a hidden Pathfinder effect, which can
    /// be shown again, and loses them without one.
    #[test]
    fn the_art_under_a_hidden_pathfinder_effect_keeps_the_marks_of_raised_copies() {
        use serde_json::json;
        use vectorcraft_doc::{RepeatSpec, Symbol};

        let mut d = Document::new(200.0, 200.0);
        let member = black_square(&mut d, Rect::new(50.0, 50.0, 70.0, 70.0));
        let area = black_square(&mut d, Rect::new(60.0, 50.0, 80.0, 70.0));
        let mut copy = Node::group(d.alloc_id(), vec![Arc::new(area), Arc::new(member.clone())]);
        copy.set_clips(true);
        copy.extras_mut().raised_copy = true;
        let art = vec![Arc::new(member), Arc::new(copy)];
        let symbol = Node::group(d.alloc_id(), art.clone());
        d.symbols.push(Symbol { name: "Raised".into(), dynamic: false, art: Arc::new(symbol) });
        let instance = instance(&mut d, "Raised");
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(art, 5.0, 5.0)));
        let marks = |n: &Node| {
            let mut found = 0;
            n.walk(&mut |c| found += usize::from(c.extras().raised_copy));
            found
        };
        let hidden = |n: &Node| {
            let mut n = n.clone();
            n.appearance.effects = vec![Effect { id: "pathfinder.divide".into(), params: json!({}), visible: false }];
            n
        };
        assert_eq!(marks(&instance_group(&d, &hidden(&instance)).unwrap()), 1, "an instance with a hidden effect");
        assert_eq!(marks(&instance_group(&d, &instance).unwrap()), 0, "a plain instance");
        let mut sc = Scratch::new(d, Default::default());
        assert!(marks(&sc.plain(&hidden(&repeat))) > 0, "a repeat with a hidden effect");
        assert_eq!(marks(&sc.plain(&repeat)), 0, "a plain repeat");
    }

    fn drawn_paths(n: &Node) -> Vec<craft_geom::PathData> {
        let mut paths = vec![];
        n.walk(&mut |c| {
            if let NodeKind::Path { path, .. } = &c.kind {
                paths.push(path.clone());
            }
        });
        paths
    }

    #[test]
    fn plain_live_objects_bend_the_art_of_symbol_instances() {
        use vectorcraft_doc::live::EnvelopeOptions;

        for distort_appearance in [false, true] {
            let options = EnvelopeOptions { distort_appearance, ..Default::default() };
            let mut d = Document::new(40.0, 40.0);
            let art = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
            let [straight] = drawn_paths(&art).try_into().unwrap();
            d.symbols.push(vectorcraft_doc::Symbol { name: "Box".into(), art: Arc::new(art.clone()), dynamic: false });
            let over_art = arched(&mut d, vec![art.clone()], options);
            let placed = instance(&mut d, "Box");
            let over_instance = arched(&mut d, vec![placed.clone()], options);
            let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(art.clone()), Arc::new(placed.clone())], clip: false });
            let live_clip = arched(&mut d, vec![art, placed.clone()], options);
            let over_clips = [clip, live_clip].map(|clip| {
                let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
                let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
                arched(&mut d, vec![group], options)
            });
            let hidden = arched(&mut d, vec![Node { visible: false, ..placed.clone() }], options);
            let nested = NodeKind::Blend { children: vec![Arc::new(placed.clone()), Arc::new(placed)], spec: Default::default() };
            let nested = Node::new(d.alloc_id(), nested);
            let over_blend = arched(&mut d, vec![nested], options);
            let mut sc = Scratch::new(d, Default::default());

            let want = drawn_paths(&sc.plain(&over_art));
            assert_eq!(want.len(), 2);
            assert_ne!(want[1], straight, "the envelope bends the shape");
            let plain = sc.plain(&over_instance);
            assert!(!holds_instance(&plain));
            assert_eq!(drawn_paths(&plain), want, "an instance bends as its art does, distort appearance: {distort_appearance}");
            for over_clip in &over_clips {
                let plain = sc.plain(over_clip);
                let clip = &plain.children().unwrap()[1].children().unwrap()[0];
                assert!(matches!(clip.children().unwrap().last().unwrap().kind, NodeKind::SymbolInstance { .. }));
            }
            let plain = sc.plain(&hidden);
            let member = &plain.children().unwrap()[1];
            assert!(!member.visible, "a hidden instance stays hidden");
            assert!(matches!(member.kind, NodeKind::SymbolInstance { .. }), "a hidden instance stays unexpanded");
            let plain = sc.plain(&over_blend);
            assert!(!holds_instance(&plain));
            let paths = drawn_paths(&plain);
            assert!(paths.len() >= 3, "the envelope's square and both keys of the blend");
            assert_eq!((&paths[1], paths.last()), (&want[1], want.last()), "so do the instances of a blend in the envelope");

            Arc::make_mut(&mut sc.doc.symbols[0].art).visible = false;
            let plain = sc.plain(&over_instance);
            let member = &plain.children().unwrap()[1];
            assert!(member.visible && member.children().unwrap()[0].visible, "a visible instance draws its hidden definition's art");
            assert_eq!(drawn_paths(&plain), want);

            sc.symbol_nodes_left = 1;
            assert!(sc.outline_error.is_none());
            assert!(!sc.live_refused);
            assert!(matches!(sc.plain(&over_instance).kind, NodeKind::Envelope { .. }), "art past the budget stays live");
            assert!(sc.live_refused);
            assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), Some(TOO_MANY_LIVE_OBJECTS));
        }
    }

    /// The plain art of an envelope that clips gives the region the envelope clips to, with the
    /// geometry effects of its contents, whether they bend with the art or apply after it.
    #[test]
    fn plain_clipping_envelopes_keep_the_geometry_effects_of_their_contents() {
        use craft_geom::Shape;
        use vectorcraft_doc::live::EnvelopeOptions;

        for distort_appearance in [false, true] {
            let options = EnvelopeOptions { distort_appearance, ..Default::default() };
            let mut d = Document::new(40.0, 40.0);
            let mut art = black_square(&mut d, Rect::new(30.0, 30.0, 40.0, 40.0));
            let mut clips = vec![arched(&mut d, vec![art.clone()], options)];
            let params = serde_json::json!({"offset": 4});
            art.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
            clips.push(arched(&mut d, vec![art], options));
            let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
            let groups = [0, 1].map(|i| {
                let children = vec![Arc::new(clips[i].clone()), Arc::new(shown.clone())];
                Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
            });
            let mut sc = Scratch::new(d, Default::default());
            let region = |n: &Node| effects::clip_outline(n).unwrap().0;
            assert_ne!(region(&clips[0]), region(&clips[1]), "the effect reshapes the region");
            for (clip, group) in clips.iter().zip(&groups) {
                let plain = sc.plain(group);
                assert!(sc.outline_error.is_none());
                let plain = &plain.children().unwrap()[0];
                assert!(!vectorcraft_doc::live::subtree_has_live(plain));
                let (want, got) = (region(clip).bounding_box(), region(plain).bounding_box());
                let edges = [want.x0 - got.x0, want.y0 - got.y0, want.x1 - got.x1, want.y1 - got.y1];
                assert!(edges.iter().all(|d| d.abs() < 1e-3), "distort appearance {distort_appearance}: {want:?} and {got:?}");
            }
        }
    }

    /// An envelope past the object limit is reported only where the clipping path around it shows it,
    /// also without exported areas.
    #[test]
    fn live_art_past_the_limit_is_reported_only_inside_its_clip() {
        for shown in [true, false] {
            let mut d = Document::new(200.0, 200.0);
            let art = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Box".into(), art: Arc::new(art), dynamic: false });
            let placed = instance(&mut d, "Box");
            let envelope = arched(&mut d, vec![placed], Default::default());
            let region = if shown { Rect::new(-20.0, -20.0, 20.0, 20.0) } else { Rect::new(100.0, 100.0, 140.0, 140.0) };
            let (clip, beside) = (black_square(&mut d, region), black_square(&mut d, Rect::new(100.0, 100.0, 140.0, 140.0)));
            let children = [clip, envelope, beside].map(Arc::new).to_vec();
            let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
            let source = d.clone();
            let mut sc = Scratch::new(d, Default::default());
            sc.symbol_nodes_left = 1;

            sc.plain_in(&group, Some(OutlineOutput::new(None::<&[Rect]>, &source, group.id)));

            assert_eq!(sc.live_refused, shown);
            assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), shown.then_some(TOO_MANY_LIVE_OBJECTS));
        }
    }

    /// A Pathfinder effect of a group takes the art that a clip group in it hides, so that art counts
    /// as shown.
    #[test]
    fn art_a_clip_hides_shows_in_a_pathfinder_result() {
        for pathfinder in [true, false] {
            let mut d = Document::new(200.0, 200.0);
            let art = black_square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
            let clip = black_square(&mut d, Rect::new(100.0, 100.0, 140.0, 140.0));
            let inner = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art.clone())], clip: true });
            let mut outer = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(inner)], clip: false });
            if pathfinder {
                outer.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
            }
            d.insert(Some(d.layers[0].id), 0, outer).unwrap();
            assert_eq!(OutlineOutput::new(None::<&[Rect]>, &d, art.id).misses(&d, &art), !pathfinder);
        }
    }

    /// Art that a clip group hides shows where the Pathfinder group around it paints: a Transform
    /// effect of that group, or of the clip group in it, moves it off the page the art stands on.
    #[test]
    fn hidden_art_in_a_pathfinder_group_shows_where_the_group_paints() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        for clip_group_moves in [false, true] {
            let mut d = Document::new(200.0, 200.0);
            let art = black_square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
            let clip = black_square(&mut d, Rect::new(100.0, 100.0, 140.0, 140.0));
            let mut inner = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art.clone())], clip: true });
            let mut pathfinder = vec![effect("pathfinder.add", serde_json::json!({}))];
            let moves = if clip_group_moves { &mut inner.appearance.effects } else { &mut pathfinder };
            moves.push(effect("distort.transform", serde_json::json!({"moveH": 1000})));
            let mut outer = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(inner)], clip: false });
            outer.appearance.effects = pathfinder;
            d.insert(Some(d.layers[0].id), 0, outer).unwrap();
            for (page, misses) in [(Rect::new(-20.0, -20.0, 200.0, 200.0), true), (Rect::new(980.0, -20.0, 1200.0, 200.0), false)] {
                let output = OutlineOutput::new(std::slice::from_ref(&page), &d, art.id);
                assert_eq!(output.misses(&d, &art), misses, "page {page:?}, the clip group moves: {clip_group_moves}");
            }
        }
    }

    /// Without exported areas, the opacity mask of an object that a clipping path hides stays as it is
    /// and takes nothing from the object limit. A blend's member still counts where a step shows it.
    #[test]
    fn opacity_masks_of_clipped_out_art_take_nothing_from_the_object_limit() {
        use vectorcraft_doc::{OpacityMask, Symbol};

        for (blends, x, live_members, drawn) in [
            (false, 0.0, false, true),
            (false, 0.0, true, true),
            (false, 100.0, false, false),
            (false, 100.0, true, false),
            (true, 100.0, true, true),
            (true, 300.0, true, false),
        ] {
            let mut d = Document::new(400.0, 40.0);
            let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
            let shown = black_square(&mut d, rect);
            d.symbols.push(Symbol { name: "Shown".into(), art: Arc::new(shown), dynamic: false });
            let mut art = black_square(&mut d, rect);
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(&mut d, "Shown"), true)));
            if blends {
                let last = black_square(&mut d, Rect::new(110.0, 0.0, 120.0, 10.0));
                let kind = NodeKind::Blend { children: vec![Arc::new(art), Arc::new(last)], spec: Default::default() };
                art = Node::new(d.alloc_id(), kind);
            }
            let clip = black_square(&mut d, Rect::new(x, 0.0, x + 40.0, 40.0));
            let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            let source = d.clone();
            let output = OutlineOutput::new(None::<&[Rect]>, &source, group.id);
            let (sc, mut left) = (Scratch::new(d, Default::default()), 100);

            assert!(sc.draw_mask_art(&mut group, &mut left, live_members, Some(output), &[], &|_| ()));

            assert_eq!(left < 100, drawn, "{left} objects left, blend {blends}, clipped at {x}, live members {live_members}");
        }
    }

    /// A member of a blend that a clipping path hides where it stands still shows in the steps. The
    /// members of an intertwined group show only where they stand.
    #[test]
    fn members_of_live_objects_show_where_the_live_object_draws() {
        for (x, blends, hides) in [(100.0, true, false), (300.0, true, true), (100.0, false, true)] {
            let mut d = Document::new(400.0, 40.0);
            let first = black_square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
            let last = black_square(&mut d, Rect::new(110.0, 0.0, 120.0, 10.0));
            let children = vec![Arc::new(first.clone()), Arc::new(last)];
            let kind = if blends { NodeKind::Blend { children, spec: Default::default() } } else { NodeKind::Intertwine { children } };
            let live = Node::new(d.alloc_id(), kind);
            let clip = black_square(&mut d, Rect::new(x, 0.0, x + 40.0, 40.0));
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(live)], clip: true });
            d.insert(Some(d.layers[0].id), 0, group).unwrap();
            assert_eq!(OutlineOutput::new(None::<&[Rect]>, &d, first.id).misses(&d, &first), hides, "blend {blends}, clipped at {x}");
        }
    }

    /// Without exported areas, art off the page and art without bounds take from the budget of the
    /// art that can show.
    #[test]
    fn all_art_reaches_the_output_without_exported_areas() {
        let mut d = Document::new(200.0, 200.0);
        let off = black_square(&mut d, Rect::new(500.0, 500.0, 510.0, 510.0));
        let id = off.id;
        d.insert(Some(d.layers[0].id), 0, off).unwrap();
        let page = Rect::new(0.0, 0.0, 200.0, 200.0);
        for bounds in [None, Some(Rect::new(500.0, 500.0, 510.0, 510.0))] {
            assert!(OutlineOutput::new(None::<&[Rect]>, &d, id).reaches(|| bounds), "{bounds:?} without areas");
            assert!(!OutlineOutput::new(std::slice::from_ref(&page), &d, id).reaches(|| bounds), "{bounds:?} with the page");
        }
    }

    /// An envelope over a symbol in a placed file: the symbol's unlinked opacity mask shows another
    /// symbol, whose stroke takes the scale of the placement.
    #[test]
    fn plain_envelopes_in_a_placed_file_scale_the_symbols_in_unlinked_masks() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Appearance, OpacityMask, Symbol};

        let mut d = Document::new(40.0, 40.0);
        let mut frame = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
        frame.appearance = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 3.0).into();
        d.symbols.push(Symbol { name: "Frame".into(), art: Arc::new(frame), dynamic: false });
        let mut art = black_square(&mut d, Rect::new(0.0, 0.0, 12.0, 12.0));
        let shown = instance(&mut d, "Frame");
        art.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..OpacityMask::new(shown, true) }));
        d.symbols.push(Symbol { name: "Masked".into(), art: Arc::new(art), dynamic: false });
        let placed = instance(&mut d, "Masked");
        let mut envelope = arched(&mut d, vec![placed], Default::default());
        let xf = Affine::scale(2.0);
        effects::place_from_file(&mut envelope, xf, 2.0);
        let mut sc = Scratch::new(d, Default::default());
        (sc.placed_xf, sc.in_placed) = (xf, true);
        let budget = sc.symbol_nodes_left;

        let plain = sc.plain(&envelope);

        let contents = |plain: &Node| {
            let (mut widths, mut instances) = (vec![], 0);
            vectorcraft_doc::swatches::walk_with_masks(plain, &mut |n| {
                widths.extend(n.appearance.stroke().filter(|s| !s.paint.is_none()).map(|s| s.width));
                instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. }));
            });
            (widths, instances)
        };
        let (widths, instances) = contents(&plain);
        assert_eq!(instances, 0, "the mask holds the art the symbol draws");
        assert_eq!(widths, [6.0], "the 3 pt stroke in the mask is drawn at 200%");

        let used = budget - sc.symbol_nodes_left;
        sc.symbol_nodes_left = used;
        assert_eq!(contents(&sc.plain(&envelope)), (vec![6.0], 0), "the art fits the limit exactly");
        assert!(!sc.live_refused && sc.outline_error.is_none());

        // The one object of the mask's symbol is past the limit, after the envelope's own art fits.
        sc.symbol_nodes_left = used - 1;
        let limited = sc.plain(&envelope);
        assert!(sc.live_refused, "the art of the mask counts toward the limit");
        assert!(matches!(limited.kind, NodeKind::Envelope { .. }));
        assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), Some(TOO_MANY_LIVE_OBJECTS));
    }

    /// An instance of a symbol that is not there draws nothing, so it is not past the object limit.
    #[test]
    fn an_instance_of_a_missing_symbol_is_not_past_the_object_limit() {
        let mut d = Document::new(10.0, 10.0);
        let missing = instance(&mut d, "Missing");
        let mut sc = Scratch::new(d, Default::default());
        sc.symbol_nodes_left = 0;

        assert!(holds_instance(&sc.plain(&missing)));

        assert!(!sc.symbols_refused && !sc.live_refused && sc.outline_error.is_none());
    }

    /// A pattern past the object limit fills a rectangle with a left and a right half. A clipping opacity
    /// mask that shows the left half hides the pattern on the right half, unless the rectangle is in a
    /// knockout group or in a group that draws with its shape. A mask that is disabled, inverted, unlinked
    /// or does not clip hides neither half. The mask of a blend's key object counts unless it is disabled.
    #[test]
    fn a_refused_pattern_shows_only_where_the_opacity_masks_show_it() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Appearance, BlendSpec, OpacityMask, PatternDef};

        let (left, right) = (Rect::new(0.0, 0.0, 40.0, 10.0), Rect::new(60.0, 0.0, 100.0, 10.0));
        let cases = [
            ("no mask", false, [true, true]),
            ("a clipping mask", false, [true, false]),
            ("a clipping mask", true, [true, true]),
            ("a clipping mask of its group", false, [true, false]),
            ("a clipping mask in a group with a fill", false, [true, true]),
            ("a clipping mask in a group with a Pathfinder effect", false, [true, true]),
            ("a clipping mask in an opacity mask in a group with a fill", false, [true, false]),
            ("a clipping mask without art", false, [false, false]),
            ("a disabled mask", false, [true, true]),
            ("an inverted mask", false, [true, true]),
            ("a mask that does not clip", false, [true, true]),
            ("an unlinked mask", false, [true, true]),
            ("a mask of a blend's key object", false, [true, true]),
            ("a disabled mask of a blend's key object", false, [false, false]),
        ];
        for (what, in_knockout, shows) in cases {
            let mut d = Document::new(100.0, 100.0);
            let square = black_square(&mut d, left);
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(square)]));
            let look = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
            let mut art = Node { appearance: look.into(), ..black_square(&mut d, left.union(right)) };
            if what == "a clipping mask of its group" {
                art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
            }
            if what.ends_with("key object") {
                let mut key = black_square(&mut d, left);
                let mask = OpacityMask { disabled: what.starts_with("a disabled"), ..OpacityMask::new(art, true) };
                key.extras_mut().mask = Some(Box::new(mask));
                let children = vec![Arc::new(key), Arc::new(black_square(&mut d, right))];
                art = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(BlendSpec::default()) });
            } else if what != "no mask" {
                let shown = if what == "a clipping mask without art" { Node::group(d.alloc_id(), vec![]) } else { black_square(&mut d, left) };
                let mask = OpacityMask::new(shown, what != "a mask that does not clip");
                let (disabled, invert, linked) = (what == "a disabled mask", what == "an inverted mask", what != "an unlinked mask");
                let mask = OpacityMask { disabled, invert, linked, ..mask };
                art.extras_mut().mask = Some(Box::new(mask));
            }
            if what.starts_with("a clipping mask in an opacity mask") {
                let mut masked = black_square(&mut d, left.union(right));
                masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                art = masked;
            }
            if what.contains("in a group") {
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                if what.ends_with("with a fill") {
                    group.appearance = black_square(&mut d, left).appearance;
                } else {
                    group.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
                }
                art = group;
            }

            let mut sc = Scratch::new(d, Default::default());
            sc.refused_tiles.insert("Tile".into());
            let bounds = sc.refused_tile_bounds(&art, in_knockout);
            let shown = [left, right].map(|half| bounds.iter().any(|b| b.intersect(half).area() > 0.0));
            assert_eq!(shown, shows, "{what}, in a knockout group: {in_knockout}");
        }
    }

    /// A placed file does not paint with a pattern that only a disabled opacity mask shows, itself or through
    /// a symbol.
    #[test]
    fn a_disabled_mask_paints_no_tiles() {
        use vectorcraft_doc::pattern::pattern_paint;
        use vectorcraft_doc::{OpacityMask, PatternDef, Symbol};

        for in_symbol in [false, true] {
            for disabled in [false, true] {
                let mut d = Document::new(40.0, 40.0);
                let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
                let tile = black_square(&mut d, rect);
                d.patterns.push(PatternDef::new("file/Tile", vec![Arc::new(tile)]));
                let mut painted = black_square(&mut d, rect);
                painted.appearance = Appearance::basic(pattern_paint("file/Tile"), vectorcraft_color::Paint::None, 0.0).into();
                if in_symbol {
                    d.symbols.push(Symbol { name: "file/Badge".into(), art: Arc::new(painted), dynamic: false });
                    painted = instance(&mut d, "file/Badge");
                }
                let mut art = black_square(&mut d, rect);
                art.extras_mut().mask = Some(Box::new(OpacityMask { disabled, ..OpacityMask::new(painted, true) }));
                let names = Scratch::new(d, Default::default()).painted_tiles(&art, "file/");
                let want: BTreeSet<String> = (!disabled).then(|| "file/Tile".to_owned()).into_iter().collect();
                assert_eq!(names, want, "in a symbol: {in_symbol}, disabled: {disabled}");
            }
        }
    }

    /// A brushed stroke whose brush has an effect left incomplete counts for the warning of an export once it
    /// becomes art that can show: not art that is only looked at, is set apart, as an unpainted pattern tile
    /// is, or is at 0% opacity.
    #[test]
    fn an_incomplete_effect_in_brush_art_counts_in_art_that_can_show() {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};

        let mut d = Document::new(100.0, 40.0);
        let mut art = black_square(&mut d, Rect::new(0.0, 0.0, 5.0, 5.0));
        let absent = Effect { id: "plugin.test.flatten.absent".into(), params: serde_json::json!({}), visible: true };
        art.appearance.effects.push(absent);
        vectorcraft_brush::store(&mut d, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut n = black_square(&mut d, Rect::new(10.0, 10.0, 60.0, 30.0));
        let mut look = Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Stamps".into());
        n.appearance = look.into();
        let counted = |inspecting: bool, apart: bool, ancestor_opacity: f32| {
            let mut sc = Scratch::new(d.clone(), Default::default());
            (sc.inspecting, sc.apart, sc.ancestor_opacity) = (inspecting, apart, ancestor_opacity);
            let before = effects::incomplete_brush_art();
            sc.plain(&n);
            effects::incomplete_brush_art() - before
        };
        assert_eq!(counted(false, false, 1.0), 1, "art that shows");
        assert_eq!(counted(true, false, 1.0), 0, "art that is looked at");
        assert_eq!(counted(false, true, 1.0), 0, "art set apart");
        assert_eq!(counted(false, false, 0.0), 0, "art at 0% opacity");
    }

    /// Opacity masks do not change a clipping region, so in a clipping path they take nothing from the
    /// object limit.
    #[test]
    fn opacity_masks_in_a_clipping_path_take_nothing_from_the_object_limit() {
        use vectorcraft_doc::{OpacityMask, Symbol};

        let mut d = Document::new(40.0, 40.0);
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let shown = black_square(&mut d, rect);
        d.symbols.push(Symbol { name: "Shown".into(), art: Arc::new(shown), dynamic: false });
        let mut art = black_square(&mut d, rect);
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(&mut d, "Shown"), true)));
        let mut sc = Scratch::new(d, Default::default());

        for clipping in [false, true] {
            sc.clipping = clipping;
            let (mut n, mut left) = (art.clone(), 100);

            assert!(sc.draw_mask_art(&mut n, &mut left, false, None, &[], &|_| ()));

            assert_eq!(left == 100, clipping, "{left} objects left, in a clipping path: {clipping}");
            assert_eq!(holds_instance(&n.extras().mask.as_ref().unwrap().art), clipping);
        }
    }

    /// A rendered member of a group with a Transform in an opacity mask draws its image, as on the
    /// canvas. It draws its shaded faces under an effect of the placed document that leaves a mask with an
    /// image as it is, and under every geometry effect of a group around the masked object, a Transform
    /// included. The effects of the masked object itself and of another object in the art do not reach
    /// the mask, and no effect reaches an unlinked one. The mask of a symbol instance draws the faces only
    /// where the members of the group around it do, also when a mask shows the instance. A Transform does
    /// not reach the mask of an object whose 3D effect makes no art, nor the members of a group that takes
    /// their geometry for its own fill.
    #[test]
    fn rendered_members_in_a_mask_draw_their_image_unless_later_effects_reshape_the_mask() {
        use serde_json::json;
        use vectorcraft_doc::{ImageObject, OpacityMask, Symbol};

        let mut d = Document::new(200.0, 200.0);
        let rect = Rect::new(50.0, 50.0, 100.0, 100.0);
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut solid = black_square(&mut d, rect);
        let rendered = json!({"depth": 60, "position": "isometricTop", "render": {"mode": "rendered", "quality": "low"}});
        solid.appearance.effects.push(effect("threeD.extrude", rendered));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
        group.appearance.effects.push(effect("distort.transform", json!({"scaleH": 50, "scaleV": 50})));
        let mut art = black_square(&mut d, rect);
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(group, true)));
        let (moved, warp) = (effect("distort.transform", json!({"moveH": 10})), effect("warp.arc", json!({"bend": 40})));
        let mut warped = art.clone();
        warped.appearance.effects.push(warp.clone());
        let mut other = black_square(&mut d, rect);
        other.appearance.effects.push(warp.clone());
        let beside = Node::group(d.alloc_id(), vec![Arc::new(art.clone()), Arc::new(other)]);
        let mut around = Node::group(d.alloc_id(), vec![Arc::new(art.clone())]);
        around.appearance.effects.push(warp.clone());
        let mut unlinked = art.clone();
        unlinked.extras_mut().mask.as_mut().unwrap().linked = false;
        let mut placed = instance(&mut d, "None");
        placed.extras_mut().mask = art.extras().mask.clone();
        let holder = instance(&mut d, "Masked");
        let offset = effect("path.offsetPath", json!({"offset": 5}));
        // The art of a placed document with a group in it that has the effect.
        let mut in_group = |member: &Node, effect: &Effect| {
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(member.clone())]);
            group.appearance.effects.push(effect.clone());
            Node::group(d.alloc_id(), vec![Arc::new(group)])
        };
        let transformed = in_group(&art, &moved);
        let (unlinked_moved, unlinked_warped) = (in_group(&unlinked, &moved), in_group(&unlinked, &warp));
        let (placed_moved, placed_warped, placed_offset) = (in_group(&placed, &moved), in_group(&placed, &warp), in_group(&placed, &offset));
        // The group around keeps the 3D effects of its members: its own fill takes their geometry.
        let mut painted = in_group(&transformed, &moved);
        let fill = art.appearance.items.clone();
        painted.children_mut().unwrap().iter_mut().for_each(|c| Arc::make_mut(c).appearance.items.clone_from(&fill));
        // A 3D effect on a group that holds an image makes no art.
        let pixels =
            ImageObject { key: "k".into(), width: 4, height: 4, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut no_art = Node::group(NodeId(9_000), vec![Arc::new(Node::new(NodeId(9_001), NodeKind::Image(Box::new(pixels))))]);
        no_art.appearance.effects.push(effect("threeD.extrude", json!({"depth": 60})));
        no_art.extras_mut().mask = art.extras().mask.clone();
        let no_art = in_group(&no_art, &moved);
        // A mask that shows the masked object, or a masked symbol instance, whose own mask is looked at.
        let mut masked = art.clone();
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art.clone(), true)));
        let nested = in_group(&masked, &moved);
        let mut shown = placed.clone();
        if let NodeKind::SymbolInstance { symbol, .. } = &mut shown.kind {
            *symbol = "Shown".into();
        }
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(shown, true)));
        let nested_placed = in_group(&masked, &moved);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(holder, true)));
        let nested_symbol = in_group(&masked, &moved);
        // The group with a fill around the symbol instance keeps the 3D effects past the Offset Path.
        let mut filled = Node::group(NodeId(9_002), vec![Arc::new(placed.clone())]);
        filled.appearance.items.clone_from(&fill);
        let filled = in_group(&filled, &offset);
        let square = black_square(&mut d, rect);
        d.symbols.push(Symbol { name: "Shown".into(), art: Arc::new(square), dynamic: false });
        d.symbols.push(Symbol { name: "Masked".into(), art: Arc::new(art.clone()), dynamic: false });
        let sc = Scratch::new(d, Default::default());

        for (what, art, after, image) in [
            ("a Transform of a group in one with a fill and a Transform", &painted, None, true),
            ("a Transform around an object whose 3D effect makes no art", &no_art, None, true),
            ("a Transform around a mask in a mask", &nested, None, false),
            ("a Transform around a symbol instance in a mask", &nested_placed, None, true),
            ("a Transform around a symbol in a mask with a mask in its art", &nested_symbol, None, true),
            ("an Offset Path around a symbol instance in a group with a fill", &filled, None, true),
            ("no later effect", &art, None, true),
            ("a Transform", &art, Some(moved), true),
            ("a Warp", &art, Some(warp), false),
            ("a Warp of the masked object", &warped, None, true),
            ("a Warp of the group around it", &around, None, false),
            ("a Transform of a group around it", &transformed, None, false),
            ("a Transform around an unlinked mask", &unlinked_moved, None, true),
            ("a Warp around an unlinked mask", &unlinked_warped, None, true),
            ("a Transform around a symbol instance", &placed_moved, None, true),
            ("a Warp around a symbol instance", &placed_warped, None, true),
            ("an Offset Path around a symbol instance", &placed_offset, None, false),
            ("a Warp of an object beside it", &beside, None, true),
        ] {
            let (mut n, mut left) = (art.clone(), 100_000);

            assert!(sc.draw_mask_art(&mut n, &mut left, false, None, after.as_slice(), &|_| ()), "{what}");

            let (mut mask, mut depth) = (Arc::new(n), 0);
            loop {
                let mut inside = None;
                mask.walk(&mut |c| {
                    if let Some(m) = &c.extras().mask {
                        inside = Some(m.art.clone());
                    }
                });
                let Some(art) = inside else { break };
                (mask, depth) = (art, depth + 1);
            }
            assert!(depth > 0, "{what}: a mask");
            let (mut images, mut paths, mut effects) = (0, 0, 0);
            mask.walk(&mut |c| {
                images += usize::from(matches!(&c.kind, NodeKind::Image(_)));
                paths += usize::from(matches!(&c.kind, NodeKind::Path { .. }));
                effects += c.appearance.effects.len();
            });
            assert_eq!((images, paths > 0, effects), (usize::from(image), !image, 0), "{what}");
        }
    }

    /// A group with a Transform and one member, a black square with Extrude, drawn as its image with
    /// `rendered` and as its shaded faces otherwise.
    fn group_with_solid(d: &mut Document, rect: Rect, rendered: bool) -> Node {
        use serde_json::json;

        let mut params = json!({"depth": 60, "position": "isometricTop"});
        if rendered {
            params["render"] = json!({"mode": "rendered", "quality": "low"});
        }
        let mut solid = black_square(d, rect);
        solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params, visible: true });
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
        group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 50, "scaleV": 50}), visible: true });
        group
    }

    fn images_and_paths(n: &Node) -> (usize, usize) {
        let (mut images, mut paths) = (0, 0);
        n.walk(&mut |c| {
            images += usize::from(matches!(&c.kind, NodeKind::Image(_)));
            paths += usize::from(matches!(&c.kind, NodeKind::Path { .. }));
        });
        (images, paths)
    }

    /// The art of a symbol instance with a Transform, nested in the art of another symbol, holds the
    /// image of a member in Rendered mode, on a perspective plane and off it, and its see-through
    /// pixels count where the file has no transparency. Without Rendered mode, and in a group whose
    /// effects reshape paths only, the member gives its shaded faces.
    #[test]
    fn rendered_members_in_a_nested_symbol_draw_their_image() {
        use serde_json::json;
        use vectorcraft_doc::{PerspectiveAttachment, Symbol};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        for (what, rendered, on_plane, around, image) in [
            ("on a plane", true, true, None, true),
            ("off a plane", true, false, None, true),
            ("on a plane without Rendered mode", false, true, None, false),
            ("off a plane without Rendered mode", false, false, None, false),
            ("on a plane in an offset group", true, true, Some(effect("path.offsetPath", json!({"offset": 2}))), false),
            ("off a plane in an offset group", true, false, Some(effect("path.offsetPath", json!({"offset": 2}))), false),
            ("on a plane in a united group", true, true, Some(effect("pathfinder.add", json!({}))), false),
            ("off a plane in a united group", true, false, Some(effect("pathfinder.add", json!({}))), false),
            ("on a plane in a warped group", true, true, Some(effect("warp.arc", json!({"bend": 40}))), true),
            ("off a plane in a painted group", true, false, None, true),
        ] {
            let mut d = Document::new(200.0, 200.0);
            let solid = group_with_solid(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0), rendered);
            d.symbols.push(Symbol { name: "Solid".into(), art: Arc::new(solid.clone()), dynamic: false });
            let mut nested = instance(&mut d, "Solid");
            nested.appearance.effects.push(effect("distort.transform", json!({"moveH": 10})));
            if on_plane {
                let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
                nested.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..Default::default() }));
            }
            let mut holder = Node::group(d.alloc_id(), vec![Arc::new(nested)]);
            if what == "off a plane in a painted group" {
                holder.appearance = black_square(&mut d, Rect::ZERO).appearance;
            }
            holder.appearance.effects.extend(around);
            d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(holder), dynamic: false });
            let outer = instance(&mut d, "Outer");
            let mut sc = Scratch::new(d, FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() });

            let plain = sc.plain(&outer);

            assert!(!holds_instance(&plain), "{what}");
            let (images, paths) = images_and_paths(&plain);
            assert_eq!((images, paths > 0), (usize::from(image), !image), "{what}");
            assert_eq!(draws_image(&plain, sc.o.no_transparency.as_ref().unwrap()), image, "{what}");
            // Evaluating a group outside the conversion gives the shaded faces.
            let (images, faces) = images_and_paths(&effects::evaluate_container(Some(&sc.doc), &solid).unwrap());
            assert_eq!((images, faces > 1), (0, true), "{what}: {faces} faces");
        }
    }

    /// A root converted without its layer gives the image of a rendered member in its symbol's art,
    /// or its shaded faces when the layer has an effect that reshapes paths only. That effect reaches the
    /// art of an instance without a geometry effect of its own too, and not art in a painted group or
    /// layer.
    #[test]
    fn rendered_members_in_a_root_follow_the_effects_of_its_layer() {
        use serde_json::json;

        for (what, layer_effect, image) in [
            ("instance", None, true),
            ("instance", Some("path.offsetPath"), false),
            ("instance in a plain instance", Some("path.offsetPath"), false),
            ("instance in a plain instance", Some("distort.transform"), true),
            ("instance in a painted group", Some("path.offsetPath"), true),
            ("instance on a painted layer", Some("path.offsetPath"), true),
        ] {
            let mut d = Document::new(200.0, 200.0);
            let solid = group_with_solid(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0), true);
            d.symbols.push(vectorcraft_doc::Symbol { name: "Solid".into(), art: Arc::new(solid), dynamic: false });
            let mut root = instance(&mut d, "Solid");
            root.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
            if what == "instance in a plain instance" {
                let outer = Node::group(d.alloc_id(), vec![Arc::new(root)]);
                d.symbols.push(vectorcraft_doc::Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
                root = instance(&mut d, "Outer");
            } else if what == "instance in a painted group" {
                root = Node::group(d.alloc_id(), vec![Arc::new(root)]);
                root.appearance = black_square(&mut d, Rect::ZERO).appearance;
            }
            let layer = d.layers[0].id;
            let id = root.id;
            d.insert(Some(layer), 0, root.clone()).unwrap();
            if what == "instance on a painted layer" {
                let look = black_square(&mut d, Rect::ZERO).appearance;
                d.node_mut(layer).unwrap().appearance = look;
            }
            if let Some(effect) = layer_effect {
                let params = json!({"offset": 2});
                d.node_mut(layer).unwrap().appearance.effects.push(Effect { id: effect.into(), params, visible: true });
            }

            let faces = effects::has_paths_only_effects_around(&d, &root);
            // As the flattener does: nothing is baked for an instance without effects of its own.
            let alone = isolated_doc(&d, vec![root]);
            let baked = effects::bake_isolated_document(&alone, &[faces]).unwrap_or(alone);
            let root = baked.layers[0].children().unwrap()[0].clone();

            let plain = Scratch::new(baked, Default::default()).plain_root(&root, &d, id, None);

            let (images, paths) = images_and_paths(&plain);
            assert_eq!((images, paths > 0), (usize::from(image), !image), "{what}, {layer_effect:?}");
            assert_eq!(shows_faces(&d, d.node(id).unwrap()), !image, "{what}, {layer_effect:?}");
        }
    }

    /// Each kind of object that reshapes, combines or extrudes the paths in it gives the shaded faces
    /// of rendered 3D effects, and one that draws them as they are, or reshapes images too, does not.
    #[test]
    fn draws_faces_for_objects_that_leave_images_as_they_are() {
        use serde_json::json;
        use vectorcraft_doc::repeater::BoundaryDistortion;
        use vectorcraft_doc::{CharStyle, RepeatKind, RepeatSpec, TextObject};

        let mut d = Document::new(200.0, 200.0);
        let square = black_square(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0));
        let effect = |id: &str| Effect { id: id.into(), params: json!({}), visible: true };
        let with = |id: &str| {
            let mut group = Node::group(NodeId(900), vec![Arc::new(square.clone())]);
            group.appearance.effects.push(effect(id));
            group
        };
        let painted = |id: &str| {
            let mut group = with(id);
            group.appearance.items = square.appearance.items.clone();
            group
        };
        let mut hidden = with("path.offsetPath");
        hidden.appearance.effects[0].visible = false;
        let mut compound = Node::group(NodeId(901), vec![Arc::new(square.clone())]);
        compound.extras_mut().compound_shape = true;
        let repeater = |distorted: bool, id: &str| {
            let mut spec = RepeatSpec::repeater(vec![Arc::new(square.clone())], Arc::new(square.clone()));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.distorted = distorted;
            grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: vec![effect(id)] }));
            Node::new(NodeId(902), NodeKind::Repeat(spec))
        };
        let type_with = |id: &str| {
            let text = TextObject::point(craft_geom::Point::new(2.0, 15.0), "A", CharStyle::default());
            let mut text = Node::new(NodeId(904), NodeKind::Text(Box::new(text)));
            text.appearance.effects.push(effect(id));
            text
        };
        for (what, n, faces) in [
            ("Offset Path", with("path.offsetPath"), true),
            ("Offset Path on type", type_with("path.offsetPath"), false),
            ("Extrude on type", type_with(effects::EXTRUDE), true),
            ("a hidden Offset Path", hidden, false),
            ("Transform", with("distort.transform"), false),
            ("Warp", with("warp.arc"), false),
            ("Pathfinder", with("pathfinder.add"), true),
            ("Offset Path on a painted group", painted("path.offsetPath"), false),
            ("Pathfinder on a painted group", painted("pathfinder.add"), true),
            ("Extrude", with(effects::EXTRUDE), true),
            ("Revolve", with(effects::REVOLVE), true),
            ("a compound shape", compound, true),
            ("an envelope", arched(&mut d, vec![square.clone()], Default::default()), true),
            ("a Repeater distorted by Offset Path", repeater(true, "path.offsetPath"), true),
            ("a Repeater distorted by Transform", repeater(true, "distort.transform"), false),
            ("a Repeater that is not distorted", repeater(false, "path.offsetPath"), false),
            ("a repeat", Node::new(NodeId(903), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(square.clone())], 5.0, 5.0))), false),
        ] {
            assert_eq!(draws_faces(&n), faces, "{what}");
        }
    }

    #[test]
    fn plain_clipping_envelopes_keep_the_shapes_their_strokes_follow() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::live::EnvelopeOptions;

        let shapes = [false, true].map(|distort_appearance| {
            let mut d = Document::new(40.0, 40.0);
            let mut stroked = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
            stroked.appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
            let clip = arched(&mut d, vec![stroked], EnvelopeOptions { distort_appearance, ..Default::default() });
            let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
            let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
            let mut sc = Scratch::new(d, FlattenOptions { strokes_to_outlines: false, ..Default::default() });
            let plain = sc.plain(&group);
            for opacity in [1.0, 0.0] {
                Arc::make_mut(&mut group.children_mut().unwrap()[0]).opacity = opacity;
                sc.symbol_nodes_left = 1;
                sc.live_refused = false;
                let limited = sc.plain(&group);
                assert!(sc.live_refused);
                assert!(matches!(limited.children().unwrap()[0].kind, NodeKind::Envelope { .. }));
                assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), Some(TOO_MANY_LIVE_OBJECTS));
            }
            group.opacity = 0.0;
            sc.symbol_nodes_left = 1;
            sc.live_refused = false;
            sc.plain(&group);
            assert!(!sc.live_refused && sc.outline_error.is_none());
            // After the first member of a clip group in a clipping path, nothing shows.
            let region = black_square(&mut sc.doc, Rect::new(-10.0, -10.0, 10.0, 10.0));
            let clip =
                Node::new(sc.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(region), group.children().unwrap()[0].clone()], clip: true });
            group.opacity = 1.0;
            group.children_mut().unwrap()[0] = Arc::new(clip);
            sc.symbol_nodes_left = 100;
            sc.plain(&group);
            assert_eq!(sc.symbol_nodes_left, 100, "the envelope that the nested clip group clips is not evaluated");
            drawn_paths(&plain.children().unwrap()[0])
        });
        assert_eq!(shapes[0].len(), 2);
        assert_eq!(shapes[0], shapes[1], "strokes do not widen the clipping region");
    }

    /// Only the first member of a clip group in a clipping path gives its region, so a live object
    /// after it takes nothing from the shared budget and cannot stop the flattening.
    #[test]
    fn plain_clipping_paths_skip_the_art_that_a_nested_clip_group_clips() {
        use craft_geom::Shape as _;

        let mut d = Document::new(40.0, 40.0);
        let art = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
        let unused = arched(&mut d, vec![art], Default::default());
        let region = black_square(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0));
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(region), Arc::new(unused)], clip: true });
        let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip.clone()), Arc::new(shown)], clip: true });
        let bent = arched(&mut d, vec![group.clone()], Default::default());
        let mut hidden = group.clone();
        Arc::make_mut(&mut hidden.children_mut().unwrap()[0]).visible = false;
        let bent_hidden = arched(&mut d, vec![hidden.clone()], Default::default());
        let bent_clip = arched(&mut d, vec![clip], Default::default());
        let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
        let under_bent_clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(bent_clip), Arc::new(shown)], clip: true });
        let mut sc = Scratch::new(d, Default::default());
        sc.symbol_nodes_left = 100;

        let plain = sc.plain(&group);

        assert_eq!(sc.symbol_nodes_left, 100, "the envelope inside the clipping path is not expanded");
        let clip = &plain.children().unwrap()[0];
        assert!(matches!(clip.children().unwrap()[1].kind, NodeKind::Envelope { .. }));

        // A hidden clipping path becomes a path of its region, which the first member alone gives.
        let plain = sc.plain(&hidden);

        assert_eq!(sc.symbol_nodes_left, 100, "nor for the region of a hidden clip group");
        let clip = &plain.children().unwrap()[0];
        assert!(!clip.visible && matches!(clip.kind, NodeKind::Path { .. }));

        let [clip, hidden_clip] = [&bent, &bent_hidden].map(|bent| {
            sc.symbol_nodes_left = 100;

            let plain = sc.plain(bent);

            plain.children().unwrap()[1].children().unwrap()[0].clone()
        });
        assert!(matches!(clip.children().unwrap()[1].kind, NodeKind::Envelope { .. }), "nor when an envelope bends the clip group");
        assert!(!hidden_clip.visible && matches!(hidden_clip.kind, NodeKind::Path { .. }));
        let [region, hidden_region] = [&clip, &hidden_clip].map(|clip| {
            let (region, _) = effects::clip_outline(clip).unwrap();
            let r = region.bounding_box();
            [r.x0, r.y0, r.x1, r.y1, region.area()]
        });
        assert!(region[4].abs() > 1.0);
        assert!(region.iter().zip(hidden_region).all(|(a, b)| (a - b).abs() < 1e-6), "a hidden clip group clips alike: {region:?} {hidden_region:?}");

        let plain = sc.plain(&under_bent_clip);

        let clip = &plain.children().unwrap()[0].children().unwrap()[1];
        assert!(matches!(clip.children().unwrap()[1].kind, NodeKind::Envelope { .. }), "nor when an envelope is the clipping path");
        assert!(sc.outline_error.is_none() && !sc.live_refused);
    }

    /// The opacity masks in an envelope that clips do not change its region, so the live art in
    /// them takes nothing from the shared budget.
    #[test]
    fn plain_clipping_envelopes_leave_out_the_opacity_masks_in_them() {
        let results = [false, true].map(|masked| {
            let mut d = Document::new(40.0, 40.0);
            let mut square = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
            if masked {
                let live = arched(&mut d, vec![square.clone()], Default::default());
                square.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(live, true)));
            }
            let clip = arched(&mut d, vec![square], Default::default());
            let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
            let mut sc = Scratch::new(d, Default::default());
            sc.symbol_nodes_left = 100;

            let plain = sc.plain(&group);

            assert!(sc.outline_error.is_none() && !sc.live_refused);
            let clip = &plain.children().unwrap()[0];
            clip.walk(&mut |n| assert!(n.extras().mask.is_none()));
            (drawn_paths(clip), sc.symbol_nodes_left)
        });
        assert_eq!(results[0].0.len(), 2);
        assert!(results[0].1 < 100, "evaluating the envelope spends the shared budget");
        assert_eq!(results[0], results[1]);
    }

    #[test]
    fn outlining_the_type_of_a_refused_live_clip_evaluates_it_once() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::live::with_generation_budget;
        use vectorcraft_doc::{CharStyle, MAX_SYMBOL_NODES, TextObject};

        let mut d = Document::new(40.0, 40.0);
        let texts = [2.0, 20.0].map(|x| {
            let text = TextObject::point(craft_geom::Point::new(x, 15.0), "A", CharStyle::default());
            Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))))
        });
        let [first, second] = [texts[0].id, texts[1].id];
        let live = Node::new(d.alloc_id(), NodeKind::Blend { children: texts.to_vec(), spec: Default::default() });
        let live_id = live.id;
        let shown = black_square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0));
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(live), Arc::new(shown)], clip: true });
        let group_id = group.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();

        let mut work = LiveClipWork::default();
        assert!(with_generation_budget(1, || outline_text_in_place(&mut d, first, &mut work, &|_| false, &|_| {})).is_err());
        assert!(outline_text_in_place(&mut d, second, &mut work, &|_| false, &|_| {}).is_err(), "its other type does not evaluate it again");
        assert!(d.node(live_id).is_some() && d.node(second).is_some());

        let mut spent = LiveClipWork { shown: 1, ..Default::default() };
        assert!(outline_text_in_place(&mut d, first, &mut spent, &|_| false, &|_| {}).is_err(), "the edit's budget is spent");

        // Art that paints nothing leaves the budget of the others. A fill of the layer around it paints
        // its region, unless the layer is at 0% opacity too.
        let mut unpainted = d.clone();
        unpainted.node_mut(group_id).unwrap().opacity = 0.0;
        for (filled, opacity) in [(false, 1.0), (true, 1.0), (true, 0.0)] {
            let mut d = unpainted.clone();
            let around = d.node_mut(layer).unwrap();
            around.opacity = opacity;
            if filled {
                around.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            }
            let shows = filled && opacity > 0.0;
            assert_eq!(clips_unpainted_art(&d, first), !shows);
            let mut work = LiveClipWork::default();
            assert!(outline_text_in_place(&mut d, first, &mut work, &|_| false, &|_| {}).unwrap().is_some());
            assert_eq!([work.shown, work.hidden].map(|left| left < MAX_SYMBOL_NODES), [shows, !shows], "filled: {filled}, opacity {opacity}");
        }

        let mut work = LiveClipWork::default();
        assert!(outline_text_in_place(&mut d, second, &mut work, &|_| false, &|_| {}).unwrap().is_some());
        assert!(d.node(live_id).is_none(), "the region takes the place of the live object");
        assert!(work.shown < MAX_SYMBOL_NODES && work.hidden == MAX_SYMBOL_NODES);
    }

    /// Type at 0% opacity, or in a group that is, does not show, unless its shapes still draw: it
    /// removes the art below it in a knockout group, a fill of a group around it or an effect there
    /// paints them, or the steps of a blend show between it and other type.
    #[test]
    fn type_at_no_opacity_shows_only_where_its_shapes_draw() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{CharStyle, TextObject};

        type Change = fn(&mut Node);
        // The type's own opacity, whether it is in a blend and not a group, and what changes that object.
        let cases: &[(&str, f32, bool, Change, bool)] = &[
            ("opaque", 1.0, false, |_| {}, true),
            ("at 0%", 0.0, false, |_| {}, false),
            ("in a group at 0%", 1.0, false, |n| n.opacity = 0.0, false),
            ("in a knockout group", 0.0, false, |n| n.knockout = Knockout::On, true),
            ("in a group with a fill", 0.0, false, |n| n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into(), true),
            (
                "in a group with an effect",
                0.0,
                false,
                |n| n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true }),
                true,
            ),
            ("in a blend", 0.0, true, |_| {}, true),
            ("in a blend at 0%", 1.0, true, |n| n.opacity = 0.0, false),
        ];
        for &(what, own, blended, change, shows) in cases {
            let mut d = Document::new(100.0, 100.0);
            let words = [own, 1.0].map(|opacity| {
                let text = TextObject::point(craft_geom::Point::new(10.0, 50.0), "A", CharStyle::default());
                Node { opacity, ..Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))) }
            });
            let id = words[0].id;
            let children = words.map(Arc::new).to_vec();
            let around = d.alloc_id();
            let mut around =
                if blended { Node::new(around, NodeKind::Blend { children, spec: Default::default() }) } else { Node::group(around, children) };
            change(&mut around);
            let layer = d.layers[0].id;
            d.insert(Some(layer), usize::MAX, around).unwrap();
            assert_eq!(LiveClipWork::default().shows(&d, id), shows, "{what}");

            // On a page that is a knockout group, all of them remove the art below, unless their layer
            // is no part of it.
            d.page_knockout = true;
            for (knockout, on_page) in [(Knockout::Neutral, true), (Knockout::Off, shows)] {
                d.node_mut(layer).unwrap().knockout = knockout;
                assert_eq!(LiveClipWork::default().shows(&d, id), on_page, "{what}, page knockout, layer {knockout:?}");
            }
        }
    }

    /// In a knockout group, or on a page that is one, an object at 0% opacity removes the art below it,
    /// so type in it shows. When its opacity defines its knockout shape it removes nothing, and the type
    /// does not show. The object is the type itself or a group around it.
    #[test]
    fn type_at_no_opacity_shows_in_a_knockout_group_unless_its_opacity_shapes_the_knockout() {
        use vectorcraft_doc::{CharStyle, TextObject};

        for (grouped, on_page, shape) in (0..8).map(|i| (i & 1 != 0, i & 2 != 0, i & 4 != 0)) {
            let mut d = Document::new(100.0, 100.0);
            let text = TextObject::point(craft_geom::Point::new(10.0, 50.0), "A", CharStyle::default());
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            let id = text.id;
            let mut member = if grouped { Node::group(d.alloc_id(), vec![Arc::new(text)]) } else { text };
            (member.opacity, member.knockout_shape) = (0.0, shape);
            let layer = d.layers[0].id;
            d.insert(Some(layer), usize::MAX, member).unwrap();
            if on_page {
                d.page_knockout = true;
            } else {
                d.node_mut(layer).unwrap().knockout = Knockout::On;
            }
            let shows = LiveClipWork::default().shows(&d, id);
            assert_eq!(shows, !shape, "in a group: {grouped}, page knockout: {on_page}, opacity shapes the knockout: {shape}");
            if on_page {
                d.mask_edit = Some(vectorcraft_doc::MaskEdit { object: id, layer });
                let shows = LiveClipWork::default().shows(&d, id);
                assert!(!shows, "in a group: {grouped}, opacity-mask art that is edited is drawn apart from the page");
            }
        }
    }

    /// Type that the clipping path of its group hides does not show, unless a stroke of a group around
    /// it can reach into the clip.
    #[test]
    fn type_that_a_clipping_path_hides_does_not_show() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{CharStyle, TextObject};

        let (over, beside) = (Rect::new(0.0, 0.0, 60.0, 60.0), Rect::new(70.0, 70.0, 90.0, 90.0));
        for (what, region, stroked, shows) in
            [("a clip over it", over, false, true), ("a clip beside it", beside, false, false), ("a stroke into the clip", beside, true, true)]
        {
            let mut d = Document::new(100.0, 100.0);
            let text = TextObject::point(craft_geom::Point::new(10.0, 50.0), "A", CharStyle::default());
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            let id = text.id;
            let mut art = Node::group(d.alloc_id(), vec![Arc::new(text)]);
            if stroked {
                art.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 80.0).into();
            }
            let clip = black_square(&mut d, region);
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            let layer = d.layers[0].id;
            d.insert(Some(layer), usize::MAX, group).unwrap();
            assert_eq!(LiveClipWork::default().shows(&d, id), shows, "{what}");
        }
    }

    /// In output, the live clipping path of a clip group off the page leaves the budget of the ones
    /// on it alone, unless an effect around the group moves it onto the page.
    #[test]
    fn outlining_type_in_live_clips_off_the_page_leaves_the_limit_to_the_rest() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{CharStyle, MAX_SYMBOL_NODES, TextObject};

        let page = vec![Rect::new(0.0, 0.0, 40.0, 40.0)];
        let mut d = Document::new(40.0, 40.0);
        let layer = d.layers[0].id;
        let [on_page, off_page] = [0.0, 100.0].map(|x| {
            let texts = [x + 2.0, x + 20.0].map(|x| {
                let text = TextObject::point(craft_geom::Point::new(x, 15.0), "A", CharStyle::default());
                Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))))
            });
            let text = texts[0].id;
            let live = Node::new(d.alloc_id(), NodeKind::Blend { children: texts.to_vec(), spec: Default::default() });
            let shown = black_square(&mut d, Rect::new(x, 0.0, x + 40.0, 40.0));
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(live), Arc::new(shown)], clip: true });
            d.insert(Some(layer), 0, group).unwrap();
            text
        });

        let mut work = LiveClipWork::for_output(Some(page.clone()));
        assert!(outline_text_in_place(&mut d.clone(), on_page, &mut work, &|_| false, &|_| {}).unwrap().is_some());
        let one = MAX_SYMBOL_NODES - work.shown;
        assert!(one > 0 && work.hidden == MAX_SYMBOL_NODES);

        let mut moved = d.clone();
        let effect = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": -100}), visible: true };
        moved.node_mut(layer).unwrap().appearance.effects.push(effect);
        let mut work = LiveClipWork::for_output(Some(page.clone()));
        assert!(outline_text_in_place(&mut moved, off_page, &mut work, &|_| false, &|_| {}).unwrap().is_some());
        assert!(work.shown < MAX_SYMBOL_NODES && work.hidden == MAX_SYMBOL_NODES, "an effect moves it onto the page");

        // Inside a group with a shadow or a stroke, and as a key of a blend.
        let shadow = Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true };
        let stroke = |width| vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
        for (what, look, shows) in [
            ("a shadow off the page", Some(vectorcraft_doc::Appearance { effects: vec![shadow], ..Default::default() }), false),
            ("a stroke off the page", Some(stroke(10.0)), false),
            ("a stroke that reaches the page", Some(stroke(200.0)), true),
            ("a blend that reaches the page", None, true),
        ] {
            let mut d = d.clone();
            let holder = d.ancestry(off_page).unwrap()[1];
            let group = d.remove(holder).unwrap();
            let around = if let Some(look) = look {
                Node { appearance: look.into(), ..Node::group(d.alloc_id(), vec![group]) }
            } else {
                let key = black_square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0));
                Node::new(d.alloc_id(), NodeKind::Blend { children: vec![group, Arc::new(key)], spec: Default::default() })
            };
            d.insert(Some(layer), 0, around).unwrap();
            let mut work = LiveClipWork::for_output(Some(page.clone()));
            assert!(outline_text_in_place(&mut d, off_page, &mut work, &|_| false, &|_| {}).unwrap().is_some());
            assert_eq!([work.shown, work.hidden].map(|left| left < MAX_SYMBOL_NODES), [shows, !shows], "{what}");
        }

        // Not enough for both.
        let mut work = LiveClipWork { shown: 2 * one - 1, ..LiveClipWork::for_output(Some(page)) };
        for id in [off_page, on_page] {
            assert!(outline_text_in_place(&mut d, id, &mut work, &|_| false, &|_| {}).unwrap().is_some());
        }
        assert_eq!((work.shown, work.hidden), (one - 1, MAX_SYMBOL_NODES - one));
    }

    #[test]
    fn plain_clipping_live_type_counts_toward_the_object_limit() {
        use vectorcraft_doc::live::{MAX_GENERATED, expanded_group, with_generation_budget};
        use vectorcraft_doc::{CharStyle, MAX_SYMBOL_NODES, TextObject};

        let mut d = Document::new(40.0, 40.0);
        let text = TextObject::point(craft_geom::Point::new(2.0, 15.0), "A", CharStyle::default());
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let squares = [0.0, 20.0].map(|x| Arc::new(black_square(&mut d, Rect::new(x, 20.0, x + 4.0, 24.0))));
        let inner = Node::new(d.alloc_id(), NodeKind::Blend { children: squares.to_vec(), spec: Default::default() });
        let key = Node::group(d.alloc_id(), vec![Arc::new(text), Arc::new(inner)]);
        let live = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(key)], spec: Default::default() });
        // Enough for the outer blend, with nothing left for the blend inside its key.
        let outer_only = expanded_group(&live, None).count();
        let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(live), Arc::new(shown)], clip: true });
        let mut sc = Scratch::new(d, FlattenOptions { strokes_to_outlines: false, ..Default::default() });

        for visible in [true, false] {
            Arc::make_mut(&mut group.children_mut().unwrap()[0]).visible = visible;
            sc.symbol_nodes_left = MAX_SYMBOL_NODES;
            sc.live_refused = false;
            let plain = sc.plain(&group);
            assert!(matches!(plain.children().unwrap()[0].kind, NodeKind::Path { .. }), "the live object becomes its region");
            assert_eq!(plain.children().unwrap()[0].visible, visible);
            assert!(!sc.live_refused && sc.outline_error.is_none());
            assert!(sc.symbol_nodes_left < MAX_SYMBOL_NODES, "evaluating the region spends the shared budget");

            for (left, generated) in [(1, MAX_GENERATED), (MAX_SYMBOL_NODES, outer_only)] {
                sc.symbol_nodes_left = left;
                sc.live_refused = false;
                let limited = with_generation_budget(generated, || sc.plain(&group));
                assert!(sc.live_refused, "budget {left}, generation limit {generated}");
                assert!(holds_live_type(&limited.children().unwrap()[0]), "the live object keeps its type");
                assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), Some(TOO_MANY_LIVE_OBJECTS));
            }
        }

        // Without visible art in the group, the region is not needed. A visible clipping path is
        // evaluated all the same, from the budget of the art that cannot show.
        let mut empty = group.clone();
        Arc::make_mut(&mut empty.children_mut().unwrap()[1]).visible = false;
        for (left, visible) in [(1, false), (MAX_SYMBOL_NODES, false), (1, true), (MAX_SYMBOL_NODES, true)] {
            Arc::make_mut(&mut empty.children_mut().unwrap()[0]).visible = visible;
            sc.symbol_nodes_left = left;
            sc.live_refused = false;
            let plain = sc.plain(&empty);
            assert!(!sc.live_refused && sc.outline_error.is_none(), "a clip group that shows nothing is not refused");
            assert_eq!(sc.symbol_nodes_left, left, "a clip group that shows nothing leaves the budget to the art after it");
            let unused = &plain.children().unwrap()[0];
            assert_eq!(unused.visible, visible);
            assert_eq!(sc.unshown_nodes_left < MAX_SYMBOL_NODES, visible);
            assert!(unused.path_data().is_some_and(|p| p.subpaths.is_empty() != visible), "nothing evaluates it later");
        }

        // A hidden member of an ordinary group that clips gives no region.
        let clip = group.children().unwrap()[0].clone();
        let shown = group.children().unwrap()[1].clone();
        let container = Node::group(sc.doc.alloc_id(), vec![clip.clone(), shown]);
        group.children_mut().unwrap()[0] = Arc::new(container);
        sc.symbol_nodes_left = 1;
        sc.live_refused = false;
        let plain = sc.plain(&group);
        assert!(!sc.live_refused && sc.outline_error.is_none());
        assert_eq!(sc.symbol_nodes_left, 1);
        assert_eq!(plain.children().unwrap()[0].children().unwrap()[0], clip);

        // The hidden clipping path of a nested clip group also supplies geometry.
        group.children_mut().unwrap()[0] = Arc::new(Node::new(sc.doc.alloc_id(), NodeKind::Group { children: vec![clip.clone()], clip: true }));
        sc.plain(&group);
        assert!(sc.live_refused);

        // Only the first child of a hidden nested clip group supplies geometry.
        let frame = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        let expected = effects::clip_outline(&frame);
        let live = Arc::new(Node { visible: true, ..(*clip).clone() });
        let mut nested = Node::new(sc.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(frame), live], clip: true });
        nested.visible = false;
        nested.set_clipping_path(true);
        let id = nested.id;
        group.children_mut().unwrap()[0] = Arc::new(nested);
        sc.symbol_nodes_left = 1;
        sc.live_refused = false;
        sc.outline_error = None;
        let plain = sc.plain(&group);
        let region = &plain.children().unwrap()[0];
        assert!(matches!(region.kind, NodeKind::Path { .. }));
        assert_eq!(effects::clip_outline(region), expected);
        assert_eq!(region.id, id);
        assert!(!region.visible && region.is_clipping_path() && region.appearance.items.is_empty());
        assert_eq!(sc.symbol_nodes_left, 1);
        assert!(!sc.live_refused && sc.outline_error.is_none());
    }

    /// A live clipping path past the limit gives no error when the clip group shows nothing in its
    /// region: its other art is hidden or at 0% opacity, on its own or in a group.
    #[test]
    fn a_refused_live_clip_that_clips_nothing_shown_gives_no_error() {
        use vectorcraft_doc::{CharStyle, MAX_SYMBOL_NODES, TextObject};

        let mut d = Document::new(40.0, 40.0);
        let texts = [2.0, 20.0].map(|x| {
            let text = TextObject::point(craft_geom::Point::new(x, 15.0), "A", CharStyle::default());
            Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))))
        });
        let live = Node::new(d.alloc_id(), NodeKind::Blend { children: texts.to_vec(), spec: Default::default() });
        let hidden = Node { visible: false, ..black_square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0)) };
        let transparent = Node { visible: true, opacity: 0.0, ..hidden.clone() };
        let grouped = Node::group(d.alloc_id(), vec![Arc::new(transparent.clone())]);
        // A hidden clipping path does not draw its fill.
        let clipped = [&hidden, &hidden].map(|n| Arc::new(Node { id: d.alloc_id(), ..n.clone() }));
        let nested = Node::new(d.alloc_id(), NodeKind::Group { children: clipped.to_vec(), clip: true });
        let group = d.alloc_id();
        let mut sc = Scratch::new(d, FlattenOptions { strokes_to_outlines: false, ..Default::default() });
        // A shadow has nothing to draw under hidden art.
        let shadow = Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true };
        let cases = [
            (&hidden, true, vec![]),
            (&hidden, true, vec![shadow.clone()]),
            (&hidden, false, vec![shadow]),
            (&transparent, true, vec![]),
            (&transparent, false, vec![]),
            (&grouped, true, vec![]),
            (&grouped, false, vec![]),
            (&nested, true, vec![]),
            (&nested, false, vec![]),
        ];
        // The clipping path below the art, then on top of it.
        for (clip_at, (art, visible, effects)) in [0, 1].into_iter().flat_map(|at| cases.iter().map(move |case| (at, case.clone()))) {
            let mut clip = Node { visible, ..live.clone() };
            clip.set_clipping_path(true);
            let mut children = vec![Arc::new(art.clone())];
            children.insert(clip_at, Arc::new(clip));
            let mut n = Node::new(group, NodeKind::Group { children, clip: true });
            n.appearance.effects = effects;
            (sc.symbol_nodes_left, sc.unshown_nodes_left) = (MAX_SYMBOL_NODES, 1);
            let plain = sc.plain(&n);
            assert!(!sc.live_refused && sc.outline_error.is_none());
            assert_eq!(sc.symbol_nodes_left, MAX_SYMBOL_NODES, "it takes nothing from the art that shows");
            assert_eq!((plain.children().unwrap().len(), plain.clipping_path_index()), (2, Some(clip_at)));
            let (clip, art) = (&plain.children().unwrap()[clip_at], &plain.children().unwrap()[1 - clip_at]);
            assert_eq!(clip.visible, visible);
            let region = clip.path_data().expect("nothing evaluates the live object later").bounds();
            assert_eq!(region, reach(art), "the art stays inside its clipping path");
        }
    }

    /// Art that cannot show, for its 0% opacity or because it is off the page, takes from a budget of
    /// its own, its clipping paths included, and past that budget it gives no error.
    #[test]
    fn art_that_cannot_show_leaves_the_object_limit_to_the_rest() {
        use vectorcraft_doc::MAX_SYMBOL_NODES;

        let mut d = Document::new(40.0, 40.0);
        let page = [Rect::new(0.0, 0.0, 40.0, 40.0)];
        let blend = |d: &mut Document, x: f64| {
            let keys = [x, x + 20.0].map(|x| Arc::new(black_square(d, Rect::new(x, 0.0, x + 20.0, 40.0))));
            Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() })
        };
        for visible in [true, false] {
            let clipped = |d: &mut Document, x: f64| {
                let clip = Node { visible, ..blend(d, x) };
                let art = black_square(d, Rect::new(x, 0.0, x + 40.0, 40.0));
                Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })
            };
            let shown = clipped(&mut d, 0.0);
            let transparent = Node { opacity: 0.0, ..shown.clone() };
            let around = Node { opacity: 0.0, ..Node::group(d.alloc_id(), vec![Arc::new(shown.clone())]) };
            let knocks_out = Node { knockout: Knockout::On, ..Node::group(d.alloc_id(), vec![Arc::new(transparent.clone())]) };
            let mut clips_transparent = shown.clone();
            Arc::make_mut(&mut clips_transparent.children_mut().unwrap()[1]).opacity = 0.0;
            let clips_what_knocks_out = Node { knockout: Knockout::On, ..clips_transparent.clone() };
            let off_page = clipped(&mut d, 100.0);
            let on_page = black_square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0));
            let partly = Node::group(d.alloc_id(), vec![Arc::new(on_page), Arc::new(off_page.clone())]);
            let moved = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": -100}), visible: true };
            let mut brought_in = partly.clone();
            brought_in.appearance.effects.push(moved);
            let cases = [
                ("shown", shown, true),
                ("at 0% opacity", transparent, false),
                ("in a group at 0% opacity", around, false),
                ("at 0% opacity in a knockout group", knocks_out, true),
                ("around art at 0% opacity", clips_transparent, false),
                ("around art at 0% opacity in a knockout clip group", clips_what_knocks_out, true),
                ("off the page", off_page, false),
                ("off the page in an object that is on it", partly, false),
                ("moved onto the page", brought_in, true),
                ("a blend off the page", blend(&mut d, 100.0), false),
            ];
            for (what, n, shows) in cases {
                let output = Some(OutlineOutput::new(page.as_slice(), &d, n.id));
                let mut sc = Scratch::new(d.clone(), Default::default());
                sc.plain_in(&n, output);
                let spent = [sc.symbol_nodes_left, sc.unshown_nodes_left].map(|left| left < MAX_SYMBOL_NODES);
                assert_eq!(spent, [shows, !shows], "{what}, visible clipping path: {visible}");

                (sc.symbol_nodes_left, sc.unshown_nodes_left) = (0, 0);
                sc.plain_in(&n, output);
                assert_eq!((sc.live_refused, sc.outline_error.is_some()), (shows, shows), "{what}, visible clipping path: {visible}");
            }
        }
    }

    /// An instance or blend in an object that shows takes from the budget of its own for art that cannot
    /// show when a clipping path hides it or it is off the page, where the moves of the groups around it
    /// leave it. One in a group with a fill, which paints in the shapes of its members, counts as shown.
    #[test]
    fn hidden_members_of_shown_art_leave_the_object_limit_to_the_rest() {
        use vectorcraft_doc::{MAX_SYMBOL_NODES, Symbol};

        let mut d = Document::new(40.0, 40.0);
        let page = [Rect::new(0.0, 0.0, 40.0, 40.0)];
        let squares = (0..3).map(|_| Arc::new(black_square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0)))).collect();
        let many = Node::group(d.alloc_id(), squares);
        d.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
        let at =
            |d: &mut Document, x: f64| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Many".into(), xf: Affine::translate((x, 0.0)) });
        let beside = |d: &mut Document, n: Node| {
            let square = black_square(d, Rect::new(0.0, 0.0, 20.0, 20.0));
            Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(n)])
        };
        let clipped = |d: &mut Document, n: Node| {
            let clip = black_square(d, Rect::new(0.0, 0.0, 20.0, 20.0));
            Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(n)], clip: true })
        };
        let moved = |mut n: Node| {
            let params = serde_json::json!({"moveH": -100});
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
            n
        };
        let (near, far) = (at(&mut d, 0.0), at(&mut d, 100.0));
        let keys = [100.0, 120.0].map(|x| Arc::new(black_square(&mut d, Rect::new(x, 0.0, x + 20.0, 40.0))));
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
        let far_group = beside(&mut d, far.clone());
        let mut filled = far_group.clone();
        filled.appearance = black_square(&mut d, Rect::ZERO).appearance;
        let cases = [
            ("an instance in its clipping path", clipped(&mut d, near), false, true, true),
            ("an instance outside its clipping path", clipped(&mut d, far.clone()), false, false, false),
            ("a group outside its clipping path", clipped(&mut d, far_group.clone()), false, false, false),
            ("a group moved into its clipping path", clipped(&mut d, moved(far_group.clone())), false, true, true),
            ("an instance off the page", far_group.clone(), true, false, false),
            ("an instance moved onto the page", moved(far_group), true, true, true),
            ("a blend off the page", beside(&mut d, blend), true, false, false),
            ("an instance off the page in a group with a fill", filled, true, true, false),
        ];
        for (what, n, paged, shared, refused) in cases {
            let output = Some(OutlineOutput::new(paged.then_some(page.as_slice()), &d, n.id));
            let mut sc = Scratch::new(d.clone(), Default::default());
            sc.plain_in(&n, output);
            let spent = [sc.symbol_nodes_left, sc.unshown_nodes_left].map(|left| left < MAX_SYMBOL_NODES);
            assert_eq!(spent, [shared, !shared], "{what}");

            (sc.symbol_nodes_left, sc.unshown_nodes_left) = (0, 0);
            sc.plain_in(&n, output);
            assert_eq!((sc.live_refused, sc.outline_error.is_some()), (refused, refused), "{what}");
        }
    }

    /// Preparing the patterns of a document leaves the object limit as it was for the art converted later.
    #[test]
    fn prepared_patterns_give_back_what_they_take_from_the_object_limit() {
        use vectorcraft_doc::{PatternDef, Symbol};

        let mut d = Document::new(40.0, 40.0);
        let square = black_square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0));
        d.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(square), dynamic: false });
        let tiles = [instance(&mut d, "Dot"), instance(&mut d, "Dot")];
        d.patterns = tiles.map(|n| PatternDef::new(&format!("Tile {}", n.id.0), vec![Arc::new(n)])).to_vec();
        let mut sc = Scratch::new(d, Default::default());
        sc.symbol_nodes_left = 100;

        sc.prepare_patterns();

        assert_eq!(sc.symbol_nodes_left, 100);
        let instances = sc.doc.patterns.iter().flat_map(|p| &p.art).filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
        assert_eq!(instances, 0, "the tiles hold the art of their symbol");
    }

    #[test]
    fn plain_envelopes_preserve_compound_clipping_paths() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::live::EnvelopeOptions;

        let shapes = [false, true].map(|distort_appearance| {
            let mut d = Document::new(40.0, 40.0);
            let outer = black_square(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0));
            let inner = black_square(&mut d, Rect::new(-5.0, -5.0, 5.0, 5.0));
            let mut clip =
                Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(inner)], rule: craft_geom::FillRule::EvenOdd });
            clip.appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
            let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
            let envelope = arched(&mut d, vec![group], EnvelopeOptions { distort_appearance, ..Default::default() });
            let plain = Scratch::new(d, Default::default()).plain(&envelope);
            // With Distort Appearance the bent stroke is art of its own, over the clip group.
            let mut group = &plain.children().unwrap()[1];
            assert_ne!(group.clips(), distort_appearance);
            if distort_appearance {
                assert_eq!(group.children().unwrap().len(), 2);
                group = &group.children().unwrap()[0];
            }
            assert!(group.clips());
            let (region, rule) = effects::clip_outline(&group.children().unwrap()[0]).unwrap();
            assert_eq!(rule, craft_geom::FillRule::EvenOdd);
            region
        });
        use craft_geom::Shape as _;
        let [plain, with_stroke] = shapes.map(|region| {
            let r = region.bounding_box();
            [r.x0, r.y0, r.x1, r.y1, region.area()]
        });
        assert!(plain[4].abs() > 1.0);
        assert!(plain.iter().zip(with_stroke).all(|(a, b)| (a - b).abs() < 1e-6), "strokes do not change the region: {plain:?} {with_stroke:?}");
    }

    /// A contour of a compound clipping path stays a path, whatever effects its own fill has: a
    /// group in its place would drop out of the region.
    #[test]
    fn plain_envelopes_keep_the_contours_of_a_compound_clipping_path() {
        use vectorcraft_doc::live::EnvelopeOptions;

        let shapes = [false, true].map(|with_effect| {
            let mut d = Document::new(40.0, 40.0);
            let outer = black_square(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0));
            let mut inner = black_square(&mut d, Rect::new(-5.0, -5.0, 5.0, 5.0));
            if with_effect {
                let effect = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2.0}), visible: true };
                inner.appearance.items[0].effects_mut().push(effect);
            }
            let clip =
                Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(inner)], rule: craft_geom::FillRule::EvenOdd });
            let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
            let envelope = arched(&mut d, vec![group], EnvelopeOptions { distort_appearance: true, ..Default::default() });
            let plain = Scratch::new(d, Default::default()).plain(&envelope);
            let clip = &plain.children().unwrap()[1].children().unwrap()[0];
            assert!(clip.children().unwrap().iter().all(|c| matches!(c.kind, NodeKind::Path { .. })), "with an effect: {with_effect}");
            drawn_paths(clip)
        });
        assert_eq!(shapes[0].len(), 2);
        assert_eq!(shapes[0], shapes[1], "an effect on a contour's own fill does not reshape the region");
    }

    /// The art of a disabled mask does not show, so flattening generates nothing for it.
    #[test]
    fn plain_envelopes_leave_the_live_art_of_disabled_masks_alone() {
        for disabled in [false, true] {
            let mut d = Document::new(40.0, 40.0);
            let square = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
            let live = arched(&mut d, vec![square.clone()], Default::default());
            let mut masked = square;
            let mask = vectorcraft_doc::OpacityMask::new(live, true);
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask { disabled, ..mask }));
            let envelope = arched(&mut d, vec![masked], Default::default());

            let plain = Scratch::new(d, Default::default()).plain(&envelope);

            let mask = plain.children().unwrap()[1].extras().mask.as_ref().unwrap();
            assert_eq!(matches!(mask.art.kind, NodeKind::Envelope { .. }), disabled, "disabled: {disabled}");
        }
    }

    /// A hidden clipping path that an envelope bends still gives its region. It paints nothing, so
    /// flattening generates nothing for its opacity mask, also when the clipping path is live.
    #[test]
    fn plain_envelopes_leave_the_live_art_in_the_masks_of_hidden_clipping_paths_alone() {
        for (live, visible) in [(false, true), (false, false), (true, true), (true, false)] {
            let mut d = Document::new(40.0, 40.0);
            let square = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
            let in_mask = arched(&mut d, vec![square.clone()], Default::default());
            let mut clip = square;
            clip.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(in_mask, true)));
            if live {
                clip = arched(&mut d, vec![clip], Default::default());
            }
            let straight = drawn_paths(&clip);
            clip.visible = visible;
            let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
            let envelope = arched(&mut d, vec![group], Default::default());

            let plain = Scratch::new(d, Default::default()).plain(&envelope);

            let clip = &plain.children().unwrap()[1].children().unwrap()[0];
            let mut envelopes = 0;
            vectorcraft_doc::swatches::walk_with_masks(clip, &mut |n| envelopes += usize::from(matches!(n.kind, NodeKind::Envelope { .. })));
            assert_eq!(envelopes, usize::from(!visible), "a live clipping path: {live}, visible: {visible}");
            let bent = drawn_paths(clip);
            assert_eq!(bent.len(), straight.len());
            assert!(bent.iter().zip(&straight).all(|(a, b)| a != b), "the clipping path bends, live: {live}, visible: {visible}");
        }
    }

    #[test]
    fn plain_envelopes_preserve_unpainted_compound_clipping_effects() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::live::EnvelopeOptions;

        let shapes = [(false, true), (true, true), (true, false)].map(|(with_effect, visible)| {
            let mut d = Document::new(40.0, 40.0);
            let outer = black_square(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0));
            let inner = black_square(&mut d, Rect::new(-5.0, -5.0, 5.0, 5.0));
            let mut clip =
                Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(outer), Arc::new(inner)], rule: craft_geom::FillRule::EvenOdd });
            clip.appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 0.0).into();
            clip.visible = visible;
            if with_effect {
                clip.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "path.offsetPath".into(),
                    params: serde_json::json!({"offset": 2.0}),
                    visible: true,
                });
            }
            let shown = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true });
            let envelope = arched(&mut d, vec![group], EnvelopeOptions { distort_appearance: true, ..Default::default() });
            let plain = Scratch::new(d, Default::default()).plain(&envelope);
            drawn_paths(&plain.children().unwrap()[1].children().unwrap()[0])
        });
        assert!(!shapes[1].is_empty(), "the unpainted clipping path keeps its geometry");
        assert_ne!(shapes[0], shapes[1], "the geometry effect reshapes the clipping path");
        assert_eq!(shapes[1], shapes[2], "hiding the clipping path preserves its geometry");
    }

    /// A document with two spot inks and an envelope with Distort Appearance, which bends a stroke with both along a
    /// gradient across it and with `effects`. The document doesn't hold the envelope.
    fn inked_envelope(effects: Vec<Effect>) -> (Document, Node) {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
        use vectorcraft_doc::{Appearance, StrokeGradientMode, live::EnvelopeOptions};

        let mut d = Document::new(40.0, 40.0);
        let stops = ["Red Ink", "Blue Ink"]
            .into_iter()
            .zip([Color::rgb(0.8, 0.1, 0.2), Color::rgb(0.1, 0.2, 0.8)])
            .enumerate()
            .map(|(i, (name, color))| {
                let swatch = Some(name.into());
                d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
                GradientStop { swatch, ..GradientStop::new(i as f32, color) }
            })
            .collect();
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let mut stroked = black_square(&mut d, Rect::new(-10.0, -10.0, 0.0, 0.0));
        let mut look = Appearance::basic(Paint::None, paint, 4.0);
        look.stroke_mut().unwrap().gradient_mode = StrokeGradientMode::Across;
        look.effects = effects;
        stroked.appearance = look.into();
        let envelope = arched(&mut d, vec![stroked], EnvelopeOptions { distort_appearance: true, ..Default::default() });
        (d, envelope)
    }

    /// An envelope whose contents have an effect is baked before the flattener looks at it, and the inks that its
    /// gradient stroke loses there give the note too, on the pages where the envelope shows.
    #[test]
    fn baked_envelopes_report_the_inks_lost_in_a_stroke_on_the_pages() {
        for effects in [vec![], vec![Effect { id: "path.offsetPath".into(), params: Default::default(), visible: true }]] {
            let baked = !effects.is_empty();
            let (mut d, envelope) = inked_envelope(effects);
            assert!(!baked || effects::needs_bake(&envelope));
            let below = black_square(&mut d, Rect::new(-20.0, -20.0, 20.0, 20.0));
            let layer = d.layers[0].id;
            for n in [below, Node { opacity: 0.5, ..envelope }] {
                d.insert(Some(layer), usize::MAX, n).unwrap();
            }
            for (x, shows) in [(-100.0, true), (500.0, false)] {
                let page = [Rect::new(x, -100.0, x + 200.0, 100.0)];
                let (flat, notes) = crate::flatten_document_noting_undecoded(&d, &FlattenOptions::default(), Some(&page), None).unwrap();
                assert!(flat.is_some());
                assert_eq!((notes.stroke_inks_lost, notes.stroke_inks_anywhere), (shows, true), "baked: {baked}, page at {x}");
            }
        }
    }

    /// Flattening an envelope reports the spot links lost when Distort Appearance bakes its gradient stroke.
    #[test]
    fn plain_envelopes_report_the_inks_lost_in_a_baked_stroke() {
        let (d, envelope) = inked_envelope(vec![]);
        let mut sc = Scratch::new(d, Default::default());
        let (plain, inks) = noting_inks(|| sc.plain(&envelope));
        let mut meshes = 0;
        plain.walk(&mut |n| meshes += usize::from(matches!(n.kind, NodeKind::Mesh(_))));
        assert!(meshes > 0, "the stroke was baked into meshes");
        assert!(inks.lost);
    }

    #[test]
    fn plain_envelopes_bend_strokes_and_pattern_tiles_with_the_art() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::live::EnvelopeOptions;
        use vectorcraft_doc::{Appearance, PatternDef};

        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let mut d = Document::new(40.0, 40.0);
        let tile = black_square(&mut d, Rect::new(0.0, 0.0, 4.0, 4.0));
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let mut stroked = black_square(&mut d, Rect::new(-10.0, -10.0, 0.0, 0.0));
        stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
        let mut tiled = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
        tiled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        // Only the fill, as a clipping path's fills are drawn.
        tiled.appearance.items.truncate(1);
        let over_clips = [(&tiled, &stroked), (&stroked, &tiled)].map(|(clip, shown)| {
            let mut clip = clip.clone();
            clip.set_clipping_path(true);
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown.clone())], clip: true });
            arched(&mut d, vec![group], options)
        });
        let envelope = arched(&mut d, vec![stroked, tiled], options);
        let canvas = effects::try_live_outlines(|| effects::expanded_live_group_for_drawing(Some(&d), &envelope)).unwrap();

        let mut sc = Scratch::new(d, Default::default());
        let plain = sc.plain(&envelope);

        assert_eq!(drawn_paths(&plain), drawn_paths(&canvas), "the strokes and tiles have the shapes the canvas draws");
        plain.walk(&mut |n| {
            let pattern = n.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Pattern { .. }));
            assert!(!pattern, "the bent tiles replace the pattern fill");
        });
        let [_, stroked, tiled] = plain.children().unwrap().as_slice() else { panic!("the frame, the stroke and the tiles: {plain:?}") };

        // A clipping path's tiles bend behind the art it clips, and its stroke bends over the clip.
        let [over_tiled, over_stroked] = over_clips.map(|over_clip| sc.plain(&over_clip).children().unwrap()[1].clone());
        assert!(over_tiled.clips());
        let [region, fill, shown] = over_tiled.children().unwrap().as_slice() else { panic!("the region, the tiles and the art: {over_tiled:?}") };
        assert!(region.is_clipping_path() && !effects::clip_paints(region));
        assert_eq!(drawn_paths(fill), drawn_paths(tiled));
        assert_eq!(drawn_paths(shown), drawn_paths(stroked));
        let [inner, stroke] = over_stroked.children().unwrap().as_slice() else { panic!("the clip group and the stroke: {over_stroked:?}") };
        assert!(inner.clips() && !effects::clip_paints(&inner.children().unwrap()[0]));
        assert_eq!(drawn_paths(stroke), drawn_paths(stroked));
    }

    /// The effect of a group in an envelope with Distort Appearance moves the art before the envelope
    /// bends it, as on the canvas.
    #[test]
    fn plain_envelopes_bend_the_effects_of_groups_with_the_art() {
        use vectorcraft_doc::live::EnvelopeOptions;

        let mut d = Document::new(40.0, 40.0);
        let square = black_square(&mut d, Rect::new(2.0, 2.0, 10.0, 10.0));
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(square)]);
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let unmoved = arched(&mut d, vec![group.clone()], options);
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 6.0}), visible: true };
        group.appearance.effects.push(effect);
        let envelope = arched(&mut d, vec![group], options);
        let canvas = effects::try_live_outlines(|| effects::expanded_live_group_for_drawing(Some(&d), &envelope)).unwrap();

        let mut sc = Scratch::new(d, Default::default());
        let plain = sc.plain(&envelope);

        assert_eq!(drawn_paths(&plain), drawn_paths(&canvas), "the canvas draws the same paths");
        assert_ne!(drawn_paths(&plain), drawn_paths(&sc.plain(&unmoved)), "the effect is in the paths");
        plain.walk(&mut |n| assert!(n.appearance.effects.is_empty(), "no effect is left to apply again"));
    }

    #[test]
    fn plain_envelopes_report_a_symbol_stroke_too_complex_to_outline() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::live::EnvelopeOptions;
        use vectorcraft_doc::{Appearance, WidthProfile};

        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let mut d = Document::new(40.0, 40.0);
        let mut path = craft_geom::BezPath::new();
        for _ in 0..2048 {
            path.move_to((2.0, 2.0));
            path.line_to((3.0, 2.0));
            path.line_to((3.0, 3.0));
        }
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
        look.stroke_mut().unwrap().profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        let art = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&path), look);
        let [straight] = drawn_paths(&art).try_into().unwrap();
        d.symbols.push(vectorcraft_doc::Symbol { name: "Dense".into(), art: Arc::new(art), dynamic: false });
        let mut placed = instance(&mut d, "Dense");
        let second = instance(&mut d, "Dense");
        let envelope = arched(&mut d, vec![placed.clone(), second], options);
        let mut stroked = black_square(&mut d, Rect::new(-10.0, -10.0, 0.0, 0.0));
        stroked.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
        let alone = arched(&mut d, vec![stroked.clone()], options);
        placed.opacity = 0.0;
        let beside = arched(&mut d, vec![placed, stroked], options);
        let mut sc = Scratch::new(d, FlattenOptions { strokes_to_outlines: false, ..Default::default() });
        let want = drawn_paths(&sc.plain(&alone));
        let paths = drawn_paths(&sc.plain(&beside));
        assert_eq!(paths.last(), want.last(), "a transparent stroke that fails leaves the other strokes bent with the art");
        assert!(sc.outline_error.is_none(), "a transparent stroke is not reported");

        let next_id = sc.doc.peek_next_id();
        let plain = sc.plain(&envelope);

        assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), Some(crate::outline::OUTLINE_TOO_COMPLEX));
        let paths = drawn_paths(&plain);
        assert!(paths.len() == 3 && paths[1] != straight && paths[2] != straight, "both stroked paths bend");
        let mut ids = BTreeSet::new();
        plain.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) && n.id.0 >= next_id {
                ids.insert(n.id);
            }
        });
        assert_eq!(ids.len(), 2, "each failed instance has its own fresh id");
        assert!(ids.iter().all(|id| id.0 < sc.doc.peek_next_id()));

        let nested = arched(&mut sc.doc, vec![envelope], options);
        sc.plain(&nested);
        assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), Some(crate::outline::OUTLINE_TOO_COMPLEX));

        for disabled in [false, true] {
            let mut masked = black_square(&mut sc.doc, Rect::new(2.0, 2.0, 10.0, 10.0));
            let mask = vectorcraft_doc::OpacityMask::new((*sc.doc.symbols[0].art).clone(), true);
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask { disabled, ..mask }));
            let shown = black_square(&mut sc.doc, Rect::new(2.0, 2.0, 10.0, 10.0));
            let clip = |d: &mut Document, path: &Node| {
                Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(path.clone()), Arc::new(shown.clone())], clip: true })
            };
            let clipping = clip(&mut sc.doc, &masked);
            // An effect on its fill turns the clipping path into a group of pieces.
            let mut offset = masked.clone();
            let effect = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 1.0}), visible: true };
            offset.appearance.items[0].effects_mut().push(effect);
            let pieces = clip(&mut sc.doc, &offset);
            for (what, art) in [("a path", masked), ("a clipping path", clipping), ("a clipping path in pieces", pieces)] {
                let over_mask = arched(&mut sc.doc, vec![art], options);
                sc.plain(&over_mask);
                let want = (!disabled).then_some(crate::outline::OUTLINE_TOO_COMPLEX);
                assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), want, "the linked mask of {what}, disabled: {disabled}");
            }

            // The geometry effect of a group moves the envelope in a member's linked mask, whose
            // stroke counts only when the mask shows.
            for visible in [true, false] {
                let dense = (*sc.doc.symbols[0].art).clone();
                let bent = arched(&mut sc.doc, vec![dense], options);
                let mut masked = black_square(&mut sc.doc, Rect::new(2.0, 2.0, 10.0, 10.0));
                let mask = vectorcraft_doc::OpacityMask::new(bent, true);
                masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask { disabled, ..mask }));
                masked.visible = visible;
                let mut group = Node::group(sc.doc.alloc_id(), vec![Arc::new(shown.clone()), Arc::new(masked)]);
                let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 6.0}), visible: true };
                group.appearance.effects.push(effect);
                let over_group = arched(&mut sc.doc, vec![group], options);
                sc.plain(&over_group);
                let want = (visible && !disabled).then_some(crate::outline::OUTLINE_TOO_COMPLEX);
                let error = sc.outline_error.take().map(|e| e.to_string());
                assert_eq!(error.as_deref(), want, "the linked mask of a group's member, disabled: {disabled}, visible: {visible}");
            }
        }

        let art = Arc::make_mut(&mut sc.doc.symbols[0].art);
        art.appearance.stroke_mut().unwrap().paint = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let placed = instance(&mut sc.doc, "Dense");
        let envelope = arched(&mut sc.doc, vec![placed], EnvelopeOptions { distort_linear_gradients: true, ..options });
        sc.plain(&envelope);
        assert_eq!(sc.outline_error.take().map(|e| e.to_string()).as_deref(), Some(crate::outline::OUTLINE_TOO_COMPLEX));
    }

    /// A stroke too complex to outline leaves the effect of the group that holds it unbaked, so the
    /// other art in the group is out of place as well: a region that holds only that art reports it.
    /// Without an effect on the group, only the region with the stroke does.
    #[test]
    fn plain_envelopes_report_a_group_that_could_not_be_baked_wherever_it_paints() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::live::EnvelopeOptions;

        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        // The stroke is at the left end of the envelope's art and a square at its right end.
        let halves = [Rect::new(-1000.0, -1000.0, 95.0, 1000.0), Rect::new(95.0, -1000.0, 1000.0, 1000.0)];
        for moves in [false, true] {
            let mut d = Document::new(400.0, 400.0);
            let mut path = craft_geom::BezPath::new();
            for _ in 0..2048 {
                path.move_to((2.0, 2.0));
                path.line_to((3.0, 2.0));
                path.line_to((3.0, 3.0));
            }
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0);
            look.stroke_mut().unwrap().profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
            let dense = Node::path(d.alloc_id(), PathData::from_bezpath(&path), look);
            let inner = arched(&mut d, vec![dense], options);
            let far = black_square(&mut d, Rect::new(200.0, 2.0, 210.0, 10.0));
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(inner), Arc::new(far)]);
            if moves {
                group.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 6.0}), visible: true });
            }
            let envelope = arched(&mut d, vec![group], options);
            let source = d.clone();
            let mut sc = Scratch::new(d, Default::default());
            for (region, reports) in halves.iter().zip([true, moves]) {
                sc.plain_in(&envelope, Some(OutlineOutput::new(std::slice::from_ref(region), &source, envelope.id)));
                let error = sc.outline_error.take().map(|e| e.to_string());
                let want = reports.then_some(crate::outline::OUTLINE_TOO_COMPLEX);
                assert_eq!(error.as_deref(), want, "an effect on the group: {moves}, in {region:?}");
            }
        }
    }

    #[test]
    fn masks_report_only_the_failed_strokes_that_their_clip_groups_show() {
        let mut sc = Scratch::new(Document::new(40.0, 40.0), Default::default());
        let failed = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        sc.failed_bakes = BTreeSet::from([failed.id]);
        for (region, shows) in [(Rect::new(5.0, 5.0, 30.0, 30.0), true), (Rect::new(20.0, 20.0, 30.0, 30.0), false)] {
            let region = black_square(&mut sc.doc, region);
            let clip = Node::new(sc.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(region), Arc::new(failed.clone())], clip: true });
            let mut masked = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(clip, true)));
            assert_eq!(!sc.failed_mask_bounds(&masked).is_empty(), shows);
        }

        // At 0% opacity the stroke shows only where a knockout group removes the art below it.
        for (knockout, shows) in [(Knockout::Off, false), (Knockout::On, true)] {
            let stroke = Node { opacity: 0.0, ..failed.clone() };
            let group = Node { knockout, ..Node::group(sc.doc.alloc_id(), vec![Arc::new(stroke)]) };
            let mut masked = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
            assert_eq!(!sc.failed_mask_bounds(&masked).is_empty(), shows, "{knockout:?}");
        }

        // The mask of an object at 0% opacity does not show, not even in a knockout group, but
        // outlining every stroke needs its strokes.
        for (opacity, outlines, counts) in [(1.0, false, true), (0.0, false, false), (0.0, true, true)] {
            sc.o.strokes_to_outlines = outlines;
            let mut masked = Node { opacity, ..black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0)) };
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(failed.clone(), true)));
            assert_eq!(!sc.failed_mask_bounds(&masked).is_empty(), counts, "a mask at opacity {opacity}, outlining every stroke: {outlines}");
        }
        sc.o.strokes_to_outlines = false;

        // A mask draws its root also when that is hidden, but not the hidden objects in it.
        let hidden = Node { visible: false, ..failed.clone() };
        let group = Node::group(sc.doc.alloc_id(), vec![Arc::new(hidden.clone())]);
        for (what, root, shows) in [("the root", hidden, true), ("in the root", group, false)] {
            let mut masked = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(root, true)));
            assert_eq!(!sc.failed_mask_bounds(&masked).is_empty(), shows, "hidden art: {what}");
        }

        // The mask of a path without paint and effects shows nothing.
        let mut masked = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(failed.clone(), true)));
        assert!(!sc.failed_mask_bounds(&masked).is_empty());
        let mut row = vectorcraft_doc::StrokeLayer::new(vectorcraft_color::Paint::solid(Color::BLACK), 0.0);
        row.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params: Default::default(), visible: true });
        masked.appearance.items = vec![vectorcraft_doc::AppearanceItem::Stroke(row)];
        assert!(!sc.failed_mask_bounds(&masked).is_empty(), "an effect on a stroke without weight can paint");
        masked.appearance.items.clear();
        assert!(sc.failed_mask_bounds(&masked).is_empty(), "a path that paints nothing");

        // The mask of a clipping path shows only when the path paints something.
        for paints in [true, false] {
            let mut clip = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
            clip.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(failed.clone(), true)));
            if !paints {
                clip.appearance.items.clear();
            }
            let art = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
            let group = Node::new(sc.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            let mut masked = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
            assert_eq!(!sc.failed_mask_bounds(&masked).is_empty(), paints, "a clipping path that paints: {paints}");
        }
    }

    /// A Pathfinder effect in a mask takes the failed stroke that a clip group in it hides, so the stroke
    /// counts where the group with the effect paints. A hidden stroke does not count.
    #[test]
    fn masks_report_a_failed_stroke_that_a_clip_hides_in_a_pathfinder_group() {
        for (pathfinder, visible, shows) in [(true, true, true), (false, true, false), (true, false, false)] {
            let mut sc = Scratch::new(Document::new(40.0, 40.0), Default::default());
            let failed = Node { visible, ..black_square(&mut sc.doc, Rect::new(0.0, 0.0, 10.0, 10.0)) };
            sc.failed_bakes = BTreeSet::from([failed.id]);
            let region = black_square(&mut sc.doc, Rect::new(20.0, 20.0, 30.0, 30.0));
            let clip = Node::new(sc.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(region), Arc::new(failed)], clip: true });
            let beside = black_square(&mut sc.doc, Rect::new(5.0, 5.0, 15.0, 15.0));
            let mut group = Node::group(sc.doc.alloc_id(), vec![Arc::new(clip), Arc::new(beside)]);
            if pathfinder {
                group.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
            }
            let mut masked = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
            assert_eq!(!sc.failed_mask_bounds(&masked).is_empty(), shows, "Pathfinder {pathfinder}, visible {visible}");
        }
    }

    /// Looking for a failed stroke reads each object once, also where every level of nested masks has
    /// a Pathfinder group in which nothing failed shows.
    #[test]
    fn nested_masks_with_pathfinder_groups_are_read_once() {
        const LEVELS: usize = 10;
        let mut sc = Scratch::new(Document::new(40.0, 40.0), Default::default());
        let failed = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        sc.failed_bakes = BTreeSet::from([failed.id]);
        let region = black_square(&mut sc.doc, Rect::new(20.0, 20.0, 30.0, 30.0));
        let mut art = Node::new(sc.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(region), Arc::new(failed)], clip: true });
        for _ in 0..LEVELS {
            let mut masked = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 30.0, 30.0));
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            art = Node::group(sc.doc.alloc_id(), vec![Arc::new(masked)]);
            art.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        }

        FAILED_BAKE_VISITS.with(|count| count.set(0));
        assert!(sc.failed_bake_bounds(&art, false).is_empty(), "the clip group hides the stroke");

        // The innermost clip group with its two members, then a group and its member at each level.
        assert_eq!(FAILED_BAKE_VISITS.with(|count| count.get()), 3 + 2 * LEVELS);
    }

    /// A failed stroke in an opacity mask is reported where it shows through the object, not
    /// wherever the object paints.
    #[test]
    fn masks_report_failed_strokes_only_on_the_pages_that_show_them() {
        let mut sc = Scratch::new(Document::new(200.0, 40.0), Default::default());
        let failed = black_square(&mut sc.doc, Rect::new(120.0, 0.0, 130.0, 10.0));
        sc.failed_bakes = BTreeSet::from([failed.id]);
        let mut masked = |r: Rect| {
            let mut n = black_square(&mut sc.doc, r);
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(failed.clone(), true)));
            n
        };
        let (wide, away) = (masked(Rect::new(0.0, 0.0, 200.0, 40.0)), masked(Rect::new(0.0, 0.0, 80.0, 40.0)));
        let shown = black_square(&mut sc.doc, Rect::new(0.0, 0.0, 200.0, 40.0));
        let clip = Node::new(sc.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(wide.clone()), Arc::new(shown)], clip: true });
        let source = sc.doc.clone();
        let pages = [Rect::new(0.0, 0.0, 100.0, 40.0), Rect::new(100.0, 0.0, 200.0, 40.0)];

        for (what, n) in [("a path", &wide), ("a clipping path", &clip)] {
            for (page, region) in pages.iter().enumerate() {
                sc.plain_in(n, Some(OutlineOutput::new(std::slice::from_ref(region), &source, n.id)));
                assert_eq!(sc.outline_error.take().is_some(), page == 1, "the mask of {what} on page {page}");
            }
        }
        sc.plain_in(&away, None);
        assert!(sc.outline_error.is_none(), "the stroke is outside the object it masks");
    }

    #[test]
    fn image_alpha_classifies_accumulated_and_new_pixels_only_once() {
        let mut d = Document::new(10.0, 10.0);
        let mut o = FlattenOptions { no_transparency: Some(BTreeSet::from(["existing".into()])), ..Default::default() };
        let mut alpha = ImageAlpha::default();
        let mut calls = std::collections::BTreeMap::new();
        for a in [255, 128, 255, 64, 255, 0] {
            let key = format!("image-{}", d.images.len());
            let img = craft_image_codecs::Image::from_raw(
                1,
                1,
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U8,
                vec![d.images.len() as u8, 30, 30, a],
            )
            .unwrap();
            let blob = ImageBlob::png(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap());
            d.images.insert(key.clone(), blob);
            // Repeated placements reuse these resources; later effects add more image keys.
            for repeat in 0..3 {
                let scanned = alpha.scanned;
                alpha.extend(&d, &mut o, |b| {
                    *calls.entry(b.content_key()).or_insert(0) += 1;
                    see_through(b)
                });
                if repeat > 0 {
                    assert_eq!(alpha.scanned, scanned, "unchanged resources need no key lookups");
                }
            }
            assert_eq!(o.no_transparency.as_ref().unwrap().contains(&key), a < 255);
        }
        assert!(o.no_transparency.as_ref().unwrap().contains("existing"));
        assert!(!calls.is_empty());
        assert_eq!(calls.len(), d.images.len());
        assert!(calls.values().all(|n| *n == 1), "reused opaque and translucent pixels must not be decoded again: {calls:?}");
        // An unreadable image is remembered too, without claiming it has transparent pixels.
        d.images.insert("broken".into(), ImageBlob::png(vec![0, 1, 2]));
        let mut failed_reads = 0;
        for _ in 0..3 {
            alpha.extend(&d, &mut o, |b| {
                failed_reads += 1;
                see_through(b)
            });
        }
        assert_eq!(failed_reads, 1);
        assert!(!o.no_transparency.as_ref().unwrap().contains("broken"));
        // Ordinary flattening has no pixel-alpha requirement.
        let mut ordinary = FlattenOptions::default();
        let mut ordinary_alpha = ImageAlpha::default();
        ordinary_alpha.extend(&d, &mut ordinary, |_| panic!("ordinary flattening must not classify pixels"));
        assert_eq!(ordinary_alpha.scanned, 0, "ordinary flattening must not scan keys either");
    }

    /// Images that hold their own pixels are classified once each, those of an inline graphic in
    /// outlined type included. The color glyphs of that type and hidden images are left out, and none
    /// is classified where see-through pixels do not count.
    #[test]
    fn image_alpha_leaves_out_the_color_glyphs_of_outlined_type() {
        let image = |id, key: &str| {
            let pixels = Some(Arc::new(ImageBlob::png(vec![0])));
            let (link, placement) = (None, Default::default());
            let image = vectorcraft_doc::ImageObject { key: key.into(), width: 1, height: 1, xf: Affine::IDENTITY, link, placement, pixels };
            Arc::new(Node::new(NodeId(id), NodeKind::Image(Box::new(image))))
        };
        let mut inline = Node::group(NodeId(1), vec![image(2, "inline")]);
        inline.extras_mut().inline_art = true;
        let mut outlines = Node::group(NodeId(3), vec![image(4, "glyph"), Arc::new(inline)]);
        outlines.extras_mut().type_outlines = true;
        let mut hidden = Node::group(NodeId(7), vec![image(8, "hidden")]);
        hidden.visible = false;
        let art = Node::group(NodeId(5), vec![Arc::new(outlines), image(6, "solid"), Arc::new(hidden)]);
        ImageAlpha::default().extend_made(&art, &mut FlattenOptions::default(), &mut |_| panic!("no pixels are looked at without the option"));
        let mut o = FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
        let (mut alpha, mut calls) = (ImageAlpha::default(), 0);

        for _ in 0..2 {
            alpha.extend_made(&art, &mut o, &mut |_| {
                calls += 1;
                true
            });
        }

        assert_eq!(o.no_transparency, Some(BTreeSet::from(["inline".to_string(), "solid".to_string()])));
        assert_eq!(calls, 2);
    }

    /// The images with see-through pixels of their own count wherever the document stores them, by
    /// their keys. Opaque and hidden ones and the color glyphs of outlined type do not. A hidden root
    /// of a symbol's art or of an opacity mask counts, but not in a disabled mask.
    #[test]
    fn see_through_images_counts_images_that_hold_their_own_pixels() {
        let image = |id, key: &str, alpha: u8| {
            let mut bytes = std::io::Cursor::new(vec![]);
            image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, alpha])).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            let pixels = Some(Arc::new(ImageBlob::png(bytes.into_inner())));
            let (link, placement) = (None, Default::default());
            let image = vectorcraft_doc::ImageObject { key: key.into(), width: 2, height: 2, xf: Affine::IDENTITY, link, placement, pixels };
            Node::new(NodeId(id), NodeKind::Image(Box::new(image)))
        };
        let mut d = Document::new(10.0, 10.0);
        let hidden_image = |id, key: &str| {
            let mut hidden = image(id, key, 0);
            hidden.visible = false;
            hidden
        };
        let masked = |id, art: Node, disabled: bool| {
            let mut masked = image(id, "masked", 255);
            let mask = vectorcraft_doc::OpacityMask { disabled, ..vectorcraft_doc::OpacityMask::new(art, true) };
            masked.extras_mut().mask = Some(Box::new(mask));
            masked
        };
        let layer = d.layers[0].id;
        let mut inline = Node::group(NodeId(29), vec![Arc::new(image(30, "inline", 0))]);
        inline.extras_mut().inline_art = true;
        let mut outlines = Node::group(NodeId(27), vec![Arc::new(image(28, "glyph", 0)), Arc::new(inline)]);
        outlines.extras_mut().type_outlines = true;
        let masks = [
            masked(20, image(21, "mask", 0), false),
            masked(31, hidden_image(32, "hidden mask root"), false),
            masked(33, image(34, "disabled mask", 0), true),
        ];
        for n in [image(22, "root", 128), hidden_image(26, "hidden"), outlines].into_iter().chain(masks) {
            d.insert(Some(layer), 0, n).unwrap();
        }
        let in_group = Node::group(NodeId(36), vec![Arc::new(hidden_image(37, "hidden in a symbol"))]);
        for (name, art) in [("Art", image(23, "symbol", 0)), ("Hidden", hidden_image(35, "hidden symbol root")), ("Group", in_group)] {
            d.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(image(24, "tile", 0)), Arc::new(image(25, "opaque", 255))]));

        let counted = ["hidden mask root", "hidden symbol root", "inline", "mask", "root", "symbol", "tile"];
        assert_eq!(see_through_images(&d), BTreeSet::from(counted.map(String::from)));
    }

    /// What [`overlapping`] gives, comparing every pair.
    fn every_pair(bounds: &[Option<Rect>]) -> Vec<Vec<usize>> {
        every_pair_joining(bounds, |_, _| true)
    }

    /// The groups of `bounds` comparing every pair, joining overlapping pairs that `joins`. A box
    /// that isn't finite ([`finite`]) overlaps none.
    fn every_pair_joining(bounds: &[Option<Rect>], joins: impl Fn(usize, usize) -> bool) -> Vec<Vec<usize>> {
        let bounds: Vec<Option<Rect>> = bounds.iter().map(|b| b.filter(finite)).collect();
        let n = bounds.len();
        let mut group: Vec<usize> = (0..n).collect();
        let hit = |a: &Rect, b: &Rect| a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1;
        loop {
            let mut changed = false;
            for i in 0..n {
                for j in 0..n {
                    if let (Some(a), Some(b)) = (bounds[i], bounds[j])
                        && hit(&a, &b)
                        && joins(i, j)
                        && group[j] < group[i]
                    {
                        group[i] = group[j];
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let mut out: Vec<Vec<usize>> = vec![];
        let mut seen = std::collections::HashMap::new();
        for (i, &root) in group.iter().enumerate() {
            let g = *seen.entry(root).or_insert_with(|| {
                out.push(vec![]);
                out.len() - 1
            });
            out[g].push(i);
        }
        out
    }

    /// Boxes of many sizes, nested, touching and apart, group as comparing every pair groups them.
    #[test]
    fn groups_match_comparing_every_pair() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |m: f64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 1000) as f64 / 1000.0 * m
        };
        for round in 0..40 {
            let n = 5 + round * 4;
            let bounds: Vec<Option<Rect>> = (0..n)
                .map(|i| {
                    if i % 11 == 3 {
                        return None;
                    }
                    let (x, y) = (next(100.0).round(), next(100.0).round());
                    Some(Rect::new(x, y, x + next(30.0).round(), y + next(30.0).round()))
                })
                .collect();
            assert_eq!(overlapping(&bounds).unwrap(), every_pair(&bounds), "round {round}");
        }
    }

    /// A column of many boxes sharing their horizontal extent: each one meets only its
    /// neighbours, so they group (here, touching in pairs) without comparing every pair.
    #[test]
    fn a_tall_column_groups_by_its_neighbours() {
        let n = 200_000;
        let bounds: Vec<Option<Rect>> =
            (0..n).map(|i| Some(Rect::new(0.0, 3.0 * f64::from(i), 100.0, 3.0 * f64::from(i) + if i % 2 == 0 { 3.0 } else { 1.0 }))).collect();
        let groups = overlapping(&bounds).unwrap();
        assert_eq!(groups.len(), n as usize / 2);
        assert!(groups.iter().enumerate().all(|(g, ids)| ids == &[2 * g, 2 * g + 1]));
        // Boxes that aren't finite overlap nothing.
        let odd = [Some(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(Rect::new(f64::NAN, 0.0, 10.0, 10.0)), Some(Rect::new(5.0, 5.0, 20.0, 20.0))];
        assert_eq!(overlapping(&odd).unwrap(), vec![vec![0, 2], vec![1]]);
    }

    /// `n` boxes sharing their left and top edges, each inside the one before.
    fn shrinking_nest(n: usize) -> Vec<Option<Rect>> {
        (0..n).map(|i| Some(Rect::new(0.0, 0.0, 2.0 * (n - i) as f64, 2.0 * (n - i) as f64))).collect()
    }

    /// Each box of a nest that shrinks to the right and bottom meets only the outermost box, which
    /// stays open and holds it, not every box around it.
    #[test]
    fn a_shrinking_nest_meets_only_its_outermost_box() {
        let n = 512;
        let bounds = shrinking_nest(n);
        let mut sets = sweep(&bounds, None).unwrap();
        assert_eq!(sets.meets, n - 1);
        assert_eq!(sets.groups(), every_pair(&bounds));
        assert_eq!(sets.groups(), vec![(0..n).collect::<Vec<_>>()]);
        // Equal boxes: the later one isn't opened and the earlier one stays open for the third.
        let same = [Some(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(Rect::new(9.0, 9.0, 20.0, 20.0))];
        assert_eq!(overlapping(&same).unwrap(), vec![vec![0, 1, 2]]);
        // With transparency, an opaque box isn't opened inside a see-through box, and boxes inside
        // an opaque box are opened: an opaque box that overlaps only the inner one still joins it
        // when that one is see-through.
        let see = [true, false];
        let mut sets = sweep(&bounds[..2], Some(&see)).unwrap();
        assert_eq!(sets.groups(), vec![vec![0, 1]]);
        let held = [Some(Rect::new(0.0, 0.0, 20.0, 20.0)), Some(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(Rect::new(5.0, 5.0, 8.0, 8.0))];
        let mut sets = sweep(&held, Some(&[false, true, false])).unwrap();
        assert_eq!(sets.groups(), vec![vec![0, 1, 2]]);
        let mut sets = sweep(&held, Some(&[true, false, false])).unwrap();
        assert_eq!(sets.groups(), vec![vec![0, 1, 2]]);
        let mut sets = sweep(&held, Some(&[false, false, true])).unwrap();
        assert_eq!(sets.groups(), vec![vec![0, 1, 2]]);
        let mut sets = sweep(&held, Some(&[false, false, false])).unwrap();
        assert_eq!(sets.groups(), vec![vec![0], vec![1], vec![2]]);
    }

    /// Boxes nested at shared corners and placed at random, some see-through, group with and
    /// without transparency as comparing every pair groups them.
    #[test]
    fn nested_and_scattered_boxes_group_as_comparing_every_pair() {
        let mut seed = 0x51_7cc1_b727_220au64;
        let mut next = |m: f64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 1000) as f64 / 1000.0 * m
        };
        for round in 0..40 {
            let n = 6 + round * 3;
            let bounds: Vec<Option<Rect>> = (0..n)
                .map(|_| {
                    // Corners on a coarse grid so that edges are often shared and boxes often nest.
                    let (x, y) = ((next(6.0).floor()) * 10.0, (next(6.0).floor()) * 10.0);
                    let (w, h) = ((next(5.0).floor() + 1.0) * 10.0, (next(5.0).floor() + 1.0) * 10.0);
                    Some(Rect::new(x, y, x + w, y + h))
                })
                .collect();
            assert_eq!(overlapping(&bounds).unwrap(), every_pair(&bounds), "round {round}");
            let see: Vec<bool> = (0..n).map(|_| next(1.0) < 0.3).collect();
            let mut sets = sweep(&bounds, Some(&see)).unwrap();
            assert_eq!(sets.groups(), every_pair_joining(&bounds, |i, j| see[i] || see[j]), "round {round}, with transparency");
        }
    }

    /// A filled rectangle, unstroked.
    fn filled(id: u64, r: Rect) -> Node {
        let look = vectorcraft_doc::Appearance::basic(
            vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)),
            vectorcraft_color::Paint::None,
            0.0,
        );
        Node::path(vectorcraft_doc::NodeId(id), craft_geom::shapes::rectangle(r), look)
    }

    /// The antialiasing margin goes around the outermost group once, not once per group.
    #[test]
    fn reach_adds_its_margin_once_however_deep_the_groups() {
        let r = Rect::new(10.0, 20.0, 30.0, 50.0);
        let inner = Node::group(vectorcraft_doc::NodeId(2), vec![Arc::new(filled(1, r))]);
        let outer = Node::group(vectorcraft_doc::NodeId(3), vec![Arc::new(inner)]);
        assert_eq!(painted(&outer), Some(r));
        assert_eq!(reach(&outer), Some(r.inflate(1.0, 1.0)));
        assert_eq!(reach(&filled(1, r)), reach(&outer));
    }

    /// The group of each object, the topmost object of each group and whether it is see-through.
    fn sets_of(groups: &[Vec<usize>], n: usize, see_through: &[bool]) -> (Vec<usize>, Vec<usize>, Vec<bool>) {
        let mut of = vec![usize::MAX; n];
        for (g, ids) in groups.iter().enumerate() {
            for &i in ids {
                of[i] = g;
            }
        }
        let top = groups.iter().map(|g| *g.last().unwrap()).collect();
        let seeded = groups.iter().map(|g| g.iter().any(|&i| see_through[i])).collect();
        (of, top, seeded)
    }

    /// What [`flatten_groups`] must give: every object in one group, in paint order, the groups by
    /// their first object; see-through objects with all that their reach touches; groups without
    /// transparency of one object; no two objects that paint over each other the other way round
    /// once each group takes its top's place; nothing within `fringe` of a member of a group under
    /// that group's top.
    fn check(reach: &[Option<Rect>], painted: &[Option<Rect>], see: &[bool], fringe: f64, groups: &[Vec<usize>], what: &str) {
        let n = reach.len();
        let mut all: Vec<usize> = groups.iter().flatten().copied().collect();
        all.sort_unstable();
        assert_eq!(all, (0..n).collect::<Vec<_>>(), "{what}: every object once");
        assert!(groups.iter().all(|g| g.is_sorted()) && groups.windows(2).all(|w| w[0][0] < w[1][0]), "{what}: in order");
        let (of, top, seeded) = sets_of(groups, n, see);
        for (g, ids) in groups.iter().enumerate() {
            assert!(seeded[g] || ids.len() == 1, "{what}: {ids:?} has no transparency");
        }
        for i in 0..n {
            for j in 0..n {
                if i == j || of[i] == of[j] {
                    continue;
                }
                let (gi, gj) = (of[i], of[j]);
                if let (Some(a), Some(b)) = (reach[i], reach[j]) {
                    assert!(!(touch(&a, &b) && (see[i] || see[j])), "{what}: {i} and {j} touch, one see-through");
                    if seeded[gi] && touch(&a, &b) {
                        assert_eq!(i < j, top[gi] < top[gj], "{what}: {i} and {j} change places");
                    }
                }
                let (Some(a), Some(b)) = (painted[i], painted[j]) else { continue };
                if seeded[gi] && fringe > 0.0 && touch(&a.inflate(fringe, fringe), &b) {
                    assert!(top[gj] > top[gi], "{what}: {j} under the image of {i}'s group");
                }
            }
        }
    }

    /// Boxes of many sizes, some see-through, group as they must, with and without a fringe.
    #[test]
    fn flatten_groups_keep_stacking_order_and_leave_opaque_art_alone() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |m: f64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 1000) as f64 / 1000.0 * m
        };
        for round in 0..60 {
            let n = 4 + round;
            let painted: Vec<Option<Rect>> = (0..n)
                .map(|i| {
                    if i % 13 == 5 {
                        return None;
                    }
                    let (x, y) = (next(120.0).round(), next(120.0).round());
                    Some(Rect::new(x, y, x + next(25.0).round(), y + next(25.0).round()))
                })
                .collect();
            let reach: Vec<Option<Rect>> = painted.iter().map(|b| b.map(|b| b.inflate(1.0, 1.0))).collect();
            let see: Vec<bool> = (0..n).map(|_| next(1.0) < 0.15).collect();
            for fringe in [0.0, 0.7] {
                let groups = flatten_groups(&reach, &painted, &see, fringe).unwrap();
                check(&reach, &painted, &see, fringe, &groups, &format!("round {round}, fringe {fringe}"));
            }
        }
    }

    /// A row of opaque boxes whose reaches touch, with see-through ones at its ends and far from
    /// it: only the boxes next to a see-through one join it.
    #[test]
    fn an_opaque_row_stays_apart_from_the_see_through_boxes_at_its_ends() {
        let n = 200;
        // 10 pt boxes 1.5 pt apart: their 1 pt reaches overlap.
        let painted: Vec<Option<Rect>> = (0..n).map(|i| Some(Rect::new(11.5 * i as f64, 0.0, 11.5 * i as f64 + 10.0, 10.0))).collect();
        let reach: Vec<Option<Rect>> = painted.iter().map(|b| b.map(|b| b.inflate(1.0, 1.0))).collect();
        let mut see = vec![false; n];
        see[0] = true;
        see[n - 1] = true;
        let groups = flatten_groups(&reach, &painted, &see, 0.0).unwrap();
        check(&reach, &painted, &see, 0.0, &groups, "row");
        assert_eq!(groups[0], vec![0, 1]);
        assert_eq!(groups.last(), Some(&vec![n - 2, n - 1]));
        assert_eq!(groups.len(), n - 2);
        // Without transparency every box is a group of its own.
        assert_eq!(flatten_groups(&reach, &painted, &vec![false; n], 0.0).unwrap().len(), n);
    }

    /// A small see-through box, then `n` opaque boxes nested around it, each inside the one
    /// before and sharing its left and top edges.
    fn nest_around_a_see_through_box(n: usize) -> (Vec<Option<Rect>>, Vec<bool>) {
        let mut bounds = vec![Some(Rect::new(0.0, 0.0, 1.0, 1.0))];
        bounds.extend((0..n).map(|i| Some(Rect::new(0.0, 0.0, 2.0 * (n - i) as f64 + 1.0, 2.0 * (n - i) as f64 + 1.0))));
        let mut see = vec![false; n + 1];
        see[0] = true;
        (bounds, see)
    }

    /// Opaque boxes nested in each other around a see-through box each meet only the see-through
    /// box, not the open opaque boxes they can't join, and all join it.
    #[test]
    fn nested_opaque_boxes_meet_only_the_see_through_box() {
        let n = 512;
        let (bounds, see) = nest_around_a_see_through_box(n);
        let mut sets = sweep(&bounds, Some(&see)).unwrap();
        assert_eq!(sets.meets, n);
        assert_eq!(sets.groups(), vec![(0..=n).collect::<Vec<_>>()]);
        // The unfiltered sweep that runs before it meets each box once too.
        let mut sets = sweep(&bounds, None).unwrap();
        assert_eq!(sets.meets, n);
        assert_eq!(sets.groups(), vec![(0..=n).collect::<Vec<_>>()]);
        let (painted, see) = nest_around_a_see_through_box(40);
        let reach: Vec<Option<Rect>> = painted.iter().map(|b| b.map(|b| b.inflate(1.0, 1.0))).collect();
        for fringe in [0.0, 0.7] {
            let groups = flatten_groups(&reach, &painted, &see, fringe).unwrap();
            check(&reach, &painted, &see, fringe, &groups, &format!("nest, fringe {fringe}"));
            assert_eq!(groups, vec![(0..=40).collect::<Vec<_>>()]);
        }
    }

    /// An opaque box inside a later see-through box is closed: later boxes meet the see-through
    /// box instead, and join the opaque one through it.
    #[test]
    fn a_see_through_box_closes_an_opaque_box_inside_it() {
        // An opaque box, a see-through box around it, a see-through box over both and an opaque
        // box over the first.
        let bounds = [
            Some(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Some(Rect::new(0.0, 0.0, 20.0, 20.0)),
            Some(Rect::new(5.0, 5.0, 30.0, 30.0)),
            Some(Rect::new(8.0, 8.0, 12.0, 12.0)),
        ];
        let see = [false, true, true, false];
        let mut sets = sweep(&bounds, Some(&see)).unwrap();
        // The second box meets the first; the third meets the second, which keeps only its part
        // above the third's top; the fourth meets the third.
        assert_eq!(sets.meets, 3);
        assert_eq!(sets.groups(), vec![vec![0, 1, 2, 3]]);
        // Opaque boxes alone meet nothing.
        let mut sets = sweep(&bounds, Some(&[false; 4])).unwrap();
        assert_eq!(sets.meets, 0);
        assert_eq!(sets.groups().len(), 4);
    }

    /// `n` boxes of one size, each a little right of and below the one before, all overlapping and
    /// none inside another.
    fn staggered(n: usize) -> Vec<Option<Rect>> {
        let w = 2.0 * n as f64;
        (0..n).map(|i| Some(Rect::new(i as f64, i as f64, w + i as f64, w + i as f64))).collect()
    }

    /// Each box of a stagger right and down meets only the box before it, which keeps only its
    /// part above the new box's top, not every box still open.
    #[test]
    fn staggered_boxes_meet_only_the_box_before() {
        let n = 512;
        let bounds = staggered(n);
        let mut sets = sweep(&bounds, None).unwrap();
        assert_eq!(sets.meets, n - 1);
        assert_eq!(sets.groups(), vec![(0..n).collect::<Vec<_>>()]);
        // See-through boxes do the same with transparency.
        let mut sets = sweep(&bounds, Some(&vec![true; n])).unwrap();
        assert_eq!(sets.meets, n - 1);
        assert_eq!(sets.groups(), vec![(0..n).collect::<Vec<_>>()]);
    }

    /// `n` boxes of one size, each a little right of and above the one before, all overlapping and
    /// none inside another.
    fn staggered_up(n: usize) -> Vec<Option<Rect>> {
        let w = 2.0 * n as f64;
        (0..n).map(|i| Some(Rect::new(i as f64, -(i as f64), w + i as f64, w - i as f64))).collect()
    }

    /// Each box of a stagger right and up meets only the box before it, which keeps only its part
    /// below the new box's bottom, not every box still open; so does each box of a stagger left and
    /// down, which the sweep meets right and up.
    #[test]
    fn boxes_staggered_up_meet_only_the_box_before() {
        let n = 512;
        let bounds = staggered_up(n);
        let all = vec![(0..n).collect::<Vec<_>>()];
        let mut sets = sweep(&bounds, None).unwrap();
        assert_eq!(sets.meets, n - 1);
        assert_eq!(sets.groups(), every_pair(&bounds));
        assert_eq!(sets.groups(), all);
        let mut sets = sweep(&bounds, Some(&vec![true; n])).unwrap();
        assert_eq!(sets.meets, n - 1);
        assert_eq!(sets.groups(), all);
        let mut reversed = bounds.clone();
        reversed.reverse();
        let mut sets = sweep(&reversed, None).unwrap();
        assert_eq!(sets.meets, n - 1);
        assert_eq!(sets.groups(), all);
        let mut sets = sweep(&reversed, Some(&vec![true; n])).unwrap();
        assert_eq!(sets.meets, n - 1);
        assert_eq!(sets.groups(), all);
    }

    /// An open box cut short from above keeps the part a later box would meet without meeting the
    /// box that cut it: a part below that box, a part further right, or any part when that box is
    /// opaque or held; a box cut from above and from below keeps its middle.
    #[test]
    fn a_box_is_cut_short_from_above_only_where_the_later_box_covers_it() {
        let k = Rect::new(5.0, -5.0, 15.0, 10.0);
        let cases = [
            // Below `k`: the last box overlaps only the bottom of the first.
            ("below", vec![Some(Rect::new(0.0, 0.0, 10.0, 20.0)), Some(k), Some(Rect::new(8.0, 15.0, 9.0, 25.0))], vec![true, true, false]),
            // Further right than `k`: `k` cuts nothing and the last box overlaps the first.
            ("right", vec![Some(Rect::new(0.0, 0.0, 20.0, 20.0)), Some(k), Some(Rect::new(17.0, 2.0, 25.0, 4.0))], vec![true, true, false]),
            // Just below `k`'s bottom, and touching it.
            (
                "edge",
                vec![Some(Rect::new(0.0, 0.0, 10.0, 20.0)), Some(k), Some(Rect::new(8.0, 10.0, 9.0, 12.0)), Some(Rect::new(8.0, 10.5, 9.0, 12.0))],
                vec![false, true, false, false],
            ),
            // An opaque `k` doesn't join the opaque last box, which joins the see-through first one.
            ("opaque", vec![Some(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(k), Some(Rect::new(6.0, -10.0, 7.0, 2.0))], vec![true, false, false]),
            // A see-through `k` held by a see-through box around it isn't opened and cuts nothing short.
            (
                "held",
                vec![
                    Some(Rect::new(0.0, -6.0, 30.0, 28.0)),
                    Some(Rect::new(1.0, 0.0, 10.0, 20.0)),
                    Some(k),
                    Some(Rect::new(6.0, 11.0, 7.0, 13.0)),
                    Some(Rect::new(6.0, 4.0, 7.0, 6.0)),
                ],
                vec![true, false, true, false, false],
            ),
            // Cut from above, then from below: a later box inside what is left joins the first.
            (
                "middle",
                vec![
                    Some(Rect::new(0.0, 0.0, 10.0, 30.0)),
                    Some(Rect::new(2.0, -5.0, 12.0, 10.0)),
                    Some(Rect::new(3.0, 20.0, 13.0, 40.0)),
                    Some(Rect::new(5.0, 15.0, 6.0, 16.0)),
                    Some(Rect::new(5.0, 9.0, 6.0, 10.0)),
                    Some(Rect::new(5.0, 20.0, 6.0, 20.0)),
                ],
                vec![false, true, true, false, false, false],
            ),
            // Signed zeros, a point and a box that isn't finite.
            (
                "zeros",
                vec![
                    Some(Rect::new(-0.0, -0.0, 4.0, 8.0)),
                    Some(Rect::new(0.0, -2.0, 6.0, -0.0)),
                    Some(Rect::new(1.0, 0.0, 1.0, 0.0)),
                    Some(Rect::new(2.0, f64::NEG_INFINITY, 3.0, 1.0)),
                    Some(Rect::new(3.0, f64::MAX, 3.0, f64::MAX)),
                    Some(Rect::new(3.5, 0.0, 3.5, 0.0)),
                ],
                vec![false, true, false, true, true, false],
            ),
        ];
        for (what, bounds, see) in cases {
            assert_eq!(overlapping(&bounds).unwrap(), every_pair(&bounds), "{what}");
            let mut sets = sweep(&bounds, Some(&see)).unwrap();
            assert_eq!(sets.groups(), every_pair_joining(&bounds, |i, j| see[i] || see[j]), "{what}, with transparency");
            let mut sets = sweep(&bounds, Some(&vec![true; bounds.len()])).unwrap();
            assert_eq!(sets.groups(), every_pair(&bounds), "{what}, all see-through");
        }
    }

    /// Boxes stepping right and alternately up and down, so that open boxes are cut short from
    /// above and from below, of mixed sizes, some see-through, group as comparing every pair groups
    /// them.
    #[test]
    fn boxes_stepping_up_and_down_group_as_comparing_every_pair() {
        let mut seed = 0x6a09_e667_f3bc_c908u64;
        let mut next = |m: f64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 1000) as f64 / 1000.0 * m
        };
        for round in 0..40 {
            let n = 10 + round * 3;
            let mut y = 0.0;
            let bounds: Vec<Option<Rect>> = (0..n)
                .map(|i| {
                    let up = if (i / (1 + round % 3)) % 2 == 0 { -1.0 } else { 1.0 };
                    y += up * (next(4.0).floor() + 1.0);
                    let x = i as f64 + next(2.0).floor();
                    let (w, h) = (next(12.0).floor() + 4.0, next(16.0).floor() + 2.0);
                    Some(Rect::new(x, y, x + w, y + h))
                })
                .collect();
            assert_eq!(overlapping(&bounds).unwrap(), every_pair(&bounds), "round {round}");
            let see: Vec<bool> = (0..n).map(|_| next(1.0) < if round % 2 == 0 { 0.5 } else { 0.9 }).collect();
            let mut sets = sweep(&bounds, Some(&see)).unwrap();
            assert_eq!(sets.groups(), every_pair_joining(&bounds, |i, j| see[i] || see[j]), "round {round}, with transparency");
        }
    }

    /// An open box keeps the part a later box would meet without meeting the box that cut it short:
    /// a part lower than that box, a part further right, or any part when that box is opaque.
    #[test]
    fn a_box_is_cut_short_only_where_the_later_box_covers_it() {
        let k = Rect::new(5.0, 5.0, 15.0, 15.0);
        // Lower than `k`: the last box overlaps only the bottom of the first.
        let lower = [Some(Rect::new(0.0, 0.0, 10.0, 20.0)), Some(k), Some(Rect::new(8.0, 17.0, 9.0, 25.0))];
        assert_eq!(overlapping(&lower).unwrap(), vec![vec![0, 1, 2]]);
        // Further right than `k`: the last box starts right of it and overlaps the first.
        let right = [Some(Rect::new(0.0, 0.0, 20.0, 10.0)), Some(k), Some(Rect::new(17.0, 7.0, 25.0, 9.0))];
        assert_eq!(overlapping(&right).unwrap(), vec![vec![0, 1, 2]]);
        // An opaque `k` doesn't join the opaque last box, which joins the see-through first one.
        let opaque = [Some(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(k), Some(Rect::new(6.0, 8.0, 7.0, 20.0))];
        let mut sets = sweep(&opaque, Some(&[true, false, false])).unwrap();
        assert_eq!(sets.groups(), vec![vec![0, 1, 2]]);
        // A see-through `k` held by a see-through box around it isn't opened and cuts nothing short.
        let held = [Some(Rect::new(0.0, 2.0, 30.0, 30.0)), Some(Rect::new(1.0, 0.0, 10.0, 10.0)), Some(k), Some(Rect::new(6.0, 8.0, 7.0, 20.0))];
        let see = [true, false, true, false];
        let mut sets = sweep(&held, Some(&see)).unwrap();
        assert_eq!(sets.groups(), vec![vec![0, 1, 2, 3]]);
        assert_eq!(sets.groups(), every_pair_joining(&held, |i, j| see[i] || see[j]));
    }

    /// Staggers in all four directions, of mixed sizes (empty ones included) with gaps and shared
    /// edges, in either order, with signed zeros and boxes that aren't finite, some see-through,
    /// group as comparing every pair groups them.
    #[test]
    fn staggered_boxes_group_as_comparing_every_pair() {
        let mut seed = 0x3c6e_f372_fe94_f82bu64;
        let mut next = |m: f64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % 1000) as f64 / 1000.0 * m
        };
        for round in 0..48 {
            let n = 8 + round * 2;
            let (sx, sy) = (if round % 2 == 0 { 1.0 } else { -1.0 }, if round / 2 % 2 == 0 { 1.0 } else { -1.0 });
            let mut bounds: Vec<Option<Rect>> = (0..n)
                .map(|i| {
                    let step = next(4.0).floor();
                    let (x, y) = (sx * (i as f64 * 2.0 + step), sy * (i as f64 * 2.0 + next(4.0).floor()));
                    let (w, h) = (next(8.0).floor() * 2.0, next(8.0).floor() * 2.0);
                    Some(Rect::new(x, y, x + w, y + h))
                })
                .collect();
            bounds[0] = Some(Rect::new(-0.0, -0.0, 0.0, 6.0));
            bounds[n / 2] = Some(Rect::new(0.0, sy * 6.0, f64::INFINITY, sy * 6.0 + 4.0));
            if round / 4 % 2 == 1 {
                bounds.reverse();
            }
            assert_eq!(overlapping(&bounds).unwrap(), every_pair(&bounds), "round {round}");
            let see: Vec<bool> = (0..n).map(|_| next(1.0) < 0.5).collect();
            let mut sets = sweep(&bounds, Some(&see)).unwrap();
            assert_eq!(sets.groups(), every_pair_joining(&bounds, |i, j| see[i] || see[j]), "round {round}, with transparency");
        }
    }

    /// An opaque box between a member and its group's top that paints over the member joins, and
    /// so on along a chain; one under the member stays, but for one within the fringe.
    #[test]
    fn boxes_the_group_would_cross_join_it() {
        // In paint order: D under A, A, B over A, C over B, then the see-through T over A.
        let d = Rect::new(40.0, 80.0, 65.0, 120.0);
        let a = Rect::new(60.0, 50.0, 105.0, 90.0);
        let b = Rect::new(20.0, 20.0, 65.0, 55.0);
        let c = Rect::new(0.0, 0.0, 25.0, 25.0);
        let t = Rect::new(100.0, 50.0, 140.0, 90.0);
        let painted = [Some(d), Some(a), Some(b), Some(c), Some(t)];
        let reach: Vec<Option<Rect>> = painted.iter().map(|b| b.map(|b| b.inflate(1.0, 1.0))).collect();
        let see = [false, false, false, false, true];
        let groups = flatten_groups(&reach, &painted, &see, 0.0).unwrap();
        assert_eq!(groups, vec![vec![0], vec![1, 2, 3, 4]]);
        // C away from B: it stays.
        let far = [Some(d), Some(a), Some(b), Some(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(t)];
        let reach_far: Vec<Option<Rect>> = far.iter().map(|b| b.map(|b| b.inflate(1.0, 1.0))).collect();
        assert_eq!(flatten_groups(&reach_far, &far, &see, 0.0).unwrap(), vec![vec![0], vec![1, 2, 4], vec![3]]);
        // B 0.5 pt above A, not overlapping it: their antialiased edges can share pixels, so B joins.
        let gap = [Some(d), Some(a), Some(Rect::new(20.0, 20.0, 65.0, 49.5)), Some(Rect::new(0.0, 0.0, 10.0, 10.0)), Some(t)];
        let reach_gap: Vec<Option<Rect>> = gap.iter().map(|b| b.map(|b| b.inflate(1.0, 1.0))).collect();
        assert_eq!(flatten_groups(&reach_gap, &gap, &see, 0.0).unwrap(), vec![vec![0], vec![1, 2, 4], vec![3]]);
        // D a little left of A, under it: the fringe takes it in.
        let near = [Some(Rect::new(40.0, 80.0, 59.8, 120.0)), Some(a), Some(b), Some(c), Some(t)];
        let reach_near: Vec<Option<Rect>> = near.iter().map(|b| b.map(|b| b.inflate(1.0, 1.0))).collect();
        assert_eq!(flatten_groups(&reach_near, &near, &see, 0.0).unwrap()[0], vec![0]);
        assert_eq!(flatten_groups(&reach_near, &near, &see, 0.24).unwrap(), vec![vec![0, 1, 2, 3, 4]]);
    }
}
