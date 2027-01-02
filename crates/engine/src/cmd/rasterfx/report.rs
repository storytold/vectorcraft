//! PDF, SVG and metafile export and printing warn once per object when the 64 million pixel cap or the
//! 32,768 pixel side limit reduces an image below the document's raster effects resolution or a Rasterize
//! effect's finer resolution. They also warn about live objects and symbol instances that hold more turned
//! images than they can make.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Weak};

use vectorcraft_doc::{Document, ImageBlob, ImageObject, MaskId, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_render::DecodeFailures;

use super::instance_images::InstanceImages;
use super::placed_rasters::PlacedRasters;
use super::symbols::StagedSymbols;
use super::{BlendLosses, ShadowCache, Stored, Which};
use crate::cmd::fonts::SharedArt;

/// The warning for [`FlattenReport::unsized_symbols`].
pub(crate) const UNSIZED_SYMBOLS: &str =
    "the document has too many different sizes of symbols with raster effects: some of the effects are scaled with their instances";

/// What images of raster effects keep of the spot plates of the images they are made of
/// ([`FlattenReport::spot_plates`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum KeptPlates {
    /// Every plate, in art that no job separates.
    All,
    /// The plates that the job prints.
    OfJob,
    /// No plate but the composite colors, in an opacity mask and in a job without spot plates.
    Composite,
}

/// What a file keeps of the way that art mixes with the art under it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mixing {
    /// Blend modes and opacity.
    Kept,
    /// The opacity of images and gradients (EMF).
    Translucent,
    /// Nothing: even images are written over white (WMF and PICT).
    Opaque,
}

pub(super) struct FlattenReport {
    pub which: Which,
    /// What the file keeps of the way that art mixes.
    pub mixing: Mixing,
    /// Whether the writer clips art to the cells of 9-slice guides it crosses. One that can't places
    /// it in the cell of its center.
    pub clips: bool,
    /// Whether images in the art of a symbol are made at the size of the symbol's art, for lack of
    /// room for art at the size of every instance.
    pub unsized_symbols: bool,
    /// Whether the objects being walked are elements of a knockout group.
    pub knocked_out: bool,
    pub stored: Stored,
    pub shadow_cache: Option<ShadowCache>,
    /// The spot inks that the job prints on plates of their own, and, where the document has spot
    /// swatches or RGB colors, Registration and the swatches named like a process ink
    /// ([`super::spots::Spots::for_plates`]). `None` where no job separates the art, and empty in an
    /// opacity mask ([`Self::in_mask`]).
    pub spot_plates: Option<BTreeSet<String>>,
    /// The spot swatches that separations print in process colors.
    pub converted: Arc<BTreeSet<String>>,
    /// The names of the symbols and patterns and the keys of the placed files that only opacity masks
    /// show ([`super::masks::own_definitions`]).
    pub mask_definitions: BTreeSet<String>,
    /// The source files, symbols and patterns, by the copies made for opacity masks.
    pub mask_sources: HashMap<SharedArt, SharedArt>,
    /// The key of the placed file whose art is made into images, which has object ids of its own.
    file: Option<String>,
    /// The names of the placed files with reduced images, by key ([`placed_file_name`]).
    file_names: HashMap<String, Option<String>>,
    /// Ids from here on are the flattening's own (split appearance items, groups under shadows).
    first_new_id: u64,
    /// The next id of the document itself: no object of its own has this id or a higher one.
    own_next_id: u64,
    /// The symbols and patterns of the document itself, as [`Definition::source`].
    own_definitions: HashSet<(bool, String)>,
    /// The ids of the placed files among the objects of the document's own layers, and of its symbols
    /// and patterns, by [`Definition::source`]. Opacity masks are included.
    placed_files: PlacedFiles,
    /// The placed file whose art is being looked at where baking put it into the document's own art.
    /// The group that holds the art has this id, and the objects in it have the ids of the file, which can
    /// be the same id. With `true` the group itself is looked at, and with `false` an object in it.
    baked_file: Option<(NodeId, bool)>,
    /// The names of the symbols made for the sizes of instances, and of the symbol each one is made from.
    pub sized_from: HashMap<String, String>,
    /// Whether the images being made are those of staging, which later effects can draw.
    pub staging: bool,
    /// The symbol or pattern whose art is being looked at.
    definition: Option<Definition>,
    /// The symbol instance whose art is being looked at in its place ([`Self::in_instance`]).
    instance: Option<NodeId>,
    pub reductions: Vec<Reduction>,
    /// The objects with more turned images than staging makes, without lost images.
    staging_fallbacks: Vec<ObjectLoss>,
    /// The keys of the images made at the resolution of an object's own Rasterize effect.
    own_resolution: BTreeSet<String>,
    /// The images that failed to decode in the raster effects of each object that lost any.
    pub lost: Vec<ObjectLoss>,
    /// The images that staging makes for later effects to draw.
    pub staged_images: Vec<ImageBlob>,
    /// How many more objects staging and the walk after it may make of the live objects in the document,
    /// those inside others included ([`super::live_images_group`], [`super::live_object_group`]).
    pub live_left: usize,
    /// The raster work left in this export for the members of live objects, in staging and in the walk.
    pub live_raster: LiveRasterBudget,
    /// The live objects and symbol instances whose images staging had no room for. The live objects stay
    /// live in the walk. One with the id 0, which many can share, is told by the images it still holds
    /// ([`super::live_object_group`]).
    unstaged: BTreeSet<(Option<String>, NodeId)>,
    /// The groups that staging made of live objects. The walk takes the other images of their members from
    /// `live_raster`.
    pub live_groups: BTreeSet<NodeId>,
    /// Whether the images of the object that is walked now are taken from `live_raster` already, with
    /// those of one of `live_groups` around it.
    pub reserved: bool,
    pub members_left: MembersLeft,
    /// The symbols whose art takes the place of an instance around the object that is staged now,
    /// outermost first ([`super::placed_instance`]).
    pub placed_symbols: Vec<String>,
    /// The symbols whose instances change or recolor their art ([`super::overridden_symbols`]).
    pub overridden_symbols: BTreeSet<String>,
    /// The symbols whose art holds images that move.
    pub symbols: StagedSymbols,
    /// Whether the art of a symbol or pattern is prepared ([`Self::in_definition`]).
    pub defining: bool,
    /// Whether that is the art of one of `overridden_symbols`, whose instances name its parts by their
    /// place and give them other paints: its adjusted objects stay so in staging, and its live objects
    /// stay live.
    pub keeps_parts: bool,
    /// The last images that Transform effects place, for copies of the same shape to share.
    pub placed_rasters: PlacedRasters,
    /// The images made last for symbol instances, for equal instances to share.
    pub instance_images: InstanceImages,
    /// The objects that the placements of images can still add, of the limit on generated objects that
    /// all the images of the document share.
    pub placements_left: usize,
    /// Staging leaves the effects, fills and strokes of groups and layers live: in the art of a symbol,
    /// for each instance to apply, and in an object at 0% opacity, which draws none of them.
    pub groups_live: bool,
    /// The adjusted group whose art [`super::drawn_before_images`] did not make, until the next group is looked
    /// at: its effects are not evaluated again.
    pub refused_group: Option<NodeId>,
    pub svg_previews: Option<SvgPreviews>,
    /// What baking may still make of the masks and tiles that the flattening bakes.
    pub art_left: vectorcraft_render::effects::ArtAllowance,
    /// Whether the art being looked at keeps its geometry effects live: that of a symbol, and the tiles
    /// of a pattern that nothing drawn uses.
    pub keeps_live: bool,
    /// Whether the object being looked at is a member of an object whose own live effects reshape its
    /// members: [`super::reshapes_outlines`] in staging, and [`super::reshapes_members`] in the walk after it.
    pub reshaping: bool,
    pub blends_lost: BlendLosses,
    /// The images that mix a stain by the amounts of each ink ([`super::INKS_MIXED`]).
    pub inks_mixed: BlendLosses,
    /// The object being staged whose image has nothing under it in an object that isolates its
    /// blending, so that it loses no blend mode.
    pub alone: Option<NodeId>,
    prepared_masks: HashMap<MaskContext, PreparedMask>,
    mask_order: VecDeque<MaskContext>,
    /// Whether the image of an object made from the fills and strokes of another one loses a blend mode,
    /// by the id of the object made ([`super::note_split_losses`]).
    pub split_losses: HashMap<NodeId, bool>,
}

/// The objects whose members' images the export has no room for.
#[derive(Default)]
pub(in crate::cmd) struct MembersLeft {
    /// The [`FlattenReport::live_groups`] whose other images did not fit: their members keep those raster
    /// effects.
    pub unmade: BTreeSet<NodeId>,
    /// The live objects whose turned images did not fit: their members lose their raster effects
    /// ([`super::strip_member_images`]).
    pub stripped: BTreeSet<NodeId>,
}

/// The ids of placed files: those among the objects of layers, and those in each definition, by [`Definition::source`].
type PlacedFiles = (HashSet<NodeId>, HashMap<(bool, String), HashSet<NodeId>>);

type MaskContext = (MaskId, bool, bool, super::effects::ArtAllowance, super::effects::RasterStagingWork);

struct PreparedMask {
    // Keep the original allocation alive for as long as its address is a cache key.
    _source: Weak<Node>,
    art: Option<Arc<Node>>,
    losses: (u64, u64, u64),
}

/// How many images, and how many pixels in all of them, can still be made of the members of live objects.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct LiveRasterBudget {
    pub images: usize,
    pub pixels: u64,
    /// The remaining placements of staged images in the exported art.
    pub placements: usize,
    /// [`FlattenReport::clips`].
    pub clips: bool,
    /// [`FlattenReport::mixing`].
    pub mixing: Mixing,
    /// Can the images hold ink amounts, whose transparency is an opacity mask of its own?
    pub inks: bool,
    /// Does the file have opacity masks ([`Which::writes_masks`]), whose art gets images of its own?
    pub masks: bool,
}

impl LiveRasterBudget {
    /// Take `images` images of `pixels` pixels each. `None` when they do not fit.
    pub fn take(&mut self, images: usize, pixels: u64) -> Option<()> {
        let left = self.images.checked_sub(images)?;
        self.pixels = self.pixels.checked_sub(pixels.checked_mul(images as u64)?)?;
        self.images = left;
        Some(())
    }
}

