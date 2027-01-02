//! Placed documents: another VectorCraft file, a page of a PDF or `.ai` file, or an EPS file,
//! placed linked ([`PlacedDocument`]).
//!
//! The object keeps the link to the file and the file's bytes, stored like image data in
//! [`Document::images`] (with a small preview a save writes instead, as for linked images), so the
//! document shows correctly without the file. The art it shows is read from those bytes and never
//! joins the object tree, so editing can't reach it: it is locked by design. Drawing and exporting
//! expand it like a live object ([`crate::live::expanded`]).
//!
//! The file is read by the engine's loader (native documents, PDF and `.ai` pages, EPS files),
//! which lives above this crate and registers itself ([`set_loader`]); the art read is kept in a
//! small cache by content. Before exporting,
//! every exporter calls [`Document::with_placed_art`], which adds the resources the art uses
//! (images, symbols, patterns) under names of their own ([`RESOURCE_PREFIX`]) to a temporary copy
//! of the document, so they never meet the user's or show in panels. The renderer uses such a copy
//! for the art that effects and live objects make of placed documents
//! ([`crate::SymbolBoxes::placed_resources`]). Placed documents inside a
//! placed document are read the same way, up to [`MAX_DEPTH`] deep (documents that place each
//! other stop there, showing their previews).

use std::borrow::Cow;
use std::cell::{Cell, LazyCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::ops::Bound;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use craft_geom::{Affine, PathData, Rect, SubPath};
use serde::{Deserialize, Serialize};

use vectorcraft_color::cms::{self, Cms};
use vectorcraft_color::swatch::{REGISTRATION, registration};
use vectorcraft_color::{Color, Paint, Swatch, SwatchGroup};

use crate::inline::InlineSizes;
use crate::source_icc::{InkSource, note_inks, watch_inks};
use crate::symbol_nine_slice::{keeps_slices, shown_symbols};
use crate::{
    Appearance, AppearanceItem, Document, ImageBlob, ImageObject, LinkInfo, Node, NodeKind, PatternDef, PlacementOptions, Shared, Symbol,
    SymbolNineSlice, VariantLookup,
};

mod baked;
mod design_art;
mod graph_designs;
pub mod nested_reads;
use baked::BakedArt;
use graph_designs::PlacedDesigns;

/// A placed document: an artboard of another VectorCraft file, a page of a PDF or `.ai` file, or
/// an EPS file's art, shown as one locked object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlacedDocument {
    /// The file (its `page` is the artboard or page shown, 1-based).
    pub link: LinkInfo,
    /// Key into [`Document::images`]: the file's bytes (see [`key_for`]).
    pub key: String,
    /// The art's bounds rather than the artboard (File › Place's `crop: "bounding"`).
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub bounding: bool,
    /// The box of a PDF or `.ai` page shown when not `bounding` (File › Place's `crop`); a
    /// VectorCraft document shows its artboard whatever this says.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub page_box: PageBox,
    /// The artboard's size (or the art's) at 100% (pt).
    pub width: f64,
    pub height: f64,
    /// Maps the box (0..width, 0..height) into the document.
    pub xf: Affine,
    /// Links panel → Placement Options: how the file read again takes this object's place.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub placement: PlacementOptions,
}

/// The box of a PDF page a placed PDF or `.ai` file shows (File › Place's `crop`, other than
/// `bounding`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageBox {
    /// The visible page area.
    #[default]
    Crop,
    Art,
    Trim,
    Bleed,
    Media,
}

impl PageBox {
    /// The `crop` param value.
    pub fn id(self) -> &'static str {
        match self {
            PageBox::Crop => "crop",
            PageBox::Art => "art",
            PageBox::Trim => "trim",
            PageBox::Bleed => "bleed",
            PageBox::Media => "media",
        }
    }
}

/// The images key of a file's bytes (`hash`, [`crate::links::hash_bytes`]) placed showing
/// artboard or page `page` (`bounding`: its art's bounds; else the page's box `page_box`):
/// objects showing the same thing share a blob and its preview.
pub fn key_for(hash: &str, page: u32, bounding: bool, page_box: PageBox) -> String {
    let shown = match (bounding, page_box) {
        (true, _) => "b",
        (false, PageBox::Crop) => "",
        (false, b) => b.id(),
    };
    format!("{hash}-{page}{shown}")
}

impl PlacedDocument {
    /// The artboard shown (1-based).
    pub fn page(&self) -> u32 {
        self.link.page.unwrap_or(1)
    }

    /// The box at 100%.
    pub fn natural(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, self.height)
    }

    /// The outline of the box in the document, which a clipping path clips by.
    pub fn frame(&self) -> PathData {
        craft_geom::shapes::rectangle(self.natural()).transformed(self.xf)
    }

    /// The four corners of the box in the document.
    pub fn corners(&self) -> [craft_geom::Point; 4] {
        let r = self.natural();
        [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| self.xf * craft_geom::Point::new(x, y))
    }

    /// The box in the document (axis-aligned).
    pub fn bounds(&self) -> Rect {
        self.xf.transform_rect_bbox(self.natural())
    }

    /// The transform from the file's coordinates (its artboard or art bounds `frame`) to the
    /// document; `None` when either size is empty.
    pub fn art_xf(&self, frame: Rect) -> Option<Affine> {
        Some(self.frame_scale(frame)? * Affine::translate((-frame.x0, -frame.y0)))
    }

    fn frame_scale(&self, frame: Rect) -> Option<Affine> {
        let ok = self.width > 0.0 && self.height > 0.0 && frame.width() > 0.0 && frame.height() > 0.0;
        ok.then(|| self.xf * Affine::scale_non_uniform(self.width / frame.width(), self.height / frame.height()))
    }

    /// The art the object shows, as plain objects with `n`'s id: one group, its resources named
    /// as [`Document::with_placed_art`] adds them (nothing until that has read it). While
    /// [`Crossed`] is on for this thread, its box crossed from corner to corner instead
    /// ([`Self::crossed_art`]).
    pub fn art(&self, n: &Node) -> Vec<Node> {
        self.art_in(n, None)
    }

    /// The placed artwork, using the reads retained by a prepared document when available.
    pub fn art_in(&self, n: &Node, doc: Option<&Document>) -> Vec<Node> {
        self.art_in_budget(n, doc, None, None).into_iter().collect()
    }

    /// Reserve the read artwork before copying and transforming it for live expansion. Art that
    /// `place` gives stands for the file's art as placed. Baked art counts for [`largest_baked_use`]
    /// even when the reservation fails.
    pub(crate) fn art_in_budget(
        &self,
        n: &Node,
        doc: Option<&Document>,
        reserve: Option<&dyn Fn(usize) -> bool>,
        place: Option<FileArtHook>,
    ) -> Option<Node> {
        if crossed() {
            return reserve.is_none_or(|charge| charge(2)).then(|| self.crossed_art(n));
        }
        let (read, scoped_brushes) = self.art_read(doc);
        let read = read?;
        let baked = doc.and_then(|d| d.baked(&self.key));
        let around = n.extras().placed_around.as_deref().copied();
        let xf = self.art_xf(read.frame)?;
        if let Some(baked) = baked {
            LARGEST_BAKED_USE.set(LARGEST_BAKED_USE.get().map(|most| most.max(Some(baked.count))));
        }
        let unsliced = doc.map(|d| &*d.placed_reads.unsliced_copies);
        let prefix = read_prefix(doc, &self.key, &read);
        let baked = baked.map(|b| b.art.as_ref());
        let brushes = brush_names(doc, &self.key, scoped_brushes);
        let file =
            FileArt { placed: self, shown_by: n, read: &read, xf, around, baked, brushes, unsliced, prefix: &prefix, live: place.is_some(), reserve };
        if reserve.is_some_and(|charge| !charge(file.source().count_with_masks())) {
            return None;
        }
        let mut g = place.and_then(|place| place(&file)).unwrap_or_else(|| file.placed_art());
        g.id = n.id;
        Some(g)
    }

    /// This object as it is in the art that `outer` shows, which prepared document `doc` keeps
    /// under a key of its own ([`Self::art_read`]).
    pub fn within(&self, outer: &PlacedDocument, doc: Option<&Document>) -> PlacedDocument {
        let prefix = match doc {
            Some(d) => d.shown_prefix(&outer.key, Some(outer)),
            None => collected_prefix(&outer.key).unwrap_or_else(|| prefix(&outer.key)),
        };
        PlacedDocument { key: format!("{prefix}{}", self.key), ..self.clone() }
    }

    /// The effective read used by live expansion, and whether the brushed strokes of its art name
    /// this placement ([`crate::StrokeLayer::brush_placement`]): in a document prepared with
    /// [`Document::scope_placed_brushes`], and while [`BrushOwners`] is alive on this thread.
    /// With `doc`, a kept read is given only when it was made from the bytes `doc` holds or may have
    /// for this object, else the preview saved in `doc`. Without it, the read is not checked against
    /// a document ([`read_cached`]).
    /// A watch on this thread ([`watch_inks`]) is told of its inks.
    pub fn art_read(&self, doc: Option<&Document>) -> (Option<Arc<ReadDocument>>, bool) {
        let (read, scoped_brushes) = doc.map_or_else(|| (read_cached(self), false), |d| d.shown_read(&self.key, Some(self)));
        if let Some(read) = &read {
            read.inks.note();
        }
        (read, scoped_brushes || names_brush_owners())
    }

    /// Whether the object's art is not that of its file, because the file isn't read or its saved
    /// preview stands in for it. The box that [`Crossed`] gives needs no file.
    pub fn is_unread(&self, doc: Option<&Document>) -> bool {
        !crossed() && self.art_read(doc).0.is_none_or(|read| read.is_preview())
    }

    /// Mounted art rebased to the file's frame in f64, its placement transform and source origin.
    /// Writers keep local stroke widths and can use the origin to preserve coordinate-based seeds.
    pub fn mounted_art(&self, doc: &Document) -> Option<(Node, Affine, craft_geom::Vec2)> {
        self.mounted(doc, Document::placed_file_art)
    }

    /// [`Self::mounted_art`] as the file has it, without what [`Document::bake_placed_art`] made of it.
    pub fn mounted_source_art(&self, doc: &Document) -> Option<(Node, Affine, craft_geom::Vec2)> {
        self.mounted(doc, Document::placed_source_art)
    }

    /// [`Self::mounted_art`] of the art that `art` gives for the key.
    fn mounted(&self, doc: &Document, art: impl FnOnce(&Document, &str) -> Option<Node>) -> Option<(Node, Affine, craft_geom::Vec2)> {
        let read = doc.mounted_placement(self)?;
        let transform = self.frame_scale(read.frame)?;
        let origin = read.frame.origin().to_vec2();
        if !origin.is_finite() {
            return None;
        }
        let mut art = art(doc, &self.key)?;
        if origin != craft_geom::Vec2::ZERO {
            rebase_mounted_art(&mut art, origin);
        }
        Some((art, transform, origin))
    }

    /// The object's box crossed from corner to corner, as one group with `n`'s id: a path of the
    /// box's outline and its two diagonals with a black 1 pt stroke. Outline mode without Document
    /// Setup → Show Images in Outline Mode shows the object so, and its effects reshape this art.
    pub fn crossed_art(&self, n: &Node) -> Node {
        let q = self.corners();
        let path = PathData::new(vec![SubPath::polyline(&q, true), SubPath::polyline(&[q[0], q[2]], false), SubPath::polyline(&[q[1], q[3]], false)]);
        let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        Node::group(n.id, vec![Arc::new(Node::path(art_id(), path, stroke))])
    }

    /// An image object showing preview `bytes` (stored under this object's key) in this object's
    /// box: what it shows and outputs as when the file can't be read.
    pub fn preview_image(&self, bytes: &[u8]) -> Option<ImageObject> {
        let (w, h) = image_size(bytes).filter(|(w, h)| *w > 0 && *h > 0)?;
        let px = Affine::scale_non_uniform(self.width / w as f64, self.height / h as f64);
        Some(ImageObject { key: self.key.clone(), width: w, height: h, xf: self.xf * px, link: None, placement: Default::default(), pixels: None })
    }
}

/// The art of a placed document as its file holds it, for a [`FileArtHook`].
pub struct FileArt<'a> {
    pub placed: &'a PlacedDocument,
    /// The object that shows [`Self::placed`].
    shown_by: &'a Node,
    pub read: &'a Arc<ReadDocument>,
    /// The transform from the file's coordinates to those of the placed document.
    pub xf: Affine,
    /// What the Transform effects around the placed document do to its art, when another placed
    /// document shows it ([`crate::NodeExtras::placed_around`]).
    pub around: Option<[Affine; 3]>,
    /// What baking made of the art ([`Document::bake_placed_art`]).
    pub baked: Option<&'a Node>,
    brushes: BrushNames<'a>,
    /// The copies without 9-slice guides that the document showing the file has.
    unsliced: Option<&'a UnslicedCopies>,
    /// What the names of the file's resources start with in the document showing it.
    prefix: &'a str,
    /// The art is being placed for live evaluation and can use `reserve` to generate copies.
    live: bool,
    reserve: Option<&'a dyn Fn(usize) -> bool>,
}

/// Gives the art a placed document shows, placed by [`FileArt::xf`]; `None` places the file's art
/// as it is.
pub type FileArtHook<'a> = &'a dyn Fn(&FileArt<'_>) -> Option<Node>;

/// A Grid measures along the document axes when edited. When linked art is expanded for a live
/// object, lay out plain path copies in their file before scaling or reversing those axes.
fn expanded_placed_plain_grids(n: &Node, reserve: Option<&dyn Fn(usize) -> bool>, left: &mut usize) -> Option<Node> {
    if *left == 0 || !n.visible || n.extras().mask.is_some() || n.projection().is_some() || n.appearance.effects.iter().any(|e| e.visible) {
        return None;
    }
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            let clip = n.clipping_path_index();
            let mut replacements = None;
            for (index, child) in children.iter().enumerate().filter(|(index, _)| Some(*index) != clip) {
                if let Some(expanded) = expanded_placed_plain_grids(child, reserve, left) {
                    replacements.get_or_insert_with(|| children.clone())[index] = Arc::new(expanded);
                }
            }
            let mut group = n.clone();
            *group.children_mut()? = replacements?;
            Some(group)
        }
        NodeKind::Repeat(repeat)
            if n.appearance.items.is_empty()
                && matches!(repeat.kind, crate::RepeatKind::Grid { .. })
                && repeat.repeated().iter().all(|path| plain_grid_path(path)) =>
        {
            let hooks = crate::live::Hooks { reserve, ..Default::default() };
            let (mut group, _) = crate::live::with_inner_placement_work(left, || (crate::live::expanded_group_hooks(n, hooks), 0))?;
            if group.children().is_none_or(|copies| copies.is_empty()) {
                return None;
            }
            // A live Grid composites as one element even inside a knockout group.
            group.knockout = crate::Knockout::Off;
            group.stand_in_for(n);
            Some(group)
        }
        _ => None,
    }
}

fn plain_grid_path(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. })
        && n.extras().mask.is_none()
        && n.projection().is_none()
        && !n.appearance.effects.iter().any(|e| e.visible)
        && n.appearance.items.iter().all(|item| {
            matches!(item.paint(), Paint::Solid { .. } | Paint::None)
                && item.effects().is_empty()
                && !matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some())
        })
}

impl FileArt<'_> {
    /// The art in the file's coordinates, its resources named as [`Document::with_placed_art`]
    /// adds them. Its objects count the images around the object that shows it
    /// ([`crate::symbol_overrides::count_images_around`]).
    pub fn art(&self) -> Node {
        let named = || self.read.named_art(self.prefix, self.brushes);
        let mut art = self.baked.cloned().unwrap_or_else(named);
        crate::symbol_overrides::count_images_around(&mut art, self.shown_by);
        let [x, b, c, y, _, _] = self.xf.as_coeffs();
        if self.live && b == 0.0 && c == 0.0 && x.is_finite() && y.is_finite() && x != 0.0 && y != 0.0 && (x < 0.0 || y < 0.0 || x != y) {
            let mut left = crate::live::MAX_GENERATED;
            if let Some(expanded) = expanded_placed_plain_grids(&art, self.reserve, &mut left) {
                art = expanded;
            }
        }
        art
    }

    /// The art in the file's coordinates to look through: its resources have the names of
    /// [`Self::art`] when it is [`Self::made`] by the document, else those of the file.
    pub fn source(&self) -> &Node {
        self.baked.unwrap_or_else(|| self.read.shown_art())
    }

    /// The art that the document shows in place of the file's: what baking made of it, else what
    /// [`Document::set_placed_art`] gave. It names the resources of the document.
    pub fn made(&self) -> Option<&Node> {
        self.baked.or_else(|| self.read.replaced_art().map(|art| &**art))
    }

    /// [`Self::art`] placed by [`Self::xf`]. Its unlinked opacity masks move with it, and the strokes
    /// in the art of its symbols scale with it: the canvas draws the file's art, symbols and masks
    /// together, under the placement. Under a placement that scales, its symbols are shown without
    /// their 9-slice guides ([`Self::show_unsliced`]).
    fn placed_art(&self) -> Node {
        self.place(self.art())
    }

    /// [`Self::placed_art`] with its connectors and dimensions unlinked from the objects of the file
    /// that are not in the art; `None` when the art holds neither. They are unlinked before the art is
    /// placed: only a dimension without links moves its points.
    fn unlinked_placed_art(&self) -> Option<Node> {
        crate::stored_art::holds_link(self.source()).then(|| {
            let mut art = self.art();
            crate::stored_art::unlink_placed_art(&mut art);
            self.place(art)
        })
    }

    /// `g`, which names its resources as [`Self::art`] does, placed as [`Self::placed_art`] is.
    fn place(&self, mut g: Node) -> Node {
        self.show_unsliced(&mut g);
        start_brush_spaces(&mut g);
        place_file_art(&mut g, self.xf);
        g
    }

    /// Whether the 9-slice guides of the symbols in the art cut their instances differently once
    /// the art is placed: they do unless the placement only moves, turns or reflects it.
    pub fn changes_slices(&self) -> bool {
        !keeps_slices(self.xf)
    }

    /// Makes the symbol instances left in `art`, named as [`Self::art`] names them, show their
    /// symbols without 9-slice guides when [`Self::changes_slices`]: the guides would cut the scale
    /// of the placement too. An instance at its natural size in the file draws as its file does; one
    /// resized there scales as a whole.
    pub fn show_unsliced(&self, art: &mut Node) {
        show_unsliced(art, &self.read.doc, self.xf, &self.resource_prefix(), self.unsliced);
    }

    /// What the names of the file's resources start with in [`Self::art`].
    pub fn resource_prefix(&self) -> String {
        if self.read.replaced_art().is_some() { self.read.mounted_prefix(&self.placed.key) } else { self.prefix.to_owned() }
    }

    /// `doc` with the resources of [`Self::art`], from the file as read already: `doc` itself when
    /// it holds them.
    pub fn resources<'d>(&self, doc: &'d Document) -> Cow<'d, Document> {
        if doc.prepared_placement(&self.placed.key) || doc.placed_reads.named.contains_key(&self.placed.key) {
            return Cow::Borrowed(doc);
        }
        let mut d = doc.clone();
        let read = self.read.clone().under(&self.placed.key, self.prefix);
        Arc::make_mut(&mut d.placed_reads.files).insert(self.placed.key.clone(), Some(read));
        add_resources(&mut d, &self.read.doc, &self.placed.key, self.prefix);
        Cow::Owned(d)
    }
}

/// Rebase source geometry for a writer, retaining the inputs used by coordinate-based brush seeds.
pub fn rebase_mounted_art(art: &mut Node, origin: craft_geom::Vec2) {
    if origin == craft_geom::Vec2::ZERO {
        return;
    }
    fn brushed_path(n: &Node) -> Option<craft_geom::BezPath> {
        let frame = n.type_path_shape();
        let shape = frame.as_ref().unwrap_or(n);
        if !shape.appearance.items.iter().any(|item| matches!(item, AppearanceItem::Stroke(stroke) if stroke.brush.is_some())) {
            return None;
        }
        shape.stroke_path()
    }

    each_mut(art, &mut |n| {
        if let Some(path) = brushed_path(n) {
            n.extras_mut().mounted_stroke_path = Some(Arc::new((path, craft_geom::BezPath::new())));
        }
        let transform = match &n.kind {
            NodeKind::SymbolInstance { xf, .. } => Some(*xf),
            NodeKind::Text(text) => Some(text.xf),
            _ => None,
        };
        if let Some(transform) = transform {
            n.extras_mut().mounted_source_xf = Some(transform);
        }
        if matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. }) {
            let source = Arc::new(n.clone());
            n.extras_mut().mounted_live_source = Some(source);
        }
    });
    crate::pattern::place_art(art, Affine::translate(-origin), crate::Scaling { patterns: true, ..Default::default() });
    each_mut(art, &mut |n| {
        if n.extras().mounted_stroke_path.is_some() {
            let rebased = brushed_path(n);
            if let (Some(paths), Some(rebased)) = (&mut n.extras_mut().mounted_stroke_path, rebased) {
                Arc::make_mut(paths).1 = rebased;
            }
        }
    });
}

/// The original transform, when the writer still draws the geometry captured before rebasing.
pub fn mounted_source_xf(n: &Node, xf: Affine, origin: craft_geom::Vec2) -> Option<Affine> {
    n.extras().mounted_source_xf.filter(|source| Affine::translate(-origin) * *source == xf)
}

/// Rebase artwork materialized from a definition after its geometry has entered the mounted
/// coordinate space. Its document-anchored patterns and the masks that did not move with it
/// ([`crate::pattern::MaskScope`]) still use the source space.
pub fn rebase_materialized_art(art: &mut Node, origin: craft_geom::Vec2) {
    place_materialized_art(art, Affine::translate(-origin));
}

/// Move the document-anchored patterns of `art`, and the masks that did not move with it
/// ([`crate::pattern::MaskScope`]), by `frame`. `art` was materialized from a definition for an
/// object that `frame` had already placed, as it places an object in a pattern's tile.
pub fn place_materialized_art(art: &mut Node, frame: Affine) {
    if frame == Affine::IDENTITY {
        return;
    }
    fn place(n: &mut Node, frame: Affine, scaling: crate::Scaling, outer: crate::pattern::MaskScope) {
        let scope = outer.at(n);
        crate::pattern::transform_pattern_paints(n, frame);
        if let Some(g) = n.extras_if_any().and_then(|e| e.generated.as_deref_mut()) {
            g.pattern_transform = frame * g.pattern_transform;
        }
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            let moved = scope.moves(mask);
            let art = Arc::make_mut(&mut mask.art);
            if moved {
                place(art, frame, scaling, scope.mask_art());
            } else {
                crate::pattern::place_art(art, frame, scaling);
            }
        }
        for child in n.children_mut().into_iter().flatten() {
            place(Arc::make_mut(child), frame, scaling, scope);
        }
    }
    let scaling = crate::Scaling { patterns: true, stretch_corners: true, ..Default::default() };
    place(art, frame, scaling, crate::pattern::MaskScope::default());
}

/// What the names of the resources of the art stored under `key` start with in a prepared document
/// that has none of its own there ([`Document::free_prefix`]).
fn prefix(key: &str) -> String {
    format!("{RESOURCE_PREFIX}{key}/")
}

/// The name in a document of resource `name` of a file placed in it, whose names start with `namespace`
/// there ([`Document::placed_prefix`]). `name` can be that of a file placed further inside: the names of
/// nested files have all their [`RESOURCE_PREFIX`]es in front. A resource that the file stores itself
/// ([`Document::stores_image`]) has `namespace` before its whole name instead.
pub fn name_within(namespace: &str, name: &str) -> String {
    let local = name.trim_start_matches(RESOURCE_PREFIX);
    let nested = &name[..name.len() - local.len()];
    format!("{nested}{namespace}{local}")
}

/// `key` without the number that the names of a file's resources can end it with
/// (`placed:<key>~2/`, [`Document::free_prefix`]). `None` when it does not end with one.
pub fn unnumbered(key: &str) -> Option<&str> {
    let (key, number) = key.rsplit_once('~')?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some(key)
}

/// The key of a file placed in others without the numbers of the names of their resources
/// ([`unnumbered`]): what a file is read under before a document shows it. `None` when it has none.
fn unnumbered_nested(key: &str) -> Option<String> {
    if !key.contains('~') || nesting(key) > MAX_DEPTH {
        return None;
    }
    let mut names = vec![];
    let mut outer = key;
    while let Some((parent, local)) = outer.rsplit_once('/')
        && let Some(parent) = parent.strip_prefix(RESOURCE_PREFIX)
    {
        names.push(local);
        outer = unnumbered(parent).unwrap_or(parent);
    }
    let files = names.len();
    names.push(outer);
    names.reverse();
    let plain = format!("{}{}", RESOURCE_PREFIX.repeat(files), names.join("/"));
    (plain != key).then_some(plain)
}

/// Returns `key` for a directly placed file or the outermost resource key for a nested file.
fn outermost_key(key: &str) -> &str {
    if !key.starts_with(RESOURCE_PREFIX) {
        return key;
    }
    key.trim_start_matches(RESOURCE_PREFIX).split('/').next().unwrap_or(key)
}

/// What the names of the resources of the art that `read` gives placed documents of `key` start with
/// in `doc`, the document showing it, or in the document that mounted it.
fn read_prefix(doc: Option<&Document>, key: &str, read: &ReadDocument) -> String {
    doc.map_or_else(|| read.resource_prefix(key), |d| d.placed_prefix_of(key, read))
}

/// What the names of the resources of the file placed under `key` start with in the output document
/// being drawn on this thread. `None` when it mounted none.
fn collected_prefix(key: &str) -> Option<String> {
    PREPARED.with_borrow(|reads| Some(reads.as_ref()?.collected.as_ref()?.get(key)?.as_ref()?.resource_prefix(key)))
}

/// `n` and every descendant, opacity-mask art included.
fn walk_all<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    f(n);
    if let Some(m) = &n.extras().mask {
        walk_all(&m.art, f);
    }
    for c in n.children().into_iter().flatten() {
        walk_all(c, f);
    }
}

/// The roots of `d`'s art: layers, symbol definitions, graph designs, pattern swatches and
/// [`Document::mounted_art`].
pub(crate) fn roots(d: &Document) -> impl Iterator<Item = &Arc<Node>> {
    d.layers
        .iter()
        .chain(d.symbols.iter().map(|s| &s.art))
        .chain(d.graph_designs.iter().map(|g| &g.art))
        .chain(d.patterns.iter().flat_map(|p| &p.art))
        .chain(d.mounted_art.iter().map(|(n, _)| n))
}

/// [`roots`], to change them.
pub(crate) fn roots_mut(d: &mut Document) -> impl Iterator<Item = &mut Arc<Node>> {
    d.layers
        .iter_mut()
        .chain(d.symbols.iter_mut().map(|s| &mut s.art))
        .chain(d.graph_designs.iter_mut().map(|g| &mut g.art))
        .chain(d.patterns.iter_mut().flat_map(|p| &mut p.art))
        .chain(d.mounted_art.iter_mut().map(|(n, _)| n))
}

impl Document {
    /// Visit every placed document: in the layers, then in symbol definitions and pattern
    /// swatches, opacity-mask art included.
    pub fn visit_placed<'a>(&'a self, mut f: impl FnMut(&'a Node, &'a PlacedDocument)) {
        for root in roots(self) {
            walk_all(root, &mut |n| {
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    f(n, p);
                }
            });
        }
    }

    /// Does the document hold a placed document anywhere?
    pub fn has_placed(&self) -> bool {
        let mut any = false;
        self.visit_placed(|_, _| any = true);
        any
    }

    /// Every placed document (those in the art they show too) replaced by a plain group of that
    /// art, for apps that don't know them: call it on [`Self::with_editable_placed_art`]'s copy. The
    /// group carries the placed document's appearance, without the visible Pathfinder effects, which
    /// would combine the art ([`Appearance::effects_on_art`](crate::Appearance::effects_on_art)): also those
    /// with a 3D effect, since whether that builds faces is not known here
    /// ([`Self::placed_as_groups_awaiting_faces`] keeps those). It carries the attributes and mode in a compound
    /// shape ([`Node::stand_in_for`]). One in a clipping path, which clips by its frame, is replaced
    /// by that frame ([`Node::placed_frame`]). A blend of placed documents there gets its steps as keys,
    /// because the steps between two frames are not the frames of the steps. Once the steps of such blends in
    /// the document pass [`crate::live::MAX_GENERATED`] objects together, or those in a graph design
    /// could take it past [`crate::GraphDesign::MAX_NODES`] objects, a blend is stored between the
    /// frames of its keys, and turned keys then clip to another region in those apps. So is a blend in
    /// a graph design whose keys also show the art of a placed document, in an opacity mask or clipped
    /// by another object. The designs that the art's graphs name join the document's. In a graph design
    /// that the art takes past that many objects, an instance of a new symbol shows the art.
    /// Only the subtrees holding a placed document are copied. Objects of the art, and of the resources
    /// it brings, keep the ids of their file, which seed their random effects, unless another object
    /// has the id: those get new ids.
    pub fn placed_as_groups(&mut self) {
        self.groups_for_placed(false);
    }

    /// [`Self::placed_as_groups`], where the group for a placed document with a visible 3D effect of its
    /// own also has the visible Pathfinder effects, which combine the faces that the 3D effect builds.
    /// The group is marked as waiting for those faces ([`crate::NodeExtras::object_pieces`]). A document
    /// does not save the mark, so the caller settles the groups (`settle_document_pieces` of the effects
    /// crate): one whose 3D effect builds nothing loses the Pathfinder effects.
    pub fn placed_as_groups_awaiting_faces(&mut self) {
        self.groups_for_placed(true);
    }

    /// [`Self::placed_as_groups`], or with `awaiting` [`Self::placed_as_groups_awaiting_faces`].
    fn groups_for_placed(&mut self, awaiting: bool) {
        fn holds(n: &Node) -> bool {
            let mut hit = false;
            walk_all(n, &mut |c| hit |= matches!(c.kind, NodeKind::PlacedDocument(_)));
            hit
        }
        /// Does `n`, in a clipping path or not, hold a placed document that is replaced by its art?
        fn shows(n: &Node, clipping: bool) -> bool {
            let clip_at = n.clipping_path_index();
            !clipping && matches!(n.kind, NodeKind::PlacedDocument(_))
                || n.extras().mask.as_ref().is_some_and(|m| shows(&m.art, false))
                || n.children().into_iter().flatten().enumerate().any(|(i, c)| shows(c, clip_at.map_or(clipping, |at| at == i)))
        }
        /// The next free id, how many more objects the steps of blends may add, and how many more the
        /// graph design being updated holds. `awaiting`: whether groups wait for the faces of their 3D
        /// effects.
        struct Steps {
            next_id: u64,
            objects: usize,
            room: Option<usize>,
            awaiting: bool,
        }
        /// Gives the generated objects in `n` ids of their own.
        fn number(n: &mut Node, next_id: &mut u64) {
            if n.id.0 == 0 {
                n.id.0 = *next_id;
                *next_id = next_id.saturating_add(1);
            }
            n.remap_blend_child_ids(|n| {
                for c in n.children_mut().into_iter().flatten() {
                    number(Arc::make_mut(c), next_id);
                }
            });
        }
        /// Blend `n` of placed documents, in a clipping path, with its steps as keys and no steps
        /// between them. It stays a blend, so its effects and theirs act on the region as before.
        /// `None` for any other object, and for a blend of more objects than `steps` has left. In a
        /// graph design, `None` too for a blend whose keys hold a placed document that is replaced by
        /// its art, which [`design_art::fit_designs`] looks for in those keys.
        fn steps_as_keys(n: &Node, steps: &mut Steps) -> Option<Node> {
            let NodeKind::Blend { children: keys, .. } = &n.kind else { return None };
            let mut placed = false;
            n.walk(&mut |c| placed |= matches!(c.kind, NodeKind::PlacedDocument(_)));
            if !placed || steps.room.is_some() && keys.iter().any(|k| shows(k, true)) {
                return None;
            }
            // The design holds the keys already.
            let held = keys.iter().map(|k| k.count_with_masks()).sum::<usize>();
            let limit = steps.room.map_or(steps.objects, |room| steps.objects.min(room.saturating_add(held)));
            let (left, refused) = (Cell::new(limit), Cell::new(false));
            let reserve = |objects: usize| {
                refused.set(refused.get() || objects > left.get());
                left.set(left.get().saturating_sub(objects));
                !refused.get()
            };
            let hooks = crate::live::Hooks { clipping: true, reserve: Some(&reserve), ..Default::default() };
            let children = crate::live::expand_live_hooks(n, hooks).into_iter().map(Arc::new).collect();
            if refused.get() {
                return None;
            }
            let made = limit - left.get();
            steps.objects -= made;
            steps.room = steps.room.map(|room| room.saturating_sub(made.saturating_sub(held)));
            let mut blend = n.clone();
            // Steps this far apart, in points, leave none between two keys. Specified Steps makes at
            // least one.
            let spec = crate::BlendSpec { spacing: crate::BlendSpacing::Distance(1e9), no_spine: true, ..Default::default() };
            blend.kind = NodeKind::Blend { children, spec: Box::new(spec) };
            number(&mut blend, &mut steps.next_id);
            Some(blend)
        }
        // `clipping`: whether `n` is in a clipping path. `enclosing`: whether the objects around `n`
        // knock each other out. `designs`: what the document calls the designs of the files.
        fn update(n: &mut Arc<Node>, doc: &Document, designs: &PlacedDesigns, (clipping, enclosing): (bool, bool), steps: &mut Steps) {
            if !holds(n) {
                return;
            }
            if clipping && let Some(blend) = steps_as_keys(n, steps) {
                *n = Arc::new(blend);
            }
            if clipping && let Some(frame) = n.placed_frame() {
                *n = Arc::new(frame);
            } else if let NodeKind::PlacedDocument(p) = &n.kind {
                let unlinked = |file: &FileArt<'_>| file.unlinked_placed_art();
                let hooks = crate::live::Hooks { symbols: Some(doc), placed_art: Some(&unlinked), ..Default::default() };
                let mut g = crate::live::expanded_group_hooks(n, hooks);
                g.knockout = crate::live::group_knockout(n, enclosing);
                g.appearance = n.appearance.clone();
                if steps.awaiting {
                    g.take_effects_on_pieces(n);
                } else {
                    g.appearance.effects = n.appearance.effects_on_art();
                }
                designs.rename_in(&mut g, &p.key);
                g.stand_in_for(n);
                *n = Arc::new(g);
            }
            // The art shown may hold placed documents too.
            let n = Arc::make_mut(n);
            if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
                update(&mut m.art, doc, designs, (false, false), steps);
            }
            let (clip, within) = (n.clipping_path_index(), n.members_knock_out(enclosing));
            for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
                // A clip group gives its clipping path to the region around it, and keeps the art it clips.
                update(c, doc, designs, (clip.map_or(clipping, |clip| clip == i), within), steps);
            }
        }
        if self.has_placed() {
            let own_designs = self.graph_designs.len();
            let designs = PlacedDesigns::join(self);
            let doc = self.clone();
            let mut steps = Steps { next_id: doc.peek_next_id(), objects: crate::live::max_generated(), room: None, awaiting };
            for design in self.graph_designs.iter_mut().filter(|g| holds(&g.art)) {
                steps.room = Some(crate::GraphDesign::MAX_NODES.saturating_sub(design.art.count_with_masks()));
                // A graph can draw the design in a knockout group ([`Document::roots_in_knockout_groups`]).
                update(&mut design.art, &doc, &designs, (false, true), &mut steps);
            }
            steps.room = None;
            for (root, enclosing) in roots_mut(self).zip(doc.roots_in_knockout_groups()) {
                update(root, &doc, &designs, (false, enclosing), &mut steps);
            }
            // The steps have ids that the new symbols' art must not get.
            self.raise_next_id(steps.next_id);
            // An unshown copy of a symbol, which has the ids of that symbol's art, must not keep them.
            self.drop_unshown_unsliced_copies();
            // Before a design's art goes into symbols, where it no longer shows that a file gave it.
            self.renumber_placed_duplicates(own_designs);
            design_art::fit_designs(self, &doc);
            self.store_mounted_symbol_placement();
            // The groups use the resources and swatches that were mounted, so they are the document's own.
            self.placed_reads.mounted = Default::default();
            self.placed_reads.private_swatches = Default::default();
        }
    }

    /// Stores the 9-slice guides and natural sizes that the symbols of placed files are mounted with
    /// as those of the document's own symbols, which a save writes.
    fn store_mounted_symbol_placement(&mut self) {
        let held: HashSet<String> = self.symbols.iter().filter(|s| s.name.starts_with(RESOURCE_PREFIX)).map(|s| s.name.clone()).collect();
        let guides = self.placed_reads.symbol_guides.clone();
        for (name, guides) in guides.iter().filter(|(name, _)| held.contains(*name)) {
            self.set_symbol_nine_slice(name, Some(*guides));
        }
        let sizes = self.placed_reads.symbol_sizes.clone();
        for (name, size) in sizes.iter().filter(|(name, _)| held.contains(*name)) {
            let stored = self.unknown.entry(crate::SYMBOL_SIZES.to_string()).or_insert_with(|| serde_json::json!({}));
            if let Some(stored) = stored.as_object_mut() {
                stored.insert(name.clone(), size.clone());
            }
        }
    }

    /// Drops the symbols' copies without 9-slice guides ([`Self::is_unsliced_copy`]) that no art of
    /// the document shows.
    fn drop_unshown_unsliced_copies(&mut self) {
        if self.placed_reads.unsliced_symbols.is_empty() {
            return;
        }
        let unshown: BTreeSet<String> = self.unshown_unsliced_copies().into_iter().map(str::to_string).collect();
        let (copies, symbols): (Vec<_>, Vec<_>) = std::mem::take(&mut self.symbols).into_iter().partition(|s| self.is_unsliced_copy(&s.name));
        self.symbols = symbols;
        self.symbols.extend(copies.into_iter().filter(|s| !unshown.contains(&s.name)));
    }

    /// The names of the symbols' copies without 9-slice guides ([`Self::is_unsliced_copy`]) that no
    /// art of the document shows. A placed document counts as showing the copies of the symbols in
    /// its file's art, and in that of the files placed there, whatever its scale; with art given in
    /// its place ([`Self::set_placed_art`]), those that art names.
    pub fn unshown_unsliced_copies(&self) -> BTreeSet<&str> {
        let copies = self.symbols.iter().filter(|s| self.is_unsliced_copy(&s.name));
        let mut unshown: BTreeMap<&str, &Arc<Node>> = copies.map(|s| (s.name.as_str(), &s.art)).collect();
        if unshown.is_empty() {
            return BTreeSet::new();
        }
        // Art of a file is walked as the file holds it, with the prefix its names take in the document.
        let mut files = HashSet::new();
        let own = self.symbols.iter().filter(|s| !self.is_unsliced_copy(&s.name)).map(|s| &s.art);
        let others = self.graph_designs.iter().map(|g| &g.art).chain(self.patterns.iter().flat_map(|p| &p.art));
        let roots = self.layers.iter().chain(own).chain(others).chain(self.mounted_art.iter().map(|(n, _)| n));
        let mut left: Vec<(String, Arc<Node>)> = roots.map(|n| (String::new(), n.clone())).collect();
        while let Some((file, n)) = left.pop() {
            shown_symbols(&n, &mut |name| {
                let copy = if file.is_empty() { None } else { unshown.remove(unsliced_name(&file, name).as_str()) };
                let named = unshown.remove(format!("{file}{name}").as_str());
                left.extend(copy.into_iter().chain(named).map(|art| (String::new(), art.clone())));
            });
            walk_all(&n, &mut |n| {
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    let p = PlacedDocument { key: format!("{file}{}", p.key), ..(**p).clone() };
                    if files.insert(p.key.clone())
                        && let Some(read) = p.art_read(Some(self)).0
                    {
                        // Art given in place of the file's has the names of this document.
                        left.push(match read.replaced_art() {
                            Some(art) => (String::new(), art.clone()),
                            None => (read.resource_prefix(&p.key), read.linked.as_ref().unwrap_or(&read.art).clone()),
                        });
                    }
                }
            });
        }
        unshown.into_keys().collect()
    }

    /// Placed documents whose key is in `keys` replaced by images of their previews (for output
    /// when their files can't be read).
    pub fn placed_as_previews(&mut self, keys: &BTreeSet<String>) {
        fn update(n: &mut Arc<Node>, keys: &BTreeSet<String>, images: &std::collections::BTreeMap<String, ImageBlob>) {
            let mut hit = false;
            walk_all(n, &mut |c| hit |= matches!(&c.kind, NodeKind::PlacedDocument(p) if keys.contains(&p.key)));
            if !hit {
                return;
            }
            let n = Arc::make_mut(n);
            if let NodeKind::PlacedDocument(p) = &n.kind
                && keys.contains(&p.key)
            {
                if let Some(im) = images.get(&p.key).and_then(|b| p.preview_image(&b.bytes)) {
                    n.kind = NodeKind::Image(Box::new(im));
                }
                return;
            }
            if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
                update(&mut m.art, keys, images);
            }
            for c in n.children_mut().into_iter().flatten() {
                update(c, keys, images);
            }
        }
        let images = self.images.clone();
        for root in roots_mut(self) {
            update(root, keys, &images);
        }
        self.placed_preview_keys.extend(keys.iter().cloned());
    }

    /// Is this image a placed document's saved preview in the prepared output?
    pub fn is_placed_preview(&self, key: &str) -> bool {
        self.placed_preview_keys.contains(key)
    }

    /// Remember which saved previews remain after the output path stopped searching for sources.
    pub fn mark_placed_preview_read_limit(&mut self, keys: BTreeSet<String>) {
        self.placed_preview_read_limit.extend(keys);
    }

    /// Did the source search for this preview stop before it checked every candidate?
    pub fn placed_preview_hit_read_limit(&self, key: &str) -> bool {
        self.placed_preview_read_limit.contains(key)
    }

    /// Remember the linked raster previews whose output search ran out of enclosing copies.
    pub fn mark_image_preview_read_limit(&mut self, keys: &BTreeSet<String>) {
        self.image_preview_read_limit.extend(keys.iter().cloned());
    }

    /// Did the search stop before trying all enclosing copies for the linked raster preview?
    pub fn image_preview_hit_read_limit(&self, key: &str) -> bool {
        self.image_preview_read_limit.contains(key)
    }
}

// ---------- previews and the files' bytes ----------

/// A placed document's preview: this many pixels per point of its box…
pub const PREVIEW_PX_PER_PT: f64 = 1.0;
/// …and at most this many on its longer side.
pub const PREVIEW_MAX: u32 = 1024;
/// How deep placed documents inside placed documents are read; deeper ones show their previews.
pub const MAX_DEPTH: usize = 8;

/// Reads `p`'s file again (`None`: not found, or changed since it was read). The engine registers
/// one with [`set_file_reader`].
pub type FileReader = fn(&PlacedDocument) -> Option<Arc<Vec<u8>>>;

static FILE_READER: OnceLock<FileReader> = OnceLock::new();

/// Register how files are read again (the first registration stays).
pub fn set_file_reader(f: FileReader) {
    // Already set: the same engine, registered by another session.
    let _ = FILE_READER.set(f);
}

/// Whether the caller may read the file at a path (`true`: it may). The engine registers one with
/// [`set_read_check`]: the cache below is shared by every caller, and a cached file is handed out
/// only to a caller that may read the file it came from.
pub type ReadCheck = fn(&str) -> bool;

static READ_CHECK: OnceLock<ReadCheck> = OnceLock::new();

/// Register how a caller's right to read a file is checked (the first registration stays).
pub fn set_read_check(f: ReadCheck) {
    let _ = READ_CHECK.set(f);
}

/// Whether the caller may read the file at `path` ([`set_read_check`]). It can look at the file system,
/// so it is asked without the lock of a cache.
fn may_read(path: &str) -> bool {
    READ_CHECK.get().is_none_or(|ok| ok(path))
}

/// Which files a caller may read ([`set_read_scope`]).
pub trait ReadScope: Send + Sync {
    /// Whether the calling thread may read the same files as the caller could when it was captured.
    fn same_here(&self) -> bool;

    /// Whether every setting that lets the caller read files was on when it was captured. While one of them is
    /// off, the caller can read no file.
    fn could_read(&self) -> bool;
}

static READ_SCOPE: OnceLock<fn() -> Arc<dyn ReadScope>> = OnceLock::new();

/// Register how the files that the calling thread may read are captured (the first registration
/// stays). Callers that may read different files get reads of their own of a placed file that holds
/// images, which can be linked ones.
pub fn set_read_scope(capture: fn() -> Arc<dyn ReadScope>) {
    let _ = READ_SCOPE.set(capture);
}

/// What the calling thread may read. `None` when nothing is registered ([`set_read_scope`]).
pub(crate) fn caller_scope() -> Option<Arc<dyn ReadScope>> {
    READ_SCOPE.get().map(|capture| capture())
}

/// The most callers that [`caller_number`] knows apart at a time, and that have reads of their own in one
/// output ([`ReadForOutput`]).
const MAX_CALLERS: usize = 64;

/// A number for what the calling thread may read: the same one for callers that may read the same
/// files ([`ReadScope::same_here`]), and another one once the caller was not seen for long. 0 when
/// nothing is registered ([`set_read_scope`]).
pub fn caller_number() -> u64 {
    /// The scopes seen, the one seen last at the end, and the last number given.
    type Callers = (Vec<(u64, Arc<dyn ReadScope>)>, u64);
    static CALLERS: Mutex<Callers> = Mutex::new((Vec::new(), 0));

    let Some(scope) = caller_scope() else { return 0 };
    let mut callers = CALLERS.lock().unwrap_or_else(PoisonError::into_inner);
    let (seen, last) = &mut *callers;
    let caller = if let Some(at) = seen.iter().rposition(|(_, scope)| scope.same_here()) {
        seen.remove(at)
    } else {
        if seen.len() >= MAX_CALLERS {
            seen.remove(0);
        }
        *last += 1;
        (*last, scope)
    };
    let number = caller.0;
    seen.push(caller);
    number
}

thread_local! {
    /// The number of the access in force on this thread ([`ReadAccess`]); 0 outside any.
    static READ_ACCESS: Cell<u64> = const { Cell::new(0) };
}

/// While alive, this thread's right to read files is another than before ([`set_read_check`] can
/// answer differently), so that what was chosen for the access before it is chosen again. Once
/// dropped, the access before it applies again. The engine holds one wherever it changes what the
/// thread may read.
#[must_use]
pub struct ReadAccess(u64, std::marker::PhantomData<std::rc::Rc<()>>);

impl ReadAccess {
    /// [`read_access`] while every file may be read.
    const EVERY_FILE: u64 = 1;

    /// An access that lets some files be read: another one each time.
    pub fn some_files() -> Self {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(ReadAccess::EVERY_FILE);
        Self::enter(LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1)
    }

    /// The access that lets every file be read: the same one each time, so that what is kept for one
    /// frame of the app is there for the next.
    pub fn every_file() -> Self {
        Self::enter(Self::EVERY_FILE)
    }

    fn enter(number: u64) -> Self {
        Self(READ_ACCESS.replace(number), std::marker::PhantomData)
    }
}

impl Drop for ReadAccess {
    fn drop(&mut self) {
        READ_ACCESS.set(self.0);
    }
}

/// The number of the access in force on this thread ([`ReadAccess`]).
pub fn read_access() -> u64 {
    READ_ACCESS.get()
}

/// Runs a closure in the file-access scope of the thread it was captured on ([`capture_scope`]).
pub type Scoped = Box<dyn FnOnce(&mut dyn FnMut()) + Send>;

static SCOPE_CAPTURE: OnceLock<fn() -> Scoped> = OnceLock::new();

/// Register how the scope a thread reads files in, which [`set_read_check`] answers by, is carried
/// to another thread (the first registration stays). The engine registers its automation roots and
/// script gates.
pub fn set_scope_capture(f: fn() -> Scoped) {
    let _ = SCOPE_CAPTURE.set(f);
}

/// What this thread may read, to carry to another thread that does part of its work: the scope
/// [`set_scope_capture`] captures, under the same number ([`read_access`]).
pub fn capture_scope() -> Scoped {
    let access = read_access();
    let scope = SCOPE_CAPTURE.get().map(|capture| capture());
    Box::new(move |f| {
        let mut run = || {
            let _access = ReadAccess::enter(access);
            f();
        };
        match scope {
            Some(scope) => scope(&mut run),
            None => run(),
        }
    })
}

/// The most bytes of files read again kept.
const FULL_BYTES: usize = 512 << 20;

/// Files read again, by key, with the path each was read from, the most recently read last.
type FullFiles = Vec<(String, String, Arc<Vec<u8>>)>;

static FULL: Mutex<FullFiles> = Mutex::new(Vec::new());

fn full() -> MutexGuard<'static, FullFiles> {
    // Entries are only pushed and removed: a panic while held leaves it whole.
    FULL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The file's bytes when they are at hand: stored (`blob` isn't just the preview) or read again
/// already. Never reads it.
pub fn full_bytes_cached(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<Vec<u8>>> {
    full_bytes_cached_key(&p.key, blob)
}

/// [`full_bytes_cached`] for the placed document of `key`.
fn full_bytes_cached_key(key: &str, blob: &ImageBlob) -> Option<Arc<Vec<u8>>> {
    if !blob.is_proxy() {
        return Some(blob.bytes.clone());
    }
    bytes_read_again(key)
}

/// The bytes read again already of the file of `key`, of which only the preview is stored. First come those
/// that this caller was given for the output being made on this thread ([`OutputReads`]), also when their path
/// is refused by now. Then come those from a path that it may read: the ones that [`KeptReads`] holds on this
/// thread, and the newest ones. Bytes used before are thus used again when the file has changed since. The
/// caller is given none while a setting that lets it read files is off ([`ReadScope::could_read`]).
pub fn bytes_read_again(key: &str) -> Option<Arc<Vec<u8>>> {
    // Copy the candidates, so the filesystem checks run without the lock.
    let mut candidates: Vec<(String, Arc<Vec<u8>>)> = KEEPING.with_borrow(|keeping| {
        let kept = keeping.iter().flat_map(|keeping| keeping.files.range((key.to_owned(), String::new())..));
        kept.take_while(|((k, _), _)| k == key).map(|((_, path), b)| (path.clone(), b.clone())).collect()
    });
    candidates.extend(full().iter().rev().filter(|(k, _, _)| k == key).map(|(_, path, b)| (path.clone(), b.clone())));
    let given = candidates.iter().position(|(_, bytes)| given_for_output(bytes));
    let at = given.or_else(|| candidates.iter().position(|(path, _)| may_read(path)))?;
    let (path, bytes) = candidates.swap_remove(at);
    keep_bytes(key, &path, &bytes);
    Some(bytes)
}

/// Hold `bytes`, read again from `path` for `key`, as long as the [`KeptReads`] of this thread, and note that
/// this caller is given them for the output being made on this thread ([`given_for_output`]).
fn keep_bytes(key: &str, path: &str, bytes: &Arc<Vec<u8>>) {
    KEEPING.with_borrow_mut(|keeping| {
        let file = (key.to_owned(), path.to_owned());
        if let Some(keeping) = keeping
            && !keeping.files.contains_key(&file)
            && keeping.take(bytes, 0)
        {
            keeping.files.insert(file, bytes.clone());
        }
    });
    add_read_to_output(
        |caller| caller.given.len(),
        |caller| {
            caller.given.entry(Arc::as_ptr(bytes) as usize).or_insert_with(|| Arc::downgrade(bytes));
        },
    );
}

/// Whether this caller was given `bytes`, those of a file read again, for the output being made on this
/// thread ([`OutputReads`]).
fn given_for_output(bytes: &Arc<Vec<u8>>) -> bool {
    of_output(|caller| caller.given.contains_key(&(Arc::as_ptr(bytes) as usize)))
}

/// The file's bytes: stored, read again already, or read again now ([`set_file_reader`]). `None`
/// when only the preview can be had. A caller tries a file that it could not read once for each output
/// ([`OutputReads`]).
pub fn full_bytes(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<Vec<u8>>> {
    if let Some(b) = full_bytes_cached(p, blob) {
        return Some(b);
    }
    if failed_for_output(p) {
        return None;
    }
    let Some(b) = FILE_READER.get()?(p) else {
        // A path that this caller may not read tells nothing of the file.
        if may_read(&p.link.path) && !crate::cancel::is_cancelled() {
            note_unreadable(&p.key, &p.link.path);
            note_failed_for_output(p);
        }
        return None;
    };
    forget_unreadable(&p.key, &p.link.path);
    keep_bytes(&p.key, &p.link.path, &b);
    let mut c = full();
    c.push((p.key.clone(), p.link.path.clone(), b.clone()));
    if trim_full(&mut c, FULL_BYTES) {
        UNREADABLE_NOTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    // A document that stores only the preview shows the file's art while its bytes are kept.
    READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(b)
}

/// Remove the files read longest ago from `files` until their buffers take at most `most` bytes, but not the
/// last one. Whether one of them is in [`UNREADABLE`]: placements that link it by a path where it could not
/// be read showed these bytes.
fn trim_full(files: &mut FullFiles, most: usize) -> bool {
    let mut total: usize = files.iter().map(|(_, _, b)| b.capacity()).sum();
    let mut unread = false;
    while total > most && files.len() > 1 {
        let (key, _, bytes) = files.remove(0);
        total = total.saturating_sub(bytes.capacity());
        unread |= unreadable().may_hold_file(file_key(&key));
    }
    unread
}

/// A placed file and the way it is linked: its key, its path and the fingerprint its bytes must have.
type FileTry = (String, String, Option<String>);

fn file_try(p: &PlacedDocument) -> FileTry {
    (p.key.clone(), p.link.path.clone(), p.link.hash.clone())
}

/// The output being made on this thread ([`OutputReads`]).
#[derive(Clone)]
pub(crate) struct OutputTries {
    /// [`output_reads`].
    number: u64,
    read: ReadForOutput,
}

/// The file that a placed document links to, as it was read.
#[derive(Clone)]
pub struct LinkedFile {
    pub bytes: Arc<Vec<u8>>,
    /// The fingerprint of the bytes.
    pub hash: String,
    /// The modification time that a link to the file keeps ([`crate::LinkInfo::modified`]).
    pub modified: Option<u64>,
}

/// What was read for an output, and what could not be read for it ([`OutputReads`]). Each caller has reads of
/// its own.
#[derive(Clone, Default)]
pub struct ReadForOutput {
    /// The callers that read a file for it, or tried to, up to [`MAX_CALLERS`].
    callers: Vec<CallerReads>,
    /// The addresses of the buffers of the files of all callers: one that several files share counts once.
    buffers: HashSet<usize>,
    /// The size of the buffers, with their spare room.
    bytes: usize,
}

/// What one caller read for an output, and what it could not read. All callers together have up to
/// [`MAX_UNREADABLE`] entries of each kind.
#[derive(Clone, Default)]
struct CallerReads {
    /// What the caller may read ([`caller_scope`]).
    scope: Option<Arc<dyn ReadScope>>,
    /// The files that it could not read again.
    failed: HashSet<FileTry>,
    /// [`path_failed_for_output`].
    paths: HashMap<String, u64>,
    /// [`path_hash_for_output`].
    hashes: HashMap<String, (u64, String)>,
    /// [`file_read_for_output`]. The files of all callers take up to [`KEPT_BYTES`].
    files: HashMap<String, LinkedFile>,
    /// [`given_for_output`]: the bytes by the address of their buffer. Weak references keep the addresses
    /// reserved.
    given: HashMap<usize, Weak<Vec<u8>>>,
}

impl CallerReads {
    /// Whether the calling thread may read the same files.
    fn is_here(&self) -> bool {
        self.scope.as_ref().is_none_or(|scope| scope.same_here())
    }

    /// Whether the caller could read files when it was captured ([`ReadScope::could_read`]).
    fn could_read(&self) -> bool {
        self.scope.as_ref().is_none_or(|scope| scope.could_read())
    }
}

impl ReadForOutput {
    /// What was read so far for the output being made on this thread, for the part of it that is made
    /// later or on another thread ([`OutputReads::go_on`]).
    pub fn so_far() -> Self {
        OUTPUT.with_borrow(|output| output.as_ref().map(|output| output.read.clone())).unwrap_or_default()
    }

    /// The reads of the caller on the calling thread.
    fn here(&self) -> Option<&CallerReads> {
        self.callers.iter().find(|caller| caller.is_here())
    }

    /// [`Self::here`] to add an entry to, while the entries that `entries` counts are fewer than
    /// [`MAX_UNREADABLE`] in all callers together. `None` as well for a new caller past [`MAX_CALLERS`].
    fn here_with_room(&mut self, entries: impl Fn(&CallerReads) -> usize) -> Option<&mut CallerReads> {
        if self.callers.iter().map(entries).sum::<usize>() >= MAX_UNREADABLE {
            return None;
        }
        let at = match self.callers.iter().position(CallerReads::is_here) {
            Some(at) => at,
            None if self.callers.len() < MAX_CALLERS => {
                self.callers.push(CallerReads { scope: caller_scope(), ..CallerReads::default() });
                self.callers.len() - 1
            }
            None => return None,
        };
        self.callers.get_mut(at)
    }

    /// Whether the file at `path` is not kept yet for this caller and there is a place for it.
    fn has_place_for(&self, path: &str) -> bool {
        self.callers.iter().map(|caller| caller.files.len()).sum::<usize>() < MAX_UNREADABLE
            && self.here().is_none_or(|caller| !caller.files.contains_key(path))
    }

    /// Keeps `file`, which this caller read at `path`, when the files then take at most `most` bytes. It is not
    /// kept when a setting that let the caller read it was turned off before the read ended.
    fn keep(&mut self, most: usize, path: &str, file: LinkedFile) {
        if !self.has_place_for(path) {
            return;
        }
        let buffer = Arc::as_ptr(&file.bytes) as usize;
        let added = if self.buffers.contains(&buffer) { 0 } else { file.bytes.capacity() };
        let bytes = self.bytes.saturating_add(added);
        if bytes <= most
            && let Some(caller) = self.here_with_room(|caller| caller.files.len())
            && caller.could_read()
        {
            caller.files.insert(path.to_owned(), file);
            self.buffers.insert(buffer);
            self.bytes = bytes;
        }
    }
}

thread_local! {
    static OUTPUT: RefCell<Option<OutputTries>> = const { RefCell::new(None) };
}

/// While alive, what this thread measures, draws and writes is one output: a placed file that a caller
/// could not read again for it is not tried again for that caller ([`full_bytes`]), and the file of a placed
/// document that a caller read for it stays as it was read ([`file_read_for_output`]). One made while another
/// is alive belongs to the output of that one.
#[must_use]
pub struct OutputReads {
    outermost: bool,
    _here: PhantomData<std::rc::Rc<()>>,
}

impl OutputReads {
    pub fn begin() -> Self {
        Self::with(ReadForOutput::default)
    }

    /// [`Self::begin`] for the rest of an output whose first part `read` its files before, such as the
    /// writing of a page that another thread measured.
    pub fn go_on(read: &ReadForOutput) -> Self {
        Self::with(|| read.clone())
    }

    fn with(read: impl FnOnce() -> ReadForOutput) -> Self {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let outermost = OUTPUT.with_borrow_mut(|output| {
            let outermost = output.is_none();
            output.get_or_insert_with(|| OutputTries { number: LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed), read: read() });
            outermost
        });
        Self { outermost, _here: PhantomData }
    }
}

impl Drop for OutputReads {
    fn drop(&mut self) {
        if self.outermost {
            OUTPUT.set(None);
        }
    }
}

/// The number of the output being made on this thread, another one for each output. `None` outside
/// [`OutputReads`].
pub fn output_reads() -> Option<u64> {
    OUTPUT.with_borrow(|output| output.as_ref().map(|output| output.number))
}

/// What `find` finds in the reads of this caller for the output being made on this thread, or the default
/// without any.
fn of_output<T: Default>(find: impl FnOnce(&CallerReads) -> T) -> T {
    OUTPUT.with_borrow(|output| output.as_ref().and_then(|output| output.read.here()).map(find).unwrap_or_default())
}

/// Runs `add` on the reads of this caller for the output being made on this thread, while there is room for
/// one more of the entries that `entries` counts ([`ReadForOutput::here_with_room`]).
fn add_to_output(entries: fn(&CallerReads) -> usize, add: impl FnOnce(&mut CallerReads)) {
    OUTPUT.with_borrow_mut(|output| {
        if let Some(caller) = output.as_mut().and_then(|output| output.read.here_with_room(entries)) {
            add(caller);
        }
    });
}

/// [`add_to_output`] for what tells of a file that this caller read. Nothing is added when a setting that let the
/// caller read it was turned off before the read ended.
fn add_read_to_output(entries: fn(&CallerReads) -> usize, add: impl FnOnce(&mut CallerReads)) {
    add_to_output(entries, |caller| {
        if caller.could_read() {
            add(caller);
        }
    });
}

/// The output tries of this thread ([`OutputReads`]), for [`crate::depth::with_deep_stack`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn output_tries() -> Option<OutputTries> {
    OUTPUT.with_borrow(|output| output.clone())
}

/// Sets the output tries of this thread ([`output_tries`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn set_output_tries(tries: Option<OutputTries>) {
    OUTPUT.set(tries);
}

thread_local! {
    static KNOWN_FILES: Cell<bool> = const { Cell::new(false) };
}

/// While alive, outside [`OutputReads`], a file on this thread that was read before and is not the one
/// its placed document shows need not be read again until its size or its modification time changes
/// ([`skips_known_files`]): for commands that a drag of a setting runs again and again.
#[must_use]
pub struct KnownFiles(bool, PhantomData<std::rc::Rc<()>>);

impl KnownFiles {
    pub fn skip() -> Self {
        Self(KNOWN_FILES.replace(true), PhantomData)
    }
}

impl Drop for KnownFiles {
    fn drop(&mut self) {
        KNOWN_FILES.set(self.0);
    }
}

/// Whether [`KnownFiles`] is alive on this thread and no output is being made on it.
pub fn skips_known_files() -> bool {
    KNOWN_FILES.get() && output_reads().is_none()
}

/// Whether this caller could not read `p`'s file again for the output being made on this thread.
fn failed_for_output(p: &PlacedDocument) -> bool {
    of_output(|caller| !caller.failed.is_empty() && caller.failed.contains(&file_try(p)))
}

/// Note that this caller could not read `p`'s file again for the output being made on this thread.
fn note_failed_for_output(p: &PlacedDocument) {
    add_to_output(
        |caller| caller.failed.len(),
        |caller| {
            caller.failed.insert(file_try(p));
        },
    );
}

/// The size limit that this caller gave [`note_path_failed_for_output`] for `path`, when it could read
/// nothing there for the output being made on this thread ([`OutputReads`]). A caller that may read other
/// files has to try the path.
pub fn path_failed_for_output(path: &str) -> Option<u64> {
    of_output(|caller| caller.paths.get(path).copied())
}

/// Note that this caller could read no file of up to `most` bytes at `path` for the output being made on
/// this thread.
pub fn note_path_failed_for_output(path: &str, most: u64) {
    add_to_output(
        |caller| caller.paths.len(),
        |caller| {
            caller.paths.insert(path.to_owned(), most);
        },
    );
}

/// The size and the fingerprint that this caller gave [`note_path_hash_for_output`] for `path`, when it read
/// the file there for the output being made on this thread ([`OutputReads`]). A caller that may read other
/// files has to read the file that the path leads to now.
pub fn path_hash_for_output(path: &str) -> Option<(u64, String)> {
    of_output(|caller| caller.hashes.get(path).cloned())
}

/// Note that the file that this caller read at `path` for the output being made on this thread has `size`
/// bytes and the fingerprint that `hash` makes. `hash` runs only while an output is being made.
pub fn note_path_hash_for_output(path: &str, size: u64, hash: impl FnOnce() -> String) {
    add_read_to_output(
        |caller| caller.hashes.len(),
        |caller| {
            caller.hashes.insert(path.to_owned(), (size, hash()));
        },
    );
}

/// The linked file at `path` as this caller gave it to [`keep_file_for_output`] for the output being made on
/// this thread ([`OutputReads`]), also when the path is refused by now, such as a link that leads nowhere. It is
/// not given while a setting that let the caller read it is off. A caller that may read other files has to read
/// the file that the path leads to now.
pub fn file_read_for_output(path: &str) -> Option<LinkedFile> {
    of_output(|caller| caller.files.get(path).cloned())
}

/// Keeps the file that this caller read at `path`, which a placed document links to, as `file` gives it for
/// the output being made on this thread: a page that was measured with the file is drawn with the same bytes,
/// also when the file is changed or removed in between. `file` runs only when the output does not keep the
/// file for this caller yet. Past [`KEPT_BYTES`], the file is read again for each use.
pub fn keep_file_for_output(path: &str, file: impl FnOnce() -> LinkedFile) {
    if !OUTPUT.with_borrow(|output| output.as_ref().is_some_and(|output| output.read.has_place_for(path))) {
        return;
    }
    let file = file();
    OUTPUT.with_borrow_mut(|output| {
        if let Some(output) = output {
            output.read.keep(KEPT_BYTES, path, file);
        }
    });
}

/// The files that the last try to read them again failed for ([`full_bytes`]).
static UNREADABLE: Mutex<UnreadableFiles> = Mutex::new(UnreadableFiles { paths: BTreeMap::new(), more: BTreeSet::new(), past: false });

/// The most files [`UnreadableFiles`] tells of by name.
const MAX_UNREADABLE: usize = 4096;

/// The most files and paths [`UnreadableFiles::more`] tells of.
const MORE_UNREADABLE: usize = 1 << 16;

/// Files that could not be read, by [`file_key`], each with the paths tried.
#[derive(Default)]
struct UnreadableFiles {
    /// Up to [`MAX_UNREADABLE`] files with up to [`MAX_LINK_PATHS`] paths each.
    paths: BTreeMap<String, BTreeSet<String>>,
    /// The files and paths past those limits, up to [`MORE_UNREADABLE`], each by [`Self::print`].
    more: BTreeSet<u64>,
    /// Whether there was one past that limit too. Every file then counts as one that could not be read,
    /// until those told of have been read.
    past: bool,
}

impl UnreadableFiles {
    /// The fingerprint of file `key` at `path` in [`Self::more`].
    fn print(key: &str, path: &str) -> u64 {
        let mut hash = std::hash::DefaultHasher::new();
        (key, path).hash(&mut hash);
        hash.finish()
    }

    /// Whether file `key` could not be read at `path`.
    fn holds(&self, key: &str, path: &str) -> bool {
        self.past || self.paths.get(key).is_some_and(|paths| paths.contains(path)) || self.more.contains(&Self::print(key, path))
    }

    /// Whether file `key` could not be read at some path, or files past the limits, which can be it,
    /// could not.
    fn may_hold_file(&self, key: &str) -> bool {
        self.past || self.paths.contains_key(key) || !self.more.is_empty()
    }

    /// Note that file `key` could not be read at `path`: whether that is new.
    fn note(&mut self, key: &str, path: &str) -> bool {
        if self.holds(key, path) {
            return false;
        }
        let room = self.paths.get(key).map_or(self.paths.len() < MAX_UNREADABLE, |paths| paths.len() < MAX_LINK_PATHS);
        if room {
            self.paths.entry(key.to_owned()).or_default().insert(path.to_owned());
        } else if self.more.len() < MORE_UNREADABLE {
            self.more.insert(Self::print(key, path));
        } else {
            self.past = true;
        }
        true
    }

    /// Note that file `key` was read at `path`.
    fn forget(&mut self, key: &str, path: &str) {
        self.more.remove(&Self::print(key, path));
        if let Some(paths) = self.paths.get_mut(key) {
            paths.remove(path);
            if paths.is_empty() {
                self.paths.remove(key);
            }
        }
        self.past &= !(self.more.is_empty() && self.paths.is_empty());
    }
}

/// Counts the additions to [`UNREADABLE`], and the files in it whose bytes, read by another path, were
/// let go.
static UNREADABLE_NOTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn unreadable() -> MutexGuard<'static, UnreadableFiles> {
    // Entries are only inserted and removed: a panic while held leaves it whole.
    UNREADABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A number that changes whenever a file that could be read before, or was not tried yet, could not be
/// read again: a file placed in another then shows its preview, and a scan of it is not complete
/// ([`PlacedSwatches::complete`]). [`reads_revision`] changes once the file is read again.
pub fn unreadable_revision() -> u64 {
    UNREADABLE_NOTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// `key` as the file placing the file names it, without the names of the files that art shown
/// elsewhere puts before it ([`PlacedDocument::within`]).
fn file_key(key: &str) -> &str {
    if key.starts_with(RESOURCE_PREFIX) { key.rsplit_once('/').map_or(key, |(_, name)| name) } else { key }
}

/// Whether the last try to read `p`'s file again at its path failed. `false` for a caller whose work is
/// canceled or that may not read that path: it did not try the file.
pub fn could_not_be_read(p: &PlacedDocument) -> bool {
    !crate::cancel::is_cancelled() && may_read(&p.link.path) && unreadable().holds(file_key(&p.key), &p.link.path)
}

/// Note that the file of `key` could not be read at `path`.
fn note_unreadable(key: &str, path: &str) {
    if unreadable().note(file_key(key), path) {
        UNREADABLE_NOTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Note that the file of `key` was read at `path`.
fn forget_unreadable(key: &str, path: &str) {
    unreadable().forget(file_key(key), path);
}

/// The files being read by [`read_in_turn`], each with what its reader could not read.
static READING: Mutex<BTreeMap<String, Arc<OnceLock<Unread>>>> = Mutex::new(BTreeMap::new());

/// What the reader of a file could not read, once it has tried.
#[derive(PartialEq)]
enum Unread {
    /// The file, at the path it is linked by.
    File(FileTry),
    /// The bytes of the file.
    Bytes(Arc<Vec<u8>>),
}

/// Signaled, under [`READING`]'s lock, when a file is no longer being read.
static READ_ENDED: Condvar = Condvar::new();

/// How often a caller that waits for a read looks whether the work around it was canceled.
const CANCEL_CHECK: std::time::Duration = std::time::Duration::from_millis(50);

fn reading() -> MutexGuard<'static, BTreeMap<String, Arc<OnceLock<Unread>>>> {
    // Entries are only inserted and removed: a panic while held leaves it whole.
    READING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// While alive, the only read in turn of the file of its key.
struct ReadTurn {
    key: String,
    /// What this reader tells those that wait for it.
    unread: Arc<OnceLock<Unread>>,
    /// What each reader this one waited for could not read.
    told: Vec<Arc<OnceLock<Unread>>>,
}

impl ReadTurn {
    /// The turn to read file `key`, once no other reader has it. `waits` is called when one has.
    /// `None` when the work around the caller ([`crate::cancel`]) is canceled before that.
    fn wait(key: &str, waits: impl FnOnce()) -> Option<Self> {
        let mut files = reading();
        if files.contains_key(key) {
            waits();
        }
        let mut told: Vec<Arc<OnceLock<Unread>>> = Vec::new();
        while let Some(other) = files.get(key) {
            if crate::cancel::is_cancelled() {
                return None;
            }
            if told.last().is_none_or(|last| !Arc::ptr_eq(last, other)) {
                told.push(Arc::clone(other));
            }
            (files, _) = READ_ENDED.wait_timeout(files, CANCEL_CHECK).unwrap_or_else(PoisonError::into_inner);
        }
        let unread = Arc::new(OnceLock::new());
        files.insert(key.to_string(), Arc::clone(&unread));
        Some(Self { key: key.to_string(), unread, told })
    }

    /// Whether a reader that this one waited for could not read `what`.
    fn was_told(&self, what: &Unread) -> bool {
        self.told.iter().any(|told| told.get() == Some(what))
    }
}

impl Drop for ReadTurn {
    fn drop(&mut self) {
        reading().remove(&self.key);
        READ_ENDED.notify_all();
    }
}

/// `p`'s file (`blob`) read, again when only its preview is stored, by one caller of this at a time for
/// each file: the later one takes the read of the one it waited for, or does not try the path or the
/// bytes again when that one could not read them. `waits` is called before it waits, and must not read
/// a placed file. `None` when the work around the caller is canceled while it waits. A caller holds one
/// turn at a time, and none while it draws.
pub fn read_in_turn(p: &PlacedDocument, blob: &ImageBlob, waits: impl FnOnce()) -> Option<Arc<ReadDocument>> {
    let turn = ReadTurn::wait(&p.key, waits)?;
    // The work around the caller can have been canceled while it waited.
    crate::cancel::check().ok()?;
    let missing = Unread::File(file_try(p));
    let bytes = if turn.was_told(&missing) { full_bytes_cached(p, blob) } else { full_bytes(p, blob) };
    let Some(bytes) = bytes else {
        // A path that this caller may not read tells nothing of the file.
        if may_read(&p.link.path) && !crate::cancel::is_cancelled() {
            // Set once: each caller has a turn of its own.
            let _ = turn.unread.set(missing);
        }
        return None;
    };
    let bytes = Unread::Bytes(bytes);
    let read = match &bytes {
        Unread::Bytes(bytes_read) if !turn.was_told(&bytes) => read(p, bytes_read),
        _ => None,
    };
    // A caller that was canceled, or that takes previews alone, tells nothing of the file.
    if read.is_none() && !crate::cancel::is_cancelled() && !PREVIEWS_ONLY.with(std::cell::Cell::get) {
        let _ = turn.unread.set(bytes);
    }
    read
}

/// The most pairs of buffers [`same_bytes`] remembers.
const SAME_BYTES_KEPT: usize = 4096;

/// Whether `a` and `b` hold the same bytes. Two buffers found equal are remembered while both are
/// in use, so a large file held by two documents is not compared again in each frame.
fn same_bytes(a: &Arc<Vec<u8>>, b: &Arc<Vec<u8>>) -> bool {
    type Pair = [std::sync::Weak<Vec<u8>>; 2];
    // By the addresses of the two, the lower one first.
    static SAME: std::sync::LazyLock<Mutex<HashMap<[usize; 2], Pair>>> = std::sync::LazyLock::new(Default::default);
    // Entries are only added and removed: a panic while held leaves it whole.
    let same = || SAME.lock().unwrap_or_else(PoisonError::into_inner);
    if Arc::ptr_eq(a, b) {
        return true;
    }
    if a.len() != b.len() {
        return false;
    }
    // A buffer's address is not used again while a weak reference to it is kept.
    let mut key = [a, b].map(|buffer| Arc::as_ptr(buffer) as usize);
    key.sort_unstable();
    if same().contains_key(&key) {
        return true;
    }
    if a != b {
        return false;
    }
    let mut kept = same();
    kept.retain(|_, pair| pair.iter().all(|buffer| buffer.strong_count() > 0));
    if kept.len() >= SAME_BYTES_KEPT {
        kept.clear();
    }
    kept.insert(key, [Arc::downgrade(a), Arc::downgrade(b)]);
    true
}

/// The size in pixels of the preview in `bytes`. For TIFF, reads the image the file displays.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    crate::cmyk::image_reader(bytes)?.into_dimensions().ok()
}

// ---------- reading files ----------

/// The prefix of the names the resources of placed documents' art take in a prepared document:
/// `placed:<key>/<name>`, or `placed:<key>~2/<name>` (then `~3` and so on) where the document has
/// resources of its own under the first ([`Document::placed_prefix`]).
pub const RESOURCE_PREFIX: &str = "placed:";

/// Reads a placed document's file (its bytes, in the buffer the caller holds, which a reader that
/// needs the whole file shares) into what it shows: a document holding the resources (no layers),
/// the art as one group in the file's coordinates, and the frame shown (the artboard, or the art's
/// bounds). The native format lives above this crate, so the engine registers one with
/// [`set_loader`].
pub type Loader = fn(&PlacedDocument, &Arc<Vec<u8>>) -> Option<(Document, Node, Rect)>;

/// What `loader` gives, on the heap: a file read for drawing can place others, each read here in turn, so
/// a level holds no document on the stack.
#[inline(never)]
fn loaded_art(loader: Loader, p: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<(Arc<Document>, Arc<Node>, Rect)> {
    let (doc, art, frame) = loader(p, bytes)?;
    Some((Arc::new(doc), Arc::new(art), frame))
}

static LOADER: OnceLock<Loader> = OnceLock::new();

std::thread_local! {
    /// Open checks use previews rather than loading placed documents for drawing.
    static PREVIEWS_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Restores whether only previews are used when an open check ends, including on unwind.
struct PreviewsOnly(bool);

impl Drop for PreviewsOnly {
    fn drop(&mut self) {
        PREVIEWS_ONLY.with(|p| p.set(self.0));
    }
}

/// Run an open check using placed documents' previews instead of loading their art on this
/// thread. Nested checks keep the scope active until the outer check ends. This prevents an
/// open check and drawing from recursively loading each other's nested files.
pub fn with_previews<T>(check: impl FnOnce() -> T) -> T {
    let _scope = PreviewsOnly(PREVIEWS_ONLY.with(|p| p.replace(true)));
    check()
}

/// What the [`KeptReads`] of a thread holds.
#[derive(Clone, Default)]
struct Keeping {
    /// The reads used meanwhile stay in the cache while this is alive ([`Entry::kept_for`]).
    token: Arc<()>,
    /// The bytes read again that were used meanwhile, by key and by the path they were read from.
    files: BTreeMap<(String, String), Arc<Vec<u8>>>,
    /// The counted buffers, by their allocation address. Weak references keep those addresses reserved.
    buffers: HashMap<usize, Weak<Vec<u8>>>,
    /// The total size of the buffers, with their spare room, and the art of each kept read.
    bytes: usize,
}

impl Keeping {
    /// Charges the art and any buffer that does not already count, if they fit.
    fn take(&mut self, buffer: &Arc<Vec<u8>>, art_bytes: usize) -> bool {
        let entry = self.buffers.entry(Arc::as_ptr(buffer) as usize);
        let mut bytes = self.bytes.saturating_add(art_bytes);
        if matches!(&entry, std::collections::hash_map::Entry::Vacant(_)) {
            bytes = bytes.saturating_add(buffer.capacity());
        }
        if bytes > KEPT_BYTES {
            return false;
        }
        entry.or_insert_with(|| Arc::downgrade(buffer));
        self.bytes = bytes;
        true
    }

    /// Whether bytes read again are kept here alone, and whether some of them are of a file in
    /// [`UNREADABLE`], as [`trim_full`] tells.
    fn holds_last_bytes(&self) -> (bool, bool) {
        if self.files.is_empty() {
            return (false, false);
        }
        let files = full();
        let last = self.files.iter().filter(|((key, path), bytes)| !files.iter().any(|(k, p, b)| k == key && p == path && Arc::ptr_eq(b, bytes)));
        last.fold((false, false), |(_, unread), ((key, _), _)| (true, unread || unreadable().may_hold_file(file_key(key))))
    }
}

/// The most bytes that one [`KeptReads`] holds. Files used past it are let go as others are.
const KEPT_BYTES: usize = 1 << 30;

thread_local! {
    static KEEPING: RefCell<Option<Keeping>> = const { RefCell::new(None) };
}

/// While alive, the placed files that this thread reads or uses stay read, also past [`CACHE_BYTES`] and
/// [`FULL_BYTES`], up to [`KEPT_BYTES`]: for measuring a document whose files were read before, which
/// takes the box of a file that is let go. One inside another keeps the files as long as the outer one.
#[must_use]
pub struct KeptReads {
    /// Whether it is the outer one.
    outer: bool,
    _here: PhantomData<std::rc::Rc<()>>,
}

impl KeptReads {
    pub fn begin() -> Self {
        let outer = KEEPING.with_borrow_mut(|keeping| {
            let outer = keeping.is_none();
            keeping.get_or_insert_default();
            outer
        });
        Self { outer, _here: PhantomData }
    }
}

impl Drop for KeptReads {
    fn drop(&mut self) {
        if !self.outer {
            return;
        }
        let keeping = KEEPING.take();
        let (loses_bytes, loses_unread) = keeping.as_ref().map_or((false, false), Keeping::holds_last_bytes);
        let mut cache = cache();
        // Release the token under the cache lock so it stays live during other trims.
        drop(keeping);
        if loses_unread {
            UNREADABLE_NOTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let held = cache.count();
        for reads in cache.entries.values_mut() {
            drop_oldest(reads, FILE_READS + 1, |x| !x.is_kept());
        }
        cache.trim(CACHE_SIZE, CACHE_BYTES);
        if loses_bytes || cache.count() < held {
            READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Register how files are read (the first registration stays).
pub fn set_loader(l: Loader) {
    // Already set: the same loader, registered by another session.
    let _ = LOADER.set(l);
}

/// The most files kept read whatever their size.
const CACHE_SIZE: usize = 64;
/// Past [`CACHE_SIZE`], the most bytes of files kept read (their own sizes, standing for what
/// reading them holds; reads that share one buffer count as [`SharedBuffer::counted`] says).
const CACHE_BYTES: usize = 256 << 20;
/// The most reads kept for one caller of one file whose inks become RGB, each under other color
/// settings: open documents with different CMYK profiles can show it side by side.
const COLOR_READS: usize = 4;
/// The most reads kept of one file for all callers ([`set_read_scope`]).
const FILE_READS: usize = 2 * COLOR_READS;

/// A placed document's file read: the art it shows, ready to draw with its own resources.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadDocument {
    key: String,
    /// Read from the preview, not the file.
    pub(crate) preview: bool,
    /// The bytes read (what tells a cached read is still the one shown).
    bytes: Arc<Vec<u8>>,
    /// The artboard (or art bounds) shown: what the object's box shows.
    pub frame: Rect,
    /// The art as one group, in the file's coordinates. Its images, symbols and patterns are
    /// `doc`'s, under their own names.
    pub art: Arc<Node>,
    /// The file's resources and setup (no layers: the art is `art`).
    pub doc: Arc<Document>,
    /// `art` with the swatch links it takes in the document that shows it, where they differ
    /// ([`PlacedSwatchLinks`]). `art` is drawn with the swatches of `doc`.
    linked: Option<Arc<Node>>,
    /// What the names of its resources start with in the document that mounted it, when that is not
    /// [`prefix`] of the placement's key ([`Document::free_prefix`]).
    mounted_under: Option<Arc<str>>,
    /// The art the document that mounted this read shows instead of `art`, under the names its
    /// resources have there ([`Document::set_placed_art`]), and the placement key in those names.
    replaced: Option<(Arc<Node>, Arc<str>)>,
    caches: ReadCaches,
    inks: ReadInks,
}

/// The color settings that inks became RGB through as a file was read ([`watch_inks`]), with the
/// placed document it was read for, so that other settings can read it again
/// ([`read_in_active_colors`]). `None` when the art shows no such inks, and for a preview. The art
/// tells two reads apart: they are equal whatever is noted here.
#[derive(Clone, Default)]
struct ReadInks {
    through: Option<Arc<(PlacedDocument, InkSource)>>,
    /// The art of an earlier read, for settings that a file it links to was gone for ([`Cache::insert`]).
    stand_in: bool,
}

impl ReadInks {
    fn new(p: &PlacedDocument, inks: Option<InkSource>) -> Self {
        Self { through: inks.map(|inks| Arc::new((p.clone(), inks))), stand_in: false }
    }

    /// Would some of the inks become other colors in the color settings `now`?
    fn changed(&self, now: &Cms) -> bool {
        self.through.as_ref().is_some_and(|read| read.1.changed(now))
    }

    /// Tells the watch on this thread ([`watch_inks`]) of the inks.
    fn note(&self) {
        if let Some(read) = &self.through {
            note_inks(&read.1);
        }
    }
}

impl PartialEq for ReadInks {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for ReadInks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadInks").field("any", &self.through.is_some()).field("stand_in", &self.stand_in).finish()
    }
}

/// Values derived from a read on demand. Equality ignores them, and each clone starts with empty caches.
#[derive(Default)]
struct ReadCaches {
    /// Resources under [`RESOURCE_PREFIX`]. The second entry gives brushed strokes their file owner.
    named: [OnceLock<Arc<Document>>; 2],
    /// The read with a numbered prefix that [`ReadDocument::under`] gave last, so the frames after
    /// it get the same one.
    numbered: Mutex<Option<Arc<ReadDocument>>>,
    image_places: OnceLock<bool>,
    objects: OnceLock<usize>,
    places_files: OnceLock<bool>,
}

impl Clone for ReadCaches {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for ReadCaches {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for ReadCaches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadCaches")
            .field("named", &self.named.each_ref().map(|made| made.get().is_some()))
            .field("image_places", &self.image_places)
            .field("objects", &self.objects)
            .field("places_files", &self.places_files)
            .finish_non_exhaustive()
    }
}

impl ReadDocument {
    /// A document holding only this file's resources, under the names that the art of a placed
    /// document of `key` asks for ([`Self::resource_prefix`]). For the key this read was made for
    /// they are made once, so the art of its symbols and patterns keeps its `Arc`s from frame to
    /// frame.
    fn named_resources(&self, key: &str) -> Arc<Document> {
        let make = || {
            let mut d = Document::new(1.0, 1.0);
            d.layers.clear();
            d.swatches.clear();
            d.swatch_groups.clear();
            add_resources(&mut d, &self.doc, key, &self.resource_prefix(key));
            Arc::new(d)
        };
        if key == self.key && !keeps_placed_composite_fonts(&self.doc) {
            self.caches.named[usize::from(names_brush_owners())].get_or_init(make).clone()
        } else {
            make()
        }
    }

    /// How many objects the art and the symbols, patterns, graph designs and stored brushes of the file
    /// hold, opacity-mask art included.
    pub fn object_count(&self) -> usize {
        *self.caches.objects.get_or_init(|| self.art_and_resources().map(|art| art.count_with_masks()).sum())
    }

    /// The art, then that of the symbols, graph designs, patterns and stored brushes of the file. The read
    /// has the art of the brushes mounted ([`Document::mounted_art`]).
    fn art_and_resources(&self) -> impl Iterator<Item = &Arc<Node>> {
        let doc = &self.doc;
        std::iter::once(&self.art)
            .chain(doc.symbols.iter().map(|s| &s.art))
            .chain(doc.graph_designs.iter().map(|g| &g.art))
            .chain(doc.patterns.iter().flat_map(|p| &p.art))
            .chain(doc.mounted_art.iter().map(|(art, _)| art))
    }

    /// Visit the placed documents in the art and in the symbols, graph designs, patterns and stored brushes
    /// of the file, opacity-mask art included.
    pub fn visit_placed<'a>(&'a self, mut f: impl FnMut(&'a PlacedDocument)) {
        for art in self.art_and_resources() {
            walk_all(art, &mut |n| {
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    f(p);
                }
            });
        }
    }

    /// Whether [`Self::visit_placed`] visits any.
    pub fn places_files(&self) -> bool {
        *self.caches.places_files.get_or_init(|| {
            let mut any = false;
            self.visit_placed(|_| any = true);
            any
        })
    }

    /// Whether the art, or that of a symbol it shows, holds objects that can place images of their own.
    /// Of art given in place of the file's, any symbol instance counts: its symbols are not in this read.
    pub fn holds_image_places(&self) -> bool {
        use crate::symbol_overrides::{holds_image_places, shows_image_places};
        *self.caches.image_places.get_or_init(|| match self.replaced_art() {
            Some(art) => holds_image_places(art),
            None => shows_image_places(&self.doc, &self.art),
        })
    }

    /// The documents that hold the resources of the file, as it is drawn and as it is edited.
    fn documents(&self) -> impl Iterator<Item = &Document> {
        std::iter::once(&*self.doc).chain(self.doc.editable_read.iter().map(|(doc, _)| &**doc))
    }

    /// Returns the image files and their proxy buffers.
    fn image_files(&self) -> impl Iterator<Item = Arc<Vec<u8>>> {
        self.documents().flat_map(|d| d.images.values().flat_map(|b| std::iter::once(&b.bytes).chain(&b.proxy))).cloned()
    }

    /// Whether this is the saved preview, one image, and not the file.
    pub fn is_preview(&self) -> bool {
        self.preview
    }

    /// Whether this read shows earlier art, with its inks as they were, in place of a read that misses a
    /// linked file. Earlier art without inks is right in all color settings: its own read is given for
    /// it, which is not a stand-in.
    pub fn is_stand_in(&self) -> bool {
        self.inks.stand_in
    }

    /// The art to put in the document that shows the file, in place of the placed document.
    fn expanded_art(&self) -> &Node {
        self.linked.as_ref().unwrap_or(&self.art)
    }

    /// What the names of its resources start with in the document that mounted it for the
    /// placements of `key`.
    pub fn resource_prefix(&self, key: &str) -> String {
        self.mounted_under.as_deref().map_or_else(|| prefix(key), str::to_owned)
    }

    /// This read with its resources mounted under `names` for the placements of `key`: the same
    /// read when it has them there, and the read given before when `names` is the one it had.
    fn under(self: Arc<Self>, key: &str, names: &str) -> Arc<Self> {
        let mounted_under: Option<Arc<str>> = (names != prefix(key)).then(|| names.into());
        if self.mounted_under == mounted_under {
            return self;
        }
        // Nothing panics while the lock is held, so the read in it is whole.
        let mut kept = self.caches.numbered.lock().unwrap_or_else(PoisonError::into_inner);
        match &*kept {
            Some(read) if read.mounted_under == mounted_under => read.clone(),
            _ => kept.insert(Arc::new(Self { mounted_under, ..(*self).clone() })).clone(),
        }
    }

    /// Whether this and `other`, reads for the same key, give the same art to a document.
    fn shows_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.bytes, &other.bytes) && self.preview == other.preview && self.expanded_art() == other.expanded_art()
    }

    /// A copy of the art, its resources renamed with `prefix` and its brushed strokes naming their
    /// brushes by `brushes`. Art that [`Document::set_placed_art`] gave has these names already.
    fn named_art(&self, prefix: &str, brushes: BrushNames<'_>) -> Node {
        let mut art = self.replaced_art().map_or_else(
            || {
                let mut art = self.expanded_art().clone();
                rename_resources(&mut art, prefix, brushes);
                art
            },
            |art| art.as_ref().clone(),
        );
        keep_placed_composite_fonts(&mut art, &self.doc);
        art
    }

    /// The art that [`Document::set_placed_art`] gave in place of the file's: its images, symbols and
    /// patterns are those of the document that mounted this read, not of [`Self::doc`].
    pub fn replaced_art(&self) -> Option<&Arc<Node>> {
        self.replaced.as_ref().map(|(art, _)| art)
    }

    /// The read without the mounting document's replacement art.
    fn without_replacement(read: &Arc<Self>) -> Arc<Self> {
        if read.replaced.is_some() { Arc::new(Self { replaced: None, ..(**read).clone() }) } else { read.clone() }
    }

    /// The art a document that mounted this read shows: [`Self::replaced_art`], else the file's.
    pub fn shown_art(&self) -> &Arc<Node> {
        self.replaced_art().unwrap_or(&self.art)
    }

    /// What the names in [`Self::named_art`] start with where this read is mounted under `key`.
    fn mounted_prefix(&self, key: &str) -> String {
        self.resource_prefix(self.replaced.as_ref().map_or(key, |(_, key)| key))
    }

    /// Collect placements in the main and stored brush art under the names their mounted resources use.
    fn collect_read_placements(&self, key: &str, placements: &mut BTreeMap<String, Vec<PlacedDocument>>) {
        if self.preview || nesting(key) >= MAX_DEPTH || self.doc.images.is_empty() {
            return;
        }
        let namespace = self.resource_prefix(key);
        for art in std::iter::once(self.expanded_art()).chain(self.doc.mounted_art.iter().map(|(art, _)| art.as_ref())) {
            walk_all(art, &mut |n| {
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    let key = format!("{namespace}{}", p.key);
                    placements.entry(key.clone()).or_default().push(PlacedDocument { key, ..(**p).clone() });
                }
            });
        }
    }
}

/// The document and art of a read with the template sublayers that drawing leaves out.
pub(crate) type EditableRead = (Arc<Document>, Arc<Node>);

impl ReadDocument {
    /// `read` with the template sublayers it leaves out ([`Document::keep_editable_read`]): what an
    /// editable copy is made from.
    fn editable(read: Arc<Self>) -> Arc<Self> {
        match &read.doc.editable_read {
            // `linked` was made from the art as drawn.
            Some((doc, art)) => Arc::new(Self { doc: doc.clone(), art: art.clone(), linked: None, ..(*read).clone() }),
            None => read,
        }
    }
}

type PreparedReads = Arc<BTreeMap<String, Arc<ReadDocument>>>;

#[derive(Clone)]
struct PreparedScopeReads {
    verified: PreparedReads,
    /// The reads whose resources were mounted for the current vector output.
    collected: Option<Arc<PlacementFiles>>,
}

thread_local! {
    static PREPARED: RefCell<Option<PreparedScopeReads>> = const { RefCell::new(None) };
}

/// The scopes of the reads of a thread, which [`crate::depth::with_deep_stack`] carries to the thread that
/// does the work: read with [`read_scopes`] before it starts, set with [`set_read_scopes`] there and back here.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct ReadScopes {
    known_files: bool,
    previews_only: bool,
    keeping: Option<Keeping>,
    prepared: Option<PreparedScopeReads>,
    most_baked: Option<usize>,
    largest_baked_use: Option<Option<usize>>,
    placed_composite_fonts: Option<bool>,
    nested: nested_reads::NestedReads,
}

/// The read scopes of this thread ([`ReadScopes`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_scopes() -> ReadScopes {
    ReadScopes {
        known_files: KNOWN_FILES.get(),
        previews_only: PREVIEWS_ONLY.with(std::cell::Cell::get),
        keeping: KEEPING.with_borrow(|keeping| keeping.clone()),
        prepared: PREPARED.with_borrow(|reads| reads.clone()),
        most_baked: MOST_BAKED.get(),
        largest_baked_use: LARGEST_BAKED_USE.get(),
        placed_composite_fonts: PLACED_COMPOSITE_FONTS.get(),
        nested: nested_reads::nested_reads(),
    }
}

/// Puts the read scopes `scopes` on this thread ([`read_scopes`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn set_read_scopes(scopes: &ReadScopes) {
    KNOWN_FILES.set(scopes.known_files);
    PREVIEWS_ONLY.with(|p| p.set(scopes.previews_only));
    KEEPING.with_borrow_mut(|keeping| *keeping = scopes.keeping.clone());
    PREPARED.with_borrow_mut(|reads| *reads = scopes.prepared.clone());
    MOST_BAKED.set(scopes.most_baked);
    LARGEST_BAKED_USE.set(scopes.largest_baked_use);
    PLACED_COMPOSITE_FONTS.set(scopes.placed_composite_fonts);
    nested_reads::set_nested_reads(&scopes.nested);
}

/// Whether this thread has output reads prepared by [`Document::use_prepared_placed_reads`] in scope.
pub fn prepared_placed_reads_in_scope() -> bool {
    PREPARED.with_borrow(Option::is_some)
}

/// Makes one output document's verified reads available to drawing code that only has the
/// placed object. Nested outputs restore their caller's reads.
#[must_use]
pub struct PlacedReadScope(Option<PreparedScopeReads>, std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for PlacedReadScope {
    fn drop(&mut self) {
        PREPARED.with(|reads| reads.replace(std::mem::take(&mut self.0)));
    }
}

impl Document {
    /// Keep this read with the output document. Its source bytes and resolved child art stay
    /// together even when another instance of the same file is read elsewhere.
    pub fn keep_placed_read(&mut self, p: &PlacedDocument, bytes: Arc<Vec<u8>>, (doc, art, frame): (Document, Node, Rect)) {
        let read = ReadDocument {
            key: p.key.clone(),
            preview: false,
            bytes,
            frame,
            art: Arc::new(art),
            doc: Arc::new(doc),
            linked: None,
            mounted_under: None,
            replaced: None,
            caches: Default::default(),
            inks: Default::default(),
        };
        Arc::make_mut(&mut self.prepared_placed).insert(p.key.clone(), Arc::new(read));
    }

    /// Keep `doc` and `art` with this document of a placed file's read, which leaves out template
    /// sublayers they hold: editable copies are made from them ([`Self::with_editable_placed_art`]).
    pub fn keep_editable_read(&mut self, doc: Document, art: Arc<Node>) {
        self.editable_read = Some((Arc::new(doc), art));
    }

    /// Drop the original art and resources kept for editable copies from this drawing-only document.
    pub fn drop_editable_read(&mut self) {
        self.editable_read = None;
    }

    /// Whether this document keeps art outside what `retained_bytes` counts for a placed proof.
    pub fn retains_unmeasured_proof_art(&self) -> bool {
        !self.kept_inline_sizes.is_empty()
            || !self.prepared_placed.is_empty()
            || !self.placed_reads.files.is_empty()
            || !self.placed_reads.baked.is_empty()
            || !self.placed_reads.named.is_empty()
            || !self.placed_reads.brush_art.is_empty()
    }

    /// Whether `source` keeps all the art that [`Self::retains_unmeasured_proof_art`] looks for in this
    /// document, a proof prepared from `source`: the proof then adds none of it while `source` is kept.
    pub fn shares_unmeasured_proof_art(&self, source: &Document) -> bool {
        let (own, theirs) = (&self.placed_reads, &source.placed_reads);
        self.kept_inline_sizes.is_shared_with(&source.kept_inline_sizes)
            && Arc::ptr_eq(&self.prepared_placed, &source.prepared_placed)
            && Arc::ptr_eq(&own.files, &theirs.files)
            && Arc::ptr_eq(&own.baked, &theirs.baked)
            && Arc::ptr_eq(&own.named, &theirs.named)
            && Arc::ptr_eq(&own.brush_art, &theirs.brush_art)
    }

    /// This document of a placed file's read and the art it shows, `art`, as the file's own Don't
    /// Fill Open Paths draws them ([`Self::with_open_fills_hidden`]). When that takes fills away, the
    /// document keeps the art with them for editable copies ([`Self::keep_editable_read`]).
    pub fn read_with_open_fills_hidden(self, art: Node) -> (Document, Node) {
        let shown = match self.with_open_fills_hidden() {
            std::borrow::Cow::Borrowed(_) => None,
            std::borrow::Cow::Owned(drawn) => {
                let shown = drawn.with_open_fills_hidden_in(&art).into_owned();
                Some((drawn, shown))
            }
        };
        let Some((mut drawn, shown)) = shown else { return (self, art) };
        if drawn.editable_read.is_none() {
            drawn.keep_editable_read(self, Arc::new(art));
        }
        (drawn, shown)
    }

    /// Make this output document's verified reads available while measuring and drawing it.
    pub fn use_prepared_placed_reads(&self) -> PlacedReadScope {
        let prepared = PreparedScopeReads { verified: self.prepared_placed.clone(), collected: None };
        PlacedReadScope(PREPARED.with(|reads| reads.replace(Some(prepared))), std::marker::PhantomData)
    }

    /// A scope that starts with the reads of the caller's scope, or with this document's when there
    /// is none. What is mounted while it is alive is given to drawing code that only has the placed
    /// object, and the caller's reads are back once it ends.
    pub fn nest_placed_reads(&self) -> PlacedReadScope {
        let prepared = PREPARED.with_borrow(|reads| match reads {
            Some(reads) => PreparedScopeReads { verified: reads.verified.clone(), collected: reads.collected.clone() },
            None => PreparedScopeReads { verified: self.prepared_placed.clone(), collected: None },
        });
        PlacedReadScope(PREPARED.with(|reads| reads.replace(Some(prepared))), std::marker::PhantomData)
    }

    /// The art of placed document `p` of this document read from its file: the read this output
    /// document keeps, else the file's bytes read now. `None` when only the preview can be had.
    pub fn read_placed_file(&self, p: &PlacedDocument) -> Option<Arc<ReadDocument>> {
        if let Some((read, _)) = self.placed_reads.get(&p.key) {
            return read.clone().filter(|e| !e.preview);
        }
        if let Some(read) = prepared_read(&p.key, None).or_else(|| self.prepared_placed.get(&p.key).cloned()) {
            return (!read.preview).then_some(read);
        }
        read(p, &full_bytes(p, self.images.get(&p.key)?)?)
    }

    /// Keep the reads that the file of `read` has for the placed documents in its art, which joined
    /// this document, here and in the scope in use ([`Self::use_prepared_placed_reads`]), and which
    /// of the file's images are saved previews. `renamed`: the keys that changed when the art
    /// joined, each with its new one. Reads of the same key that are there already stay.
    pub fn keep_placed_reads_of(&mut self, read: &ReadDocument, renamed: &BTreeMap<String, String>) {
        let images = &self.images;
        // A file's image that no art uses did not join, and its key can be another image's here.
        let joined = |keys: &BTreeSet<String>| {
            let joined = keys.iter().filter_map(|key| {
                let here = renamed.get(key).unwrap_or(key);
                (images.get(here)? == read.doc.images.get(key)?).then(|| here.clone())
            });
            joined.collect::<Vec<_>>()
        };
        self.placed_preview_keys.extend(joined(&read.doc.placed_preview_keys));
        self.placed_preview_read_limit.extend(joined(&read.doc.placed_preview_read_limit));
        self.image_preview_read_limit.extend(joined(&read.doc.image_preview_read_limit));
        let inner = &read.doc.prepared_placed;
        if inner.is_empty() {
            return;
        }
        let add = |reads: &mut PreparedReads| {
            let reads = Arc::make_mut(reads);
            for (key, e) in inner.iter() {
                reads.entry(renamed.get(key).unwrap_or(key).clone()).or_insert_with(|| e.clone());
            }
        };
        add(&mut self.prepared_placed);
        PREPARED.with_borrow_mut(|scope| {
            if let Some(scope) = scope {
                add(&mut scope.verified);
            }
        });
    }
}

fn prepared_read(key: &str, bytes: Option<&Arc<Vec<u8>>>) -> Option<Arc<ReadDocument>> {
    PREPARED.with_borrow(|reads| {
        prepared_entry(&reads.as_ref()?.verified, key, MAX_DEPTH).filter(|e| bytes.is_none_or(|b| Arc::ptr_eq(b, &e.bytes))).cloned()
    })
}

/// Vector output adds a resource prefix for each parent placement. Follow those prefixes back
/// to the prepared child in its own source document, without the number that the prefix of a parent
/// can end with ([`Document::free_prefix`]). A number at the end of `key` itself is part of it.
fn prepared_entry<'a>(reads: &'a PreparedReads, key: &str, depth: usize) -> Option<&'a Arc<ReadDocument>> {
    if let Some(read) = reads.get(key) {
        return Some(read);
    }
    let (parent, local) = key.rsplit_once('/')?;
    let (parent, depth) = (parent.strip_prefix(RESOURCE_PREFIX)?, depth.checked_sub(1)?);
    let read = prepared_entry(reads, parent, depth).or_else(|| prepared_entry(reads, unnumbered(parent)?, depth))?;
    read.doc.prepared_placed.get(local)
}

type PlacementFiles = BTreeMap<String, Option<Arc<ReadDocument>>>;
type MountedBrushArt = BTreeMap<String, BTreeMap<String, (String, Vec<Node>)>>;
type MountedSwatchLinks = BTreeMap<String, Arc<PlacedSwatchLinks>>;
/// The names of the symbols' copies without 9-slice guides, by symbol name.
type UnslicedCopies = BTreeMap<String, String>;
/// Placement dependencies of resources owned by a higher layer, such as stored brushes.
pub type PlacementDependencies = fn(&Document, &[&Node]) -> Vec<PlacedDocument>;

/// The key of a file that another is placed in, with its own art and what baking made of it
/// ([`Document::art_around`]).
type ArtAround = (String, Option<Arc<Node>>, Option<BakedArt>);

/// The files placed in others that one pass of [`Document::mount_placements`] reads.
#[derive(Default)]
struct NestedReads {
    /// The most of them that it reads in full. `None`: all of them.
    limit: Option<usize>,
    /// How many it has read.
    count: usize,
    /// Whether it reads each one that it came to, by the key that the file is read by.
    decided: HashMap<String, bool>,
}

impl NestedReads {
    /// Whether the file read by `key` is read in full: as decided for it under another name, else when
    /// it is `kept` or within the limit. It counts once for all its names.
    fn admits(&mut self, key: &str, kept: bool) -> bool {
        if let Some(&admitted) = self.decided.get(key) {
            return admitted;
        }
        let admitted = kept || self.limit.is_none_or(|limit| self.count < limit);
        self.count += usize::from(admitted);
        self.decided.insert(key.to_owned(), admitted);
        admitted
    }
}

#[derive(Clone, Default)]
pub(crate) struct PlacedReads {
    files: Arc<PlacementFiles>,
    /// The keys in `files` that are private names ([`Document::mount_placed_aliases`]), each with the key
    /// that its file is read by.
    alias_of: Arc<BTreeMap<String, String>>,
    /// What baking made of the art of files in `files` ([`Document::bake_placed_art`]).
    baked: Arc<BTreeMap<String, BakedArt>>,
    pub(crate) symbol_sizes: Arc<BTreeMap<String, serde_json::Value>>,
    pub(crate) symbol_guides: Arc<BTreeMap<String, SymbolNineSlice>>,
    unsliced_symbols: Arc<BTreeSet<String>>,
    /// See [`Document::unsliced_copy`].
    unsliced_copies: Arc<UnslicedCopies>,
    brush_art: Arc<MountedBrushArt>,
    brush_dependencies: Option<PlacementDependencies>,
    /// The brushes of placed files that are in the document's own library
    /// ([`Document::set_carried_brushes`]).
    carried: Option<Arc<CarriedLibrary>>,
    /// The keys in `files` whose art names this document's own resources
    /// ([`Document::give_placed_art`]).
    own_names: Arc<BTreeSet<String>>,
    /// The reads whose resources [`Document::with_read_resources`] added, by placement key.
    named: Arc<BTreeMap<String, Arc<ReadDocument>>>,
    mounted: Arc<MountedNames>,
    /// The document's own swatches by name before mounting, when mounted art links to the
    /// definitions of its file ([`Document::separate_placed_swatches`]).
    own_swatches: Option<Arc<BTreeMap<String, Swatch>>>,
    /// Whether links to swatches that the document defines differently take private names too
    /// ([`Document::separate_all_placed_swatches`]).
    keeps_conflicts: bool,
    /// The files' definitions keyed by their private names, with their original names in the swatches.
    private_swatches: Arc<BTreeMap<String, Swatch>>,
    /// How the art of each mounted file links to swatches, by placement, when
    /// [`Document::separate_placed_swatches`] tells them apart.
    swatch_links: Arc<MountedSwatchLinks>,
}

/// What [`Document::set_carried_brushes`] was given.
struct CarriedLibrary {
    names: CarriedBrushes,
    dependencies: PlacementDependencies,
}

/// The names of the resources that mounting placed documents added to a prepared document. A
/// document can hold resources of its own whose names start with [`RESOURCE_PREFIX`] too: a save
/// for a version before placed documents writes the art they show with such names.
#[derive(Clone, Default)]
struct MountedNames {
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
    images: BTreeSet<String>,
}

/// How the colors of a placed file's art link to swatches in the document that shows it: a link
/// to a swatch the document defines the same way stays, and one to a swatch the document defines
/// differently is dropped, so the color keeps its look.
pub struct PlacedSwatchLinks {
    /// What a link to each of the file's swatches becomes.
    links: BTreeMap<String, Option<String>>,
    /// The start of the private names (`placed:<key>/swatch/`, with a number after `swatch` when
    /// swatches of the file or the document have such names) that links to swatches only the file
    /// defines take. Links to swatches the file does not define are dropped then.
    private: Option<String>,
}

impl PlacedSwatchLinks {
    /// The links of the art of `file`, placed under `key` in `host`. `agrees` tells whether `host`
    /// defines a swatch of that name the same way (`None`: it has none of that name). With
    /// `private`, swatches only the file defines take private names.
    pub fn new(file: &Document, key: &str, host: &Document, private: bool, agrees: impl Fn(&Swatch) -> Option<bool>) -> Self {
        let private = private.then(|| {
            let names: BTreeSet<&str> = file.swatches_iter().map(|w| w.name.as_str()).collect();
            let taken = |start: &str| names.range(start..).next().is_some_and(|name| name.starts_with(start)) || host.own_swatch_starts_with(start);
            let mut start = format!("{}swatch/", prefix(key));
            let mut number = 1usize;
            while taken(&start) {
                number += 1;
                start = format!("{}swatch{number}/", prefix(key));
            }
            start
        });
        let mut links = BTreeMap::new();
        for w in file.swatches_iter() {
            links.entry(w.name.clone()).or_insert_with(|| match (agrees(w), &private) {
                (Some(false), _) => None,
                (None, Some(private)) => Some(format!("{private}{}", w.name)),
                _ => Some(w.name.clone()),
            });
        }
        Self { links, private }
    }

    /// Point `link` where a color of the file's art links to in the document. A link that this gave
    /// already stays. True when it changed.
    pub fn relink(&self, link: &mut Option<String>) -> bool {
        let Some(name) = link.as_deref() else { return false };
        let target = match (self.links.get(name), &self.private) {
            (Some(target), _) => target.clone(),
            (None, Some(private)) if name != REGISTRATION => {
                let given = name.strip_prefix(private.as_str()).and_then(|own| self.links.get(own));
                if given.is_some_and(|given| given.as_deref() == Some(name)) {
                    return false;
                }
                None
            }
            _ => return false,
        };
        if target.as_deref() == Some(name) {
            return false;
        }
        *link = target;
        true
    }

    /// Whether [`Self::relink`] can change a link.
    pub fn changes(&self) -> bool {
        self.private.is_some() || self.links.values().any(Option::is_none)
    }

    /// The swatches of `file` (the one the links were made for) that take private names, under
    /// those names. Their own colors link as the art does.
    pub fn private_swatches(&self, file: &Document) -> BTreeMap<String, Swatch> {
        let mut out = BTreeMap::new();
        for w in file.swatches_iter() {
            if let Some(Some(name)) = self.links.get(&w.name)
                && *name != w.name
            {
                out.entry(name.clone()).or_insert_with(|| {
                    let mut w = w.clone();
                    w.paint.map_links(&mut |_, link, _| self.relink(link));
                    w
                });
            }
        }
        out
    }

    /// Let the links to the swatches of `file` stay that differ from those of `host` only in the
    /// links that this drops: a tint or a gradient whose base swatch `host` defines differently.
    /// Links that name a swatch of `host` that `file` lacks are dropped too.
    fn share_relinked(&mut self, file: &Document, host: &Document) {
        for w in host.swatches_iter().filter(|w| w.name != REGISTRATION) {
            self.links.entry(w.name.clone()).or_insert(None);
        }
        // A link names the first swatch of its name.
        let mut seen = BTreeSet::new();
        let mut waiting: Vec<(&Swatch, &Swatch)> = file
            .swatches_iter()
            .filter(|w| seen.insert(w.name.as_str()) && matches!(self.links.get(&w.name), Some(None)))
            .filter_map(|w| Some((w, host.swatch(&w.name)?)))
            .filter(|(w, held)| (w.global, w.spot) == (held.global, held.spot))
            .collect();
        // A swatch is compared after those it links to. Swatches that link to each other stay dropped.
        let mut undecided: BTreeSet<&str> = waiting.iter().map(|(w, _)| w.name.as_str()).collect();
        loop {
            let before = waiting.len();
            waiting.retain(|(w, held)| {
                let (mut paint, mut early) = (w.paint.clone(), false);
                paint.map_links(&mut |_, link, _| {
                    early |= link.as_deref().is_some_and(|base| base != w.name && undecided.contains(base));
                    false
                });
                if early {
                    return true;
                }
                undecided.remove(w.name.as_str());
                // A gradient swatch's paint can name the swatch itself.
                self.links.insert(w.name.clone(), Some(w.name.clone()));
                self.relink_paint(&mut paint);
                if paint != held.paint {
                    self.links.insert(w.name.clone(), None);
                }
                false
            });
            if waiting.len() == before {
                break;
            }
        }
    }

    /// Link the colors of `paint` as [`Self::relink`] says. Without private names, the link of a
    /// gradient to its own swatch too. True when any changed.
    fn relink_paint(&self, paint: &mut Paint) -> bool {
        let colors = paint.map_links(&mut |_, link, _| self.relink(link));
        let gradient = match paint {
            Paint::Gradient(g) if self.private.is_none() => self.relink(&mut g.swatch),
            _ => false,
        };
        colors | gradient
    }

    /// The paints of `art` and its subtree linked by [`Self::relink_paint`]; how many changed. The
    /// art stays shared when none does.
    fn relink_art(&self, art: &mut Arc<Node>) -> usize {
        crate::swatches::map_tree(art, &mut |p| {
            if !matches!(p, Paint::Solid { .. } | Paint::Gradient(_)) {
                return None;
            }
            let mut paint = p.clone();
            self.relink_paint(&mut paint).then_some(paint)
        })
    }
}

impl PlacedReads {
    fn get(&self, key: &str) -> Option<(&Option<Arc<ReadDocument>>, bool)> {
        self.files.get(key).map(|read| (read, self.brush_dependencies.is_some()))
    }

    /// What gives the files that brushes place, when those are mounted too.
    fn dependencies(&self) -> Option<PlacementDependencies> {
        self.brush_dependencies.or_else(|| Some(self.carried.as_ref()?.dependencies))
    }

    /// The key in `files` of the file that the one of `key` is placed in. `None` when it is not
    /// placed in another.
    fn parent_key<'a>(&self, key: &'a str) -> Option<&'a str> {
        let (parent, _) = key.rsplit_once('/')?;
        Some(self.file_key(parent.strip_prefix(RESOURCE_PREFIX)?))
    }

    /// The key in `files` of the file whose resources are under `placed:<name>/`: `name`, or without
    /// the number that [`Document::free_prefix`] gave the names.
    fn file_key<'a>(&self, name: &'a str) -> &'a str {
        if self.files.contains_key(name) { name } else { unnumbered(name).filter(|key| self.files.contains_key(*key)).unwrap_or(name) }
    }
}

#[derive(Clone)]
pub struct PlacedBrushIdentity(Arc<PlacementFiles>, Arc<MountedBrushArt>, Arc<MountedSwatchLinks>);

impl PlacedBrushIdentity {
    fn reads(&self) -> impl Iterator<Item = (&str, Option<*const ReadDocument>)> {
        self.0.iter().map(|(key, read)| (key.as_str(), read.as_ref().map(Arc::as_ptr)))
    }
}

impl PartialEq for PlacedBrushIdentity {
    fn eq(&self, other: &Self) -> bool {
        (Arc::ptr_eq(&self.1, &other.1) || (self.1.is_empty() && other.1.is_empty()))
            && (Arc::ptr_eq(&self.2, &other.2) || (self.2.is_empty() && other.2.is_empty()))
            && (Arc::ptr_eq(&self.0, &other.0) || (self.0.len() == other.0.len() && self.reads().eq(other.reads())))
    }
}

impl Eq for PlacedBrushIdentity {}

impl std::hash::Hash for PlacedBrushIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (!self.1.is_empty()).then_some(Arc::as_ptr(&self.1)).hash(state);
        (!self.2.is_empty()).then_some(Arc::as_ptr(&self.2)).hash(state);
        self.0.len().hash(state);
        for read in self.reads() {
            read.hash(state);
        }
    }
}

impl PartialEq for PlacedReads {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for PlacedReads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacedReads").field("count", &self.files.len()).finish()
    }
}

struct Entry {
    e: Arc<ReadDocument>,
    used: u64,
    /// The [`KeptReads`] that used it ([`Keeping::token`]).
    kept_for: Vec<Weak<()>>,
    /// What it was read for. `None` for a preview.
    placed: Option<PlacedDocument>,
    /// Whether it was made for its caller from the bytes another caller's read was made from, since
    /// it may read the path of `placed` ([`read_for_caller`]).
    by_path: bool,
    /// What the caller that read it may read. `None` when none is registered ([`set_read_scope`]).
    scope: Option<Arc<dyn ReadScope>>,
    /// Whether a read of the same bytes by any caller shows the same: a preview, or a file without
    /// images, which could be linked ones.
    shared: bool,
    /// What the art and resources of the read hold ([`art_bytes`]).
    art_bytes: usize,
}

/// The estimated size of the drawing and editable art and resources, without the buffer the read is
/// from and the renamed copies of its symbols and patterns, which share their anchors and images.
fn art_bytes(e: &ReadDocument) -> usize {
    let mut empty = Document::new(1.0, 1.0);
    empty.layers.clear();
    // The art as the one layer of a document that shares the resources of `empty`.
    let holding = |art: &Arc<Node>| {
        let mut d = empty.clone();
        d.layers = vec![art.clone()];
        d
    };
    let mut seen = HashSet::from([Arc::as_ptr(&e.bytes)]);
    let mut image_bytes = |doc: &Document| {
        let buffers = doc.images.values().flat_map(|b| b.proxy.iter().chain([&b.bytes]));
        buffers.filter(|b| seen.insert(Arc::as_ptr(b))).map(|b| b.capacity()).fold(0, usize::saturating_add)
    };
    let drawing = holding(&e.art);
    let mut parts = vec![drawing.retained_bytes(&empty), e.doc.retained_bytes(&empty), image_bytes(&e.doc)];
    if let Some((doc, art)) = &e.doc.editable_read {
        parts.extend([holding(art).retained_bytes(&drawing), doc.retained_bytes(&e.doc), image_bytes(doc)]);
    }
    parts.into_iter().fold(0, usize::saturating_add)
}

/// The reads kept that share one buffer of file bytes.
#[derive(Default)]
struct SharedBuffer {
    /// The size of the buffer.
    bytes: usize,
    reads: usize,
    /// What the art of all of them holds ([`Entry::art_bytes`]).
    art_bytes: usize,
}

impl SharedBuffer {
    /// What the reads count toward [`CACHE_BYTES`]. One read counts the size of its file. Several count
    /// it once with what their art holds, and at most the size of the file each.
    fn counted(&self) -> usize {
        self.bytes.saturating_mul(self.reads).min(self.bytes.saturating_add(self.art_bytes))
    }
}

impl Entry {
    /// Note its use at `clock` and by the [`KeptReads`] of this thread.
    fn mark_used(&mut self, clock: u64) {
        self.used = clock;
        KEEPING.with_borrow_mut(|keeping| {
            let Some(keeping) = keeping else { return };
            let token = Arc::downgrade(&keeping.token);
            if !self.kept_for.iter().any(|kept| kept.ptr_eq(&token)) && keeping.take(&self.e.bytes, self.art_bytes) {
                self.kept_for.retain(|kept| kept.strong_count() > 0);
                self.kept_for.push(token);
            }
        });
    }

    /// Whether a [`KeptReads`] that used it is alive.
    fn is_kept(&self) -> bool {
        self.kept_for.iter().any(|kept| kept.strong_count() > 0)
    }

    /// Whether the caller that read it may read the same files as the calling thread. The art is
    /// given to another caller only as [`read_for_caller`] allows.
    fn same_caller(&self) -> bool {
        self.scope.as_ref().is_none_or(|scope| scope.same_here())
    }

    /// Whether a read for `p` finds the same linked files: relative links start in the folder that the
    /// file is in. Without `p`, any folder will do.
    fn same_links(&self, p: Option<&PlacedDocument>) -> bool {
        self.shared || p.is_none_or(|p| self.placed.as_ref().is_none_or(|own| in_one_folder(own, p)))
    }

    /// Whether the calling thread's own read of the same bytes for `p` finds the same linked files.
    fn is_here(&self, p: Option<&PlacedDocument>) -> bool {
        self.shared || (self.same_caller() && self.same_links(p))
    }

    /// Whether it is what the calling thread's own read of `p`'s file in the color settings `now` shows.
    fn shows(&self, p: Option<&PlacedDocument>, now: &LazyCell<Arc<Cms>>) -> bool {
        self.is_here(p) && (self.e.inks.through.is_none() || !self.e.inks.changed(now))
    }

    /// It as [`Cache::last`] gives it for `p`.
    fn kept(&self, p: Option<&PlacedDocument>) -> KeptRead {
        KeptRead {
            read: self.e.clone(),
            placed: self.placed.clone(),
            here: self.same_caller() && self.same_links(p),
            by_path: self.by_path,
            links: !self.shared,
            cached: true,
        }
    }

    /// The most recent read for this caller and `p` when none of these reads show the current inks.
    /// When allowed, use the read of another caller or folder if there is none.
    fn outdated<'a>(kept: &'a [Self], p: Option<&PlacedDocument>, now: &Cms, allow_other: bool) -> Option<&'a Self> {
        let here = kept.iter().filter(|x| x.is_here(p));
        if here.clone().any(|x| !x.e.inks.changed(now)) {
            return None;
        }
        here.max_by_key(|x| x.used).or_else(|| if allow_other { kept.iter().max_by_key(|x| (x.same_caller(), x.used)) } else { None })
    }
}

/// Lets go of the least recently used of the reads that `counts` holds for, so that one more makes at
/// most `most` of them.
fn drop_oldest(kept: &mut Vec<Entry>, most: usize, counts: impl Fn(&Entry) -> bool) {
    while kept.iter().filter(|x| counts(x)).count() >= most
        && let Some(oldest) = kept.iter().enumerate().filter(|(_, x)| counts(x)).min_by_key(|(_, x)| x.used).map(|(i, _)| i)
    {
        kept.remove(oldest);
    }
}

/// How many of the linked files in the document `d` of a placed file show their stored previews: they
/// could not be read when it was.
pub fn unread_links(d: &Document) -> usize {
    d.images.values().filter(|b| b.is_proxy()).count()
}

/// The keys of the linked files that [`unread_links`] counts.
fn missing_links(d: &Document) -> BTreeSet<String> {
    d.images.iter().filter(|(_, b)| b.is_proxy()).map(|(key, _)| key.clone()).collect()
}

/// The path of the file that a read was made for.
fn placed_path(p: Option<&PlacedDocument>) -> Option<&str> {
    p.map(|p| p.link.path.as_str())
}

/// The folder of the file at `path`, up to its last separator, which its relative links start in.
/// Empty for a path that is only a name.
pub fn link_folder(path: &str) -> &str {
    path.rfind(['/', '\\']).map_or("", |at| &path[..=at])
}

/// Whether the files of `a` and `b` are in one folder.
fn in_one_folder(a: &PlacedDocument, b: &PlacedDocument) -> bool {
    link_folder(&a.link.path) == link_folder(&b.link.path)
}

/// A kept read, as [`kept_read`] finds it.
struct KeptRead {
    read: Arc<ReadDocument>,
    /// What it was read for ([`Entry::placed`]).
    placed: Option<PlacedDocument>,
    /// Whether it was made for a caller that may read the same files as this one, and for a file in
    /// the folder of the placement asked for ([`kept_read_for`]).
    here: bool,
    /// Whether the right to read the path of `placed` gave its caller the bytes ([`Entry::by_path`]).
    by_path: bool,
    /// Whether it holds images, which can be linked ones: an equal file in another folder can show
    /// others.
    links: bool,
    /// Whether it is from the cache, not from the reads prepared for output.
    cached: bool,
}

/// A file read while files it links to were missing.
struct StandIn {
    key: String,
    /// Where the file is: its relative links start in that folder.
    path: Option<String>,
    /// What the caller that was given that art, or earlier art in its place, may read.
    scope: Option<Arc<dyn ReadScope>>,
    /// The missing files ([`missing_links`]).
    missing: BTreeSet<String>,
}

/// The most [`StandIn`] records kept.
const MAX_STAND_INS: usize = 4096;

/// Reads by key and preview status. None of the lists is empty. A preview list holds reads of
/// distinct byte buffers. A full read list can hold reads whose inks became RGB in different colors
/// ([`ReadInks`]) or reads for callers that may read different files ([`Entry::scope`]).
#[derive(Default)]
struct Cache {
    entries: BTreeMap<(String, bool), Vec<Entry>>,
    /// Files and caller scopes whose art without a linked file may still be drawn after eviction.
    stand_ins: Vec<StandIn>,
    clock: u64,
}

static CACHE: std::sync::LazyLock<Mutex<Cache>> = std::sync::LazyLock::new(Default::default);

/// The revision of the placed-file caches ([`reads_revision`]).
static READS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A number that changes whenever a file or preview read is kept in the cache or let go from it,
/// so that [`read_cached`] and [`PlacedDocument::art`] can give art they did not give before: what
/// is measured from placed documents' art is measured again once it changes. It changes as well when
/// the bytes of a file read again are kept or let go ([`full_bytes`]), which decide what a document
/// that stores only the file's preview shows. It stays as it is when a preview kept already becomes
/// the latest: documents that store different previews take turns at that in each frame.
pub fn reads_revision() -> u64 {
    READS.load(std::sync::atomic::Ordering::Relaxed)
}

/// The redraw revision for art kept while linked files were missing ([`stand_ins_revision`]).
static STAND_INS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Changes when a read replaces earlier art kept while a linked file was missing, or when the
/// cache drops its record of which files used such art, so that the art is drawn again.
pub fn stand_ins_revision() -> u64 {
    STAND_INS.load(std::sync::atomic::Ordering::Relaxed)
}

/// What, besides the objects themselves, the art of the placed documents in `doc` depends on on this
/// thread: the reads kept ([`reads_revision`]), and whether [`BrushOwners`] or [`Crossed`] is on.
/// Who may read them is not in it: what is kept by it has its [`caller_scope`] beside it.
/// Art evaluated from the same objects at an equal state is the same. `None` where the art comes from
/// reads of an output document ([`Document::use_prepared_placed_reads`]) instead.
pub(crate) fn art_state(doc: &Document) -> Option<(u64, bool, bool)> {
    let prepared = PREPARED.with_borrow(Option::is_some) || !doc.placed_reads.files.is_empty() || !doc.placed_reads.named.is_empty();
    (!prepared).then(|| (reads_revision(), names_brush_owners(), crossed()))
}

/// A number for what a placed document can show on this thread: another one after a change of
/// [`reads_revision`] or of the access in force ([`ReadAccess`]), and the one before again once that
/// access is. What is drawn or measured from placed documents' art is kept by it.
pub fn reads_state() -> u64 {
    read_access().rotate_left(32) ^ reads_revision()
}

fn cache() -> MutexGuard<'static, Cache> {
    // A panic while the cache was held leaves it whole (entries are only inserted and removed).
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Cache {
    /// Track the reads that miss linked files, and the art that stands in for them, across eviction,
    /// and report when their art needs to be redrawn. `missing` are the files that the read for `p`
    /// which gave `e` misses, and `found` is whether `e` is that read.
    fn update_stand_ins(stand_ins: &mut Vec<StandIn>, p: Option<&PlacedDocument>, e: &ReadDocument, found: bool, missing: &BTreeSet<String>) -> bool {
        if found && e.preview {
            return false;
        }
        let path = placed_path(p);
        let is_here = |r: &StandIn| r.key == e.key && r.path.as_deref() == path && r.scope.as_ref().is_none_or(|s| s.same_here());
        if let Some(at) = stand_ins.iter().position(is_here) {
            let record = &mut stand_ins[at];
            if !found || record.missing.is_subset(missing) {
                record.missing.extend(missing.iter().cloned());
                return false;
            }
            // One of the files is back. All art is drawn again, from reads that miss these alone.
            record.missing.clone_from(missing);
            if missing.is_empty() {
                stand_ins.swap_remove(at);
            }
            return true;
        }
        if missing.is_empty() {
            return false;
        }
        let cleared = stand_ins.len() >= MAX_STAND_INS;
        // Its art is right as it is: without a record it stays until something else redraws it.
        if cleared && found {
            return false;
        }
        if cleared {
            stand_ins.clear();
        }
        stand_ins.push(StandIn { key: e.key.clone(), path: path.map(str::to_owned), scope: caller_scope(), missing: missing.clone() });
        cleared
    }

    /// The read of `key` (its preview's when `preview`) made from `bytes` that shows its inks in the
    /// active color settings and finds the linked files that the calling thread would for `p`
    /// ([`Entry::is_here`]), marked used.
    fn get(&mut self, key: &str, preview: bool, bytes: &Arc<Vec<u8>>, p: Option<&PlacedDocument>) -> Option<Arc<ReadDocument>> {
        self.clock += 1;
        let kept = self.entries.get_mut(&(key.to_string(), preview))?;
        let now: LazyCell<Arc<Cms>> = LazyCell::new(cms::active);
        let x = kept.iter_mut().find(|x| Arc::ptr_eq(&x.e.bytes, bytes) && x.shows(p, &now))?;
        x.mark_used(self.clock);
        Some(x.e.clone())
    }

    /// [`Self::get`] from any bytes, else the read used last, preferring reads for the calling thread,
    /// and of those the ones for the folder of `p`.
    fn last(&mut self, key: &str, preview: bool, p: Option<&PlacedDocument>) -> Option<KeptRead> {
        self.clock += 1;
        let kept = self.entries.get_mut(&(key.to_string(), preview))?;
        let now: LazyCell<Arc<Cms>> = LazyCell::new(cms::active);
        let x = kept.iter_mut().max_by_key(|x| {
            let same_caller = x.same_caller();
            (x.shows(p, &now), same_caller && x.same_links(p), same_caller, x.used)
        })?;
        x.mark_used(self.clock);
        Some(x.kept(p))
    }

    /// Keep `e`, made on this thread for `p` (`None`: a preview). A preview replaces a read of the
    /// same byte buffer. A full read replaces reads of its key that show the same colors and find
    /// the linked files that the calling thread would ([`Entry::is_here`]), and those of the same
    /// placed file in any colors that miss a linked file it found and found none that it misses.
    /// While a linked file is missing, use the art of the most recent read for this caller from the
    /// same bytes with fewer unread links.
    fn insert(&mut self, p: Option<&PlacedDocument>, e: Arc<ReadDocument>, art_bytes: usize) -> Arc<ReadDocument> {
        READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.clock += 1;
        let kept = self.entries.entry((e.key.clone(), e.preview)).or_default();
        let missing = missing_links(&e.doc);
        let unread = missing.len();
        let last = kept
            .iter()
            .filter(|x| unread > 0 && Arc::ptr_eq(&x.e.bytes, &e.bytes) && x.is_here(p) && unread_links(&x.e.doc) < unread)
            .max_by_key(|x| x.used);
        let earlier = last.map(|last| {
            let read = match &last.e.inks.through {
                Some(shown) => {
                    let through = Arc::new((shown.0.clone(), InkSource::through(cms::active())));
                    Arc::new(ReadDocument { inks: ReadInks { through: Some(through), stand_in: true }, ..(*last.e).clone() })
                }
                // It shows no inks of its own, so it is right for all settings.
                None => last.e.clone(),
            };
            (read, last.art_bytes)
        });
        let found = earlier.is_none();
        let (e, art_bytes) = earlier.unwrap_or((e, art_bytes));
        let redraw = Self::update_stand_ins(&mut self.stand_ins, p, &e, found, &missing);
        // Reads in other color settings go too when this one finds every linked file that they did,
        // and more. A relative link of an equal file in another folder is to another file.
        let finds_more = |x: &Entry| {
            unread_links(&x.e.doc) > unread && placed_path(x.placed.as_ref()) == placed_path(p) && missing.is_subset(&missing_links(&x.e.doc))
        };
        let outdated = |x: &Entry| found && (x.e.inks.stand_in || (!e.preview && finds_more(x)));
        if redraw || kept.iter().any(|x| x.is_here(p) && outdated(x)) {
            STAND_INS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let now = e.inks.through.is_some().then(cms::active);
        // Read again from the bytes that this caller has by the path, as for other color settings.
        let by_path = kept.iter().any(|x| x.by_path && x.same_caller() && Arc::ptr_eq(&x.e.bytes, &e.bytes));
        kept.retain(|x| {
            if e.preview {
                return !Arc::ptr_eq(&x.e.bytes, &e.bytes);
            }
            !x.is_here(p) || (!outdated(x) && now.as_ref().is_some_and(|now| x.e.inks.changed(now)))
        });
        drop_oldest(kept, COLOR_READS, |x| x.is_here(p));
        drop_oldest(kept, FILE_READS, |x| !x.is_kept());
        // Files that the placed file links to become images of it.
        let shared = e.preview || e.doc.images.is_empty();
        let mut entry = Entry { e: e.clone(), used: 0, kept_for: vec![], placed: p.cloned(), by_path, scope: caller_scope(), shared, art_bytes };
        entry.mark_used(self.clock);
        kept.push(entry);
        self.trim(CACHE_SIZE, CACHE_BYTES);
        e
    }

    /// How many reads are kept.
    fn count(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }

    /// Let go of the least recently used reads while the unkept reads exceed both limits.
    fn trim(&mut self, most: usize, most_bytes: usize) {
        if self.count() <= most {
            return;
        }
        // The pages of one file can share its buffer.
        let mut count = 0;
        let mut buffers = HashMap::<*const Vec<u8>, SharedBuffer>::new();
        for x in self.entries.values().flatten().filter(|x| !x.is_kept()) {
            count += 1;
            let buffer = buffers.entry(Arc::as_ptr(&x.e.bytes)).or_default();
            buffer.bytes = x.e.bytes.len();
            buffer.reads += 1;
            buffer.art_bytes = buffer.art_bytes.saturating_add(x.art_bytes);
        }
        let mut total: usize = buffers.values().map(SharedBuffer::counted).sum();
        while count > most && total > most_bytes {
            let all = self.entries.iter().flat_map(|(k, kept)| kept.iter().filter(|x| !x.is_kept()).map(move |x| (k, x.used)));
            let Some((k, used)) = all.min_by_key(|(_, used)| *used).map(|(k, used)| (k.clone(), used)) else { break };
            let Some(kept) = self.entries.get_mut(&k) else { break };
            kept.retain(|x| {
                let goes = x.used == used;
                if goes {
                    count -= 1;
                    let buffer = buffers.entry(Arc::as_ptr(&x.e.bytes)).or_default();
                    let before = buffer.counted();
                    buffer.reads = buffer.reads.saturating_sub(1);
                    buffer.art_bytes = buffer.art_bytes.saturating_sub(x.art_bytes);
                    total = total.saturating_sub(before - buffer.counted());
                }
                !goes
            });
            if kept.is_empty() {
                self.entries.remove(&k);
            }
        }
    }

    /// The previews of `key` that the calling thread's caller had read, the one used last first.
    fn previews(&self, key: &str) -> Vec<Arc<ReadDocument>> {
        let Some(kept) = self.entries.get(&(key.to_string(), true)) else { return vec![] };
        let mut own: Vec<&Entry> = kept.iter().filter(|x| x.same_caller()).collect();
        own.sort_by_key(|x| std::cmp::Reverse(x.used));
        own.into_iter().map(|x| x.e.clone()).collect()
    }

    /// The full reads of `p`'s file, from any bytes, that show what the calling thread's own read would
    /// ([`Entry::shows`]).
    fn files(&self, p: &PlacedDocument) -> Vec<Arc<ReadDocument>> {
        let Some(kept) = self.entries.get(&(p.key.clone(), false)) else { return vec![] };
        let now: LazyCell<Arc<Cms>> = LazyCell::new(cms::active);
        kept.iter().filter(|x| x.shows(Some(p), &now)).map(|x| x.e.clone()).collect()
    }

    /// Mark `read` used, so that it is the one [`Self::last`] gives.
    fn mark_used(&mut self, read: &Arc<ReadDocument>) {
        self.clock += 1;
        let kept = self.entries.get_mut(&(read.key.clone(), read.preview));
        if let Some(x) = kept.and_then(|kept| kept.iter_mut().find(|x| Arc::ptr_eq(&x.e, read))) {
            x.mark_used(self.clock);
        }
    }

    /// Note that the calling thread's caller has `read` by its right to read the path of its file
    /// ([`Entry::by_path`]).
    fn mark_by_path(&mut self, read: &Arc<ReadDocument>) {
        let kept = self.entries.get_mut(&(read.key.clone(), read.preview));
        if let Some(x) = kept.and_then(|kept| kept.iter_mut().find(|x| x.same_caller() && Arc::ptr_eq(&x.e, read))) {
            x.by_path = true;
        }
    }

    /// The full read to refresh for `p` if the calling thread has none in the color settings
    /// `now`, and the last read of each nested file, in each folder it was read from, whose reads for
    /// this thread all show outdated inks. Nested reads are ordered by nesting depth and then by key,
    /// with fewer than [`MAX_DEPTH`] levels and at most [`MAX_PLACED_READS`] files.
    fn outdated(&self, p: &PlacedDocument, now: &Cms) -> (Option<KeptRead>, Vec<(PlacedDocument, Arc<ReadDocument>)>) {
        let key = p.key.as_str();
        let kept = self.entries.get(&(key.to_string(), false));
        let file = kept.and_then(|kept| Entry::outdated(kept, Some(p), now, true)).map(|x| x.kept(Some(p)));
        let mut start = format!("{RESOURCE_PREFIX}{key}");
        // The names of the file's resources can have a number ([`unnumbered`]).
        let is_nested = |rest: &str| rest.strip_prefix('~').map_or(rest, |n| n.trim_start_matches(|c: char| c.is_ascii_digit())).starts_with('/');
        let mut children = Vec::new();
        for _ in nesting(key).saturating_add(1)..MAX_DEPTH {
            let nested =
                self.entries.range((start.clone(), false)..).map_while(|((k, preview), kept)| Some((k.strip_prefix(&start)?, preview, kept)));
            for (_, preview, kept) in nested.filter(|(rest, ..)| is_nested(rest)) {
                if *preview {
                    continue;
                }
                for x in kept {
                    let last = |p: &PlacedDocument| Entry::outdated(kept, Some(p), now, false).is_some_and(|last| std::ptr::eq(last, x));
                    if let Some(p) = x.placed.as_ref().filter(|p| last(p)) {
                        children.push((p.clone(), x.e.clone()));
                        if children.len() == MAX_PLACED_READS {
                            return (file, children);
                        }
                    }
                }
            }
            start.insert_str(0, RESOURCE_PREFIX);
        }
        (file, children)
    }

    /// Let go of the reads of `key` (its preview's when `preview`).
    fn remove(&mut self, key: &str, preview: bool) {
        if self.entries.remove(&(key.to_string(), preview)).is_some() {
            READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// `p`'s file (`bytes`) read, from the cache when it was read already: what the renderer draws a
/// placed document from. `None` when it can't be read, no loader is registered, or an open check
/// uses [`with_previews`].
///
/// Inks that can't be kept become RGB through the active color settings as the file is read. Such a
/// file is read again in settings that show those inks in other colors, and the reads for several
/// settings are kept. A watch on this thread ([`watch_inks`]) is told of them, for a kept read too.
///
/// A caller that may read other files gets a read of its own ([`set_read_scope`]).
pub fn read(p: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<Arc<ReadDocument>> {
    if PREVIEWS_ONLY.with(std::cell::Cell::get) {
        return None;
    }
    if let Some(e) = prepared_read(&p.key, Some(bytes)).or_else(|| cache().get(&p.key, false, bytes, Some(p))) {
        e.inks.note();
        return Some(e);
    }
    let loader = LOADER.get()?;
    let (loaded, inks) = watch_inks(|| loaded_art(*loader, p, bytes));
    let (doc, art, frame) = loaded?;
    let e = Arc::new(ReadDocument {
        key: p.key.clone(),
        preview: false,
        bytes: bytes.clone(),
        frame,
        art,
        doc,
        linked: None,
        mounted_under: None,
        replaced: None,
        caches: Default::default(),
        inks: ReadInks::new(p, inks),
    });
    let size = art_bytes(&e);
    let mut cache = cache();
    crate::cancel::check().ok()?;
    let e = cache.insert(Some(p), e, size);
    e.inks.note();
    Some(e)
}

/// Refreshes the kept read of `p` for live art when the active color settings change its inks or
/// only another caller's reads are kept. For another caller's read, use the full bytes in `blob`
/// or the kept bytes if the caller may read both paths ([`read_cached`]), else the preview in `blob`.
/// Refreshes this caller's outdated nested reads by depth and then by key, within [`MAX_DEPTH`]
/// and [`MAX_PLACED_READS`].
/// Nested reads for another caller are handled by [`Document::with_read_resources`] or [`read_cached`].
pub fn read_in_active_colors(p: &PlacedDocument, blob: Option<&ImageBlob>) {
    if crossed() {
        return;
    }
    let now = cms::active();
    let (file, nested) = cache().outdated(p, &now);
    if let Some(old) = file {
        if old.here {
            let _ = read(p, &old.read.bytes);
        } else {
            let _ = read_for_caller(old, blob, Some(p));
        }
    }
    for (p, old) in nested {
        let _ = read(&p, &old.bytes);
    }
}

/// Read the saved preview, whether its bytes are stored directly or beside the full file.
pub fn read_saved_preview(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<ReadDocument>> {
    read_preview(&p.key, p.natural(), saved_preview(blob)?)
}

/// Preview `bytes` as an image of its own.
fn preview_blob(bytes: &Arc<Vec<u8>>) -> ImageBlob {
    let mime = if bytes.starts_with(&[0xff, 0xd8]) { "image/jpeg" } else { "image/png" };
    ImageBlob { mime: mime.into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() }
}

/// The bytes of the preview saved in `blob`, stored directly or beside the full file.
pub fn saved_preview(blob: &ImageBlob) -> Option<&Arc<Vec<u8>>> {
    if blob.is_proxy() { Some(&blob.bytes) } else { blob.proxy.as_ref() }
}

/// The preview (`bytes`) of the placed file of `key` read as art: one image filling a box the size
/// of `frame`.
fn read_preview(key: &str, frame: Rect, bytes: &Arc<Vec<u8>>) -> Option<Arc<ReadDocument>> {
    if let Some(e) = cache().get(key, true, bytes, None) {
        return Some(e);
    }
    // Compared without the lock.
    let kept = cache().previews(key);
    if let Some(e) = kept.into_iter().find(|e| same_bytes(&e.bytes, bytes)) {
        cache().mark_used(&e);
        return Some(e);
    }
    let (w, h) = image_size(bytes).filter(|(w, h)| *w > 0 && *h > 0)?;
    let frame = Rect::new(0.0, 0.0, frame.width(), frame.height());
    let mut doc = Document::new(frame.width().max(1.0), frame.height().max(1.0));
    doc.layers.clear();
    doc.swatches.clear();
    doc.images.insert("preview".into(), preview_blob(bytes));
    doc.placed_preview_keys.insert("preview".into());
    let xf = Affine::scale_non_uniform(frame.width() / w as f64, frame.height() / h as f64);
    let im = ImageObject { key: "preview".into(), width: w, height: h, xf, link: None, placement: Default::default(), pixels: None };
    let art = Node::new(art_id(), NodeKind::Group { children: vec![Arc::new(Node::new(art_id(), NodeKind::Image(Box::new(im))))], clip: false });
    let e = Arc::new(ReadDocument {
        key: key.to_string(),
        preview: true,
        bytes: bytes.clone(),
        frame,
        art: Arc::new(art),
        doc: Arc::new(doc),
        linked: None,
        mounted_under: None,
        replaced: None,
        caches: Default::default(),
        inks: Default::default(),
    });
    let size = art_bytes(&e);
    let mut cache = cache();
    crate::cancel::check().ok()?;
    Some(cache.insert(None, e, size))
}

thread_local! {
    /// Whether [`PlacedDocument::art`] gives the crossed box on this thread ([`Crossed`]).
    static CROSSED: Cell<bool> = const { Cell::new(false) };
}

/// While alive, [`PlacedDocument::art`] on this thread gives each placed document's box crossed
/// from corner to corner ([`PlacedDocument::crossed_art`]) when it was made with `true`, and the
/// file's art when made with `false`; once dropped, the setting before it applies again. A
/// renderer holds one while it draws or measures Outline mode without Document Setup → Show Images
/// in Outline Mode, so that effects and live objects make their art from the crossed box.
#[must_use]
pub struct Crossed(bool);

impl Crossed {
    pub fn set(on: bool) -> Self {
        Self(CROSSED.with(|c| c.replace(on)))
    }
}

impl Drop for Crossed {
    fn drop(&mut self) {
        CROSSED.with(|c| c.set(self.0));
    }
}

/// Whether [`PlacedDocument::art`] gives the crossed box on this thread ([`Crossed`]).
pub fn crossed() -> bool {
    CROSSED.with(Cell::get)
}

thread_local! {
    /// Whether [`PlacedDocument::art`] names the file of each brushed stroke on this thread
    /// ([`BrushOwners`]).
    static BRUSH_OWNERS: Cell<bool> = const { Cell::new(false) };
}

/// Whether [`BrushOwners`] is alive on this thread.
pub(crate) fn names_brush_owners() -> bool {
    BRUSH_OWNERS.with(Cell::get)
}

/// While alive, the brushed strokes in the art that [`PlacedDocument::art`] gives on this thread,
/// and in the symbols and patterns added for it ([`FileArt::resources`]), name the placement whose
/// file holds their brush ([`crate::StrokeLayer::brush_placement`]), and
/// [`Document::placed_brush_owner`] gives that file; once dropped, the setting before it applies
/// again. A renderer holds one while it draws or measures, so that the art effects and live objects
/// make of a placed document is drawn with the brushes of its file.
/// A document that a renderer draws after [`Document::with_placed_art`] is prepared with a guard
/// alive as well, so that the strokes in its mounted symbols and patterns name their file.
#[must_use]
pub struct BrushOwners(bool);

impl BrushOwners {
    pub fn name() -> Self {
        Self(BRUSH_OWNERS.with(|b| b.replace(true)))
    }
}

impl Drop for BrushOwners {
    fn drop(&mut self) {
        BRUSH_OWNERS.with(|b| b.set(self.0));
    }
}

thread_local! {
    /// The largest baked count allowed on this thread, or `None` to hide all baked art.
    static MOST_BAKED: Cell<Option<usize>> = const { Cell::new(Some(usize::MAX)) };
    /// The largest count in the current scope. The outer option is absent outside a scope.
    static LARGEST_BAKED_USE: Cell<Option<Option<usize>>> = const { Cell::new(None) };
}

/// Limits baked art on the current thread and restores the previous limit on drop.
#[must_use]
pub struct SourceArt {
    previous: Option<usize>,
    _thread_bound: PhantomData<*const ()>,
}

impl SourceArt {
    /// Use source art for every file.
    pub fn show() -> Self {
        Self { previous: MOST_BAKED.replace(None), _thread_bound: PhantomData }
    }

    /// Also use source art for files with more than `most` baked objects ([`Node::count`]).
    pub fn past(most: usize) -> Self {
        Self { previous: MOST_BAKED.replace(MOST_BAKED.get().map(|limit| limit.min(most))), _thread_bound: PhantomData }
    }
}

impl Drop for SourceArt {
    fn drop(&mut self) {
        MOST_BAKED.set(self.previous);
    }
}

/// Run `run` and return its result and the largest baked count requested by a placed document on
/// this thread. Requests count even if the art does not fit, including requests in nested calls.
pub fn largest_baked_use<T>(run: impl FnOnce() -> T) -> (T, Option<usize>) {
    struct Scope(Option<Option<usize>>);

    impl Drop for Scope {
        fn drop(&mut self) {
            let largest = LARGEST_BAKED_USE.get().flatten();
            LARGEST_BAKED_USE.set(self.0.map(|prior| prior.max(largest)));
        }
    }

    let _scope = Scope(LARGEST_BAKED_USE.replace(Some(None)));
    (run(), LARGEST_BAKED_USE.get().flatten())
}

/// How many objects `n`, shown by `doc`, holds: itself, the art of opacity masks, and for each placed
/// document also what the art of its file holds, as the file has it. In a clipping path (`clipping`: `n`
/// is one, or in one) a placed document is its frame alone. `files` keeps the counts of the files by
/// their keys.
pub(crate) fn held_objects(n: &Node, doc: Option<&Document>, clipping: bool, files: &mut HashMap<String, u64>) -> u64 {
    /// `names`: what the keys of the placed documents in `n` start with in `doc`.
    fn held(n: &Node, doc: Option<&Document>, names: &str, clipping: bool, files: &mut HashMap<String, u64>) -> u64 {
        let mut count = 1u64;
        if let Some(m) = &n.extras().mask {
            count = count.saturating_add(held(&m.art, doc, names, false, files));
        }
        if let NodeKind::PlacedDocument(p) = &n.kind
            && !clipping
        {
            let key = format!("{names}{}", p.key);
            let in_file = files.get(&key).copied().unwrap_or_else(|| {
                let shown = PlacedDocument { key, ..(**p).clone() };
                let made = shown.art_read(doc).0.map_or(0, |read| held(&read.art, doc, &read_prefix(doc, &shown.key, &read), false, files));
                files.insert(shown.key, made);
                made
            });
            count = count.saturating_add(in_file);
        }
        let clip = n.clipping_path_index();
        for (index, c) in n.children().into_iter().flatten().enumerate() {
            count = count.saturating_add(held(c, doc, names, clipping || Some(index) == clip, files));
        }
        count
    }
    held(n, doc, "", clipping, files)
}

/// `p`'s file as read already for the calling thread (else its preview's). If only reads for other
/// callers are kept, read it again from the kept bytes if this caller may read both the path those
/// bytes came from and `p`'s own path. Find linked files relative to `p`.
/// When the inks of every read kept for this caller show other colors in the active color settings,
/// use this caller's last read ([`read_in_active_colors`]). A read of an equal file in another folder is
/// used only when it holds no images, which could be linked ones; else the file is read again as above.
/// The cache is shared by every document, and the read is not checked against any: what a document
/// shows is [`PlacedDocument::art_read`] with that document.
pub fn read_cached(p: &PlacedDocument) -> Option<Arc<ReadDocument>> {
    read_for_caller(kept_read_for(&p.key, Some(p))?, None, Some(p))
}

/// The file of `key` as read already for the calling thread (else its preview's). A read kept only for
/// callers that may read other files is not given.
pub fn read_cached_key(key: &str) -> Option<Arc<ReadDocument>> {
    read_for_caller(kept_read(key)?, None, None)
}

/// The image files in the reads kept of placed files, whichever caller they are for ([`images_of_reads`]).
#[derive(Default)]
pub struct ReadImages {
    /// Those of the files that are shown.
    pub shown: Vec<Arc<Vec<u8>>>,
    /// Those of the other files.
    pub unshown: Vec<Arc<Vec<u8>>>,
}

/// The image files in the reads kept of placed files. `shown` are the keys of the images
/// ([`Document::images`]) of the documents that show placed files. A file placed in a shown file is shown too, and so is
/// each of the previews kept of a shown file, which are small ([`crate::links::PROXY_SIZE`]).
pub fn images_of_reads(shown: &HashSet<&str>) -> ReadImages {
    let mut left: Vec<Arc<ReadDocument>> = cache().entries.values().flatten().map(|x| x.e.clone()).collect();
    let mut out = ReadImages::default();
    let mut keys: HashSet<String> = HashSet::new();
    loop {
        let (now, others): (Vec<_>, Vec<_>) = left.into_iter().partition(|e| {
            let outer = outermost_key(&e.key);
            shown.contains(outer)
                || (e.key.starts_with(RESOURCE_PREFIX) && unnumbered(outer).is_some_and(|key| shown.contains(key)))
                || keys.contains(&e.key)
        });
        left = others;
        if now.is_empty() {
            break;
        }
        for e in &now {
            keys.extend(e.documents().flat_map(|d| d.images.keys().cloned()));
            out.shown.extend(e.image_files());
        }
    }
    out.unshown.extend(left.iter().flat_map(|e| e.image_files()));
    out
}

/// Whether `check` holds for the art that [`read_cached`] gives for `p` without reading a file: never
/// when only reads for callers that may read other files, or for a file in another folder whose links
/// can differ, are kept. For estimates such as how long the art takes to draw.
pub fn check_kept(p: &PlacedDocument, check: impl FnOnce(&Node, &Document) -> bool) -> bool {
    kept_read_for(&p.key, Some(p)).is_some_and(|kept| kept.here && check(&kept.read.art, &kept.read.doc))
}

/// [`kept_read_for`] a file in any folder.
fn kept_read(key: &str) -> Option<KeptRead> {
    kept_read_for(key, None)
}

/// Find a kept read without reading any files, using the prepared selection when present. Of the
/// reads of equal files, prefer the one whose links start in the folder of `p`'s file.
fn kept_read_for(key: &str, p: Option<&PlacedDocument>) -> Option<KeptRead> {
    let prepared = |read| KeptRead { read, placed: None, here: true, by_path: false, links: false, cached: false };
    // Vector output can only expand art whose resources its collection pass mounted.
    if let Some(read) = PREPARED.with_borrow(|reads| {
        let collected = reads.as_ref()?.collected.as_ref()?;
        Some(collected.get(key).cloned().flatten())
    }) {
        return read.map(prepared);
    }
    prepared_read(key, None).map(prepared).or_else(|| {
        let plain = unnumbered_nested(key);
        let mut cache = cache();
        // A read of the file under either name comes before a preview.
        let mut last = |preview: bool| [Some(key), plain.as_deref()].into_iter().flatten().find_map(|key| cache.last(key, preview, p));
        last(false).or_else(|| last(true))
    })
}

impl Document {
    /// The read whose art the placed document of `key` shows in this document, and whether that art
    /// uses the scoped brushes: the one mounted for output, the one whose resources
    /// [`Self::with_read_resources`] added, else the kept one ([`Self::kept_placed_read`]). The
    /// art and its resources both come from it.
    fn shown_read(&self, key: &str, placement: Option<&PlacedDocument>) -> (Option<Arc<ReadDocument>>, bool) {
        if let Some((read, scoped_brushes)) = self.placed_reads.get(key) {
            return (read.clone(), scoped_brushes);
        }
        let named = self.placed_reads.named.get(key).cloned();
        let kept = || {
            if placement.is_some() {
                return self.kept_placed_read(key, kept_read_for(key, placement)?, placement);
            }
            let (kept, own) = self.kept_read_here(key)?;
            self.kept_placed_read(key, kept, own.as_ref())
        };
        (named.or_else(kept), false)
    }

    /// What [`kept_read`] gives for `key`. When that read is of an equal file in a folder that this
    /// document does not place the file from, and its links can differ there, what is kept for a
    /// placement of this document instead, with that placement.
    fn kept_read_here(&self, key: &str) -> Option<(KeptRead, Option<PlacedDocument>)> {
        let kept = kept_read(key)?;
        if !(kept.here && kept.links) {
            return Some((kept, None));
        }
        let placements = self.read_placements();
        let own = placements.get(key, kept.placed.as_ref()).filter(|own| kept.placed.as_ref().is_some_and(|p| !in_one_folder(p, own)));
        match own {
            Some(own) => Some((kept_read_for(key, Some(own))?, Some(own.clone()))),
            None => Some((kept, None)),
        }
    }

    /// `kept`, what [`kept_read_for`] gives for `key`, for this document: as it is in the output being
    /// made on this thread, else as [`read_for_caller`] gives it for the bytes this document has for the
    /// file ([`Self::placed_blob`]), in the active color settings ([`in_active_colors`]). `None` when it
    /// has none.
    fn kept_placed_read(&self, key: &str, kept: KeptRead, placement: Option<&PlacedDocument>) -> Option<Arc<ReadDocument>> {
        if !kept.cached {
            return Some(kept.read);
        }
        let blob = self.placed_blob(key)?;
        read_for_caller(kept, Some(&blob), placement).map(in_active_colors)
    }

    /// The bytes stored for the image or placed document of `key`: this document's own, or for one in
    /// the art of a placed file whose resources are not in this document, those of the read whose art
    /// that file shows here ([`PlacedDocument::art_read`]).
    pub fn placed_blob(&self, key: &str) -> Option<ImageBlob> {
        if let Some(blob) = self.images.get(key) {
            return Some(blob.clone());
        }
        if nesting(key) > MAX_DEPTH {
            return None;
        }
        let (outer, local) = key.rsplit_once('/')?;
        let outer = outer.strip_prefix(RESOURCE_PREFIX)?;
        let read = self.shown_read(outer, None).0.or_else(|| self.shown_read(unnumbered(outer)?, None).0)?;
        read.doc.images.get(local).cloned()
    }
}

/// `kept`, a read this caller may show, or its file read again from the same bytes when the inks that
/// became RGB in it show other colors in the active color settings. `kept` when it can't be read.
fn in_active_colors(kept: Arc<ReadDocument>) -> Arc<ReadDocument> {
    let again = match &kept.inks.through {
        Some(through) if !crossed() && through.1.changed(&cms::active()) => read(&through.0, &kept.bytes),
        _ => None,
    };
    again.unwrap_or(kept)
}

/// Use a kept read for this caller, or read again using `blob` and the bytes allowed for this caller.
/// `placement` gives the new read's link base. Bytes read by another caller, or from another folder,
/// are used only when a placement is supplied and both paths are readable. Without a placement, only
/// this caller's read, a full blob held by the document, or the preview saved in `blob` is given.
/// With a `blob`, this caller's read is given only when it was made from the bytes `blob` stands for
/// ([`is_read_of`]).
/// A preview kept for another caller is never given: only the one saved in `blob`.
fn read_for_caller(
    KeptRead { read: kept, placed, here, by_path, cached, .. }: KeptRead,
    blob: Option<&ImageBlob>,
    placement: Option<&PlacedDocument>,
) -> Option<Arc<ReadDocument>> {
    if cached
        && kept.preview
        && let Some(bytes) = blob.and_then(saved_preview)
    {
        let frame = placement.map_or(kept.frame, PlacedDocument::natural);
        return read_preview(&kept.key, frame, bytes);
    }
    if here {
        let Some(blob) = blob.filter(|_| cached) else { return Some(kept) };
        if is_read_of(&kept, placed.as_ref().filter(|_| by_path), blob) {
            return Some(kept);
        }
        return read_preview(&kept.key, kept.frame, saved_preview(blob)?);
    }
    let p = placed?;
    let shown = placement.unwrap_or(&p);
    let file = if let Some(blob) = blob.filter(|blob| !blob.is_proxy()) {
        read(shown, &blob.bytes)
    } else if placement.is_some() && may_read(&p.link.path) && (shown.link.path == p.link.path || may_read(&shown.link.path)) {
        let own = read(shown, &kept.bytes);
        own.iter().for_each(|own| cache().mark_by_path(own));
        own
    } else {
        None
    };
    file.or_else(|| read_preview(&kept.key, kept.frame, saved_preview(blob?)?))
}

/// Whether `kept`, a read of the caller's own, is the read of the file that `blob` stands for: it was
/// made from the bytes `blob` stores, or, when `blob` is only the preview, from the bytes read again
/// from a path the caller may read ([`full_bytes_cached`]), or for `by_path`, the placement by whose
/// path the caller was given its bytes, while it may read that path.
fn is_read_of(kept: &ReadDocument, by_path: Option<&PlacedDocument>, blob: &ImageBlob) -> bool {
    let by_path = || blob.is_proxy() && by_path.is_some_and(|p| may_read(&p.link.path));
    !kept.preview && (full_bytes_cached_key(&kept.key, blob).is_some_and(|bytes| same_bytes(&bytes, &kept.bytes)) || by_path())
}

/// `p`'s full file as read already from these exact `bytes`, without reading or parsing it. A read
/// whose inks show other colors in the active color settings does not count.
/// A preview has different bytes and is deliberately excluded. Callers must sample the preview
/// stored in their own document when this lookup misses, rather than reuse an unchecked preview.
pub fn read_cached_file(p: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<Arc<ReadDocument>> {
    prepared_read(&p.key, Some(bytes)).or_else(|| cache().get(&p.key, false, bytes, Some(p)))
}

/// [`read_cached_file`], else a read made from another buffer that holds the same bytes, for the canvas
/// and what samples it: a file placed in a document and also in another file placed there has a buffer
/// in each, and only one read of the two is kept.
pub fn read_cached_same_file(p: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<Arc<ReadDocument>> {
    if let Some(read) = read_cached_file(p, bytes) {
        return Some(read);
    }
    // Compared without the lock.
    let kept = cache().files(p);
    let read = kept.into_iter().find(|read| same_bytes(&read.bytes, bytes))?;
    cache().mark_used(&read);
    Some(read)
}

/// Keep `read` (what [`Loader`] gives), just read from `bytes` for `p` (when it was placed), so
/// drawing it doesn't read it again. None of its inks became RGB as it was read.
pub fn prime(p: &PlacedDocument, bytes: Arc<Vec<u8>>, read: (Document, Node, Rect)) {
    prime_with_inks(p, bytes, None, read);
}

/// [`prime`] a read whose inks became RGB through the color settings `inks` ([`watch_inks`]): it is
/// read again in settings that show them in other colors. A watch on this thread is told of them, as
/// by [`read`]. → The read kept, which is an earlier one when a file that this one links to is gone.
pub fn prime_with_inks(
    p: &PlacedDocument,
    bytes: Arc<Vec<u8>>,
    inks: Option<InkSource>,
    (doc, art, frame): (Document, Node, Rect),
) -> Arc<ReadDocument> {
    let read = Arc::new(ReadDocument {
        key: p.key.clone(),
        preview: false,
        bytes,
        frame,
        art: Arc::new(art),
        doc: Arc::new(doc),
        linked: None,
        mounted_under: None,
        replaced: None,
        caches: Default::default(),
        inks: ReadInks::new(p, inks),
    });
    let size = art_bytes(&read);
    let kept = cache().insert(Some(p), read, size);
    kept.inks.note();
    kept
}

/// The id the read art's own nodes take (their object's, once expanded).
fn art_id() -> crate::NodeId {
    crate::NodeId(0)
}

/// Visit `n` and every descendant (opacity-mask art included) mutably.
pub(crate) fn each_mut(n: &mut Node, f: &mut impl FnMut(&mut Node)) {
    f(n);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        each_mut(Arc::make_mut(&mut m.art), f);
    }
    for c in n.children_mut().into_iter().flatten() {
        each_mut(Arc::make_mut(c), f);
    }
}

thread_local! {
    static PLACED_COMPOSITE_FONTS: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Keep each file's composite fonts in temporary placed art, including after an effect replaces the
/// placement. `host_has_fonts` also preserves the font lookup of files without composite fonts.
#[must_use]
pub struct PlacedCompositeFonts(Option<bool>, PhantomData<std::rc::Rc<()>>);

impl PlacedCompositeFonts {
    pub fn enter(host_has_fonts: bool) -> Self {
        let previous = PLACED_COMPOSITE_FONTS.replace(Some(host_has_fonts));
        Self(previous, PhantomData)
    }
}

impl Drop for PlacedCompositeFonts {
    fn drop(&mut self) {
        PLACED_COMPOSITE_FONTS.set(self.0);
    }
}

fn keeps_placed_composite_fonts(source: &Document) -> bool {
    PLACED_COMPOSITE_FONTS.get().is_some_and(|host_has_fonts| host_has_fonts || !source.composite_fonts.is_empty())
}

fn keep_placed_composite_fonts(n: &mut Node, source: &Document) {
    if keeps_placed_composite_fonts(source) {
        each_mut(n, &mut |n| {
            if let NodeKind::Text(text) = &mut n.kind {
                text.placed_composite_fonts.get_or_insert_with(|| source.composite_fonts.clone());
            }
        });
    }
}

/// `n`'s references to images, symbols, patterns and placed files prefixed with `prefix`. Colours
/// keep their swatch links (a spot colour stays a plate, one with the parent's spot of that name).
pub fn rename(n: &mut Node, prefix: &str) {
    rename_resources(n, prefix, BrushNames::File);
}

/// Name a mounted brush's resources as `doc` has those of its file, the one placed under `key`, and
/// assign that file as their brush owner.
pub fn rename_with_brushes(n: &mut Node, doc: &Document, key: &str) {
    rename_resources(n, &doc.shown_prefix(key, None), BrushNames::Placement(key));
}

/// Name the resources of a placed file's brush under `prefix`, what the document has before the names
/// of that file's ([`Document::shown_prefix`]), and name the brushes of its own strokes by `names`, as
/// [`Document::set_carried_brushes`] takes them.
pub fn rename_with_carried_brushes(n: &mut Node, prefix: &str, names: &BTreeMap<String, String>) {
    rename_resources(n, prefix, BrushNames::Carried(names));
}

/// Give the strokes in `n` that name the placement their brush is from
/// ([`crate::StrokeLayer::brush_placement`]) the name `names` has for it, and let go of the
/// placement. A brush without a name there keeps the one it has. Art without such strokes is left
/// shared.
pub fn name_joined_brushes(n: &mut Arc<Node>, names: &CarriedBrushes) {
    let mut any = false;
    walk_all(n, &mut |c| any |= brushed_strokes(c).any(|s| s.brush_placement.is_some()));
    if !any {
        return;
    }
    each_mut(Arc::make_mut(n), &mut |c| {
        if c.extras().laid_out_in.is_some() {
            c.extras_mut().laid_out_in = None;
        }
        if !brushed_strokes(c).any(|s| s.brush_placement.is_some()) {
            return;
        }
        for stroke in strokes_mut(c) {
            stroke.brush_space = None;
            let (Some(key), Some(name)) = (stroke.brush_placement.take(), &mut stroke.brush) else { continue };
            if let Some(joined) = names.get(&*key).and_then(|names| names.get(name.as_str())) {
                name.clone_from(joined);
            }
        }
    });
}

/// The names of brushes of placed files in the library of the document that shows them, by placement
/// key and then by the name in the file ([`Document::set_carried_brushes`]).
pub type CarriedBrushes = BTreeMap<String, BTreeMap<String, String>>;

/// How the brushed strokes of a file's art name their brushes once a document shows that art.
#[derive(Clone, Copy)]
enum BrushNames<'a> {
    /// As the file names them.
    File,
    /// As the file names them, with the placement key of the file
    /// ([`crate::StrokeLayer::brush_placement`]).
    Placement(&'a str),
    /// By these names of brushes in the document's own library. A brush without one here keeps the
    /// name it has in the file.
    Carried(&'a BTreeMap<String, String>),
}

/// The names that the art of the file placed in `doc` under `key` has for its brushes; `scoped` tells
/// that its strokes name the placement ([`PlacedDocument::art_read`]).
fn brush_names<'a>(doc: Option<&'a Document>, key: &'a str, scoped: bool) -> BrushNames<'a> {
    if scoped {
        return BrushNames::Placement(key);
    }
    doc.and_then(|d| d.placed_reads.carried.as_ref()?.names.get(key)).map_or(BrushNames::File, BrushNames::Carried)
}

/// The brushed strokes in `n`'s own appearance, type path paint, and stored Shaper edits.
pub fn brushed_strokes(n: &Node) -> impl Iterator<Item = &crate::StrokeLayer> {
    let type_path = match &n.kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref(),
        _ => None,
    };
    let shaper = n.extras().shaper.iter().flat_map(|spec| spec.looks());
    std::iter::once(&*n.appearance).chain(type_path).chain(shaper).flat_map(|a| &a.items).filter_map(|item| match item {
        AppearanceItem::Stroke(stroke) if stroke.brush.is_some() => Some(stroke),
        _ => None,
    })
}

/// Place `g`, art in the coordinates of a placed file, by `xf`. Its unlinked opacity masks and its
/// pattern paints move with it, and its strokes, also those in the art of its symbols, scale with it. The
/// cut corners of its live shapes stretch with their outlines ([`crate::Scaling::stretch_corners`]).
pub fn place_file_art(g: &mut Node, xf: Affine) {
    let scaling = crate::Scaling { strokes: true, symbol_art_strokes: true, stretch_corners: true, ..Default::default() };
    crate::pattern::place_art(g, xf, scaling);
    each_mut(g, &mut |c| crate::pattern::transform_pattern_paints(c, xf));
}

/// Mark that `art` lies in the coordinates of its file, before it is placed: the brushed strokes in it
/// that name a placement and have no [`crate::StrokeLayer::brush_space`] yet get one, which later
/// transforms of the art add to. The objects that a Repeat or a blend of the file copies keep that
/// file in [`crate::NodeExtras::laid_out_in`].
pub fn start_brush_spaces(art: &mut Node) {
    let starts = |s: &crate::StrokeLayer| s.brush.is_some() && s.brush_placement.is_some() && s.brush_space.is_none();
    let mut file: Option<Arc<str>> = None;
    each_mut(art, &mut |n| {
        if brushed_strokes(n).any(starts) {
            for s in strokes_mut(n).filter(|s| starts(s)) {
                s.brush_space = Some(Box::new(Affine::IDENTITY));
                if file.is_none() {
                    file.clone_from(&s.brush_placement);
                }
            }
        }
    });
    let Some(file) = file else { return };
    each_mut(art, &mut |n| {
        if !matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. }) {
            return;
        }
        for c in n.children_mut().into_iter().flatten() {
            if c.extras().laid_out_in.is_none() && brush_space_of(c, &file).is_some() {
                Arc::make_mut(c).extras_mut().laid_out_in = Some(file.clone());
            }
        }
    });
}

/// The [`crate::StrokeLayer::brush_space`] of the first brushed stroke in `n` that has one and is of
/// the file placed under `file`. All strokes that a placement of the file shows have the same.
fn brush_space_of(n: &Node, file: &Arc<str>) -> Option<Box<Affine>> {
    let mut space = None;
    walk_all(n, &mut |c| {
        if space.is_none() {
            space = brushed_strokes(c).filter(|s| s.brush_placement.as_ref() == Some(file)).find_map(|s| s.brush_space.as_ref());
        }
    });
    space.cloned()
}

/// The placed file whose Repeat or blend copies `n` ([`crate::NodeExtras::laid_out_in`]) and the
/// [`crate::StrokeLayer::brush_space`] of its strokes in `n`.
pub(crate) fn laid_out_space(n: &Node) -> Option<(Arc<str>, Box<Affine>)> {
    let file = n.extras().laid_out_in.clone()?;
    let space = brush_space_of(n, &file)?;
    Some((file, space))
}

/// Give the strokes of placed file `file` in `n`, a copy that the file's own Repeat or blend made,
/// the `space` they had before it: the file makes the brush art along the copied path, so the copy
/// does not turn or move it. Strokes of files placed in that file keep the transform of the copy. Art
/// without such strokes is left shared.
pub(crate) fn keep_laid_out_space(n: &mut Node, own: &(Arc<str>, Box<Affine>)) {
    let (file, space) = own;
    let moved = |s: &crate::StrokeLayer| s.brush_placement.as_ref() == Some(file) && s.brush_space.as_ref().is_some_and(|at| at != space);
    let holds = |n: &Node| {
        let mut found = false;
        walk_all(n, &mut |c| found = found || brushed_strokes(c).any(moved));
        found
    };
    if brushed_strokes(n).any(moved) {
        strokes_mut(n).filter(|s| moved(s)).for_each(|s| s.brush_space = Some(space.clone()));
    }
    if n.extras().mask.as_ref().is_some_and(|m| holds(&m.art))
        && let Some(m) = n.extras_mut().mask.as_mut()
    {
        keep_laid_out_space(Arc::make_mut(&mut m.art), own);
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| holds(c)) {
        keep_laid_out_space(Arc::make_mut(c), own);
    }
}

/// Add transform `a` of `n` to the [`crate::StrokeLayer::brush_space`] of its brushed strokes, unless
/// `sc` keeps those as they are ([`crate::Scaling::keep_brush_spaces`]).
pub(crate) fn move_brush_spaces(n: &mut Node, a: Affine, sc: &crate::Scaling) {
    if !sc.keep_brush_spaces && brushed_strokes(n).any(|s| s.brush_space.is_some()) {
        strokes_mut(n).filter_map(|s| s.brush_space.as_deref_mut()).for_each(|space| *space = a * *space);
    }
}

/// Mutable access to the same strokes as [`brushed_strokes`], including strokes without brushes.
pub fn strokes_mut(n: &mut Node) -> impl Iterator<Item = &mut crate::StrokeLayer> {
    let type_path = match &mut n.kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref_mut(),
        _ => None,
    };
    let shaper = n.extras.0.as_deref_mut().and_then(|e| e.shaper.as_deref_mut()).into_iter().flat_map(|spec| spec.looks_mut());
    std::iter::once(&mut *n.appearance).chain(type_path).chain(shaper).flat_map(|a| &mut a.items).filter_map(|item| match item {
        AppearanceItem::Stroke(stroke) => Some(stroke),
        AppearanceItem::Fill(_) => None,
    })
}

/// Whether `n` refers to an image, a symbol, a pattern, a placed file or another resource that
/// [`rename`] names.
pub fn uses_resources(n: &Node) -> bool {
    let mut renamed = n.clone();
    rename(&mut renamed, RESOURCE_PREFIX);
    renamed != *n
}

/// Does art `n` name an image, a symbol, a pattern, a font or a placed file of a file that is placed in
/// its document, as the art made of a placed document does ([`RESOURCE_PREFIX`])? Opacity masks are not
/// looked into. [`crate::SymbolBoxes::placed_resources`] then holds what is named.
pub fn names_file_resources(n: &Node) -> bool {
    use std::ops::ControlFlow;

    let of_file = |name: &str| name.starts_with(RESOURCE_PREFIX);
    n.try_walk(&mut |c| {
        let named = match &c.kind {
            NodeKind::Image(im) => of_file(&im.key),
            NodeKind::PlacedDocument(p) => of_file(&p.key),
            NodeKind::SymbolInstance { symbol, .. } => of_file(symbol),
            NodeKind::Text(t) => {
                t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|i| of_file(&i.symbol)) || t.file_fonts_in_use().iter().any(|f| of_file(&f.key))
            }
            _ => false,
        };
        let mut paints = crate::swatches::node_paints(c).chain(crate::swatches::override_paints(c));
        if named || paints.any(|p| matches!(p, Paint::Pattern { pattern, .. } if of_file(pattern))) {
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    })
    .is_break()
}

fn rename_resources(n: &mut Node, prefix: &str, brushes: BrushNames<'_>) {
    map_resources(n, &mut |name, resource| match resource {
        Resource::BrushOwner => {}
        Resource::Named | Resource::Image => name.insert_str(0, prefix),
    });
    if matches!(brushes, BrushNames::File) {
        return;
    }
    let placement = match brushes {
        BrushNames::Placement(key) => Some(Arc::<str>::from(key)),
        _ => None,
    };
    let name_brush = |stroke: &mut crate::StrokeLayer| {
        let Some(name) = &mut stroke.brush else { return };
        if let Some(key) = &placement {
            stroke.brush_placement = Some(key.clone());
        } else if let BrushNames::Carried(names) = brushes
            && let Some(carried) = names.get(name.as_str())
        {
            name.clone_from(carried);
            stroke.brush_placement = None;
        }
    };
    each_mut(n, &mut |n| strokes_mut(n).for_each(name_brush));
}

/// What a name in art that [`map_resources`] visits is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Resource {
    /// A symbol, a pattern or a placed file.
    Named,
    /// An image, a texture or an embedded font: a key in [`Document::images`].
    Image,
    /// The key of the placed file that a brushed stroke takes its brush from.
    BrushOwner,
}

/// Calls `f` with each name by which `n`, its members and their opacity masks refer to a resource of
/// the document, to change it. The paints that a graph keeps for its marks and labels and the
/// appearances that a Shaper group keeps for its faces and edges count too.
fn map_resources(n: &mut Node, f: &mut dyn FnMut(&mut String, Resource)) {
    each_mut(n, &mut |n| {
        let mut paint = |p: &mut Paint| {
            if let Paint::Pattern { pattern, .. } = p {
                f(pattern, Resource::Named);
            }
        };
        crate::swatches::node_paints_mut(n).for_each(&mut paint);
        if let Some(extras) = n.extras_if_any() {
            extras.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten().for_each(&mut paint);
            if let Some(graph) = extras.graph.as_deref_mut() {
                crate::swatches::graph_paints_mut(graph).for_each(&mut paint);
            }
            for look in extras.shaper.iter_mut().flat_map(|spec| spec.looks_mut()) {
                look.items.iter_mut().map(AppearanceItem::paint_mut).for_each(&mut paint);
            }
            for look in extras.shaper.iter_mut().flat_map(|spec| spec.looks_mut()) {
                look.map_material_texture_keys(|key| f(key, Resource::Image));
            }
        }
        for key in strokes_mut(n).filter(|stroke| stroke.brush.is_some()).filter_map(|stroke| stroke.brush_placement.as_mut()) {
            let mut name = key.to_string();
            f(&mut name, Resource::BrushOwner);
            if name != **key {
                *key = name.into();
            }
        }
        n.appearance.map_material_texture_keys(|key| f(key, Resource::Image));
        match &mut n.kind {
            NodeKind::Text(t) => {
                if let Some(paint) = t.type_path_paint.as_deref_mut() {
                    paint.map_material_texture_keys(|key| f(key, Resource::Image));
                }
                for inline in t.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
                    f(&mut inline.symbol, Resource::Named);
                }
                if let Some(fonts) = &mut t.file_fonts {
                    fonts.map_keys(|key| f(key, Resource::Image));
                }
            }
            NodeKind::Image(im) => {
                f(&mut im.key, Resource::Image);
                if let Some(m) = n.extras.0.as_deref_mut().and_then(|e| e.color_mask.as_deref_mut()) {
                    f(&mut m.key, Resource::Image);
                    f(&mut m.from, Resource::Image);
                }
            }
            NodeKind::PlacedDocument(p) => f(&mut p.key, Resource::Named),
            NodeKind::SymbolInstance { symbol, .. } => f(symbol, Resource::Named),
            _ => {}
        }
    });
}

/// Adds the file mounted under the private key `key`, `original` in the source document, to those of
/// its placement: the last one of `aliases`, or a new one for a file at `depth` 0. Nothing without
/// `original`.
fn note_alias(aliases: &mut Vec<Vec<(String, String)>>, depth: usize, original: Option<String>, key: &str) {
    let Some(original) = original else { return };
    let alias = (original, key.to_owned());
    match aliases.last_mut() {
        Some(files) if depth > 0 => files.push(alias),
        _ => aliases.push(vec![alias]),
    }
}

/// The name of the copy without 9-slice guides ([`show_unsliced`]) of a file's symbol `name`, whose
/// resources are under `prefix`.
fn unsliced_name(prefix: &str, name: &str) -> String {
    format!("{}.unsliced/{name}", prefix.strip_suffix('/').unwrap_or(prefix))
}

/// Points the instances of the symbols `sliced` of a file, inline ones included, at the copies
/// without 9-slice guides. The names in `n` are under `prefix`, or have their copy in `copies`.
fn point_at_unsliced(n: &mut Node, sliced: &HashSet<&str>, prefix: &str, copies: Option<&UnslicedCopies>) {
    let rename = |symbol: &mut String| {
        if let Some(copy) = copies.and_then(|copies| copies.get(symbol.as_str())) {
            symbol.clone_from(copy);
        } else if let Some(name) = symbol.strip_prefix(prefix).filter(|name| sliced.contains(name)) {
            *symbol = unsliced_name(prefix, name);
        }
    };
    each_mut(n, &mut |n| match &mut n.kind {
        NodeKind::SymbolInstance { symbol, .. } => rename(symbol),
        NodeKind::Text(t) => t.runs.iter_mut().filter_map(|r| r.inline.as_mut()).for_each(|i| rename(&mut i.symbol)),
        _ => {}
    });
}

/// Makes the instances in `art` of a file `doc`, its names under `prefix`, show their symbols
/// without 9-slice guides when placing it by `xf` scales it. `copies` are those of the document
/// showing the file ([`Document::unsliced_copy`]).
fn show_unsliced(art: &mut Node, doc: &Document, xf: Affine, prefix: &str, copies: Option<&UnslicedCopies>) {
    if keeps_slices(xf) {
        return;
    }
    let sliced = doc.symbols_with_slices();
    if !sliced.is_empty() || copies.is_some_and(|copies| !copies.is_empty()) {
        point_at_unsliced(art, &sliced, prefix, copies);
    }
}

/// Most placed documents [`Document::with_placed_art`] reads for one export, nested ones included.
pub const MAX_PLACED_READS: usize = 256;

/// Most paths [`Document::placed_swatches`] tries for one file that several placements link.
const MAX_LINK_PATHS: usize = 16;

/// Which placed files [`Document::placed_swatches`] looks in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacedFiles {
    /// Those read already. While none of the document's images is a file read already, the art is not
    /// looked through and the scan is not complete.
    Read,
    /// Those read already, with the art always looked through, so that the scan is complete when
    /// every placed file is one of them. No file is read or parsed: a file whose art the cache let go
    /// of uses the results of an earlier complete scan of [`Self::Held`] or [`Self::Every`].
    /// A partial scan of [`Self::Every`] can also supply the inks it found.
    Held,
    /// Those an exact drawing shows: the files whose bytes are at hand and the files placed in them,
    /// which are read from disk when only their preview is stored.
    Drawn,
    /// Every file, read again from disk when only its preview is stored, as an export reads them.
    Every,
}

/// What [`Document::placed_swatches`] finds.
#[derive(Clone, Debug, Default)]
pub struct PlacedSwatches {
    pub swatches: Vec<Swatch>,
    /// False if a placed file could not be read or was past the limits on nested files, or the scan
    /// was canceled.
    pub complete: bool,
    /// A number for each file placed in the document itself that was not read in full, with the files
    /// placed in it. Another file, or one linked by other paths, has another number. Empty when the art
    /// was not looked through.
    pub unread: Vec<u64>,
    /// How the scan of each file of [`Self::unread`] ended, in the same order.
    pub unread_scans: Vec<PlacedScan>,
    /// A number for each file whose swatches count here, those placed in other files included. It stays
    /// the same from scan to scan.
    pub read: Vec<u64>,
    pub sources: PlacedSources,
}

/// How the scan of a file that a document places ended, with the files placed in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlacedScan {
    /// Whether all of them were read.
    pub complete: bool,
    /// How many of them were read.
    pub found: usize,
    /// How many files placed in others the scan of the document had looked in before. The more there
    /// are, the fewer of [`MAX_PLACED_READS`] are left for this file.
    pub after: usize,
    /// Whether a scan of [`PlacedFiles::Every`] left files out because of that limit.
    pub limited: bool,
}

/// The preview-only files placed in the scanned document itself, which the canvas draws in full only
/// while their full bytes are cached.
#[derive(Clone, Debug, Default)]
pub struct PlacedSources {
    files: Vec<PlacedSource>,
    /// [`unreadable_revision`] before the scan, when it looked in files placed in others that are read
    /// again from their paths.
    nested: Option<u64>,
}

impl PlacedSources {
    /// Whether every tracked source had its full bytes cached at the end of the scan.
    pub fn has_full_bytes(&self) -> bool {
        self.files.iter().all(|source| source.cached)
    }

    /// Whether each tracked source had its full bytes cached at the end of the scan.
    pub fn cached(&self) -> Vec<bool> {
        self.files.iter().map(|source| source.cached).collect()
    }

    /// Whether every tracked source has the same cached full-byte availability as at the end of the scan.
    pub fn unchanged(&self) -> bool {
        self.files.iter().all(|source| source.cached == source.full_bytes_available())
    }

    /// Whether no file was found unreadable since the scan began, when it looked in files placed in
    /// others that are read again from their paths.
    pub fn nested_unchanged(&self) -> bool {
        self.nested.is_none_or(|before| before == unreadable_revision())
    }
}

#[derive(Clone, Debug)]
struct PlacedSource {
    links: Vec<PlacedDocument>,
    blob: ImageBlob,
    cached: bool,
}

impl PlacedSource {
    fn full_bytes_available(&self) -> bool {
        self.links.iter().any(|link| full_bytes_cached(link, &self.blob).is_some())
    }
}

/// The image resources and kept reads that a document gives its placed files from
/// ([`Document::placed_inputs`]), held weakly: none of them gets the address of another.
pub struct PlacedInputs {
    images: Vec<PlacedInput>,
    prepared: Weak<BTreeMap<String, Arc<ReadDocument>>>,
    mounted: Weak<PlacementFiles>,
}

/// The bytes that an image resource holds under `key`.
struct PlacedInput {
    key: String,
    bytes: Weak<Vec<u8>>,
    proxy: Option<Weak<Vec<u8>>>,
}

impl PlacedInput {
    fn is_of(&self, key: &str, blob: &ImageBlob) -> bool {
        let same_proxy = match (&self.proxy, &blob.proxy) {
            (Some(held), Some(now)) => holds(held, now),
            (None, None) => true,
            _ => false,
        };
        self.key == key && holds(&self.bytes, &blob.bytes) && same_proxy
    }
}

impl PlacedInputs {
    /// Whether `doc` gives its placed files from the same resources and reads.
    pub fn are_of(&self, doc: &Document) -> bool {
        holds(&self.prepared, &doc.prepared_placed)
            && holds(&self.mounted, &doc.placed_reads.files)
            && self.images.len() == doc.images.len()
            && self.images.iter().zip(&doc.images).all(|(held, (key, blob))| held.is_of(key, blob))
    }
}

/// Whether `held` was made from `now`.
fn holds<T>(held: &Weak<T>, now: &Arc<T>) -> bool {
    std::ptr::eq(held.as_ptr(), Arc::as_ptr(now))
}

/// Whether `held` is of `now`, or of another buffer in use that holds the same bytes.
fn holds_same_bytes(held: &Weak<Vec<u8>>, now: &Arc<Vec<u8>>) -> bool {
    holds(held, now) || held.upgrade().is_some_and(|held| same_bytes(&held, now))
}

/// What [`Document::placed_swatches`] finds in one file that the scanned document places, with the
/// files placed in it.
#[derive(Clone, Default)]
struct FileScan {
    /// The file and those placed in it, each before the files placed in it, in the order looked in. The
    /// first swatch of a name is the one that counts.
    files: Vec<FileInks>,
    complete: bool,
    /// Whether the remaining nested read budget left out any files.
    limited: bool,
}

/// One file of a [`FileScan`].
#[derive(Clone, PartialEq)]
struct FileInks {
    /// Where the file is in the scan ([`PlacedFile::at`]).
    at: u64,
    /// The key it is placed by.
    key: String,
    depth: usize,
    /// For a file placed in another, the paths that it can be read again from; none when it is stored.
    paths: Vec<String>,
    /// The swatches from this file, or `None` if it could not be read. Cached scans store flat lists
    /// and keep only the first definition of each name when complete or over [`MAX_SCAN_SWATCHES`].
    swatches: Option<SwatchLists>,
}

/// The [`Document::swatches`] and the [`Document::swatch_groups`] of one file.
type SwatchLists = (Shared<Vec<Swatch>>, Shared<Vec<SwatchGroup>>);

impl FileInks {
    /// The file's swatches as [`Document::swatches_iter`] lists them.
    fn inks(&self) -> impl Iterator<Item = &Swatch> {
        self.swatches.iter().flat_map(|(swatches, groups)| swatches.iter().chain(groups.iter().flat_map(|g| g.swatches.iter())))
    }

    /// Whether this file, placed in another, could not be read again by any path that the caller may
    /// read it from ([`UNREADABLE`]), and its bytes read by another path are not at hand, so that drawing
    /// shows its preview.
    fn is_unreadable(&self) -> bool {
        if self.paths.is_empty() {
            return false;
        }
        let key = file_key(&self.key);
        let failed: Vec<bool> = {
            let files = unreadable();
            self.paths.iter().map(|path| files.holds(key, path)).collect()
        };
        failed.contains(&true)
            && self.paths.iter().zip(failed).all(|(path, failed)| failed || !may_read(path))
            && bytes_read_again(&self.key).is_none()
    }
}

impl FileScan {
    /// How many files placed in others were looked in.
    fn nested(&self) -> usize {
        self.files.len().saturating_sub(1)
    }

    /// How this scan ended, as the scan of a document that had looked in `after` files placed in others
    /// before. `shows` is whether the document draws the file from its full bytes.
    fn ended(&self, after: usize, shows: bool) -> PlacedScan {
        PlacedScan {
            complete: self.complete && shows,
            found: if shows { self.files.iter().filter(|file| file.swatches.is_some()).count() } else { 0 },
            after,
            limited: self.limited,
        }
    }

    /// Fills unreadable files and their descendants from an earlier scan of the same file. Keeps at
    /// most `most` nested files in preorder.
    fn fill_from(&mut self, earlier: &Self, most: usize) {
        let places: HashMap<u64, usize> = earlier.files.iter().enumerate().map(|(i, file)| (file.at, i)).collect();
        let mut files: Vec<FileInks> = Vec::with_capacity(self.files.len());
        for file in std::mem::take(&mut self.files) {
            let held = if file.swatches.is_none() { places.get(&file.at) } else { None };
            match held {
                Some(&i) => {
                    let placed_in_it = earlier.files[i + 1..].iter().take_while(|other| other.depth > file.depth);
                    files.push(earlier.files[i].clone());
                    files.extend(placed_in_it.cloned());
                }
                None => files.push(file),
            }
            if files.len() > most + 1 {
                files.truncate(most + 1);
                (self.complete, self.limited) = (false, true);
                break;
            }
        }
        self.files = files;
    }

    /// Finds the kept continuation of a limited scan before filling unreadable files.
    fn kept_tail<'a>(&self, kept: &'a Self) -> Option<&'a [FileInks]> {
        let last = self.files.last().filter(|_| self.limited)?;
        let unread = last.swatches.is_none();
        let i = kept.files.iter().position(|file| file.at == last.at && (unread || file.swatches.is_some()))?;
        let tail = &kept.files[i + 1..];
        // Filling an unreadable file also fills its descendants.
        let filled = if unread { tail.iter().take_while(|file| file.depth > last.depth).count() } else { 0 };
        Some(&tail[filled..])
    }

    /// Prepares a scan for the cache if it adds to the kept scan.
    fn for_cache(&self, kept: Option<&Self>) -> Option<Self> {
        if kept.is_some_and(|kept| kept.complete) {
            return None;
        }
        let mut scan = self.clone();
        if let Some(kept) = kept.filter(|_| !scan.complete) {
            let tail = scan.kept_tail(kept);
            scan.fill_from(kept, MAX_PLACED_READS);
            if let Some(tail) = tail {
                let remaining = MAX_PLACED_READS + 1 - scan.files.len();
                scan.files.extend(tail.iter().take(remaining).cloned());
            }
        }
        scan.compact_swatches(MAX_SCAN_SWATCHES);
        (scan.complete || kept.is_none_or(|kept| scan.files != kept.files)).then_some(scan)
    }

    /// Flattens and shares lists in partial scans. Keeps only first definitions when complete or over the limit.
    fn compact_swatches(&mut self, limit: usize) {
        if !self.complete {
            self.flatten_swatch_lists();
            if self.swatch_count() <= limit {
                return;
            }
        }
        self.keep_first_swatches();
    }

    /// Keeps the first definition of each name in scan order.
    fn keep_first_swatches(&mut self) {
        let mut names = HashSet::new();
        for file in &mut self.files {
            if file.swatches.is_some() {
                let swatches: Vec<_> = file.inks().filter(|swatch| names.insert(swatch.name.clone())).cloned().collect();
                file.swatches = Some((swatches.into(), Default::default()));
            }
        }
    }

    /// Flattens grouped lists once per source pair and reuses the last flat list of each length when it matches.
    fn flatten_swatch_lists(&mut self) {
        let mut flattened = HashMap::new();
        let mut last_by_length = HashMap::<_, Shared<Vec<Swatch>>>::new();
        for file in &mut self.files {
            let Some(source @ (swatches, groups)) = &file.swatches else { continue };
            let share = |flat: Shared<Vec<Swatch>>| last_by_length.get(&flat.len()).filter(|&last| last == &flat).cloned().unwrap_or(flat);
            let (flat, groups) = if groups.is_empty() {
                (share(swatches.clone()), groups.clone())
            } else {
                let key = (std::ptr::from_ref(&**swatches), std::ptr::from_ref(&**groups));
                // Keep the source lists alive while their addresses are keys.
                let (_, flat) = flattened.entry(key).or_insert_with(|| {
                    let flat: Vec<_> = file.inks().cloned().collect();
                    (source.clone(), share(flat.into()))
                });
                (flat.clone(), Default::default())
            };
            last_by_length.insert(flat.len(), flat.clone());
            file.swatches = Some((flat, groups));
        }
    }

    /// The number of swatches in the flat lists, each list counted once per allocation.
    fn swatch_count(&self) -> usize {
        let mut seen = HashSet::new();
        let lists = self.files.iter().filter_map(|file| file.swatches.as_ref());
        lists.map(|(swatches, _)| swatches).filter(|swatches| seen.insert(std::ptr::from_ref(&***swatches))).map(|swatches| swatches.len()).sum()
    }
}

/// The most files whose [`FileScan`] is kept.
const MAX_SCANS: usize = 1024;

/// The most swatches that the kept scans hold together before [`Scans::trim`] lets go of those of other
/// documents. The files of one document can hold more.
const MAX_KEPT_SWATCHES: usize = 16 * MAX_SCAN_SWATCHES;

/// The most swatches a cached partial scan can keep before dropping later definitions.
const MAX_SCAN_SWATCHES: usize = 65_536;

/// Complete and partial scans of [`PlacedFiles::Every`], plus scans of [`PlacedFiles::Held`] that are
/// complete or update a kept partial scan. Each scan tracks the bytes it reads and stays when the cache
/// lets go of the file's art.
#[derive(Default)]
struct Scans {
    kept: HashMap<ScanKey, KeptScan>,
    /// Counts the uses of the kept scans.
    clock: u64,
}

/// The key of a file, whether the scan looks for files that brushes place, and the folder the file was read
/// from, which its relative links start in: equal files in two folders can place different ones. `None` for a
/// complete scan of a file that no files are placed in, which is the same from every folder.
type ScanKey = (String, bool, Option<String>);

/// A scan in [`Scans`].
struct KeptScan {
    scan: Arc<(Weak<Vec<u8>>, FileScan)>,
    /// Other buffers in use that hold the same bytes, for which the scan is kept too.
    others: Vec<Weak<Vec<u8>>>,
    /// The [`Scans::clock`] of its last use.
    used: u64,
    /// Its [`FileScan::swatch_count`].
    swatches: usize,
}

impl KeptScan {
    fn buffers(&self) -> impl Iterator<Item = &Weak<Vec<u8>>> {
        std::iter::once(&self.scan.0).chain(&self.others)
    }

    /// Whether a buffer that the scan is kept for is in use.
    fn is_in_use(&self) -> bool {
        self.buffers().any(|bytes| bytes.strong_count() > 0)
    }
}

impl Scans {
    /// Whether the kept scans hold more than `most` swatches together, once those that no file can use
    /// any more, as their bytes are gone, are let go of.
    fn holds_more_than(&mut self, most: usize) -> bool {
        if self.swatches() <= most {
            return false;
        }
        self.kept.retain(|_, kept| kept.is_in_use());
        self.swatches() > most
    }

    fn swatches(&self) -> usize {
        self.kept.values().map(|kept| kept.swatches).sum()
    }

    /// When more than `most` swatches are cached, drops scans whose buffers are gone first, then evicts
    /// the least recently used scans until the budget is met. The scans whose key `keeps` accepts stay,
    /// also when they alone exceed the limit.
    fn trim(&mut self, most: usize, keeps: &dyn Fn(&ScanKey) -> bool) {
        if !self.holds_more_than(most) {
            return;
        }
        let mut left = self.swatches();
        let mut others: Vec<_> = self.kept.iter().filter(|(key, _)| !keeps(key)).map(|(key, kept)| (kept.used, key.clone())).collect();
        others.sort_unstable();
        for (_, key) in others {
            if left <= most {
                break;
            }
            left -= self.kept.remove(&key).map_or(0, |kept| kept.swatches);
        }
    }

    /// The scan kept for `key`, marked used, with a buffer that is in use when it is kept for one.
    fn get(&mut self, key: &ScanKey) -> Option<Arc<(Weak<Vec<u8>>, FileScan)>> {
        self.get_held(key).map(|(scan, _)| scan)
    }

    /// [`Self::get`], and that buffer, which stays in use while the caller holds it.
    #[allow(clippy::type_complexity)]
    fn get_held(&mut self, key: &ScanKey) -> Option<(Arc<(Weak<Vec<u8>>, FileScan)>, Option<Arc<Vec<u8>>>)> {
        let kept = self.kept.get_mut(key)?;
        self.clock += 1;
        kept.used = self.clock;
        let mut held = kept.scan.0.upgrade();
        if held.is_none() {
            held = kept.others.iter().find_map(Weak::upgrade);
            if let Some(bytes) = &held {
                kept.scan = Arc::new((Arc::downgrade(bytes), kept.scan.1.clone()));
            }
        }
        Some((kept.scan.clone(), held))
    }

    /// The buffers that the scan of `key` is kept for.
    fn buffers(&self, key: &ScanKey) -> Vec<Weak<Vec<u8>>> {
        self.kept.get(key).map(|kept| kept.buffers().cloned().collect()).unwrap_or_default()
    }

    /// Keeps `scan` for `buffers` too, which hold the same bytes, while it is the scan of `key`.
    fn share(&mut self, key: &ScanKey, scan: &Arc<(Weak<Vec<u8>>, FileScan)>, buffers: Vec<Weak<Vec<u8>>>) {
        let Some(kept) = self.kept.get_mut(key).filter(|kept| Arc::ptr_eq(&kept.scan, scan)) else { return };
        kept.others.retain(|bytes| bytes.strong_count() > 0);
        for bytes in buffers {
            if bytes.strong_count() > 0 && !kept.buffers().any(|known| Weak::ptr_eq(known, &bytes)) {
                kept.others.push(bytes);
            }
        }
    }

    /// Keep `scan` for `key`, marked used. With [`MAX_SCANS`] others kept, those whose bytes are no
    /// longer held go first, then, when `evicts`, the one used longest ago. Without `evicts`, no scan is
    /// added to more than [`MAX_KEPT_SWATCHES`]. Whether it is kept.
    fn insert(&mut self, key: ScanKey, scan: Arc<(Weak<Vec<u8>>, FileScan)>, evicts: bool) -> bool {
        if !evicts && !self.kept.contains_key(&key) && self.holds_more_than(MAX_KEPT_SWATCHES) {
            return false;
        }
        if self.kept.len() >= MAX_SCANS && !self.kept.contains_key(&key) {
            self.kept.retain(|_, kept| kept.is_in_use());
            if self.kept.len() >= MAX_SCANS {
                let oldest = self.kept.iter().min_by_key(|(_, kept)| kept.used).map(|(key, _)| key.clone());
                let Some(oldest) = oldest.filter(|_| evicts) else { return false };
                self.kept.remove(&oldest);
            }
        }
        self.clock += 1;
        let swatches = scan.1.swatch_count();
        self.kept.insert(key, KeptScan { scan, others: vec![], used: self.clock, swatches });
        true
    }
}

static SCANS: std::sync::LazyLock<Mutex<Scans>> = std::sync::LazyLock::new(Default::default);

fn scans() -> MutexGuard<'static, Scans> {
    // Entries are only inserted and removed: a panic while held leaves it whole.
    SCANS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Updates the cache only while the entry used to prepare the scan still matches. With `evicts` a full
/// cache lets go of the scan used longest ago ([`Scans::insert`]). A scan of [`PlacedFiles::Held`]
/// does not evict: the frames of a document with more files than are kept would replace the scans of
/// one another, each time with a change of [`reads_revision`]. For the same reason the scan kept for
/// another buffer in use with the same bytes counts as the scan of this one, and is kept for both.
fn keep_scan(key: ScanKey, bytes: Weak<Vec<u8>>, scan: &FileScan, evicts: bool) {
    let same_file = |held: &Weak<Vec<u8>>| Weak::ptr_eq(held, &bytes) || bytes.upgrade().is_some_and(|now| holds_same_bytes(held, &now));
    for _ in 0..3 {
        let kept = scans().get(&key);
        let of_file = kept.as_deref().filter(|kept| same_file(&kept.0));
        let merged = scan.for_cache(of_file.map(|kept| &kept.1));

        let mut scans = scans();
        let same = match (scans.get(&key), &kept) {
            (Some(current), Some(kept)) => Arc::ptr_eq(&current, kept),
            (None, None) => true,
            _ => false,
        };
        if !same {
            continue;
        }
        let Some(merged) = merged else {
            if let Some(kept) = &kept {
                scans.share(&key, kept, vec![bytes]);
            }
            return;
        };
        let earlier = if of_file.is_some() { scans.buffers(&key) } else { vec![] };
        let merged = Arc::new((bytes, merged));
        if scans.insert(key.clone(), merged.clone(), evicts) {
            scans.share(&key, &merged, earlier);
            READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        return;
    }
}

/// A file that [`Document::placed_swatches`] has still to look in: its placements, one for each path
/// they link it by, its blob, the read that the document placing it keeps, how many files it is placed
/// in, and the [`Self::at`] of the file placing it (0 for the scanned document).
struct PlacedFile {
    links: Vec<PlacedDocument>,
    blob: ImageBlob,
    kept: Option<Arc<ReadDocument>>,
    depth: usize,
    within: u64,
}

impl PlacedFile {
    /// The read of this file and the folder of the path it was read by.
    fn read(&self, files: PlacedFiles) -> Option<(Arc<ReadDocument>, &str)> {
        let of_link = |p: &PlacedDocument| match files {
            PlacedFiles::Read | PlacedFiles::Held => read_cached_same_file(p, &full_bytes_cached(p, &self.blob)?),
            PlacedFiles::Drawn if self.depth == 0 => read(p, &full_bytes_cached(p, &self.blob)?),
            PlacedFiles::Drawn => read(p, &full_bytes(p, &self.blob)?),
            // The canvas can have a worker read the same file at the same time.
            PlacedFiles::Every => read_in_turn(p, &self.blob, || {}),
        };
        // A document that keeps the preview shows the preview ([`Document::read_placed_file`]).
        if let Some(kept) = &self.kept {
            return (!kept.preview).then(|| (kept.clone(), link_folder(&self.links[0].link.path)));
        }
        // The file that one path no longer leads to can still be at another.
        self.links.iter().find_map(|link| Some((of_link(link)?, link_folder(&link.link.path))))
    }

    /// The buffer that the document placing this file has the bytes of `read` in, which can be another than
    /// the one `read` was made from ([`read_cached_same_file`]).
    fn own_bytes(&self, read: &ReadDocument) -> Arc<Vec<u8>> {
        let own = self.links.iter().find_map(|link| full_bytes_cached(link, &self.blob));
        own.filter(|own| same_bytes(own, &read.bytes)).unwrap_or_else(|| read.bytes.clone())
    }

    /// A number for this file and the paths it is linked by: another file, or other paths, has another.
    fn id(&self) -> u64 {
        let mut hash = std::hash::DefaultHasher::new();
        for link in &self.links {
            (&link.key, &link.link.path).hash(&mut hash);
        }
        hash.finish()
    }

    /// Where this file is in a scan: a number for its key and the keys of the files it is placed in,
    /// from the one that the scanned document places.
    fn at(&self) -> u64 {
        let mut hash = std::hash::DefaultHasher::new();
        (self.within, &self.links[0].key).hash(&mut hash);
        hash.finish()
    }

    /// Look in this file, which the scanned document places, and in the files placed in it. `looked` is
    /// how many files placed in others the scan has looked in before.
    fn scan(self, files: PlacedFiles, dependencies: Option<PlacementDependencies>, looked: usize) -> FileScan {
        let key_from = |folder: Option<&str>| (self.links[0].key.clone(), dependencies.is_some(), folder.map(str::to_owned));
        let unkept = self.kept.is_none();
        let mut key = key_from(None);
        let mut earlier = None;
        if files == PlacedFiles::Held && unkept {
            if let Some(found) = self.scanned(&key, looked) {
                earlier = Some((found, key.clone()));
            } else if let Some((_, folder)) = self.read(files) {
                let from = key_from(Some(folder));
                earlier = self.scanned(&from, looked).map(|found| (found, from));
            } else {
                // Without a current read, prefer the first complete scan or fall back to the first partial scan.
                let folders = self.links.iter().map(|link| Some(link_folder(&link.link.path)));
                for from in folders.map(key_from) {
                    let Some(found) = self.scanned(&from, looked) else { continue };
                    if found.complete {
                        return found;
                    }
                    earlier.get_or_insert((found, from));
                }
            }
            if let Some((found, _)) = earlier.as_ref().filter(|(found, _)| found.complete) {
                return found.clone();
            }
        }
        let mut scan = FileScan { complete: true, ..FileScan::default() };
        let mut bytes = None;
        let mut left = vec![self];
        while let Some(file) = left.pop() {
            if files == PlacedFiles::Every && crate::cancel::is_cancelled() {
                scan.complete = false;
                break;
            }
            if file.depth > 0 && (file.depth >= MAX_DEPTH || looked + scan.nested() >= MAX_PLACED_READS) {
                scan.complete = false;
                scan.limited |= file.depth < MAX_DEPTH;
                continue;
            }
            let (at, read) = (file.at(), file.read(files));
            let linked = file.depth > 0 && file.blob.is_proxy() && file.kept.is_none();
            scan.files.push(FileInks {
                at,
                key: file.links[0].key.clone(),
                depth: file.depth,
                paths: if linked { file.links.iter().map(|link| link.link.path.clone()).collect() } else { Vec::new() },
                swatches: read.as_ref().map(|(e, _)| (e.doc.swatches.clone(), e.doc.swatch_groups.clone())),
            });
            let Some((e, folder)) = read else {
                scan.complete = false;
                continue;
            };
            if file.depth == 0 {
                key.2 = Some(folder.to_owned());
                // Relative links can point to different files in another folder.
                earlier = earlier.filter(|(_, from)| *from == key);
                bytes = unkept.then(|| Arc::downgrade(&file.own_bytes(&e)));
            }
            let art: Vec<&Node> = std::iter::once(e.art.as_ref()).chain(roots(&e.doc).map(Arc::as_ref)).collect();
            Self::push_all(&e.doc, &art, dependencies, Some((at, file.depth)), &mut left);
        }
        if let Some(bytes) = bytes
            && (files == PlacedFiles::Every || (files == PlacedFiles::Held && (scan.complete || earlier.is_some())))
            && !crate::cancel::is_cancelled()
        {
            if scan.complete && scan.files.len() == 1 {
                key.2 = None;
            }
            keep_scan(key, bytes, &scan, files == PlacedFiles::Every);
        }
        if let Some((earlier, _)) = &earlier {
            scan.fill_from(earlier, MAX_PLACED_READS.saturating_sub(looked));
        }
        scan
    }

    /// Returns the cached preorder prefix that fits the budget after `looked` nested files. The root
    /// bytes must still be available, and each file in the prefix must pass the read check.
    /// A shortened scan is incomplete and marked as limited. One with a file that could not be read
    /// again since is incomplete too ([`FileInks::is_unreadable`]). The scan is then kept for the bytes of
    /// this file too.
    fn scanned(&self, key: &ScanKey, looked: usize) -> Option<FileScan> {
        let (kept, _held) = scans().get_held(key)?;
        let at_hand = |link: &PlacedDocument| full_bytes_cached(link, &self.blob).filter(|bytes| holds_same_bytes(&kept.0, bytes));
        let bytes = self.links.iter().find_map(at_hand)?;
        scans().share(key, &kept, vec![Arc::downgrade(&bytes)]);
        let most = MAX_PLACED_READS.saturating_sub(looked);
        let files = &kept.1.files[..kept.1.files.len().min(most + 1)];
        let readable = files.iter().all(|file| file.paths.is_empty() || file.paths.iter().any(|path| may_read(path)));
        let cut = files.len() < kept.1.files.len();
        readable.then(|| FileScan {
            files: files.to_vec(),
            complete: kept.1.complete && !cut && !files.iter().any(FileInks::is_unreadable),
            limited: kept.1.limited || cut,
        })
    }

    /// Try the path that `p`, another placement of this file, links it by too.
    fn add_link(&mut self, p: &PlacedDocument) {
        if self.links.len() < MAX_LINK_PATHS && self.links.iter().all(|other| other.link.path != p.link.path) {
            self.links.push(p.clone());
        }
    }

    /// Add to `left` the files placed in `art`, which `d` holds, in the order placed. `inside` is the
    /// [`Self::at`] and the depth of the file that `art` is of; `None` for the scanned document's own.
    /// `dependencies` adds the files that brushes place.
    fn push_all(d: &Document, art: &[&Node], dependencies: Option<PlacementDependencies>, inside: Option<(u64, usize)>, left: &mut Vec<Self>) {
        let (within, depth) = inside.map_or((0, 0), |(at, depth)| (at, depth + 1));
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        let mut add = |p: &PlacedDocument| {
            if let Some(&at) = seen.get(&p.key) {
                left[at].add_link(p);
            } else if let Some(blob) = d.images.get(&p.key) {
                let mounted = d.placed_reads.files.get(&p.key).cloned().flatten();
                let kept = mounted.or_else(|| d.prepared_placed.get(&p.key).cloned());
                seen.insert(p.key.clone(), left.len());
                left.push(Self { links: vec![p.clone()], blob: blob.clone(), kept, depth, within });
            }
        };
        for root in art {
            walk_all(root, &mut |n| {
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    add(p);
                }
            });
        }
        for p in dependencies.into_iter().flat_map(|placed| placed(d, art)) {
            add(&p);
        }
    }
}

/// A matching layer can be reached through the holders selected by `enters`.
fn holds_layer(n: &Node, matches: &dyn Fn(&Node) -> bool, enters: &dyn Fn(&Node) -> bool) -> bool {
    (n.is_layer() && matches(n)) || (enters(n) && n.children().into_iter().flatten().any(|c| holds_layer(c, matches, enters)))
}

/// Drop matching layers through the same holders, cloning only nodes that contain a match.
fn drop_layers(nodes: &mut Vec<Arc<Node>>, drops: &dyn Fn(&Node) -> bool, enters: &dyn Fn(&Node) -> bool) {
    nodes.retain_mut(|n| {
        if n.is_layer() && drops(n) {
            return false;
        }
        if enters(n)
            && n.children().into_iter().flatten().any(|c| holds_layer(c, drops, enters))
            && let Some(children) = Arc::make_mut(n).children_mut()
        {
            drop_layers(children, drops, enters);
        }
        true
    });
}

// Weak identities keep allocations distinct without keeping their contents alive.
struct ReadPlacements {
    roots: Vec<Weak<Node>>,
    named: Weak<BTreeMap<String, Arc<ReadDocument>>>,
    mounted: Weak<PlacementFiles>,
    placements: BTreeMap<String, BTreeMap<String, PlacedDocument>>,
}

impl ReadPlacements {
    fn distinct_paths(placements: BTreeMap<String, Vec<PlacedDocument>>) -> BTreeMap<String, BTreeMap<String, PlacedDocument>> {
        placements.into_iter().map(|(key, copies)| (key, copies.into_iter().map(|p| (p.link.path.clone(), p)).collect())).collect()
    }

    /// Prefer the kept source path, then the smallest readable path, using current permissions.
    fn get(&self, key: &str, source: Option<&PlacedDocument>) -> Option<&PlacedDocument> {
        let candidates = self.placements.get(key)?;
        let kept = source.and_then(|source| candidates.get(&source.link.path));
        if let Some(p) = kept
            && may_read(&p.link.path)
        {
            return Some(p);
        }
        candidates
            .values()
            .find(|p| kept.is_none_or(|kept| kept.link.path != p.link.path) && may_read(&p.link.path))
            .or_else(|| candidates.values().next())
    }
}

thread_local! {
    static READ_PLACEMENTS: RefCell<Option<Arc<ReadPlacements>>> = const { RefCell::new(None) };
}

impl Document {
    /// Whether a file read already can be placed in this document, found from the document's images
    /// without looking through its art.
    pub fn may_show_placed_reads(&self) -> bool {
        !self.images.is_empty() && (!self.prepared_placed.is_empty() || !read_keys(self).is_empty())
    }

    /// What this document gives its placed files from, to tell later whether another document gives
    /// them from the same.
    pub fn placed_inputs(&self) -> PlacedInputs {
        let image = |(key, blob): (&String, &ImageBlob)| PlacedInput {
            key: key.clone(),
            bytes: Arc::downgrade(&blob.bytes),
            proxy: blob.proxy.as_ref().map(Arc::downgrade),
        };
        PlacedInputs {
            images: self.images.iter().map(image).collect(),
            prepared: Arc::downgrade(&self.prepared_placed),
            mounted: Arc::downgrade(&self.placed_reads.files),
        }
    }

    /// The swatches that the art of the placed files brings to this document, in the order
    /// [`Self::with_placed_art`] adds them: those with a name that neither this document nor a file
    /// before theirs has. The files placed in those files count too, with the depth and the number of
    /// nested reads limited as there. The hidden layers of this document bring none, as in print,
    /// which leaves them out; a file placed on one and elsewhere too can be read by either path.
    /// Other hidden objects count, as they do there. Files on the layers that print leaves out by
    /// default come last: template layers, layers with Print turned off, and the template layers in a
    /// symbol that an appearance reads ([`Self::without_template_sublayers`]).
    /// [`Self::scope_placed_brushes`] adds the files that brushes place. Unless `files` is
    /// [`PlacedFiles::Every`], a file whose full bytes are no longer cached at the end of the scan
    /// brings none, with the files placed in it: the canvas draws its preview. A scan of
    /// [`PlacedFiles::Every`] ends early, and is not complete, when the work around it is canceled
    /// ([`crate::cancel`]).
    pub fn placed_swatches(&self, files: PlacedFiles) -> PlacedSwatches {
        let mut found = PlacedSwatches { complete: true, ..PlacedSwatches::default() };
        if self.images.is_empty() {
            return found;
        }
        if files == PlacedFiles::Read && !self.may_show_placed_reads() {
            found.complete = false;
            return found;
        }
        // What each file placed in this document brings, and its place in `found.sources` when it is
        // tracked there.
        let mut brought: Vec<(u64, Option<usize>, usize, FileScan)> = Vec::new();
        let mut nested = 0;
        let dependencies = self.placed_reads.brush_dependencies;
        let unreadable = unreadable_revision();
        for file in self.files_to_scan() {
            // Drawing reads the files placed in other files from disk again when it needs them.
            let tracked = file.blob.is_proxy() && file.kept.is_none();
            let at = tracked.then_some(found.sources.files.len());
            if tracked {
                found.sources.files.push(PlacedSource { links: file.links.clone(), blob: file.blob.clone(), cached: false });
            }
            let id = file.id();
            let after = nested;
            let scan = file.scan(files, dependencies, after);
            nested += scan.nested();
            if scan.files.iter().any(|file| !file.paths.is_empty()) {
                found.sources.nested = Some(unreadable);
            }
            brought.push((id, at, after, scan));
        }
        for source in &mut found.sources.files {
            source.cached = source.full_bytes_available();
        }
        let mut names: HashSet<String> = self.swatches_iter().map(|w| w.name.clone()).chain([REGISTRATION.to_string()]).collect();
        for (id, at, after, scan) in brought {
            // Drawing and cached reads require full bytes even for a file read earlier in the scan.
            let shows = files == PlacedFiles::Every || at.and_then(|at| found.sources.files.get(at)).is_none_or(|source| source.cached);
            let ended = scan.ended(after, shows);
            if !ended.complete {
                found.complete = false;
                found.unread.push(id);
                found.unread_scans.push(ended);
            }
            if shows {
                found.read.extend(scan.files.iter().filter(|file| file.swatches.is_some()).map(|file| file.at));
                found.swatches.extend(scan.files.iter().flat_map(FileInks::inks).filter(|w| names.insert(w.name.clone())).cloned());
            }
        }
        found
    }

    /// Read the placed `files` ([`PlacedSwatches::unread`]) as a scan of [`PlacedFiles::Every`] does,
    /// and count nested files in earlier unrequested files using [`PlacedFiles::Held`].
    /// Call `each` after scanning each requested file with its number and how its scan ended.
    pub fn read_placed_files(&self, files: &[u64], each: &mut dyn FnMut(u64, PlacedScan)) {
        let mut files: HashSet<u64> = files.iter().copied().collect();
        if files.is_empty() {
            return;
        }
        let mut nested = 0;
        let dependencies = self.placed_reads.brush_dependencies;
        for file in self.files_to_scan() {
            if crate::cancel::is_cancelled() {
                break;
            }
            let id = file.id();
            if files.remove(&id) {
                let source = (file.blob.is_proxy() && file.kept.is_none()).then(|| PlacedSource {
                    links: file.links.clone(),
                    blob: file.blob.clone(),
                    cached: false,
                });
                let after = nested;
                let scan = file.scan(PlacedFiles::Every, dependencies, after);
                nested += scan.nested();
                each(id, scan.ended(after, source.is_none_or(|source| source.full_bytes_available())));
                if files.is_empty() {
                    break;
                }
            } else {
                nested += file.scan(PlacedFiles::Held, dependencies, nested).nested();
            }
        }
    }

    /// Evicts scans when the placed scan cache exceeds its swatch budget. The scans that this document can use
    /// stay: of a file it places, those of the folders it places the file from, and of a file it has the image
    /// of without a placement, all of them, since Undo can bring a deleted placement back.
    /// [`reads_revision`] stays the same, as nothing that a scan of this document finds changes.
    pub fn trim_placed_scans(&self) {
        if !scans().holds_more_than(MAX_KEPT_SWATCHES) {
            return;
        }
        let mut placed = Vec::new();
        let art: Vec<&Node> = roots(self).map(Arc::as_ref).collect();
        PlacedFile::push_all(self, &art, self.placed_reads.brush_dependencies, None, &mut placed);
        let placed: HashMap<&str, &[PlacedDocument]> = placed.iter().map(|file| (file.links[0].key.as_str(), &file.links[..])).collect();
        scans().trim(MAX_KEPT_SWATCHES, &|(key, _, folder)| match (placed.get(key.as_str()), folder) {
            (Some(links), Some(folder)) => links.iter().any(|link| link_folder(&link.link.path) == folder),
            _ => self.images.contains_key(key),
        });
    }

    /// The files that this document places, in the order [`Self::placed_swatches`] looks in them.
    fn files_to_scan(&self) -> Vec<PlacedFile> {
        let dependencies = self.placed_reads.brush_dependencies;
        let mut files = Vec::new();
        let mut layers = self.layers.clone();
        drop_layers(&mut layers, &|n| !n.visible, &Node::is_layer);
        // Print leaves out the layers with Print turned off among the layers and their sublayers,
        // and template layers anywhere. In symbols, masks and the other art it leaves out the
        // template layers that an appearance reads.
        let print_off = |n: &Node| matches!(n.kind, NodeKind::Layer { printable: false, .. });
        let shown: Vec<&Node> = layers.iter().chain(roots(self).skip(self.layers.len())).map(Arc::as_ref).collect();
        let mut templates = false;
        shown.iter().for_each(|root| walk_all(root, &mut |n| templates |= n.is_template()));
        let printing = (templates || layers.iter().any(|n| holds_layer(n, &print_off, &Node::is_layer))).then(|| {
            let mut printing = Self { layers: layers.clone(), ..self.clone() };
            drop_layers(&mut printing.layers, &print_off, &Node::is_layer);
            drop_layers(&mut printing.layers, &Node::is_template, &|_| true);
            match printing.without_template_sublayers() {
                Cow::Borrowed(_) => printing,
                Cow::Owned(emptied) => emptied,
            }
        });
        let printed: Option<Vec<&Node>> = printing.as_ref().map(|printing| roots(printing).map(Arc::as_ref).collect());
        PlacedFile::push_all(self, printed.as_ref().unwrap_or(&shown), dependencies, None, &mut files);
        if printed.is_some() {
            let mut others = Vec::new();
            PlacedFile::push_all(self, &shown, dependencies, None, &mut others);
            let at: HashMap<String, usize> = files.iter().enumerate().map(|(i, file)| (file.links[0].key.clone(), i)).collect();
            others.retain(|file| {
                let Some(&i) = at.get(&file.links[0].key) else { return true };
                for link in &file.links {
                    files[i].add_link(link);
                }
                false
            });
            // The order is reversed below, so files on layers that do not print go first here.
            others.append(&mut files);
            files = others;
        }
        let at: BTreeMap<String, usize> = files.iter().enumerate().map(|(i, file)| (file.links[0].key.clone(), i)).collect();
        self.visit_placed(|_, p| {
            if let Some(&i) = at.get(&p.key) {
                files[i].add_link(p);
            }
        });
        files.reverse();
        files
    }

    /// Whether [`Self::with_placed_art`] mounts any file once `dependencies` are given to
    /// [`Self::scope_placed_brushes`]: one that this document places, or that a brush its strokes draw
    /// with does.
    pub fn mounts_placed(&self, dependencies: PlacementDependencies) -> bool {
        self.has_placed() || {
            let art: Vec<&Node> = roots(self).map(|root| &**root).collect();
            !dependencies(self, &art).is_empty()
        }
    }

    /// Resolve a writer's linked brushes in their own files and mount the placements they use.
    pub fn scope_placed_brushes(&mut self, dependencies: PlacementDependencies) {
        if self.placed_reads.brush_dependencies.is_none() {
            // The brushed strokes of baked art name no file.
            self.placed_reads.baked = Default::default();
        }
        self.placed_reads.brush_dependencies = Some(dependencies);
    }

    /// Name the brushes of placed files as this document's own library holds them: `names` has the
    /// name here of each brush, and strokes that the art, symbols and patterns of those files draw
    /// with it take that name from here on. A brush without a name here keeps the one it has in its
    /// file. This takes the place of [`Self::scope_placed_brushes`]; while [`BrushOwners`] is alive the
    /// strokes name their placement instead. The files that the carried brushes place are mounted as
    /// those of the art are.
    pub fn set_carried_brushes(&mut self, names: CarriedBrushes, dependencies: PlacementDependencies) {
        // The brushed strokes of baked art don't have these names.
        self.placed_reads.baked = Default::default();
        self.placed_reads.brush_dependencies = None;
        self.placed_reads.carried = Some(Arc::new(CarriedLibrary { names, dependencies }));
    }

    /// Forget the names given to [`Self::set_carried_brushes`]: files placed from here on keep the
    /// names of their brushes.
    pub fn clear_carried_brushes(&mut self) {
        self.placed_reads.carried = None;
    }

    /// The brushes that the art of each file mounted here strokes with, by placement key and as the
    /// file names them: those in the art shown, its opacity masks, and the file's symbols and
    /// patterns, hidden strokes included.
    pub fn mounted_brush_uses(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut uses = BTreeMap::new();
        for (key, read) in self.placed_reads.files.iter() {
            let Some(read) = read else { continue };
            let mut names = BTreeSet::new();
            let symbols = read.doc.symbols.iter().map(|s| &*s.art);
            let patterns = read.doc.patterns.iter().flat_map(|p| &p.art).map(|art| &**art);
            for root in std::iter::once(read.expanded_art()).chain(symbols).chain(patterns) {
                walk_all(root, &mut |n| names.extend(brushed_strokes(n).filter_map(|s| s.brush.clone())));
            }
            if !names.is_empty() {
                uses.insert(key.clone(), names);
            }
        }
        uses
    }

    /// This document ready to export its placed documents: their files read (the file read again
    /// when only the preview is stored, else the preview), and the resources their art uses added
    /// under names of their own ([`RESOURCE_PREFIX`]); the same for the placed documents in that
    /// art, up to [`MAX_DEPTH`] deep. Borrowed when there is none. (The renderer draws them from
    /// [`read`] instead, and the art that effects and live objects make of them with
    /// [`crate::SymbolBoxes::placed_resources`].)
    pub fn with_placed_art(&self) -> Cow<'_, Document> {
        self.collect_placed_art(Some(MAX_PLACED_READS), None, false, None).0
    }

    /// [`Self::with_placed_art`] for the objects that show the placed documents of `keys`: a file that
    /// only other objects of the layers place is not read or mounted. The files placed in symbols, graph
    /// designs, patterns and brushes are.
    pub fn with_placed_art_of(&self, keys: &HashSet<String>) -> Cow<'_, Document> {
        self.collect_placed_art(Some(MAX_PLACED_READS), None, false, Some(keys)).0
    }

    /// [`Self::with_placed_art`] with the template sublayers that drawing leaves out of the art and
    /// its resources: what [`Self::placed_as_groups`] makes editable groups from.
    pub fn with_editable_placed_art(&self) -> Cow<'_, Document> {
        self.collect_placed_art(Some(MAX_PLACED_READS), None, true, None).0
    }

    /// Whether the placed documents of `key` show nothing in this document, whose files are mounted
    /// ([`Self::with_placed_art`]), because they are past the limits and have no preview.
    pub fn placed_left_out(&self, key: &str) -> bool {
        matches!(self.placed_reads.files.get(key), Some(None)) && self.placed_preview_read_limit.contains(&format!("{}preview", prefix(key)))
    }

    /// How many documents placed inside the placed files show their saved previews, or nothing without
    /// one, in [`Self::with_placed_art`], or with `editable` in [`Self::with_editable_placed_art`],
    /// because they are [`MAX_DEPTH`] files deep or past the first [`MAX_PLACED_READS`].
    pub fn placed_past_limits(&self, editable: bool) -> usize {
        let (mounted, _) = self.collect_placed_art(Some(MAX_PLACED_READS), None, editable, None);
        // Mounting notes each of them under the name of its preview.
        let made_here = |key: &str| key.starts_with(RESOURCE_PREFIX) && key.ends_with("/preview") && !self.placed_preview_read_limit.contains(key);
        mounted.placed_preview_read_limit.iter().filter(|key| made_here(key)).count()
    }

    /// The reads of placed files kept with this output document ([`Self::keep_placed_read`]).
    pub fn kept_placed_reads(&self) -> impl Iterator<Item = &ReadDocument> {
        self.prepared_placed.values().map(Arc::as_ref)
    }

    /// This document with the resources of its placed files that are read already, under the names
    /// their art asks for once expanded ([`RESOURCE_PREFIX`]), for effects and live objects. They come
    /// from the read the art comes from ([`PlacedDocument::art_read`]).
    /// When only another caller's read is kept, a file within the limits may be read again from a
    /// full blob held by this document, or from kept bytes when a placement in this document has
    /// the key and both its path and the kept source path are readable. Linked files may load.
    /// Otherwise a proxy gives only its saved preview, or nothing without one.
    /// The files placed in those files, and read already, are included up to [`MAX_DEPTH`] deep, at most
    /// [`MAX_PLACED_READS`] of them; those past either limit show their saved previews in the copy,
    /// or nothing without one, as in [`Self::with_placed_art`]. `None` when no resources are
    /// missing. A document whose placed files are mounted for output ([`Self::with_placed_art`])
    /// holds their resources.
    pub fn with_read_resources(&self) -> Option<Document> {
        if self.images.is_empty() || self.placed_reads.brush_dependencies.is_some() {
            return None;
        }
        let mut out: Option<Document> = None;
        let mut taken = None;
        // Each pass finds the files placed in those the pass before it added.
        let mut nested = 0;
        for _ in 0..=MAX_DEPTH {
            let d = out.as_ref().unwrap_or(self);
            let mut found = vec![];
            let mut placements = None;
            for key in read_keys(d) {
                if d.prepared_placement(&key) || d.placed_reads.named.contains_key(&key) {
                    continue;
                }
                let Some((kept, own)) = d.kept_read_here(&key) else { continue };
                let depth = nesting(&key);
                if !kept.read.preview && (depth >= MAX_DEPTH || (depth > 0 && nested >= MAX_PLACED_READS)) {
                    found.push((key, kept.read, true));
                } else {
                    let placement = if own.is_some() {
                        own.as_ref()
                    } else if kept.here
                        || (d.images.get(&key).is_none_or(ImageBlob::is_proxy) && kept.placed.as_ref().is_none_or(|p| !may_read(&p.link.path)))
                    {
                        None
                    } else {
                        placements.get_or_insert_with(|| d.read_placements()).get(&key, kept.placed.as_ref())
                    };
                    if let Some(read) = d.kept_placed_read(&key, kept, placement) {
                        nested += usize::from(depth > 0 && !read.preview);
                        found.push((key, read, false));
                    }
                }
            }
            if found.is_empty() {
                break;
            }
            let d = out.get_or_insert_with(|| self.clone());
            let taken = taken.get_or_insert_with(|| self.placed_names());
            for (key, mut read, limited) in found {
                // Art made for this document gets the same names ([`Self::placed_prefix_of`]).
                let named = |d: &Document, read: Arc<ReadDocument>| {
                    let names = d.free_prefix(&key, &read.doc, taken);
                    read.under(&key, &names)
                };
                if !limited {
                    read = named(d, read);
                } else {
                    // What its art is made from as well ([`PlacedDocument::art_read`]).
                    let preview = d.images.get(&key).and_then(|blob| read_preview(&key, read.frame, saved_preview(blob)?));
                    let preview = preview.map(|preview| named(d, preview));
                    Arc::make_mut(&mut d.placed_reads.files).insert(key.clone(), preview.clone());
                    let Some(preview) = preview else { continue };
                    read = preview;
                }
                // Named already, so added under the names they have.
                add_resources(d, &read.named_resources(&key), &key, "");
                Arc::make_mut(&mut d.placed_reads.named).insert(key, read);
            }
        }
        out
    }

    /// The effective reads selected for files nested under `key` in the mounted resources.
    /// Each nesting level adds a resource prefix, and each parent's key ends with a slash.
    /// Explicit entries in `files` take precedence, including missing reads at the limits.
    pub fn nested_resource_reads(&self, key: &str) -> impl Iterator<Item = (&str, Option<Arc<ReadDocument>>)> {
        let mut nested_prefix = self.mounted_prefix(key);
        (nesting(key)..MAX_DEPTH).flat_map(move |_| {
            let keys: BTreeSet<&String> = self
                .placed_reads
                .named
                .range(nested_prefix.clone()..)
                .map(|(k, _)| k)
                .take_while(|k| k.starts_with(&nested_prefix))
                .chain(self.placed_reads.files.range(nested_prefix.clone()..).map(|(k, _)| k).take_while(|k| k.starts_with(&nested_prefix)))
                .collect();
            nested_prefix.insert_str(0, RESOURCE_PREFIX);
            keys.into_iter().map(move |k| {
                let read = self.placed_reads.files.get(k).cloned().unwrap_or_else(|| self.placed_reads.named.get(k).cloned());
                (k.as_str(), read)
            })
        })
    }

    /// Prepare artwork for bitmap print warning inspection. The returned flag indicates that
    /// inspection reached its cumulative nested placement limit. Bitmap drawing reads directly.
    pub fn with_bitmap_placed_art(&self) -> (Cow<'_, Document>, bool) {
        const MAX_BITMAP_INSPECTION_PLACEMENTS: usize = 4096;
        self.collect_placed_art(None, Some(MAX_BITMAP_INSPECTION_PLACEMENTS), false, None)
    }

    /// With `keys`, the placed documents in the layers that have another key are left out.
    fn collect_placed_art(
        &self,
        nested_read_limit: Option<usize>,
        nested_inspection_limit: Option<usize>,
        editable: bool,
        keys: Option<&HashSet<String>>,
    ) -> (Cow<'_, Document>, bool) {
        let mut placements = Vec::new();
        let mut seen = BTreeSet::new();
        // The layers are the first roots.
        for (i, root) in roots(self).enumerate() {
            let wanted = keys.filter(|_| i < self.layers.len());
            walk_all(root, &mut |n| {
                if let NodeKind::PlacedDocument(p) = &n.kind
                    && wanted.is_none_or(|keys| keys.contains(&p.key))
                    && seen.insert(p.key.clone())
                {
                    placements.push(PlacedDocument::clone(p));
                }
            });
        }
        if let Some(dependencies) = self.placed_reads.dependencies() {
            let art: Vec<_> = roots(self).map(Arc::as_ref).collect();
            placements.extend(dependencies(self, &art).into_iter().filter(|p| seen.insert(p.key.clone())));
        }
        if placements.is_empty() {
            return (Cow::Borrowed(self), false);
        }
        let mut d = self.clone();
        let placements = placements.into_iter().map(|p| (p, None));
        let incomplete = d.mount_placements(placements, None, nested_read_limit, nested_inspection_limit, editable);
        // Keep the reads recently used for callers that still expand through the global cache.
        {
            let mut cache = cache();
            for e in d.placed_reads.files.values().flatten() {
                cache.get(&e.key, e.preview, &e.bytes, None);
            }
        }
        // Drawing never uses the editable art.
        if !editable {
            PREPARED.with_borrow_mut(|reads| {
                if let Some(reads) = reads {
                    let files = &d.placed_reads.files;
                    reads.collected = Some(if files.values().flatten().any(|read| read.replaced.is_some()) {
                        Arc::new(files.iter().map(|(key, read)| (key.clone(), read.as_ref().map(ReadDocument::without_replacement))).collect())
                    } else {
                        files.clone()
                    });
                }
            });
        }
        (Cow::Owned(d), incomplete)
    }

    /// Tell the swatches of placed files apart from this document's own, as it holds them now, in
    /// the art and resources mounted from here on ([`PlacedSwatchLinks`]): effects and envelopes
    /// replace a placed document with its art, which no longer tells whose swatches its colors name.
    /// The files' own definitions are in [`Self::private_placed_swatches`].
    pub fn separate_placed_swatches(&mut self) {
        let mut own = BTreeMap::new();
        for w in self.swatches_iter().chain(std::iter::once(registration())) {
            own.entry(w.name.clone()).or_insert_with(|| w.clone());
        }
        self.placed_reads.own_swatches = Some(Arc::new(own));
    }

    /// [`Self::separate_placed_swatches`] with the files' own definitions also of the swatches that this
    /// document defines differently, whose links are dropped otherwise: for art that is told of the
    /// inks it loses.
    pub fn separate_all_placed_swatches(&mut self) {
        self.separate_placed_swatches();
        self.placed_reads.keeps_conflicts = true;
    }

    /// Whether [`Self::separate_all_placed_swatches`] was asked for.
    pub fn separates_all_placed_swatches(&self) -> bool {
        self.placed_reads.keeps_conflicts
    }

    /// Whether the name of a swatch of this document starts with `start`. Once
    /// [`Self::separate_placed_swatches`] tells them apart, the swatches of mounted files do not count.
    fn own_swatch_starts_with(&self, start: &str) -> bool {
        match &self.placed_reads.own_swatches {
            Some(own) => own.range::<str, _>((Bound::Included(start), Bound::Unbounded)).next().is_some_and(|(name, _)| name.starts_with(start)),
            None => self.swatches_iter().any(|w| w.name.starts_with(start)),
        }
    }

    /// The swatches that only mounted files define, by the private names their art links to. Each
    /// keeps the name it has in its file. The document's swatch table also holds these definitions
    /// under their private names.
    pub fn private_placed_swatches(&self) -> &BTreeMap<String, Swatch> {
        &self.placed_reads.private_swatches
    }

    /// Mount the export resources of these placements, including nested resources. The file
    /// blobs must already be in this document's images. Each starting key is mounted once.
    pub fn mount_placed_resources(&mut self, placements: impl IntoIterator<Item = PlacedDocument>) {
        self.mount_placements(placements.into_iter().map(|p| (p, None)), None, Some(MAX_PLACED_READS), None, false);
    }

    /// Mount private names for placements from a prepared source without making new cache entries. When
    /// this document is prepared again ([`Self::with_placed_art`]), their files are read by the keys that
    /// they have in the source, and those placed in them count once for all their names.
    pub fn mount_placed_aliases(&mut self, source: &Document, aliases: impl IntoIterator<Item = (String, PlacedDocument)>) {
        let placements = aliases
            .into_iter()
            .filter_map(|(original, p)| {
                self.images.insert(p.key.clone(), source.images.get(&original)?.clone());
                Some((p, Some(original)))
            })
            .collect::<Vec<_>>();
        self.mount_placements(placements, Some(source), None, None, false);
    }

    fn mount_placements(
        &mut self,
        placements: impl IntoIterator<Item = (PlacedDocument, Option<String>)>,
        source: Option<&Document>,
        nested_read_limit: Option<usize>,
        nested_inspection_limit: Option<usize>,
        editable: bool,
    ) -> bool {
        let mut seen = BTreeSet::new();
        let mut queue: Vec<_> = placements.into_iter().filter(|(p, _)| seen.insert(p.key.clone())).map(|(p, original)| (p, original, 0)).collect();
        // The last ones are mounted first. Private names come after all others, so that the files placed in
        // theirs take nothing of the read budget from those of the other placements.
        queue.sort_by_key(|(p, ..)| !self.placed_reads.alias_of.contains_key(&p.key));
        // Top-level placements are distinct by key. The read budget counts nested reads only.
        let mut reads = NestedReads { limit: nested_read_limit, ..Default::default() };
        let mut nested_placements = 0;
        let mut incomplete = false;
        // For each placement with a private name, the keys in `source` and here of its file and of
        // the files placed in it.
        let mut aliases = vec![];
        let taken = self.placed_names();
        while let Some((p, original, depth)) = queue.pop() {
            let Some(blob) = self.images.get(&p.key).cloned() else { continue };
            // Mounted already, and its art and resources changed since, or art given to it.
            let changed = |d: &Self| d.placed_reads.own_names.contains(&p.key) || d.mounted_placement(&p).is_some_and(|read| read.replaced.is_some());
            if source.is_none() && changed(self) {
                continue;
            }
            // A private name that was mounted here before is still one for the same file.
            let known = self.placed_reads.alias_of.get(&p.key).filter(|_| source.is_none());
            let original = known.cloned().or(original);
            let original_namespace =
                original.as_deref().map(|key| source.map_or_else(|| self.mounted_prefix(key), |source| source.mounted_prefix(key)));
            let (read, limited) = if let (Some(source), Some(original)) = (source, &original) {
                let read = source.placed_reads.files.get(original).and_then(Option::as_ref);
                // Replaced art has the names of the original key.
                let read = read.map(ReadDocument::without_replacement);
                let limited =
                    original_namespace.as_ref().is_some_and(|prefix| source.placed_preview_read_limit.contains(&format!("{prefix}preview")));
                (read, limited)
            } else {
                self.read_to_mount(&p, original.as_deref(), &blob, depth, &mut reads)
            };
            if let Some(original) = &original {
                // The name in the source can be a private one itself.
                let read_by = source.and_then(|source| source.placed_reads.alias_of.get(original)).unwrap_or(original);
                Arc::make_mut(&mut self.placed_reads.alias_of).insert(p.key.clone(), read_by.clone());
            }
            // The swatch links go in the art that is mounted.
            let read = if editable { read.map(ReadDocument::editable) } else { read };
            let own = self.placed_reads.own_swatches.clone();
            let links = read.as_ref().and_then(|e| self.links_for_mounting(e, &p.key, own.as_deref(), editable));
            let read = match (read, &links) {
                (Some(e), Some(links)) if own.is_none() => Some(relinked_designs(relinked(e, links), links)),
                (Some(e), Some(links)) => Some(relinked(e, links)),
                (read, _) => read,
            };
            // A file mounted again, or with resources added already, keeps the names it has.
            let read = read.map(|e| {
                let mounted = self.placed_reads.files.get(&p.key).map_or_else(|| self.placed_reads.named.get(&p.key), Option::as_ref);
                let names = mounted.map_or_else(|| self.free_prefix(&p.key, &e.doc, &taken), |mounted| mounted.resource_prefix(&p.key));
                e.under(&p.key, &names)
            });
            let before = Arc::make_mut(&mut self.placed_reads.files).insert(p.key.clone(), read.clone());
            if !self.placed_reads.baked.is_empty()
                && before.is_some_and(|before| match (before, read.as_ref()) {
                    (Some(a), Some(b)) => !a.shows_as(b),
                    (None, None) => false,
                    _ => true,
                })
            {
                // The baked art of the files that this one is placed in can hold its old art. An alias takes
                // the baked art of its original in the source, which is up to date.
                let mut key = p.key.as_str();
                loop {
                    if self.placed_reads.baked.contains_key(key) {
                        Arc::make_mut(&mut self.placed_reads.baked).remove(key);
                    }
                    if source.is_some() {
                        break;
                    }
                    let Some(parent) = self.placed_reads.parent_key(key) else {
                        break;
                    };
                    key = parent;
                }
            }
            let Some(e) = read else {
                if limited {
                    self.placed_preview_read_limit.insert(format!("{}preview", prefix(&p.key)));
                }
                continue;
            };
            let namespace = e.resource_prefix(&p.key);
            // The files placed in one follow it in the queue, before the next placement at depth 0.
            note_alias(&mut aliases, depth, original, &p.key);
            let held = self.swatches.len();
            add_resources(self, &e.doc, &p.key, &namespace);
            if let Some(links) = links {
                relink_resources(self, &namespace, &links);
                if own.is_none() {
                    for w in self.swatches.iter_mut().skip(held) {
                        links.relink_paint(&mut w.paint);
                    }
                }
                let private = links.private_swatches(&e.doc);
                // Mounting a file again replaces the definitions it gave before.
                self.swatches.retain(|w| !private.contains_key(&w.name));
                self.swatches.extend(private.iter().map(|(name, w)| Swatch { name: name.clone(), ..w.clone() }));
                Arc::make_mut(&mut self.placed_reads.private_swatches).extend(private);
                Arc::make_mut(&mut self.placed_reads.swatch_links).insert(p.key.clone(), Arc::new(links));
            }
            if limited && e.preview {
                self.placed_preview_read_limit.insert(format!("{namespace}preview"));
            }
            // Continue mounting exposed previews after the full-read budget is exhausted.
            if incomplete {
                continue;
            }
            let inner: Vec<_> = std::iter::once(e.art.as_ref()).chain(roots(&e.doc).map(Arc::as_ref)).collect();
            let mut enqueue = |q: &PlacedDocument| {
                if incomplete {
                    return;
                }
                let key = format!("{namespace}{}", q.key);
                if seen.contains(&key) {
                    return;
                }
                if nested_inspection_limit.is_some_and(|limit| nested_placements >= limit) {
                    incomplete = true;
                    return;
                }
                seen.insert(key.clone());
                let original = original_namespace.as_ref().map(|prefix| format!("{prefix}{}", q.key));
                queue.push((PlacedDocument { key, ..q.clone() }, original, depth + 1));
                nested_placements += 1;
            };
            for root in &inner {
                walk_all(root, &mut |n| {
                    if let NodeKind::PlacedDocument(q) = &n.kind {
                        enqueue(q);
                    }
                });
            }
            if let Some(dependencies) = self.placed_reads.dependencies() {
                for q in dependencies(&e.doc, &inner) {
                    enqueue(&q);
                }
            }
        }
        if let Some(source) = source {
            aliases.iter().for_each(|files| self.bake_aliases(source, files));
        }
        incomplete
    }

    /// The read that [`Self::mount_placements`] mounts for `p`, whose file `blob` holds, without a source
    /// document, and whether a limit kept it to the saved preview. `depth`: how many files `p` is placed
    /// in.
    ///
    /// With `original`, the key of `p` is a private name for the file of that key. The file is then read by
    /// `original`, as the cache and the reads of an output document ([`Self::keep_placed_read`]) know no
    /// private name.
    fn read_to_mount(
        &self,
        p: &PlacedDocument,
        original: Option<&str>,
        blob: &ImageBlob,
        depth: usize,
        reads: &mut NestedReads,
    ) -> (Option<Arc<ReadDocument>>, bool) {
        let renamed = original.map(|key| PlacedDocument { key: key.to_owned(), ..p.clone() });
        let file = renamed.as_ref().unwrap_or(p);
        // A private name keeps a nested file that it shows when this pass does not come to the original.
        let shown = original.and_then(|_| self.mounted_placement(p)).is_some_and(|read| !read.is_preview());
        let read_full = depth < MAX_DEPTH && (depth == 0 || reads.admits(&file.key, shown));
        let full = if read_full { full_bytes(file, blob) } else { None };
        let read = full.and_then(|b| read(file, &b)).or_else(|| {
            // A read cached for another caller must not replace the preview when the file
            // was refused or the budget prevented a read. None is found by a private name.
            if original.is_none() {
                cache().remove(&file.key, false);
            }
            read_saved_preview(file, blob)
        });
        (read, !read_full)
    }

    /// How the colors of `read`, mounted under `key`, link to swatches here. `own`: the document's own
    /// swatches, once [`Self::separate_placed_swatches`] tells them apart. `editable`: the art is for a
    /// copy that keeps it. `None` when the links stay as they are.
    fn links_for_mounting(
        &self,
        read: &ReadDocument,
        key: &str,
        own: Option<&BTreeMap<String, Swatch>>,
        editable: bool,
    ) -> Option<PlacedSwatchLinks> {
        if let Some(own) = own {
            let conflicts = self.placed_reads.keeps_conflicts;
            let agrees = |w: &Swatch| own.get(&w.name).map(|own| own == w).filter(|same| *same || !conflicts);
            return Some(PlacedSwatchLinks::new(&read.doc, key, self, true, agrees));
        }
        if !editable {
            return None;
        }
        // An editable copy keeps the art as the document's own, so its links name the document's
        // swatches from then on. Those that the files before this one added count.
        let mut links = PlacedSwatchLinks::new(&read.doc, key, self, false, |w| self.swatch(&w.name).map(|held| held == w));
        links.share_relinked(&read.doc, self);
        links.changes().then_some(links)
    }

    /// [`Self::bake_alias`] for a file and the files placed in it, once all of them are mounted here:
    /// `files` has the key of each in `source` and here. The resources of each file can have a number
    /// in their names ([`Self::free_prefix`]) in one of the two documents and none, or another, in the
    /// other one.
    fn bake_aliases(&mut self, source: &Document, files: &[(String, String)]) {
        if source.placed_reads.baked.is_empty() {
            return;
        }
        let keys: HashMap<&str, &str> = files.iter().map(|(original, key)| (original.as_str(), key.as_str())).collect();
        let mut starts = HashMap::new();
        for (original, key) in files {
            let (from, to) = (source.mounted_prefix(original), self.mounted_prefix(key));
            // The copies of symbols without 9-slice guides have names of their own.
            starts.insert(unsliced_name(&from, ""), unsliced_name(&to, ""));
            starts.insert(from, to);
        }
        let renamed = |name: &str, resource: Resource| {
            if resource == Resource::BrushOwner {
                return keys.get(name).map(|key| (*key).to_owned());
            }
            // A file placed in another is under the names of both: the longer start is its own.
            name.rmatch_indices('/').find_map(|(at, _)| Some(format!("{}{}", starts.get(&name[..=at])?, &name[at + 1..])))
        };
        for (original, key) in files {
            self.bake_alias(source, original, key, &renamed);
        }
    }

    /// Shows what baking made of the art of the file that `source` mounts under `original`
    /// ([`Self::bake_placed_art`]) for the same file mounted here under `key`, with the names that
    /// `renamed` gives the resources of the file and of those placed in it here. The images that baking
    /// made come with it from `source`, whose pixels this document may have changed under their own keys.
    /// What baking made of art that [`Self::set_placed_art`] gave stays with `source`.
    fn bake_alias(&mut self, source: &Document, original: &str, key: &str, renamed: &dyn Fn(&str, Resource) -> Option<String>) {
        let replaced = |read: &Arc<ReadDocument>| read.replaced.is_some();
        if source.placed_reads.files.get(original).and_then(Option::as_ref).is_some_and(replaced) {
            return;
        }
        let Some(baked) = source.placed_reads.baked.get(original) else { return };
        let mut art = (*baked.art).clone();
        map_resources(&mut art, &mut |name, resource| {
            if let Some(renamed) = renamed(name, resource) {
                *name = renamed;
            } else if resource == Resource::Image
                && let Some(blob) = source.images.get(name)
            {
                *name = format!("{RESOURCE_PREFIX}{key}.baked/{name}");
                Arc::make_mut(&mut self.placed_reads.mounted).images.insert(name.clone());
                self.images.insert(name.clone(), blob.clone());
            }
        });
        self.bake_placed_art(key, art);
    }

    /// Make the placed documents of `key` show `art`, in the coordinates of the file `read` holds,
    /// instead of the file's own art; nothing without either. The art names this document's
    /// resources, which `resources` holds too, and is given without renaming them. For a document
    /// without art mounted by [`Self::mount_placed_resources`]. Call [`Self::add_unsliced_copies`]
    /// first, for placements that scale.
    pub fn give_placed_art(&mut self, key: String, art: Option<(&ReadDocument, Node)>, resources: &Arc<Document>) {
        let given = |(read, art): (&ReadDocument, Node)| {
            Arc::new(ReadDocument { art: Arc::new(art), doc: resources.clone(), linked: None, mounted_under: None, replaced: None, ..read.clone() })
        };
        let read = art.map(given);
        Arc::make_mut(&mut self.placed_reads.own_names).insert(key.clone());
        Arc::make_mut(&mut self.placed_reads.files).insert(key, read);
    }

    /// Give each symbol with 9-slice guides, and each that shows one of them, a copy without guides
    /// under a free name ([`Self::unsliced_copy`]), for the art of [`Self::give_placed_art`] that a
    /// placement scales ([`show_unsliced`]). Type that shows a copy inline gives it the size of the
    /// symbol with its guides.
    pub fn add_unsliced_copies(&mut self) {
        let src = self.clone();
        let sliced = src.symbols_with_slices();
        let sizes = InlineSizes::new(&src);
        let had = self.symbols.len();
        let mut names = VariantLookup::default();
        for s in src.symbols.iter().filter(|s| sliced.contains(s.name.as_str()) && src.unsliced_copy(&s.name).is_none()) {
            let name = names.unique_name(self, &s.name);
            self.set_unsliced_copy(&s.name, &name);
            self.copy_symbol_natural_size(&src, &s.name, &name);
            self.keep_inline_size(&sizes, &s.name, &name);
            self.symbols.push(Symbol { name, ..s.clone() });
            names.added(self);
        }
        let copies = self.placed_reads.unsliced_copies.clone();
        for s in self.symbols.iter_mut().skip(had) {
            point_at_unsliced(Arc::make_mut(&mut s.art), &HashSet::new(), "", Some(&copies));
        }
    }

    /// What the names of the resources of the art that the placed documents of `key` show start
    /// with in this prepared document.
    pub fn placed_prefix(&self, key: &str) -> String {
        if self.placed_reads.own_names.contains(key) { String::new() } else { self.mounted_prefix(key) }
    }

    /// What the names of the resources added for the placed documents of `key` start with, those
    /// that [`Self::with_read_resources`] added too.
    fn mounted_prefix(&self, key: &str) -> String {
        let read = match self.placed_reads.files.get(key) {
            Some(read) => read.as_ref(),
            None => self.placed_reads.named.get(key),
        };
        read.map_or_else(|| prefix(key), |read| read.resource_prefix(key))
    }

    /// [`Self::placed_prefix`] of the art that `read` gives the placed documents of `key`, which this
    /// document need not have mounted: what the names would then start with.
    pub fn placed_prefix_of(&self, key: &str, read: &ReadDocument) -> String {
        self.known_prefix(key)
            .unwrap_or_else(|| if self.has_names_under(key) { self.free_prefix(key, &read.doc, &self.placed_names()) } else { prefix(key) })
    }

    /// Does the name of a symbol, pattern or image start as those of a file placed under `key` do? When
    /// none does, [`Self::free_prefix`] is [`prefix`].
    fn has_names_under(&self, key: &str) -> bool {
        let start = format!("{RESOURCE_PREFIX}{key}");
        let mut names = self.symbols.iter().map(|s| &s.name).chain(self.patterns.iter().map(|p| &p.name));
        let from = (Bound::Included(start.as_str()), Bound::Unbounded);
        self.images.range::<str, _>(from).next().is_some_and(|(k, _)| k.starts_with(&start)) || names.any(|name| name.starts_with(&start))
    }

    /// [`Self::placed_prefix`] of placed documents of `key` that this document or the output document
    /// being drawn on this thread has prepared. `None` for others.
    fn known_prefix(&self, key: &str) -> Option<String> {
        let prepared = self.prepared_placement(key) || self.placed_reads.named.contains_key(key);
        if prepared { Some(self.placed_prefix(key)) } else { collected_prefix(key) }
    }

    /// [`Self::placed_prefix_of`] of the read whose art the placed documents of `key` show here
    /// ([`PlacedDocument::art_read`]).
    pub fn shown_prefix(&self, key: &str, placement: Option<&PlacedDocument>) -> String {
        if let Some(prefix) = self.known_prefix(key) {
            return prefix;
        }
        // Without such names, the read is not needed.
        if !self.has_names_under(key) {
            return prefix(key);
        }
        self.shown_read(key, placement).0.map_or_else(|| prefix(key), |read| self.free_prefix(key, &read.doc, &self.placed_names()))
    }

    /// The names of the symbols and patterns that start with [`RESOURCE_PREFIX`].
    fn placed_names(&self) -> BTreeSet<String> {
        let names = self.symbols.iter().map(|s| &s.name).chain(self.patterns.iter().map(|p| &p.name));
        names.filter(|name| name.starts_with(RESOURCE_PREFIX)).cloned().collect()
    }

    /// What the names of the resources of `file`, placed under `key`, start with once this document
    /// mounts them: `placed:<key>/`, or `placed:<key>~2/` and so on when `names` (as
    /// [`Self::placed_names`] gives them) or an image is there already. An image that is the same in
    /// `file` does not count. A number that makes the key of another placed document is passed over.
    fn free_prefix(&self, key: &str, file: &Document, names: &BTreeSet<String>) -> String {
        let named =
            |start: &str| names.range::<str, _>((Bound::Included(start), Bound::Unbounded)).next().is_some_and(|name| name.starts_with(start));
        let free = |start: &String| {
            let from = (Bound::Included(start.as_str()), Bound::Unbounded);
            let mut images = self.images.range::<str, _>(from).map_while(|(k, blob)| Some((k.strip_prefix(start.as_str())?, blob)));
            // The copies of symbols without 9-slice guides have names of their own.
            !named(start) && !named(&unsliced_name(start, "")) && images.all(|(k, blob)| file.images.get(k) == Some(blob))
        };
        let numbered = (2usize..).map(|n| format!("{key}~{n}")).filter(|key| !self.images.contains_key(key));
        // Each number passed over is that of a name or an image, so one is free.
        std::iter::once(key.to_owned()).chain(numbered).map(|key| prefix(&key)).find(free).unwrap_or_else(|| prefix(key))
    }

    /// Whether swatch `w` is the document's own, as it was when [`Self::separate_placed_swatches`] told
    /// its swatches from those of the files that are mounted here. Every swatch is, before that.
    pub fn is_own_swatch(&self, w: &Swatch) -> bool {
        self.placed_reads.own_swatches.as_ref().is_none_or(|own| own.get(&w.name) == Some(w))
    }

    /// Maps mounted images to their spot plate renames. Plates follow private swatch names or take an
    /// unused name to print in process inks when their swatch link is dropped.
    pub fn private_image_plates(&self, images: &BTreeSet<String>) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        for (key, links) in self.placed_reads.swatch_links.iter() {
            let start = self.mounted_prefix(key);
            for image in images.range(start.clone()..).take_while(|image| image.starts_with(&start)) {
                let Some(blob) = self.images.get(image) else { continue };
                let private = |(plate, _): (String, [f32; 4])| {
                    let mut link = Some(plate.clone());
                    links.relink(&mut link);
                    if link.is_none() && self.swatch(&plate).is_some() {
                        link = Some(self.free_swatch_name(&format!("{start}plate/{plate}")));
                    }
                    link.filter(|name| *name != plate).map(|name| (plate, name))
                };
                let names: BTreeMap<String, String> = blob.spot_plates().into_iter().filter_map(private).collect();
                if !names.is_empty() {
                    out.insert(image.clone(), names);
                }
            }
        }
        out
    }

    /// The read retained by this prepared document for the placement.
    pub fn mounted_placement(&self, p: &PlacedDocument) -> Option<&Arc<ReadDocument>> {
        self.placed_reads.files.get(&p.key)?.as_ref()
    }

    /// The art of the file this prepared document read under `key`, and what the names that art
    /// uses start with in this document.
    pub(crate) fn mounted_art(&self, key: &str) -> Option<(&Arc<Node>, String)> {
        let read = self.placed_reads.files.get(key)?.as_ref()?;
        Some(read.replaced_art().map_or_else(|| (&read.art, self.placed_prefix(key)), |art| (art, String::new())))
    }

    /// The art of each file this prepared document read, by placement key, nested files included. Its
    /// images, symbols and patterns are this document's, under the names they were mounted with.
    pub fn placed_art(&self) -> Vec<(String, Arc<Node>)> {
        self.placed_art_where(|_| true)
    }

    fn placed_art_where(&self, mut include: impl FnMut(&str) -> bool) -> Vec<(String, Arc<Node>)> {
        let keys = self.placed_reads.files.keys().filter(|key| include(key));
        keys.filter_map(|key| Some((key.clone(), self.placed_art_of(key)?))).collect()
    }

    /// [`Self::placed_art`] of the file placed under `key`; `None` when it was not read.
    pub fn placed_art_of(&self, key: &str) -> Option<Arc<Node>> {
        let read = self.placed_reads.files.get(key)?.as_ref()?;
        if let Some(baked) = self.baked_placed_art(key) {
            return Some(baked.clone());
        }
        // Art that was set has its names already, so it is shared unless its text takes the file's fonts.
        if let Some(art) = read.replaced_art()
            && !keeps_placed_composite_fonts(&read.doc)
        {
            return Some(art.clone());
        }
        let scoped = self.placed_reads.brush_dependencies.is_some();
        Some(Arc::new(read.named_art(&self.placed_prefix(key), brush_names(Some(self), key, scoped))))
    }

    /// [`Self::placed_art`] of the files that the layers show, in the art of symbols, patterns and
    /// other files too. The files in the art of brushes and opacity masks are left out.
    pub fn used_placed_art(&self) -> Vec<(String, Arc<Node>)> {
        self.used_placed_art_with_brushes(|_, _| vec![])
    }

    /// [`Self::used_placed_art`], with the files in the art of the brushes that strokes draw with.
    /// `brush_art` gives the art of the brush a stroke names, its resources named as this document
    /// has them: the first name is the key of the placed file whose brush it is, `None` for a brush
    /// of this document.
    pub fn used_placed_art_with_brushes<'a>(&'a self, brush_art: impl Fn(Option<&str>, &str) -> Vec<&'a Node>) -> Vec<(String, Arc<Node>)> {
        if self.placed_reads.files.is_empty() {
            return vec![];
        }
        let named = |file: Option<&str>, _: &Node, stroke: &crate::StrokeLayer| {
            let art = stroke.brush.as_deref().map_or_else(Vec::new, |name| brush_art(file, name));
            art.into_iter().map(Cow::Borrowed).collect::<Vec<_>>()
        };
        let used = self.used_placements(false, named, |_| false);
        self.placed_art_where(|key| used.contains(key))
    }

    /// Show `art`, a changed copy of the art that [`Self::placed_art`] gives for `key`, wherever this
    /// document shows that file, also once the document is prepared again. Mounts of the file elsewhere
    /// keep their art, and so do the private names that [`Self::mount_placed_aliases`] mounts from this
    /// document. The files that this one is placed in show their own art as this document names it, so
    /// that drawing and measuring them find `art` here and not in the file they were read from. Their
    /// brushed strokes keep the brushes of their own file, by the names here that
    /// [`Self::set_carried_brushes`] gave when it did. What [`Self::bake_placed_art`] made of the
    /// file gives way to this art, and so does what it made of the files that this one is placed in,
    /// unless that still shows this file at each of its places and no definition of that file places it.
    pub fn set_placed_art(&mut self, key: &str, art: Arc<Node>) {
        self.copy_placed_art(key, key, art);
        let mut baked = vec![];
        self.name_art_around(key, &mut baked);
        self.drop_baked(key);
        if !baked.is_empty() {
            Arc::make_mut(&mut self.placed_reads.baked).extend(baked);
        }
    }

    /// Give the files that the one mounted under `key` is placed in, at every level, their own art as
    /// this document names it. Adds to `baked` what baking made of each, where that still shows the
    /// file at each of its places.
    fn name_art_around(&mut self, key: &str, baked: &mut Vec<(String, BakedArt)>) {
        for (outer, art, made) in self.art_around(key) {
            if let Some(art) = art {
                self.copy_placed_art(&outer, &outer, art);
            }
            self.name_art_around(&outer, baked);
            baked.extend(made.map(|made| (outer, made)));
        }
    }

    /// The files that the one mounted under `key` is placed in. With each, the art of the file as this
    /// document names it, unless it has other art, which names `key` already. And what baking made of
    /// it, where that still shows `key` at each place that the file's own art has for it.
    fn art_around(&self, key: &str) -> Vec<ArtAround> {
        // The key of a nested file is that of the file around it with a prefix, a slash and its own.
        // Both can have slashes of their own, and the file around it holds an image under the last.
        let Some(nested) = key.strip_prefix(RESOURCE_PREFIX) else { return vec![] };
        let mut around = vec![];
        for (at, _) in nested.match_indices('/') {
            let (outer, inner) = (self.placed_reads.file_key(&nested[..at]), &nested[at + 1..]);
            let Some(Some(read)) = self.placed_reads.files.get(outer) else { continue };
            if !read.doc.images.contains_key(inner) {
                continue;
            }
            let baked = self.placed_reads.baked.get(outer).filter(|baked| baked.keeps(key)).cloned();
            let art = read.replaced.is_none().then(|| {
                let scoped = self.placed_reads.carried.is_none() || self.placed_reads.brush_dependencies.is_some();
                Arc::new(read.named_art(&read.resource_prefix(outer), brush_names(Some(self), outer, scoped)))
            });
            around.push((outer.to_owned(), art, baked));
        }
        around
    }

    /// The art that [`Self::set_placed_art`] and [`Self::copy_placed_art`] gave files, by key.
    pub fn replaced_placed_art(&self) -> Vec<(String, Arc<Node>)> {
        let files = self.placed_reads.files.iter();
        files.filter_map(|(key, read)| Some((key.clone(), read.as_ref()?.replaced_art()?.clone()))).collect()
    }

    /// Show `art`, as [`Self::set_placed_art`] does, where this document places the file of `key` under
    /// the key `copy`, which nothing else has.
    pub fn copy_placed_art(&mut self, key: &str, copy: &str, art: Arc<Node>) {
        let Some(Some(read)) = self.placed_reads.files.get(key) else { return };
        let names = read.replaced.as_ref().map_or_else(|| Arc::from(key), |(_, names)| names.clone());
        let read = Arc::new(ReadDocument { replaced: Some((art, names)), ..(**read).clone() });
        Arc::make_mut(&mut self.placed_reads.files).insert(copy.to_owned(), Some(read));
        if copy != key
            && let Some(blob) = self.images.get(key).cloned()
        {
            self.images.insert(copy.to_owned(), blob);
        }
    }

    /// Whether [`Self::replaced_placed_art`] gives the same files the same art in `other`, by identity.
    pub(crate) fn same_replaced_placed_art(&self, other: &Self) -> bool {
        fn replaced(d: &Document) -> impl Iterator<Item = (&String, *const Node)> {
            d.placed_reads.files.iter().filter_map(|(key, read)| Some((key, Arc::as_ptr(read.as_ref()?.replaced_art()?))))
        }
        Arc::ptr_eq(&self.placed_reads.files, &other.placed_reads.files) || replaced(self).eq(replaced(other))
    }

    /// Apply `f` to the art of `files`, as [`Self::used_placed_art`] or
    /// [`Self::used_placed_art_with_brushes`] gives it, and store the result, also when it is the same.
    pub fn change_placed_art(&mut self, files: Vec<(String, Arc<Node>)>, mut f: impl FnMut(&Self, &mut Arc<Node>)) {
        for (key, mut art) in files {
            f(self, &mut art);
            self.set_placed_art(&key, art);
        }
    }

    /// The art of the file mounted under `key` in the file's coordinates, its resources named as this
    /// document has them: what [`Self::bake_placed_art`] set, else the art of the file.
    pub fn placed_file_art(&self, key: &str) -> Option<Node> {
        // Baked art is kept only for a file that is mounted.
        self.baked_placed_art(key).map(|art| (**art).clone()).or_else(|| self.placed_source_art(key))
    }

    /// [`Self::placed_file_art`] as the file has it, without what [`Self::bake_placed_art`] set.
    pub fn placed_source_art(&self, key: &str) -> Option<Node> {
        let (read, scoped_brushes) = self.placed_reads.get(key)?;
        Some(read.as_ref()?.named_art(&self.placed_prefix(key), brush_names(Some(self), key, scoped_brushes || names_brush_owners())))
    }

    /// Forgets what baking made of the art of the file mounted under `key`, and of the files that it is
    /// placed in, whose baked art can hold its old art.
    fn drop_baked(&mut self, mut key: &str) {
        while !self.placed_reads.baked.is_empty() {
            if self.placed_reads.baked.contains_key(key) {
                Arc::make_mut(&mut self.placed_reads.baked).remove(key);
            }
            let Some(parent) = self.placed_reads.parent_key(key) else { return };
            key = parent;
        }
    }

    /// What [`Self::bake_placed_art`] set for the file mounted under `key`. `None` where brushed strokes
    /// are to name their files ([`BrushOwners`]) and those of the baked art do not, because it was baked
    /// before [`Self::scope_placed_brushes`], and where a [`SourceArt`] of this thread hides it.
    pub fn baked_placed_art(&self, key: &str) -> Option<&Arc<Node>> {
        self.baked(key).map(|baked| &baked.art)
    }

    /// [`Node::count`] of [`Self::baked_placed_art`], counted once when it was set.
    pub fn baked_placed_count(&self, key: &str) -> Option<usize> {
        self.baked(key).map(|baked| baked.count)
    }

    fn baked(&self, key: &str) -> Option<&BakedArt> {
        let named = self.placed_reads.brush_dependencies.is_some() || !names_brush_owners();
        self.placed_reads.baked.get(key).filter(|baked| named && MOST_BAKED.get().is_some_and(|limit| baked.count <= limit))
    }

    /// The keys of the files that this prepared document read whose art `holds` is true for: the art that
    /// the document shows for them, as [`Self::placed_file_art`] gives it, but with the names that the
    /// resources have in the file where nothing changed that art.
    pub fn placed_files_where(&self, mut holds: impl FnMut(&Node) -> bool) -> Vec<String> {
        let read = self.placed_reads.files.iter().filter_map(|(key, read)| Some((key, read.as_ref()?)));
        read.filter(|(key, read)| holds(self.baked_placed_art(key).unwrap_or_else(|| read.shown_art()))).map(|(key, _)| key.clone()).collect()
    }

    /// The files that this prepared document read.
    pub fn mounted_files(&self) -> impl Iterator<Item = &Arc<ReadDocument>> {
        self.placed_reads.files.values().flatten()
    }

    /// Show `art`, made from [`Self::placed_file_art`], in place of the art of the file mounted under
    /// `key` wherever this document or a writer expands a placed document with that key. The canvas
    /// draws the file itself. Mounting another read of the file under `key` drops `art`.
    pub fn bake_placed_art(&mut self, key: &str, art: Node) {
        if let Some(Some(read)) = self.placed_reads.files.get(key) {
            let baked = BakedArt::new(art, read, key);
            Arc::make_mut(&mut self.placed_reads.baked).insert(key.to_owned(), baked);
        }
    }

    /// Whether placement preparation visited this key, even if the file could not be read.
    pub fn prepared_placement(&self, key: &str) -> bool {
        self.placed_reads.files.contains_key(key)
    }

    /// Source documents of the mounted placement namespaces.
    pub fn placed_resource_documents(&self) -> impl Iterator<Item = (&str, &Document)> {
        let scoped = self.placed_reads.brush_dependencies.is_some().then_some(&self.placed_reads.files);
        scoped.into_iter().flat_map(|files| files.iter()).filter_map(|(key, read)| Some((key.as_str(), read.as_ref()?.doc.as_ref())))
    }

    /// Placements in this document and its mounted parents, indexed by art identity.
    fn read_placements(&self) -> Arc<ReadPlacements> {
        READ_PLACEMENTS.with_borrow_mut(|cached| {
            if let Some(index) = cached
                && index.roots.len() == roots(self).count()
                && index.roots.iter().zip(roots(self)).all(|(a, b)| Weak::ptr_eq(a, &Arc::downgrade(b)))
                && Weak::ptr_eq(&index.named, &Arc::downgrade(&self.placed_reads.named))
                && Weak::ptr_eq(&index.mounted, &Arc::downgrade(&self.placed_reads.files))
            {
                return index.clone();
            }
            let mut placements = BTreeMap::<String, Vec<PlacedDocument>>::new();
            self.visit_placed(|_, p| placements.entry(p.key.clone()).or_default().push(p.clone()));
            for (key, read) in self.placed_reads.named.iter() {
                read.collect_read_placements(key, &mut placements);
            }
            for (key, read) in self.placed_reads.files.iter().filter(|(key, _)| !self.placed_reads.named.contains_key(*key)) {
                if let Some(read) = read {
                    read.collect_read_placements(key, &mut placements);
                }
            }
            let index = Arc::new(ReadPlacements {
                roots: roots(self).map(Arc::downgrade).collect(),
                named: Arc::downgrade(&self.placed_reads.named),
                mounted: Arc::downgrade(&self.placed_reads.files),
                placements: ReadPlacements::distinct_paths(placements),
            });
            *cached = Some(index.clone());
            index
        })
    }

    /// The document that holds the brushes of the art placed under `key`: that of the file mounted
    /// here, or, when none was mounted under `key`, that of the read whose resources this document
    /// holds, else that of the file as read already: the read [`PlacedDocument::art_read`] gives.
    /// Another caller's kept bytes require a placement here and permission to read both paths.
    pub fn placed_brush_owner(&self, key: &str) -> Option<Arc<Document>> {
        let read = match self.placed_reads.files.get(key) {
            Some(read) => read.clone(),
            None => self.placed_reads.named.get(key).cloned().or_else(|| {
                let (kept, own) = self.kept_read_here(key)?;
                if own.is_some() {
                    return read_for_caller(kept, self.images.get(key), own.as_ref()).map(in_active_colors);
                }
                let placements = (!kept.here
                    && (self.images.get(key).is_some_and(|blob| !blob.is_proxy()) || kept.placed.as_ref().is_some_and(|p| may_read(&p.link.path))))
                .then(|| self.read_placements());
                let placement = placements.as_ref().and_then(|placements| placements.get(key, kept.placed.as_ref()));
                read_for_caller(kept, self.images.get(key), placement).map(in_active_colors)
            }),
        };
        Some(read?.doc.clone())
    }

    /// Whether this document holds the resources of the file placed under `key` under the names its
    /// art asks for ([`RESOURCE_PREFIX`]).
    pub fn holds_placed_resources(&self, key: &str) -> bool {
        if self.prepared_placement(key) || self.placed_reads.named.contains_key(key) {
            return true;
        }
        let prefix = self.shown_prefix(key, None);
        self.symbols.iter().any(|s| s.name.starts_with(&prefix))
            || self.patterns.iter().any(|p| p.name.starts_with(&prefix))
            || self.images.range(prefix.clone()..).next().is_some_and(|(k, _)| k.starts_with(&prefix))
    }

    /// The art of the file this prepared document read under `key`, with the names of this document's
    /// resources in it and its brushed strokes drawing with the file's brushes. With `darkened`, its
    /// overprints have the blend modes they are drawn with ([`crate::overprint::darken_overprints`])
    /// when Discard White Overprint is as `darkened` says. The marks of its brush then decide for every
    /// white stroke that has one.
    pub(crate) fn mounted_file_art(&self, key: &str, darkened: Option<bool>) -> Option<Arc<Node>> {
        let file = self.placed_brush_owner(key)?;
        let (art, prefix) = self.mounted_art(key)?;
        let mut art = art.clone();
        if let Some(discards) = darkened {
            crate::overprint::darken_overprints(&mut art, &crate::overprint::DiscardWhite::in_file(discards, &file), &file.images, &|_, _| true);
        }
        // Without a prefix, the art has those names already.
        if !prefix.is_empty() {
            rename_resources(Arc::make_mut(&mut art), &prefix, BrushNames::Placement(key));
        }
        Some(art)
    }

    /// Link the colors of `art`, the art of a brush of the file placed under `key`, as the other art
    /// of that file links here ([`Self::separate_placed_swatches`]).
    pub fn relink_mounted_brush_art(&self, key: &str, art: &mut Node) {
        if let Some(links) = self.placed_reads.swatch_links.get(key) {
            crate::swatches::map_node_solid_paints(art, &mut |_, link, _| links.relink(link));
        }
    }

    /// Replace the scoped art of one mounted brush for this prepared document.
    pub fn set_mounted_brush_art(&mut self, key: &str, name: String, source: String, art: Vec<Node>) {
        Arc::make_mut(&mut self.placed_reads.brush_art).entry(key.to_owned()).or_default().insert(name, (source, art));
    }

    pub fn mounted_brush_art(&self, key: &str, name: &str) -> Option<(&str, &[Node])> {
        let (source, art) = self.placed_reads.brush_art.get(key)?.get(name)?;
        Some((source, art))
    }

    pub fn mounted_brush_art_entries(&self, key: &str) -> impl Iterator<Item = (&str, &str, &[Node])> {
        self.placed_reads.brush_art.get(key).into_iter().flatten().map(|(name, (source, art))| (name.as_str(), source.as_str(), art.as_slice()))
    }

    /// Copy a symbol's natural size to a transient resource name.
    pub fn copy_symbol_natural_size(&mut self, source: &Document, from: &str, to: &str) {
        if let Some(size) = source.symbol_size_metadata(from) {
            Arc::make_mut(&mut self.placed_reads.symbol_sizes).insert(to.to_owned(), size.clone());
        }
    }

    /// Copy the natural size of symbol `from` of this document to a transient resource name.
    pub(crate) fn copy_own_symbol_size(&mut self, from: &str, to: &str) {
        if let Some(size) = self.symbol_size_metadata(from).cloned() {
            Arc::make_mut(&mut self.placed_reads.symbol_sizes).insert(to.to_owned(), size);
        }
    }

    /// Drop the natural sizes copied to the transient resource names `dropped`.
    pub(crate) fn drop_transient_symbol_sizes(&mut self, dropped: impl Fn(&str) -> bool) {
        if self.placed_reads.symbol_sizes.keys().any(|name| dropped(name)) {
            Arc::make_mut(&mut self.placed_reads.symbol_sizes).retain(|name, _| !dropped(name));
        }
    }

    /// Copy a symbol's natural size, kept inline size, and 9-slice guides to a transient resource name.
    pub fn copy_symbol_placement(&mut self, source: &Document, from: &str, to: &str) {
        self.copy_symbol_natural_size(source, from, to);
        self.copy_kept_inline_size(source, from, to);
        if let Some(guides) = source.symbol_nine_slice(from) {
            Arc::make_mut(&mut self.placed_reads.symbol_guides).insert(to.to_owned(), guides);
        }
    }

    /// Whether symbol `name` is the copy without 9-slice guides of a placed document's symbol, which
    /// [`Self::with_placed_art`] adds whether an instance shows it or not.
    pub fn is_unsliced_copy(&self, name: &str) -> bool {
        self.placed_reads.unsliced_symbols.contains(name)
    }

    /// The symbol without 9-slice guides that a placed file's art shows in place of symbol `name` when
    /// the file is placed at another scale. `None` for a symbol that shows no guides.
    pub fn unsliced_copy(&self, name: &str) -> Option<&str> {
        self.placed_reads.unsliced_copies.get(name).map(String::as_str)
    }

    /// Give symbol `name` the symbol `copy` as its [`Self::unsliced_copy`].
    pub fn set_unsliced_copy(&mut self, name: &str, copy: &str) {
        Arc::make_mut(&mut self.placed_reads.unsliced_copies).insert(name.to_owned(), copy.to_owned());
    }

    /// Identity of the mounted brush library, shared by clones with the same reads.
    pub fn mounted_brush_identity(&self) -> Option<PlacedBrushIdentity> {
        self.placed_reads.brush_dependencies?;
        let reads = &self.placed_reads;
        Some(PlacedBrushIdentity(reads.files.clone(), reads.brush_art.clone(), reads.swatch_links.clone()))
    }

    /// Whether [`Self::with_placed_art`] added the symbol `name` to this prepared document. One of
    /// the document's own can have such a name too.
    pub fn mounted_symbol(&self, name: &str) -> bool {
        self.placed_reads.mounted.symbols.contains(name)
    }

    /// [`Self::mounted_symbol`] for the pattern swatch `name`.
    pub fn mounted_pattern(&self, name: &str) -> bool {
        self.placed_reads.mounted.patterns.contains(name)
    }

    /// Whether the document stores the image or placed file `key` itself, and did not get it from a file
    /// placed in it ([`Self::with_placed_art`]). The keys of both can start with [`RESOURCE_PREFIX`].
    pub fn stores_image(&self, key: &str) -> bool {
        self.images.contains_key(key) && !self.placed_reads.mounted.images.contains(key)
    }

    /// Drop the resources [`Self::with_placed_art`] added under its names (what a save leaves out).
    /// The document's own resources stay, those under such names included.
    pub fn drop_placed_resources(&mut self) {
        self.swatches.retain(|s| !self.placed_reads.private_swatches.contains_key(&s.name));
        let mounted = std::mem::take(&mut self.placed_reads).mounted;
        self.symbols.retain(|s| !mounted.symbols.contains(&s.name));
        self.drop_kept_inline_sizes(|name| mounted.symbols.contains(name));
        self.patterns.retain(|p| !mounted.patterns.contains(&p.name));
        self.images.retain(|k, _| !mounted.images.contains(k));
        self.placed_preview_keys.retain(|k| !k.starts_with(RESOURCE_PREFIX));
        self.placed_preview_read_limit.retain(|k| !k.starts_with(RESOURCE_PREFIX));
        self.image_preview_read_limit.retain(|k| !k.starts_with(RESOURCE_PREFIX));
    }
}

/// The keys of the images of `d` that can be placed files read already.
fn read_keys(d: &Document) -> BTreeSet<String> {
    let nested = || d.images.range(RESOURCE_PREFIX.to_string()..).map(|(k, _)| k).take_while(|k| k.starts_with(RESOURCE_PREFIX));
    let mut keys: BTreeSet<String> = {
        let entries = &cache().entries;
        let kept = entries.keys().filter(|(k, _)| d.images.contains_key(k)).map(|(k, _)| k.clone());
        // A file placed in one whose resources have a number in their names here ([`kept_read`]).
        let numbered = nested().filter(|k| {
            unnumbered_nested(k).is_some_and(|plain| [false, true].into_iter().any(|preview| entries.contains_key(&(plain.clone(), preview))))
        });
        kept.chain(numbered.cloned()).collect()
    };
    PREPARED.with_borrow(|reads| {
        if let Some(reads) = reads {
            keys.extend(reads.verified.keys().filter(|k| d.images.contains_key(*k)).cloned());
            // A file placed in a prepared file is found by its name in this document.
            keys.extend(nested().filter(|k| prepared_entry(&reads.verified, k, MAX_DEPTH).is_some()).cloned());
        }
    });
    keys
}

/// How many placed files the file of `key` is placed in.
fn nesting(mut key: &str) -> usize {
    let mut n = 0;
    while let Some(outer) = key.strip_prefix(RESOURCE_PREFIX) {
        key = outer;
        n += 1;
    }
    n
}

/// `read` with [`ReadDocument::expanded_art`] linked by `links`; the same read when no link changes.
fn relinked(read: Arc<ReadDocument>, links: &PlacedSwatchLinks) -> Arc<ReadDocument> {
    let mut art = read.art.clone();
    match links.relink_art(&mut art) {
        0 => read,
        _ => Arc::new(ReadDocument { linked: Some(art), ..(*read).clone() }),
    }
}

/// The colors of the symbols and patterns that mounting added to `d` under `prefix` linked by
/// `links`, those of the symbols' copies without 9-slice guides ([`show_unsliced`]) included. Those
/// of a document placed in that file are under `placed:<prefix><key>/`, which does not start with
/// `prefix`: they take the links of their own file. The document's own resources keep their links,
/// those under such names included.
pub fn relink_resources(d: &mut Document, prefix: &str, links: &PlacedSwatchLinks) {
    let unsliced = unsliced_name(prefix, "");
    let mounted = d.placed_reads.mounted.clone();
    let added = |names: &BTreeSet<String>, name: &String| (name.starts_with(prefix) || name.starts_with(&unsliced)) && names.contains(name);
    let symbols = d.symbols.iter_mut().filter(|s| added(&mounted.symbols, &s.name)).map(|s| &mut s.art);
    let tiles = d.patterns.iter_mut().filter(|p| added(&mounted.patterns, &p.name)).flat_map(|p| &mut p.art);
    for art in symbols.chain(tiles) {
        links.relink_art(art);
    }
}

/// `read` with its graph designs linked by `links`; the same read when no link changes.
fn relinked_designs(read: Arc<ReadDocument>, links: &PlacedSwatchLinks) -> Arc<ReadDocument> {
    let mut designs = read.doc.graph_designs.clone();
    match designs.iter_mut().map(|g| links.relink_art(&mut g.art)).sum::<usize>() {
        0 => read,
        _ => {
            let doc = Document { graph_designs: designs, ..(*read.doc).clone() };
            Arc::new(ReadDocument { doc: Arc::new(doc), ..(*read).clone() })
        }
    }
}

/// The resources of `src` (a read file's) added to `d` under `prefix`: symbols, patterns, images;
/// swatches by name, when `d` has none of that name. The brushed strokes in the symbols and patterns
/// name `key` where those of the placed art do ([`PlacedDocument::art_read`]). The symbols with
/// 9-slice guides, and those that show them, get a copy without guides for art placed at another
/// scale ([`show_unsliced`]). A document that a save as groups of art made can hold the symbols
/// without those copies ([`Document::placed_as_groups`]). With an empty `prefix` they keep their
/// names and brushes, the copies in `src` are the ones added, and the art of the symbols and patterns
/// is shared with `src`.
fn add_resources(d: &mut Document, src: &Document, key: &str, prefix: &str) {
    let scoped = d.placed_reads.brush_dependencies.is_some() || names_brush_owners();
    let carried = d.placed_reads.carried.clone();
    let brushes = match carried.as_ref().and_then(|carried| carried.names.get(key)) {
        Some(names) if !scoped => BrushNames::Carried(names),
        _ if scoped => BrushNames::Placement(key),
        _ => BrushNames::File,
    };
    let rename = |n: &mut Arc<Node>| {
        if !prefix.is_empty() {
            let n = Arc::make_mut(n);
            rename_resources(n, prefix, brushes);
            keep_placed_composite_fonts(n, src);
        }
    };
    // Every name added starts with [`RESOURCE_PREFIX`].
    let taken = |name: &str| name.starts_with(RESOURCE_PREFIX).then(|| name.to_string());
    let mut symbols: HashSet<String> = d.symbols.iter().filter_map(|s| taken(&s.name)).collect();
    let sliced = if prefix.is_empty() { HashSet::new() } else { src.symbols_with_slices() };
    let sizes = InlineSizes::new(src);
    for s in &src.symbols {
        let name = format!("{prefix}{}", s.name);
        let copy = sliced.contains(s.name.as_str()).then(|| unsliced_name(prefix, &s.name));
        if let Some(copy) = &copy {
            d.set_unsliced_copy(&name, copy);
        }
        let copy = copy.filter(|copy| symbols.insert(copy.clone()));
        let add = symbols.insert(name.clone());
        if !add && copy.is_none() {
            continue;
        }
        let mut s = s.clone();
        rename(&mut s.art);
        if let Some(copy) = copy {
            let mut copy = Symbol { name: copy, ..s.clone() };
            point_at_unsliced(Arc::make_mut(&mut copy.art), &sliced, prefix, None);
            d.copy_symbol_natural_size(src, &s.name, &copy.name);
            // The guides can change the size of the art, and the type in the file is laid out with them.
            d.keep_inline_size(&sizes, &s.name, &copy.name);
            Arc::make_mut(&mut d.placed_reads.unsliced_symbols).insert(copy.name.clone());
            Arc::make_mut(&mut d.placed_reads.mounted).symbols.insert(copy.name.clone());
            d.symbols.push(copy);
        }
        if add {
            d.copy_symbol_placement(src, &s.name, &name);
            if src.is_unsliced_copy(&s.name) {
                Arc::make_mut(&mut d.placed_reads.unsliced_symbols).insert(name.clone());
            }
            Arc::make_mut(&mut d.placed_reads.mounted).symbols.insert(name.clone());
            d.symbols.push(Symbol { name, ..s });
        }
    }
    let mut patterns: HashSet<String> = d.patterns.iter().filter_map(|p| taken(&p.name)).collect();
    for p in &src.patterns {
        let name = format!("{prefix}{}", p.name);
        if patterns.insert(name.clone()) {
            let mut p = p.clone();
            p.art.iter_mut().for_each(rename);
            Arc::make_mut(&mut d.placed_reads.mounted).patterns.insert(name.clone());
            d.patterns.push(PatternDef { name, ..p });
        }
    }
    for (k, b) in &src.images {
        if let std::collections::btree_map::Entry::Vacant(e) = d.images.entry(format!("{prefix}{k}")) {
            Arc::make_mut(&mut d.placed_reads.mounted).images.insert(e.key().clone());
            e.insert(b.clone());
        }
    }
    d.placed_preview_keys.extend(src.placed_preview_keys.iter().map(|k| format!("{prefix}{k}")));
    d.placed_preview_read_limit.extend(src.placed_preview_read_limit.iter().map(|k| format!("{prefix}{k}")));
    d.image_preview_read_limit.extend(src.image_preview_read_limit.iter().map(|k| format!("{prefix}{k}")));
    // The names there are, looked up rather than searched for each swatch of the file. The built-in
    // Registration swatch counts as one of them.
    let mut names: HashSet<&str> = d.swatches_iter().map(|w| w.name.as_str()).chain([REGISTRATION]).collect();
    let new: Vec<Swatch> = src.swatches_iter().filter(|w| names.insert(w.name.as_str())).cloned().collect();
    if !new.is_empty() {
        d.swatches.extend(new);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::NodeId;

    fn placed(key: &str) -> PlacedDocument {
        PlacedDocument {
            link: LinkInfo::new("/art/logo.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 80.0,
            height: 40.0,
            xf: Affine::translate((10.0, 10.0)),
            placement: Default::default(),
        }
    }

    #[test]
    fn placed_grid_copies_keep_their_file_spacing_and_direction_in_live_art() {
        let frame = Rect::new(0.0, 0.0, 120.0, 100.0);
        let tile = Arc::new(Node::path(NodeId(41), craft_geom::shapes::rectangle(Rect::new(25.0, 25.0, 47.0, 34.0)), Appearance::default_art()));
        let mut grid = crate::RepeatSpec::grid(vec![tile], 12.0, 8.0);
        let crate::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("expected a Grid Repeat") };
        (*rows, *cols) = (2, 2);
        let mut clipped = Node::path(NodeId(43), craft_geom::shapes::rectangle(frame), Appearance::default());
        clipped.set_clipping_path(true);
        let mut sibling = Node::path(NodeId(44), craft_geom::shapes::rectangle(Rect::new(10.0, 60.0, 20.0, 70.0)), Appearance::default_art());
        sibling.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 8}), visible: true });
        let children = vec![Arc::new(clipped), Arc::new(Node::new(NodeId(42), NodeKind::Repeat(grid))), Arc::new(sibling)];
        let mut art = Node::new(NodeId(40), NodeKind::Group { children, clip: true });
        art.knockout = crate::Knockout::On;
        let mut host = Document::new(420.0, 260.0);
        let mut placed = placed("plain-grid");
        (placed.width, placed.height) = (120.0, 100.0);
        let blob = ImageBlob::new("application/json", b"plain-grid".to_vec());
        host.keep_placed_read(&placed, blob.bytes.clone(), (Document::new(120.0, 100.0), art, frame));
        host.images.insert(placed.key.clone(), blob);
        let _reads = host.use_prepared_placed_reads();

        let place = |placed: &PlacedDocument, hook: Option<FileArtHook>| {
            let n = Node::new(NodeId(60), NodeKind::PlacedDocument(Box::new(placed.clone())));
            placed.art_in_budget(&n, Some(&host), None, hook).unwrap()
        };
        let fallback = |_: &FileArt<'_>| None;
        let placed_by_hook = |file: &FileArt<'_>| Some(file.place(file.art()));
        for (xf, columns) in [
            (Affine::scale_non_uniform(2.0, 1.0), [50.0, 118.0]),
            (Affine::translate((160.0, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0), [113.0, 79.0]),
        ] {
            placed.xf = xf;
            for hook in [&fallback as FileArtHook, &placed_by_hook] {
                let drawn = place(&placed, Some(hook));
                let grid = &drawn.children().unwrap()[1];
                assert_eq!(grid.knockout, crate::Knockout::Off);
                let mut origins = Vec::new();
                grid.walk(&mut |n| {
                    let draws = n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke();
                    origins.extend(n.path_data().filter(|_| draws).and_then(|p| p.bounds()).map(|b| (b.x0, b.y0)));
                });
                assert_eq!(origins, [(columns[0], 25.0), (columns[1], 25.0), (columns[0], 42.0), (columns[1], 42.0)]);
            }
        }
        assert!(matches!(place(&placed, None).children().unwrap()[1].kind, NodeKind::Repeat(_)));
    }

    /// The swatches of a file go into the document when it has none of that name, the first of each
    /// name, without searching the document for each one.
    #[test]
    fn a_files_swatches_are_added_by_name_without_a_search_for_each() {
        const NEW: usize = 200;
        let swatch = |name: &str, k: f32| Swatch { name: name.into(), paint: Paint::solid(Color::gray(k)), global: true, spot: true };
        let mut d = Document::new(40.0, 20.0);
        d.swatches = vec![swatch("Own", 0.1)].into();
        d.swatch_groups = vec![vectorcraft_color::SwatchGroup { name: "Inks".into(), swatches: vec![swatch("Grouped", 0.2)] }].into();
        let mut src = Document::new(40.0, 20.0);
        let mut theirs = vec![swatch("Own", 0.9), swatch("Grouped", 0.9), swatch(REGISTRATION, 0.9), swatch("Twice", 0.3), swatch("Twice", 0.9)];
        theirs.extend((0..NEW).map(|i| swatch(&format!("Ink {i}"), 0.5)));
        src.swatches = theirs.into();
        src.swatch_groups = Default::default();

        let before = crate::swatches::swatch_scans();
        add_resources(&mut d, &src, "key", "");
        assert_eq!(crate::swatches::swatch_scans() - before, 0);
        let mut want = vec![swatch("Own", 0.1), swatch("Twice", 0.3)];
        want.extend((0..NEW).map(|i| swatch(&format!("Ink {i}"), 0.5)));
        assert_eq!(d.swatches.to_vec(), want);
        assert_eq!(d.swatch_groups[0].swatches, [swatch("Grouped", 0.2)]);
    }

    /// The symbols of a file whose inline graphics keep their size keep it in the document that the
    /// file is mounted in, and so do their copies without 9-slice guides.
    #[test]
    fn mounted_symbols_keep_the_inline_sizes_of_their_file() {
        let square = |r: Rect| Arc::new(Node::path(NodeId(41), craft_geom::shapes::rectangle(r), crate::Appearance::default()));
        let (whole, emptied) = (Rect::new(0.0, 0.0, 30.0, 10.0), Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut file = Document::new(40.0, 20.0);
        file.symbols.push(Symbol { name: "Panel".into(), art: square(whole), dynamic: false });
        file.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::new(0.1, 0.2, 0.3, 0.4).unwrap()));
        let mut read = file.clone();
        read.keep_inline_sizes_of(&file);
        read.symbols[0].art = square(emptied);

        let mut host = Document::new(100.0, 100.0);
        add_resources(&mut host, &read, "kept", &prefix("kept"));
        for name in ["placed:kept.unsliced/Panel", "placed:kept/Panel"] {
            assert_eq!(host.symbol_art_bounds(name), Some(emptied), "{name}");
            assert_eq!(host.inline_art_bounds(name), Some(whole), "{name}");
        }
    }

    /// 9-slice guides place an instance that crosses them in one piece, by the scale of the middle cell,
    /// so a symbol whose art shows such guides at three times their size is 50 pt wide with them and
    /// 30 pt without. The copies without guides, for a file placed at another scale, keep the size that
    /// the type in the file is laid out with.
    #[test]
    fn copies_without_guides_keep_the_inline_size_of_the_guided_symbol() {
        let square = Node::path(NodeId(41), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), crate::Appearance::default());
        let show = |id, symbol: &str, scale: f64| {
            Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::scale(scale) }))
        };
        let mut file = Document::new(100.0, 100.0);
        for (name, art) in [("Mark", Arc::new(square)), ("Panel", show(42, "Mark", 1.0)), ("Holder", show(43, "Panel", 3.0))] {
            file.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        file.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::new(0.25, 0.25, 0.25, 0.25).unwrap()));
        let guided = file.inline_art_bounds("Holder").unwrap();
        assert!(guided.width() > 31.0, "{guided:?}");

        let mut host = Document::new(100.0, 100.0);
        add_resources(&mut host, &file, "guided", &prefix("guided"));
        let mut own = file.clone();
        own.add_unsliced_copies();
        for (doc, name) in [(&host, "placed:guided/Holder"), (&own, "Holder")] {
            let copy = doc.unsliced_copy(name).unwrap();
            assert!((doc.symbol_art_bounds(copy).unwrap().width() - 30.0).abs() < 1e-6, "{name}");
            assert_eq!(doc.inline_art_bounds(copy), Some(guided), "{name}");
            assert_eq!(doc.inline_art_bounds(name), Some(guided), "{name}");
        }
    }

    /// The swatches of the placed files, one placed in another included, are those that mounting the
    /// files for output adds, each defined by the same file.
    #[test]
    fn placed_swatches_are_those_that_output_adds() {
        let swatch = |name: &str, k: f32| Swatch { name: name.into(), paint: Paint::solid(Color::gray(k)), global: true, spot: true };
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let file = |swatches: Vec<Swatch>, inner: Option<(&str, (Document, Node, Rect))>| {
            let mut d = Document::new(40.0, 20.0);
            d.layers.clear();
            (d.swatches, d.swatch_groups) = (swatches.into(), Default::default());
            let mut children = Vec::new();
            if let Some((key, read)) = inner {
                place(&mut d, &mut children, key, read);
            }
            (d, Node::group(NodeId(60), children), frame)
        };
        /// Adds the file `read` to `d` under `key`, and an object showing it to `children`.
        fn place(d: &mut Document, children: &mut Vec<Arc<Node>>, key: &str, read: (Document, Node, Rect)) {
            let p = placed(key);
            let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
            d.keep_placed_read(&p, blob.bytes.clone(), read);
            d.images.insert(key.into(), blob);
            children.push(Arc::new(Node::new(NodeId(70 + children.len() as u64), NodeKind::PlacedDocument(Box::new(p)))));
        }
        let inner = file(vec![swatch("Shared", 0.7), swatch("Inner", 0.7)], None);
        let first = file(vec![swatch("First", 0.5), swatch("Shared", 0.5), swatch("Own", 0.5)], None);
        let last = file(vec![swatch("Last", 0.6), swatch("Shared", 0.6), swatch(REGISTRATION, 0.6)], Some(("swatches-inner", inner)));

        let mut host = Document::new(100.0, 100.0);
        (host.swatches, host.swatch_groups) = (vec![swatch("Own", 0.1)].into(), Default::default());
        let mut children = Vec::new();
        place(&mut host, &mut children, "swatches-first", first);
        place(&mut host, &mut children, "swatches-last", last);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), children)).unwrap();

        let want = [swatch("Last", 0.6), swatch("Shared", 0.6), swatch("Inner", 0.7), swatch("First", 0.5)];
        for files in [PlacedFiles::Read, PlacedFiles::Held, PlacedFiles::Drawn, PlacedFiles::Every] {
            let found = host.placed_swatches(files);
            assert_eq!(found.swatches, want, "{files:?}");
            assert!(found.complete, "{files:?}");
        }
        {
            let _reads = host.use_prepared_placed_reads();
            assert_eq!(host.with_placed_art().swatches[1..], want);
        }

        // Output adds the swatches of a file placed in a hidden group.
        host.node_mut(NodeId(80)).unwrap().visible = false;
        assert_eq!(host.placed_swatches(PlacedFiles::Every).swatches, want);
        {
            let _reads = host.use_prepared_placed_reads();
            assert_eq!(host.with_placed_art().swatches[1..], want);
        }
        host.node_mut(NodeId(80)).unwrap().visible = true;

        // A file that only a hidden layer places brings no swatch.
        let group = host.remove(NodeId(80)).unwrap();
        let mut sublayer = Node::layer(NodeId(81), "Notes", crate::LayerColor::Preset(1));
        sublayer.visible = false;
        if let NodeKind::Layer { children, .. } = &mut sublayer.kind {
            children.push(group);
        }
        host.insert(Some(layer), 0, sublayer).unwrap();
        let found = host.placed_swatches(PlacedFiles::Every);
        assert!(found.swatches.is_empty());
        assert!(found.complete);
    }

    /// A file that the document keeps as its preview brings no swatch and leaves the scan incomplete.
    #[test]
    fn a_kept_preview_leaves_the_placed_swatches_incomplete() {
        let blob = ImageBlob::new("application/json", b"kept preview".to_vec());
        let p = placed("kept-preview");
        let mut d = Document::new(40.0, 20.0);
        d.keep_placed_read(&p, blob.bytes.clone(), (Document::new(40.0, 20.0), Node::group(NodeId(60), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)));
        d.images.insert(p.key.clone(), blob);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(70), NodeKind::PlacedDocument(Box::new(p)))).unwrap();
        for preview in [false, true] {
            for read in Arc::make_mut(&mut d.prepared_placed).values_mut() {
                Arc::make_mut(read).preview = preview;
            }
            for files in [PlacedFiles::Read, PlacedFiles::Drawn, PlacedFiles::Every] {
                let found = d.placed_swatches(files);
                assert_eq!(found.complete, !preview, "{files:?}");
                assert!(!preview || found.swatches.is_empty(), "{files:?}");
            }
        }
    }

    /// A copy of a document gives its placed files from the same resources until an image, its
    /// preview or a kept read is replaced.
    #[test]
    fn placed_inputs_follow_the_images_and_the_kept_reads() {
        let blob = |bytes: &[u8]| ImageBlob::new("application/json", bytes.to_vec());
        let mut d = Document::new(40.0, 20.0);
        d.images.insert("inputs".into(), blob(b"file"));
        let inputs = d.placed_inputs();
        assert!(inputs.are_of(&d.clone()));

        let mut image = d.clone();
        image.images.insert("inputs".into(), blob(b"file"));
        assert!(!inputs.are_of(&image), "another image under the key");
        let mut preview = d.clone();
        preview.images.get_mut("inputs").unwrap().proxy = Some(Arc::new(vec![0]));
        assert!(!inputs.are_of(&preview), "a preview");
        let mut read = d.clone();
        let file = (Document::new(40.0, 20.0), Node::group(NodeId(60), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
        read.keep_placed_read(&placed("inputs"), d.images["inputs"].bytes.clone(), file);
        assert!(!inputs.are_of(&read), "a kept read");
        assert!(inputs.are_of(&d));
    }

    /// Reads the files of the tests below again by their key, and no other. Reading `scan-inner` drops
    /// the full bytes of `scan-outer`, as the size limit of the files kept read does.
    fn read_scan_files_again(p: &PlacedDocument) -> Option<Arc<Vec<u8>>> {
        SCAN_TRIES.lock().unwrap_or_else(PoisonError::into_inner).push(p.key.clone());
        match p.key.as_str() {
            "scan-inner" => full().retain(|(key, _, _)| key != "scan-outer"),
            "scan-unread" | "scan-budget-extra" | "scan-shown-inner" => {}
            "scan-returns" if SCAN_RETURNED.load(std::sync::atomic::Ordering::SeqCst) => {}
            _ => return None,
        }
        Some(Arc::new(p.key.as_bytes().to_vec()))
    }

    /// Whether `scan-returns` can be read ([`read_scan_files_again`]).
    static SCAN_RETURNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The keys of the files that [`read_scan_files_again`] was asked for.
    static SCAN_TRIES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// How many times file `key` was tried.
    fn scan_tries(key: &str) -> usize {
        SCAN_TRIES.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|tried| *tried == key).count()
    }

    /// Files and paths past the limits on those kept by name count as unreadable until they are read.
    #[test]
    fn unreadable_files_past_the_limits_are_told_of_until_they_are_read() {
        let mut files = UnreadableFiles::default();
        let file = |i: usize| format!("file-{i}");
        let path = |i: usize| format!("/art/{i}.vectorcraft");
        let new_paths = (0..=MAX_LINK_PATHS).filter(|i| files.note("file-0", &path(*i))).count();
        let new_files = (1..=MAX_UNREADABLE).filter(|i| files.note(&file(*i), "/art/one.vectorcraft")).count();
        assert_eq!((new_paths, new_files), (MAX_LINK_PATHS + 1, MAX_UNREADABLE));
        assert_eq!((files.paths.len(), files.paths["file-0"].len()), (MAX_UNREADABLE, MAX_LINK_PATHS));

        let held = |files: &UnreadableFiles| {
            let paths = (0..=MAX_LINK_PATHS).filter(|i| files.holds("file-0", &path(*i))).count();
            (paths, (1..=MAX_UNREADABLE).filter(|i| files.holds(&file(*i), "/art/one.vectorcraft")).count())
        };
        assert_eq!(held(&files), (MAX_LINK_PATHS + 1, MAX_UNREADABLE));
        assert!(!files.note("file-0", &path(MAX_LINK_PATHS)), "a path past the limit is noted once");
        files.forget("file-0", &path(MAX_LINK_PATHS));
        assert_eq!(held(&files), (MAX_LINK_PATHS, MAX_UNREADABLE), "the path was read");
        files.forget(&file(MAX_UNREADABLE), "/art/one.vectorcraft");
        assert_eq!(held(&files), (MAX_LINK_PATHS, MAX_UNREADABLE - 1), "the file was read");
        assert!(!files.holds("read", "/art/one.vectorcraft"), "a file that nothing failed to read");
    }

    /// Once there are too many unreadable files to tell them apart, every file counts as unreadable.
    /// That ends when those told of have been read.
    #[test]
    fn too_many_unreadable_files_count_every_file_as_unreadable() {
        let mut files = UnreadableFiles { more: (0..MORE_UNREADABLE as u64).collect(), ..Default::default() };
        let path = |i: usize| format!("/art/{i}.vectorcraft");
        for i in 0..MAX_LINK_PATHS {
            files.note("full", &path(i));
        }
        assert!(!files.holds("other", "/art/other.vectorcraft"));
        assert!(files.note("full", &path(MAX_LINK_PATHS)), "one more");
        assert!(files.holds("other", "/art/other.vectorcraft") && files.may_hold_file("other"));
        files.more.clear();
        for i in 0..MAX_LINK_PATHS {
            assert!(files.holds("other", "/art/other.vectorcraft"), "{i} read");
            files.forget("full", &path(i));
        }
        assert!(!files.holds("other", "/art/other.vectorcraft") && !files.may_hold_file("other"));
    }

    /// The bytes let go of tell whether they are of a file that could not be read at another path.
    #[test]
    fn letting_go_of_the_bytes_of_an_unreadable_file_is_told() {
        note_unreadable("trim-unread", "/art/moved.vectorcraft");
        let entry = |key: &str| (key.to_owned(), "/art/logo.vectorcraft".to_owned(), Arc::new(vec![0; 4]));
        let mut files = vec![entry("trim-read"), entry("trim-unread"), entry("trim-last")];
        assert!(!trim_full(&mut files, 8), "a file that nothing failed to read");
        assert_eq!(files.len(), 2);
        assert!(trim_full(&mut files, 4), "the file that could not be read at another path");
        assert!(!trim_full(&mut files, 0), "the last file stays");
        assert_eq!(files, [entry("trim-last")]);
    }

    /// The files read again are limited by what their buffers take, with the spare room.
    #[test]
    fn the_files_read_again_are_limited_with_the_spare_room_of_their_buffers() {
        let entry = |key: &str, bytes: Vec<u8>| (key.to_owned(), "/art/logo.vectorcraft".to_owned(), Arc::new(bytes));
        let newer = || ["room-newer", "room-newest"].map(|key| entry(key, vec![0; 4]));
        let mut files = vec![entry("room-oldest", Vec::with_capacity(9))];
        files.extend(newer());
        trim_full(&mut files, 12);
        assert_eq!(files, newer());
    }

    /// A file that can't be read is tried once for an output, and again for the next one.
    #[test]
    fn a_missing_file_is_tried_once_for_each_output() {
        set_file_reader(read_scan_files_again);
        let key = "scan-gone-output";
        let missing = placed(key);
        let read = || full_bytes(&missing, &preview_only());
        let numbers: Vec<Option<u64>> = (1..=2)
            .map(|output| {
                let _output = OutputReads::begin();
                let number = output_reads();
                assert_eq!(read(), None);
                {
                    let _inner = OutputReads::begin();
                    assert_eq!(output_reads(), number, "an output in another is part of it");
                    assert_eq!(read(), None);
                }
                assert_eq!(read(), None);
                assert_eq!(scan_tries(key), output);
                number
            })
            .collect();
        assert!(numbers[0].is_some() && numbers[0] != numbers[1], "each output has a number of its own");
        assert_eq!(output_reads(), None);
        assert_eq!([read(), read()], [None, None]);
        assert_eq!(scan_tries(key), 4, "each try outside an output reads the file");
    }

    /// Each caller tries a file that it can't read once for an output.
    #[test]
    fn a_missing_file_is_tried_once_for_each_caller_of_an_output() {
        set_file_reader(read_scan_files_again);
        let key = "scan-gone-callers";
        let missing = placed(key);
        let _output = OutputReads::begin();
        let tries = [1, 1, 2, 2, 1].map(|caller| {
            stand_for(caller);
            assert_eq!(full_bytes(&missing, &preview_only()), None);
            scan_tries(key)
        });
        assert_eq!(tries, [1, 1, 2, 2, 2]);
        stand_for(0);
    }

    /// The file, the fingerprint and the failed try that an output keeps for a path are those of the caller
    /// that asks, also on the thread where the output goes on. A caller that did not read the path gets none.
    #[test]
    fn each_caller_has_its_own_reads_in_an_output() {
        const PATH: &str = "/kept/by-caller";
        let reads = |caller: u8| {
            stand_for(caller);
            (file_read_for_output(PATH).map(|file| file.hash), path_hash_for_output(PATH), path_failed_for_output(PATH))
        };
        let _output = OutputReads::begin();
        for (caller, name, size) in [(1, "first", 5), (2, "other", 7)] {
            stand_for(caller);
            keep_file_for_output(PATH, || LinkedFile { bytes: Arc::new(name.into()), hash: name.to_owned(), modified: None });
            note_path_hash_for_output(PATH, size, || name.to_owned());
            note_path_failed_for_output(PATH, size);
        }
        let own = |name: &str, size: u64| (Some(name.to_owned()), Some((size, name.to_owned())), Some(size));
        let expected = [own("first", 5), own("other", 7), (None, None, None)];
        assert_eq!([1, 2, 3].map(reads), expected);
        let so_far = ReadForOutput::so_far();
        let there = || {
            let _output = OutputReads::go_on(&so_far);
            [1, 2, 3].map(reads)
        };
        assert_eq!(std::thread::scope(|threads| threads.spawn(there).join()).unwrap(), expected);
        stand_for(0);
    }

    /// An output keeps nothing that a caller read before its access was turned off: no file, no fingerprint and no
    /// bytes at hand. It still notes the path that the caller could not read.
    #[test]
    fn an_output_keeps_no_file_for_a_caller_whose_access_is_off() {
        const PATH: &str = "/kept/access-off";
        let _output = OutputReads::begin();
        let noted = |caller: u8| {
            stand_for(caller);
            let bytes = Arc::new(b"read".to_vec());
            note_path_failed_for_output(PATH, 4);
            note_path_hash_for_output(PATH, 4, || "read".to_owned());
            keep_bytes(PATH, PATH, &bytes);
            keep_file_for_output(PATH, || LinkedFile { bytes: bytes.clone(), hash: "read".to_owned(), modified: None });
            let kept = file_read_for_output(PATH).map(|file| file.hash);
            (path_failed_for_output(PATH), path_hash_for_output(PATH), given_for_output(&bytes), kept)
        };
        assert_eq!(noted(1), (Some(4), Some((4, "read".to_owned())), true, Some("read".to_owned())));
        assert_eq!(noted(ACCESS_OFF), (Some(4), None, false, None));
        stand_for(0);
    }

    /// A linked file stays as it was first read for its output, also on another thread, until the output
    /// ends. The caller that read it gets it even when its path is refused by now. Another caller does not get
    /// it, even when it may read the path.
    #[test]
    fn a_linked_file_stays_as_it_was_read_for_one_output() {
        stand_for(1);
        refuse_guarded();
        let keep = |path: &str, bytes: &str, modified: u64| {
            keep_file_for_output(path, || LinkedFile { bytes: Arc::new(bytes.into()), hash: format!("hash of {bytes}"), modified: Some(modified) });
        };
        let read = |path: &str| file_read_for_output(path).map(|file| (file.bytes.to_vec(), file.hash, file.modified));
        let first = Some((b"first".to_vec(), "hash of first".to_owned(), Some(1)));

        keep("/kept/a", "before", 0);
        assert_eq!(read("/kept/a"), None, "no output is being made");
        let so_far = {
            let _output = OutputReads::begin();
            for (bytes, modified) in [("first", 1), ("later", 2)] {
                keep("/kept/a", bytes, modified);
                keep("/guarded/b", bytes, modified);
            }
            note_path_failed_for_output("/kept/c", 7);
            assert!(!may_read("/guarded/b"));
            assert_eq!([read("/kept/a"), read("/guarded/b"), read("/kept/c")], [first.clone(), first.clone(), None]);
            stand_for(2);
            assert!(may_read("/kept/a"));
            assert_eq!([read("/kept/a"), read("/guarded/b"), read("/kept/c")], [None, None, None]);
            ReadForOutput::so_far()
        };
        stand_for(1);
        assert_eq!(read("/kept/a"), None, "the output has ended");
        let there = |caller| {
            stand_for(caller);
            let _output = OutputReads::go_on(&so_far);
            (read("/kept/a"), read("/guarded/b"), path_failed_for_output("/kept/c"))
        };
        for (caller, kept, failed) in [(1, first, Some(7)), (2, None, None)] {
            let files = std::thread::scope(|threads| threads.spawn(|| there(caller)).join()).unwrap();
            assert_eq!(files, (kept.clone(), kept, failed));
        }
        stand_for(0);
    }

    /// Bytes read before an output and used for it stay at hand for each caller that was given them, also on
    /// another thread, when their path is refused afterward. Any other caller, and the next output, get them
    /// only from a path that they may read.
    #[test]
    fn bytes_at_hand_stay_for_their_output_once_their_path_is_refused() {
        refuse_guarded();
        let key = "at-hand-for-output";
        full().push((key.into(), "/guarded/at-hand.vectorcraft".into(), Arc::new(key.as_bytes().to_vec())));
        let at_hand = |caller: u8, allowed: bool| {
            stand_for(caller);
            GUARDED.set(allowed);
            bytes_read_again(key).is_some()
        };

        assert_eq!([at_hand(1, true), at_hand(1, false)], [true, false], "no output is being made");
        let so_far = {
            let _output = OutputReads::begin();
            assert_eq!([at_hand(1, false), at_hand(1, true), at_hand(1, false)], [false, true, true]);
            assert_eq!([at_hand(2, false), at_hand(2, true), at_hand(2, false)], [false, true, true], "another caller");
            ReadForOutput::so_far()
        };
        assert_eq!([at_hand(1, false), at_hand(2, false)], [false, false], "the output has ended");
        let there = || {
            let _output = OutputReads::go_on(&so_far);
            [1, 2, 3].map(|caller| at_hand(caller, false))
        };
        assert_eq!(std::thread::scope(|threads| threads.spawn(there).join()).unwrap(), [true, true, false]);
        stand_for(0);
    }

    /// The files kept for an output take at most the bytes given for them in all callers together, with the
    /// spare room of their buffers. Files that share one buffer count it once. A caller past [`MAX_CALLERS`]
    /// keeps none.
    #[test]
    fn the_files_kept_for_an_output_are_limited() {
        let file = |size: usize| LinkedFile { bytes: Arc::new(vec![0; size]), hash: String::new(), modified: None };
        let shared = file(4);
        let roomy = LinkedFile { bytes: Arc::new(Vec::with_capacity(7)), ..file(0) };
        let files = [(1, "a", shared.clone()), (2, "b", file(7)), (2, "c", shared), (1, "roomy", roomy), (2, "d", file(6)), (1, "e", file(1))];
        let mut kept = ReadForOutput::default();
        for (caller, path, file) in files {
            stand_for(caller);
            kept.keep(10, path, file);
        }
        let paths: Vec<BTreeSet<&str>> = kept.callers.iter().map(|caller| caller.files.keys().map(String::as_str).collect()).collect();
        assert_eq!((paths, kept.bytes), (vec![BTreeSet::from(["a"]), BTreeSet::from(["c", "d"])], 10));

        let mut many = ReadForOutput::default();
        let keeps: Vec<bool> = (0..=MAX_CALLERS as u8)
            .map(|caller| {
                stand_for(caller);
                many.keep(10, "one", file(0));
                many.here().is_some_and(|caller| caller.files.contains_key("one"))
            })
            .collect();
        assert_eq!(keeps, [vec![true; MAX_CALLERS], vec![false]].concat());
        stand_for(0);
    }

    /// An output keeps at most [`MAX_UNREADABLE`] files for all callers together, and as many notes of each
    /// other kind.
    #[test]
    fn what_is_noted_for_an_output_is_limited() {
        let _output = OutputReads::begin();
        for i in 0..=MAX_UNREADABLE {
            stand_for(u8::from(i % 2 == 0));
            let path = format!("/noted/{i}");
            let bytes = Arc::new(Vec::new());
            note_failed_for_output(&placed(&path));
            note_path_failed_for_output(&path, 1);
            note_path_hash_for_output(&path, 1, String::new);
            keep_bytes(&path, &path, &bytes);
            keep_file_for_output(&path, || LinkedFile { bytes, hash: String::new(), modified: None });
        }
        let noted = |caller: &CallerReads| [caller.failed.len(), caller.paths.len(), caller.hashes.len(), caller.given.len(), caller.files.len()];
        assert_eq!(ReadForOutput::so_far().callers.iter().map(noted).collect::<Vec<_>>(), [[MAX_UNREADABLE / 2; 5]; 2]);
        stand_for(0);
    }

    /// Run `work` on another thread while this one holds the turn to read file `key`, until `work` waits
    /// for it. Then `act` is given the turn. What `work` made, and whether it ended by itself.
    fn while_waiting<T: Send>(key: &str, work: impl FnOnce() -> T + Send, act: impl FnOnce(ReadTurn) -> Option<ReadTurn>) -> (T, bool) {
        let turn = ReadTurn::wait(key, || panic!("no other caller reads the file")).expect("the turn");
        std::thread::scope(|threads| {
            let work = threads.spawn(work);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            let ends_before = |done: &dyn Fn() -> bool| {
                while !done() && std::time::Instant::now() < deadline {
                    std::thread::yield_now();
                }
                done()
            };
            // The turn and the list of files being read hold one each, and a caller that waits holds one.
            let waits = ends_before(&|| Arc::strong_count(&turn.unread) >= 3);
            let kept = act(turn);
            let ended = waits && ends_before(&|| work.is_finished());
            // A caller that still waits gets the turn, so that the test ends.
            drop(kept);
            (work.join().unwrap(), ended)
        })
    }

    /// A caller that waited for one that could not find the file does not look for it at the same path.
    #[test]
    fn a_caller_that_waited_does_not_try_a_missing_file_again() {
        set_file_reader(read_scan_files_again);
        let key = "scan-gone-turn";
        let missing = placed(key);
        let read = |p: &PlacedDocument| read_in_turn(p, &preview_only(), || {}).is_some();
        let tell = |turn: ReadTurn| {
            let _ = turn.unread.set(Unread::File(file_try(&placed(key))));
            None
        };
        assert_eq!(while_waiting(key, || read(&missing), tell), (false, true));
        assert_eq!(scan_tries(key), 0, "the reader it waited for tried the path");
        let mut moved = missing.clone();
        moved.link.path = "/art/moved.vectorcraft".into();
        assert_eq!(while_waiting(key, || read(&moved), tell), (false, true));
        assert_eq!(scan_tries(key), 1, "another path is tried");
        assert!(!read(&missing));
        assert_eq!(scan_tries(key), 2, "a caller that waited for none tries it");
    }

    /// A caller that waits for a read stops waiting when the work around it is canceled.
    #[test]
    fn a_canceled_caller_does_not_wait_for_the_read_of_another() {
        let key = "scan-canceled-turn";
        let token = crate::cancel::CancelToken::new();
        let read = || crate::cancel::scope(&token, None, || read_in_turn(&placed(key), &preview_only(), || {}).is_some());
        let cancel = |turn: ReadTurn| {
            token.cancel();
            Some(turn)
        };
        assert_eq!(while_waiting(key, read, cancel), (false, true));
    }

    /// The scan kept of a file stays complete when the cache lets go of the art and the bytes of a file
    /// placed in it. It is not complete once that file could not be read again, and keeps its inks. It is
    /// complete again once the file is read.
    #[test]
    fn a_kept_scan_is_not_complete_while_a_nested_file_cannot_be_read_again() {
        set_file_reader(read_scan_files_again);
        let (outer_key, inner_key) = ("scan-returns-outer", "scan-returns");
        let swatch = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let shown = |id: u64, key: &str| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));
        let inner = placed(inner_key);
        let bytes = Arc::new(inner_key.as_bytes().to_vec());
        prime(&inner, bytes.clone(), (inks_file(vec![swatch("Inner")]), Node::group(NodeId(62), vec![]), frame));
        full().push((inner_key.into(), inner.link.path.clone(), bytes));
        let mut file = inks_file(vec![swatch("Outer")]);
        file.images.insert(inner_key.into(), preview_only());
        let blob = ImageBlob::new("application/json", outer_key.as_bytes().to_vec());
        prime(&placed(outer_key), blob.bytes.clone(), (file, Node::group(NodeId(60), vec![shown(61, inner_key)]), frame));
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(outer_key.into(), blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, outer_key)])).unwrap();
        let want = [swatch("Outer"), swatch("Inner")];
        assert!(host.placed_swatches(PlacedFiles::Every).complete);

        full().retain(|(key, _, _)| key != inner_key);
        cache().remove(inner_key, false);
        let let_go = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(let_go.swatches, want);
        assert!(let_go.complete, "nothing has tried the file");

        assert!(full_bytes(&inner, &preview_only()).is_none(), "the file is gone");
        assert!(!let_go.sources.nested_unchanged());
        let gone = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(gone.swatches, want);
        assert_eq!((gone.complete, gone.unread.len()), (false, 1));

        SCAN_RETURNED.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut copy = inner.clone();
        copy.link.path = "/art/copy.vectorcraft".into();
        assert!(full_bytes(&copy, &preview_only()).is_some(), "a copy of the file is read");
        assert!(host.placed_swatches(PlacedFiles::Held).complete, "the bytes at hand show for each path");
        full().retain(|(key, _, _)| key != inner_key);
        assert!(!host.placed_swatches(PlacedFiles::Held).complete, "the file is still gone from its own path");

        assert!(full_bytes(&inner, &preview_only()).is_some(), "the file is back");
        let back = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(back.swatches, want);
        assert_eq!((back.complete, back.unread.len()), (true, 0));
    }

    /// A file read again under the name that art shown elsewhere gives it is the one its own file places.
    #[test]
    fn a_file_is_noted_unreadable_under_the_key_it_is_placed_by() {
        assert_eq!(file_key("inner"), "inner");
        assert_eq!(file_key(&placed("inner").within(&placed("outer"), None).key), "inner");
        let deep = placed("inner").within(&placed("middle").within(&placed("outer"), None), None);
        assert_eq!(file_key(&deep.key), "inner");
    }

    /// A scan of every file waits for the caller that is reading a file, and takes that read.
    #[test]
    fn a_scan_of_every_file_waits_for_a_read_of_the_same_file() {
        let key = "scan-in-turn";
        let swatch = Swatch { name: "Turn Ink".into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        let bytes = blob.bytes.clone();
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(key.into(), blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::new(NodeId(80), NodeKind::PlacedDocument(Box::new(placed(key))))).unwrap();

        let turn = ReadTurn::wait(key, || panic!("no other caller reads the file")).expect("the turn");
        let found = std::thread::scope(|threads| {
            let scan = threads.spawn(|| host.placed_swatches(PlacedFiles::Every));
            // The turn and the list of files being read hold one each, and a caller that waits holds one.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while Arc::strong_count(&turn.unread) < 3 && !scan.is_finished() {
                if std::time::Instant::now() >= deadline {
                    panic!("the scan neither waits for the read nor ends");
                }
                std::thread::yield_now();
            }
            assert!(!scan.is_finished(), "the scan waits");
            let read = (inks_file(vec![swatch.clone()]), Node::group(NodeId(60), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
            prime(&placed(key), bytes, read);
            drop(turn);
            scan.join().unwrap()
        });
        assert_eq!(found.swatches, [swatch]);
        assert!(found.complete);
    }

    /// With the most scans kept, a scan of every file replaces the one used longest ago, and a scan of the
    /// files held is kept only in place of one whose bytes are gone.
    #[test]
    fn a_full_list_of_scans_lets_go_of_the_one_used_longest_ago() {
        let mut scans = Scans::default();
        let key = |i: usize| scan_key(&format!("scan-{i}"));
        let scan = |bytes: &Arc<Vec<u8>>| Arc::new((Arc::downgrade(bytes), FileScan::default()));
        let mut held: Vec<Arc<Vec<u8>>> = (0..MAX_SCANS).map(|_| Arc::new(vec![0])).collect();
        for (i, bytes) in held.iter().enumerate() {
            assert!(scans.insert(key(i), scan(bytes), false));
        }
        assert!(scans.get(&key(0)).is_some());

        let more = Arc::new(vec![1]);
        assert!(!scans.insert(key(MAX_SCANS), scan(&more), false));
        assert!(scans.insert(key(MAX_SCANS), scan(&more), true));
        assert_eq!(scans.kept.len(), MAX_SCANS);
        assert!(scans.get(&key(MAX_SCANS)).is_some(), "the new scan");
        assert!(scans.get(&key(0)).is_some(), "the scan used since");
        assert!(scans.get(&key(1)).is_none(), "the scan used longest ago");

        held.pop();
        assert!(scans.insert(key(MAX_SCANS + 1), scan(&more), false));
        assert!(scans.get(&key(MAX_SCANS - 1)).is_none(), "its bytes are gone");
        assert!(scans.get(&key(2)).is_some());
    }

    /// When the swatch budget is exceeded, scans without live buffers go first. The remaining scans go
    /// in order of last use, except those to keep.
    #[test]
    fn scans_of_other_files_go_until_the_swatches_kept_are_few_enough() {
        let mut scans = Scans::default();
        let key = scan_key;
        let ink = |i: usize| Swatch { name: format!("Ink {i}"), paint: Paint::solid(Color::BLACK), global: true, spot: true };
        let scan = |bytes: &Arc<Vec<u8>>| {
            let list: Shared<Vec<Swatch>> = (0..10).map(ink).collect::<Vec<_>>().into();
            let file = |at| FileInks { at, key: format!("file-{at}"), depth: 0, paths: vec![], swatches: Some((list.clone(), Default::default())) };
            Arc::new((Arc::downgrade(bytes), FileScan { files: vec![file(1), file(2)], ..FileScan::default() }))
        };
        let held = Arc::new(vec![0]);
        let gone = Arc::new(vec![1]);
        for name in ["placed", "older"] {
            assert!(scans.insert(key(name), scan(&held), true));
        }
        let mut other_folder = key("placed");
        other_folder.2 = Some("/other/".into());
        assert!(scans.insert(other_folder.clone(), scan(&held), true));
        let mut with_brushes = key("placed");
        with_brushes.1 = true;
        assert!(scans.insert(with_brushes.clone(), scan(&held), true));
        assert!(scans.insert(key("newer"), scan(&held), true));
        assert!(scans.insert(key("gone"), scan(&gone), true));
        assert!(scans.get(&key("placed")).is_some());
        assert_eq!(scans.swatches(), 60, "a list that two files share counts once");
        drop(gone);
        let keeps = |key: &ScanKey| key.0 == "placed" && key.2.as_deref() == Some("/art/");
        let kept = |scans: &Scans| {
            let mut names: Vec<_> = scans.kept.keys().map(|(name, ..)| name.clone()).collect();
            names.sort();
            names
        };
        scans.trim(60, &keeps);
        assert_eq!(kept(&scans), ["gone", "newer", "older", "placed", "placed", "placed"]);
        scans.trim(59, &keeps);
        assert_eq!(kept(&scans), ["newer", "older", "placed", "placed", "placed"]);
        scans.trim(40, &keeps);
        assert_eq!(kept(&scans), ["newer", "placed", "placed", "placed"]);
        scans.trim(30, &keeps);
        assert_eq!(kept(&scans), ["newer", "placed", "placed"]);
        assert!(!scans.kept.contains_key(&other_folder));
        scans.trim(0, &keeps);
        assert_eq!(scans.kept.len(), 2);
        assert!(scans.kept.contains_key(&key("placed")));
        assert!(scans.kept.contains_key(&with_brushes));
    }

    /// Past the most swatches, a scan of the files held is kept only for a file that has one already.
    #[test]
    fn a_scan_of_the_files_held_is_not_added_to_too_many_swatches() {
        let mut scans = Scans::default();
        let key = scan_key;
        let bytes = Arc::new(vec![0]);
        let scan = || Arc::new((Arc::downgrade(&bytes), FileScan::default()));
        assert!(scans.insert(key("many"), scan(), false));
        scans.kept.get_mut(&key("many")).unwrap().swatches = MAX_KEPT_SWATCHES + 1;
        assert!(!scans.insert(key("other"), scan(), false));
        assert!(scans.insert(key("other"), scan(), true), "a scan of every file");
        assert!(scans.insert(key("many"), scan(), false), "its own scan is replaced");
        assert_eq!(scans.swatches(), 0);
        assert!(scans.insert(key("third"), scan(), false));
    }

    /// The image of a file of which only the preview is stored.
    fn preview_only() -> ImageBlob {
        let mut blob = ImageBlob::new("image/png", vec![0]);
        blob.proxy = Some(blob.bytes.clone());
        blob
    }

    /// A 40 x 20 file with `swatches`.
    fn inks_file(swatches: Vec<Swatch>) -> Document {
        let mut d = Document::new(40.0, 20.0);
        d.layers.clear();
        (d.swatches, d.swatch_groups) = (swatches.into(), Default::default());
        d
    }

    /// A file whose full bytes are dropped while the files placed in it are read is drawn from its
    /// preview, so it brings no swatch and does not define an ink that another file uses.
    #[test]
    fn a_file_dropped_while_its_nested_files_are_read_brings_no_swatch() {
        set_file_reader(read_scan_files_again);
        let swatch = |name: &str, k: f32| Swatch { name: name.into(), paint: Paint::solid(Color::gray(k)), global: true, spot: true };
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let shown = |id: u64, key: &str| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));

        let mut outer = inks_file(vec![swatch("Dropped", 0.6), swatch("Shared", 0.6)]);
        outer.images.insert("scan-inner".into(), preview_only());
        let bytes = Arc::new(b"scan-outer".to_vec());
        prime(&placed("scan-outer"), bytes.clone(), (outer, Node::group(NodeId(60), vec![shown(61, "scan-inner")]), frame));
        full().push(("scan-outer".into(), placed("scan-outer").link.path, bytes));

        let mut host = Document::new(100.0, 100.0);
        let other = ImageBlob::new("application/json", b"scan-other".to_vec());
        let read = (inks_file(vec![swatch("Shared", 0.5)]), Node::group(NodeId(62), vec![]), frame);
        host.keep_placed_read(&placed("scan-other"), other.bytes.clone(), read);
        host.images.insert("scan-other".into(), other);
        host.images.insert("scan-outer".into(), preview_only());
        let layer = host.layers[0].id;
        // The scan looks in the file placed last first.
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, "scan-other"), shown(82, "scan-outer")])).unwrap();

        let found = host.placed_swatches(PlacedFiles::Drawn);
        assert!(!full().iter().any(|(key, _, _)| key == "scan-outer"), "the nested read dropped the file");
        assert_eq!(found.swatches, [swatch("Shared", 0.5)]);
        assert!(!found.complete);
    }

    /// A scan of the files held reads none and is complete only when each is held; one of a document
    /// whose images are no placed file is complete.
    #[test]
    fn a_scan_of_the_held_files_reads_none_and_tells_whether_one_is_missing() {
        set_file_reader(read_scan_files_again);
        let mut host = Document::new(100.0, 100.0);
        host.images.insert("photo".into(), ImageBlob::new("image/png", vec![1]));
        assert!(host.placed_swatches(PlacedFiles::Held).complete, "no placed file");
        host.images.insert("scan-unread".into(), preview_only());
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::new(NodeId(80), NodeKind::PlacedDocument(Box::new(placed("scan-unread"))))).unwrap();
        let found = host.placed_swatches(PlacedFiles::Held);
        assert!(!found.complete, "the file has not been read");
        assert_eq!(found.sources.cached(), [false]);
        assert!(!full().iter().any(|(key, _, _)| key == "scan-unread"), "the scan read no file");
    }

    /// A scan of the files held reads no nested file, and finds its ink once another caller has read it.
    #[test]
    fn a_scan_of_the_held_files_finds_a_nested_ink_once_its_file_has_been_read() {
        set_file_reader(read_scan_files_again);
        let swatch = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let shown = |id: u64, key: &str| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));
        let mut file = inks_file(vec![swatch("Outer")]);
        file.images.insert("scan-shown-inner".into(), preview_only());
        let blob = ImageBlob::new("application/json", b"scan-shown-outer".to_vec());
        prime(&placed("scan-shown-outer"), blob.bytes.clone(), (file, Node::group(NodeId(60), vec![shown(61, "scan-shown-inner")]), frame));
        let mut host = Document::new(100.0, 100.0);
        host.images.insert("scan-shown-outer".into(), blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, "scan-shown-outer")])).unwrap();

        let found = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(found.swatches, [swatch("Outer")]);
        assert!(!found.complete, "the nested file has not been read");
        assert!(!full().iter().any(|(key, _, _)| key == "scan-shown-inner"), "the scan read no file");

        let inner = placed("scan-shown-inner");
        let bytes = full_bytes(&inner, &preview_only()).expect("the nested file is read");
        prime(&inner, bytes, (inks_file(vec![swatch("Inner")]), Node::group(NodeId(62), vec![]), frame));
        let found = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(found.swatches.len(), 2);
        assert!(found.swatches.contains(&swatch("Inner")) && found.swatches.contains(&swatch("Outer")));
        assert!(found.complete);
    }

    /// A canceled scan of every file stops before the next file and is not complete. A scan that
    /// reads no file from disk is not stopped.
    #[test]
    fn a_canceled_scan_reads_no_further_file() {
        let swatch = Swatch { name: "Held Ink".into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let mut host = Document::new(100.0, 100.0);
        let blob = ImageBlob::new("application/json", b"scan-canceled".to_vec());
        let read = (inks_file(vec![swatch.clone()]), Node::group(NodeId(60), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
        host.keep_placed_read(&placed("scan-canceled"), blob.bytes.clone(), read);
        host.images.insert("scan-canceled".into(), blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::new(NodeId(80), NodeKind::PlacedDocument(Box::new(placed("scan-canceled"))))).unwrap();
        let token = crate::cancel::CancelToken::new();
        token.cancel();
        let scan = |files| crate::cancel::scope(&token, None, || host.placed_swatches(files));
        let every = scan(PlacedFiles::Every);
        assert!(every.swatches.is_empty() && !every.complete);
        let held = scan(PlacedFiles::Held);
        assert_eq!(held.swatches, [swatch]);
        assert!(held.complete);
    }

    /// The inks of a file scanned in full stay in a scan of the held files after the cache lets go of
    /// the file's art and of the files placed in it, while the file's bytes are the ones scanned.
    #[test]
    fn a_held_scan_keeps_the_inks_of_a_file_whose_art_was_let_go() {
        let swatch = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let shown = |id: u64, key: &str| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));
        let blob = |bytes: &[u8]| ImageBlob::new("application/json", bytes.to_vec());
        let (inner, outer) = (blob(b"scan-let-go-inner"), blob(b"scan-let-go"));
        prime(&placed("scan-let-go-inner"), inner.bytes.clone(), (inks_file(vec![swatch("Inner")]), Node::group(NodeId(61), vec![]), frame));
        let mut file = inks_file(vec![swatch("Outer"), swatch("Own")]);
        file.images.insert("scan-let-go-inner".into(), inner);
        let art = Node::group(NodeId(60), vec![shown(62, "scan-let-go-inner")]);
        prime(&placed("scan-let-go"), outer.bytes.clone(), (file, art, frame));

        let mut host = Document::new(100.0, 100.0);
        host.images.insert("scan-let-go".into(), outer);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, "scan-let-go")])).unwrap();
        let let_go = || ["scan-let-go", "scan-let-go-inner"].iter().for_each(|key| cache().remove(key, false));
        assert!(host.placed_swatches(PlacedFiles::Every).complete);
        let_go();
        let found = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(found.swatches, [swatch("Outer"), swatch("Own"), swatch("Inner")]);
        assert!(found.complete && found.unread.is_empty());

        host.swatches.push(swatch("Own"));
        assert_eq!(host.placed_swatches(PlacedFiles::Held).swatches, [swatch("Outer"), swatch("Inner")], "the document's own ink");
        host.images.insert("scan-let-go".into(), blob(b"scan-let-go"));
        let found = host.placed_swatches(PlacedFiles::Held);
        assert!(found.swatches.is_empty(), "other bytes");
        assert_eq!(found.unread.len(), 1);
    }

    /// A file placed in a document and also in another file placed there has a buffer in each, and one read
    /// of the two is kept. Scans of the files read already find it for both, and keep the swatches after the
    /// read and the other buffer are let go, also for a document with a buffer of its own.
    #[test]
    fn a_scan_finds_the_read_of_a_file_held_in_two_buffers() {
        let swatch = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let (outer_key, shared_key) = ("scan-two-buffers-outer", "scan-two-buffers");
        let shown = |id: u64, key: &str| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));
        let blob = |key: &str| ImageBlob::new("application/json", key.as_bytes().to_vec());
        let (own, inner) = (blob(shared_key), blob(shared_key));
        prime(&placed(shared_key), inner.bytes.clone(), (inks_file(vec![swatch("Shared")]), Node::group(NodeId(61), vec![]), frame));
        let mut file = inks_file(vec![swatch("Outer")]);
        file.images.insert(shared_key.into(), inner);
        let outer = blob(outer_key);
        prime(&placed(outer_key), outer.bytes.clone(), (file, Node::group(NodeId(60), vec![shown(62, shared_key)]), frame));
        let mut host = Document::new(100.0, 100.0);
        host.images.extend([(outer_key.to_owned(), outer), (shared_key.to_owned(), own)]);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, outer_key), shown(82, shared_key)])).unwrap();

        for files in [PlacedFiles::Read, PlacedFiles::Held] {
            let found = host.placed_swatches(files);
            assert_eq!(found.swatches.len(), 2, "{files:?}");
            assert_eq!((found.complete, found.unread.len()), (true, 0), "{files:?}");
        }

        [outer_key, shared_key].iter().for_each(|key| cache().remove(key, false));
        let mut other = host.clone();
        other.images.insert(shared_key.into(), blob(shared_key));
        for (what, d) in [("the scanned document", &host), ("another buffer", &other)] {
            let found = d.placed_swatches(PlacedFiles::Held);
            assert_eq!((found.swatches.len(), found.complete), (2, true), "{what}");
        }
    }

    /// The [`ScanKey`] of the file `key` read from where [`placed`] places it.
    fn scan_key(key: &str) -> ScanKey {
        (key.to_owned(), false, Some("/art/".to_owned()))
    }

    /// A scan with nested files follows the folder of the current read. When no read is available,
    /// a scan from either linked folder can supply the swatches.
    #[test]
    fn a_scan_of_a_file_with_files_placed_in_it_is_for_the_folder_it_was_read_from() {
        let [outer_key, child_key] = ["scan-by-folder-outer", "scan-by-folder-child"];
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let blob = |key: &str| ImageBlob::new("application/json", key.as_bytes().to_vec());
        let swatch = Swatch { name: "Child".into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let child = blob(child_key);
        prime(&placed(child_key), child.bytes.clone(), (inks_file(vec![swatch]), Node::group(NodeId(60), vec![]), frame));
        let mut outer = inks_file(vec![]);
        outer.images.insert(child_key.into(), child);
        let shown = Node::new(NodeId(71), NodeKind::PlacedDocument(Box::new(placed(child_key))));
        let outer_blob = blob(outer_key);
        let art = Node::group(NodeId(70), vec![Arc::new(shown)]);
        prime(&placed(outer_key), outer_blob.bytes.clone(), (outer.clone(), art.clone(), frame));

        let host = |paths: &[&str]| {
            let mut d = Document::new(100.0, 100.0);
            d.images.insert(outer_key.into(), outer_blob.clone());
            let layer = d.layers[0].id;
            for (id, path) in (80..).zip(paths) {
                let p = PlacedDocument { link: LinkInfo::new(*path), ..placed(outer_key) };
                d.insert(Some(layer), usize::MAX, Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)))).unwrap();
            }
            d
        };
        let (here, there) = ("/art/logo.vectorcraft", "/other/logo.vectorcraft");
        assert!(host(&[here]).placed_swatches(PlacedFiles::Held).complete);
        [outer_key, child_key].iter().for_each(|key| cache().remove(key, false));
        for (paths, held) in [(&[here][..], true), (&[here, there], true), (&[there, here], true), (&[there], false)] {
            let found = host(paths).placed_swatches(PlacedFiles::Held);
            assert_eq!((found.swatches.len(), found.complete), (usize::from(held), held), "{paths:?}");
        }

        let first = PlacedDocument { link: LinkInfo::new(there), ..placed(outer_key) };
        prime(&first, outer_blob.bytes.clone(), (outer, art, frame));
        let found = host(&[there, here]).placed_swatches(PlacedFiles::Held);
        assert_eq!((found.swatches.len(), found.complete), (0, false));
    }

    /// Two documents hold equal bytes of a file in a buffer each. The second one finds the scan that the first
    /// one kept, also after the first one closes. So does one that places it from another folder, as no files are
    /// placed in the file.
    #[test]
    fn a_scan_found_by_another_document_stays_when_the_first_one_closes() {
        let key = "scan-found-by-another-document";
        let swatch = Swatch { name: "Shared".into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let host = |path: &str| {
            let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
            let mut d = Document::new(100.0, 100.0);
            d.images.insert(key.into(), blob.clone());
            let layer = d.layers[0].id;
            let p = PlacedDocument { link: LinkInfo::new(path), ..placed(key) };
            d.insert(Some(layer), 0, Node::new(NodeId(81), NodeKind::PlacedDocument(Box::new(p)))).unwrap();
            (d, blob)
        };
        let here = "/art/logo.vectorcraft";
        let [(first, blob), (second, _), (elsewhere, _)] = [host(here), host(here), host("/other/logo.vectorcraft")];
        prime(&placed(key), blob.bytes.clone(), (inks_file(vec![swatch]), Node::group(NodeId(60), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)));
        assert!(first.placed_swatches(PlacedFiles::Held).complete);
        cache().remove(key, false);
        assert!(second.placed_swatches(PlacedFiles::Held).complete);
        assert!(elsewhere.placed_swatches(PlacedFiles::Held).complete, "from another folder");
        drop((first, blob));
        let found = second.placed_swatches(PlacedFiles::Held);
        assert_eq!((found.swatches.len(), found.complete), (1, true));
    }

    /// A scan of a buffer equal to that of the kept scan keeps the scan for both, and one of them is enough.
    #[test]
    fn a_scan_is_kept_for_each_equal_buffer() {
        let key = scan_key("scan-of-two-documents");
        let [first, second] = [0, 1].map(|_| Arc::new(b"scan-of-two-documents".to_vec()));
        let scan = FileScan { complete: true, ..FileScan::default() };
        keep_scan(key.clone(), Arc::downgrade(&first), &scan, true);
        keep_scan(key.clone(), Arc::downgrade(&second), &scan, true);
        drop(first);
        let kept = scans().get(&key).unwrap();
        assert!(kept.1.complete && Weak::ptr_eq(&kept.0, &Arc::downgrade(&second)));

        // The buffer of a partial scan is kept with the complete scan that takes its place.
        let key = scan_key("scan-completed-by-another-document");
        let [first, second] = [0, 1].map(|_| Arc::new(b"scan-completed-by-another-document".to_vec()));
        keep_scan(key.clone(), Arc::downgrade(&first), &FileScan::default(), true);
        keep_scan(key.clone(), Arc::downgrade(&second), &scan, true);
        drop(second);
        let kept = scans().get(&key).unwrap();
        assert!(kept.1.complete && Weak::ptr_eq(&kept.0, &Arc::downgrade(&first)));
    }

    #[test]
    fn a_complete_held_scan_keeps_inks_after_the_art_is_let_go() {
        let key = "scan-held-let-go";
        let swatch = Swatch { name: "Held Ink".into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        let read = (inks_file(vec![swatch.clone()]), Node::group(NodeId(60), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
        prime(&placed(key), blob.bytes.clone(), read);

        let mut host = Document::new(100.0, 100.0);
        host.images.insert(key.into(), blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::new(NodeId(80), NodeKind::PlacedDocument(Box::new(placed(key))))).unwrap();
        let first = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(first.swatches, [swatch]);
        assert!(first.complete);

        cache().remove(key, false);
        let second = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(second.swatches, first.swatches);
        assert!(second.complete);
    }

    /// The inks of a file that places one which cannot be read stay too, in a scan that is not complete.
    /// Reading the files that one scan names reads no other.
    #[test]
    fn a_held_scan_keeps_the_inks_of_a_file_that_was_read_in_part() {
        set_file_reader(read_scan_files_again);
        let swatch = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::gray(0.5)), global: true, spot: true };
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let shown = |id: u64, key: &str| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));
        let mut file = inks_file(vec![swatch("Read")]);
        file.images.insert("scan-gone".into(), preview_only());
        let blob = ImageBlob::new("application/json", b"scan-part".to_vec());
        prime(&placed("scan-part"), blob.bytes.clone(), (file, Node::group(NodeId(60), vec![shown(61, "scan-gone")]), frame));

        let mut host = Document::new(100.0, 100.0);
        host.images.insert("scan-part".into(), blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, "scan-part")])).unwrap();
        let unread = host.placed_swatches(PlacedFiles::Held).unread;
        assert_eq!(unread.len(), 1);
        host.read_placed_files(&[], &mut |_, _| {});
        cache().remove("scan-part", false);
        assert!(host.placed_swatches(PlacedFiles::Held).swatches.is_empty(), "no file was named");

        let blob = host.images["scan-part"].clone();
        let mut file = inks_file(vec![swatch("Read")]);
        file.images.insert("scan-gone".into(), preview_only());
        prime(&placed("scan-part"), blob.bytes, (file, Node::group(NodeId(60), vec![shown(61, "scan-gone")]), frame));
        host.read_placed_files(&unread, &mut |_, _| {});
        cache().remove("scan-part", false);
        let found = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(found.swatches, [swatch("Read")]);
        assert_eq!((found.complete, found.unread), (false, unread));
    }

    #[test]
    fn reading_a_requested_file_counts_nested_files_in_earlier_held_files() {
        set_file_reader(read_scan_files_again);
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let shown = |id, p: PlacedDocument| Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)));
        let blob = ImageBlob::new("application/json", b"leaf".to_vec());
        let mut first = inks_file(vec![]);
        let mut children = Vec::new();
        for i in 0..MAX_PLACED_READS {
            let p = placed(&format!("scan-budget-child-{i}"));
            first.images.insert(p.key.clone(), blob.clone());
            first.keep_placed_read(&p, blob.bytes.clone(), (inks_file(vec![]), Node::group(NodeId(0), vec![]), frame));
            children.push(Arc::new(shown(i as u64 + 1, p)));
        }

        let extra = placed("scan-budget-extra");
        let preview = preview_only();
        let mut second = inks_file(vec![]);
        second.images.insert(extra.key.clone(), preview.clone());

        let mut host = Document::new(100.0, 100.0);
        let first_file = placed("scan-budget-first");
        let second_file = placed("scan-budget-second");
        host.images.insert(first_file.key.clone(), blob.clone());
        host.images.insert(second_file.key.clone(), blob.clone());
        host.keep_placed_read(&first_file, blob.bytes.clone(), (first, Node::group(NodeId(0), children), frame));
        host.keep_placed_read(&second_file, blob.bytes, (second, shown(1, extra.clone()), frame));
        let layer = host.layers[0].id;
        // The scan visits the last placement first.
        let group = Node::group(NodeId(80), vec![Arc::new(shown(81, second_file)), Arc::new(shown(82, first_file))]);
        host.insert(Some(layer), 0, group).unwrap();

        let unread = host.placed_swatches(PlacedFiles::Held).unread;
        assert_eq!(unread.len(), 1);
        let mut scanned = Vec::new();
        host.read_placed_files(&unread, &mut |id, scan| scanned.push((id, scan)));
        let cut = PlacedScan { complete: false, found: 1, after: MAX_PLACED_READS, limited: true };
        assert_eq!(scanned, [(unread[0], cut)]);
        assert!(full_bytes_cached(&extra, &preview).is_none());

        // Without the first file, no other nested file comes before those of the second.
        host.remove(NodeId(82)).unwrap();
        let freed = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(freed.unread, unread);
        let after: Vec<_> = freed.unread_scans.iter().map(|scan| (scan.after, scan.found)).collect();
        assert_eq!(after, [(0, 1)]);
    }

    #[test]
    fn a_partial_held_scan_keeps_nested_inks_after_the_nested_art_is_let_go() {
        let outer_key = "scan-part-outer-stored";
        let nested_key = "scan-part-nested-stored";
        let other_key = "scan-part-nested-other";
        let missing_key = "scan-part-nested-missing";
        let ink = |gray| Swatch { name: "Nested Ink".into(), paint: Paint::solid(Color::gray(gray)), global: true, spot: true };
        let swatch = ink(0.5);
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let shown = |id, key| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));
        let nested = ImageBlob::new("application/json", nested_key.as_bytes().to_vec());
        let read = (inks_file(vec![swatch.clone()]), Node::group(NodeId(60), vec![]), frame);
        prime(&placed(nested_key), nested.bytes.clone(), read);
        let other = ImageBlob::new("application/json", other_key.as_bytes().to_vec());
        let read = (inks_file(vec![ink(0.25)]), Node::group(NodeId(61), vec![]), frame);
        prime(&placed(other_key), other.bytes.clone(), read);

        let mut outer = inks_file(vec![]);
        outer.images.insert(nested_key.into(), nested);
        outer.images.insert(other_key.into(), other);
        outer.images.insert(missing_key.into(), preview_only());
        let blob = ImageBlob::new("application/json", outer_key.as_bytes().to_vec());
        // The scan visits the last placement first, so its ink wins.
        let art = Node::group(NodeId(70), vec![shown(71, other_key), shown(72, missing_key), shown(73, nested_key)]);
        prime(&placed(outer_key), blob.bytes.clone(), (outer, art, frame));

        let mut host = Document::new(100.0, 100.0);
        host.images.insert(outer_key.into(), blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, outer_key)])).unwrap();
        let first = host.placed_swatches(PlacedFiles::Every);
        assert_eq!(first.swatches, [swatch]);
        assert!(!first.complete);

        cache().remove(nested_key, false);
        let found = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(found.swatches, first.swatches);
        assert!(!found.complete);
    }

    /// Of the files placed in one file that define an ink of one name, the one looked in first counts as
    /// soon as it can be read, also while another file placed there stays missing. Its inks, with those of
    /// the file placed in it, keep their place in the order after its art is let go.
    #[test]
    fn a_partial_scan_takes_the_first_definition_once_its_file_can_be_read() {
        let keys @ [outer_key, first_key, child_key, second_key, missing_key] =
            ["scan-order-outer", "scan-order-first", "scan-order-child", "scan-order-second", "scan-order-missing"];
        let ink = |name: &str, gray, spot| Swatch { name: name.into(), paint: Paint::solid(Color::gray(gray)), global: true, spot };
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let shown = |id, key| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));
        let blob = |key: &str| ImageBlob::new("application/json", key.as_bytes().to_vec());

        let second = blob(second_key);
        let read = (inks_file(vec![ink("Shared", 0.25, false), ink("Second", 0.25, true)]), Node::group(NodeId(60), vec![]), frame);
        prime(&placed(second_key), second.bytes.clone(), read);
        let mut outer = inks_file(vec![]);
        outer.images.insert(first_key.into(), preview_only());
        outer.images.insert(second_key.into(), second);
        outer.images.insert(missing_key.into(), preview_only());
        let outer_blob = blob(outer_key);
        // The scan visits the last placement first.
        let art = Node::group(NodeId(70), vec![shown(71, missing_key), shown(72, second_key), shown(73, first_key)]);
        prime(&placed(outer_key), outer_blob.bytes.clone(), (outer, art, frame));

        let mut host = Document::new(100.0, 100.0);
        host.images.insert(outer_key.into(), outer_blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, outer_key)])).unwrap();
        let found = host.placed_swatches(PlacedFiles::Every);
        assert_eq!(found.swatches, [ink("Shared", 0.25, false), ink("Second", 0.25, true)]);
        assert!(!found.complete);
        let (unread, read) = (found.unread, found.read);
        assert_eq!((unread.len(), read.len()), (1, 2), "the outer file and the second one were read");

        let child = blob(child_key);
        prime(&placed(child_key), child.bytes.clone(), (inks_file(vec![ink("Child", 0.5, true)]), Node::group(NodeId(61), vec![]), frame));
        let mut first = inks_file(vec![ink("Shared", 0.5, true)]);
        first.images.insert(child_key.into(), child);
        let bytes = Arc::new(first_key.as_bytes().to_vec());
        prime(&placed(first_key), bytes.clone(), (first, Node::group(NodeId(62), vec![shown(63, child_key)]), frame));
        full().push((first_key.into(), placed(first_key).link.path, bytes));

        let want = [ink("Shared", 0.5, true), ink("Child", 0.5, true), ink("Second", 0.25, true)];
        let found = host.placed_swatches(PlacedFiles::Held);
        assert_eq!(found.swatches, want);
        assert!(!found.complete);
        assert_eq!((found.unread, found.read.len()), (unread, 4), "the first file and its child were read too");
        assert!(read.iter().all(|file| found.read.contains(file)), "the files read before keep their numbers");

        let key = scan_key(outer_key);
        let kept = scans().get(&key).unwrap();
        for let_go in [&keys[1..2], &keys[1..4], &keys[..]] {
            let_go.iter().for_each(|key| cache().remove(key, false));
            let found = host.placed_swatches(PlacedFiles::Held);
            assert_eq!(found.swatches, want, "without the art of {let_go:?}");
            assert!(!found.complete, "without the art of {let_go:?}");
            let repeated = scans().get(&key).unwrap();
            assert!(Arc::ptr_eq(&kept, &repeated));
        }
    }

    /// What an earlier scan found goes where the file it was found in is, as far as the limit on nested
    /// files allows.
    #[test]
    fn a_scan_filled_in_from_an_earlier_one_keeps_its_order_and_the_limit() {
        let file = |at, depth, read: bool| FileInks { at, key: String::new(), depth, paths: Vec::new(), swatches: read.then(Default::default) };
        let scan = |files| FileScan { files, ..FileScan::default() };
        let order = |scan: &FileScan| -> Vec<(u64, bool)> { scan.files.iter().map(|file| (file.at, file.swatches.is_some())).collect() };
        // 2 and 5 are placed in 1, and 3 and 4 in 2.
        let earlier = scan(vec![file(1, 0, true), file(2, 1, true), file(3, 2, true), file(4, 2, false), file(5, 1, true)]);
        let now = scan(vec![file(1, 0, true), file(2, 1, false), file(5, 1, false), file(6, 1, true)]);

        let mut all = now.clone();
        all.fill_from(&earlier, 5);
        assert_eq!(order(&all), [(1, true), (2, true), (3, true), (4, false), (5, true), (6, true)]);
        assert!(!all.limited);
        let mut some = now;
        some.fill_from(&earlier, 2);
        assert_eq!(order(&some), [(1, true), (2, true), (3, true)]);
        assert!(some.limited);
    }

    #[test]
    fn a_cached_complete_scan_keeps_only_the_first_swatches_in_file_order() {
        let name = |name: &str, spot| Swatch { name: name.into(), paint: Paint::solid(Color::BLACK), global: true, spot };
        let first = name("Shared", true);
        let grouped = name("Grouped", true);
        let last = name("Last", true);
        let file = |at, depth, swatches: Vec<Swatch>, groups: Vec<SwatchGroup>| FileInks {
            at,
            key: format!("scan-compact-{at}"),
            depth,
            paths: if depth == 0 { Vec::new() } else { vec![format!("/art/compact-{at}.vectorcraft")] },
            swatches: Some((swatches.into(), groups.into())),
        };
        let group = SwatchGroup { name: "Inks".into(), swatches: vec![name("Shared", false), grouped.clone()] };
        let root = file(1, 0, vec![first.clone()], vec![group]);
        let child = file(2, 1, vec![name("Grouped", false), last.clone()], vec![]);
        let leaf = file(3, 2, vec![name("Last", false)], vec![]);
        let blob = ImageBlob::new("application/json", b"scan-compact-complete".to_vec());
        let key = scan_key("scan-compact-complete");
        let placed = PlacedFile { links: vec![placed(&key.0)], blob, kept: None, depth: 0, within: 0 };
        let scan = FileScan { files: vec![root, child, leaf], complete: true, limited: false };
        keep_scan(key.clone(), Arc::downgrade(&placed.blob.bytes), &scan, true);

        let kept = scans().get(&key).unwrap();
        let files = &kept.1.files;
        assert_eq!(files.len(), 3);
        assert_eq!((files[0].at, files[0].depth, files[0].paths.len()), (1, 0, 0));
        assert_eq!((files[1].at, files[1].depth), (2, 1));
        assert_eq!(files[1].paths, ["/art/compact-2.vectorcraft"]);
        assert_eq!((files[2].at, files[2].depth), (3, 2));
        assert_eq!(files[2].paths, ["/art/compact-3.vectorcraft"]);
        let (swatches, groups) = files[0].swatches.as_ref().unwrap();
        assert_eq!(swatches.as_slice(), &[first.clone(), grouped.clone()]);
        assert!(groups.is_empty());
        let (swatches, groups) = files[1].swatches.as_ref().unwrap();
        assert_eq!(swatches.as_slice(), &[last]);
        assert!(groups.is_empty());
        let (swatches, groups) = files[2].swatches.as_ref().unwrap();
        assert!(swatches.is_empty());
        assert!(groups.is_empty());

        let prefix = placed.scanned(&key, MAX_PLACED_READS).unwrap();
        assert!(!prefix.complete);
        assert!(prefix.limited);
        assert_eq!(prefix.files.len(), 1);
        let inks: Vec<_> = prefix.files.iter().flat_map(FileInks::inks).cloned().collect();
        assert_eq!(inks, [first, grouped]);
    }

    #[test]
    fn a_cached_partial_scan_shares_equal_flat_lists() {
        let ink = |spot| Swatch { name: "Shared".into(), paint: Paint::solid(Color::BLACK), global: true, spot };
        let file = |at, swatches: Vec<Swatch>, groups: Vec<SwatchGroup>| FileInks {
            at,
            key: String::new(),
            depth: usize::from(at != 1),
            paths: Vec::new(),
            swatches: Some((swatches.into(), groups.into())),
        };
        let group = |name: &str, swatches| SwatchGroup { name: name.into(), swatches };
        let groups = |spot| vec![group("Empty", vec![]), group("Inks", vec![ink(spot)])];
        let loose = file(2, vec![ink(true)], vec![]);
        let loose_swatches = loose.swatches.as_ref().unwrap().0.clone();
        let first = file(1, vec![ink(true)], groups(true));
        let repeated = FileInks { at: 6, depth: 1, ..first.clone() };
        let files = vec![
            first,
            loose,
            file(3, vec![ink(true), ink(true)], vec![]),
            file(4, vec![ink(true)], groups(false)),
            file(5, vec![ink(true)], groups(true)),
            repeated,
        ];
        let bytes = Arc::new(b"scan-compact-partial".to_vec());
        let key = scan_key("scan-compact-partial");
        keep_scan(key.clone(), Arc::downgrade(&bytes), &FileScan { files, ..FileScan::default() }, true);

        let kept = scans().get(&key).unwrap();
        let files = &kept.1.files;
        assert_eq!(files.len(), 6);
        assert!(files.iter().all(|file| file.swatches.as_ref().unwrap().1.is_empty()));
        let first = &files[0].swatches.as_ref().unwrap().0;
        assert_eq!(first.as_slice(), &[ink(true), ink(true)]);
        assert!(Shared::ptr_eq(&loose_swatches, &files[1].swatches.as_ref().unwrap().0));
        assert!(Shared::ptr_eq(first, &files[2].swatches.as_ref().unwrap().0));
        assert_eq!(files[3].swatches.as_ref().unwrap().0.as_slice(), &[ink(true), ink(false)]);
        assert!(!Shared::ptr_eq(first, &files[4].swatches.as_ref().unwrap().0));
        assert!(Shared::ptr_eq(first, &files[5].swatches.as_ref().unwrap().0));
    }

    #[test]
    fn a_partial_scan_keeps_later_definitions_only_within_the_swatch_limit() {
        let ink = |name: &str, spot| Swatch { name: name.into(), paint: Paint::solid(Color::BLACK), global: true, spot };
        let file = |at, swatches: Vec<Swatch>, groups: Vec<SwatchGroup>| FileInks {
            at,
            key: String::new(),
            depth: usize::from(at != 1),
            paths: Vec::new(),
            swatches: Some((swatches.into(), groups.into())),
        };
        let first = ink("Shared", true);
        let second = ink("Shared", false);
        let extra = ink("Extra", true);
        let group = SwatchGroup { name: "Inks".into(), swatches: vec![second.clone()] };
        let files = vec![file(1, vec![first.clone()], Vec::new()), file(2, vec![first.clone()], Vec::new()), file(3, Vec::new(), vec![group])];
        let mut at_limit = FileScan { files, ..FileScan::default() };
        let mut over_limit = at_limit.clone();
        over_limit.files.push(file(4, vec![extra.clone()], Vec::new()));

        at_limit.compact_swatches(2);
        over_limit.compact_swatches(2);

        let (swatches, groups) = at_limit.files[2].swatches.as_ref().unwrap();
        assert_eq!(swatches.as_slice(), &[second]);
        assert!(groups.is_empty());
        assert_eq!(over_limit.files[0].inks().next(), Some(&first));
        assert!(over_limit.files[2].inks().next().is_none());
        assert_eq!(over_limit.files[3].inks().next(), Some(&extra));
    }

    #[test]
    fn a_limited_scan_keeps_new_inks_and_the_rest_of_a_cached_partial_scan() {
        let ink = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::BLACK), global: true, spot: true };
        let file = |at, depth, swatches: Option<Vec<Swatch>>| FileInks {
            at,
            key: String::new(),
            depth,
            paths: Vec::new(),
            swatches: swatches.map(|swatches| (swatches.into(), Default::default())),
        };
        let blob = ImageBlob::new("application/json", b"scan-merge-limited".to_vec());
        let key = scan_key("scan-merge-limited");
        let placed = PlacedFile { links: vec![placed(&key.0)], blob, kept: None, depth: 0, within: 0 };
        let bytes = Arc::downgrade(&placed.blob.bytes);
        let root = file(1, 0, Some(vec![]));
        let carried = file(3, 1, Some(vec![ink("Carried")]));
        let tail = file(4, 1, Some(vec![ink("Tail")]));
        let earlier = vec![root.clone(), file(2, 1, None), carried, tail];
        keep_scan(key.clone(), bytes.clone(), &FileScan { files: earlier, ..FileScan::default() }, true);

        let now = FileScan { files: vec![root, file(2, 1, Some(vec![ink("New")])), file(3, 1, None)], complete: false, limited: true };
        keep_scan(key.clone(), bytes.clone(), &now, true);
        let prefix = placed.scanned(&key, MAX_PLACED_READS - 1).unwrap();
        assert!(!prefix.complete);
        assert!(prefix.limited);
        let order: Vec<_> = prefix.files.iter().map(|file| file.at).collect();
        assert_eq!(order, [1, 2]);
        let inks: Vec<_> = prefix.files.iter().flat_map(FileInks::inks).cloned().collect();
        assert_eq!(inks, [ink("New")]);

        let kept = scans().get(&key).unwrap();
        let order: Vec<_> = kept.1.files.iter().map(|file| file.at).collect();
        assert_eq!(order, [1, 2, 3, 4]);
        let inks: Vec<_> = kept.1.files.iter().flat_map(FileInks::inks).cloned().collect();
        assert_eq!(inks, [ink("New"), ink("Carried"), ink("Tail")]);

        keep_scan(key.clone(), bytes, &now, true);
        let repeated = scans().get(&key).unwrap();
        assert!(Arc::ptr_eq(&kept, &repeated));
    }

    #[test]
    fn a_limited_scan_drops_the_kept_tail_when_it_reads_its_last_file_for_the_first_time() {
        let file = |at, depth, read: bool| FileInks { at, key: String::new(), depth, paths: Vec::new(), swatches: read.then(Default::default) };
        let root = file(1, 0, true);
        let kept = FileScan { files: vec![root.clone(), file(2, 1, false), file(3, 1, true), file(4, 1, true)], ..FileScan::default() };
        let now = FileScan { files: vec![root, file(2, 1, true)], complete: false, limited: true };

        let cached = now.for_cache(Some(&kept)).unwrap();

        assert!(cached.limited);
        assert_eq!(cached.files.iter().map(|file| file.at).collect::<Vec<_>>(), [1, 2]);
        assert!(cached.files[1].swatches.is_some());
    }

    /// An overprint in the art of a placed document, or in a symbol that art uses, counts once the
    /// file is read; one in a symbol of the file that its art doesn't use never does.
    #[test]
    fn overprints_of_a_placed_document_count_once_it_is_read() {
        let square = |overprint: bool| {
            let mut look = crate::Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
            look.items.iter_mut().for_each(|i| *i.overprint_mut() = overprint);
            Arc::new(Node::path(NodeId(9), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
        };
        for (key, own, symbol) in [("overprint-none", false, false), ("overprint-art", true, false), ("overprint-symbol", false, true)] {
            let mut file = Document::new(40.0, 20.0);
            file.symbols.push(Symbol { name: "Badge".into(), art: square(symbol), dynamic: false });
            file.symbols.push(Symbol { name: "Unused".into(), art: square(true), dynamic: false });
            let frame = file.artboards[0].rect;
            let badge = Node::new(NodeId(51), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
            let art = Node::group(NodeId(0), vec![square(own), Arc::new(badge)]);
            let p = placed(key);
            let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
            prime(&p, blob.bytes.clone(), (file, art, frame));
            let mut host = Document::new(200.0, 200.0);
            host.images.insert(p.key.clone(), blob);
            host.insert(Some(host.layers[0].id), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p)))).unwrap();
            assert_eq!(host.with_placed_art().has_overprint(), own || symbol, "{key}");
        }
    }

    /// Art that replaces a file's in a prepared document shows there only: a clone made before and a
    /// private mount of the file keep the file's art, the mount under names of its own.
    #[test]
    fn replaced_placed_art_shows_in_its_document_only() {
        let instance = |xf| Arc::new(Node::new(NodeId(51), NodeKind::SymbolInstance { symbol: "Badge".into(), xf }));
        let p = placed("replaced-art");
        let mut file = Document::new(40.0, 20.0);
        let badge = Arc::new(Node::path(NodeId(9), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default()));
        file.symbols.push(Symbol { name: "Badge".into(), art: badge, dynamic: false });
        let frame = file.artboards[0].rect;
        let blob = ImageBlob::new("application/json", p.key.as_bytes().to_vec());
        prime(&p, blob.bytes.clone(), (file, Node::group(NodeId(0), vec![instance(Affine::IDENTITY)]), frame));
        let mut host = Document::new(200.0, 200.0);
        host.images.insert(p.key.clone(), blob);
        let node = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())));
        host.insert(Some(host.layers[0].id), 0, node.clone()).unwrap();
        // A symbol that nothing shows places another file.
        let unused = placed("unused-art");
        let blob = ImageBlob::new("application/json", unused.key.as_bytes().to_vec());
        prime(&unused, blob.bytes.clone(), (Document::new(40.0, 20.0), Node::group(NodeId(0), vec![]), frame));
        host.images.insert(unused.key.clone(), blob);
        let art = Arc::new(Node::new(NodeId(8), NodeKind::PlacedDocument(Box::new(unused))));
        host.symbols.push(Symbol { name: "Unused".into(), art, dynamic: false });

        let before = host.with_placed_art().into_owned();
        let keys = |art: Vec<(String, Arc<Node>)>| art.into_iter().map(|(key, _)| key).collect::<Vec<_>>();
        assert_eq!(keys(before.placed_art()), ["replaced-art", "unused-art"]);
        assert_eq!(keys(before.used_placed_art()), ["replaced-art"]);
        let mut d = before.clone();
        assert!(before.same_outside_layers(&d));
        d.change_placed_art(d.used_placed_art(), |_, art| Arc::make_mut(art).opacity = 0.5);
        assert!(!before.same_outside_layers(&d) && !d.same_outside_layers(&before), "the replaced art is a change");
        assert!(d.same_outside_layers(&d.clone()), "a copy shares the replaced art");
        let shown = |d: &Document, p: &PlacedDocument| {
            let (art, ..) = p.mounted_art(d).unwrap();
            let NodeKind::SymbolInstance { symbol, .. } = &art.children().unwrap()[0].kind else { panic!("the instance") };
            (art.opacity, symbol.clone())
        };
        let own = "placed:replaced-art/Badge".to_string();
        assert_eq!(shown(&d, &p), (0.5, own.clone()));
        assert_eq!(p.art_in(&node, Some(&d))[0].opacity, 0.5, "live expansion shows it too");
        assert_eq!(shown(&before, &p), (1.0, own.clone()));
        assert_eq!(shown(&d.with_placed_art(), &p), (0.5, own.clone()), "preparing the document again keeps it");

        let copy = PlacedDocument { key: "copy".into(), ..p.clone() };
        let mut faded = d.placed_art().remove(0).1;
        Arc::make_mut(&mut faded).opacity = 0.25;
        d.copy_placed_art(&p.key, &copy.key, faded);
        assert_eq!(shown(&d, &copy), (0.25, own.clone()), "the copy uses the resources of the original");
        assert_eq!(shown(&d, &p), (0.5, own));

        let private = PlacedDocument { key: "private".into(), ..p.clone() };
        let source = d.clone();
        d.mount_placed_aliases(&source, [(p.key.clone(), private.clone())]);
        assert_eq!(shown(&d, &private), (1.0, "placed:private/Badge".to_string()));
    }

    std::thread_local! {
        /// The buffer [`stub_loader`] was given last on this thread.
        static LOADED: RefCell<Option<Arc<Vec<u8>>>> = const { RefCell::new(None) };
    }

    /// Whatever the bytes: a 40×20 artboard showing a symbol instance and, when the bytes say
    /// `nest`, a placed document of key `inner`.
    fn stub_loader(_: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<(Document, Node, Rect)> {
        LOADED.set(Some(bytes.clone()));
        let mut d = Document::new(40.0, 20.0);
        d.layers.clear();
        let art = Node::new(
            NodeId(50),
            NodeKind::Image(Box::new(ImageObject {
                key: "pic".into(),
                width: 1,
                height: 1,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        d.symbols.push(Symbol { dynamic: false, name: "Star".into(), art: Arc::new(art) });
        d.images.insert("pic".into(), ImageBlob::new("image/png", vec![1, 2, 3]));
        let mut children = vec![Arc::new(Node::new(NodeId(51), NodeKind::SymbolInstance { symbol: "Star".into(), xf: Affine::IDENTITY }))];
        if bytes.starts_with(b"nest") {
            d.images.insert("inner".into(), ImageBlob::new("application/json", b"leaf".to_vec()));
            let inner = PlacedDocument { key: "inner".into(), width: 10.0, height: 10.0, xf: Affine::IDENTITY, ..placed("inner") };
            children.push(Arc::new(Node::new(NodeId(52), NodeKind::PlacedDocument(Box::new(inner)))));
        }
        Some((d, Node::new(NodeId(0), NodeKind::Group { children, clip: false }), Rect::new(0.0, 0.0, 40.0, 20.0)))
    }

    /// The symbols of a placed file keep their 9-slice guides in the document prepared for output.
    /// Art placed at another scale shows the copies without guides of the symbols that have them,
    /// and of those that show such symbols, in the lines of type too.
    #[test]
    fn mounted_symbols_keep_the_9_slice_guides_of_their_file() {
        let mut host = Document::new(100.0, 100.0);
        let mut linked = Document::new(40.0, 20.0);
        let frame = linked.artboards[0].rect;
        let instance = |symbol: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let square = Node::path(NodeId(41), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), crate::Appearance::default_art());
        let holder = Node::group(NodeId(42), vec![Arc::new(instance("Panel"))]);
        for (name, art) in [("Panel", square.clone()), ("Holder", holder), ("Plain", square)] {
            linked.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let guides = SymbolNineSlice::new(0.1, 0.2, 0.3, 0.4).unwrap();
        linked.set_symbol_nine_slice("Panel", Some(guides));
        linked.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({ "Panel": [80.0, 20.0] }));
        let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "", Default::default());
        text.runs = vec![crate::TextRun::inline(crate::InlineArt::new("Panel"), Default::default())];
        let text = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
        let art = Node::group(NodeId(0), ["Panel", "Holder", "Plain"].map(instance).into_iter().chain([text]).map(Arc::new).collect());

        let shown = |p: &PlacedDocument, doc: &Document| {
            let mut names = vec![];
            for n in p.art_in(&Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone()))), Some(doc)) {
                n.walk(&mut |n| match &n.kind {
                    NodeKind::SymbolInstance { symbol, .. } => names.push(symbol.clone()),
                    NodeKind::Text(t) => names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.clone())),
                    _ => {}
                });
            }
            names
        };
        let scaled = placed("sliced");
        let blob = ImageBlob::new("application/json", b"sliced".to_vec());
        prime(&scaled, blob.bytes.clone(), (linked, art, frame));
        host.images.insert(scaled.key.clone(), blob);
        host.mount_placed_resources([scaled.clone()]);

        assert_eq!(host.symbol_nine_slice("placed:sliced/Panel"), Some(guides));
        assert_eq!(host.symbol_nine_slice("placed:sliced/Plain"), None);
        // Twice the size of the file.
        let copies = ["placed:sliced.unsliced/Panel", "placed:sliced.unsliced/Holder"];
        assert_eq!(shown(&scaled, &host), [copies[0], copies[1], "placed:sliced/Plain", copies[0]]);
        assert!(copies.iter().all(|name| host.is_unsliced_copy(name) && host.symbol_nine_slice(name).is_none()));
        assert_eq!(host.symbol_natural_xf(copies[0]), host.symbol_natural_xf("placed:sliced/Panel"));
        let holder = host.symbols.iter().find(|s| s.name == copies[1]).unwrap();
        let NodeKind::SymbolInstance { symbol, .. } = &holder.art.children().unwrap()[0].kind else { panic!("nested instance") };
        assert_eq!(symbol, copies[0]);
        // Nothing shows the copies until the file is placed.
        assert_eq!(host.unshown_unsliced_copies(), std::collections::BTreeSet::from(copies));
        let mut placed_in = host.clone();
        let placed = Node::new(NodeId(70), NodeKind::PlacedDocument(Box::new(scaled.clone())));
        let member = Node::group(NodeId(71), vec![Arc::new(placed)]);
        Arc::make_mut(&mut placed_in.layers[0]).children_mut().unwrap().push(Arc::new(member));
        assert!(placed_in.unshown_unsliced_copies().is_empty(), "{:?}", placed_in.unshown_unsliced_copies());
        // Art given in place of the file's shows what it names, not what the file's art did.
        placed_in.set_placed_art(&scaled.key, Arc::new(instance(copies[0])));
        assert_eq!(placed_in.unshown_unsliced_copies(), std::collections::BTreeSet::from([copies[1]]));
        // A file for older versions, which holds groups of the art, keeps the copies that art shows.
        let kept = |d: &Document| d.symbols.iter().filter(|s| host.is_unsliced_copy(&s.name)).map(|s| s.name.clone()).collect::<Vec<_>>();
        let older = |p: &PlacedDocument| {
            let mut older = host.clone();
            let placed = Node::new(NodeId(70), NodeKind::PlacedDocument(Box::new(p.clone())));
            Arc::make_mut(&mut older.layers[0]).children_mut().unwrap().push(Arc::new(placed));
            older.placed_as_groups();
            assert!(!older.has_placed());
            assert!(older.symbols.iter().any(|s| s.name == "placed:sliced/Holder"));
            older
        };
        assert_eq!(kept(&older(&scaled)), copies);
        // At the size of the file, turned.
        let turned = PlacedDocument { width: 40.0, height: 20.0, xf: Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]), ..scaled.clone() };
        let names = ["Panel", "Holder", "Plain", "Panel"].map(|name| format!("placed:sliced/{name}"));
        assert_eq!(shown(&turned, &host), names);
        // Such a file without the copies, opened again, holds its symbols as its own.
        let mut reopened = older(&turned);
        assert!(kept(&reopened).is_empty());
        reopened.placed_reads = PlacedReads::default();
        // The file holds the guides that cut the symbols it keeps, and their natural size.
        assert_eq!(names.each_ref().map(|name| reopened.symbol_nine_slice(name)), [Some(guides), None, None, Some(guides)]);
        assert_eq!(reopened.symbol_natural_xf(&names[0]), Affine::scale_non_uniform(4.0, 1.0));
        reopened.mount_placed_resources([turned.clone()]);
        // The next placement adds the file's symbols under a number, the copies included, once each.
        let again = ["Panel", "Holder", "Plain", "Panel"].map(|name| format!("placed:sliced~2/{name}"));
        let again_copies = ["placed:sliced~2.unsliced/Panel", "placed:sliced~2.unsliced/Holder"];
        let held: Vec<&str> = reopened.symbols.iter().map(|s| s.name.as_str()).collect();
        let [panel, holder, plain, _] = names.each_ref().map(String::as_str);
        assert_eq!(held, [panel, holder, plain, again_copies[0], &again[0], again_copies[1], &again[1], &again[2]]);
        let marked: Vec<&str> = held.iter().copied().filter(|name| reopened.is_unsliced_copy(name)).collect();
        assert_eq!(marked, again_copies);
        assert_eq!(shown(&turned, &reopened), again);
        assert_eq!(shown(&scaled, &reopened), [again_copies[0], again_copies[1], &again[2], again_copies[0]]);
        // The file's guides cut its symbols under the new names, and not the copies.
        assert_eq!([again_copies[0], &again[0], &again[1]].map(|name| reopened.symbol_nine_slice(name)), [None, Some(guides), None]);

        host.drop_placed_resources();
        assert_eq!(host.symbol_nine_slice("placed:sliced/Panel"), None);
        assert!(host.symbols.is_empty());
    }

    /// A file read for drawing is given to the loader in the buffer the document holds, and the read
    /// keeps that buffer.
    #[test]
    fn a_file_is_loaded_from_the_buffer_the_document_holds() {
        set_loader(stub_loader);
        let p = placed("loaded-buffer");
        let bytes = Arc::new(b"leaf: loaded buffer".to_vec());
        let read = read(&p, &bytes).unwrap();
        assert!(LOADED.take().is_some_and(|loaded| Arc::ptr_eq(&loaded, &bytes)));
        assert!(Arc::ptr_eq(&read.bytes, &bytes));
    }

    /// The resources of the files read are added under the names their art asks for, those of a file
    /// placed in one of them too, and keep their `Arc`s from one copy of the document to the next.
    /// The document itself gets none of them.
    #[test]
    fn a_copy_of_the_document_holds_the_resources_of_the_files_read() {
        set_loader(stub_loader);
        let mut d = Document::new(100.0, 100.0);
        let (outer, inner) = (placed("read-resources"), placed("placed:read-resources/inner"));
        let bytes = Arc::new(b"nest: read resources".to_vec());
        d.images.insert(outer.key.clone(), ImageBlob { bytes: bytes.clone(), ..ImageBlob::new("application/json", vec![]) });
        let names = |d: &Document| d.symbols.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert!(d.with_read_resources().is_none(), "no file is read");
        read(&outer, &bytes).unwrap();
        let first = d.with_read_resources().unwrap();
        assert_eq!(names(&first), ["placed:read-resources/Star"]);
        assert!(first.images.contains_key("placed:read-resources/pic") && first.images.contains_key(&inner.key));
        let NodeKind::Image(im) = &first.symbols[0].art.kind else { panic!("the symbol's image") };
        assert_eq!(im.key, "placed:read-resources/pic", "the symbol's art asks for the file's image");
        assert!(!first.prepared_placement(&outer.key), "the placed document draws as in the document itself");
        assert!(first.with_read_resources().is_none(), "nothing is missing from the copy");
        assert!(names(&d).is_empty() && d.images.len() == 1, "the document is as it was");

        read(&inner, &first.images[&inner.key].bytes).unwrap();
        let both = d.with_read_resources().unwrap();
        assert_eq!(names(&both), ["placed:read-resources/Star", "placed:placed:read-resources/inner/Star"]);
        assert!(Arc::ptr_eq(&both.symbols[0].art, &first.symbols[0].art), "the art made once is shared");

        let boxes = d.symbol_boxes();
        assert_eq!(boxes.placed_resources().map(|d| names(&d)), Some(names(&both)));
        let _crossed = Crossed::set(true);
        assert!(boxes.placed_resources().is_none(), "crossed boxes show no resources");
    }

    /// The names in the copy are free of the document's own, and the art made of the placed document
    /// asks for the same ones, whichever of the two documents it is made for.
    #[test]
    fn a_copy_of_a_document_with_own_resources_there_holds_the_files_under_numbers() {
        set_loader(stub_loader);
        let mut d = Document::new(100.0, 100.0);
        let (outer, inner) = (placed("read-numbered"), placed("placed:read-numbered~2/inner"));
        let bytes = Arc::new(b"nest: read numbered".to_vec());
        d.images.insert(outer.key.clone(), ImageBlob { bytes: bytes.clone(), ..ImageBlob::new("application/json", vec![]) });
        let own = "placed:read-numbered/Star";
        d.symbols.push(Symbol { name: own.into(), art: Arc::new(Node::group(NodeId(40), vec![])), dynamic: false });
        read(&outer, &bytes).unwrap();
        read(&inner, &Arc::new(b"leaf".to_vec())).unwrap();
        let (first, again) = (d.with_read_resources().unwrap(), d.with_read_resources().unwrap());
        let names: Vec<_> = first.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, [own, "placed:read-numbered~2/Star", "placed:placed:read-numbered~2/inner/Star"]);
        assert!(Arc::ptr_eq(&first.symbols[0].art, &d.symbols[0].art), "the document's own stays");
        assert!(Arc::ptr_eq(&first.symbols[1].art, &again.symbols[1].art), "the art made once is shared");

        let n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(outer.clone())));
        for doc in [&d, &first] {
            let art = outer.art_in(&n, Some(doc));
            let NodeKind::SymbolInstance { symbol, .. } = &art[0].children().unwrap()[0].kind else { panic!("the file's symbol") };
            assert_eq!(symbol, "placed:read-numbered~2/Star");
        }
        let nested =
            |d: &Document| d.nested_resource_reads(&outer.key).map(|(k, read)| (k.to_owned(), read.map(|r| Arc::as_ptr(&r)))).collect::<Vec<_>>();
        assert_eq!(nested(&first).iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), [inner.key.as_str()]);
        assert_eq!(nested(&first), nested(&again));
        let shown = |d: &Document| outer.art_read(Some(d)).0.map(|read| Arc::as_ptr(&read));
        assert_eq!(shown(&first), shown(&again), "the same read from one copy to the next");
    }

    /// The canvas reads a file placed in another before it knows the number that the names of the
    /// outer file's resources get in the document. Its read is found under those names all the same.
    #[test]
    fn a_file_placed_in_a_numbered_file_is_found_by_the_read_without_a_number() {
        set_loader(stub_loader);
        let mut d = Document::new(100.0, 100.0);
        let outer = placed("read-plain");
        let bytes = Arc::new(b"nest: read plain".to_vec());
        d.images.insert(outer.key.clone(), ImageBlob { bytes: bytes.clone(), ..ImageBlob::new("application/json", vec![]) });
        let own = "placed:read-plain/Star";
        d.symbols.push(Symbol { name: own.into(), art: Arc::new(Node::group(NodeId(40), vec![])), dynamic: false });
        read(&outer, &bytes).unwrap();
        let inner = placed("inner").within(&outer, None);
        assert_eq!(inner.key, "placed:read-plain/inner");
        let kept = read(&inner, &Arc::new(b"leaf".to_vec())).unwrap();

        let numbered = placed("inner").within(&outer, Some(&d));
        assert_eq!(numbered.key, "placed:read-plain~2/inner");
        let copy = d.with_read_resources().unwrap();
        let names: Vec<_> = copy.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, [own, "placed:read-plain~2/Star", "placed:placed:read-plain~2/inner/Star"]);
        for doc in [&d, &copy] {
            assert!(Arc::ptr_eq(&numbered.art_read(Some(doc)).0.unwrap(), &kept));
        }
        // A preview kept under the numbered name does not stand in for the file.
        let mut png = vec![];
        image::RgbaImage::new(8, 4).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert!(read_preview(&numbered.key, kept.frame, &Arc::new(png)).unwrap().preview);
        assert!(Arc::ptr_eq(&kept_read(&numbered.key).unwrap().read, &kept));
    }

    /// The numbers go from the names of all the files around a nested one, and from no others.
    #[test]
    fn the_key_of_a_nested_file_loses_the_numbers_of_the_files_around_it() {
        let cases = [
            ("a~2", None),
            ("placed:a/b", None),
            ("placed:a/b~2", None),
            ("placed:a~x/b", None),
            ("placed:a~2/b", Some("placed:a/b")),
            ("placed:placed:a~2/b~13/c~4", Some("placed:placed:a/b/c~4")),
        ];
        for (key, plain) in cases {
            assert_eq!(unnumbered_nested(key).as_deref(), plain, "{key}");
        }
    }

    /// The prefixes of the files around a resource all come first in its name, however deep it is.
    #[test]
    fn the_name_of_a_resource_within_a_file_keeps_all_prefixes_in_front() {
        let cases = [
            ("placed:a/", "x", "placed:a/x"),
            ("placed:a/", "placed:b/x", "placed:placed:a/b/x"),
            ("placed:placed:a~2/b/", "placed:placed:c/d~3/x", "placed:placed:placed:placed:a~2/b/c/d~3/x"),
        ];
        for (namespace, name, within) in cases {
            assert_eq!(name_within(namespace, name), within, "{name} in {namespace}");
        }
    }

    /// The copy of the document that effects draw with holds the symbols of a file read under the
    /// names they have already, with their 9-slice guides and one copy of each without them.
    #[test]
    fn read_resources_keep_the_9_slice_guides_of_their_file() {
        let mut linked = Document::new(40.0, 20.0);
        let square = Node::path(NodeId(41), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), crate::Appearance::default_art());
        linked.symbols.push(Symbol { name: "Panel".into(), art: Arc::new(square), dynamic: false });
        let guides = SymbolNineSlice::new(0.1, 0.2, 0.3, 0.4).unwrap();
        linked.set_symbol_nine_slice("Panel", Some(guides));
        let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::IDENTITY });
        let frame = linked.artboards[0].rect;
        let p = placed("read-sliced");
        let blob = ImageBlob::new("application/json", b"read sliced".to_vec());
        prime(&p, blob.bytes.clone(), (linked, instance, frame));
        let mut d = Document::new(100.0, 100.0);
        d.images.insert(p.key.clone(), blob);

        let copy = d.with_read_resources().unwrap();

        let names: Vec<_> = copy.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["placed:read-sliced.unsliced/Panel", "placed:read-sliced/Panel"]);
        assert_eq!(names.iter().map(|name| copy.symbol_nine_slice(name)).collect::<Vec<_>>(), [None, Some(guides)]);
        assert_eq!(names.iter().map(|name| copy.is_unsliced_copy(name)).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn nested_resource_reads_follow_the_mounted_selection() {
        set_loader(stub_loader);
        let outer = placed("nested-selection-outer");
        let inner = placed(&format!("{}inner", prefix(&outer.key)));
        let deep = placed(&format!("{}{}deep", RESOURCE_PREFIX.repeat(MAX_DEPTH - 1), prefix(&outer.key)));
        let missing = placed(&format!("{}{}missing", RESOURCE_PREFIX.repeat(MAX_DEPTH - 1), prefix(&outer.key)));
        let mut png = vec![];
        image::RgbaImage::from_pixel(8, 4, image::Rgba([0, 200, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut d = Document::new(100.0, 100.0);
        for p in [&outer, &inner, &deep, &missing] {
            d.images.insert(p.key.clone(), ImageBlob::new("application/json", b"leaf".to_vec()));
        }
        let png = Arc::new(png);
        d.images.get_mut(&deep.key).unwrap().proxy = Some(png.clone());
        d.images.get_mut(&inner.key).unwrap().proxy = Some(png);
        // The outer file holds the inner one, so the document's is not a different image of its own.
        let bytes = d.images[&outer.key].bytes.clone();
        let (mut file, art, frame) = stub_loader(&outer, &bytes).unwrap();
        file.images.insert("inner".into(), d.images[&inner.key].clone());
        prime(&outer, bytes, (file, art, frame));
        let boxes = d.symbol_boxes();
        let first = boxes.placed_resources().unwrap();
        assert_eq!(first.nested_resource_reads(&outer.key).count(), 0);

        let full = read(&inner, &d.images[&inner.key].bytes).unwrap();
        let deep_full = read(&deep, &d.images[&deep.key].bytes).unwrap();
        read(&missing, &d.images[&missing.key].bytes).unwrap();
        let mounted = boxes.placed_resources().unwrap();
        let reads: BTreeMap<_, _> = mounted.nested_resource_reads(&outer.key).collect();
        assert_eq!(reads.len(), 3);
        assert!(Arc::ptr_eq(reads[inner.key.as_str()].as_ref().unwrap(), &full));
        let preview = reads[deep.key.as_str()].as_ref().unwrap();
        assert!(preview.preview && !Arc::ptr_eq(preview, &deep_full));
        assert!(reads[missing.key.as_str()].is_none());
        let again = d.symbol_boxes().placed_resources().unwrap();
        for (key, read) in again.nested_resource_reads(&outer.key) {
            assert_eq!(read.as_ref().map(Arc::as_ptr), reads[key].as_ref().map(Arc::as_ptr));
        }

        // Earlier keys consume the nested read budget, so the inner file shows its preview.
        let mut crowded = d.clone();
        for i in 0..MAX_PLACED_READS {
            let p = placed(&format!("placed:aaa-nested-selection-budget-{i}"));
            let blob = ImageBlob::new("application/json", b"leaf".to_vec());
            read(&p, &blob.bytes).unwrap();
            crowded.images.insert(p.key, blob);
        }
        let limited = crowded.symbol_boxes().placed_resources().unwrap();
        let limited_reads: BTreeMap<_, _> = limited.nested_resource_reads(&outer.key).collect();
        let limited_inner = limited_reads[inner.key.as_str()].as_ref().unwrap();
        assert!(limited_inner.preview && !Arc::ptr_eq(limited_inner, &full));
        let restored = d.symbol_boxes().placed_resources().unwrap();
        let restored_reads: BTreeMap<_, _> = restored.nested_resource_reads(&outer.key).collect();
        assert!(Arc::ptr_eq(restored_reads[inner.key.as_str()].as_ref().unwrap(), &full));
    }

    /// A file placed [`MAX_DEPTH`] files deep shows its saved preview in the copy, with the
    /// preview's image, or nothing when it has none, though the file itself is read already.
    #[test]
    fn read_resources_past_the_depth_limit_are_the_saved_previews() {
        set_loader(stub_loader);
        let mut png = vec![];
        image::RgbaImage::from_pixel(8, 4, image::Rgba([0, 200, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let png = Arc::new(png);
        for (levels, preview, symbols, images, shown) in
            [(MAX_DEPTH - 1, true, 1, vec!["pic"], true), (MAX_DEPTH, true, 0, vec!["preview"], true), (MAX_DEPTH, false, 0, vec![], false)]
        {
            let p = placed(&format!("{}read-resources-depth-{preview}", RESOURCE_PREFIX.repeat(levels)));
            let n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())));
            let mut d = Document::new(100.0, 100.0);
            let blob = ImageBlob { proxy: preview.then(|| png.clone()), ..ImageBlob::new("application/json", b"leaf".to_vec()) };
            d.images.insert(p.key.clone(), blob);
            read(&p, &d.images[&p.key].bytes).unwrap();
            let copy = d.with_read_resources().unwrap();
            let added: Vec<_> = copy.images.keys().filter_map(|k| k.strip_prefix(&prefix(&p.key))).collect();
            assert_eq!((copy.symbols.len(), added), (symbols, images), "{levels} levels, a preview: {preview}");
            assert_eq!(!p.art_in(&n, Some(&copy)).is_empty(), shown, "{levels} levels, a preview: {preview}");
        }
    }

    thread_local! {
        /// Whether this thread may read files in `/guarded/` ([`refuse_guarded`]).
        static GUARDED: Cell<bool> = const { Cell::new(false) };
    }

    /// From now on, files in `/guarded/` can be read only where [`GUARDED`] is set.
    fn refuse_guarded() {
        set_read_check(test_read_check);
        set_scope_capture(|| {
            let allowed = GUARDED.get();
            Box::new(move |f| {
                let before = GUARDED.replace(allowed);
                f();
                GUARDED.set(before);
            })
        });
    }

    /// Work on a thread with a deep stack may read what its caller may read, under the caller's
    /// number.
    #[test]
    fn a_deep_stack_thread_keeps_the_callers_read_access() {
        refuse_guarded();
        let there = || crate::depth::with_deep_stack(|| (read_access(), READ_CHECK.get().is_none_or(|ok| ok("/guarded/a"))));
        let outside = read_access();
        assert_eq!(there(), (outside, false));
        {
            let _access = ReadAccess::some_files();
            GUARDED.set(true);
            assert_ne!(read_access(), outside);
            // test-lint: allow thread-limit the test is that `GUARDED` holds on the other thread too
            assert_eq!(there(), (read_access(), true));
            GUARDED.set(false);
        }
        // test-lint: allow thread-limit the test is that the other thread follows `GUARDED` here
        assert_eq!(there(), (outside, false));
    }

    /// A document of one placed document `key`, showing an 8×4 `color` preview: its blob is just the
    /// preview, or stores the file's bytes `file` with it.
    fn showing(key: &str, color: [u8; 4], file: Option<&[u8]>) -> Document {
        let mut png = vec![];
        image::RgbaImage::from_pixel(8, 4, image::Rgba(color)).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let png = Arc::new(png);
        let bytes = file.map_or_else(|| png.clone(), |file| Arc::new(file.to_vec()));
        let mut d = Document::new(100.0, 100.0);
        d.images.insert(key.into(), ImageBlob { bytes, proxy: Some(png), ..ImageBlob::new("application/json", vec![]) });
        d
    }

    /// What `p` shows in `d`: `Star` for the file's art, `preview` for its preview. `resources`, the
    /// copy of `d` with the resources of the files read, is checked to hold those of that art only.
    fn shown_name(p: &PlacedDocument, d: &Document, resources: Option<&Document>) -> Option<String> {
        let read = p.art_read(Some(d)).0;
        let Some(resources) = resources else {
            assert!(read.is_none(), "art without its resources");
            return None;
        };
        let name = if read.unwrap().preview { "preview" } else { "Star" };
        let full = format!("{}{name}", prefix(&p.key));
        assert_eq!(resources.symbols.iter().any(|s| s.name == full), name == "Star", "the file's symbols");
        assert_eq!(resources.images.contains_key(&full), name == "preview", "the preview's image");
        Some(name.into())
    }

    /// A document that stores only a file's preview shows the file as another document read it only
    /// where the caller may read it, and its own preview elsewhere: the art and its resources both,
    /// also in resources kept from before what the caller may read changed.
    #[test]
    fn a_cached_read_of_a_refused_file_shows_the_saved_preview() {
        set_loader(stub_loader);
        refuse_guarded();
        let p = placed("refused-cached-read");
        let whole = showing(&p.key, [0, 200, 0, 255], Some(b"leaf: refused cached read"));
        let d = showing(&p.key, [0, 200, 0, 255], None);
        let bytes = whole.images[&p.key].bytes.clone();
        read(&p, &bytes).unwrap();
        full().push((p.key.clone(), "/guarded/logo.vectorcraft".into(), bytes));
        let shown = |d: &Document| shown_name(&p, d, d.with_read_resources().as_ref());
        assert_eq!(shown(&d).as_deref(), Some("preview"));
        assert_eq!(shown(&whole).as_deref(), Some("Star"), "a document that stores the file");

        let boxes = d.symbol_boxes();
        let kept = || shown_name(&p, &d, boxes.placed_resources().as_deref());
        assert_eq!(kept().as_deref(), Some("preview"));
        {
            let _access = ReadAccess::some_files();
            GUARDED.set(true);
            assert_eq!(kept().as_deref(), Some("Star"), "the caller may read the file");
            GUARDED.set(false);
        }
        assert_eq!(kept().as_deref(), Some("preview"), "the caller may not read it any more");
    }

    /// A cached read is shown only by a document whose blob holds the bytes it was made from, in
    /// whichever buffer: other bytes stored under the same key show that document's preview, or
    /// nothing without one, and a document without a blob shows nothing.
    #[test]
    fn a_cached_read_of_other_bytes_is_not_shown() {
        set_loader(stub_loader);
        let p = placed("cached-read-of-other-bytes");
        read(&p, &Arc::new(b"leaf: one".to_vec())).unwrap();
        let shown = |d: &Document| shown_name(&p, d, d.with_read_resources().as_ref());
        let same = showing(&p.key, [0, 200, 0, 255], Some(b"leaf: one"));
        assert_eq!(shown(&same).as_deref(), Some("Star"), "the same bytes in another buffer");
        let mut other = showing(&p.key, [0, 200, 0, 255], Some(b"leaf: two"));
        assert_eq!(shown(&other).as_deref(), Some("preview"), "as many other bytes");
        other.images.get_mut(&p.key).unwrap().proxy = None;
        assert_eq!(shown(&other), None, "other bytes, no preview");
        assert_eq!(shown(&Document::new(100.0, 100.0)), None, "no blob");
        assert_eq!(shown(&same).as_deref(), Some("Star"), "the file's read stays cached");
    }

    /// Documents that store different previews of one file each keep the read of their own while the
    /// other's is shown, and the one used last is what a lookup without a document gives.
    #[test]
    fn previews_of_one_file_are_kept_side_by_side() {
        let p = placed("previews-side-by-side");
        let [green, red] = [[0, 200, 0, 255], [200, 0, 0, 255]].map(|color| showing(&p.key, color, None).images[&p.key].clone());
        let first = read_saved_preview(&p, &green).unwrap();
        let second = read_saved_preview(&p, &red).unwrap();
        assert!(first.bytes == green.bytes && second.bytes == red.bytes);
        for (read, blob) in [(&first, &green), (&second, &red), (&first, &green)] {
            assert!(Arc::ptr_eq(read, &read_saved_preview(&p, blob).unwrap()));
            assert!(Arc::ptr_eq(read, &read_cached(&p).unwrap()), "the preview used last");
        }
    }

    /// The preview shown is the one saved in the document, not another document's of the same file.
    #[test]
    fn each_document_shows_its_own_saved_preview() {
        set_loader(stub_loader);
        let p = placed("own-saved-preview");
        read(&p, &Arc::new(b"leaf: own saved preview".to_vec())).unwrap();
        for color in [[0, 200, 0, 255], [200, 0, 0, 255], [0, 200, 0, 255]] {
            let d = showing(&p.key, color, None);
            let copy = d.with_read_resources().unwrap();
            assert_eq!(copy.images[&format!("{}preview", prefix(&p.key))].bytes, d.images[&p.key].bytes);
            let art = p.art_read(Some(&d)).0.unwrap();
            assert!(art.preview && art.bytes == d.images[&p.key].bytes);
            let same = showing(&p.key, color, None);
            assert!(Arc::ptr_eq(&art, &p.art_read(Some(&same)).0.unwrap()), "one read for the same preview in two buffers");
        }
    }

    /// A file placed in a placed file is checked against the bytes the outer file holds for it, also
    /// where the outer file's resources are not mounted.
    #[test]
    fn a_nested_cached_read_is_checked_against_the_outer_file() {
        set_loader(stub_loader);
        let outer = placed("nested-cached-read");
        let inner = placed(&format!("{}inner", prefix(&outer.key)));
        let d = showing(&outer.key, [0, 200, 0, 255], Some(b"nest: cached read"));
        read(&outer, &d.images[&outer.key].bytes).unwrap();
        assert!(inner.art_read(Some(&d)).0.is_none(), "the inner file is not read");
        read(&inner, &Arc::new(b"leaf".to_vec())).unwrap();
        assert!(inner.art_read(Some(&d)).0.is_some_and(|read| !read.preview), "the bytes the outer file holds");
        read(&inner, &Arc::new(b"else".to_vec())).unwrap();
        assert!(inner.art_read(Some(&d)).0.is_none(), "other bytes, and no preview in the outer file");
    }

    #[test]
    fn mounted_mask_text_resolves_inline_symbols_in_the_link() {
        let mut host = Document::new(40.0, 20.0);
        let mut linked = host.clone();
        let frame = linked.artboards[0].rect;
        let p = placed("inline-mask-text");
        let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "", Default::default());
        text.runs = ["Badge", "Missing"].map(|name| crate::TextRun::inline(crate::InlineArt::new(name), Default::default())).to_vec();
        let mut symbol = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
        symbol
            .extras_mut()
            .symbol_overrides
            .push(crate::symbol_overrides::SymbolOverride { fill: Some(crate::pattern::pattern_paint("Tile")), ..Default::default() });
        let mut art = Node::group(NodeId(0), vec![Arc::new(symbol)]);
        art.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(Node::new(NodeId(0), NodeKind::Text(Box::new(text))), true)));

        let square = Node::path(
            NodeId(41),
            craft_geom::shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
            crate::Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0),
        );
        linked.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(square), dynamic: false });
        linked.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({ "Badge": [80.0, 20.0] }));
        host.unknown.insert(crate::SYMBOL_SIZES.into(), serde_json::json!({ "Badge": [20.0, 40.0] }));
        for name in ["Badge", "Missing"] {
            host.symbols.push(Symbol { name: name.into(), art: Arc::new(Node::group(NodeId(40), vec![])), dynamic: false });
        }
        let expected_bounds = linked.inline_art_bounds("Badge").unwrap();
        let blob = ImageBlob::new("application/json", b"inline-mask-text".to_vec());
        prime(&p, blob.bytes.clone(), (linked, art, frame));
        host.images.insert(p.key.clone(), blob);
        host.mount_placed_resources([p.clone()]);
        let (art, _, _) = p.mounted_art(&host).unwrap();
        let NodeKind::Text(text) = &art.extras().mask.as_ref().unwrap().art.kind else { panic!("mask text") };
        let drawing = &art.children().unwrap()[0];
        let Some(Paint::Pattern { pattern, .. }) = &drawing.extras().symbol_overrides[0].fill else { panic!("pattern override") };
        assert_eq!(pattern, "placed:inline-mask-text/Tile");
        let symbol = |index: usize| text.runs[index].inline.as_ref().unwrap().symbol.as_str();
        assert_eq!(host.symbol_boxes().symbol(symbol(0)).unwrap().art.id, NodeId(41));
        assert!(host.symbol_boxes().symbol(symbol(1)).is_none(), "a missing linked symbol stays missing");
        assert_eq!(host.symbol_boxes().symbol("Badge").unwrap().art.id, NodeId(40));

        assert_eq!(host.inline_art_bounds(symbol(0)), Some(expected_bounds), "inline layout uses the linked symbol's natural size");
        assert_eq!(host.symbol_natural_xf("Badge"), Affine::scale_non_uniform(1.0, 2.0));
        let qualified = symbol(0).to_owned();
        host.drop_placed_resources();
        assert_eq!(host.symbol_natural_xf(&qualified), Affine::IDENTITY, "saving drops mounted size metadata too");

        let invalid = placed("inline-mask-invalid-frame");
        let blob = ImageBlob::new("application/json", b"inline-mask-invalid-frame".to_vec());
        let frame = Rect::new(f64::NEG_INFINITY, 0.0, 20.0, 20.0);
        prime(&invalid, blob.bytes.clone(), (Document::new(20.0, 20.0), Node::group(NodeId(0), vec![]), frame));
        host.images.insert(invalid.key.clone(), blob);
        host.mount_placed_resources([invalid.clone()]);
        assert!(invalid.mounted_art(&host).is_none());
    }

    /// Art mounted in a document that keeps its swatches apart links to private names for swatches
    /// only the file defines, and drops links to the ones the document defines differently and to
    /// undefined ones (one that starts as the private names do, too), also where only the placed
    /// object is at hand while the scope is alive.
    #[test]
    fn separated_swatches_of_a_placed_file_take_private_names() {
        use vectorcraft_color::Color;

        fn links(n: &Node) -> Vec<Option<String>> {
            let mut out = vec![];
            crate::swatches::walk_with_masks(n, &mut |n| {
                out.extend(n.appearance.items.iter().filter_map(|i| match i.paint() {
                    Paint::Solid { swatch, .. } => Some(swatch.clone()),
                    _ => None,
                }));
            });
            out
        }
        let names = |names: [Option<&str>; 6]| names.map(|n| n.map(str::to_owned)).to_vec();
        let spot = |name: &str, color: Color| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true };
        let (white, black) = (Color::WHITE, Color::BLACK);
        let filled = |name: &str| {
            let paint = Paint::Solid { color: Color::BLACK, swatch: Some(name.into()), tint: 1.0 };
            let rect = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            Arc::new(Node::path(NodeId(9), rect, crate::Appearance::basic(paint, Paint::None, 0.0)))
        };
        let mut file = Document::new(40.0, 20.0);
        file.swatches.extend([spot("Own", black), spot("Clash", black), spot("Same", black)]);
        file.symbols.push(Symbol { name: "Badge".into(), art: filled("Own"), dynamic: false });
        file.set_symbol_nine_slice("Badge", Some(SymbolNineSlice::default()));
        // The file defines neither, though the second ends with the name of one of its swatches.
        let (ghost, ghost_clash) = ("placed:separated-swatches/swatch/Ghost", "placed:separated-swatches/swatch/Clash");
        file.symbols.push(Symbol { name: "Ghost".into(), art: filled(ghost), dynamic: false });
        let frame = file.artboards[0].rect;
        let art = Node::group(NodeId(0), ["Own", "Clash", "Same", "Lost", ghost, ghost_clash].map(filled).to_vec());

        let p = placed("separated-swatches");
        let blob = ImageBlob::new("application/json", b"separated-swatches".to_vec());
        prime(&p, blob.bytes.clone(), (file, art, frame));
        let mut host = Document::new(200.0, 200.0);
        host.swatches.extend([spot("Clash", white), spot("Same", black), spot("Lost", white)]);
        // Resources of the document, under names that the file's could have.
        let kept = "placed:separated-swatches/Kept";
        host.symbols.push(Symbol { name: kept.into(), art: filled("Clash"), dynamic: false });
        host.patterns.push(PatternDef::new(kept, vec![filled("Clash")]));
        host.images.insert(p.key.clone(), blob);
        let n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())));
        host.insert(Some(host.layers[0].id), 0, n.clone()).unwrap();
        host.separate_placed_swatches();

        let reads = host.nest_placed_reads();
        let mounted = host.with_placed_art().into_owned();
        let own = "placed:separated-swatches/swatch/Own";
        let relinked = names([Some(own), None, Some("Same"), None, None, None]);
        for doc in [None, Some(&mounted)] {
            assert_eq!(links(&p.art_in(&n, doc)[0]), relinked, "with the document: {}", doc.is_some());
        }
        drop(reads);
        // The file's own art, drawn with the file's swatches, names them as the file does.
        let in_file = names([Some("Own"), Some("Clash"), Some("Same"), Some("Lost"), Some(ghost), Some(ghost_clash)]);
        assert_eq!(links(&mounted.mounted_placement(&p).unwrap().art), in_file);
        assert_eq!(links(&p.art(&n)[0]), in_file);

        let mut again = mounted.with_placed_art().into_owned();
        assert_eq!(links(&p.art_in(&n, Some(&again))[0]), relinked);
        for d in [&mounted, &again] {
            // The document's own resources there leave the file's a numbered name.
            assert_eq!(d.placed_prefix(&p.key), "placed:separated-swatches~2/");
            for name in ["placed:separated-swatches~2/Badge", "placed:separated-swatches~2.unsliced/Badge"] {
                let badge = d.symbols.iter().find(|s| s.name == name).unwrap();
                assert_eq!(links(&badge.art), [Some(own.to_owned())], "{name}");
            }
            let ghost = d.symbols.iter().find(|s| s.name == "placed:separated-swatches~2/Ghost").unwrap();
            assert_eq!(links(&ghost.art), [None]);
            let symbol = d.symbols.iter().find(|s| s.name == kept).unwrap();
            for art in [&symbol.art, &d.pattern(kept).unwrap().art[0]] {
                assert_eq!(links(art), [Some("Clash".to_owned())], "the document's own keeps its link");
            }
            let private: Vec<_> = d.private_placed_swatches().iter().map(|(key, w)| (key.as_str(), w.name.as_str())).collect();
            assert_eq!(private, [(own, "Own")]);
            assert_eq!(d.swatch(own), Some(&spot(own, black)));
            assert_eq!(d.swatches_iter().filter(|w| w.name == own).count(), 1);
        }
        assert!(host.swatch(own).is_none());

        // The groups an older version gets link to the file's swatch, so it is not dropped.
        let mut older = mounted.clone();
        older.placed_as_groups();
        older.drop_placed_resources();
        assert_eq!(links(&older.layers[0]), relinked);
        assert_eq!(older.swatch(own), Some(&spot(own, black)));

        *again.swatch_mut(own).unwrap() = spot(own, white);
        again.mount_placed_resources([p]);
        assert_eq!(again.swatch(own), Some(&spot(own, black)));
        again.drop_placed_resources();
        assert!(again.swatch(own).is_none());
        assert_eq!(again.swatch("Clash"), Some(&spot("Clash", white)));
    }

    /// A swatch of the file or of the document may already have the name a private swatch would take.
    #[test]
    fn private_swatch_names_are_free_in_the_file_and_the_document() {
        use vectorcraft_color::Color;

        let spot = |name: &str, color: Color| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true };
        let (white, black) = (Color::WHITE, Color::BLACK);
        for in_file in [true, false] {
            let p = placed(&format!("taken-swatch-names-{in_file}"));
            let taken = format!("placed:{}/swatch/Own", p.key);
            let own = format!("placed:{}/swatch2/Own", p.key);
            let paint = Paint::Solid { color: black, swatch: Some("Own".into()), tint: 1.0 };
            let rect = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let art = Node::path(NodeId(9), rect, crate::Appearance::basic(paint, Paint::None, 0.0));
            let mut file = Document::new(40.0, 20.0);
            file.swatches.push(spot("Own", black));
            file.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(art.clone()), dynamic: false });
            let mut host = Document::new(200.0, 200.0);
            let owner = if in_file { &mut file } else { &mut host };
            owner.swatches.push(spot(&taken, white));

            let frame = file.artboards[0].rect;
            let blob = ImageBlob::new("application/json", p.key.clone().into_bytes());
            prime(&p, blob.bytes.clone(), (file, art, frame));
            host.images.insert(p.key.clone(), blob);
            host.separate_placed_swatches();
            // Mounting the file again gives the art it relinked before to the same swatch.
            for mount in 1..=2 {
                host.mount_placed_resources([p.clone()]);
                let badge = host.symbols.iter().find(|s| s.name.ends_with("/Badge")).unwrap();
                let link = badge.art.appearance.items.iter().find_map(|i| match i.paint() {
                    Paint::Solid { swatch, .. } => swatch.as_deref(),
                    _ => None,
                });
                assert_eq!(link, Some(own.as_str()), "in the file: {in_file}, mount {mount}");
                assert_eq!(host.swatch(&own), Some(&spot(&own, black)), "in the file: {in_file}, mount {mount}");
                assert_eq!(host.swatch(&taken), Some(&spot(&taken, white)), "in the file: {in_file}, mount {mount}");
            }
            host.drop_placed_resources();
            assert!(host.swatch(&own).is_none());
            assert_eq!(host.swatch(&taken), Some(&spot(&taken, white)), "in the file: {in_file}");
        }
    }

    #[test]
    fn mounted_type_path_strokes_use_the_linked_brush_owner() {
        let mut host = Document::new(40.0, 20.0);
        let frame = host.artboards[0].rect;
        let p = placed("mounted-type-path-brush");
        let mut text = crate::TextObject::point(craft_geom::Point::ZERO, "", Default::default());
        text.kind = crate::TextKind::Area { frame: craft_geom::shapes::rectangle(frame) };
        let mut appearance = crate::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        appearance.stroke_mut().unwrap().brush = Some("Scatter".into());
        text.type_path_paint = Some(Box::new(appearance));
        let art = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let owner = |node: &Node| node.type_path_shape().unwrap().appearance.stroke().unwrap().brush_placement.clone();
        assert!(owner(&art).is_none());

        let blob = ImageBlob::new("application/json", b"mounted-type-path-brush".to_vec());
        prime(&p, blob.bytes.clone(), (host.clone(), art, frame));
        host.images.insert(p.key.clone(), blob);
        host.scope_placed_brushes(|_, _| Vec::new());
        host.mount_placed_resources([p.clone()]);

        let (art, _, _) = p.mounted_art(&host).unwrap();
        assert_eq!(owner(&art).as_deref(), Some(p.key.as_str()));
    }

    /// Art given in place of a file's drops what baking made of it before, and baking after that is
    /// shown over it.
    #[test]
    fn baked_and_replaced_placed_art_follow_the_later_change() {
        let (key, frame) = ("baked-and-replaced", Rect::new(0.0, 0.0, 40.0, 40.0));
        let art = |side: f64| {
            let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            Node::group(NodeId(0), vec![Arc::new(Node::path(NodeId(1), square, Default::default()))])
        };
        let p = placed(key);
        let blob = ImageBlob::new("application/json", b"both".to_vec());
        prime(&p, blob.bytes.clone(), (Document::new(40.0, 40.0), art(10.0), frame));
        let mut host = Document::new(200.0, 200.0);
        host.images.insert(p.key.clone(), blob);
        let node = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())));
        host.insert(Some(host.layers[0].id), 0, node).unwrap();
        let mut d = host.with_placed_art().into_owned();

        d.bake_placed_art(key, art(20.0));
        d.set_placed_art(key, Arc::new(art(30.0)));
        assert!(d.baked_placed_art(key).is_none());
        assert_eq!(p.mounted_art(&d).unwrap().0, art(30.0));
        d.bake_placed_art(key, art(35.0));
        assert_eq!(p.mounted_art(&d).unwrap().0, art(35.0));
        let read = d.mounted_placement(&p).unwrap();
        assert_eq!((&**read.shown_art(), &*read.art), (&art(30.0), &art(10.0)));
    }

    /// Art given in place of a file's is handed out without a copy. Where text in placed files keeps
    /// the composite fonts of its file, a copy gets them.
    #[test]
    fn replaced_placed_art_is_shared_unless_its_text_takes_the_files_fonts() {
        let (key, frame) = ("shared-replaced-art", Rect::new(0.0, 0.0, 40.0, 40.0));
        let text = crate::TextObject::point(craft_geom::Point::ZERO, "", Default::default());
        let art = Node::group(NodeId(0), vec![Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))))]);
        let p = placed(key);
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        prime(&p, blob.bytes.clone(), (Document::new(40.0, 40.0), art.clone(), frame));
        let mut host = Document::new(200.0, 200.0);
        host.images.insert(p.key.clone(), blob);
        let node = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p)));
        host.insert(Some(host.layers[0].id), 0, node).unwrap();
        let mut d = host.with_placed_art().into_owned();

        let replaced = Arc::new(art);
        d.set_placed_art(key, replaced.clone());
        assert!(Arc::ptr_eq(&d.placed_art_of(key).unwrap(), &replaced));

        let _fonts = PlacedCompositeFonts::enter(true);
        let shown = d.placed_art_of(key).unwrap();
        let has_fonts = |n: &Node| match &n.children().unwrap()[0].kind {
            NodeKind::Text(text) => text.placed_composite_fonts.is_some(),
            _ => panic!("a text object"),
        };
        assert_eq!((has_fonts(&shown), has_fonts(&replaced)), (true, false));
    }

    /// Art given to a file that another places leaves what baking made of the other one, as long as that
    /// still places the file.
    #[test]
    fn art_given_to_a_nested_file_keeps_the_baked_art_around_it() {
        let (outer, inner) = (placed("baked-around"), placed("placed:baked-around/inner"));
        let frame = Rect::new(0.0, 0.0, 40.0, 40.0);
        let square = |side: f64| {
            let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            Arc::new(Node::path(NodeId(1), square, Default::default()))
        };
        let art = |side: f64| Node::group(NodeId(0), vec![square(side)]);
        let blob = |bytes: &[u8]| ImageBlob::new("application/json", bytes.to_vec());
        let (outer_blob, inner_blob) = (blob(b"baked around"), blob(b"baked inside"));
        let mut file = Document::new(40.0, 40.0);
        file.images.insert("inner".into(), inner_blob.clone());
        let nested = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(PlacedDocument { key: "inner".into(), ..inner.clone() })));
        prime(&inner, inner_blob.bytes, (Document::new(40.0, 40.0), art(10.0), frame));
        prime(&outer, outer_blob.bytes.clone(), (file, Node::group(NodeId(0), vec![Arc::new(nested)]), frame));
        let mut host = Document::new(200.0, 200.0);
        host.images.insert(outer.key.clone(), outer_blob);
        let node = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(outer.clone())));
        host.insert(Some(host.layers[0].id), 0, node).unwrap();
        let mut d = host.with_placed_art().into_owned();

        let own = d.placed_file_art(&outer.key).unwrap();
        let mut baked = own.clone();
        baked.children_mut().unwrap().push(square(5.0));
        d.bake_placed_art(&outer.key, baked.clone());
        d.set_placed_art(&inner.key, Arc::new(art(30.0)));
        assert_eq!(d.placed_file_art(&inner.key), Some(art(30.0)));
        assert_eq!(d.placed_file_art(&outer.key), Some(baked), "the baked art places the file");
        assert_eq!(d.placed_source_art(&outer.key), Some(own.clone()), "the file's own art stays beside it");

        d.bake_placed_art(&outer.key, art(20.0));
        d.set_placed_art(&inner.key, Arc::new(art(35.0)));
        assert_eq!(d.placed_file_art(&outer.key), Some(own), "art that took the file in gives way");
    }

    /// Baked art that lost one place of the nested file gives way, though it copied another place.
    #[test]
    fn copies_of_a_nested_file_do_not_keep_baked_art_that_lost_a_place() {
        let (outer, inner) = (placed("baked-copies"), placed("placed:baked-copies/inner"));
        let frame = Rect::new(0.0, 0.0, 40.0, 40.0);
        let square = |id: u64, side: f64| {
            let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            Arc::new(Node::path(NodeId(id), square, Default::default()))
        };
        let group = |id: u64, members: Vec<Arc<Node>>| Arc::new(Node::group(NodeId(id), members));
        let nested = |id: u64, key: &str| {
            let p = PlacedDocument { key: key.into(), ..inner.clone() };
            Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p))))
        };
        let blob = |bytes: &[u8]| ImageBlob::new("application/json", bytes.to_vec());
        let (outer_blob, inner_blob) = (blob(b"baked copies"), blob(b"baked copies inside"));
        let mut file = Document::new(40.0, 40.0);
        file.images.insert("inner".into(), inner_blob.clone());
        let art = group(0, vec![group(2, vec![nested(3, "inner")]), group(4, vec![nested(5, "inner")])]);
        prime(&inner, inner_blob.bytes, (Document::new(40.0, 40.0), (*group(0, vec![square(1, 10.0)])).clone(), frame));
        prime(&outer, outer_blob.bytes.clone(), (file, (*art).clone(), frame));
        let mut host = Document::new(200.0, 200.0);
        host.images.insert(outer.key.clone(), outer_blob);
        let node = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(outer.clone())));
        host.insert(Some(host.layers[0].id), 0, node).unwrap();
        let mounted = host.with_placed_art().into_owned();

        let own = mounted.placed_file_art(&outer.key).unwrap();
        let shown = |first: Arc<Node>| {
            let baked = Node::group(NodeId(0), vec![first, group(4, vec![nested(5, &inner.key), nested(9, &inner.key)])]);
            let mut d = mounted.clone();
            d.bake_placed_art(&outer.key, baked.clone());
            d.set_placed_art(&inner.key, group(0, vec![square(1, 30.0)]));
            (d.placed_file_art(&outer.key).unwrap(), baked)
        };
        let (art, _) = shown(square(2, 20.0));
        assert_eq!(art, own, "the first group shows the nested file as it was");
        let (art, baked) = shown(group(2, vec![nested(8, &inner.key), square(10, 5.0)]));
        assert_eq!(art, baked);
    }

    /// Baked art of a file whose symbol places the nested file gives way too: an image can stand for the
    /// instance that showed it.
    #[test]
    fn baked_art_gives_way_when_a_symbol_of_its_file_places_the_nested_one() {
        let (outer, inner) = (placed("baked-symbol"), placed("placed:baked-symbol/inner"));
        let frame = Rect::new(0.0, 0.0, 40.0, 40.0);
        let square = |id: u64, side: f64| {
            let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            Arc::new(Node::path(NodeId(id), square, Default::default()))
        };
        let nested = |id: u64, key: &str| {
            let p = PlacedDocument { key: key.into(), ..inner.clone() };
            Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p))))
        };
        let blob = |bytes: &[u8]| ImageBlob::new("application/json", bytes.to_vec());
        let (outer_blob, inner_blob) = (blob(b"baked symbol"), blob(b"baked symbol inside"));
        let mut file = Document::new(40.0, 40.0);
        file.images.insert("inner".into(), inner_blob.clone());
        file.symbols.push(Symbol { name: "Logo".into(), art: nested(2, "inner"), dynamic: false });
        let instance = NodeKind::SymbolInstance { symbol: "Logo".into(), xf: Affine::IDENTITY };
        let art = Node::group(NodeId(0), vec![Arc::new(Node::new(NodeId(3), instance)), nested(5, "inner")]);
        prime(&inner, inner_blob.bytes, (Document::new(40.0, 40.0), Node::group(NodeId(0), vec![square(1, 10.0)]), frame));
        prime(&outer, outer_blob.bytes.clone(), (file, art, frame));
        let mut host = Document::new(200.0, 200.0);
        host.images.insert(outer.key.clone(), outer_blob);
        let node = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(outer.clone())));
        host.insert(Some(host.layers[0].id), 0, node).unwrap();
        let mut d = host.with_placed_art().into_owned();

        let own = d.placed_file_art(&outer.key).unwrap();
        // The place beside the instance is still there.
        d.bake_placed_art(&outer.key, Node::group(NodeId(0), vec![square(3, 20.0), nested(5, &inner.key)]));
        d.set_placed_art(&inner.key, Arc::new(Node::group(NodeId(0), vec![square(1, 30.0)])));
        assert_eq!(d.placed_file_art(&outer.key), Some(own));
    }

    /// Baked art is what a placed document expands to in place of the art of its file, under the same
    /// placement, until another read is mounted for its key or brushes start to name their files.
    #[test]
    fn baked_placed_art_is_shown_until_the_file_changes() {
        let (key, frame) = ("baked-art", Rect::new(0.0, 0.0, 40.0, 40.0));
        let mut p = placed(key);
        p.xf = Affine::translate((10.0, 20.0));
        let square = |side: f64| Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Default::default());
        let art = |side: f64| Node::group(NodeId(0), vec![Arc::new(square(side))]);
        let read = |host: &mut Document, p: &PlacedDocument, bytes: &[u8], side: f64| {
            let blob = ImageBlob::new("application/json", bytes.to_vec());
            prime(p, blob.bytes.clone(), (Document::new(40.0, 40.0), art(side), frame));
            host.images.insert(p.key.clone(), blob);
        };
        let mut host = Document::new(200.0, 200.0);
        read(&mut host, &p, b"one", 10.0);
        let n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())));
        host.insert(Some(host.layers[0].id), 0, n.clone()).unwrap();
        let mut d = host.with_placed_art().into_owned();
        // The placement makes the 40 pt wide file 80 pt wide.
        let shown = |d: &Document| p.art_in(&n, Some(d))[0].geometric_bounds().unwrap();
        assert_eq!(d.placed_file_art(key), Some(art(10.0)));
        assert_eq!(shown(&d), Rect::new(10.0, 20.0, 30.0, 30.0));

        d.bake_placed_art(key, art(20.0));
        d.bake_placed_art("not mounted", art(20.0));
        assert!(d.baked_placed_art("not mounted").is_none());
        assert_eq!(d.placed_file_art(key), Some(art(20.0)));
        assert_eq!(shown(&d), Rect::new(10.0, 20.0, 50.0, 40.0));
        assert_eq!(p.mounted_art(&d).unwrap().0, art(20.0));
        assert_eq!(p.mounted_source_art(&d).unwrap().0, art(10.0));
        assert_eq!(*d.mounted_placement(&p).unwrap().art, art(10.0), "the read stays");

        // Its count goes with it: the group and what is in it.
        assert_eq!(d.baked_placed_count(key), Some(2));
        let two = Node::group(NodeId(0), vec![Arc::new(square(20.0)), Arc::new(square(5.0))]);
        d.bake_placed_art(key, two);
        assert_eq!(d.baked_placed_count(key), Some(3));
        d.bake_placed_art(key, art(20.0));

        let source = SourceArt::show();
        assert!(d.baked_placed_art(key).is_none() && d.baked_placed_count(key).is_none());
        assert_eq!(largest_baked_use(|| shown(&d)), (Rect::new(10.0, 20.0, 30.0, 30.0), None));
        // The outer guard still hides the art when the inner guard would allow it.
        let count_past = |most| {
            let _source = SourceArt::past(most);
            d.baked_placed_count(key)
        };
        assert_eq!(count_past(2), None);
        drop(source);
        assert_eq!([1, 2].map(count_past), [None, Some(2)]);
        let ((bounds, inner), outer) = largest_baked_use(|| largest_baked_use(|| shown(&d)));
        assert_eq!(bounds, Rect::new(10.0, 20.0, 50.0, 40.0));
        assert_eq!((inner, outer), (Some(2), Some(2)));

        // Where strokes are to name their files, the art of the file is shown.
        let owners = BrushOwners::name();
        assert!(d.baked_placed_art(key).is_none());
        assert_eq!(shown(&d), Rect::new(10.0, 20.0, 30.0, 30.0));
        drop(owners);

        // Mounting the same read again keeps it.
        let mut again = d.with_placed_art().into_owned();
        assert_eq!(shown(&again), shown(&d));
        let mut scoped = d.clone();
        scoped.scope_placed_brushes(|_, _| vec![]);
        assert!(scoped.baked_placed_art(key).is_none(), "the baked strokes name no file");
        read(&mut again, &p, b"two", 30.0);
        let changed = again.with_placed_art();
        assert!(changed.baked_placed_art(key).is_none());
        assert_eq!(shown(&changed), Rect::new(10.0, 20.0, 70.0, 50.0));

        let child = placed(&format!("{}child", prefix(key)));
        read(&mut d, &child, b"one", 10.0);
        d.mount_placed_resources([child.clone()]);
        assert!(d.baked_placed_art(key).is_some(), "first mount");
        d.mount_placed_resources([child.clone()]);
        assert!(d.baked_placed_art(key).is_some(), "same read");

        read(&mut d, &child, b"two", 30.0);
        d.mount_placed_resources([child]);
        assert!(d.baked_placed_art(key).is_none(), "changed child");
    }

    #[test]
    fn placed_art_names_its_brushes_owner_while_the_guard_is_alive() {
        let mut host = Document::new(40.0, 20.0);
        let frame = host.artboards[0].rect;
        let p = placed("named-brush-owner");
        assert!(host.placed_brush_owner(&p.key).is_none(), "the file is not read yet");
        let mut look = crate::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Scatter".into());
        let art = Node::path(NodeId(1), craft_geom::shapes::line((0.0, 10.0).into(), (40.0, 10.0).into()), look);
        let mut file = Document::new(40.0, 20.0);
        file.symbols.push(Symbol { name: "Badge".into(), art: Arc::new(art.clone()), dynamic: false });
        let blob = ImageBlob::new("application/json", b"named-brush-owner".to_vec());
        prime(&p, blob.bytes.clone(), (file, art, frame));
        host.images.insert(p.key.clone(), blob);
        let n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())));
        host.insert(Some(host.layers[0].id), 0, n.clone()).unwrap();
        let owner = || p.art_in(&n, Some(&host))[0].appearance.stroke().unwrap().brush_placement.clone();
        let mounted_owner = || {
            let mounted = host.with_placed_art();
            let badge = mounted.symbols.iter().find(|s| s.name == "placed:named-brush-owner/Badge").unwrap();
            badge.art.appearance.stroke().unwrap().brush_placement.clone()
        };
        // The symbol in the copies that hold the resources of the files read, which are kept.
        let boxes = host.symbol_boxes();
        let resources_owners = || {
            [host.with_read_resources().map(Arc::new), boxes.placed_resources()].map(|d| {
                let d = d.unwrap();
                let badge = d.symbols.iter().find(|s| s.name == "placed:named-brush-owner/Badge").unwrap();
                badge.art.appearance.stroke().unwrap().brush_placement.as_deref().map(str::to_owned)
            })
        };
        let named = Some(p.key.clone());

        // The file is drawn at twice its size and 10 pt to the right and down.
        let spaces = || {
            let mut art = p.art_in(&n, Some(&host)).remove(0);
            let space = |art: &Node| art.appearance.stroke().unwrap().brush_space.as_deref().map(|xf| xf.as_coeffs());
            let placed = space(&art);
            art.transform(Affine::translate((5.0, 0.0)), true);
            (placed, space(&art))
        };

        assert_eq!(owner(), None);
        assert_eq!(spaces(), (None, None));
        assert_eq!(mounted_owner(), None);
        assert_eq!(resources_owners(), [None, None]);
        {
            let _outer = BrushOwners::name();
            drop(BrushOwners::name());
            assert_eq!(owner().as_deref(), Some(p.key.as_str()));
            assert_eq!(spaces(), (Some([2.0, 0.0, 0.0, 2.0, 10.0, 10.0]), Some([2.0, 0.0, 0.0, 2.0, 15.0, 10.0])));
            assert_eq!(mounted_owner().as_deref(), Some(p.key.as_str()));
            assert_eq!(resources_owners(), [named.clone(), named], "copies kept without the guard are not used");
        }
        assert_eq!(owner(), None, "once the guard is dropped");
        assert_eq!(mounted_owner(), None, "once the guard is dropped");
        assert_eq!(resources_owners(), [None, None], "once the guard is dropped");
        let read = read_cached(&p).unwrap();
        assert!(host.placed_brush_owner(&p.key).is_some_and(|d| Arc::ptr_eq(&d, &read.doc)));
    }

    #[test]
    fn mounted_strokes_retain_exact_source_coordinates_before_rebasing() {
        let mut host = Document::new(100.0, 100.0);
        let p = placed("mounted-stroke-source-coordinates");
        let frame = Rect::new(-100_000.0, 0.0, 100.0, 100.0);
        let start = craft_geom::Point::new((1.0_f64 / 128.0).next_down(), 10.0);
        let path = craft_geom::shapes::line(start, (50.0, 10.0).into());
        let mut look = crate::Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Scatter".into());
        let source = path.to_bezpath();
        let art = Node::path(NodeId(1), path, look);
        let blob = ImageBlob::new("application/json", b"mounted-stroke-source-coordinates".to_vec());
        prime(&p, blob.bytes.clone(), (host.clone(), art, frame));
        host.images.insert(p.key.clone(), blob);
        host.mount_placed_resources([p.clone()]);
        let (local, _, origin) = p.mounted_art(&host).unwrap();
        assert_eq!(local.extras().mounted_stroke_path.as_deref().map(|(path, _)| path), Some(&source));
        assert_ne!(Affine::translate(origin) * local.stroke_path().unwrap(), source);
    }

    #[test]
    fn mounted_type_frame_preserves_source_brush_coordinates() {
        use crate::{Appearance, TextKind, TextObject};
        use craft_geom::{Point, Vec2};

        let origin = Vec2::new(-100_000.0, 0.0);
        let end = Point::new((1.0_f64 / 128.0).next_down(), 10.0);
        let mut text = TextObject::point(Point::ZERO, "", Default::default());
        text.kind = TextKind::Area { frame: craft_geom::shapes::line(end, (50.0, 10.0).into()) };
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        appearance.stroke_mut().unwrap().brush = Some("Scatter".into());
        text.type_path_paint = Some(Box::new(appearance));
        let mut art = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let source = art.type_path_shape().unwrap().stroke_path().unwrap();
        rebase_mounted_art(&mut art, Vec2::ZERO);
        assert!(art.type_path_shape().unwrap().extras().mounted_stroke_path.is_none());
        rebase_mounted_art(&mut art, origin);
        let frame = art.type_path_shape().unwrap();
        let (stored_source, stored_rebased) = frame.extras().mounted_stroke_path.as_deref().unwrap();
        let drawn = frame.stroke_path().unwrap();
        assert_eq!(stored_source, &source);
        assert_eq!(stored_rebased, &drawn);
        assert_ne!(Affine::translate(origin) * drawn, source);
    }

    #[test]
    fn live_expansion_reserves_placed_art_before_transforming_it() {
        let placement = placed("budgeted-art");
        let mut source = Document::new(100.0, 100.0);
        // The image keeps the same pixel payload across cloning and resource renaming.
        let pixels = Arc::new(crate::ImageBlob::new("image/png", Vec::new()));
        let image = Node::new(
            source.alloc_id(),
            NodeKind::Image(Box::new(ImageObject {
                key: "budget-image".into(),
                width: 10,
                height: 10,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: Some(pixels.clone()),
            })),
        );
        let mut art = Node::group(source.alloc_id(), vec![Arc::new(image)]);
        art.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(Node::group(source.alloc_id(), vec![]), true)));
        let art = Arc::new(art);
        let read = Arc::new(ReadDocument {
            key: placement.key.clone(),
            preview: false,
            bytes: Arc::new(vec![]),
            frame: Rect::new(0.0, 0.0, 100.0, 100.0),
            art: art.clone(),
            doc: Arc::new(source),
            linked: None,
            mounted_under: None,
            replaced: None,
            caches: Default::default(),
            inks: Default::default(),
        });
        let mut doc = Document::new(100.0, 100.0);
        Arc::make_mut(&mut doc.placed_reads.files).insert(placement.key.clone(), Some(read));
        let node = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placement.clone())));
        let count = art.count_with_masks();
        let refs = Arc::strong_count(&pixels);
        let charge = |nodes| {
            assert_eq!(Arc::strong_count(&pixels), refs);
            assert!(nodes == 0 || nodes == count);
            nodes == 0
        };
        let hooks = crate::live::Hooks { symbols: Some(&doc), reserve: Some(&charge), ..Default::default() };
        assert!(crate::live::expand_live_hooks(&node, hooks).is_empty());
        let left = std::cell::Cell::new(count);
        let charge = |nodes| {
            left.get().checked_sub(nodes).is_some_and(|remaining| {
                left.set(remaining);
                true
            })
        };
        let hooks = crate::live::Hooks { reserve: Some(&charge), ..hooks };
        assert_eq!(crate::live::expand_live_hooks(&node, hooks), placement.art_in(&node, Some(&doc)));
        assert_eq!(left.get(), 0);

        let replacement = Arc::new(Node::group(doc.alloc_id(), vec![art]));
        let replacement_count = replacement.count_with_masks();
        doc.set_placed_art(&placement.key, replacement);
        let charge = |nodes| nodes <= count;
        assert!(placement.art_in_budget(&node, Some(&doc), Some(&charge), None).is_none());
        let charge = |nodes| nodes <= replacement_count;
        assert!(placement.art_in_budget(&node, Some(&doc), Some(&charge), None).is_some());
    }

    /// Art that has moved into a mounted file's space with its masks keeps them; the unlinked mask
    /// that stayed behind takes the move. A graph's copy of a design moved with its unlinked mask.
    #[test]
    fn rebasing_leaves_the_masks_that_moved_with_a_graph() {
        let square = |id| {
            let shape = craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0));
            Node::path(NodeId(id), shape, crate::Appearance::default())
        };
        for in_graph in [true, false] {
            let mut mask = crate::OpacityMask::new(square(3), true);
            mask.linked = false;
            let mut copy = square(2);
            copy.extras_mut().mask = Some(Box::new(mask));
            copy.extras_mut().graph_design_art = true;
            let mut art = Node::group(NodeId(1), vec![Arc::new(copy)]);
            art.extras_mut().graph = in_graph.then(Box::default);
            let origin = craft_geom::Vec2::new(-30.0, 0.0);
            art.transform(Affine::translate(-origin), false);
            rebase_materialized_art(&mut art, origin);
            let copy = &art.children().unwrap()[0];
            let moved = Some(Rect::new(35.0, 5.0, 45.0, 15.0));
            assert_eq!(copy.geometric_bounds(), moved, "in a graph {in_graph}");
            assert_eq!(copy.extras().mask.as_ref().unwrap().art.geometric_bounds(), moved, "in a graph {in_graph}");
        }
    }

    /// The objects in a file that can place images count the images around the placed document that shows
    /// it, in art placed as the file has it and in art that a hook gives. Other objects have no count.
    #[test]
    fn placed_art_counts_the_images_around_the_placed_document() {
        let placement = placed("images-around");
        let square = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0)), crate::Appearance::default_art());
        let mut image = square(2);
        image.appearance.effects = vec![crate::Effect { id: "rasterize".into(), params: serde_json::json!({}), visible: true }];
        let inner = Node::new(NodeId(3), NodeKind::PlacedDocument(Box::new(placed("images-around-inner"))));
        let art = Node::group(NodeId(0), [square(1), image, inner].map(Arc::new).to_vec());
        let mut doc = Document::new(100.0, 100.0);
        doc.keep_placed_read(&placement, Arc::new(vec![]), (Document::new(40.0, 20.0), art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        let _reads = doc.use_prepared_placed_reads();

        let hook = |file: &FileArt<'_>| Some(file.art());
        for (around, counted) in [(None, None), (Some((6, 3)), Some((6, 3, 3)))] {
            let mut n = Node::new(NodeId(9), NodeKind::PlacedDocument(Box::new(placement.clone())));
            n.extras_mut().image_marks = around.map(|(draws, images)| Box::new(crate::ImageMarks { draws, images, ..Default::default() }));
            for (what, place) in [("placed", None), ("from a hook", Some(&hook as FileArtHook<'_>))] {
                let shown = placement.art_in_budget(&n, Some(&doc), None, place).expect("the file's art");
                let marks = |i: usize| shown.children().unwrap()[i].extras().image_marks.as_ref().map(|m| (m.draws, m.images, m.symbol_images));
                assert_eq!([0, 1, 2].map(marks), [None, counted, counted], "{what}, {around:?} around");
            }
        }
    }

    /// A file can place images when its art or the art of a symbol it shows has a Rasterize effect, or when
    /// it places another file. Symbols of plain art, and symbols that the art does not show, do not count.
    #[test]
    fn a_read_file_places_images_only_through_art_that_rasterizes() {
        let square = |rasterized: bool| {
            let mut n = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), crate::Appearance::default_art());
            if rasterized {
                n.appearance.effects = vec![crate::Effect { id: "rasterize".into(), params: serde_json::json!({}), visible: true }];
            }
            n
        };
        let instance = |symbol: &str| Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let inner = Node::new(NodeId(3), NodeKind::PlacedDocument(Box::new(placed("image-places-inner"))));
        let cases = [
            ("plain art", square(false), false),
            ("rasterized art", square(true), true),
            ("a symbol of plain art", instance("plain"), false),
            ("a symbol in a symbol of rasterized art", instance("nested"), true),
            ("a placed file", inner, true),
        ];
        for (what, art, places) in cases {
            let mut file = Document::new(40.0, 20.0);
            for (name, art) in [("plain", square(false)), ("image", square(true)), ("nested", instance("image"))] {
                file.symbols.push(crate::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
            }
            let read = ReadDocument {
                key: "image-places".into(),
                preview: false,
                bytes: Arc::new(vec![]),
                frame: Rect::new(0.0, 0.0, 40.0, 20.0),
                art: Arc::new(Node::group(NodeId(0), vec![Arc::new(art)])),
                doc: Arc::new(file),
                linked: None,
                mounted_under: None,
                replaced: None,
                caches: Default::default(),
                inks: Default::default(),
            };
            assert_eq!(read.holds_image_places(), places, "{what}");
        }
    }

    /// Every opacity mask in the file's art, linked or not and at any depth, takes the placement once,
    /// its strokes and pattern tiles included.
    #[test]
    fn placed_art_moves_and_scales_unlinked_opacity_masks_with_it() {
        let placement = placed("unlinked-masks");
        let square = |id| {
            let look = crate::Appearance::basic(crate::pattern::pattern_paint("Tile"), Paint::solid(vectorcraft_color::Color::WHITE), 1.0);
            Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 15.0, 15.0)), look)
        };
        for links in [[true, true], [true, false], [false, true], [false, false]] {
            let mut art = square(3);
            for (linked, id) in links.into_iter().zip([2, 1]) {
                let mut masked = square(id);
                let mut mask = crate::OpacityMask::new(art, true);
                mask.linked = linked;
                masked.extras_mut().mask = Some(Box::new(mask));
                art = masked;
            }
            let source = Document::new(40.0, 20.0);
            let read = Arc::new(ReadDocument {
                key: placement.key.clone(),
                preview: false,
                bytes: Arc::new(vec![]),
                frame: Rect::new(0.0, 0.0, 40.0, 20.0),
                art: Arc::new(Node::group(NodeId(0), vec![Arc::new(art)])),
                doc: Arc::new(source),
                linked: None,
                mounted_under: None,
                replaced: None,
                caches: Default::default(),
                inks: Default::default(),
            });
            let mut doc = Document::new(100.0, 100.0);
            Arc::make_mut(&mut doc.placed_reads.files).insert(placement.key.clone(), Some(read));
            let node = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placement.clone())));
            let shown = placement.art_in(&node, Some(&doc));
            let mut n = shown[0].children().unwrap()[0].as_ref();
            let mut masks = 0;
            loop {
                assert_eq!(n.geometric_bounds(), Some(Rect::new(20.0, 20.0, 40.0, 40.0)), "{links:?}, mask {masks}");
                assert_eq!(n.appearance.stroke().unwrap().width, 2.0, "{links:?}, mask {masks}: the stroke scales with the placement");
                let Some(Paint::Pattern { xf, .. }) =
                    n.appearance.items.iter().map(AppearanceItem::paint).find(|p| matches!(p, Paint::Pattern { .. }))
                else {
                    panic!("the pattern fill")
                };
                assert_eq!(*xf, Affine::translate((10.0, 10.0)) * Affine::scale(2.0), "{links:?}, mask {masks}: tiles move once");
                let Some(mask) = n.extras().mask.as_ref() else { break };
                n = &mask.art;
                masks += 1;
            }
            assert_eq!(masks, 2);
        }
    }

    /// Nested open checks skip both new and cached art, and restore ordinary reads afterward.
    #[test]
    fn open_checks_leave_placed_documents_for_drawing_afterward() {
        set_loader(stub_loader);
        let p = placed("open-check-1");
        let bytes = Arc::new(b"leaf".to_vec());
        with_previews(|| assert!(read(&p, &bytes).is_none()));
        assert!(read(&p, &bytes).is_some());
        with_previews(|| {
            assert!(read(&p, &bytes).is_none());
            with_previews(|| assert!(read(&p, &bytes).is_none()));
            assert!(read(&p, &bytes).is_none());
        });
        assert!(read(&p, &bytes).is_some());
    }

    /// A color-masked image in a placed document's art keeps its masked pixels under the prefixed
    /// names its resources get.
    #[test]
    fn a_color_mask_takes_the_prefixed_image_names() {
        let im =
            ImageObject { key: "own".into(), width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(7), NodeKind::Image(Box::new(im)));
        n.extras_mut().color_mask = Some(Box::new(crate::color_mask::ColorMask {
            key: "masked".into(),
            from: "own".into(),
            background: Default::default(),
            colors: vec![],
            contiguous: true,
            measure: Default::default(),
            tolerance: 10.0,
            softness: 10.0,
        }));
        rename(&mut n, "p:");
        let NodeKind::Image(im) = &n.kind else { panic!("an image") };
        let m = Document::color_mask_of(&n).unwrap();
        assert_eq!((im.key.as_str(), m.key.as_str(), m.from.as_str()), ("p:own", "p:masked", "p:own"));
        assert!(m.made_for(im));
    }

    /// The paints that a graph of a placed file keeps for its series, and the paints, textures and brushes
    /// that a Shaper group keeps for its faces and edges, name the resources of the file.
    #[test]
    fn stored_looks_of_graphs_and_shaper_groups_take_the_prefixed_names() {
        use crate::pattern::pattern_paint;
        use crate::shaper::{EdgeEdit, ShaperSpec};

        let mut look = crate::Appearance::basic(pattern_paint("Tile"), Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Nib".into());
        let params = serde_json::json!({"material": {"maps": {"baseColor": {"key": "texture"}}}});
        look.effects.push(crate::Effect { id: "threeD.extrude".into(), params, visible: true });
        let edge = EdgeEdit { source: 0, sides: [vec![0], vec![]], anchor: craft_geom::Point::ZERO, erase: false, paint: Some(look) };
        let mut shaper = Node::group(NodeId(1), vec![]);
        shaper.extras_mut().shaper = Some(Box::new(ShaperSpec { edges: vec![edge], ..Default::default() }));
        let mut graph = Node::group(NodeId(2), vec![]);
        let series_paints = vec![crate::graph::SeriesPaint { fill: Some(pattern_paint("Bars")), ..Default::default() }];
        graph.extras_mut().graph = Some(Box::new(crate::graph::GraphSpec { series_paints, ..Default::default() }));

        let mut art = Node::group(NodeId(3), vec![Arc::new(shaper), Arc::new(graph)]);
        rename_resources(&mut art, "p:", BrushNames::Placement("file"));
        let [shaper, graph] = art.children().unwrap().as_slice() else { panic!("two members") };
        let look = shaper.extras().shaper.as_ref().unwrap().looks().next().unwrap();
        let named = |p: &Paint| if let Paint::Pattern { pattern, .. } = p { pattern.clone() } else { String::new() };
        assert_eq!(named(&look.fill().unwrap().paint), "p:Tile");
        assert_eq!(look.material_texture_keys().collect::<Vec<_>>(), ["p:texture"]);
        let stroke = look.stroke().unwrap();
        assert_eq!((stroke.brush.as_deref(), stroke.brush_placement.as_deref()), (Some("Nib"), Some("file")));
        assert_eq!(crate::swatches::graph_paints(graph).map(named).collect::<Vec<_>>(), ["p:Bars"]);
    }

    #[test]
    fn round_trips_through_json() {
        let n = Node::new(NodeId(3), NodeKind::PlacedDocument(Box::new(placed("doc1-1"))));
        let v = serde_json::to_value(&n).unwrap();
        assert_eq!(v["kind"]["type"], "placeddocument");
        assert_eq!(v["kind"]["link"]["path"], "/art/logo.vectorcraft");
        // The box of a PDF page is written only when it isn't the crop box.
        assert!(v["kind"].get("page_box").is_none(), "{v}");
        let back: Node = serde_json::from_value(v).unwrap();
        assert_eq!(back, n);
        assert_eq!(key_for("img00", 2, true, PageBox::Crop), "img00-2b");
        assert_eq!(key_for("img00", 2, false, PageBox::Crop), "img00-2");
        assert_eq!(key_for("img00", 2, false, PageBox::Trim), "img00-2trim");
        let mut trim = placed("doc1-1trim");
        trim.page_box = PageBox::Trim;
        let v = serde_json::to_value(&trim).unwrap();
        assert_eq!(v["page_box"], "trim");
        assert_eq!(serde_json::from_value::<PlacedDocument>(v).unwrap(), trim);
    }

    /// A document can hold resources of its own under names that placed documents' take, as a save for
    /// a version before placed documents writes them. Only the mounted ones are dropped.
    #[test]
    fn dropping_mounted_resources_leaves_the_documents_own() {
        fn give(d: &mut Document, name: &str) {
            let art = Arc::new(Node::group(NodeId(60), vec![]));
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: art.clone() });
            d.patterns.push(PatternDef::new(name, vec![art]));
            d.images.insert(name.into(), ImageBlob::new("image/png", vec![1, 2, 3]));
        }
        fn names(d: &Document) -> [Vec<String>; 3] {
            [
                d.symbols.iter().map(|s| s.name.clone()).collect(),
                d.patterns.iter().map(|p| p.name.clone()).collect(),
                d.images.keys().cloned().collect(),
            ]
        }
        let mut file = Document::new(40.0, 20.0);
        give(&mut file, "Own");
        give(&mut file, "Added");
        let mut d = Document::new(200.0, 200.0);
        give(&mut d, "placed:doc1-1/Own");
        let own = names(&d);
        // Nothing is mounted.
        d.drop_placed_resources();
        assert_eq!(names(&d), own);
        // The file's `Own` has a name that the document uses, and `Added` is mounted.
        add_resources(&mut d, &file, "doc1-1", &prefix("doc1-1"));
        assert_eq!(names(&d).map(|names| names.len()), own.each_ref().map(|names| names.len() + 1));
        d.drop_placed_resources();
        assert_eq!(names(&d), own);
    }

    #[test]
    fn the_art_and_its_resources_join_only_a_prepared_copy_under_their_own_names() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        d.symbols.push(Symbol {
            dynamic: false,
            name: "Star".into(),
            art: Arc::new(Node::new(NodeId(60), NodeKind::Group { children: vec![], clip: false })),
        });
        d.images.insert("doc1-1".into(), ImageBlob::new("application/json", b"nest".to_vec()));
        let p = placed("doc1-1");
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())))).unwrap();
        assert!(d.has_placed());
        let prepared = d.with_placed_art();
        let names: Vec<&str> = prepared.symbols.iter().map(|s| s.name.as_str()).collect();
        // The placed document inside is read too, its resources under its own names.
        assert_eq!(names, ["Star", "placed:doc1-1/Star", "placed:placed:doc1-1/inner/Star"]);
        assert!(prepared.images.contains_key("placed:doc1-1/pic"));
        assert_eq!(d.symbols.len(), 1, "the document itself is unchanged");
        // The art: a group of the drawing, its resources renamed.
        let n = d.node(NodeId(7)).unwrap();
        let art = p.art(n);
        let [g] = &art[..] else { panic!("{art:?}") };
        let mut refs = vec![];
        g.walk(&mut |c| match &c.kind {
            NodeKind::SymbolInstance { symbol, .. } => refs.push(symbol.clone()),
            NodeKind::PlacedDocument(q) => {
                // Its 10×10 box at the file's origin, scaled ×2 into the box at (10, 10).
                assert_eq!(q.bounds(), Rect::new(10.0, 10.0, 30.0, 30.0));
                refs.push(q.key.clone())
            }
            _ => {}
        });
        assert_eq!(refs, ["placed:doc1-1/Star", "placed:doc1-1/inner"]);
        // For older apps: plain groups all the way down.
        let mut older = prepared.clone().into_owned();
        older.placed_as_groups();
        assert!(!older.has_placed());
        // The groups use the resources, so they are not dropped with those only mounted.
        older.drop_placed_resources();
        let names: Vec<&str> = older.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Star", "placed:doc1-1/Star", "placed:placed:doc1-1/inner/Star"]);
        assert!(older.images.contains_key("placed:doc1-1/pic"));
        let mut saved = prepared.into_owned();
        saved.drop_placed_resources();
        assert_eq!((saved.symbols.len(), saved.images.len()), (1, 1));
    }

    /// The groups of a file placed twice, with a placed document inside it, and the resources they
    /// use have no id that another object has. The document's own objects keep theirs.
    #[test]
    fn groups_for_older_versions_have_ids_of_their_own() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        let own = |id| Arc::new(Node::group(NodeId(id), vec![]));
        // The file has objects 50 and 51, and the document has others with these ids.
        d.symbols.push(Symbol { dynamic: false, name: "Star".into(), art: own(50) });
        d.images.insert("ids-1".into(), ImageBlob::new("application/json", b"nest ids".to_vec()));
        let layer = d.layers[0].id;
        for (i, id) in [7, 8].into_iter().enumerate() {
            d.insert(Some(layer), i, Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed("ids-1"))))).unwrap();
        }
        d.insert(Some(layer), 2, Arc::unwrap_or_clone(own(51))).unwrap();
        let mut older = d.with_placed_art().into_owned();
        older.placed_as_groups();
        assert!(!older.has_placed());
        let mut seen = BTreeSet::new();
        let mut instances = 0;
        older.visit_stored(|n, _| {
            assert!(n.id.0 != 0 && n.id.0 < older.peek_next_id() && seen.insert(n.id.0), "{} repeats or is missing", n.id.0);
            instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. }));
        });
        assert!(instances >= 4, "both placements and the one inside each: {instances}");
        let children = older.layers[0].children().unwrap();
        assert_eq!(children.iter().map(|c| c.id.0).collect::<Vec<_>>(), [7, 8, 51]);
        assert!(std::ptr::eq(older.node(NodeId(51)).unwrap(), &*children[2]));
        assert_eq!(older.symbols[0].art.id, NodeId(50));
        // Opening the save changes none of them.
        let saved = older.clone();
        older.fix_next_id();
        assert_eq!(older.layers, saved.layers);
    }

    /// A connector and a dimension of a placed file that are linked to an object the art lacks let go
    /// of it: its id is that of an object of the document here.
    #[test]
    fn groups_for_older_versions_hold_no_links_out_of_their_art() {
        use crate::connector::{Binding, Connector, Port, Route};
        use crate::dimension::{Dimension, DimensionSource};
        let rect = |id| {
            let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            Node::path(NodeId(id), path, Appearance::default_art())
        };
        let to = |id| Some(Binding { object: NodeId(id), port: Port::Top });
        let mut wire = rect(61);
        wire.extras_mut().connector = Some(Connector { route: Route::Straight, start: to(60), end: to(70), keep_copied_route: false });
        let mut measure = rect(62);
        measure.extras_mut().dimension = Some(Box::new(Dimension {
            mode: Default::default(),
            a: craft_geom::Point::ZERO,
            b: craft_geom::Point::new(10.0, 0.0),
            vertex: craft_geom::Point::ZERO,
            offset: 10.0,
            length: 10.0,
            options: Default::default(),
            source: Some(DimensionSource::Circle { node: NodeId(70) }),
            orientation: Default::default(),
            moved: None,
            inks: Default::default(),
        }));
        let art = Node::group(NodeId(0), [rect(60), wire, measure].map(Arc::new).to_vec());
        let blob = ImageBlob::new("application/json", b"links out of the art".to_vec());
        prime(&placed("links-out"), blob.bytes.clone(), (Document::new(40.0, 20.0), art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("links-out".into(), blob);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(placed("links-out"))))).unwrap();
        d.insert(Some(layer), 1, rect(70)).unwrap();
        let mut older = d.with_placed_art().into_owned();
        older.placed_as_groups();
        let shown = older.layers[0].children().unwrap()[0].children().unwrap()[0].children().unwrap();
        assert_eq!(shown.len(), 3);
        let connector = shown[1].extras().connector.unwrap();
        assert_eq!((connector.start.map(|b| b.object), connector.end), (Some(NodeId(60)), None));
        let measured = shown[2].extras().dimension.as_ref().unwrap();
        assert_eq!(measured.source, None);
        // The file is placed at twice its size, at (10, 10).
        assert_eq!((measured.a, measured.b), ((10.0, 10.0).into(), (30.0, 10.0).into()), "the points move with the art");
    }

    /// The document's own symbols and patterns keep their ids before the art of a placed document,
    /// those that an earlier save for an older version named for a placed document included.
    #[test]
    fn groups_for_older_versions_leave_the_ids_of_the_documents_named_resources() {
        fn give(d: &mut Document, name: &str, ids: [u64; 2]) {
            let [symbol, tile] = ids.map(|id| Arc::new(Node::group(NodeId(id), vec![])));
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: symbol });
            d.patterns.push(PatternDef::new(name, vec![tile]));
        }
        let mut file = Document::new(40.0, 20.0);
        give(&mut file, "Own", [60, 61]);
        give(&mut file, "Added", [60, 61]);
        let art = Node::group(NodeId(0), [60, 61].map(|id| Arc::new(Node::group(NodeId(id), vec![]))).to_vec());
        let blob = ImageBlob::new("application/json", b"own names".to_vec());
        prime(&placed("own-names"), blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("own-names".into(), blob);
        give(&mut d, "placed:own-names/Own", [60, 61]);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(placed("own-names"))))).unwrap();
        let mut older = d.with_placed_art().into_owned();
        older.placed_as_groups();
        let names: Vec<&str> = older.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["placed:own-names/Own", "placed:own-names~2/Own", "placed:own-names~2/Added"]);
        assert_eq!((older.symbols[0].art.id, older.patterns[0].art[0].id), (NodeId(60), NodeId(61)));
        let mut seen = BTreeSet::new();
        older.visit_stored(|n, _| assert!(n.id.0 != 0 && seen.insert(n.id), "{:?} repeats or is missing", n.id));
        assert_eq!(seen.len(), 11);
    }

    /// Images that joined a document from a placed file stay marked as the previews they are, under
    /// the keys they got. The key of one that did not join marks no other image.
    #[test]
    fn previews_in_an_opened_file_stay_marked_under_their_new_keys() {
        let blob = |bytes: &[u8]| ImageBlob::new("image/png", bytes.to_vec());
        let mut file = Document::new(40.0, 20.0);
        for key in ["kept", "clash", "unused", "photo"] {
            file.images.insert(key.into(), blob(key.as_bytes()));
        }
        let previews: BTreeSet<String> = ["kept", "clash", "unused"].map(String::from).into();
        file.placed_preview_keys = previews.clone();
        file.placed_preview_read_limit = previews.clone();
        file.image_preview_read_limit = previews;
        let read = ReadDocument {
            key: "file".into(),
            preview: false,
            bytes: Default::default(),
            frame: Rect::new(0.0, 0.0, 40.0, 20.0),
            art: Arc::new(Node::group(NodeId(0), vec![])),
            doc: Arc::new(file),
            linked: None,
            mounted_under: None,
            replaced: None,
            caches: Default::default(),
            inks: Default::default(),
        };
        let mut d = Document::new(200.0, 200.0);
        for (key, bytes) in [("kept", "kept"), ("clash", "other"), ("clash 2", "clash"), ("unused", "other"), ("photo", "photo")] {
            d.images.insert(key.into(), blob(bytes.as_bytes()));
        }
        d.keep_placed_reads_of(&read, &BTreeMap::from([("clash".into(), "clash 2".into())]));
        for (what, keys) in [
            ("preview", &d.placed_preview_keys),
            ("placed read limit", &d.placed_preview_read_limit),
            ("image read limit", &d.image_preview_read_limit),
        ] {
            assert_eq!(keys.iter().collect::<Vec<_>>(), ["clash 2", "kept"], "{what}");
        }
    }

    /// The plain group for a placed document leaves out its visible Pathfinder effect, which does
    /// nothing on a placed document, and keeps the hidden one.
    #[test]
    fn a_placed_document_as_a_group_leaves_out_its_pathfinder_effect() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("doc-effects".into(), ImageBlob::new("application/json", b"leaf: effects".to_vec()));
        let effect = |id: &str, visible| crate::Effect { id: id.into(), params: serde_json::json!({}), visible };
        let kept = [effect("pathfinder.divide", false), effect("stylize.dropShadow", true)];
        let mut n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(placed("doc-effects"))));
        n.appearance.effects = vec![effect("pathfinder.add", true)];
        n.appearance.effects.extend(kept.clone());
        d.insert(d.default_layer(), 0, n).unwrap();
        let mut older = d.with_editable_placed_art().into_owned();
        older.placed_as_groups();
        let group = older.node(NodeId(7)).unwrap();
        assert!(matches!(group.kind, NodeKind::Group { .. }));
        assert_eq!(group.appearance.effects, kept);
    }

    /// The group that waits for the faces of a placed document's 3D effect keeps its Pathfinder effect and
    /// is marked. Without a visible 3D effect it is the plain group.
    #[test]
    fn a_placed_document_as_a_waiting_group_keeps_its_pathfinder_effect_with_a_3d_effect() {
        const EXTRUDE: &str = "threeD.extrude";
        const ADD: &str = "pathfinder.add";
        const SHADOW: &str = "stylize.dropShadow";
        set_loader(stub_loader);
        for (effects, hidden, kept) in [
            (vec![EXTRUDE, ADD, SHADOW], "", vec![EXTRUDE, ADD, SHADOW]),
            (vec![ADD, EXTRUDE], "", vec![ADD, EXTRUDE]),
            (vec![EXTRUDE, ADD], EXTRUDE, vec![EXTRUDE]),
            (vec![ADD, SHADOW], "", vec![SHADOW]),
        ] {
            let mut d = Document::new(200.0, 200.0);
            d.images.insert("doc-waiting".into(), ImageBlob::new("application/json", b"leaf: waiting".to_vec()));
            let mut n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(placed("doc-waiting"))));
            let effect = |id: &&str| crate::Effect { id: (*id).into(), params: serde_json::json!({}), visible: *id != hidden };
            n.appearance.effects = effects.iter().map(effect).collect();
            d.insert(d.default_layer(), 0, n).unwrap();
            let mut older = d.with_editable_placed_art().into_owned();
            older.placed_as_groups_awaiting_faces();
            let group = older.node(NodeId(7)).unwrap();
            assert!(matches!(group.kind, NodeKind::Group { .. }));
            let ids: Vec<&str> = group.appearance.effects.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, kept, "{effects:?}, {hidden:?} hidden");
            assert_eq!(group.awaits_faces(), kept.contains(&ADD), "{effects:?}, {hidden:?} hidden");
        }
    }

    /// The plain group for a placed document has its link, SVG id, class, data and event, and its
    /// mode in a compound shape.
    #[test]
    fn a_placed_document_as_a_group_keeps_its_attributes_and_shape_mode() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("doc-attributes".into(), ImageBlob::new("application/json", b"leaf: attributes".to_vec()));
        let mut n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(placed("doc-attributes"))));
        n.edit_attrs(|a| {
            a.url = "https://example.com/placed".into();
            a.svg_id = Some("the-file".into());
            a.classes = vec!["file".into()];
            a.data = vec![("part".into(), "file".into())];
            a.events = vec![("onclick".into(), "show()".into())];
        });
        n.extras_mut().shape_mode = crate::ShapeMode::Subtract;
        let attrs = n.extras().attrs.clone();
        d.insert(d.default_layer(), 0, n).unwrap();
        let mut older = d.with_editable_placed_art().into_owned();
        older.placed_as_groups();
        let group = older.node(NodeId(7)).unwrap();
        assert!(matches!(group.kind, NodeKind::Group { .. }));
        assert_eq!(group.url(), Some("https://example.com/placed"));
        assert_eq!(group.extras().attrs, attrs);
        assert_eq!(group.extras().shape_mode, crate::ShapeMode::Subtract);
    }

    /// `width` × 10, filled with `fill`.
    fn bar(width: f64, fill: Paint) -> Node {
        let rect = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, width, 10.0));
        Node::path(NodeId(9), rect, crate::Appearance::basic(fill, Paint::None, 0.0))
    }

    fn symbol(name: &str, art: Node) -> Symbol {
        Symbol { dynamic: false, name: name.into(), art: Arc::new(art) }
    }

    fn instance(symbol: &str) -> Arc<Node> {
        Arc::new(Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }))
    }

    /// A document with resources of its own where those of a placed file go shows and saves the
    /// file's, under names that neither its own resources nor another placed document have.
    #[test]
    fn a_placed_file_does_not_show_the_documents_own_resources() {
        const KEY: &str = "placed-again";
        fn own_symbol(d: &mut Document) {
            d.symbols.push(symbol(&format!("placed:{KEY}/Star"), bar(20.0, Paint::None)));
        }
        fn image(bytes: [u8; 3]) -> ImageBlob {
            ImageBlob::new("image/png", bytes.to_vec())
        }
        fn own_image(d: &mut Document, bytes: [u8; 3]) {
            d.images.insert(format!("placed:{KEY}/pic"), image(bytes));
        }
        fn names(d: &Document) -> [Vec<String>; 3] {
            [
                d.symbols.iter().map(|s| s.name.clone()).collect(),
                d.patterns.iter().map(|p| p.name.clone()).collect(),
                d.images.keys().cloned().collect(),
            ]
        }
        type Own = fn(&mut Document);
        let cases: [(&str, Own, &str); _] = [
            ("nothing", |_| {}, "placed:placed-again/"),
            ("the same image", |d| own_image(d, [1, 2, 3]), "placed:placed-again/"),
            (
                "the symbol of a key that starts the same",
                |d| d.symbols.push(symbol("placed:placed-again2/Star", bar(20.0, Paint::None))),
                "placed:placed-again/",
            ),
            ("a symbol", own_symbol, "placed:placed-again~2/"),
            (
                "a pattern",
                |d| d.patterns.push(PatternDef::new(&format!("placed:{KEY}/Tile"), vec![Arc::new(bar(20.0, Paint::None))])),
                "placed:placed-again~2/",
            ),
            ("another image", |d| own_image(d, [4, 5, 6]), "placed:placed-again~2/"),
            (
                "the copy of a symbol without its 9-slice guides",
                |d| d.symbols.push(symbol("placed:placed-again.unsliced/Star", bar(20.0, Paint::None))),
                "placed:placed-again~2/",
            ),
            (
                "a symbol under the next number too",
                |d| {
                    own_symbol(d);
                    d.symbols.push(symbol("placed:placed-again~2/Other", bar(20.0, Paint::None)));
                },
                "placed:placed-again~3/",
            ),
            (
                "a file stored under the next number too",
                |d| {
                    own_symbol(d);
                    d.images.insert("placed-again~2".into(), ImageBlob::new("application/json", b"other".to_vec()));
                },
                "placed:placed-again~3/",
            ),
        ];

        let mut file = Document::new(40.0, 20.0);
        file.symbols.push(symbol("Star", bar(10.0, Paint::None)));
        file.patterns.push(PatternDef::new("Tile", vec![Arc::new(bar(10.0, Paint::None))]));
        file.images.insert("pic".into(), image([1, 2, 3]));
        let art = Node::group(NodeId(0), vec![instance("Star"), Arc::new(bar(5.0, crate::pattern::pattern_paint("Tile")))]);
        let frame = file.artboards[0].rect;
        let p = placed(KEY);
        let blob = ImageBlob::new("application/json", KEY.as_bytes().to_vec());
        prime(&p, blob.bytes.clone(), (file, art, frame));
        let n = Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())));
        // The names that the art shown takes its symbol and its pattern from.
        let used = |doc: Option<&Document>| {
            let mut used = vec![];
            for art in p.art_in(&n, doc) {
                art.walk(&mut |c| match (&c.kind, c.appearance.fill_paint()) {
                    (NodeKind::SymbolInstance { symbol, .. }, _) => used.push(symbol.clone()),
                    (_, Paint::Pattern { pattern, .. }) => used.push(pattern.to_string()),
                    _ => {}
                });
            }
            used
        };
        let width = |art: &Node| art.geometric_bounds().unwrap().width();

        for (case, own, prefix) in cases {
            let mut host = Document::new(200.0, 200.0);
            own(&mut host);
            host.images.insert(p.key.clone(), blob.clone());
            host.insert(Some(host.layers[0].id), 0, n.clone()).unwrap();
            let before = names(&host);
            let want = ["Star", "Tile"].map(|name| format!("{prefix}{name}"));

            let reads = host.nest_placed_reads();
            let mounted = host.with_placed_art().into_owned();
            assert_eq!(used(None), want, "{case}: the reads of the output");
            drop(reads);
            // Preparing it again, with the names of the first time in it, gives the same ones.
            let again = mounted.with_placed_art().into_owned();
            assert_eq!(names(&again), names(&mounted), "{case}");
            for d in [&mounted, &again] {
                assert_eq!(used(Some(d)), want, "{case}");
                let star = d.symbols.iter().find(|s| s.name == want[0]).unwrap();
                assert_eq!(width(&star.art), 10.0, "{case}: the file's symbol");
                assert_eq!(width(&d.pattern(&want[1]).unwrap().art[0]), 10.0, "{case}: the file's pattern");
                assert_eq!(d.images.get(&format!("{prefix}pic")), Some(&image([1, 2, 3])), "{case}");
            }
            assert_eq!(used(Some(&host)), want, "{case}: before the document is prepared");
            // Its own symbol and pattern are as they were.
            for s in &host.symbols {
                assert!(mounted.symbols.contains(s), "{case}: {}", s.name);
            }
            for own in &host.patterns {
                assert_eq!(mounted.pattern(&own.name), Some(own), "{case}");
            }

            let mut older = mounted.clone();
            older.placed_as_groups();
            older.drop_placed_resources();
            for name in &want {
                assert!(older.symbols.iter().any(|s| s.name == *name) || older.pattern(name).is_some(), "{case}: {name} is saved");
            }
            for mut d in [mounted, again] {
                d.drop_placed_resources();
                assert_eq!(names(&d), before, "{case}");
            }
        }
    }

    /// A document placed in a file that is mounted under a number is found by its verified read, and
    /// its resources are named after that file's.
    #[test]
    fn a_document_placed_in_a_numbered_file_keeps_its_verified_read() {
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let (outer, inner) = (placed("placed-again-outer"), placed("inner"));
        let [outer_blob, inner_blob] = [b"outer", b"inner"].map(|bytes| ImageBlob::new("application/json", bytes.to_vec()));
        let mut leaf = Document::new(40.0, 20.0);
        leaf.symbols.push(symbol("Leaf", bar(10.0, Paint::None)));
        let mut file = Document::new(40.0, 20.0);
        file.symbols.push(symbol("Star", bar(10.0, Paint::None)));
        file.images.insert(inner.key.clone(), inner_blob.clone());
        file.keep_placed_read(&inner, inner_blob.bytes.clone(), (leaf, Node::group(NodeId(0), vec![instance("Leaf")]), frame));
        let art = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(inner)));

        let mut host = Document::new(200.0, 200.0);
        host.symbols.push(symbol("placed:placed-again-outer/Star", bar(20.0, Paint::None)));
        host.images.insert(outer.key.clone(), outer_blob.clone());
        host.keep_placed_read(&outer, outer_blob.bytes.clone(), (file, Node::group(NodeId(0), vec![Arc::new(art)]), frame));
        host.insert(Some(host.layers[0].id), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(outer)))).unwrap();
        let _reads = host.use_prepared_placed_reads();
        let mounted = host.with_placed_art();
        let names: Vec<&str> = mounted.symbols.iter().map(|s| s.name.as_str()).collect();
        let leaf = "placed:placed:placed-again-outer~2/inner/Leaf";
        assert_eq!(names, ["placed:placed-again-outer/Star", "placed:placed-again-outer~2/Star", leaf]);
    }

    /// The verified read of a file is not that of a file whose own key ends with a number after its
    /// key. A number that only the names of an outer file's resources have is left out.
    #[test]
    fn a_key_that_ends_with_a_number_has_no_verified_read_of_another_file() {
        let read = |doc: Document| (doc, Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
        let mut file = Document::new(40.0, 20.0);
        file.keep_placed_read(&placed("inner"), Arc::new(vec![]), read(Document::new(40.0, 20.0)));
        let mut host = Document::new(200.0, 200.0);
        host.keep_placed_read(&placed("ends-numbered"), Arc::new(vec![]), read(file));
        let cases = [
            ("ends-numbered", Some("ends-numbered")),
            ("ends-numbered~2", None),
            ("placed:ends-numbered/inner", Some("inner")),
            ("placed:ends-numbered~2/inner", Some("inner")),
            ("placed:ends-numbered/inner~2", None),
        ];
        for (key, want) in cases {
            assert_eq!(prepared_entry(&host.prepared_placed, key, MAX_DEPTH).map(|read| read.key.as_str()), want, "{key}");
        }
    }

    /// The colors of the document's own symbol keep their swatches when a file is mounted whose
    /// resources would have that symbol's name.
    #[test]
    fn mounting_a_file_leaves_the_swatch_links_of_the_documents_own_symbol() {
        use vectorcraft_color::Color;

        let ink = |color: Color| Swatch { name: "Ink".into(), paint: Paint::solid(color), global: true, spot: true };
        let inked = || bar(10.0, Paint::Solid { color: Color::BLACK, swatch: Some("Ink".into()), tint: 1.0 });
        let p = placed("placed-again-swatches");
        let mut file = Document::new(40.0, 20.0);
        file.swatches.push(ink(Color::BLACK));
        file.symbols.push(symbol("Star", inked()));
        let frame = file.artboards[0].rect;
        let blob = ImageBlob::new("application/json", b"placed-again-swatches".to_vec());
        prime(&p, blob.bytes.clone(), (file, Node::group(NodeId(0), vec![instance("Star")]), frame));

        let mut host = Document::new(200.0, 200.0);
        host.swatches.push(ink(Color::WHITE));
        host.symbols.push(symbol("placed:placed-again-swatches/Star", inked()));
        host.images.insert(p.key.clone(), blob);
        host.separate_placed_swatches();
        host.mount_placed_resources([p]);
        let links: Vec<_> = host
            .symbols
            .iter()
            .map(|s| match s.art.appearance.fill_paint() {
                Paint::Solid { swatch, .. } => (s.name.as_str(), swatch),
                paint => panic!("{paint:?}"),
            })
            .collect();
        // The document defines the file's Ink otherwise, so the file's symbol lets go of it.
        assert_eq!(links, [("placed:placed-again-swatches/Star", Some("Ink".into())), ("placed:placed-again-swatches~2/Star", None)]);
    }

    #[test]
    fn prepared_nested_reads_past_the_vector_budget_show_their_previews() {
        let mut png = vec![];
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 200, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let png = Arc::new(png);
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let parent_bytes = Arc::new(b"nest".to_vec());
        let child_bytes = Arc::new(b"leaf".to_vec());
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        let mut children = vec![];
        for i in 0..=MAX_PLACED_READS {
            let parent = placed(&format!("budget-parent-{i}"));
            let child = placed("budget-child");
            let mut child_doc = Document::new(40.0, 20.0);
            child_doc.images.insert("pixel".into(), ImageBlob::new("image/png", png.to_vec()));
            let raster = ImageObject {
                key: "pixel".into(),
                width: 2,
                height: 2,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let raster = Node::new(NodeId(0), NodeKind::Image(Box::new(raster)));
            let mut source = Document::new(40.0, 20.0);
            source.images.insert(
                child.key.clone(),
                ImageBlob { mime: "application/json".into(), bytes: child_bytes.clone(), proxy: Some(png.clone()), file_font: Default::default() },
            );
            source.keep_placed_read(&child, child_bytes.clone(), (child_doc, raster, frame));
            let art = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(child.clone())));
            d.keep_placed_read(&parent, parent_bytes.clone(), (source, art, frame));
            d.images.insert(
                parent.key.clone(),
                ImageBlob { mime: "application/json".into(), bytes: parent_bytes.clone(), proxy: None, file_font: Default::default() },
            );
            children.push(PlacedDocument { key: format!("{}{}", prefix(&parent.key), child.key), ..child });
            d.insert(Some(layer), i, Node::new(NodeId(100 + i as u64), NodeKind::PlacedDocument(Box::new(parent)))).unwrap();
        }
        let _reads = d.use_prepared_placed_reads();
        let output = d.with_placed_art();
        let mut previews = 0;
        for child in &children {
            let art = child.art(&Node::group(NodeId(0), vec![]));
            assert!(!art.is_empty());
            art[0].walk(&mut |n| {
                if let NodeKind::Image(image) = &n.kind {
                    assert!(output.images.contains_key(&image.key), "missing image {}", image.key);
                    previews += usize::from(image.key.ends_with("/preview"));
                }
            });
        }
        assert_eq!(previews, 1);
        assert_eq!(output.placed_preview_read_limit.len(), 1);

        let (capped, incomplete) = d.collect_placed_art(None, Some(12), false, None);
        assert!(incomplete);
        assert!(capped.placed_preview_read_limit.is_empty());
        assert_eq!(children.iter().filter(|child| capped.images.contains_key(&format!("{}pixel", prefix(&child.key)))).count(), 12);

        let (bitmap, incomplete) = d.with_bitmap_placed_art();
        assert!(!incomplete);
        assert!(bitmap.placed_preview_read_limit.is_empty());
        for child in &children {
            let key = format!("{}pixel", prefix(&child.key));
            assert!(bitmap.images.contains_key(&key), "bitmap output reads {key}");
        }
    }

    /// A file whose inks became RGB is kept read for the four color settings used last, and one
    /// without such inks once for all of them. Settings it isn't kept for get the read used last
    /// where nothing can be read, and so do those it is read for while an image it links to is gone.
    #[test]
    fn a_file_is_kept_read_for_the_color_settings_used_last() {
        let settings = |cmyk: &str, bpc| Arc::new(Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), bpc, ..Default::default() }).unwrap());
        let all = [
            settings(cms::DEVICE_CMYK, true),
            settings(cms::GENERIC_CMYK, true),
            settings(cms::FOGRA51_CMYK, true),
            settings(cms::FOGRA51_CMYK, false),
            settings(cms::FOGRA52_CMYK, true),
        ];
        let p = placed("ink-settings");
        let bytes = Arc::new(b"ink settings".to_vec());
        let read = || (Document::new(40.0, 20.0), Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
        let kept = || all.each_ref().map(|cms| cms::with_active(cms.clone(), || read_cached_file(&p, &bytes)));
        for cms in &all {
            cms::with_active(cms.clone(), || {
                let ((), inks) = watch_inks(|| drop(crate::source_icc::cmyk_source(None)));
                prime_with_inks(&p, bytes.clone(), inks, read());
            });
        }

        let by_settings = kept();
        assert_eq!(by_settings.each_ref().map(Option::is_some), [false, true, true, true, true]);
        let other = cms::with_active(all[0].clone(), || read_cached(&p)).unwrap();
        assert!(Arc::ptr_eq(&other, by_settings[4].as_ref().unwrap()), "the read used last");
        assert!(!Arc::ptr_eq(&other, by_settings[1].as_ref().unwrap()), "each settings has its own");

        // Live art made from a kept read tells the watch around it of the inks.
        let ((), told) = cms::with_active(all[4].clone(), || watch_inks(|| drop(p.art_read(None))));
        assert!(told.is_some_and(|inks| inks.changed(&all[0])));

        // An image the file links to can't be read any more: its read shows the preview of the image.
        let without_image = || {
            let mut blob = ImageBlob::new("image/png", vec![1]);
            blob.proxy = Some(blob.bytes.clone());
            let (mut d, art, frame) = read();
            d.images.insert("gone".into(), blob);
            (d, art, frame)
        };
        cms::with_active(all[0].clone(), || {
            let ((), inks) = watch_inks(|| drop(crate::source_icc::cmyk_source(None)));
            prime_with_inks(&p, Arc::new(b"other ink settings".to_vec()), inks, read());
        });
        cms::with_active(all[0].clone(), || prime(&p, bytes.clone(), without_image()));
        let shown = kept();
        assert_eq!(shown.each_ref().map(Option::is_some), [true, false, true, true, true]);
        let art = |i: usize| shown[i].as_ref().map(|e| Arc::as_ptr(&e.art));
        assert_eq!(art(0), Some(Arc::as_ptr(&other.art)), "the art of the most recent read with the same bytes");
        assert_eq!(art(2), by_settings[2].as_ref().map(|e| Arc::as_ptr(&e.art)), "the settings read before keep theirs");
        // The image is back, so the settings it was gone for read the file again.
        cms::with_active(all[1].clone(), || {
            let ((), inks) = watch_inks(|| drop(crate::source_icc::cmyk_source(None)));
            prime_with_inks(&p, bytes.clone(), inks, read());
        });
        assert_eq!(kept().map(|e| e.is_some()), [false, true, true, true, true]);
        // A copy of the bytes, as a caller that may not read the image has, gets none of that art.
        let copy = Arc::new(bytes.to_vec());
        prime(&p, copy.clone(), without_image());
        assert_eq!(unread_links(&read_cached_file(&p, &copy).unwrap().doc), 1);

        let p = placed("no-ink-settings");
        prime(&p, bytes.clone(), read());
        let first = read_cached(&p).unwrap();
        let same = all.each_ref().map(|cms| cms::with_active(cms.clone(), || read_cached_file(&p, &bytes).is_some_and(|e| Arc::ptr_eq(&e, &first))));
        assert_eq!(same, [true; 5], "one read without inks");
        // It stays in use when an image that it links to can't be read any more.
        prime(&p, bytes.clone(), without_image());
        assert!(Arc::ptr_eq(&read_cached_file(&p, &bytes).unwrap(), &first), "the read that shows the image");
    }

    #[test]
    fn earlier_art_used_for_a_read_with_a_missing_link_is_a_stand_in() {
        let p = placed("missing-link-stand-in");
        let bytes = Arc::new(b"missing link stand-in".to_vec());
        let ((), inks) = watch_inks(|| drop(crate::source_icc::cmyk_source(None)));
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let art = Node::group(NodeId(0), vec![]);
        let available = Document::new(40.0, 20.0);
        let mut missing = available.clone();
        let mut blob = ImageBlob::new("image/png", vec![1]);
        blob.proxy = Some(blob.bytes.clone());
        missing.images.insert("gone".into(), blob);

        let full = prime_with_inks(&p, bytes.clone(), inks, (available, art.clone(), frame));
        let stand_in = prime_with_inks(&p, bytes, None, (missing, art, frame));
        assert!(!full.is_stand_in());
        assert!(Arc::ptr_eq(&stand_in.art, &full.art));
        assert!(stand_in.is_stand_in());
    }

    #[test]
    fn a_full_read_invalidates_a_stand_in_after_eviction() {
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        let p = placed("evicted-ink-stand-in");
        let bytes = Arc::new(b"evicted ink stand-in".to_vec());
        let ((), inks) = watch_inks(|| drop(crate::source_icc::cmyk_source(None)));
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let art = Node::group(NodeId(0), vec![]);
        let mut available = Document::new(40.0, 20.0);
        let mut blob = ImageBlob::new("image/png", vec![1]);
        available.images.insert("missing".into(), blob.clone());
        let mut missing = available.clone();
        blob.proxy = Some(blob.bytes.clone());
        missing.images.insert("missing".into(), blob);

        let full = prime_with_inks(&p, bytes.clone(), inks, (available, art.clone(), frame));
        let stand_in = prime_with_inks(&p, bytes, None, (missing, art, frame));
        assert!(stand_in.inks.stand_in);
        let size = art_bytes(&full);
        let mut cache = cache();
        CALLER.set(1);
        let revision = stand_ins_revision();
        cache.insert(Some(&p), full.clone(), size);
        CALLER.set(0);
        assert_eq!(stand_ins_revision(), revision);
        cache.remove(&p.key, false);
        let revision = stand_ins_revision();
        cache.insert(Some(&p), full.clone(), size);
        assert_eq!(stand_ins_revision(), revision.wrapping_add(1));
        cache.remove(&p.key, false);
        cache.insert(Some(&p), full, size);
        assert_eq!(stand_ins_revision(), revision.wrapping_add(1));
    }

    /// A read that finds a linked file replaces the reads that this caller made while it was gone in
    /// other color settings, whose bitmaps are drawn again. Complete reads and those of another
    /// caller stay.
    #[test]
    fn a_read_that_finds_a_linked_file_replaces_those_without_it_in_other_colors() {
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        let settings = |cmyk: &str| Arc::new(Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
        let [a, b, c] = [cms::GENERIC_CMYK, cms::FOGRA51_CMYK, cms::FOGRA52_CMYK].map(settings);
        let p = placed("found-in-other-colors");
        let bytes = Arc::new(b"found in other colors".to_vec());
        let read = |cms: &Arc<Cms>, found: bool| {
            let mut blob = ImageBlob::new("image/png", vec![1]);
            blob.proxy = (!found).then(|| blob.bytes.clone());
            let mut d = Document::new(40.0, 20.0);
            d.images.insert("linked".into(), blob);
            cms::with_active(cms.clone(), || {
                let ((), inks) = watch_inks(|| drop(crate::source_icc::cmyk_source(None)));
                prime_with_inks(&p, bytes.clone(), inks, (d, Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)))
            });
        };
        let kept = |cms: &Arc<Cms>| cms::with_active(cms.clone(), || read_cached_file(&p, &bytes)).map(|e| unread_links(&e.doc));
        CALLER.set(1);
        read(&a, false);
        CALLER.set(0);
        read(&a, false);
        read(&b, false);
        assert_eq!([&a, &b, &c].map(kept), [Some(1), Some(1), None], "the linked file is gone");

        let revision = stand_ins_revision();
        read(&b, true);
        assert_eq!([&a, &b, &c].map(kept), [None, Some(0), None], "read again in the other colors");
        assert_ne!(stand_ins_revision(), revision, "bitmaps of the art without the file are drawn again");
        read(&c, true);
        assert_eq!([&a, &b, &c].map(kept), [None, Some(0), Some(0)], "a complete read stays");
        CALLER.set(1);
        assert_eq!(kept(&a), Some(1), "another caller's read stays");
        CALLER.set(0);
    }

    /// Art read while a linked file was missing is drawn again once the file is found, also when its
    /// read is no longer kept or came from another copy of the bytes, and when another file is still
    /// missing. A read that misses no fewer files leaves it, and so does one of an equal file in
    /// another folder.
    #[test]
    fn a_read_that_finds_a_linked_file_outdates_those_without_it_after_eviction() {
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        let p = placed("found-after-eviction");
        let elsewhere = PlacedDocument { link: LinkInfo::new("/other/logo.vectorcraft"), ..p.clone() };
        let read = |missing: &[&str]| {
            let mut d = Document::new(40.0, 20.0);
            for name in ["a", "b"] {
                let mut blob = ImageBlob::new("image/png", vec![1]);
                blob.proxy = missing.contains(&name).then(|| blob.bytes.clone());
                d.images.insert(name.into(), blob);
            }
            let read = (d, Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
            prime_with_inks(&p, Arc::new(b"found after eviction".to_vec()), None, read)
        };
        let [both, a, b, none] = [&["a", "b"][..], &["a"], &["b"], &[]].map(read);
        assert_eq!([&both, &a, &b, &none].map(|e| unread_links(&e.doc)), [2, 1, 1, 0]);

        let [both_size, a_size, b_size, none_size] = [&both, &a, &b, &none].map(|e| art_bytes(e));
        let mut cache = cache();
        for evicted in [true, false] {
            cache.remove(&p.key, false);
            cache.insert(Some(&p), both.clone(), both_size);
            // Each read, where the file is, and whether art drawn before it is drawn again.
            let reads = [
                (&none, none_size, &elsewhere, false),
                (&both, both_size, &p, false),
                (&b, b_size, &p, true),
                (&b, b_size, &p, false),
                (&a, a_size, &p, true),
                (&none, none_size, &p, true),
            ];
            for (i, (read, size, at, again)) in reads.into_iter().enumerate() {
                if evicted {
                    cache.remove(&p.key, false);
                }
                let revision = stand_ins_revision();
                cache.insert(Some(at), read.clone(), size);
                assert_eq!(stand_ins_revision() != revision, again, "read {i}, evicted {evicted}");
            }
        }
    }

    thread_local! {
        /// The caller this thread stands for ([`Caller`]).
        static CALLER: Cell<u8> = const { Cell::new(0) };
    }

    /// Makes this thread stand for `caller`, which may read files of its own.
    pub(crate) fn stand_for(caller: u8) {
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        CALLER.set(caller);
    }

    /// A caller that may read files of its own.
    struct Caller(u8);

    /// The [`Caller`] whose access is off.
    const ACCESS_OFF: u8 = u8::MAX;

    impl ReadScope for Caller {
        fn same_here(&self) -> bool {
            self.0 == CALLER.get()
        }

        fn could_read(&self) -> bool {
            self.0 != ACCESS_OFF
        }
    }

    /// Whether the file at a path may be read.
    type ReadPolicy = fn(&str) -> bool;

    thread_local! {
        static TEST_READ_ALLOWED: Cell<bool> = const { Cell::new(true) };
        static TEST_READ_PATHS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
        static TEST_READ_POLICY: Cell<Option<ReadPolicy>> = const { Cell::new(None) };
    }

    fn test_read_check(path: &str) -> bool {
        TEST_READ_PATHS.with_borrow_mut(|paths| {
            if let Some(paths) = paths {
                paths.push(path.to_string());
            }
        });
        if let Some(policy) = TEST_READ_POLICY.get() {
            return policy(path);
        }
        let guarded = path.starts_with("/guarded/") && !GUARDED.get();
        TEST_READ_ALLOWED.get() && !guarded && !matches!(path, "/art/read-scope-denied.vectorcraft" | "/art/resources-denied.vectorcraft")
    }

    /// A caller that may read other files gets its own read of a placed file with images. Nested
    /// files are read for that caller when requested directly or when their resources are mounted.
    /// A file without images shares its read among callers.
    #[test]
    fn a_file_and_those_placed_in_it_are_read_again_for_another_caller() {
        const DENIED_PATH: &str = "/art/read-scope-denied.vectorcraft";
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        set_read_check(test_read_check);
        let outer = placed("read-scope");
        let inner = placed("inner").within(&outer, None);
        let files = [(outer.clone(), Arc::new(b"nest".to_vec())), (inner, Arc::new(b"leaf".to_vec()))];
        let kept = || files.each_ref().map(|(p, bytes)| read_cached_file(p, bytes));
        let first = files.each_ref().map(|(p, bytes)| read(p, bytes).unwrap());
        let plain = (placed("read-scope-plain"), Arc::new(b"plain".to_vec()));
        prime(&plain.0, plain.1.clone(), (Document::new(40.0, 20.0), Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)));
        let shared = read_cached_file(&plain.0, &plain.1).unwrap();

        CALLER.set(1);
        assert_eq!(kept().map(|e| e.is_some()), [false; 2], "the reads of the first caller");
        let denied = PlacedDocument { link: LinkInfo::new(DENIED_PATH), ..outer.clone() };
        assert!(read_cached(&denied).is_none());
        read_in_active_colors(&outer, None);
        let [Some(second), None] = kept() else { panic!("only the outer file is read again") };
        assert!(!Arc::ptr_eq(&second, &first[0]));
        let inner = &files[1].0;
        let inner_read = read_cached(inner).unwrap();
        assert!(!Arc::ptr_eq(&inner_read, &first[1]));
        assert!(Arc::ptr_eq(&inner_read, &read_cached_file(inner, &files[1].1).unwrap()));
        assert!(Arc::ptr_eq(&read_cached_file(&plain.0, &plain.1).unwrap(), &shared), "no images, one read");
        assert!(Arc::ptr_eq(&read_cached(&plain.0).unwrap(), &shared), "a file this caller may read");
        let denied = PlacedDocument { link: LinkInfo::new(DENIED_PATH), ..plain.0.clone() };
        assert!(read_cached(&denied).is_none(), "one it may not read, without images either");
        let bytes = &files[0].1;

        CALLER.set(2);
        assert!(!check_kept(&outer, |_, _| true), "the reads of the other callers");
        let third = read_cached(&outer).unwrap();
        assert!(check_kept(&outer, |_, _| true), "its own read");
        assert!(!Arc::ptr_eq(&third, &first[0]));
        assert!(!Arc::ptr_eq(&third, &second));
        assert!(Arc::ptr_eq(&third, &read_cached_file(&outer, bytes).unwrap()));
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(outer.key.clone(), ImageBlob::new("application/json", bytes.as_ref().clone()));
        let copy = host.with_read_resources().unwrap();
        let embedded = &copy.images[&inner.key].bytes;
        assert!(!Arc::ptr_eq(embedded, &files[1].1));
        assert!(Arc::ptr_eq(&copy.placed_reads.named[&inner.key].bytes, embedded));

        CALLER.set(3);
        let own = outer.art_read(Some(&host)).0.unwrap();
        assert!(Arc::ptr_eq(&own.bytes, &host.images[&outer.key].bytes));

        CALLER.set(0);
        let again = kept().map(|e| e.map(|e| Arc::as_ptr(&e)));
        assert_eq!(again, first.each_ref().map(|e| Some(Arc::as_ptr(e))), "the first caller keeps its reads");
    }

    #[test]
    fn brush_owner_uses_the_documents_full_blob_for_another_caller() {
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        set_read_check(test_read_check);
        CALLER.set(0);
        let p = placed("brush-owner-full-blob");
        let first = read(&p, &Arc::new(b"leaf".to_vec())).unwrap();
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(p.key.clone(), ImageBlob::new("application/json", b"nest".to_vec()));

        CALLER.set(1);
        assert!(!kept_read(&p.key).unwrap().here);
        let owner = host.placed_brush_owner(&p.key).unwrap();
        let art = p.art_read(Some(&host)).0.unwrap();
        assert!(Arc::ptr_eq(&owner, &art.doc));
        assert!(Arc::ptr_eq(&art.bytes, &host.images[&p.key].bytes));
        assert!(!Arc::ptr_eq(&owner, &first.doc));
        assert!(owner.images.contains_key("inner"));
        CALLER.set(0);
    }

    #[test]
    fn brush_owner_reuses_placements_and_checks_current_permissions() {
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        CALLER.set(0);
        let p = PlacedDocument { link: LinkInfo::new("/art/resources.vectorcraft"), ..placed("brush-owner-index") };
        let bytes = Arc::new(b"plain".to_vec());
        prime(&p, bytes, (Document::new(40.0, 20.0), Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)));
        let mut host = Document::new(100.0, 100.0);
        host.layers.push(Arc::new(Node::new(NodeId(52), NodeKind::PlacedDocument(Box::new(p.clone())))));
        CALLER.set(1);
        set_read_check(test_read_check);
        let index = host.read_placements();
        assert!(host.placed_brush_owner(&p.key).is_some());
        assert!(!kept_read(&p.key).unwrap().here);
        assert!(Arc::ptr_eq(&index, &host.read_placements()));
        TEST_READ_ALLOWED.set(false);
        assert!(host.placed_brush_owner(&p.key).is_none());
        assert!(Arc::ptr_eq(&index, &host.read_placements()));
        TEST_READ_ALLOWED.set(true);
        assert!(host.placed_brush_owner(&p.key).is_some());
        CALLER.set(0);
    }

    #[test]
    fn read_check_uses_current_thread_permissions() {
        set_read_check(test_read_check);
        assert!(may_read("/art/resources.vectorcraft"));
        TEST_READ_ALLOWED.set(false);
        assert!(!may_read("/art/resources.vectorcraft"));
        TEST_READ_ALLOWED.set(true);
        assert!(may_read("/art/resources.vectorcraft"));
        assert!(!may_read("/art/resources-denied.vectorcraft"));
    }

    /// Only a caller that may read the path of a missing file is told that it could not be read.
    #[test]
    fn a_caller_without_access_to_a_missing_file_is_not_told_of_it() {
        set_read_check(test_read_check);
        let p = PlacedDocument { link: LinkInfo::new("/art/missing-access.vectorcraft"), ..placed("missing-access") };
        assert!(!could_not_be_read(&p), "nothing has tried it");
        note_unreadable(&p.key, &p.link.path);
        assert!(could_not_be_read(&p));
        TEST_READ_ALLOWED.set(false);
        assert!(!could_not_be_read(&p), "without access");
        TEST_READ_ALLOWED.set(true);
        assert!(could_not_be_read(&p), "with access again");
    }

    #[test]
    fn placement_index_does_not_keep_document_roots_or_mounted_reads_alive() {
        let host = Document::new(100.0, 100.0);
        let roots: Vec<_> = roots(&host).map(Arc::downgrade).collect();
        assert!(!roots.is_empty());
        let named = Arc::downgrade(&host.placed_reads.named);
        let index = host.read_placements();
        assert!(Arc::ptr_eq(&index, &host.read_placements()));
        drop(host);
        assert!(roots.iter().all(|root| root.upgrade().is_none()));
        assert!(named.upgrade().is_none());
        let next = Document::new(100.0, 100.0);
        assert!(!Arc::ptr_eq(&index, &next.read_placements()));
    }

    #[test]
    fn placement_index_prefers_the_kept_path_then_a_stable_readable_path() {
        set_read_check(test_read_check);
        let source = PlacedDocument { link: LinkInfo::new("/b/file.vectorcraft"), ..placed("placement-path") };
        let first = PlacedDocument { link: LinkInfo::new("/a/file.vectorcraft"), ..source.clone() };
        let last = PlacedDocument { link: LinkInfo::new("/c/file.vectorcraft"), ..source.clone() };
        let denied = PlacedDocument { link: LinkInfo::new("/art/resources-denied.vectorcraft"), ..source.clone() };
        for candidates in [vec![source.clone(), first.clone(), last.clone()], vec![last.clone(), first.clone(), source.clone()]] {
            let mut index = ReadPlacements {
                roots: vec![],
                named: Weak::new(),
                mounted: Weak::new(),
                placements: ReadPlacements::distinct_paths(BTreeMap::from([(source.key.clone(), candidates)])),
            };
            assert_eq!(index.get(&source.key, Some(&source)).unwrap().link.path, source.link.path);
            assert_eq!(index.get(&source.key, Some(&denied)).unwrap().link.path, first.link.path);
            index.placements.get_mut(&source.key).unwrap().insert(denied.link.path.clone(), denied.clone());
            assert_eq!(index.get(&source.key, Some(&denied)).unwrap().link.path, first.link.path);
            TEST_READ_ALLOWED.set(false);
            assert_eq!(index.get(&source.key, Some(&source)).unwrap().link.path, first.link.path);
            TEST_READ_ALLOWED.set(true);
        }
    }

    #[test]
    fn proxy_resources_skip_placement_checks_when_the_source_is_denied() {
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        set_read_check(test_read_check);
        let source = placed("proxy-source-permission");
        CALLER.set(0);
        let bytes = Arc::new(b"leaf".to_vec());
        read(&source, &bytes).unwrap();
        let mut host = Document::new(100.0, 100.0);
        let mut blob = ImageBlob::new("image/png", crate::links::missing_placeholder().unwrap());
        blob.proxy = Some(blob.bytes.clone());
        host.images.insert(source.key.clone(), blob);
        for (i, path) in ["/a/file.vectorcraft", "/b/file.vectorcraft", "/c/file.vectorcraft"].into_iter().enumerate() {
            let p = PlacedDocument { link: LinkInfo::new(path), ..source.clone() };
            host.layers.push(Arc::new(Node::new(NodeId(100 + i as u64), NodeKind::PlacedDocument(Box::new(p)))));
        }
        let mut caller = 0;
        for allowed in [false, true, false] {
            TEST_READ_ALLOWED.set(allowed);
            for resources in [false, true] {
                CALLER.set(0);
                read(&source, &bytes).unwrap();
                caller += 1;
                CALLER.set(caller);
                assert!(!kept_read(&source.key).unwrap().here);
                TEST_READ_PATHS.with_borrow_mut(|paths| *paths = Some(Vec::new()));
                let doc = if resources {
                    host.with_read_resources().unwrap().placed_reads.named[&source.key].doc.clone()
                } else {
                    host.placed_brush_owner(&source.key).unwrap()
                };
                assert_eq!(doc.symbols.iter().any(|s| s.name == "Star"), allowed);
                TEST_READ_PATHS.with_borrow(|paths| {
                    let paths = paths.as_ref().unwrap();
                    assert!(paths.iter().any(|path| path == &source.link.path));
                    assert_eq!(paths.iter().any(|path| path == "/a/file.vectorcraft"), allowed);
                    assert!(!paths.iter().any(|path| path == "/b/file.vectorcraft" || path == "/c/file.vectorcraft"));
                });
            }
        }
        TEST_READ_ALLOWED.set(true);
        TEST_READ_PATHS.with_borrow_mut(|paths| *paths = None);
        CALLER.set(0);
    }

    #[test]
    fn placement_index_keeps_only_distinct_paths_in_order() {
        let source = placed("placement-distinct-paths");
        let copies = ["/c/file.vectorcraft", "/a/file.vectorcraft", "/c/file.vectorcraft", "/b/file.vectorcraft"]
            .into_iter()
            .map(|path| PlacedDocument { link: LinkInfo::new(path), ..source.clone() })
            .collect();
        let index = ReadPlacements {
            roots: vec![],
            named: Weak::new(),
            mounted: Weak::new(),
            placements: ReadPlacements::distinct_paths(BTreeMap::from([(source.key.clone(), copies)])),
        };
        let paths: Vec<_> = index.placements[&source.key].values().map(|p| p.link.path.as_str()).collect();
        assert_eq!(paths, ["/a/file.vectorcraft", "/b/file.vectorcraft", "/c/file.vectorcraft"]);
    }

    #[test]
    fn placement_index_checks_each_path_once_and_stops_at_a_readable_path() {
        fn check(path: &str) -> bool {
            path == "/c/file.vectorcraft" || (path == "/b/file.vectorcraft" && TEST_READ_ALLOWED.get())
        }
        set_read_check(test_read_check);
        TEST_READ_POLICY.set(Some(check));
        TEST_READ_PATHS.with_borrow_mut(|paths| *paths = Some(Vec::new()));
        let source = PlacedDocument { link: LinkInfo::new("/b/file.vectorcraft"), ..placed("placement-check-count") };
        let candidates = ["/d/file.vectorcraft", "/c/file.vectorcraft", "/b/file.vectorcraft", "/a/file.vectorcraft"]
            .into_iter()
            .flat_map(|path| std::iter::repeat_n(PlacedDocument { link: LinkInfo::new(path), ..source.clone() }, 128))
            .collect();
        let index = ReadPlacements {
            roots: vec![],
            named: Weak::new(),
            mounted: Weak::new(),
            placements: ReadPlacements::distinct_paths(BTreeMap::from([(source.key.clone(), candidates)])),
        };
        for allowed in [true, false, true] {
            TEST_READ_ALLOWED.set(allowed);
            for _ in 0..128 {
                TEST_READ_PATHS.with_borrow_mut(|paths| paths.as_mut().unwrap().clear());
                let found = index.get(&source.key, Some(&source)).unwrap();
                assert_eq!(found.link.path, if allowed { "/b/file.vectorcraft" } else { "/c/file.vectorcraft" });
                TEST_READ_PATHS.with_borrow(|paths| {
                    let expected =
                        if allowed { vec!["/b/file.vectorcraft"] } else { vec!["/b/file.vectorcraft", "/a/file.vectorcraft", "/c/file.vectorcraft"] };
                    assert_eq!(paths.as_ref().unwrap(), &expected);
                });
            }
        }
        TEST_READ_POLICY.set(None);
        TEST_READ_PATHS.with_borrow_mut(|paths| *paths = None);
    }

    #[test]
    fn resources_without_a_placement_do_not_reuse_another_callers_bytes() {
        const DENIED_PATH: &str = "/art/resources-denied.vectorcraft";
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        set_read_check(test_read_check);
        for allowed in [false, true] {
            CALLER.set(0);
            let source = placed(if allowed { "resources-allowed" } else { "resources-denied" });
            let bytes = Arc::new(b"leaf".to_vec());
            let first = read(&source, &bytes).unwrap();
            let p = PlacedDocument { link: LinkInfo::new(if allowed { "/art/resources.vectorcraft" } else { DENIED_PATH }), ..source };
            let mut blob = ImageBlob::new("image/png", crate::links::missing_placeholder().unwrap());
            blob.proxy = Some(blob.bytes.clone());
            let preview_bytes = blob.bytes.clone();
            let mut host = Document::new(100.0, 100.0);
            host.images.insert(p.key.clone(), blob);

            CALLER.set(1);
            let owner = host.placed_brush_owner(&p.key).unwrap();
            let preview = read_preview(&p.key, p.natural(), &preview_bytes).unwrap();
            assert!(Arc::ptr_eq(&owner, &preview.doc));
            assert!(Arc::ptr_eq(&owner.images["preview"].bytes, &preview_bytes));
            assert!(owner.symbols.is_empty());
            assert!(first.doc.images.keys().all(|key| !owner.images.contains_key(key)));
            if allowed {
                read_in_active_colors(&p, host.images.get(&p.key));
            }
            let resources = host.with_read_resources().unwrap();
            let mounted = &resources.placed_reads.named[&p.key];
            let art = p.art_read(Some(&resources)).0.unwrap();
            let cached = read_cached(&p);
            assert!(Arc::ptr_eq(mounted, &art));
            assert!(Arc::ptr_eq(&resources.placed_brush_owner(&p.key).unwrap(), &mounted.doc));
            assert!(host.placed_brush_owner(&p.key).is_none_or(|owner| Arc::ptr_eq(&owner, &mounted.doc)));
            assert_eq!(mounted.preview, !allowed);
            if allowed {
                assert!(Arc::ptr_eq(mounted, &cached.unwrap()));
                assert!(Arc::ptr_eq(&mounted.bytes, &bytes));
                assert!(!Arc::ptr_eq(mounted, &first), "the caller reads the placement for itself");
                assert!(mounted.doc.symbols.iter().any(|s| s.name == "Star"));
            } else {
                assert!(cached.is_none_or(|read| read.preview && Arc::ptr_eq(&read.bytes, &preview_bytes)));
                assert!(Arc::ptr_eq(&mounted.bytes, &preview_bytes));
                assert!(read_cached_file(&p, &bytes).is_none(), "the denied placement has no full read for this caller");
                assert!(mounted.doc.symbols.is_empty());
            }
        }
        CALLER.set(0);
    }

    #[test]
    fn resources_find_a_nested_placement_in_read_art_for_another_caller() {
        check_nested_read_placements(false, false);
    }

    #[test]
    fn resources_find_a_nested_placement_in_stored_brush_art_for_another_caller() {
        check_nested_read_placements(true, false);
    }

    #[test]
    fn resources_find_nested_placements_in_already_mounted_parents() {
        check_nested_read_placements(false, true);
        check_nested_read_placements(true, true);
    }

    fn check_nested_read_placements(brush_art: bool, mounted_parent: bool) {
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        set_read_check(test_read_check);
        for (source_allowed, placement_allowed) in [(true, true), (false, true), (true, false)] {
            CALLER.set(0);
            let outer = placed(&format!("resources-nested-{brush_art}-{mounted_parent}-{source_allowed}-{placement_allowed}"));
            let inner = placed("inner");
            let source = PlacedDocument {
                link: LinkInfo::new(if source_allowed { "/art/inner.vectorcraft" } else { "/art/resources-denied.vectorcraft" }),
                ..inner.within(&outer, None)
            };
            let bytes = Arc::new(b"leaf".to_vec());
            let first = read(&source, &bytes).unwrap();
            let placement = PlacedDocument {
                link: LinkInfo::new(if placement_allowed { "/art/inner.vectorcraft" } else { "/art/resources-denied.vectorcraft" }),
                ..inner
            };
            let mut blob = ImageBlob::new("image/png", crate::links::missing_placeholder().unwrap());
            blob.proxy = Some(blob.bytes.clone());
            let preview_bytes = blob.bytes.clone();
            let mut file = Document::new(40.0, 20.0);
            file.layers.clear();
            file.images.insert(placement.key.clone(), blob);
            let art = Node::new(NodeId(52), NodeKind::PlacedDocument(Box::new(placement)));
            let art = if brush_art {
                file.mounted_art.push((Arc::new(art), serde_json::Value::Null));
                Node::group(NodeId(0), vec![])
            } else {
                art
            };
            let frame = file.artboards[0].rect;

            CALLER.set(1);
            let parent_bytes = Arc::new(b"parent".to_vec());
            prime_with_inks(&outer, parent_bytes.clone(), None, (file, art, frame));
            let mut host = Document::new(100.0, 100.0);
            host.images.insert(outer.key.clone(), ImageBlob { bytes: parent_bytes, ..ImageBlob::new("application/json", vec![]) });
            assert!(host.read_placements().placements.is_empty(), "the nested placement exists only in the parent's stored art");
            assert!(!kept_read(&source.key).unwrap().here);

            if mounted_parent {
                let parent = kept_read(&outer.key).unwrap().read;
                add_resources(&mut host, &parent.named_resources(&outer.key), &outer.key, "");
                Arc::make_mut(&mut host.placed_reads.named).insert(outer.key.clone(), parent);
            }
            let resources = host.with_read_resources().unwrap();
            let mounted = &resources.placed_reads.named[&source.key];
            let allowed = source_allowed && placement_allowed;
            assert_eq!(mounted.preview, !allowed);
            if allowed {
                assert!(Arc::ptr_eq(&mounted.bytes, &bytes));
                assert!(!Arc::ptr_eq(mounted, &first));
                assert!(mounted.doc.symbols.iter().any(|s| s.name == "Star"));
            } else {
                assert!(Arc::ptr_eq(&mounted.bytes, &preview_bytes));
                assert!(mounted.doc.symbols.is_empty());
                assert!(read_cached_file(&source, &bytes).is_none());
            }
        }
        CALLER.set(0);
    }

    #[test]
    fn resources_find_a_readable_placement_for_another_caller() {
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        set_read_check(test_read_check);
        for images in [false, true] {
            for allowed in [false, true] {
                CALLER.set(0);
                let source = placed(&format!("resources-placement-{images}-{allowed}"));
                let bytes = Arc::new(b"leaf".to_vec());
                let mut file = stub_loader(&source, &bytes).unwrap();
                if !images {
                    file.0.images.clear();
                }
                let first = prime_with_inks(&source, bytes.clone(), None, file);
                let denied = PlacedDocument { link: LinkInfo::new("/art/resources-denied.vectorcraft"), ..source.clone() };
                let p = if allowed { source } else { denied.clone() };
                let mut blob = ImageBlob::new("image/png", crate::links::missing_placeholder().unwrap());
                blob.proxy = Some(blob.bytes.clone());
                let preview_bytes = blob.bytes.clone();
                let mut host = Document::new(100.0, 100.0);
                host.images.insert(p.key.clone(), blob);
                let layer = host.layers[0].id;
                for (i, placement) in [denied, p.clone()].into_iter().enumerate() {
                    let node = Node::new(NodeId(100 + i as u64), NodeKind::PlacedDocument(Box::new(placement)));
                    host.insert(Some(layer), i, node).unwrap();
                }

                CALLER.set(1);
                assert!(!kept_read(&p.key).unwrap().here);
                let resources = host.with_read_resources().unwrap();
                let mounted = &resources.placed_reads.named[&p.key];
                assert_eq!(mounted.preview, !allowed);
                if allowed {
                    assert!(Arc::ptr_eq(&mounted.bytes, &bytes));
                    assert!(mounted.doc.symbols.iter().any(|s| s.name == "Star"));
                    assert_eq!(Arc::ptr_eq(mounted, &first), !images);
                } else {
                    assert!(Arc::ptr_eq(&mounted.bytes, &preview_bytes));
                    assert!(mounted.doc.symbols.is_empty());
                }

                CALLER.set(2);
                assert!(!kept_read(&p.key).unwrap().here);
                let owner = host.placed_brush_owner(&p.key);
                if allowed {
                    assert!(owner.unwrap().symbols.iter().any(|s| s.name == "Star"));
                } else {
                    let owner = owner.unwrap();
                    let preview = read_preview(&p.key, p.natural(), &preview_bytes).unwrap();
                    assert!(Arc::ptr_eq(&owner, &preview.doc));
                    assert!(Arc::ptr_eq(&owner.images["preview"].bytes, &preview_bytes));
                    assert!(owner.symbols.is_empty());
                    assert!(first.doc.images.keys().all(|key| !owner.images.contains_key(key)));
                }
            }
        }
        CALLER.set(0);
    }

    /// A caller that can't read the file again is given the preview that its own document holds, and
    /// not the one kept from another caller's document.
    #[test]
    fn a_proxy_supplies_its_saved_preview_when_another_caller_cannot_read_the_file() {
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        let p = placed("read-scope-proxy");
        let bytes = Arc::new(b"leaf".to_vec());
        assert!(read(&p, &bytes).is_some());
        let saved = || {
            let mut blob = ImageBlob::new("image/png", crate::links::missing_placeholder().unwrap());
            blob.proxy = Some(blob.bytes.clone());
            blob
        };
        read_saved_preview(&p, &saved()).unwrap();
        let mut d = Document::new(100.0, 100.0);
        d.images.insert(p.key.clone(), saved());

        CALLER.set(1);
        with_previews(|| {
            assert!(read_cached(&p).is_none(), "the preview is another caller's");
            read_in_active_colors(&p, d.images.get(&p.key));
            let preview = p.art_read(Some(&d)).0.unwrap();
            assert!(preview.preview && Arc::ptr_eq(&preview.bytes, &d.images[&p.key].bytes));
        });
        CALLER.set(0);
    }

    #[test]
    fn live_art_and_resources_use_the_documents_saved_preview() {
        let p = placed("live-preview-ownership");
        let other = PlacedDocument { width: p.width * 2.0, ..p.clone() };
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut other_blob = ImageBlob::new("image/png", png.into_inner());
        other_blob.proxy = Some(other_blob.bytes.clone());
        let mut blob = ImageBlob::new("image/png", crate::links::missing_placeholder().unwrap());
        blob.proxy = Some(blob.bytes.clone());
        let bytes = blob.bytes.clone();
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(p.key.clone(), blob);

        let other_read = read_saved_preview(&other, &other_blob).unwrap();
        let live = p.art_read(Some(&host)).0.unwrap();
        assert!(Arc::ptr_eq(&live.bytes, &bytes));
        assert_eq!(live.frame, p.natural());
        assert!(Arc::ptr_eq(&p.art_read(Some(&host)).0.unwrap(), &live));

        assert!(Arc::ptr_eq(&read_saved_preview(&other, &other_blob).unwrap(), &other_read));
        let resources = host.with_read_resources().unwrap();
        let mounted = &resources.placed_reads.named[&p.key];
        assert!(Arc::ptr_eq(mounted, &live));
        assert!(Arc::ptr_eq(&p.art_read(Some(&host)).0.unwrap(), &live));

        let _scope = host.use_prepared_placed_reads();
        PREPARED.with_borrow_mut(|scope| {
            let scope = scope.as_mut().unwrap();
            Arc::make_mut(&mut scope.verified).insert(p.key.clone(), other_read.clone());
        });
        assert!(Arc::ptr_eq(&p.art_read(Some(&host)).0.unwrap(), &other_read));

        PREPARED.with_borrow_mut(|scope| {
            let scope = scope.as_mut().unwrap();
            scope.collected = Some(Arc::new(BTreeMap::from([(p.key.clone(), Some(live.clone()))])));
        });
        assert!(Arc::ptr_eq(&p.art_read(Some(&host)).0.unwrap(), &live));
        let resources = host.with_read_resources().unwrap();
        assert!(Arc::ptr_eq(&resources.placed_reads.named[&p.key], &live));
    }

    #[test]
    fn read_resources_past_the_depth_limit_do_not_read_again_for_another_caller() {
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        let p = placed(&format!("{}read-scope-depth", RESOURCE_PREFIX.repeat(MAX_DEPTH)));
        let mut d = Document::new(100.0, 100.0);
        let mut blob = ImageBlob::new("application/json", b"leaf".to_vec());
        blob.proxy = Some(Arc::new(crate::links::missing_placeholder().unwrap()));
        let bytes = blob.bytes.clone();
        d.images.insert(p.key.clone(), blob);
        let first = read(&p, &bytes).unwrap();

        CALLER.set(1);
        let copy = d.with_read_resources().unwrap();
        let preview = copy.mounted_placement(&p).unwrap();
        assert!(preview.preview);
        assert_eq!(preview.frame, first.frame);
        assert!(read_cached_file(&p, &bytes).is_none(), "the second caller has no full read");
        CALLER.set(0);
    }

    /// Equal files in two folders are each read for their own folder, where their relative links start.
    /// Files in one folder share a read, and so do files without images.
    #[test]
    fn equal_files_in_two_folders_have_reads_of_their_own() {
        set_loader(stub_loader);
        let here = placed("equal-files");
        let at = |path: &str| PlacedDocument { link: LinkInfo::new(path), ..here.clone() };
        let (beside, there) = (at("/art/copy.vectorcraft"), at("/other/logo.vectorcraft"));
        let bytes = Arc::new(b"leaf: equal files".to_vec());
        let first = read(&here, &bytes).unwrap();
        assert!(Arc::ptr_eq(&read(&beside, &bytes).unwrap(), &first), "one folder");
        let second = read(&there, &bytes).unwrap();
        assert!(!Arc::ptr_eq(&second, &first), "another folder");
        for (p, own) in [(&here, &first), (&there, &second), (&beside, &first)] {
            assert!(Arc::ptr_eq(&read(p, &bytes).unwrap(), own), "{}: kept", p.link.path);
            assert!(Arc::ptr_eq(&read_cached(p).unwrap(), own), "{}: found", p.link.path);
        }
        // For the canvas, also from another buffer with the same bytes.
        let copy = Arc::new(bytes.to_vec());
        assert!(read_cached_file(&here, &copy).is_none(), "another buffer");
        for (p, own) in [(&here, &first), (&there, &second), (&beside, &first)] {
            assert!(Arc::ptr_eq(&read_cached_same_file(p, &copy).unwrap(), own), "{}: the same bytes", p.link.path);
        }
        assert!(read_cached_same_file(&here, &Arc::new(b"leaf: other files".to_vec())).is_none(), "other bytes");

        // The resources mounted in a document are those of the file it places, not those read last.
        for (p, own) in [(&there, &second), (&here, &first)] {
            let mut host = Document::new(100.0, 100.0);
            host.images.insert(
                p.key.clone(),
                ImageBlob { mime: "application/json".into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() },
            );
            let layer = host.layers[0].id;
            host.insert(Some(layer), 0, Node::new(NodeId(100), NodeKind::PlacedDocument(Box::new(p.clone())))).unwrap();
            assert!(Arc::ptr_eq(&host.placed_brush_owner(&p.key).unwrap(), &own.doc), "{}: the brushes", p.link.path);
            let copy = host.with_read_resources().unwrap();
            assert!(Arc::ptr_eq(&copy.placed_reads.named[&p.key].doc, &own.doc), "{}: the resources", p.link.path);
        }

        let plain = |path: &str| PlacedDocument { link: LinkInfo::new(path), ..placed("equal-files-plain") };
        let bytes = Arc::new(b"plain".to_vec());
        let made = (Document::new(40.0, 20.0), Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
        let only = prime_with_inks(&plain("/art/plain.vectorcraft"), bytes.clone(), None, made);
        assert!(Arc::ptr_eq(&read(&plain("/other/plain.vectorcraft"), &bytes).unwrap(), &only), "no images");
    }

    /// What live art shows of a kept file is read again when the color settings give its inks other
    /// colors, also where nothing drew the file in them.
    #[test]
    fn live_art_shows_a_kept_file_in_the_active_color_settings() {
        set_loader(stub_loader);
        let [before, now] = [cms::GENERIC_CMYK, cms::DEVICE_CMYK]
            .map(|cmyk| Arc::new(Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap()));
        let p = placed("live-art-colors");
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(p.key.clone(), ImageBlob::new("application/json", b"leaf: live colors".to_vec()));
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::new(NodeId(100), NodeKind::PlacedDocument(Box::new(p.clone())))).unwrap();
        let bytes = host.images[&p.key].bytes.clone();
        let kept = cms::with_active(before.clone(), || {
            let ((), inks) = watch_inks(|| drop(crate::source_icc::cmyk_source(None)));
            prime_with_inks(&p, bytes, inks, (Document::new(40.0, 20.0), Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)))
        });
        let shown = |cms: &Arc<Cms>| cms::with_active(cms.clone(), || p.art_read(Some(&host)).0.unwrap());
        assert!(Arc::ptr_eq(&shown(&before), &kept), "the settings it was read in");
        let again = shown(&now);
        assert!(!Arc::ptr_eq(&again, &kept), "read again in the others");
        assert!(again.doc.symbols.iter().any(|s| s.name == "Star"), "from its bytes");
        assert!(Arc::ptr_eq(&shown(&now), &again), "once");
    }

    /// A file placed in a file mounted for output is found where that file places it, so a caller with
    /// no read of its own reads it from there.
    #[test]
    fn a_file_in_a_mounted_file_is_read_for_another_caller() {
        set_loader(stub_loader);
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        set_read_check(test_read_check);
        CALLER.set(0);
        let outer = placed("mounted-for-caller");
        let mounted = read(&outer, &Arc::new(b"nest: mounted".to_vec())).unwrap();
        let inner = placed(&format!("{}inner", prefix(&outer.key)));
        let first = read(&inner, &Arc::new(b"leaf: mounted".to_vec())).unwrap();
        let mut host = Document::new(100.0, 100.0);
        CALLER.set(1);
        assert!(host.placed_brush_owner(&inner.key).is_none(), "the document places no such file");
        Arc::make_mut(&mut host.placed_reads.files).insert(outer.key.clone(), Some(mounted));
        let own = host.placed_brush_owner(&inner.key).unwrap();
        assert!(!Arc::ptr_eq(&own, &first.doc), "a read of its own");
        assert!(own.symbols.iter().any(|s| s.name == "Star"));
        CALLER.set(0);
    }

    /// Callers that may read the same files have one number, and the others numbers of their own.
    #[test]
    fn callers_are_told_apart_by_what_they_may_read() {
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        let number = |caller: u8| {
            CALLER.set(caller);
            caller_number()
        };
        let [first, second, again] = [200, 201, 200].map(number);
        assert_ne!(first, second);
        assert_eq!(first, again);
        CALLER.set(0);
    }

    /// Two callers each keep the reads of a file for the color settings they show it in, up to the
    /// limits for one caller and for the file.
    #[test]
    fn callers_do_not_let_go_of_each_others_reads() {
        set_read_scope(|| Arc::new(Caller(CALLER.get())));
        let p = placed("read-scope-colors");
        let bytes = Arc::new(b"read scope colors".to_vec());
        let all = [cms::DEVICE_CMYK, cms::GENERIC_CMYK, cms::FOGRA51_CMYK]
            .map(|cmyk| Arc::new(Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap()));
        let read_all = |caller: u8| {
            CALLER.set(caller);
            for cms in &all {
                cms::with_active(cms.clone(), || {
                    let ((), inks) = watch_inks(|| drop(crate::source_icc::cmyk_source(None)));
                    let mut file = Document::new(40.0, 20.0);
                    file.images.insert("pic".into(), ImageBlob::new("image/png", vec![1]));
                    prime_with_inks(&p, bytes.clone(), inks, (file, Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)));
                });
            }
        };
        let kept = |caller: u8| {
            CALLER.set(caller);
            all.each_ref().map(|cms| cms::with_active(cms.clone(), || read_cached_file(&p, &bytes).is_some()))
        };
        read_all(0);
        read_all(1);
        assert_eq!([kept(0), kept(1)], [[true; 3]; 2]);
        // One more than is kept of the file: the read used least recently goes.
        read_all(2);
        assert_eq!([kept(2), kept(1), kept(0)], [[true; 3], [true; 3], [false, true, true]]);
        CALLER.set(0);
    }

    #[test]
    fn more_files_than_the_cache_holds_all_draw() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        let n = CACHE_SIZE + 10;
        for i in 0..n {
            let key = format!("many{i}-1");
            d.images.insert(key.clone(), ImageBlob::new("application/json", format!("doc {i}").into_bytes()));
            d.insert(Some(layer), i, Node::new(NodeId(100 + i as u64), NodeKind::PlacedDocument(Box::new(placed(&key))))).unwrap();
        }
        let _prepared = d.with_placed_art();
        let mut empty = 0;
        d.visit_placed(|n, p| empty += usize::from(p.art(n).is_empty()));
        assert_eq!(empty, 0, "every file of the document is kept read");
    }

    /// Files read while [`KeptReads`] is alive stay read past the limits of the cache, and those past the
    /// limits are let go after it.
    #[test]
    fn files_read_for_a_measurement_stay_read_until_it_ends() {
        let files: Vec<(PlacedDocument, Arc<Vec<u8>>)> =
            (0..CACHE_SIZE + 8).map(|i| (placed(&format!("kept-reads-{i}")), Arc::new(vec![0; 4 << 20]))).collect();
        assert!(files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() > CACHE_BYTES);
        let kept = || files.iter().filter(|(p, bytes)| read_cached_file(p, bytes).is_some()).count();

        let measuring = KeptReads::begin();
        for (p, bytes) in &files {
            prime(p, bytes.clone(), (Document::new(40.0, 20.0), Node::group(NodeId(50), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)));
        }
        drop(KeptReads::begin());
        // Neither does the end of a measurement on another thread let them go.
        std::thread::spawn(|| drop(KeptReads::begin())).join().unwrap();
        assert_eq!(kept(), files.len(), "every file stays read");
        std::thread::spawn(|| {
            let p = placed("kept-reads-other-document");
            let bytes = Arc::new(vec![1]);
            prime(&p, bytes.clone(), (Document::new(40.0, 20.0), Node::group(NodeId(50), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0)));
            assert!(read_cached_file(&p, &bytes).is_some(), "another document stays read");
            cache().remove(&p.key, false);
        })
        .join()
        .unwrap();
        let revision = reads_revision();
        drop(measuring);
        assert!(kept() < files.len(), "the files past the limits are let go");
        assert_ne!(reads_revision(), revision);
        files.iter().for_each(|(p, _)| cache().remove(&p.key, false));
    }

    /// A measurement stops holding files once they take [`KEPT_BYTES`], with the spare room of their buffers.
    #[test]
    fn a_measurement_holds_at_most_so_many_bytes() {
        let buffer = Arc::new(vec![0; 2]);
        let other = Arc::new(Vec::with_capacity(2));
        for [first, second] in [[0, 1], [1, 0]] {
            let mut keeping = Keeping { bytes: KEPT_BYTES - 4, ..Keeping::default() };
            assert!(keeping.take(&buffer, first));
            assert!(keeping.take(&buffer, second));
            assert!(!keeping.take(&other, 0));
            assert!(keeping.take(&buffer, 1));
            assert!(!keeping.take(&buffer, 1));
        }
    }

    /// Reads of one file placed in many folders stay past [`FILE_READS`] until the measurement ends.
    #[test]
    fn a_measurement_keeps_reads_of_one_file_past_the_file_limit() {
        let key = "kept-reads-one-file";
        let bytes = Arc::new(vec![1]);
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let mut doc = Document::new(40.0, 20.0);
        doc.images.insert("picture".into(), ImageBlob::new("image/png", vec![1]));
        let kept = || cache().entries.get(&(key.to_owned(), false)).map_or(0, Vec::len);

        let measuring = KeptReads::begin();
        for i in 0..=FILE_READS {
            let mut p = placed(key);
            p.link = LinkInfo::new(format!("/art/{i}/{key}.vectorcraft"));
            prime(&p, bytes.clone(), (doc.clone(), Node::group(NodeId(0), vec![]), frame));
        }
        assert_eq!(kept(), FILE_READS + 1);
        let revision = reads_revision();
        drop(measuring);
        assert_eq!(kept(), FILE_READS);
        assert_ne!(reads_revision(), revision);
        cache().remove(key, false);
    }

    /// The bytes read again of a file that were used while [`KeptReads`] is alive are at hand until it ends,
    /// also once the files read again take too many bytes.
    #[test]
    fn bytes_read_again_for_a_measurement_are_at_hand_until_it_ends() {
        let key = "kept-bytes-again";
        let bytes = Arc::new(key.as_bytes().to_vec());
        let forget = || full().retain(|(k, _, _)| k != key);
        full().push((key.into(), placed(key).link.path, bytes.clone()));

        let measuring = KeptReads::begin();
        assert_eq!(bytes_read_again(key), Some(bytes.clone()));
        forget();
        assert_eq!(bytes_read_again(key), Some(bytes));
        assert_eq!(bytes_read_again("kept-bytes"), None, "another file");
        let revision = reads_revision();
        drop(measuring);
        assert_eq!(bytes_read_again(key), None);
        assert_ne!(reads_revision(), revision);
    }

    /// A measurement and an output use the bytes that they were given first when the file is read once more with
    /// other contents, also when the first bytes are kept for them alone. The next output gets the newest ones.
    #[test]
    fn the_first_bytes_of_a_changed_file_are_used_to_the_end() {
        let key = "read-before-a-change";
        let path = placed(key).link.path;
        let [old, new] = ["old", "new"].map(|text| Arc::new(text.as_bytes().to_vec()));
        let read = |bytes: &Arc<Vec<u8>>| full().push((key.into(), path.clone(), bytes.clone()));
        let forget = |bytes: &Arc<Vec<u8>>| full().retain(|(_, _, b)| !Arc::ptr_eq(b, bytes));

        for measures in [true, false] {
            read(&old);
            let first = {
                let _measuring = measures.then(KeptReads::begin);
                let _output = (!measures).then(OutputReads::begin);
                let before = bytes_read_again(key);
                read(&new);
                [before, bytes_read_again(key)]
            };
            assert_eq!(first, [Some(old.clone()), Some(old.clone())], "a measurement: {measures}");
            assert_eq!(bytes_read_again(key), Some(new.clone()), "after it");
            forget(&old);
            forget(&new);
        }

        read(&old);
        let measuring = KeptReads::begin();
        let output = OutputReads::begin();
        assert_eq!(bytes_read_again(key), Some(old.clone()));
        read(&new);
        forget(&old);
        assert_eq!(bytes_read_again(key), Some(old), "the first bytes are only kept for these two");
        drop((output, measuring));
        assert_eq!(bytes_read_again(key), Some(new.clone()));
        forget(&new);
    }

    /// A scan of a file placed in another that was read from bytes held for a measurement alone, and that
    /// cannot be read at its path, is out of date once the measurement ends.
    #[test]
    fn a_scan_made_in_a_measurement_is_out_of_date_after_it_lets_go_of_a_nested_file() {
        let (outer_key, inner_key) = ("kept-scan-outer", "kept-scan-inner");
        let shown = |id: u64, key: &str| Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(placed(key)))));
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let bytes = Arc::new(inner_key.as_bytes().to_vec());
        prime(&placed(inner_key), bytes.clone(), (inks_file(vec![]), Node::group(NodeId(62), vec![]), frame));
        note_unreadable(inner_key, &placed(inner_key).link.path);
        full().push((inner_key.into(), "/art/copy.vectorcraft".into(), bytes));
        let mut file = inks_file(vec![]);
        file.images.insert(inner_key.into(), preview_only());
        let blob = ImageBlob::new("application/json", outer_key.as_bytes().to_vec());
        prime(&placed(outer_key), blob.bytes.clone(), (file, Node::group(NodeId(60), vec![shown(61, inner_key)]), frame));
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(outer_key.into(), blob);
        let layer = host.layers[0].id;
        host.insert(Some(layer), 0, Node::group(NodeId(80), vec![shown(81, outer_key)])).unwrap();

        let measuring = KeptReads::begin();
        assert!(bytes_read_again(inner_key).is_some());
        full().retain(|(key, _, _)| key != inner_key);
        let found = host.placed_swatches(PlacedFiles::Every);
        assert!(found.complete, "the measurement holds the bytes");
        drop(measuring);
        assert!(!found.sources.nested_unchanged());
        assert!(!host.placed_swatches(PlacedFiles::Held).complete, "a new scan does not find the file");
    }

    /// A read of `bytes` under `key` that shows `art`, drawn with the resources of `doc`.
    fn page_read(key: &str, bytes: &Arc<Vec<u8>>, art: Node, doc: Document) -> Arc<ReadDocument> {
        Arc::new(ReadDocument {
            key: key.into(),
            preview: false,
            bytes: bytes.clone(),
            frame: Rect::new(0.0, 0.0, 40.0, 20.0),
            art: Arc::new(art),
            doc: Arc::new(doc),
            linked: None,
            mounted_under: None,
            replaced: None,
            caches: Default::default(),
            inks: ReadInks::default(),
        })
    }

    /// Image files and proxies follow their placements, including nested reads and images kept for editing.
    #[test]
    fn images_of_reads_follow_the_files_shown() {
        let keep_read = |key: &str, doc: Document| {
            let read = page_read(key, &Arc::new(vec![1]), Node::group(NodeId(0), vec![]), doc);
            cache().insert(None, read, 0);
        };
        let keep = |key: &str, holds: &str| {
            let mut doc = Document::new(40.0, 20.0);
            let image = ImageBlob::new("image/png", key.as_bytes().to_vec());
            let file = image.bytes.clone();
            doc.images.insert(holds.into(), image);
            keep_read(key, doc);
            file
        };
        let outer = keep("reads-outer", "reads-inner");
        let mounted = keep(&format!("{RESOURCE_PREFIX}reads-outer~2/reads-other"), "picture");
        let inner = keep("reads-inner", "picture");
        let other = keep("reads-unshown", "picture");
        let literal = "reads-literal~2";
        let literal_child = keep(&format!("{RESOURCE_PREFIX}{literal}/reads-child"), "picture");
        let mut doc = Document::new(40.0, 20.0);
        let mut image = ImageBlob::new("image/png", b"literal".to_vec());
        let literal_file = image.bytes.clone();
        let proxy = Arc::new(b"proxy".to_vec());
        image.proxy = Some(proxy.clone());
        doc.images.insert("picture".into(), image);
        let mut editable = Document::new(40.0, 20.0);
        let image = ImageBlob::new("image/png", b"editable".to_vec());
        let editable_file = image.bytes.clone();
        editable.images.insert("editable-picture".into(), image);
        doc.keep_editable_read(editable, Arc::new(Node::group(NodeId(0), vec![])));
        keep_read(literal, doc);
        let holds = |files: &[Arc<Vec<u8>>], file: &Arc<Vec<u8>>| files.iter().any(|f| Arc::ptr_eq(f, file));

        let shown_files = [&outer, &mounted, &inner, &literal_file, &literal_child, &proxy, &editable_file];
        let reads = images_of_reads(&HashSet::from(["reads-outer", literal]));
        for file in shown_files {
            assert!(holds(&reads.shown, file) && !holds(&reads.unshown, file));
        }
        assert!(holds(&reads.unshown, &other) && !holds(&reads.shown, &other));
        let reads = images_of_reads(&HashSet::new());
        for file in shown_files.into_iter().chain([&other]) {
            assert!(holds(&reads.unshown, file) && !holds(&reads.shown, file));
        }
    }

    fn cached_keys(cache: &Cache) -> Vec<String> {
        cache.entries.keys().map(|(key, _)| key.clone()).collect()
    }

    /// Image keys and proxies can share one buffer.
    #[test]
    fn a_read_counts_a_shared_image_buffer_once() {
        const MB: usize = 1 << 20;
        let file = Arc::new(vec![1; MB]);
        let image = ImageBlob::new("image/png", vec![1; MB]);
        let mut doc = Document::new(40.0, 20.0);
        doc.images.insert("first".into(), ImageBlob { proxy: Some(image.bytes.clone()), ..image.clone() });
        doc.images.insert("second".into(), image);

        let read = page_read("page", &file, Node::group(NodeId(0), vec![]), doc);
        let bytes = art_bytes(&read);
        assert!(bytes >= MB, "the image allocation counts");
        assert!(bytes < 2 * MB, "the image references share one allocation");
    }

    /// Art kept for editable copies counts even when drawing leaves it out.
    #[test]
    fn a_read_counts_editable_art() {
        const MB: usize = 1 << 20;
        let file = Arc::new(vec![1; 10]);
        let mut doc = Document::new(40.0, 20.0);
        let drawing = Node::group(NodeId(0), vec![]);
        let point = craft_geom::Anchor::corner(craft_geom::Point::new(1.0, 1.0));
        let anchors = vec![point; MB / size_of::<craft_geom::Anchor>() + 1];
        let outline = Node::path(NodeId(1), PathData::single(SubPath::new(anchors, false)), Appearance::default_art());
        let editable = Node::group(NodeId(0), vec![Arc::new(outline)]);
        let drawing_only = page_read("drawing", &file, drawing.clone(), doc.clone());
        doc.keep_editable_read(doc.clone(), Arc::new(editable));
        let read = page_read("page", &file, drawing, doc);

        assert!(art_bytes(&read) >= art_bytes(&drawing_only) + MB, "the editable art holds the outline");
    }

    /// The pages of one file share its buffer, whose size counts once: they all stay while the
    /// separate buffers fit, and the size leaves the count with the last page.
    #[test]
    fn the_cache_counts_a_buffer_that_pages_share_once() {
        const MB: usize = 1 << 20;
        let mut cache = Cache::default();
        let file = Arc::new(vec![1; 10 * MB]);
        let keep = |cache: &mut Cache, key: &str, bytes: &Arc<Vec<u8>>| {
            let read = page_read(key, bytes, Node::group(NodeId(0), vec![]), Document::new(40.0, 20.0));
            let size = art_bytes(&read);
            cache.insert(None, read, size);
        };
        keep(&mut cache, "page 1", &file);
        keep(&mut cache, "page 2", &file);
        keep(&mut cache, "other", &Arc::new(vec![1; 10 * MB]));
        keep(&mut cache, "page 3", &file);
        keep(&mut cache, "page 4", &file);

        // The limits leave 1 MB for the pages' own art, which is nearly empty.
        cache.trim(1, 21 * MB);
        assert_eq!(cached_keys(&cache), ["other", "page 1", "page 2", "page 3", "page 4"], "both buffers fit");
        cache.trim(1, 19 * MB);
        assert_eq!(cached_keys(&cache), ["page 3", "page 4"], "the buffer stays without pages 1 and 2, so the other file goes too");
        keep(&mut cache, "new", &Arc::new(vec![1; 5 * MB]));
        cache.trim(0, 14 * MB);
        assert_eq!(cached_keys(&cache), ["new"], "the buffer counts until its last page goes");
        cache.trim(1, 0);
        assert_eq!(cached_keys(&cache), ["new"], "one read stays whatever its size");
    }

    /// Reads of one saved preview under several keys show the buffer they were read from as their
    /// image, which adds nothing to its size.
    #[test]
    fn the_cache_counts_a_shared_preview_once() {
        const MB: usize = 1 << 20;
        let mut cache = Cache::default();
        let preview = Arc::new(vec![1; MB]);
        let mut doc = Document::new(40.0, 20.0);
        doc.images.insert("preview".into(), ImageBlob { bytes: preview.clone(), ..ImageBlob::new("image/png", vec![]) });
        for key in ["first", "second", "third"] {
            let read = page_read(key, &preview, Node::group(NodeId(0), vec![]), doc.clone());
            let size = art_bytes(&read);
            cache.insert(None, read, size);
        }
        cache.trim(1, 2 * MB);
        assert_eq!(cached_keys(&cache), ["first", "second", "third"]);
    }

    /// Pages that share a buffer also count the images and the art that each of them holds.
    #[test]
    fn the_cache_counts_what_each_page_of_a_shared_buffer_holds() {
        const MB: usize = 1 << 20;
        let file = Arc::new(vec![1; MB]);
        let mut with_image = Document::new(40.0, 20.0);
        with_image.images.insert("scan".into(), ImageBlob::new("image/png", vec![1; MB]));
        let point = craft_geom::Anchor::corner(craft_geom::Point::new(1.0, 1.0));
        let anchors = vec![point; MB / size_of::<craft_geom::Anchor>() + 1];
        let outline = Node::path(NodeId(1), PathData::single(SubPath::new(anchors, false)), Appearance::default_art());
        for (what, art, doc) in [("image", Node::group(NodeId(0), vec![]), with_image), ("path", outline, Document::new(40.0, 20.0))] {
            let mut cache = Cache::default();
            for key in ["page 1", "page 2", "page 3", "page 4"] {
                let read = page_read(key, &file, art.clone(), doc.clone());
                let size = art_bytes(&read);
                cache.insert(None, read, size);
            }
            cache.trim(1, 4 * MB);
            assert_eq!(cached_keys(&cache).len(), 4, "{what}: a page counts no more than its file");
            cache.trim(1, 3 * MB);
            assert_eq!(cached_keys(&cache), ["page 2", "page 3", "page 4"], "{what}: the oldest page goes with what it holds");
        }
    }

    /// Placed document `id`, `right` pt to the right of [`placed`]'s box (10, 10)–(90, 50), whose
    /// file has been read: its 40×20 artboard shows only a 5 pt square, 10 pt wide as placed. The
    /// read file is cached under `key`, which each test chooses for itself.
    fn small_art(key: &str, id: u64, right: f64) -> Node {
        let mut p = placed(key);
        p.xf = Affine::translate((right, 0.0)) * p.xf;
        let square = Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 10.0, 10.0)), Appearance::default_art());
        let read = (Document::new(40.0, 20.0), Node::group(NodeId(0), vec![Arc::new(square)]), Rect::new(0.0, 0.0, 40.0, 20.0));
        prime(&p, Arc::default(), read);
        Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p)))
    }

    /// Clip group 900 of a square, clipped by `clip`.
    fn clipped_by(clip: Node) -> Node {
        let square = Node::path(NodeId(901), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default_art());
        let mut group = Node::group(NodeId(900), vec![Arc::new(clip), Arc::new(square)]);
        group.set_clips(true);
        group
    }

    /// Asserts that `got` is `want` within 1e-6.
    fn assert_near(got: Option<Rect>, want: Rect, what: &str) {
        let near = |r: Rect| [r.x0 - want.x0, r.y0 - want.y0, r.x1 - want.x1, r.y1 - want.y1].iter().all(|d| d.abs() < 1e-6);
        assert!(got.is_some_and(near), "{what}: got {got:?}, want {want:?}");
    }

    /// The box around the shapes `n` clips to.
    fn region_box(n: &Node) -> Option<Rect> {
        n.clip_shapes(None).iter().map(|(path, _)| craft_geom::Shape::bounding_box(path)).reduce(|a, b| a.union(b))
    }

    /// A placed document in a clipping path clips by its frame, not by its smaller art: directly,
    /// in a group and as a key of a blend, on the canvas ([`Node::clip_shapes`]), once live art is
    /// evaluated for an export, and once placed documents become groups for older apps.
    #[test]
    fn a_placed_document_in_a_clipping_path_clips_by_its_frame() {
        let member = |id: u64, right: f64| small_art("clip-frame-region", id, right);
        let blend = NodeKind::Blend { children: vec![Arc::new(member(2, 0.0)), Arc::new(member(3, 100.0))], spec: Default::default() };
        for (what, clip, right) in [
            ("alone", member(2, 0.0), 90.0),
            ("in a group", Node::group(NodeId(4), vec![Arc::new(member(2, 0.0))]), 90.0),
            ("in a blend", Node::new(NodeId(5), blend), 190.0),
        ] {
            let group = clipped_by(clip);
            let want = Rect::new(10.0, 10.0, right, 50.0);
            assert_near(region_box(&group), want, &format!("{what}, on the canvas"));
            let expanded = crate::live::expand_deep(&group, None);
            expanded.walk(&mut |n| assert!(!crate::live::is_live(n), "{what}: live art is evaluated"));
            assert_near(region_box(&expanded), want, &format!("{what}, evaluated"));

            let mut d = Document::new(200.0, 200.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group).unwrap();
            d.placed_as_groups();
            assert!(!d.has_placed(), "{what}");
            assert_near(region_box(d.node(NodeId(900)).unwrap()), want, &format!("{what}, for older apps"));
        }
    }

    /// A clip group in a clipping path clips by its own clipping path, so for older apps that becomes
    /// the frame, and a placed document it clips becomes its art.
    #[test]
    fn a_clip_group_in_a_clipping_path_keeps_the_art_it_clips_for_older_apps() {
        let member = |id: u64| Arc::new(small_art("clip-frame-nested-group", id, 0.0));
        let mut inner = Node::group(NodeId(4), vec![member(2), member(3)]);
        inner.set_clips(true);
        let group = clipped_by(inner);
        let want = region_box(&group).unwrap();
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        // The document shows the kept read only when it holds the file's bytes.
        d.images.insert("clip-frame-nested-group".into(), ImageBlob::new("application/json", vec![]));
        d.placed_as_groups();
        let saved = d.node(NodeId(900)).unwrap();
        assert_near(region_box(saved), want, "for older apps");
        let inner = saved.children().unwrap()[0].children().unwrap();
        assert!(matches!(inner[0].kind, NodeKind::Path { .. }), "the frame clips");
        let mut painted = false;
        inner[1].walk(&mut |n| painted |= matches!(n.kind, NodeKind::Path { .. }) && !n.appearance.items.is_empty());
        assert!(painted, "the clipped placed document keeps its art");
    }

    /// For older apps, a neutral placed document in the art of a symbol or a graph design gets
    /// Knockout Group Off, because an instance in a knockout group draws that art too. In a pattern's
    /// tile and in opacity-mask art it stays neutral, also while that art is edited in a layer of its own.
    /// In the other layers it follows Page Knockout Group.
    #[test]
    fn placed_documents_in_stored_art_get_the_knockout_they_need_for_older_apps() {
        for (page_knockout, edited) in [(false, false), (true, false), (true, true)] {
            let mut d = Document::new(200.0, 200.0);
            d.page_knockout = page_knockout;
            let art = |id: u64| Arc::new(small_art("stored-knockout", id, 0.0));
            let mut plain = Node::group(NodeId(20), vec![art(12)]);
            plain.knockout = crate::Knockout::Off;
            d.symbols.push(Symbol { name: "Shared".into(), art: Arc::new(Node::group(NodeId(21), vec![art(11), Arc::new(plain)])), dynamic: false });
            d.graph_designs.push(crate::GraphDesign { name: "Design".into(), art: art(13) });
            d.patterns.push(crate::PatternDef::new("Tile", vec![art(14)]));
            let owner = Node::path(NodeId(22), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default_art());
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, small_art("stored-knockout", 10, 0.0)).unwrap();
            d.insert(Some(layer), 1, owner.with_mask(Some(Box::new(crate::OpacityMask::new(small_art("stored-knockout", 15, 0.0), true))))).unwrap();
            d.mask_edit = edited.then_some(crate::MaskEdit { object: NodeId(22), layer });
            d.placed_as_groups();
            assert!(!d.has_placed());
            let knockout = |id: u64| d.stored_node(NodeId(id)).unwrap().0.knockout;
            use crate::Knockout::{Neutral, Off};
            let in_layer = if page_knockout && !edited { Off } else { Neutral };
            assert_eq!(
                [10, 11, 12, 13, 14, 15].map(knockout),
                [in_layer, Off, Neutral, Off, Neutral, Neutral],
                "Page Knockout Group: {page_knockout}, an edited layer: {edited}"
            );
        }
    }

    /// The steps of a blend turn a placed document from one key to the next, so in a clipping path
    /// they reach outside a blend of the keys' frames. For older apps the blend keeps the region
    /// those steps give, and its effects and other settings.
    #[test]
    fn a_blend_of_turned_placed_documents_keeps_its_region_for_older_apps() {
        // Both keys are centered at y 60 pt. The first is 40 pt high and the turned one 80 pt.
        let key = |id: u64, xf: Affine| {
            let mut n = small_art("clip-frame-turned-blend", id, 0.0);
            if let NodeKind::PlacedDocument(p) = &mut n.kind {
                p.xf = xf;
            }
            n.appearance.effects.push(crate::Effect { id: "distort.roughen".into(), params: serde_json::json!({}), visible: true });
            n
        };
        let first = key(2, Affine::translate((20.0, 40.0)));
        let turned = key(3, Affine::translate((180.0, 20.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2));
        let blend = |keys: [Node; 2]| {
            let spec = Box::new(crate::BlendSpec { spacing: crate::BlendSpacing::Steps(1), ..Default::default() });
            Node::new(NodeId(5), NodeKind::Blend { children: keys.into_iter().map(Arc::new).collect(), spec })
        };
        let frames = blend([first.placed_frame().unwrap(), turned.placed_frame().unwrap()]);
        let mut clip = blend([first, turned]);
        clip.extras_mut().shape_mode = crate::ShapeMode::Subtract;
        clip.extras_mut().intertwine = Some(Box::new(craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0))));
        for id in ["distort.transform", "pathfinder.intersect"] {
            clip.appearance.effects.push(crate::Effect { id: id.into(), params: serde_json::json!({}), visible: true });
        }
        let (appearance, extras) = (clip.appearance.clone(), clip.extras().clone());
        let framed = clip.with_placed_frames(None).unwrap();
        let group = clipped_by(clip);
        let want = region_box(&group).unwrap();
        // The step starts at y 30 pt, turned halfway, so it is (80 + 40) / √2 pt high.
        assert!((want.y1 - 30.0 - 120.0 / std::f64::consts::SQRT_2).abs() < 1e-6, "{want:?}");
        assert!(region_box(&clipped_by(frames)).unwrap().y1 < want.y1 - 1.0, "a blend of the frames is smaller");

        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        d.fix_next_id();
        d.placed_as_groups();
        assert!(!d.has_placed());
        let saved = d.node(NodeId(900)).unwrap();
        assert_near(region_box(saved), want, "for older apps");
        let member = &saved.children().unwrap()[0];
        assert!(matches!(member.kind, NodeKind::Blend { .. }) && member.appearance == appearance && member.extras() == &extras);
        assert_eq!(crate::live::expand_live(member).len(), 3, "the step is a key, with no steps beside it");
        assert!(member.children().unwrap().iter().all(|c| c.appearance.effects.len() == 1), "the keys and the step keep their effects");
        // A Pathfinder effect leaves a blend as it is and would cut the members of a group.
        let effects: Vec<&str> = framed.appearance.effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!((effects, framed.extras().shape_mode), (vec!["distort.transform"], crate::ShapeMode::Subtract));
        let ids: Vec<u64> = member.children().unwrap().iter().map(|c| c.id.0).collect();
        assert_eq!((ids.len(), ids[0], ids[2]), (3, 2, 3), "the keys keep their ids");
        assert!(ids[1] > 901 && ids[1] < d.peek_next_id(), "the step has an id of its own: {ids:?}");
    }

    /// An envelope bends the frame of a placed document in a clipping path as it bends a path of
    /// that shape.
    #[test]
    fn an_envelope_bends_the_frame_of_a_clipping_placed_document() {
        let region = |clip: Node| {
            let kind = crate::EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let envelope = NodeKind::Envelope {
                content: vec![Arc::new(clipped_by(Node::group(NodeId(4), vec![Arc::new(clip)])))],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            region_box(&crate::live::expand_deep(&Node::new(NodeId(5), envelope), None))
        };
        let frame = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 50.0));
        let want = region(Node::path(NodeId(2), frame, Appearance::default())).unwrap();
        assert!(want.width() > 60.0, "the bent frame is wider than the art: {want:?}");
        let got = region(small_art("clip-frame-envelope", 2, 0.0));
        assert_near(got, want, "the placed document's region, against a path of its frame");
    }

    /// The frame that stands for a placed document in a clipping path keeps the object's id,
    /// effects and clipping mark, and has none of its fills and strokes, which do not paint there.
    #[test]
    fn a_placed_frame_keeps_the_object_and_drops_its_paint() {
        let member = |id: u64, right: f64| small_art("clip-frame-paint", id, right);
        let mut n = member(2, 0.0);
        n.appearance.set_fill(Paint::solid(Color::BLACK));
        n.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 10}), visible: true });
        n.set_clipping_path(true);
        let frame = n.placed_frame().unwrap();
        assert_eq!((frame.id, frame.is_clipping_path()), (n.id, true));
        assert!(frame.appearance.items.is_empty());
        assert_eq!(frame.appearance.effects, n.appearance.effects);
        assert_eq!(region_box(&frame), region_box(&n));
        // Art evaluated around it keeps the effects at every level.
        let effects = |n: &Node| {
            let mut count = 0;
            n.walk(&mut |n| count += n.appearance.effects.len());
            count
        };
        let mut blend = Node::new(NodeId(5), NodeKind::Blend { children: vec![Arc::new(n), Arc::new(member(3, 100.0))], spec: Default::default() });
        blend.appearance.effects.push(frame.appearance.effects[0].clone());
        let grid = NodeKind::Repeat(crate::RepeatSpec::grid(vec![Arc::new(blend.clone())], 0.0, 0.0));
        let repeat = Node::new(NodeId(6), grid);
        let one = effects(&blend.with_placed_frames(None).unwrap());
        assert!(one >= 2, "the effects of the blend and of its first key");
        let copies = crate::live::expand_live(&repeat).len();
        let framed = repeat.with_placed_frames(None).unwrap();
        assert!(copies > 0 && effects(&framed) >= copies * one, "{copies} copies");
        framed.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::PlacedDocument(_))));

        let group = Node::group(NodeId(4), vec![Arc::new(frame)]);
        assert!(group.placed_frame().is_none() && group.with_placed_frames(None).is_none(), "nothing to replace");
    }

    /// Taking the frames of a clipping blend of placed documents pays the placement budget once for
    /// each object the blend makes.
    #[test]
    fn the_frames_of_a_clipping_blend_spend_its_expanded_object_count() {
        let children = vec![Arc::new(small_art("clip-frame-budget", 2, 0.0)), Arc::new(small_art("clip-frame-budget", 3, 100.0))];
        let blend = Node::new(NodeId(5), NodeKind::Blend { children, spec: Default::default() });
        let mut left = crate::live::expanded_group(&blend, None).count_with_masks();
        let framed = crate::live::with_placement_work(&mut left, || (blend.with_placed_frames(None), 0));
        let (framed, _) = framed.expect("one charge for each object");
        assert_eq!(region_box(&framed.unwrap()), region_box(&blend));
    }

    /// A hidden member of a group and the source art of a Shaper group add nothing to the region, so
    /// their live art does not use up the objects that the shown members need, also in the art of
    /// another live object. With room for them they become their frames too. The first child of a
    /// clip group clips when it is hidden.
    #[test]
    fn placed_documents_outside_the_clipping_region_become_frames_last() {
        let blend = |id: u64, right: f64| {
            let key = |id: u64, right: f64| Arc::new(small_art("clip-frame-hidden", id, right));
            let children = vec![key(id + 1, right), key(id + 2, right + 100.0)];
            Node::new(NodeId(id), NodeKind::Blend { children, spec: Default::default() })
        };
        let count = |n: &Node| crate::live::expanded_group(n, None).count();
        let shown = Arc::new(blend(20, 50.0));
        let mut hidden = blend(10, 0.0);
        hidden.visible = false;
        let square = Node::path(NodeId(6), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
        let tile = Node::group(NodeId(7), vec![Arc::new(hidden.clone()), Arc::new(square)]);
        let repeat = Node::new(NodeId(8), NodeKind::Repeat(crate::RepeatSpec::grid(vec![Arc::new(tile)], 0.0, 0.0)));
        let in_repeat = count(&repeat);
        let mut shaper = Node::group(NodeId(5), vec![Arc::new(blend(10, 0.0)), shown.clone()]);
        shaper.extras_mut().shaper = Some(Box::default());
        for (what, group, room) in [
            ("a hidden member", Node::group(NodeId(4), vec![Arc::new(hidden), shown.clone()]), 0),
            ("Shaper source art", shaper, 0),
            ("a hidden member in a repeat", Node::group(NodeId(4), vec![Arc::new(repeat), shown.clone()]), in_repeat),
        ] {
            let want = region_box(&group).unwrap();
            let framed = crate::live::with_generation_budget(room + count(&shown), || group.with_placed_frames(None)).unwrap();
            assert_near(region_box(&framed), want, what);
            let framed = group.with_placed_frames(None).unwrap();
            framed.walk(&mut |n| assert!(!matches!(n.kind, NodeKind::PlacedDocument(_)), "{what}: frames"));
        }

        let mut first = small_art("clip-frame-hidden", 2, 0.0);
        first.visible = false;
        let framed = clipped_by(first).with_placed_frames(None).unwrap();
        assert!(matches!(framed.children().unwrap()[0].kind, NodeKind::Path { .. }), "a hidden clipping path becomes its frame");
    }

    /// In a clipping path with a Pathfinder effect, the copy of a raised placed document becomes the frame
    /// that the placed document becomes, so the operation still finds the member it is drawn from. That
    /// holds for a live Intertwine and for one that was expanded. Without the mark, the art that a clip
    /// group clips stays.
    #[test]
    fn the_copy_of_a_raised_placed_document_becomes_its_frame_too() {
        let mut raised = small_art("clip-frame-raised", 2, 0.0);
        raised.extras_mut().intertwine = Some(Box::new(craft_geom::shapes::rectangle(Rect::new(50.0, 0.0, 100.0, 60.0))));
        let front = Node::path(NodeId(3), craft_geom::shapes::rectangle(Rect::new(50.0, 0.0, 120.0, 60.0)), Appearance::default_art());
        let members = vec![Arc::new(raised), Arc::new(front)];
        let holder = |children: Vec<Arc<Node>>| {
            let mut n = Node::group(NodeId(4), children);
            n.appearance.effects.push(crate::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
            n
        };
        let expanded = || {
            let _marks = crate::intertwine::MarkRaised::enter();
            crate::intertwine::expand(&members).into_iter().map(Arc::new).collect::<Vec<_>>()
        };
        let copies = |art: &[Arc<Node>]| {
            let runs = crate::intertwine::raised_runs(art, &std::cell::Cell::new(0));
            runs.into_iter().flat_map(|r| r.copies).collect::<Vec<_>>()
        };
        let holds_placed = |n: &Node| {
            let mut found = false;
            n.walk(&mut |n| found |= matches!(n.kind, NodeKind::PlacedDocument(_)));
            found
        };
        let live = holder(vec![Arc::new(Node::new(NodeId(5), NodeKind::Intertwine { children: members.clone() }))]);
        let framed = live.with_placed_frames(None).unwrap();
        let group = &framed.children().unwrap()[0];
        assert!(!holds_placed(&framed), "live: every placed document is a frame");
        assert_eq!(copies(group.children().unwrap()), [(2, 0)], "live");

        let plain = holder(expanded());
        let framed = plain.with_placed_frames(None).unwrap();
        assert!(!holds_placed(&framed), "expanded: every placed document is a frame");
        assert_eq!(copies(framed.children().unwrap()), [(2, 0)], "expanded");
        // In an envelope the art stays, clipped to its frame, in the member and in the copy.
        let framed = plain.with_framed_placed_art().unwrap();
        assert!(framed.children().unwrap()[0].clips(), "the member is clipped to its frame");
        assert_eq!(copies(framed.children().unwrap()), [(2, 0)], "with its art");

        let mut unmarked = expanded();
        Arc::make_mut(&mut unmarked[2]).extras_mut().raised_copy = false;
        let framed = holder(unmarked).with_placed_frames(None).unwrap();
        assert!(!holds_placed(&framed.children().unwrap()[0]) && holds_placed(&framed.children().unwrap()[2]), "a plain clip group");
    }

    #[test]
    fn mounted_aliases_share_reads_and_draw_after_cache_eviction() {
        let mut doc = Document::new(100.0, 100.0);
        let placement = placed("mounted-eviction-source");
        let blob = ImageBlob::new("application/json", b"nest".to_vec());
        prime(&placement, blob.bytes.clone(), stub_loader(&placement, &blob.bytes).unwrap());
        set_loader(stub_loader);
        doc.images.insert(placement.key.clone(), blob);
        doc.mount_placed_resources([placement.clone()]);

        let alias = PlacedDocument { key: "mounted-eviction-alias".into(), ..placement.clone() };
        let mut plate = doc.clone();
        plate.mount_placed_aliases(&doc, [(placement.key.clone(), alias.clone())]);

        let source_nested = placed(&format!("{}inner", prefix(&placement.key)));
        let alias_nested = placed(&format!("{}inner", prefix(&alias.key)));
        for (original, private) in [(&placement, &alias), (&source_nested, &alias_nested)] {
            assert!(Arc::ptr_eq(doc.mounted_placement(original).unwrap(), plate.mounted_placement(private).unwrap()));
            assert!(read_cached(private).is_none(), "the alias takes no cache slot");
            cache().remove(&original.key, false);
            let node = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(original.clone())));
            assert!(!original.art_in(&node, Some(&plate)).is_empty(), "the ordinary placement still expands after eviction");
            assert!(!private.art_in(&node, Some(&plate)).is_empty(), "the mask placement still expands after eviction");
        }
    }

    /// A document prepared again shows a file under its private name, and the files placed in it, from the
    /// reads that the file has under its own key, in the cache or kept with the output document. No file
    /// is loaded for the private name, nor for one made from another private name.
    #[test]
    fn mounted_aliases_prepared_again_keep_the_reads_of_their_files() {
        set_loader(stub_loader);
        for kept in [false, true] {
            let [source, mask, plate] = ["source", "mask", "plate"].map(|name| placed(&format!("alias-again-{name}-{kept}")));
            let blob = ImageBlob::new("application/json", b"nest".to_vec());
            let file = stub_loader(&source, &blob.bytes).unwrap();
            let mut doc = Document::new(100.0, 100.0);
            doc.images.insert(source.key.clone(), blob.clone());
            if kept {
                doc.keep_placed_read(&source, blob.bytes, file);
            } else {
                prime(&source, blob.bytes, file);
            }
            let _reads = doc.use_prepared_placed_reads();
            doc.mount_placed_resources([source.clone()]);

            let mut masked = doc.clone();
            masked.mount_placed_aliases(&doc, [(source.key.clone(), mask.clone())]);
            let mut output = masked.clone();
            output.mount_placed_aliases(&masked, [(mask.key.clone(), plate.clone())]);
            show_below(&mut output, 90, &mask);
            show_below(&mut output, 91, &plate);
            LOADED.take();
            let again = output.with_placed_art();
            assert!(LOADED.take().is_none(), "the read is kept with the document: {kept}");
            let inner = |p: &PlacedDocument| placed(&format!("{}inner", prefix(&p.key)));
            for (original, private) in
                [(source.clone(), mask.clone()), (source.clone(), plate.clone()), (inner(&source), inner(&mask)), (inner(&source), inner(&plate))]
            {
                let (read, shown) = (doc.mounted_placement(&original).unwrap(), again.mounted_placement(&private).unwrap());
                assert!(Arc::ptr_eq(read, shown), "{}", private.key);
            }
        }
    }

    /// Stores the file of `p` in `doc`, read already. `count` files are placed in it, and one more in the
    /// first of them, which is read last.
    fn store_with_nested(doc: &mut Document, p: &PlacedDocument, count: usize) {
        let mut file = Document::new(40.0, 20.0);
        let mut children = vec![];
        for i in 0..count {
            let inner = placed(&format!("inner-{i}"));
            let bytes = if i == 0 { b"nest" } else { b"leaf" };
            file.images.insert(inner.key.clone(), ImageBlob::new("application/json", bytes.to_vec()));
            children.push(Arc::new(Node::new(NodeId(1 + i as u64), NodeKind::PlacedDocument(Box::new(inner)))));
        }
        let blob = ImageBlob::new("application/json", p.key.clone().into_bytes());
        prime(p, blob.bytes.clone(), (file, Node::group(NodeId(0), children), Rect::new(0.0, 0.0, 40.0, 20.0)));
        doc.images.insert(p.key.clone(), blob);
    }

    /// Shows `p` on the page of `doc`, below everything else there.
    fn show_below(doc: &mut Document, id: u64, p: &PlacedDocument) {
        let n = Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p.clone())));
        doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
    }

    /// The reads that `doc` shows of the files placed in that of `p` at any depth, by their keys without
    /// that of `p`.
    fn nested_shown(doc: &Document, p: &PlacedDocument) -> Vec<(String, *const ReadDocument)> {
        let nested = doc.placed_reads.files.iter().filter(|(key, _)| **key != p.key && key.contains(&p.key));
        nested.filter_map(|(key, read)| Some((key.replace(&p.key, ""), Arc::as_ptr(read.as_ref()?)))).collect()
    }

    /// The files placed in one that also has a private name count once toward the limit when the document
    /// is prepared again. Both names show the same of them, also those that the limit of the first pass
    /// left out. One of them that the page shows by itself, under a private name, is read whatever the
    /// limit.
    #[test]
    fn mounted_aliases_prepared_again_share_the_reads_within_the_limit() {
        set_loader(stub_loader);
        for (count, limited, shown) in [
            (MAX_PLACED_READS - 1, true, MAX_PLACED_READS),
            (MAX_PLACED_READS + 1, true, MAX_PLACED_READS),
            (MAX_PLACED_READS + 1, false, MAX_PLACED_READS + 2),
        ] {
            let [source, mask, single] = ["source", "mask", "single"].map(|name| placed(&format!("alias-limit-{name}-{count}-{limited}")));
            let mut doc = Document::new(100.0, 100.0);
            store_with_nested(&mut doc, &source, count);
            show_below(&mut doc, 900, &source);
            let doc = doc.with_placed_art().into_owned();
            assert_eq!(nested_shown(&doc, &source).len(), MAX_PLACED_READS);

            let mut masked = doc.clone();
            let last = format!("{}inner-0", prefix(&source.key));
            masked.mount_placed_aliases(&doc, [(source.key.clone(), mask.clone()), (last, single.clone())]);
            show_below(&mut masked, 901, &mask);
            show_below(&mut masked, 902, &single);
            let again = if limited { masked.with_placed_art() } else { masked.with_bitmap_placed_art().0 };
            let [page, private] = [&source, &mask].map(|p| again.mounted_placement(p).unwrap());
            assert!(Arc::ptr_eq(page, private), "{count} files, limited: {limited}");
            let [page, private] = [&source, &mask].map(|p| nested_shown(&again, p));
            assert_eq!(page.len(), shown, "{count} files, limited: {limited}");
            assert_eq!(page, private, "{count} files, limited: {limited}");
            assert!(again.mounted_placement(&single).is_some(), "{count} files, limited: {limited}");
        }
    }

    /// A private name whose file the page no longer shows leaves the limit of nested reads to the page's
    /// files, and keeps the files placed in its own that it shows. One that it shows without its art stays
    /// in the cache for other documents. When the page shows the file too, the limit leaves out the same
    /// under both names.
    #[test]
    fn mounted_aliases_keep_their_nested_files_when_others_reach_the_limit() {
        set_loader(stub_loader);
        for on_page in [false, true] {
            let [source, mask, other] = ["source", "mask", "other"].map(|name| placed(&format!("alias-kept-{name}-{on_page}")));
            let mut doc = Document::new(100.0, 100.0);
            store_with_nested(&mut doc, &source, MAX_PLACED_READS + 1);
            doc.mount_placed_resources([source.clone()]);
            let shown = nested_shown(&doc, &source);
            assert_eq!(shown.len(), MAX_PLACED_READS);

            let mut masked = doc.clone();
            masked.mount_placed_aliases(&doc, [(source.key.clone(), mask.clone())]);
            store_with_nested(&mut masked, &other, MAX_PLACED_READS);
            show_below(&mut masked, 900, &mask);
            show_below(&mut masked, 901, &other);
            if on_page {
                show_below(&mut masked, 902, &source);
            }
            let left_out = placed(&format!("{}inner-0", prefix(&source.key)));
            assert!(doc.placed_left_out(&left_out.key));
            let cached = read(&left_out, &doc.images.get(&left_out.key).unwrap().bytes).unwrap();
            let again = masked.with_placed_art();
            assert!(Arc::ptr_eq(again.mounted_placement(&mask).unwrap(), doc.mounted_placement(&source).unwrap()));
            assert_eq!(nested_shown(&again, &other).len(), MAX_PLACED_READS);
            assert_eq!(nested_shown(&again, &mask), if on_page { vec![] } else { shown });
            assert_eq!(read_cached(&left_out).is_some_and(|kept| Arc::ptr_eq(&kept, &cached)), !on_page);
        }
    }

    /// A file mounted again under a private name shows its baked art there, with the names that the
    /// resources of the file have under that name. An image that baking made keeps its pixels when the
    /// document changed those under its own key.
    #[test]
    fn mounted_aliases_show_the_baked_art() {
        let mut doc = Document::new(100.0, 100.0);
        let placement = placed("baked-alias-source");
        let blob = ImageBlob::new("application/json", b"nest".to_vec());
        prime(&placement, blob.bytes.clone(), stub_loader(&placement, &blob.bytes).unwrap());
        set_loader(stub_loader);
        doc.images.insert(placement.key.clone(), blob);
        doc.mount_placed_resources([placement.clone()]);
        doc.images.insert("made".into(), ImageBlob::new("image/png", vec![7]));

        let image = |id: u64, key: String| {
            let pixels = ImageObject { key, width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            Arc::new(Node::new(NodeId(id), NodeKind::Image(Box::new(pixels))))
        };
        let instance = |id: u64, symbol: String| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol, xf: Affine::IDENTITY }));
        let art = |key: &str, made: &str| {
            let mut brushed =
                Node::path(NodeId(64), craft_geom::PathData::default(), crate::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
            for item in &mut brushed.appearance.items {
                if let AppearanceItem::Stroke(stroke) = item {
                    stroke.brush = Some("Ink".into());
                    stroke.brush_placement = Some(key.into());
                }
            }
            let inner = PlacedDocument { key: format!("{}inner", prefix(key)), ..placement.clone() };
            let children = vec![
                image(60, format!("{}pic", prefix(key))),
                image(61, made.into()),
                instance(62, unsliced_name(&prefix(key), "Star")),
                instance(65, format!("{}Star", prefix(&inner.key))),
                Arc::new(Node::new(NodeId(63), NodeKind::PlacedDocument(Box::new(inner)))),
                Arc::new(brushed),
            ];
            Node::group(NodeId(0), children)
        };
        doc.bake_placed_art(&placement.key, art(&placement.key, "made"));
        let inner = format!("{}inner", prefix(&placement.key));
        doc.bake_placed_art(&inner, Node::group(NodeId(0), vec![image(60, "made".into())]));

        let mut plate = doc.clone();
        plate.images.insert("made".into(), ImageBlob::new("image/png", vec![8]));
        let alias = PlacedDocument { key: "baked-alias".into(), ..placement.clone() };
        plate.mount_placed_aliases(&doc, [(placement.key.clone(), alias.clone())]);
        assert_eq!(plate.placed_file_art(&alias.key), Some(art(&alias.key, "placed:baked-alias.baked/made")));
        assert_eq!(*plate.images["placed:baked-alias.baked/made"].bytes, [7]);
        assert_eq!(*plate.images["made"].bytes, [8]);
        let inner = plate.placed_file_art("placed:baked-alias/inner").unwrap();
        assert_eq!(inner, Node::group(NodeId(0), vec![image(60, "placed:placed:baked-alias/inner.baked/made".into())]));
    }

    /// The names in the baked art of a private placement are those that the resources have under it,
    /// also when the ones of the file and of the file placed in it had numbers in the source document.
    #[test]
    fn mounted_aliases_of_numbered_files_name_their_own_resources() {
        set_loader(stub_loader);
        let mut doc = Document::new(100.0, 100.0);
        let placement = placed("numbered-alias-source");
        let blob = ImageBlob::new("application/json", b"nest: numbered alias".to_vec());
        prime(&placement, blob.bytes.clone(), stub_loader(&placement, &blob.bytes).unwrap());
        doc.images.insert(placement.key.clone(), blob);
        for own in ["placed:numbered-alias-source/Star", "placed:placed:numbered-alias-source~2/inner/Star"] {
            doc.symbols.push(symbol(own, Node::group(NodeId(40), vec![])));
        }
        doc.mount_placed_resources([placement.clone()]);

        // For the file and the one placed in it, the key and what comes after `placed:` in the names
        // of its resources.
        let art = |[file, inner]: [[&str; 2]; 2]| {
            let brushed = |owner: &str| {
                let look = crate::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
                let mut n = Node::path(NodeId(64), craft_geom::PathData::default(), look);
                let stroke = n.appearance.stroke_mut().unwrap();
                stroke.brush = Some("Ink".into());
                stroke.brush_placement = Some(owner.into());
                Arc::new(n)
            };
            let nested = PlacedDocument { key: inner[0].into(), ..placement.clone() };
            let children = vec![
                instance(&format!("placed:{}/Star", file[1])),
                instance(&format!("placed:{}.unsliced/Star", file[1])),
                instance(&format!("placed:{}/Star", inner[1])),
                Arc::new(Node::new(NodeId(63), NodeKind::PlacedDocument(Box::new(nested)))),
                brushed(file[0]),
                brushed(inner[0]),
            ];
            Node::group(NodeId(0), children)
        };
        let source = [
            ["numbered-alias-source", "numbered-alias-source~2"],
            ["placed:numbered-alias-source~2/inner", "placed:numbered-alias-source~2/inner~2"],
        ];
        for [key, start] in source {
            assert_eq!(doc.placed_prefix(key), format!("placed:{start}/"));
        }
        doc.bake_placed_art(&placement.key, art(source));

        let mut plate = doc.clone();
        let alias = PlacedDocument { key: "numbered-alias".into(), ..placement.clone() };
        plate.mount_placed_aliases(&doc, [(placement.key.clone(), alias.clone())]);
        let own = [["numbered-alias"; 2], ["placed:numbered-alias/inner"; 2]];
        assert_eq!(plate.placed_file_art(&alias.key), Some(art(own)));
        for name in ["placed:numbered-alias/Star", "placed:placed:numbered-alias/inner/Star"] {
            assert_eq!(plate.symbols.iter().filter(|s| s.name == name).count(), 1, "{name}");
        }
    }

    #[test]
    fn a_file_that_cant_be_read_shows_its_preview() {
        set_loader(stub_loader);
        let mut png = vec![];
        image::RgbaImage::from_pixel(8, 4, image::Rgba([0, 200, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut blob = ImageBlob::new("image/png", png);
        blob.proxy = Some(blob.bytes.clone());
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("gone-1".into(), blob);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(placed("gone-1"))))).unwrap();
        // No file reader: only the preview can be had.
        let prepared = d.with_placed_art();
        assert!(prepared.images.contains_key("placed:gone-1/preview"));
        let n = d.node(NodeId(7)).unwrap();
        let NodeKind::PlacedDocument(p) = &n.kind else { panic!("not a placed document") };
        let art = p.art(n);
        assert_eq!(art.first().and_then(Node::geometric_bounds), Some(Rect::new(10.0, 10.0, 90.0, 50.0)));
    }

    /// A placed document that clips does so by its frame, also in a blend that clips and where it is
    /// the hidden clipping path of a nested clip group there.
    #[test]
    fn a_placed_document_in_a_live_clipping_path_clips_by_its_frame() {
        let square = craft_geom::shapes::rectangle(Rect::new(10.0, 5.0, 20.0, 10.0));
        let art = Node::group(NodeId(50), vec![Arc::new(Node::path(NodeId(51), square, crate::Appearance::default_art()))]);
        let p = placed("live-clip-art");
        prime(&p, Arc::new(b"live-clip-art".to_vec()), (Document::new(40.0, 20.0), art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        let node = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(p)));
        let hidden = Node { visible: false, ..node.clone() };
        let nested = Node::new(NodeId(3), NodeKind::Group { children: vec![Arc::new(hidden)], clip: true });
        let bounds = |n: &Node| {
            let shapes = n.clip_shapes(None);
            assert_eq!(shapes.len(), 1);
            craft_geom::Shape::bounding_box(&shapes[0].0)
        };

        assert_eq!(bounds(&node), Rect::new(10.0, 10.0, 90.0, 50.0), "the frame");
        for key in [node, nested] {
            let clip = Node::new(NodeId(1), NodeKind::Blend { children: vec![Arc::new(key)], spec: Default::default() });
            assert_eq!(bounds(&clip), Rect::new(10.0, 10.0, 90.0, 50.0), "the frame, not the square in the file");
        }
    }

    /// Letting go of a cached read changes [`reads_revision`] as keeping one does: the art the
    /// placed document shows changes either way.
    #[test]
    fn letting_go_of_a_cached_read_changes_the_reads_revision() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("let-go-1".into(), ImageBlob::new("application/json", b"leaf".to_vec()));
        let layer = d.layers[0].id;
        let p = placed("let-go-1");
        d.insert(Some(layer), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())))).unwrap();
        let before = reads_revision();
        let _read = d.with_placed_art();
        assert!(read_cached(&p).is_some(), "the file is read");
        assert_ne!(reads_revision(), before, "keeping the read changes the revision");
        let kept = reads_revision();
        // An open check can't read the file: the full read is let go, and no preview is stored.
        let _checked = with_previews(|| d.with_placed_art().into_owned());
        assert!(read_cached(&p).is_none(), "the read is let go");
        assert_ne!(reads_revision(), kept, "letting it go changes the revision");
    }
}
