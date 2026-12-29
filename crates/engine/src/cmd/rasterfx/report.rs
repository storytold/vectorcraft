//! PDF export warns once per object when the 64 million pixel cap or the 32,768 pixel side limit
//! reduces an image below the document's raster effects resolution or a Rasterize effect's finer resolution,
//! and once when images that the file shows lose a blend mode.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Weak};

use vectorcraft_doc::{Document, ImageBlob, ImageObject, MaskId, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_render::DecodeFailures;

use super::placed_rasters::PlacedRasters;
use super::{BlendLosses, ShadowCache, Stored, Which};

pub(super) struct FlattenReport {
    pub which: Which,
    /// Whether the objects being walked are elements of a knockout group.
    pub knocked_out: bool,
    pub stored: Stored,
    pub shadow_cache: Option<ShadowCache>,
    /// The spot inks that the job prints on plates of their own ([`super::spots::Spots::for_plates`]).
    pub spot_plates: BTreeSet<String>,
    /// The symbols and patterns that only opacity masks show ([`super::masks::own_definitions`]).
    pub mask_definitions: BTreeSet<String>,
    /// Whether the images being made are those of staging, which later effects can draw.
    pub staging: bool,
    /// The symbol or pattern whose art is being looked at.
    definition: Option<Definition>,
    /// The symbol instance whose art is being looked at in its place ([`Self::in_instance`]).
    instance: Option<NodeId>,
    reductions: Vec<Reduction>,
    /// The keys of the images made at the resolution of an object's own Rasterize effect.
    own_resolution: BTreeSet<String>,
    /// The images that failed to decode in the raster effects of each object that lost any.
    pub lost: Vec<(NodeId, DecodeFailures)>,
    /// The images that staging makes for later effects to draw.
    pub staged_images: Vec<ImageBlob>,
    /// The last images that Transform effects place, for copies of the same shape to share.
    pub placed_rasters: PlacedRasters,
    /// The objects that the placements of images can still add, of the limit on generated objects that
    /// all the images of the document share.
    pub placements_left: usize,
    /// Staging leaves the effects, fills and strokes of groups and layers live: in the art of a symbol,
    /// for each instance to apply, and in an object at 0% opacity, which draws none of them.
    pub groups_live: bool,
    /// Ids from here on are the flattening's own (split appearance items, groups under shadows).
    first_new_id: u64,
    pub svg_previews: Option<SvgPreviews>,
    /// What baking may still make of the masks and tiles that the flattening bakes.
    pub art_left: vectorcraft_render::effects::ArtAllowance,
    /// Whether the art being looked at keeps its geometry effects live: that of a symbol, and the tiles
    /// of a pattern that nothing drawn uses.
    pub keeps_live: bool,
    /// The images that lose a blend mode, for [`Which::Pixel`], whose writer tells which of them it writes.
    pub blends_lost: BlendLosses,
    /// The objects whose images lose a blend mode, for [`Which::All`].
    blend_sources: Vec<Source>,
    prepared_masks: HashMap<MaskContext, PreparedMask>,
    mask_order: VecDeque<MaskContext>,
    /// Whether the image of an object made from the fills and strokes of another one loses a blend mode,
    /// by the id of the object made ([`super::note_split_losses`]).
    pub split_losses: HashMap<NodeId, bool>,
}

type MaskContext = (MaskId, bool, bool, super::effects::ArtAllowance, super::effects::RasterStagingWork);

struct PreparedMask {
    // Keep the original allocation alive for as long as its address is a cache key.
    _source: Weak<Node>,
    art: Option<Arc<Node>>,
    losses: (u64, u64, u64),
    /// The symbol instance that the mask was prepared in.
    instance: Option<NodeId>,
    /// Whether images in the mask lose a blend mode ([`FlattenReport::blend_sources`]).
    loses_blends: bool,
    /// Those of them made for pieces of the flattening's own, which [`FlattenReport::attribute_since`]
    /// gives to the object around each use of the mask.
    blend_pieces: Vec<Source>,
}

#[derive(Default)]
struct PreviewSources {
    keys: BTreeSet<String>,
    limited: BTreeSet<String>,
    placed: BTreeSet<String>,
    placed_limited: BTreeSet<String>,
}

impl PreviewSources {
    fn extend(&mut self, sources: &Self) {
        self.keys.extend(sources.keys.iter().cloned());
        self.limited.extend(sources.limited.iter().cloned());
        self.placed.extend(sources.placed.iter().cloned());
        self.placed_limited.extend(sources.placed_limited.iter().cloned());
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
    }
}

/// The symbol or pattern that an image was made for.
#[derive(Clone)]
pub(super) struct Definition {
    /// Whether staging made the image ([`FlattenReport::staging`]).
    pub staged: bool,
    /// Whether it is a pattern, and its name.
    pub key: (bool, String),
}

/// The object that an image was made for.
#[derive(Clone)]
struct Source {
    id: NodeId,
    /// `None` for an image in the layers.
    definition: Option<Definition>,
    /// The symbol instance that the image was made for, when the object is in the art of its symbol.
    instance: Option<NodeId>,
}

struct Reduction {
    source: Source,
    name: Option<String>,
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

impl Reduction {
    /// The achieved resolution as a share of the requested one.
    fn share(&self) -> f64 {
        self.achieved_ppi / self.requested_ppi
    }
}

impl FlattenReport {
    pub fn new(which: Which, doc: &Document) -> Self {
        Self {
            which,
            knocked_out: false,
            // SVG has no CMYK images.
            stored: Stored { inks: which == Which::All, ..Default::default() },
            shadow_cache: None,
            spot_plates: Default::default(),
            mask_definitions: Default::default(),
            staging: false,
            definition: None,
            instance: None,
            reductions: vec![],
            own_resolution: Default::default(),
            lost: vec![],
            staged_images: vec![],
            placed_rasters: Default::default(),
            placements_left: vectorcraft_doc::live::max_generated(),
            groups_live: false,
            first_new_id: doc.peek_next_id(),
            svg_previews: None,
            art_left: vectorcraft_render::effects::ArtAllowance::new(vectorcraft_doc::live::max_generated()),
            keeps_live: false,
            blends_lost: Default::default(),
            blend_sources: vec![],
            prepared_masks: HashMap::new(),
            mask_order: VecDeque::new(),
            split_losses: HashMap::new(),
        }
    }

    /// Run `make` on the art of the symbol `name`, or the pattern `name` with `pattern`: as
    /// [`Self::in_mask`] when it is one of `mask_definitions`. Keep decode losses under the source IDs,
    /// since a copy can lose an image that the source does not. The source definition reports
    /// resolution reductions and lost blend modes.
    pub fn in_definition<T>(&mut self, pattern: bool, name: &str, make: impl FnOnce(&mut Self) -> T) -> T {
        self.placed_rasters.clear();
        self.clear_prepared_masks();
        let definition = Definition { staged: self.staging, key: (pattern, name.to_owned()) };
        let around = self.definition.replace(definition);
        let made = if self.mask_definitions.contains(name) { self.without_sources(|report| report.in_mask(make)) } else { make(self) };
        self.definition = around;
        made
    }

    /// Run `make` without recording the resolution reductions and the lost blend modes it finds.
    pub fn without_sources<T>(&mut self, make: impl FnOnce(&mut Self) -> T) -> T {
        let (reductions, blends) = (self.reductions.len(), self.blend_sources.len());
        let made = make(self);
        self.reductions.truncate(reductions);
        self.blend_sources.truncate(blends);
        made
    }

    /// Run `make` on the art of the symbol that instance `instance` shows, made for that instance alone.
    /// The members of the art keep their ids, which are not those of objects in the layers, so the
    /// sources it records note the instance: the outermost one, when the art shows other symbols.
    pub fn in_instance<T>(&mut self, instance: NodeId, make: impl FnOnce(&mut Self) -> T) -> T {
        let around = self.instance;
        self.instance = around.or(Some(instance));
        let made = make(self);
        self.instance = around;
        made
    }

    /// Keep the reductions and lost blend modes that `shows` returns `true` for, given the object, or the
    /// symbol instance that its image was made for ([`Self::in_instance`]), and the symbol or pattern
    /// that it is in, `None` for an object in the layers.
    pub fn keep_shown(&mut self, shows: impl Fn(NodeId, Option<&Definition>) -> bool) {
        let shown = |source: &Source| shows(source.instance.unwrap_or(source.id), source.definition.as_ref());
        self.reductions.retain(|reduction| shown(&reduction.source));
        self.blend_sources.retain(shown);
    }

    /// Run `make` on the art of an opacity mask, which no plate separates: its images show it as the
    /// canvas does. The mask is no element of a knockout group around the masked object.
    pub fn in_mask<T>(&mut self, make: impl FnOnce(&mut Self) -> T) -> T {
        let spot_plates = std::mem::take(&mut self.spot_plates);
        let enclosing = std::mem::replace(&mut self.knocked_out, false);
        let placed_rasters = std::mem::take(&mut self.placed_rasters);
        let made = make(self);
        self.placed_rasters = placed_rasters;
        self.knocked_out = enclosing;
        self.spot_plates = spot_plates;
        made
    }

    /// Reuse the result when several separated paint parts draw the same mask. Each pass uses
    /// fixed definitions. A result with new reductions or lost images, or with a changed generation
    /// budget, stays per use. One that loses blend modes is shared within one symbol instance, or
    /// outside all of them.
    pub fn prepare_mask(&mut self, mask: &OpacityMask, make: impl FnOnce(&mut Self) -> Option<Node>) -> Option<Arc<Node>> {
        let with_visibility = |art| Arc::new(Node { visible: mask.art.visible, ..art });
        if vectorcraft_doc::live::copy_room_limited() {
            return self.in_mask(make).map(with_visibility);
        }
        let work = super::effects::raster_staging_work();
        let key = (mask.id(), self.groups_live, self.keeps_live, self.art_left, work);
        if let Some(prepared) = self.prepared_masks.get(&key).filter(|prepared| !prepared.loses_blends || prepared.instance == self.instance) {
            super::effects::replay_raster_staging_losses(prepared.losses);
            self.blend_sources.extend_from_slice(&prepared.blend_pieces);
            return prepared.art.clone();
        }
        let before = (self.reductions.len(), self.lost.len(), self.art_left, work);
        let blends = self.blend_sources.len();
        let losses = super::effects::raster_staging_losses();
        let art = self.in_mask(make).map(with_visibility);
        let after = (self.reductions.len(), self.lost.len(), self.art_left, super::effects::raster_staging_work());
        if before == after && !vectorcraft_doc::cancel::is_cancelled() {
            // A mask prepared for another instance makes way for this one, in its place in the order.
            let known = self.prepared_masks.contains_key(&key);
            if !known
                && self.mask_order.len() == 256
                && let Some(oldest) = self.mask_order.pop_front()
            {
                self.prepared_masks.remove(&oldest);
            }
            let after = super::effects::raster_staging_losses();
            let losses = (after.0.saturating_sub(losses.0), after.1.saturating_sub(losses.1), after.2.saturating_sub(losses.2));
            let made = self.blend_sources.get(blends..).unwrap_or_default();
            let (loses_blends, first_new_id) = (!made.is_empty(), self.first_new_id);
            let is_piece = |source: &&Source| source.id.0 >= first_new_id || source.instance.is_some_and(|id| id.0 >= first_new_id);
            let blend_pieces = made.iter().filter(is_piece).cloned().collect();
            let instance = self.instance;
            let prepared = PreparedMask { _source: Arc::downgrade(&mask.art), art: art.clone(), losses, instance, loses_blends, blend_pieces };
            self.prepared_masks.insert(key, prepared);
            if !known {
                self.mask_order.push_back(key);
            }
        }
        art
    }

    pub fn clear_prepared_masks(&mut self) {
        self.prepared_masks.clear();
        self.mask_order.clear();
    }

    pub fn track_svg_previews(&mut self, doc: &Document) {
        if doc.images.values().any(vectorcraft_doc::ImageBlob::is_proxy) || doc.has_placed() {
            self.svg_previews = Some(Default::default());
        }
    }

    pub fn record_svg_previews(&mut self, doc: &Document, source: &Node, images: &[Node]) {
        let track_blends = matches!(self.which, Which::Pixel { .. }) && !self.blends_lost.is_empty();
        if self.svg_previews.is_none() && !track_blends {
            return;
        }
        let (fallbacks, inputs) = super::super::fonts::rasterized_fallbacks(doc, source);
        if track_blends && inputs.iter().any(|key| self.blends_lost.contains_key(key)) {
            for image in images {
                self.record_blend_loss(doc, source, image);
            }
        }
        let Some(report) = &mut self.svg_previews else { return };
        let mut sources = PreviewSources {
            keys: fallbacks.images,
            limited: fallbacks.image_read_limit,
            placed: fallbacks.placed,
            placed_limited: fallbacks.placed_read_limit,
        };
        // A staged Rasterize image can itself be drawn into a subsequent effect image.
        for input in inputs {
            if let Some(generated) = report.generated.get(&input) {
                sources.extend(&generated.sources);
            }
        }
        if sources.keys.is_empty() && sources.limited.is_empty() && sources.placed.is_empty() && sources.placed_limited.is_empty() {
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

    /// The source of an image made for `id` where the flattening is now.
    fn source(&self, id: NodeId) -> Source {
        Source { id, definition: self.definition.clone(), instance: self.instance }
    }

    /// Note that the images in `image` (made in `doc` for `original`) lose a blend mode.
    pub fn record_blend_loss(&mut self, doc: &Document, original: &Node, image: &Node) {
        if self.which == Which::All {
            let mut holds_image = false;
            image.walk(&mut |n| holds_image |= matches!(n.kind, NodeKind::Image(_)));
            if holds_image {
                let source = self.source(original.id);
                self.blend_sources.push(source);
            }
            return;
        }
        image.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind
                && let Some(blob) = doc.image_blob(im)
            {
                self.blends_lost.insert(im.key.clone(), blob.bytes.clone());
            }
        });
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
    /// asked for.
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
                let (source, name) = (self.source(original.id), original.name.clone());
                self.reductions.push(Reduction { source, name, requested_ppi, achieved_ppi, limit: limit_met(image) });
            }
        }
    }

    /// Note the images that failed to decode since [`vectorcraft_render::decode_failures`] was
    /// `before`, while the raster effects of `original` were drawn.
    pub fn record_lost(&mut self, original: &Node, before: u64) {
        let lost = DecodeFailures::since(before);
        if lost.any() {
            self.lost.push((original.id, lost));
        }
    }

    /// How many reductions, objects with lost images and lost blend modes are recorded.
    pub fn checkpoint(&self) -> (usize, usize, usize) {
        (self.reductions.len(), self.lost.len(), self.blend_sources.len())
    }

    /// Give the reductions, lost images and lost blend modes recorded since `checkpoint` on pieces the
    /// flattening made to `original`, a document object (the innermost one, as the walk returns from
    /// it). A reduction on a piece with the id of `original` but no name takes its name. The symbol
    /// instances that the reductions and lost blend modes note become `original` too, when it is not in
    /// the art of one.
    pub fn attribute_since(&mut self, (reductions, lost, blends): (usize, usize, usize), original: &Node) {
        let first_new_id = self.first_new_id;
        if original.id.0 >= first_new_id {
            return;
        }
        let around_instances = self.instance.is_none();
        let attribute_instance = |source: &mut Source| {
            if around_instances && source.instance.is_some_and(|id| id.0 >= first_new_id) {
                source.instance = Some(original.id);
            }
        };
        for reduction in self.reductions.iter_mut().skip(reductions) {
            attribute_instance(&mut reduction.source);
            let id = &mut reduction.source.id;
            if id.0 >= first_new_id || (*id == original.id && reduction.name.is_none()) {
                *id = original.id;
                reduction.name.clone_from(&original.name);
            }
        }
        for source in self.blend_sources.iter_mut().skip(blends) {
            attribute_instance(source);
            if source.id.0 >= first_new_id {
                source.id = original.id;
            }
        }
        for (id, _) in self.lost.iter_mut().skip(lost).filter(|(id, _)| id.0 >= first_new_id) {
            *id = original.id;
        }
    }

    /// A warning for each object with a reduced image, about the image that got the smallest share of
    /// the resolution it was asked for, and one when images lose a blend mode.
    pub fn warnings(self) -> Vec<String> {
        let mut lowest: Vec<Reduction> = vec![];
        for reduction in self.reductions {
            if let Some(existing) = lowest.iter_mut().find(|r| r.source.id == reduction.source.id) {
                if reduction.share() < existing.share() {
                    *existing = reduction;
                }
            } else {
                lowest.push(reduction);
            }
        }
        lowest
            .into_iter()
            .map(|r| {
                // The id and the name are one value of the message, so a catalog can match it.
                let id = r.source.id.0;
                let object = match r.name {
                    Some(name) => format!("{id} ({name})"),
                    None => id.to_string(),
                };
                let (requested, achieved, limit) = (r.requested_ppi, r.achieved_ppi, r.limit);
                format!("raster effects on object {object}: requested {requested:.1} ppi, achieved {achieved:.1} ppi due to the {limit}")
            })
            .chain((!self.blend_sources.is_empty()).then(|| super::BLENDS_LOST.to_string()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Affine;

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

    #[test]
    fn a_mask_definition_keeps_its_decode_losses_under_the_source_id() {
        let mut doc = Document::new(100.0, 100.0);
        let mut source = image(72.0);
        source.id = doc.alloc_id();
        let NodeKind::Image(im) = &mut source.kind else { panic!("an image") };
        (im.width, im.height) = (10, 10);
        doc.images.insert(im.key.clone(), ImageBlob::png(b"\x89PNG\r\n\x1a\n".to_vec()));
        let mut report = FlattenReport::new(Which::All, &doc);
        report.mask_definitions.insert("Mask copy".into());
        report.in_definition(false, "Mask copy", |report| {
            let before = vectorcraft_render::decode_failures();
            super::super::render(
                &mut doc,
                source.clone(),
                craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0),
                1.0,
                vectorcraft_render::RenderOptions { anti_alias: vectorcraft_render::AntiAlias::None, ..Default::default() },
            );
            report.record_lost(&source, before);
            report.record(&doc, &source, &image(36.0));
        });
        assert!(matches!(&report.lost[..], [(id, loss)] if *id == source.id && loss.any()));
        assert!(report.warnings().is_empty());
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

        report.keep_shown(|id, definition| id == object.id && definition.is_none());

        let warnings = report.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains(&format!("object {}:", member.id.0)), "{warnings:?}");
    }

    /// An image for a piece of a shared mask counts for each object that uses the mask, and the mask is
    /// prepared again in a symbol instance.
    #[test]
    fn a_shared_mask_that_loses_a_blend_mode_counts_for_each_object() {
        let mut doc = Document::new(100.0, 100.0);
        let [first, second] = [(); 2].map(|()| Node::group(doc.alloc_id(), vec![]));
        let mask = OpacityMask::new(Node::group(doc.alloc_id(), vec![]), true);
        let piece = Node::group(NodeId(doc.peek_next_id()), vec![]);
        let mut report = FlattenReport::new(Which::All, &doc);

        let start = report.checkpoint();
        report.prepare_mask(&mask, |report| {
            report.record_blend_loss(&doc, &piece, &image(72.0));
            Some(Node::group(NodeId(900), vec![]))
        });
        report.attribute_since(start, &first);
        let start = report.checkpoint();
        report.prepare_mask(&mask, |_| panic!("the mask is shared outside symbol instances"));
        report.attribute_since(start, &second);
        let mut prepared = 0;
        report.in_instance(first.id, |report| {
            for _ in 0..2 {
                report.prepare_mask(&mask, |report| {
                    report.record_blend_loss(&doc, &piece, &image(72.0));
                    prepared += 1;
                    None
                });
            }
        });
        assert_eq!(prepared, 1, "the uses in one instance share the mask");

        report.keep_shown(|id, _| id == second.id);
        assert_eq!(report.warnings(), [super::super::BLENDS_LOST]);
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