#[derive(Default)]
struct PreviewSources {
    keys: BTreeSet<String>,
    limited: BTreeSet<String>,
    placed: BTreeSet<String>,
    placed_limited: BTreeSet<String>,
    placed_without_file: BTreeSet<String>,
}

impl PreviewSources {
    fn is_empty(&self) -> bool {
        [&self.keys, &self.limited, &self.placed, &self.placed_limited, &self.placed_without_file].iter().all(|keys| keys.is_empty())
    }

    fn extend(&mut self, sources: &Self) {
        self.keys.extend(sources.keys.iter().cloned());
        self.limited.extend(sources.limited.iter().cloned());
        self.placed.extend(sources.placed.iter().cloned());
        self.placed_limited.extend(sources.placed_limited.iter().cloned());
        self.placed_without_file.extend(sources.placed_without_file.iter().cloned());
    }
}

struct GeneratedPreview {
    bytes: Arc<Vec<u8>>,
    sources: Arc<PreviewSources>,
}

#[derive(Default)]
pub(in crate::cmd) struct SvgPreviews {
    generated: BTreeMap<String, GeneratedPreview>,
    written: RefCell<BTreeSet<String>>,
    direct: RefCell<PreviewSources>,
}

impl SvgPreviews {
    pub(in crate::cmd) fn image_written(&self, doc: &Document, key: &str, blob: &ImageBlob) {
        if doc.placed_preview_hit_read_limit(key) {
            self.direct.borrow_mut().placed_limited.insert(key.to_owned());
        } else if doc.is_placed_preview(key) {
            self.direct.borrow_mut().placed.insert(key.to_owned());
        }
        // Placed documents can have keys of their own with the same spelling.
        if let Some(generated) = self.generated.get(key)
            && Arc::ptr_eq(&generated.bytes, &blob.bytes)
        {
            self.written.borrow_mut().insert(key.to_owned());
        }
    }

    /// Counts the placed documents that the SVG shows nothing of: those past the limits of drawing, and those
    /// whose files are not in the document.
    pub(in crate::cmd) fn left_out(&self, past_limits: BTreeSet<String>, without_file: BTreeSet<String>) {
        let mut direct = self.direct.borrow_mut();
        direct.placed_limited.extend(past_limits);
        direct.placed_without_file.extend(without_file);
    }

    pub(in crate::cmd) fn warn(self, warnings: &mut Vec<String>) {
        let mut sources = self.direct.into_inner();
        for key in self.written.into_inner() {
            if let Some(generated) = self.generated.get(&key) {
                sources.extend(&generated.sources);
            }
        }
        super::super::links::warn_image_previews(sources.keys.len(), warnings);
        super::super::links::warn_image_preview_limit(sources.limited.len(), warnings);
        super::super::place::document::warn_placed_previews(sources.placed.len(), warnings);
        super::super::place::document::warn_placed_preview_limit(sources.placed_limited.len(), warnings);
        super::super::place::document::warn_placed_without_file(sources.placed_without_file.len(), warnings);
    }
}

/// The images that the raster effects of one object lost.
pub(super) struct ObjectLoss {
    /// The placed file, symbol or pattern that holds the object. `None` for an object in the layers.
    pub art: Option<SharedArt>,
    pub id: NodeId,
    /// Whether `id` is of a piece that the flattening made, and of no object.
    pub piece: bool,
    /// The symbol instance that the images were made for, when the object is in the art of its symbol
    /// ([`FlattenReport::in_instance`]).
    pub instance: Option<NodeId>,
    /// Whether [`Self::shown_id`] is of an object of the document itself. Objects of placed files can have
    /// the same ids.
    pub own: bool,
    pub images: DecodeFailures,
}

impl ObjectLoss {
    /// The object that has to print for the loss to count: the instance that the images were made for, or
    /// the object itself.
    pub fn shown_id(&self) -> NodeId {
        self.instance.unwrap_or(self.id)
    }
}

/// The symbol or pattern that an image was made for.
#[derive(Clone)]
pub(super) struct Definition {
    /// Whether to look for the definition in the source art, where it can draw into a later image.
    pub staged: bool,
    /// Whether it is one of the document itself and of no placed file.
    own: bool,
    /// Whether it is a pattern, and its name in the art that the warning filter checks.
    pub key: (bool, String),
    /// The pattern flag and name of the definition before making copies for sizes and opacity masks.
    source: (bool, String),
}

/// An image of raster effects that a size limit made coarser than it was asked for.
#[derive(Clone)]
pub(super) struct Reduction {
    /// The source key of the placed file that holds object `id`.
    pub file: Option<String>,
    /// The name of that file, for the user.
    file_name: Option<String>,
    pub id: NodeId,
    /// Whether `id` is of an object in the art of [`FlattenReport::baked_file`].
    in_baked_file: bool,
    name: Option<String>,
    /// `None` for an image in the layers or in the art of a placed file.
    pub definition: Option<Definition>,
    /// The symbol instance that the image was made for, when the object is in the art of its symbol.
    pub instance: Option<NodeId>,
    requested_ppi: f64,
    achieved_ppi: f64,
    /// The image size limit met, for the user.
    limit: &'static str,
}

/// The limit of [`super::effect_region`] that the reduced `image` met. The sides are rounded up to whole
/// pixels, so an image reduced for the pixel cap holds at least that many.
fn limit_met(image: &ImageObject) -> &'static str {
    if u64::from(image.width) * u64::from(image.height) >= 64_000_000 {
        "64 million pixel cap"
    } else {
        "32,768 pixel limit on each side of an image"
    }
}

/// Collects placed-file ids in `art`, visiting each node once and including disabled opacity masks.
fn placed_files_in(art: &[Arc<Node>]) -> HashSet<NodeId> {
    let mut ids = HashSet::new();
    let mut seen = HashSet::new();
    let mut pending: Vec<_> = art.iter().collect();
    while let Some(n) = pending.pop() {
        if !seen.insert(Arc::as_ptr(n)) {
            continue;
        }
        if matches!(n.kind, NodeKind::PlacedDocument(_)) {
            ids.insert(n.id);
        }
        pending.extend(n.children().into_iter().flatten());
        if let Some(mask) = n.extras().mask.as_deref() {
            pending.push(&mask.art);
        }
    }
    ids
}

/// The name of the file that `doc` has mounted under `key`, from an object that places it in the document or
/// in another mounted file. `None` when no object does.
fn placed_file_name(doc: &Document, key: &str) -> Option<String> {
    let name_in = |art: &Node| {
        let mut name = None;
        vectorcraft_doc::swatches::walk_with_masks_once(art, &mut HashSet::new(), &mut |n| {
            if let NodeKind::PlacedDocument(p) = &n.kind
                && p.key == key
            {
                name.get_or_insert_with(|| p.link.name().to_owned());
            }
        });
        name
    };
    // The art of a mounted file has the keys that the files placed in it are mounted under.
    let in_files = || doc.placed_files_where(|_| true).iter().filter_map(|file| doc.placed_file_art(file)).find_map(|art| name_in(&art));
    doc.art_roots().find_map(|art| name_in(art)).or_else(in_files)
}

impl Reduction {
    /// The achieved resolution as a share of the requested one.
    fn share(&self) -> f64 {
        self.achieved_ppi / self.requested_ppi
    }
}

impl FlattenReport {
    /// `doc` is the document before the files that it places are mounted.
    pub fn new(which: Which, doc: &Document) -> Self {
        let symbols = doc.symbols.iter().map(|symbol| (false, symbol.name.clone()));
        let patterns = doc.patterns.iter().map(|pattern| (true, pattern.name.clone()));
        let mut placed_files = (placed_files_in(&doc.layers), HashMap::new());
        let tiles = doc.patterns.iter().map(|pattern| ((true, &pattern.name), &pattern.art[..]));
        for ((pattern, name), art) in doc.symbols.iter().map(|symbol| ((false, &symbol.name), std::slice::from_ref(&symbol.art))).chain(tiles) {
            let ids = placed_files_in(art);
            if !ids.is_empty() {
                placed_files.1.insert((pattern, name.clone()), ids);
            }
        }
        Self {
            which,
            mixing: Mixing::Kept,
            clips: true,
            unsized_symbols: false,
            knocked_out: false,
            // SVG has no CMYK images.
            stored: Stored { inks: which == Which::All, ..Default::default() },
            shadow_cache: None,
            spot_plates: Default::default(),
            converted: Default::default(),
            mask_definitions: Default::default(),
            mask_sources: HashMap::new(),
            file: None,
            file_names: HashMap::new(),
            first_new_id: doc.peek_next_id(),
            own_next_id: doc.peek_next_id(),
            own_definitions: symbols.chain(patterns).collect(),
            placed_files,
            baked_file: None,
            sized_from: Default::default(),
            staging: false,
            definition: None,
            instance: None,
            reductions: vec![],
            staging_fallbacks: vec![],
            own_resolution: Default::default(),
            lost: vec![],
            staged_images: vec![],
            live_left: vectorcraft_doc::live::max_generated(),
            live_raster: LiveRasterBudget {
                images: super::effects::MAX_IMAGE_DRAWS,
                pixels: super::super::menucmds::MAX_PIXELS as u64,
                placements: super::effects::MAX_IMAGE_DRAWS,
                clips: true,
                mixing: Mixing::Kept,
                inks: which == Which::All,
                masks: which.writes_masks(),
            },
            unstaged: Default::default(),
            live_groups: Default::default(),
            reserved: false,
            members_left: Default::default(),
            placed_symbols: vec![],
            overridden_symbols: Default::default(),
            symbols: Default::default(),
            defining: false,
            keeps_parts: false,
            placed_rasters: Default::default(),
            instance_images: Default::default(),
            placements_left: vectorcraft_doc::live::max_generated(),
            groups_live: false,
            refused_group: None,
            svg_previews: None,
            art_left: vectorcraft_render::effects::ArtAllowance::new(vectorcraft_doc::live::max_generated()),
            keeps_live: false,
            reshaping: false,
            blends_lost: Default::default(),
            inks_mixed: Default::default(),
            alone: None,
            prepared_masks: HashMap::new(),
            mask_order: VecDeque::new(),
            split_losses: HashMap::new(),
        }
    }

