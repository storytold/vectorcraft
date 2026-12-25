//! The PDF export warnings for raster effects whose images the 64 million pixel cap rendered below
//! the document's raster effects resolution, one per object of the document.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use craft_image_codecs::PngCompression;
use vectorcraft_doc::{Document, ImageBlob, Node, NodeId, NodeKind};
use vectorcraft_render::DecodeFailures;

use super::{ShadowCache, Which};

/// The warning for [`FlattenReport::unsized_symbols`].
const UNSIZED_SYMBOLS: &str =
    "the document has too many different sizes of symbols with raster effects: some of the effects are scaled with their instances";

pub(super) struct FlattenReport {
    pub which: Which,
    /// Whether the writer clips art to the cells of 9-slice guides it crosses. One that can't places
    /// it in the cell of its center.
    pub clips: bool,
    /// Whether images in the art of a symbol are made at the size of the symbol's art, for lack of
    /// room for art at the size of every instance.
    pub unsized_symbols: bool,
    pub png_compression: PngCompression,
    pub shadow_cache: Option<ShadowCache>,
    requested_ppi: f64,
    reductions: Vec<Reduction>,
    /// The images that failed to decode in the raster effects of each object that lost any.
    pub lost: Vec<(NodeId, DecodeFailures)>,
    /// The images that staging makes for later effects to draw.
    pub staged_images: Vec<ImageBlob>,
    /// Ids from here on are the flattening's own (split appearance items, groups under shadows).
    first_new_id: u64,
    pub svg_previews: Option<SvgPreviews>,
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

struct Reduction {
    id: NodeId,
    name: Option<String>,
    achieved_ppi: f64,
}

impl FlattenReport {
    pub fn new(which: Which, doc: &Document) -> Self {
        Self {
            which,
            clips: true,
            unsized_symbols: false,
            png_compression: PngCompression::default(),
            shadow_cache: None,
            requested_ppi: super::effects_scale(doc) * 72.0,
            reductions: vec![],
            lost: vec![],
            staged_images: vec![],
            first_new_id: doc.peek_next_id(),
            svg_previews: None,
        }
    }

    pub fn track_svg_previews(&mut self, doc: &Document) {
        if doc.images.values().any(vectorcraft_doc::ImageBlob::is_proxy) || doc.has_placed() {
            self.svg_previews = Some(Default::default());
        }
    }

    pub fn record_svg_previews(&mut self, doc: &Document, source: &Node, images: &[Node]) {
        let Some(report) = &mut self.svg_previews else { return };
        let (fallbacks, inputs) = super::super::fonts::rasterized_fallbacks(doc, source);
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

    /// Note `image` (made for the raster effects of `original`) when the cap lowered its resolution:
    /// an image, or a group of images of one resolution.
    pub fn record(&mut self, original: &Node, image: &Node) {
        if let NodeKind::Group { children, clip: false } = &image.kind {
            if let Some(first) = children.first() {
                self.record(original, first);
            }
        } else if let NodeKind::Image(image) = &image.kind {
            let [pixel_size, ..] = image.xf.as_coeffs();
            let achieved_ppi = 72.0 / pixel_size;
            if achieved_ppi + 1e-6 < self.requested_ppi {
                self.reductions.push(Reduction { id: original.id, name: original.name.clone(), achieved_ppi });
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

    /// How many reductions and objects with lost images are recorded.
    pub fn checkpoint(&self) -> (usize, usize) {
        (self.reductions.len(), self.lost.len())
    }

    /// Give the reductions and lost images recorded since `checkpoint` on pieces the flattening
    /// made to `original`, a document object (the innermost one, as the walk returns from it).
    pub fn attribute_since(&mut self, (reductions, lost): (usize, usize), original: &Node) {
        let first_new_id = self.first_new_id;
        if original.id.0 >= first_new_id {
            return;
        }
        for reduction in self.reductions.iter_mut().skip(reductions) {
            if reduction.id.0 >= first_new_id {
                reduction.id = original.id;
                reduction.name.clone_from(&original.name);
            }
        }
        for (id, _) in self.lost.iter_mut().skip(lost).filter(|(id, _)| id.0 >= first_new_id) {
            *id = original.id;
        }
    }

    pub fn warnings(self) -> Vec<String> {
        let mut lowest: Vec<Reduction> = vec![];
        for reduction in self.reductions {
            if let Some(existing) = lowest.iter_mut().find(|r| r.id == reduction.id) {
                existing.achieved_ppi = existing.achieved_ppi.min(reduction.achieved_ppi);
            } else {
                lowest.push(reduction);
            }
        }
        let unsized_symbols = self.unsized_symbols.then(|| UNSIZED_SYMBOLS.to_owned());
        lowest
            .into_iter()
            .map(|r| {
                // The id and the name are one value of the message, so a catalog can match it.
                let object = match r.name {
                    Some(name) => format!("{} ({name})", r.id.0),
                    None => r.id.0.to_string(),
                };
                let (requested, achieved) = (self.requested_ppi, r.achieved_ppi);
                format!("raster effects on object {object}: requested {requested:.1} ppi, achieved {achieved:.1} ppi due to the 64 million pixel cap")
            })
            .chain(unsized_symbols)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Affine;
    use vectorcraft_doc::ImageObject;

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
    fn lowest_resolution_is_reported_when_multiple_images_belong_to_one_object() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 2400.0;
        let original = &doc.layers[0];
        let mut report = FlattenReport::new(Which::All, &doc);

        for ppi in [1800.0, 1200.0, 1500.0] {
            report.record(original, &image(ppi));
        }

        let warnings = report.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("achieved 1200.0 ppi"), "{:?}", warnings);
    }

    #[test]
    fn parent_identity_is_reported_when_generated_pieces_are_attributed() {
        let doc = Document::new(100.0, 100.0);
        let original = &doc.layers[0];
        let generated = Node::group(NodeId(998), vec![]);
        let mut report = FlattenReport::new(Which::All, &doc);

        report.record(&generated, &image(36.0));
        report.attribute_since((0, 0), original);

        let warnings = report.warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(&format!("object {}", original.id.0)), "{:?}", warnings);
    }

    #[test]
    fn a_warning_names_the_object_by_its_id_and_its_name() {
        let mut doc = Document::new(100.0, 100.0);
        doc.raster_effects_ppi = 300.0;
        let mut named = Node::group(NodeId(7), vec![]);
        named.name = Some("Logo".into());
        let unnamed = Node::group(NodeId(8), vec![]);
        let mut report = FlattenReport::new(Which::All, &doc);
        report.record(&named, &image(72.0));
        report.record(&unnamed, &image(150.0));
        assert_eq!(
            report.warnings(),
            [
                "raster effects on object 7 (Logo): requested 300.0 ppi, achieved 72.0 ppi due to the 64 million pixel cap",
                "raster effects on object 8: requested 300.0 ppi, achieved 150.0 ppi due to the 64 million pixel cap",
            ]
        );
    }
}