    /// Number the flattening's pieces after the objects in the files mounted in `doc` and in its symbols
    /// and patterns: a file has ids of its own, which can be higher than those the document gives out.
    /// Call this before any piece is made, and make the pieces in a document that
    /// [`Self::reserve_piece_ids`] or [`Self::with_piece_ids`] prepared.
    pub fn number_pieces_after(&mut self, doc: &Document) {
        let mut last = 0;
        let mut see = |art: &Node| vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| last = last.max(n.id.0));
        doc.symbols.iter().for_each(|symbol| see(&symbol.art));
        doc.patterns.iter().flat_map(|pattern| &pattern.art).for_each(|art| see(art));
        doc.placed_files_where(|art| {
            see(art);
            false
        });
        self.first_new_id = self.first_new_id.max(last.saturating_add(1));
    }

    /// Make `doc` give out only ids for pieces from here on.
    pub fn reserve_piece_ids(&mut self, doc: &mut Document) {
        doc.reserve_ids(self.first_new_id);
        // A document reserves ids up to a limit.
        self.first_new_id = self.first_new_id.min(doc.peek_next_id());
    }

    /// A copy of `doc` after [`Self::reserve_piece_ids`]. `None` when `doc` gives out only such ids.
    pub fn with_piece_ids(&mut self, doc: &Document) -> Option<Document> {
        if doc.peek_next_id() >= self.first_new_id {
            return None;
        }
        let mut out = doc.clone();
        self.reserve_piece_ids(&mut out);
        Some(out)
    }

    /// Run `make` on the art of the placed file `key`, as [`Self::in_shared_art`] does.
    pub fn in_placed_file<T>(&mut self, key: &str, make: impl FnOnce(&mut Self) -> T) -> T {
        self.file = Some(key.to_owned());
        let made = self.in_shared_art(key, None, make);
        self.file = None;
        made
    }

    /// Ids from here on are of no object that a resolution warning can name in the art being looked at.
    /// In the document's own layers, symbols and patterns, those include the objects of a placed file
    /// whose art baking put there with the ids of the file.
    fn first_unnamed_id(&self) -> u64 {
        let own = self.file.is_none() && self.definition.as_ref().is_none_or(|definition| definition.own);
        if own { self.own_next_id } else { self.first_new_id }
    }

    /// The key of the placed file being prepared, before making a copy for opacity masks.
    fn source_file(&self) -> Option<String> {
        let key = self.file.as_ref()?;
        match self.mask_sources.get(&SharedArt::File(key.clone())) {
            Some(SharedArt::File(source)) => Some(source.clone()),
            _ => Some(key.clone()),
        }
    }

    /// The source of the placed file, symbol or pattern being prepared. `None` in the layers.
    fn shared_art(&self) -> Option<SharedArt> {
        if self.file.is_some() {
            self.source_file().map(SharedArt::File)
        } else {
            let (pattern, name) = &self.definition.as_ref()?.source;
            Some(if *pattern { SharedArt::Pattern(name.clone()) } else { SharedArt::Symbol(name.clone()) })
        }
    }

    /// Run `make` on `n`, marking the wrapper where baking puts the art of a placed file. Rewalking
    /// the wrapper preserves that context. Copies of a definition keep its wrapper ids. The art of a
    /// symbol instance reports through the instance.
    pub fn in_object<T>(&mut self, n: &Node, make: impl FnOnce(&mut Self) -> T) -> T {
        let around = self.baked_file;
        let own = self.file.is_none() && self.instance.is_none();
        if around.is_none() && own && !matches!(n.kind, NodeKind::PlacedDocument(_)) {
            let placed = match &self.definition {
                Some(definition) => self.placed_files.1.get(&definition.source),
                None => Some(&self.placed_files.0),
            };
            self.baked_file = placed.is_some_and(|ids| ids.contains(&n.id)).then_some((n.id, true));
        }
        let made = make(self);
        self.baked_file = around;
        made
    }

    /// Run `make` on a container's members. The members of a baked wrapper use the placed file's ids,
    /// including when a member shares the wrapper's id.
    pub fn in_members<T>(&mut self, make: impl FnOnce(&mut Self) -> T) -> T {
        let around = self.baked_file;
        self.baked_file = around.map(|(file, _)| (file, false));
        let made = make(self);
        self.baked_file = around;
        made
    }

    /// Whether `id`, of an object being looked at, is one that the object has in a placed file whose art
    /// baking put there.
    fn in_baked_file(&self, id: NodeId) -> bool {
        self.baked_file.is_some_and(|(file, whole)| !whole || file != id)
    }

    /// Run `make` on the opacity mask of `n`. The mask of the group that holds the art of a placed file is
    /// one of the document.
    pub fn in_mask_of<T>(&mut self, n: NodeId, make: impl FnOnce(&mut Self) -> T) -> T {
        let around = self.baked_file;
        self.baked_file = around.filter(|(file, whole)| !whole || *file != n);
        let made = make(self);
        self.baked_file = around;
        made
    }

    /// Run `make` on the art of the symbol `name`, or the pattern `name` with `pattern`, as
    /// [`Self::in_shared_art`] does. Staged images count under the source name of a copy. Later images
    /// count under the name that the prepared art draws. Both use the source's object ids.
    pub fn in_definition<T>(&mut self, pattern: bool, name: &str, make: impl FnOnce(&mut Self) -> T) -> T {
        let base_name = if pattern { name } else { self.sized_from.get(name).map_or(name, String::as_str) };
        let art = if pattern { SharedArt::Pattern(base_name.to_owned()) } else { SharedArt::Symbol(base_name.to_owned()) };
        let source = match self.mask_sources.get(&art).unwrap_or(&art) {
            SharedArt::Symbol(name) => (false, name.clone()),
            SharedArt::Pattern(name) => (true, name.clone()),
            SharedArt::File(_) => (pattern, base_name.to_owned()),
        };
        let own = self.own_definitions.contains(&source);
        let key = if self.staging { source.clone() } else { (pattern, name.to_owned()) };
        let definition = Definition { staged: self.staging, own, key, source };
        self.in_shared_art(name, Some(definition), make)
    }

    /// Run `make` on the art of the symbol, pattern or placed file `name`: as [`Self::in_mask`] when it is
    /// one of `mask_definitions`. Copies report their own decode losses and resolution reductions.
    fn in_shared_art<T>(&mut self, name: &str, definition: Option<Definition>, make: impl FnOnce(&mut Self) -> T) -> T {
        self.placed_rasters.clear();
        self.clear_prepared_masks();
        let symbol = definition.as_ref().is_some_and(|made| !made.key.0);
        let enclosing = (self.defining, self.keeps_parts);
        // A pattern can have the name of a symbol.
        (self.defining, self.keeps_parts) = (true, symbol && self.overridden_symbols.contains(name));
        let around = std::mem::replace(&mut self.definition, definition);
        let made = if self.mask_definitions.contains(name) { self.in_mask(make) } else { make(self) };
        (self.defining, self.keeps_parts) = enclosing;
        self.definition = around;
        made
    }

    /// Run `make` without recording the resolution reductions it finds.
    pub fn without_reductions<T>(&mut self, make: impl FnOnce(&mut Self) -> T) -> T {
        let reductions = self.reductions.len();
        let made = make(self);
        self.reductions.truncate(reductions);
        made
    }

    /// Run `make` on the art of the symbol that instance `instance` shows, made for that instance alone.
    /// The members of the art keep their ids, which are not those of objects in the layers, so its
    /// reductions note the instance: the outermost one, when the art shows other symbols. An instance in
    /// the art of a placed file that baking put there is no object of the document, and is not noted.
    pub fn in_instance<T>(&mut self, instance: NodeId, make: impl FnOnce(&mut Self) -> T) -> T {
        let around = self.instance;
        self.instance = around.or_else(|| (!self.in_baked_file(instance)).then_some(instance));
        let made = make(self);
        self.instance = around;
        made
    }

    /// Keep the reductions that `shows` returns `true` for, given the object, or the symbol instance
    /// that its image was made for ([`Self::in_instance`]), and the symbol or pattern that it is in,
    /// `None` for an object in the layers. Those of the objects in a placed file are kept when
    /// `shows_file` returns `true` for the source key of the file.
    pub fn keep_reductions(&mut self, shows: impl Fn(NodeId, Option<&Definition>) -> bool, shows_file: impl Fn(&str) -> bool) {
        self.reductions.retain(|reduction| match &reduction.file {
            Some(file) => shows_file(file),
            None => shows(reduction.instance.unwrap_or(reduction.id), reduction.definition.as_ref()),
        });
    }

    /// Look for staged symbol copies in the artwork prepared for output.
    pub(super) fn use_staged_symbol_copies(&mut self, copies: &HashMap<String, String>) {
        for definition in self.reductions.iter_mut().filter_map(|reduction| reduction.definition.as_mut()) {
            if !definition.key.0
                && let Some(copy) = copies.get(&definition.key.1)
            {
                definition.key.1.clone_from(copy);
                definition.staged = false;
            }
        }
    }

    /// What the images made now keep of the spot plates of images.
    pub fn kept_plates(&self) -> KeptPlates {
        match &self.spot_plates {
            None => KeptPlates::All,
            Some(plates) if plates.is_empty() => KeptPlates::Composite,
            Some(_) => KeptPlates::OfJob,
        }
    }

    /// Run `make` on the art of an opacity mask, which no plate separates: its images show it as the
    /// canvas does, and the images in it in their composite colors. The mask is no element of a knockout
    /// group around the masked object, and the effects around that object do not reshape it.
    pub fn in_mask<T>(&mut self, make: impl FnOnce(&mut Self) -> T) -> T {
        let spot_plates = self.spot_plates.replace(BTreeSet::new());
        let enclosing = std::mem::replace(&mut self.knocked_out, false);
        let reshaping = std::mem::replace(&mut self.reshaping, false);
        let placed_rasters = std::mem::take(&mut self.placed_rasters);
        let made = make(self);
        self.placed_rasters = placed_rasters;
        self.reshaping = reshaping;
        self.knocked_out = enclosing;
        self.spot_plates = spot_plates;
        made
    }

    /// Reuse the result when several separated paint parts draw the same mask. Each pass uses
    /// fixed definitions. A result with new warnings or changed generation budget stays per use, as does
    /// a mask in the art of a placed instance, where instances of the same symbol stay instances.
    pub fn prepare_mask(&mut self, mask: &OpacityMask, make: impl FnOnce(&mut Self) -> Option<Node>) -> Option<Arc<Node>> {
        let with_visibility = |art| Arc::new(Node { visible: mask.art.visible, ..art });
        if vectorcraft_doc::live::copy_room_limited() || !self.placed_symbols.is_empty() {
            return self.in_mask(make).map(with_visibility);
        }
        let work = super::effects::raster_staging_work();
        let key = (mask.id(), self.groups_live, self.keeps_live, self.art_left, work);
        if let Some(prepared) = self.prepared_masks.get(&key) {
            super::effects::replay_raster_staging_losses(prepared.losses);
            return prepared.art.clone();
        }
        let before = (self.checkpoint(), self.art_left, self.live_left, self.live_raster, work);
        let losses = super::effects::raster_staging_losses();
        let art = self.in_mask(make).map(with_visibility);
        let after = (self.checkpoint(), self.art_left, self.live_left, self.live_raster, super::effects::raster_staging_work());
        if before == after && !vectorcraft_doc::cancel::is_cancelled() {
            if self.mask_order.len() == 256
                && let Some(oldest) = self.mask_order.pop_front()
            {
                self.prepared_masks.remove(&oldest);
            }
            let after = super::effects::raster_staging_losses();
            let losses = (after.0.saturating_sub(losses.0), after.1.saturating_sub(losses.1), after.2.saturating_sub(losses.2));
            self.prepared_masks.insert(key, PreparedMask { _source: Arc::downgrade(&mask.art), art: art.clone(), losses });
            self.mask_order.push_back(key);
        }
        art
    }

    pub fn clear_prepared_masks(&mut self) {
        self.prepared_masks.clear();
        self.mask_order.clear();
    }

    pub fn track_svg_previews(&mut self, doc: &Document) {
        if doc.images.values().any(vectorcraft_doc::ImageBlob::is_proxy) || super::super::links::with_brush_art(doc).has_placed() {
            self.svg_previews = Some(Default::default());
        }
    }

    pub fn record_svg_previews(&mut self, doc: &Document, source: &Node, images: &[Node]) {
        if self.svg_previews.is_none() && self.blends_lost.is_empty() && self.inks_mixed.is_empty() {
            return;
        }
        let (fallbacks, inputs) = super::super::fonts::rasterized_fallbacks(doc, source);
        if inputs.iter().any(|key| self.blends_lost.contains_key(key)) {
            images.iter().for_each(|image| note_images(&mut self.blends_lost, doc, image));
        }
        // An image in process colors alone puts no spot ink where the mixed color has none.
        if inputs.iter().any(|key| self.inks_mixed.contains_key(key)) {
            images.iter().filter(|image| has_ink_image(image)).for_each(|image| note_images(&mut self.inks_mixed, doc, image));
        }
        let Some(report) = &mut self.svg_previews else { return };
        let mut sources = PreviewSources {
            keys: fallbacks.images,
            limited: fallbacks.image_read_limit,
            placed: fallbacks.placed,
            placed_limited: fallbacks.placed_read_limit,
            placed_without_file: fallbacks.placed_without_file,
        };
        // A staged Rasterize image can itself be drawn into a subsequent effect image.
        for input in inputs {
            if let Some(generated) = report.generated.get(&input) {
                sources.extend(&generated.sources);
            }
        }
        if sources.is_empty() {
            return;
        }
        let sources = Arc::new(sources);
        for image in images {
            image.walk(&mut |n| {
                if let NodeKind::Image(im) = &n.kind
                    && let Some(blob) = doc.image_blob(im)
                {
                    let entry = GeneratedPreview { bytes: blob.bytes.clone(), sources: sources.clone() };
                    report.generated.insert(im.key.clone(), entry);
                }
            });
        }
    }

    pub fn record_blend_loss(&mut self, doc: &Document, image: &Node) {
        note_images(&mut self.blends_lost, doc, image);
    }

    /// Note that `image` mixes a stain by the amounts of each ink, if it is `mixed`.
    pub fn record_ink_mix(&mut self, doc: &Document, image: &Node, mixed: bool) {
        if mixed {
            note_images(&mut self.inks_mixed, doc, image);
        }
    }

    /// Note that the images in `image` have the resolution their Rasterize effect asks for, so that
    /// [`Self::record`] does not take a lower one for the cap's.
    pub fn keep_resolution(&mut self, image: &Node) {
        image.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                self.own_resolution.insert(im.key.clone());
            }
        });
    }

    /// Note `image` (made in `doc` for the raster effects of `original`) when the cap lowered its
    /// resolution below the one it was asked for ([`super::image_scale`]): an image, or a group of
    /// images of one resolution. One that [`Self::keep_resolution`] noted has the resolution it was
    /// asked for. A copy of a placed file records the source key.
    pub fn record(&mut self, doc: &Document, original: &Node, image: &Node) {
        if let NodeKind::Group { children, clip: false } = &image.kind {
            if let Some(first) = children.first() {
                self.record(doc, original, first);
            }
        } else if let NodeKind::Image(image) = &image.kind
            && !self.own_resolution.contains(&image.key)
        {
            // The length of a pixel row's step, which stays the same when the image is turned or
            // reflected.
            let [a, b, ..] = image.xf.as_coeffs();
            let achieved_ppi = 72.0 / a.hypot(b);
            let requested_ppi = super::image_scale(doc, original) * 72.0;
            if achieved_ppi + 1e-6 < requested_ppi {
                let (id, name) = (original.id, original.name.clone());
                let (file, definition, instance) = (self.source_file(), self.definition.clone(), self.instance);
                let limit = limit_met(image);
                let in_baked_file = self.in_baked_file(id);
                let file_name =
                    self.file.as_ref().and_then(|key| self.file_names.entry(key.clone()).or_insert_with(|| placed_file_name(doc, key)).clone());
                self.reductions.push(Reduction {
                    file,
                    file_name,
                    id,
                    in_baked_file,
                    name,
                    definition,
                    instance,
                    requested_ppi,
                    achieved_ppi,
                    limit,
                });
            }
        }
    }

    /// Note the images that failed to decode since [`vectorcraft_render::decode_failures`] was
    /// `before`, while the raster effects of `original` were drawn. In the copy of a placed file that
    /// opacity masks show, they are of the source, whose key the document has.
    pub fn record_lost(&mut self, original: &Node, before: u64) {
        let images = DecodeFailures::since(before);
        if images.any() {
            let loss = self.loss_of(original, images);
            self.lost.push(loss);
        }
    }

    /// `images` lost by `original`, an object of the art being looked at or a piece of one.
    fn loss_of(&self, original: &Node, images: DecodeFailures) -> ObjectLoss {
        let (id, art, instance) = (original.id, self.shared_art(), self.instance);
        ObjectLoss { art, id, piece: id.0 >= self.first_new_id, instance, own: self.is_own(instance.unwrap_or(id)), images }
    }

    /// Whether `id`, of an object being looked at, is one that the document itself gave the object.
    fn is_own(&self, id: NodeId) -> bool {
        let own_art = self.file.is_none() && self.definition.as_ref().is_none_or(|definition| definition.own);
        own_art && id.0 < self.own_next_id && !self.in_baked_file(id)
    }

    /// The losses of a finished flattening. One made for an instance that the flattening made, and that no
    /// object of the document is around, counts with its own object.
    fn settled(&self, mut losses: Vec<ObjectLoss>) -> Vec<ObjectLoss> {
        for loss in &mut losses {
            loss.instance = loss.instance.filter(|id| id.0 < self.first_new_id);
        }
        losses
    }

    /// The images that each object lost, for [`super::LostImages`].
    pub fn take_lost(&mut self) -> Vec<ObjectLoss> {
        let lost = std::mem::take(&mut self.lost);
        self.settled(lost)
    }

    /// The first id of the pieces that the flattening makes. No object of the document or of a placed file
    /// has it or a higher one.
    pub fn first_piece_id(&self) -> u64 {
        self.first_new_id
    }

    /// Note that `original` stays live, as staging has no room for its turned images. In the copy of a
    /// placed file that opacity masks show, it is of the source, as for [`Self::record_lost`].
    pub fn record_staging_fallback(&mut self, original: &Node) {
        if !vectorcraft_doc::cancel::is_cancelled() {
            self.staging_fallbacks.push(self.loss_of(original, DecodeFailures::default()));
            self.unstaged.insert((self.file.clone(), original.id));
        }
    }

    /// Whether [`Self::record_staging_fallback`] noted object `id` of the art being looked at.
    pub fn is_unstaged(&self, id: NodeId) -> bool {
        !self.unstaged.is_empty() && self.unstaged.contains(&(self.file.clone(), id))
    }

    /// How many reductions, objects with lost images, and staging fallbacks are recorded.
    pub fn checkpoint(&self) -> (usize, usize, usize) {
        (self.reductions.len(), self.lost.len(), self.staging_fallbacks.len())
    }

    /// Drop what was recorded since `checkpoint`, for art that the export does not use.
    pub fn forget_since(&mut self, (reductions, lost, staging_fallbacks): (usize, usize, usize)) {
        self.reductions.truncate(reductions);
        self.lost.truncate(lost);
        self.staging_fallbacks.truncate(staging_fallbacks);
    }

    /// Give the reductions, lost images and staging fallbacks recorded since `checkpoint` on pieces
    /// the flattening made to `original`, a document object (the innermost one, as the walk returns
    /// from it). A reduction on a piece with the id of `original` but no name takes its name. The
    /// symbol instances that all of these note also become `original`, when it is not in the art
    /// of one. A reduction on an object of a placed file that baking put into the document's own art goes
    /// to the object of the document around it, which the warning can name. A lost image or fallback stays
    /// with the object of the file, as it counts only where that object prints.
    pub fn attribute_since(&mut self, (reductions, lost, staging_fallbacks): (usize, usize, usize), original: &Node) {
        if original.id.0 < self.first_new_id {
            let (around_instances, own, first_piece) = (self.instance.is_none(), self.is_own(original.id), self.first_new_id);
            let fallbacks = self.staging_fallbacks.iter_mut().skip(staging_fallbacks);
            for loss in self.lost.iter_mut().skip(lost).chain(fallbacks) {
                if loss.piece {
                    (loss.id, loss.piece) = (original.id, false);
                    loss.own = if loss.instance.is_none() { own } else { loss.own };
                }
                if around_instances && loss.instance.is_some_and(|id| id.0 >= first_piece) {
                    (loss.instance, loss.own) = (Some(original.id), own);
                }
            }
        }
        let first_unnamed = self.first_unnamed_id();
        let generated = |id: NodeId| id.0 >= first_unnamed;
        if generated(original.id) || self.in_baked_file(original.id) {
            return;
        }
        let around_instances = self.instance.is_none();
        for reduction in self.reductions.iter_mut().skip(reductions) {
            if around_instances && reduction.instance.is_some_and(generated) {
                reduction.instance = Some(original.id);
            }
            if generated(reduction.id) || reduction.in_baked_file || (reduction.id == original.id && reduction.name.is_none()) {
                reduction.in_baked_file = false;
                reduction.id = original.id;
                reduction.name.clone_from(&original.name);
            }
        }
    }

    /// A warning for each object with a reduced image, about the image that got the smallest share of
    /// the resolution it was asked for, one when images lose a blend mode and one when images mix a stain
    /// by the amounts of each ink.
    pub fn warnings(self) -> Vec<String> {
        let mut warnings = reduction_warnings(self.reductions);
        warnings.extend(self.unsized_symbols.then(|| UNSIZED_SYMBOLS.to_owned()));
        warnings.extend((!self.blends_lost.is_empty()).then(|| super::BLENDS_LOST.to_string()));
        warnings.extend((!self.inks_mixed.is_empty()).then(|| super::INKS_MIXED.to_string()));
        warnings
    }

    /// The objects with more turned images than staging makes ([`unturned_warning`]), each once for every
    /// symbol instance that it was staged for, for [`super::LostImages`] to warn about. An object of the
    /// document and one of a placed file with the same id are both listed ([`ObjectLoss::own`]).
    pub fn take_unturned(&mut self) -> Vec<ObjectLoss> {
        let fallbacks = std::mem::take(&mut self.staging_fallbacks);
        let mut objects = self.settled(fallbacks);
        let mut seen = HashSet::new();
        objects.retain(|object| seen.insert((object.art.clone(), object.id, object.instance, object.own)));
        objects
    }
}

/// The warning about `count` objects with more turned images than staging makes.
pub(super) fn unturned_warning(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some(
            "One object holds more turned images than the export can make, so its images can be left out or look \
             different from those on the canvas."
                .into(),
        ),
        _ => Some(format!(
            "{count} objects hold more turned images than the export can make, so their images can be left out or look \
             different from those on the canvas."
        )),
    }
}

/// A warning for each object in `reductions`, about its image that got the smallest share of the
/// resolution it was asked for. An object of a placed file is named with the name of the file.
pub(super) fn reduction_warnings(reductions: impl IntoIterator<Item = Reduction>) -> Vec<String> {
    let mut lowest: Vec<Reduction> = vec![];
    for reduction in reductions {
        if let Some(existing) = lowest.iter_mut().find(|r| r.id == reduction.id && r.file == reduction.file) {
            if reduction.share() < existing.share() {
                *existing = reduction;
            }
        } else {
            lowest.push(reduction);
        }
    }
    let warning = |r: Reduction| {
        // The id and the names are one value of the message, so a catalog can match it.
        let name = r.name.map(|name| format!(" ({name})")).unwrap_or_default();
        // A file has ids of its own, which objects of the document and of other files can have too.
        let file = r.file_name.map(|file| format!(" [{file}]")).unwrap_or_default();
        let object = format!("{}{name}{file}", r.id.0);
        let (requested, achieved, limit) = (r.requested_ppi, r.achieved_ppi, r.limit);
        format!("raster effects on object {object}: requested {requested:.1} ppi, achieved {achieved:.1} ppi due to the {limit}")
    };
    lowest.into_iter().map(warning).collect()
}

/// Whether `image` holds the image of a spot ink, colorized with its swatch ([`super::spots::group`]).
fn has_ink_image(image: &Node) -> bool {
    let mut found = false;
    image.walk(&mut |n| found |= n.extras().colorize.is_some());
    found
}

/// Add the images of `doc` in `image` to `noted`.
fn note_images(noted: &mut BlendLosses, doc: &Document, image: &Node) {
    image.walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind
            && let Some(blob) = doc.image_blob(im)
        {
            noted.insert(im.key.clone(), blob.bytes.clone());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Affine;
    use vectorcraft_doc::{LinkInfo, PageBox, PlacedDocument};

    #[test]
    fn placed_files_are_found_through_nested_shared_masks() {
        let placed_id = NodeId(1);
        let placed = PlacedDocument {
            link: LinkInfo::new("placed.vectorcraft"),
            key: "placed".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 10.0,
            height: 10.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut levels = vec![Arc::new(Node::new(placed_id, NodeKind::PlacedDocument(Box::new(placed))))];
        for level in 0..40 {
            let id = 2 + 3 * level;
            let mask = OpacityMask { art: Arc::clone(levels.last().unwrap()), clip: true, invert: false, disabled: true, linked: true };
            let first = Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())));
            let second = Node::group(NodeId(id + 1), vec![]).with_mask(Some(Box::new(mask)));
            levels.push(Arc::new(Node::group(NodeId(id + 2), vec![Arc::new(first), Arc::new(second)])));
        }

        let ids = placed_files_in(std::slice::from_ref(levels.last().unwrap()));
        // Dropping outer levels first keeps destruction from recursing through the mask chain.
        levels.into_iter().rev().for_each(drop);
        assert_eq!(ids, HashSet::from([placed_id]));
    }

    #[test]
    fn mask_preparation_reuses_only_results_in_the_same_context() {
        let mask = OpacityMask::new(Node::group(NodeId(2), vec![]), true);
        let doc = Document::new(10.0, 10.0);
        let mut report = FlattenReport::new(Which::All, &doc);
        let prepare = |_: &mut FlattenReport| Some(Node::group(NodeId(3), vec![]));
        let first = report.prepare_mask(&mask, prepare).unwrap();
        let shared = report.prepare_mask(&mask, |_| panic!("identical mask prepared twice")).unwrap();
        assert!(Arc::ptr_eq(&first, &shared));

        report.groups_live = true;
        let limited = report
            .prepare_mask(&mask, |report| {
                report.art_left = super::super::effects::ArtAllowance::new(vectorcraft_doc::live::max_generated() - 1);
                Some(Node::group(NodeId(4), vec![]))
            })
            .unwrap();
        assert_eq!(limited.id, NodeId(4));
        let retry = report.prepare_mask(&mask, prepare).unwrap();
        assert_eq!(retry.id, NodeId(3));
        assert!(!Arc::ptr_eq(&retry, &first));

        let (limited, _) =
            vectorcraft_doc::live::with_copy_room(10, || report.prepare_mask(&mask, |_| Some(Node::group(NodeId(5), vec![]))).unwrap());
        assert_eq!(limited.id, NodeId(5));
    }

    /// A pattern with the name of a symbol whose instances change its parts does not keep its parts.
    #[test]
    fn a_pattern_named_like_an_overridden_symbol_does_not_keep_its_parts() {
        let mut report = FlattenReport::new(Which::All, &Document::new(10.0, 10.0));
        report.overridden_symbols.insert("Mark".into());
        assert!(report.in_definition(false, "Mark", |report| report.keeps_parts));
        assert!(!report.in_definition(true, "Mark", |report| report.keeps_parts));
        assert!(!report.keeps_parts);
    }

    #[test]
    fn a_shared_mask_reports_the_same_staging_loss_for_each_use() {
        let mask = OpacityMask::new(Node::group(NodeId(2), vec![]), true);
        let doc = Document::new(10.0, 10.0);
        let mut report = FlattenReport::new(Which::All, &doc);
        let (group_losses, _, refusals) = super::super::effects::raster_staging_losses();
        let first = report.prepare_mask(&mask, |_| {
            super::super::effects::replay_raster_staging_losses((1, 0, 2));
            None
        });
        let second = report.prepare_mask(&mask, |_| panic!("unchanged staging allowance must reuse the mask"));
        assert!(first.is_none() && second.is_none());
        assert_eq!(super::super::effects::raster_staging_losses().0, group_losses + 2);
        assert_eq!(super::super::effects::raster_staging_losses().2, refusals + 4);
    }

    fn image(ppi: f64) -> Node {
        Node::new(
            NodeId(999),
            NodeKind::Image(Box::new(ImageObject {
                key: "effect".into(),
                width: 8000,
                height: 8000,
                xf: Affine::scale(72.0 / ppi),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        )
    }

    /// Draws an image that cannot be decoded for the raster effects of `original`, and notes it.
    fn lose_image(doc: &mut Document, original: &Node, report: &mut FlattenReport) {
        let mut source = image(72.0);
        let NodeKind::Image(im) = &mut source.kind else { panic!("an image") };
        (im.width, im.height) = (10, 10);
        doc.images.insert(im.key.clone(), ImageBlob::png(b"\x89PNG\r\n\x1a\n".to_vec()));
        let before = vectorcraft_render::decode_failures();
        super::super::render(
            doc,
            source,
            craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0),
            1.0,
            vectorcraft_render::RenderOptions { anti_alias: vectorcraft_render::AntiAlias::None, ..Default::default() },
        );
        report.record_lost(original, before);
    }

    #[test]
    fn a_mask_definition_keeps_its_decode_losses_under_the_source_id() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        let source = Node::group(doc.alloc_id(), vec![]);
        let mut report = FlattenReport::new(Which::All, &doc);
        report.mask_definitions.insert("Mask copy".into());
        report.in_definition(false, "Mask copy", |report| {
            lose_image(&mut doc, &source, report);
            report.record(&doc, &source, &image(36.0));
        });
        assert!(matches!(&report.lost[..], [loss] if loss.id == source.id && loss.images.any()));

        // In the copy of a placed file, a loss names the file that the copy is made of.
        report.lost.clear();
        report.mask_sources.insert(SharedArt::File("File copy".into()), SharedArt::File("File".into()));
        for key in ["File copy", "File"] {
            report.file = Some(key.into());
            lose_image(&mut doc, &source, &mut report);
        }
        let files: Vec<Option<SharedArt>> = report.lost.iter().map(|loss| loss.art.clone()).collect();
        assert_eq!(files, [(); 2].map(|()| Some(SharedArt::File("File".into()))));
        let warnings = report.warnings();
        let object = format!("object {}:", source.id.0);
        assert!(matches!(&warnings[..], [w] if w.contains(&object) && w.contains("achieved 36.0 ppi")), "{warnings:?}");
    }

    #[test]
    fn lowest_resolution_is_reported_when_multiple_images_belong_to_one_object() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 2400.0;
        let original = &doc.layers[0];
        let mut report = FlattenReport::new(Which::All, &doc);

        for ppi in [1800.0, 1200.0, 1500.0] {
            report.record(&doc, original, &image(ppi));
        }

        let warnings = report.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("achieved 1200.0 ppi"), "{:?}", warnings);
    }

    /// The fills and strokes of one object can ask for different resolutions. Its warning gives the
    /// request and the result of the image that got the smallest share of its resolution.
    #[test]
    fn the_image_reduced_the_most_is_reported_with_the_resolution_it_asked_for() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 72.0;
        let plain = Node::group(NodeId(7), vec![]);
        let mut fine = plain.clone();
        let params = serde_json::json!({"useDocumentResolution": false, "resolution": 600});
        fine.appearance.effects = vec![vectorcraft_doc::Effect { id: super::super::effects::RASTERIZE.into(), params, visible: true }];
        for order in [[(&plain, 60.0), (&fine, 100.0)], [(&fine, 100.0), (&plain, 60.0)]] {
            let mut report = FlattenReport::new(Which::All, &doc);
            for (original, ppi) in order {
                report.record(&doc, original, &image(ppi));
            }
            let warnings = report.warnings();
            assert!(matches!(&warnings[..], [w] if w.contains("requested 600.0 ppi, achieved 100.0 ppi")), "{warnings:?}");
        }
    }

    /// Objects of the document and of each placed file can have the same id, and each has a warning.
    #[test]
    fn objects_of_different_files_with_one_id_have_a_warning_each() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        let mut report = FlattenReport::new(Which::All, &doc);
        for (file, ppi) in [(None, 150.0), (Some("one"), 100.0), (Some("one"), 75.0), (Some("two"), 50.0)] {
            report.file = file.map(str::to_owned);
            report.record(&doc, &doc.layers[0], &image(ppi));
        }
        let warnings = report.warnings();
        let achieved: Vec<bool> = warnings.iter().zip(["150.0", "75.0", "50.0"]).map(|(w, ppi)| w.contains(ppi)).collect();
        assert_eq!((warnings.len(), achieved), (3, vec![true; 3]), "{warnings:?}");
    }

    /// A Transform effect after a Rasterize effect can turn or reflect the image.
    #[test]
    fn a_turned_or_reflected_image_has_the_resolution_of_its_pixels() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        let original = &doc.layers[0];
        let quarter_turn = Affine::rotate(std::f64::consts::FRAC_PI_2);
        for map in [Affine::FLIP_X, Affine::FLIP_Y, quarter_turn, Affine::rotate(0.5)] {
            let warnings = |ppi: f64| {
                let mut image = image(ppi);
                let NodeKind::Image(placed) = &mut image.kind else { panic!("an image") };
                placed.xf = map * placed.xf;
                let mut report = FlattenReport::new(Which::All, &doc);
                report.record(&doc, original, &image);
                report.warnings()
            };
            assert_eq!(warnings(300.0), Vec::<String>::new(), "{map:?}");
            let capped = warnings(150.0);
            assert!(matches!(&capped[..], [w] if w.contains("achieved 150.0 ppi")), "{map:?}: {capped:?}");
        }
    }

    #[test]
    fn parent_identity_is_reported_when_generated_pieces_are_attributed() {
        let doc = Document::new(100.0, 100.0);
        let original = &doc.layers[0];
        let generated = Node::group(NodeId(998), vec![]);
        let mut report = FlattenReport::new(Which::All, &doc);

        report.record(&doc, &generated, &image(36.0));
        report.attribute_since((0, 0, 0), original);

        let warnings = report.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(&format!("object {}", original.id.0)), "{:?}", warnings);
    }

    /// The symbols of a placed file can hold objects with ids that the document has not given out. A
    /// piece made of one gets an id that is on no object, and is reported under the object.
    #[test]
    fn a_piece_in_a_symbol_with_high_ids_is_reported_under_its_object() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        let object = Node::group(NodeId(1000), vec![]);
        let art = Arc::new(object.clone());
        let mut report = FlattenReport::new(Which::All, &doc);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art, dynamic: false });
        report.number_pieces_after(&doc);
        doc = report.with_piece_ids(&doc).expect("the document can give out the id of the object");
        let piece = Node::group(doc.alloc_id(), vec![]);
        assert_eq!(piece.id, NodeId(1001));
        assert!(report.with_piece_ids(&doc).is_none(), "its ids are past that of the object");
        report.in_definition(false, "Badge", |report| {
            report.record(&doc, &piece, &image(36.0));
            report.attribute_since((0, 0, 0), &object);
        });

        let warnings = report.warnings();
        assert!(matches!(&warnings[..], [w] if w.contains("object 1000:")), "{warnings:?}");
    }

    /// Baking a geometry effect puts the art of a placed file into the layers, symbols or patterns of
    /// the document, where an object of the file keeps its high id. Its resolution warning names the object
    /// of the document around it. In a symbol of the file, the warning names the object itself. An image
    /// that it lost stays with it, as a loss counts only where the object prints.
    #[test]
    fn file_art_baked_into_the_document_is_reported_under_the_object_around_it() {
        let in_file = Node::group(NodeId(1000), vec![]);
        for (definition, own) in [(None, true), (Some((false, "Own")), true), (Some((true, "Own tile")), true), (Some((false, "File")), false)] {
            let mut doc = Document::new(100.0, 100.0);
            doc.raster_effects_ppi = 300.0;
            let placed = Node::group(doc.alloc_id(), vec![]);
            let symbol = |name: &str, art: &Node| vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art.clone()), dynamic: false };
            doc.symbols.push(symbol("Own", &placed));
            doc.patterns.push(vectorcraft_doc::PatternDef::new("Own tile", vec![Arc::new(placed.clone())]));
            let mut report = FlattenReport::new(Which::All, &doc);
            doc.symbols.push(symbol("File", &in_file));
            report.number_pieces_after(&doc);
            let mut make = |report: &mut FlattenReport| {
                report.record(&doc, &in_file, &image(36.0));
                lose_image(&mut doc, &in_file, report);
                report.attribute_since((0, 0, 0), &in_file);
                report.attribute_since((0, 0, 0), &placed);
            };
            match definition {
                Some((pattern, name)) => report.in_definition(pattern, name, make),
                None => make(&mut report),
            }
            let lost: Vec<_> = report.lost.iter().map(|loss| (loss.id, loss.piece)).collect();
            assert_eq!(lost, [(in_file.id, false)], "{definition:?}");
            let expected = if own { placed.id } else { in_file.id };
            let warnings = report.warnings();
            assert!(matches!(&warnings[..], [w] if w.contains(&format!("object {}:", expected.0))), "{definition:?}: {warnings:?}");
        }
    }

    /// A loss in the copy of a symbol, pattern or file that opacity masks show is one of its source, also
    /// when it is of a piece that the flattening made.
    #[test]
    fn a_loss_in_a_masks_copy_is_noted_under_its_source() {
        let mut doc = Document::new(100.0, 100.0);
        let mut report = FlattenReport::new(Which::All, &doc);
        let piece = Node::group(NodeId(doc.peek_next_id()), vec![]);
        let kinds: [fn(String) -> SharedArt; 3] = [SharedArt::Symbol, SharedArt::Pattern, SharedArt::File];
        report.mask_sources = kinds.iter().map(|art| (art("copy".into()), art("source".into()))).collect();
        report.mask_definitions.insert("copy".into());
        report.in_definition(false, "copy", |report| lose_image(&mut doc, &piece, report));
        report.in_definition(true, "copy", |report| lose_image(&mut doc, &piece, report));
        report.in_placed_file("copy", |report| lose_image(&mut doc, &piece, report));
        report.in_definition(false, "other", |report| lose_image(&mut doc, &piece, report));

        let lost: Vec<_> = report.lost.iter().map(|loss| (loss.art.clone(), loss.piece)).collect();
        let [symbol, pattern, file] = kinds.map(|art| (Some(art("source".into())), true));
        assert_eq!(lost, [symbol, pattern, file, (Some(SharedArt::Symbol("other".into())), true)]);
    }

    /// Baking puts the art of a placed file into the document's layers in a group with the id of the placed
    /// file. The objects in it have low ids of the file, which the document can have too. The
    /// warning names the placed file, and that of an own object with the same id stays apart. The opacity
    /// mask of the placed file is art of the document.
    #[test]
    fn baked_file_art_with_the_id_of_another_object_is_reported_under_the_placed_file() {
        use super::super::tests::placing;
        use crate::cmd::fonts::PrintedObjects;

        let (mut doc, placed) = placing("engine-report-baked-file", 65, Document::new(100.0, 100.0), vec![]);
        doc.raster_effects_ppi = 300.0;
        let own = Node::group(doc.alloc_id(), vec![]);
        let in_mask = Node::group(doc.alloc_id(), vec![]);
        let in_unbaked_mask = Node::group(doc.alloc_id(), vec![]);
        let in_file = own.clone();
        // One has the id of the placed file itself.
        let mut same_id = Node::group(placed.id, vec![]);
        same_id.name = Some("In the file".into());
        let baked = Node::group(placed.id, vec![Arc::new(in_file.clone()), Arc::new(same_id.clone())]);
        let mut report = FlattenReport::new(Which::All, &doc);
        let walked = |report: &mut FlattenReport, object: &Node, ppi: f64| {
            let checkpoint = report.checkpoint();
            report.in_object(object, |report| {
                report.record(&doc, object, &image(ppi));
                report.record_staging_fallback(object);
                report.attribute_since(checkpoint, object);
            });
        };
        walked(&mut report, &own, 150.0);
        let checkpoint = report.checkpoint();
        report.in_object(&baked, |report| {
            report.in_members(|report| {
                walked(report, &in_file, 100.0);
                walked(report, &same_id, 90.0);
            });
            report.in_mask_of(baked.id, |report| walked(report, &in_mask, 75.0));
            let rewalk = report.checkpoint();
            report.in_object(&baked, |report| {
                report.in_mask_of(baked.id, |report| walked(report, &in_mask, 40.0));
                report.attribute_since(rewalk, &baked);
            });
            report.attribute_since(checkpoint, &baked);
        });
        // The placed file itself holds no art that baking put there.
        report.in_object(&placed, |report| walked(report, &in_unbaked_mask, 50.0));

        // The objects of the file are told from those of the document with the same ids.
        let of_document: Vec<_> = report.staging_fallbacks.iter().map(|loss| (loss.id, loss.own)).collect();
        let in_masks = [(in_mask.id, true), (in_mask.id, true), (in_unbaked_mask.id, true)];
        assert_eq!(of_document, [&[(own.id, true), (own.id, false), (placed.id, false)][..], &in_masks].concat());

        // Each of two objects with one id has the warning about turned images where it alone prints.
        let lost = super::super::LostImages::take(&mut report, vectorcraft_render::decode_failures());
        let printed = |ids: &[NodeId], in_file: &[NodeId]| PrintedObjects {
            ids: ids.iter().copied().collect(),
            in_files: HashMap::from([("placed".to_owned(), in_file.iter().copied().collect())]),
            ..PrintedObjects::default()
        };
        assert_eq!(lost.unturned_from(&printed(&[own.id], &[])), unturned_warning(1), "the object of the document");
        assert_eq!(lost.unturned_from(&printed(&[], &[own.id])), unturned_warning(1), "the object of the placed file");
        assert_eq!(lost.unturned_from(&printed(&[], &[in_mask.id])), None, "an id that only an object of the document has");

        let warnings = report.warnings();
        let expected = [(own.id, "150.0"), (placed.id, "90.0"), (in_mask.id, "40.0"), (in_unbaked_mask.id, "50.0")];
        assert_eq!(warnings.len(), expected.len(), "{warnings:?}");
        for (warning, (id, ppi)) in warnings.iter().zip(expected) {
            assert!(warning.contains(&format!("object {}:", id.0)) && warning.contains(&format!("achieved {ppi} ppi")), "{warnings:?}");
        }
    }

    /// A piece can keep the id of the object it is made of without its name.
    #[test]
    fn an_unnamed_piece_with_the_id_of_its_object_is_reported_under_its_name() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        let id = doc.alloc_id();
        let other = Node::group(doc.alloc_id(), vec![]);
        let mut original = Node::group(id, vec![]);
        original.name = Some("Logo".into());
        let mut report = FlattenReport::new(Which::All, &doc);

        report.record(&doc, &other, &image(150.0));
        report.record(&doc, &Node::group(id, vec![]), &image(72.0));
        report.attribute_since((0, 0, 0), &original);

        let warnings = report.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains(&format!("object {}:", other.id.0)), "another object keeps its own: {warnings:?}");
        assert!(warnings[1].contains(&format!("object {} (Logo):", id.0)), "{warnings:?}");
    }

    /// A symbol instance that the flattening made stands for the object it is a piece of, not for the
    /// member of the symbol's art that is reported.
    #[test]
    fn a_generated_instance_is_looked_up_as_the_object_around_it() {
        let mut doc = Document::new(100.0, 100.0);
        let member = Node::group(doc.alloc_id(), vec![]);
        let object = Node::group(doc.alloc_id(), vec![]);
        let mut report = FlattenReport::new(Which::All, &doc);
        let generated = NodeId(doc.peek_next_id());
        report.in_instance(generated, |report| {
            report.in_instance(NodeId(generated.0 + 1), |report| report.record(&doc, &member, &image(36.0)));
            report.attribute_since((0, 0, 0), &member);
        });
        report.attribute_since((0, 0, 0), &object);

        report.keep_reductions(|id, definition| id == object.id && definition.is_none(), |_| false);

        let warnings = report.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains(&format!("object {}:", member.id.0)), "{warnings:?}");
    }

    /// A symbol shown only by a mask counts by its source name in staging and by its copy's name in the output.
    #[test]
    fn a_coarse_image_in_a_symbol_that_only_a_mask_shows_is_reported() {
        let square = |id: u64| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 60.0, 60.0));
            Node::path(NodeId(id), shape, vectorcraft_doc::Appearance::default_art())
        };
        let mut shadowed = square(2000);
        let shadow = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true };
        shadowed.appearance.effects.push(shadow);
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art: Arc::new(shadowed.clone()), dynamic: false });
        let instance = Node::new(NodeId(2001), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
        let masked = square(2002).with_mask(Some(Box::new(OpacityMask::new(instance, true))));
        let masked_id = masked.id;
        doc.insert(doc.default_layer(), 0, masked).unwrap();

        let copied = super::super::masks::own_definitions(&doc, KeptPlates::OfJob).unwrap();
        let mask = copied.doc.node(masked_id).unwrap().extras().mask.as_deref().unwrap();
        let NodeKind::SymbolInstance { symbol: copy, .. } = &mask.art.kind else { panic!("a symbol instance") };
        assert_ne!(copy.as_str(), "Badge");
        let opts = vectorcraft_pdf::PdfOptions::default();
        for staging in [false, true] {
            let mut report = FlattenReport::new(Which::All, &doc);
            report.mask_definitions.clone_from(&copied.names);
            report.mask_sources.clone_from(&copied.sources);
            report.staging = staging;
            report.in_definition(false, copy, |report| report.record(&doc, &shadowed, &image(36.0)));

            let lost = super::super::LostImages::take(&mut report, vectorcraft_render::decode_failures());
            let mut warnings = vec![];
            lost.note_resolution_over(&doc, &copied.doc, None, crate::cmd::fileio::HiddenArtwork::Omitted, false, &mut warnings);
            assert!(matches!(&warnings[..], [w] if w.contains("object 2000:") && w.contains("achieved 36.0 ppi")), "{staging}: {warnings:?}");

            super::super::keep_written_reductions(&mut report, &doc, &copied.doc, &opts).unwrap();
            let warnings = report.warnings();
            assert!(matches!(&warnings[..], [w] if w.contains("object 2000:") && w.contains("achieved 36.0 ppi")), "{staging}: {warnings:?}");
        }
    }

    /// A placed file and its mask copy share the warning for the smallest share of the requested resolution.
    #[test]
    fn a_placed_file_and_its_mask_copy_share_a_resolution_warning() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        let source = Node::group(doc.alloc_id(), vec![]);
        let mut report = FlattenReport::new(Which::All, &doc);
        report.mask_definitions.insert("File copy".into());
        report.mask_sources.insert(SharedArt::File("File copy".into()), SharedArt::File("File".into()));
        for (file, ppi) in [("File", 72.0), ("File copy", 36.0)] {
            report.in_placed_file(file, |report| report.record(&doc, &source, &image(ppi)));
        }
        let objects =
            crate::cmd::fonts::PrintedObjects { in_files: HashMap::from([("File".into(), HashSet::from([source.id]))]), ..Default::default() };
        let lost = super::super::LostImages::take(&mut report, vectorcraft_render::decode_failures());
        let object = format!("object {}:", source.id.0);
        let warnings = lost.resolution_warnings(&doc, &objects, |_, _, _| false);
        assert!(matches!(&warnings[..], [w] if w.contains(&object) && w.contains("achieved 36.0 ppi")), "{warnings:?}");
        let warnings = report.warnings();
        assert!(matches!(&warnings[..], [w] if w.contains(&object) && w.contains("achieved 36.0 ppi")), "{warnings:?}");
    }

    /// A reduced image of an object in a placed file is reported where that object shows, and one of a piece
    /// that is no object where any of the file does. The objects have higher ids than the document gives
    /// out. The warning names the file, and two files with one name have a warning each.
    #[test]
    fn a_reduced_image_in_a_placed_file_is_reported_where_its_object_shows() {
        use super::super::tests::placing;
        use crate::cmd::fileio::HiddenArtwork;
        use craft_geom::Rect;

        let keys = ["engine-report-reduced-file", "engine-report-reduced-file-again"];
        let [near, far] = [(60, 10.0), (61, 70.0)].map(|(id, at)| {
            let shape = craft_geom::shapes::rectangle(Rect::new(at, at, at + 20.0, at + 20.0));
            Node::path(NodeId(id), shape, vectorcraft_doc::Appearance::default_art())
        });
        let [(mut doc, _), (again, mut placed_again)] =
            keys.map(|key| placing(key, 66, Document::new(100.0, 100.0), vec![near.clone(), far.clone()]));
        doc.raster_effects_ppi = 300.0;
        placed_again.id = doc.alloc_id();
        doc.images.insert(keys[1].into(), again.images.get(keys[1]).unwrap().clone());
        doc.insert(doc.default_layer(), 0, placed_again).unwrap();
        assert!(doc.peek_next_id() < near.id.0);

        let mut numbered = FlattenReport::new(Which::All, &doc);
        numbered.number_pieces_after(&doc.with_placed_art());
        let piece = Node::group(NodeId(numbered.first_piece_id()), vec![]);
        let (near_area, beside) = (Rect::new(0.0, 0.0, 45.0, 45.0), Rect::new(200.0, 0.0, 300.0, 100.0));
        for (object, files, area, expected) in [
            (&near, &keys[..1], near_area, 1),
            (&far, &keys[..1], near_area, 0),
            (&piece, &keys[..1], near_area, 1),
            (&piece, &keys[..1], beside, 0),
            (&near, &keys[..], near_area, 2),
        ] {
            let mut report = FlattenReport::new(Which::All, &doc);
            report.number_pieces_after(&doc.with_placed_art());
            for key in files {
                report.in_placed_file(key, |report| report.record(&doc, object, &image(36.0)));
            }
            let lost = super::super::LostImages::take(&mut report, vectorcraft_render::decode_failures());
            let mut warnings = vec![];
            lost.note_resolution_over(&doc, &doc, Some(&[area]), HiddenArtwork::Omitted, false, &mut warnings);
            let named: Vec<_> = warnings.iter().filter_map(|w| w.split(": ").next()).collect();
            let expected = vec![format!("raster effects on object {} [effects.vectorcraft]", object.id.0); expected];
            assert_eq!(named, expected, "object {:?} of {files:?} over {area:?}", object.id);
        }
    }

    /// A file that is placed in another one is named as the file around it is.
    #[test]
    fn a_file_placed_in_a_placed_file_has_its_name() {
        use super::super::tests::placing;

        let (outer, inner) = ("engine-report-file-around", "placed:engine-report-file-around/inner");
        let (read, mut visible) = placing(inner, 69, Document::new(100.0, 100.0), vec![Node::group(NodeId(2), vec![])]);
        let NodeKind::PlacedDocument(p) = &mut visible.kind else { panic!("a placed file") };
        p.key = "inner".into();
        let mut file = Document::new(100.0, 100.0);
        file.images.insert("inner".into(), read.images[inner].clone());
        let (doc, _) = placing(outer, 70, file, vec![visible]);
        let mounted = doc.with_placed_art();
        let names = [outer, inner, "missing"].map(|key| placed_file_name(&mounted, key));
        assert_eq!(names, [Some("effects.vectorcraft".to_owned()), Some("effects.vectorcraft".to_owned()), None]);
    }

    /// A file without opacity masks leaves out those in a placed file, and a symbol that only such a mask
    /// shows has no warning. An effect on the placed file draws its art with the masks into an image.
    #[test]
    fn a_symbol_in_an_omitted_mask_of_a_placed_file_is_reported_only_where_an_image_shows_it() {
        use super::super::tests::placing;

        let square = |id: u64| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 60.0, 60.0));
            Node::path(NodeId(id), shape, vectorcraft_doc::Appearance::default_art())
        };
        let strip = square(70);
        let mut file = Document::new(100.0, 100.0);
        file.symbols.push(vectorcraft_doc::Symbol { name: "Strip".into(), art: Arc::new(strip.clone()), dynamic: false });
        let instance = Node::new(NodeId(71), NodeKind::SymbolInstance { symbol: "Strip".into(), xf: Affine::IDENTITY });
        let masked = square(72).with_mask(Some(Box::new(OpacityMask::new(instance, true))));
        let (mut doc, placed) = placing("engine-report-omitted-mask", 67, file, vec![masked]);
        doc.raster_effects_ppi = 300.0;
        let mounted = doc.with_placed_art().symbols.iter().map(|symbol| symbol.name.clone()).find(|name| name.ends_with("Strip")).unwrap();

        let tiny = Which::Pixel { cmyk: false, filters: false };
        for rasterized in [false, true] {
            if rasterized {
                let effect = vectorcraft_doc::Effect { id: super::super::effects::RASTERIZE.into(), params: serde_json::json!({}), visible: true };
                doc.node_mut(placed.id).unwrap().appearance.effects.push(effect);
            }
            for (omit_masks, expected) in [(true, usize::from(rasterized)), (false, 1)] {
                let mut report = FlattenReport::new(tiny, &doc);
                report.staging = true;
                report.in_definition(false, &mounted, |report| report.record(&doc, &strip, &image(36.0)));
                let lost = super::super::LostImages::take(&mut report, vectorcraft_render::decode_failures());
                let mut warnings = vec![];
                lost.note_resolution_over(&doc, &doc, None, crate::cmd::fileio::HiddenArtwork::Omitted, omit_masks, &mut warnings);
                let named = warnings.iter().filter(|w| w.starts_with("raster effects on object 70:")).count();
                assert_eq!((named, warnings.len()), (expected, expected), "rasterized {rasterized}, without masks {omit_masks}: {warnings:?}");
            }
        }
    }

    /// An instance in a placed file that gives a part of its symbol another opacity shows a strip at 0% opacity
    /// there, and a strip in an omitted mask that a rasterized group at 0% opacity there draws.
    #[test]
    fn a_strip_in_a_clear_part_of_a_placed_files_symbol_is_reported_where_an_instance_shows_it() {
        use super::super::tests::placing;

        let square = |id: u64| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 60.0, 60.0));
            Node::path(NodeId(id), shape, vectorcraft_doc::Appearance::default_art())
        };
        let symbol = |name: &str, art: Node| vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: true };
        let instance = |id: u64, name: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let rows = [("strip", None, 0), ("strip", Some(1.0), 1), ("image", None, 0), ("image", Some(1.0), 1)];
        for (i, (clear_part, given, expected)) in rows.into_iter().enumerate() {
            let mut file = Document::new(100.0, 100.0);
            let (strip_symbol, mut part) = if clear_part == "strip" {
                ("Changed", square(70))
            } else {
                file.symbols.push(symbol("Strip", square(70)));
                file.symbols.push(symbol("Masked", square(72).with_mask(Some(Box::new(OpacityMask::new(instance(71, "Strip"), true))))));
                let mut image = Node::group(NodeId(73), vec![Arc::new(instance(74, "Masked"))]);
                let effect = vectorcraft_doc::Effect { id: super::super::effects::RASTERIZE.into(), params: serde_json::json!({}), visible: true };
                image.appearance.effects.push(effect);
                ("Strip", image)
            };
            part.opacity = 0.0;
            file.symbols.push(symbol("Changed", Node::group(NodeId(75), vec![Arc::new(part)])));
            let mut changed = instance(76, "Changed");
            if given.is_some() {
                changed.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![0], opacity: given, ..Default::default() }];
            }
            let (mut doc, _) = placing(&format!("engine-report-clear-part-{i}"), 69, file, vec![changed]);
            doc.raster_effects_ppi = 300.0;
            let mounted = doc.with_placed_art();
            let definition = mounted.symbols.iter().find(|symbol| symbol.name.ends_with(strip_symbol)).unwrap();
            let strip = definition.art.children().map_or(&definition.art, |children| &children[0]);

            let mut report = FlattenReport::new(Which::Pixel { cmyk: false, filters: false }, &doc);
            report.staging = true;
            report.in_definition(false, &definition.name, |report| report.record(&doc, strip, &image(36.0)));
            let lost = super::super::LostImages::take(&mut report, vectorcraft_render::decode_failures());
            let mut warnings = vec![];
            lost.note_resolution_over(&doc, &doc, None, crate::cmd::fileio::HiddenArtwork::Omitted, true, &mut warnings);
            assert_eq!(warnings.len(), expected, "clear {clear_part} given opacity {given:?}: {warnings:?}");
        }
    }

    /// A rasterized symbol of a placed file does not keep the omitted masks of a symbol of the document that
    /// has its name.
    #[test]
    fn a_rasterized_symbol_of_a_placed_file_is_told_from_one_of_the_document_with_its_name() {
        use super::super::tests::placing;

        let square = |id: u64| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 60.0, 60.0));
            Node::path(NodeId(id), shape, vectorcraft_doc::Appearance::default_art())
        };
        let symbol = |name: &str, art: Node| vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false };
        let instance = |id: u64, name: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let mut file = Document::new(100.0, 100.0);
        file.symbols.push(symbol("Badge", square(70)));
        let mut rasterized = Node::group(NodeId(72), vec![Arc::new(instance(71, "Badge"))]);
        let effect = vectorcraft_doc::Effect { id: super::super::effects::RASTERIZE.into(), params: serde_json::json!({}), visible: true };
        rasterized.appearance.effects.push(effect);
        let (mut doc, _) = placing("engine-report-symbol-name", 68, file, vec![rasterized]);
        doc.raster_effects_ppi = 300.0;
        let strip = square(40);
        doc.symbols.push(symbol("Strip", strip.clone()));
        let masked = square(41).with_mask(Some(Box::new(OpacityMask::new(instance(42, "Strip"), true))));
        doc.symbols.push(symbol("Badge", masked));
        doc.insert(doc.default_layer(), 0, instance(43, "Badge")).unwrap();

        for (omit_masks, expected) in [(true, 0), (false, 1)] {
            let mut report = FlattenReport::new(Which::Pixel { cmyk: false, filters: false }, &doc);
            report.staging = true;
            report.in_definition(false, "Strip", |report| report.record(&doc, &strip, &image(36.0)));
            let lost = super::super::LostImages::take(&mut report, vectorcraft_render::decode_failures());
            let mut warnings = vec![];
            lost.note_resolution_over(&doc, &doc, None, crate::cmd::fileio::HiddenArtwork::Omitted, omit_masks, &mut warnings);
            assert_eq!(warnings.len(), expected, "without masks {omit_masks}: {warnings:?}");
        }
    }

    /// A sized copy of a mask's symbol uses the source symbol's placed-file wrapper ids.
    #[test]
    fn a_sized_mask_copy_reports_under_the_source_symbols_objects() {
        let mut doc = Document::new(100.0, 100.0);
        let placed = doc.alloc_id();
        let symbol = Node::group(doc.alloc_id(), vec![]);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art: Arc::new(symbol), dynamic: false });
        let mut report = FlattenReport::new(Which::All, &doc);
        report.placed_files.1.insert((false, "Badge".into()), HashSet::from([placed]));
        report.sized_from.insert("Sized".into(), "Mask copy".into());
        report.mask_sources.insert(SharedArt::Symbol("Mask copy".into()), SharedArt::Symbol("Badge".into()));
        report.mask_definitions.insert("Sized".into());
        let baked = Node::group(placed, vec![]);
        for (staging, name) in [(false, "Sized"), (true, "Badge")] {
            report.staging = staging;
            report.in_definition(false, "Sized", |report| {
                let definition = report.definition.as_ref().unwrap();
                assert!(definition.own);
                assert_eq!(definition.key, (false, name.to_owned()));
                report.in_object(&baked, |report| {
                    report.in_members(|report| assert!(report.in_baked_file(baked.id)));
                });
            });
        }
    }

    #[test]
    fn a_warning_names_the_object_by_its_id_and_its_name() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        let mut named = Node::group(NodeId(7), vec![]);
        named.name = Some("Logo".into());
        let unnamed = Node::group(NodeId(8), vec![]);
        let mut report = FlattenReport::new(Which::All, &doc);
        report.record(&doc, &named, &image(72.0));
        report.record(&doc, &unnamed, &image(150.0));
        assert_eq!(
            report.warnings(),
            [
                "raster effects on object 7 (Logo): requested 300.0 ppi, achieved 72.0 ppi due to the 64 million pixel cap",
                "raster effects on object 8: requested 300.0 ppi, achieved 150.0 ppi due to the 64 million pixel cap",
            ]
        );
    }
}
