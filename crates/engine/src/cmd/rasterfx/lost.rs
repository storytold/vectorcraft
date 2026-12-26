//! The images that raster effects were drawn as images without, as they failed to decode or the
//! document doesn't hold their pixels, and whether the art that a print job or an export writes
//! misses one of them.

use std::collections::HashSet;

use craft_geom::Rect;
use vectorcraft_doc::{Document, ImageBlob, NodeId};
use vectorcraft_render::DecodeFailures;

use super::report::FlattenReport;
use super::{Result, UNDECODED, Which, imaged};
use crate::cmd::fileio::HiddenArtwork;
use crate::cmd::fonts::{PrintedImage, exported_art};

/// The images left out while the raster effects of the document were rendered: those that
/// [`vectorcraft_render::decode_failures`] counts.
#[derive(Default)]
pub(in crate::cmd) struct LostImages {
    /// Whether any image was left out.
    any: bool,
    /// Which raster effects were drawn as images. `None` when none were.
    which: Option<Which>,
    /// Those of each object that lost any. A piece the flattening makes is listed as the innermost
    /// object of the document around it.
    by_object: Vec<(NodeId, DecodeFailures)>,
    /// The images that staging makes for later effects to draw.
    staged_images: Vec<ImageBlob>,
}

impl LostImages {
    /// The losses that `report` holds, of effects drawn since [`vectorcraft_render::decode_failures`]
    /// was `before`.
    pub(super) fn take(report: &mut FlattenReport, before: u64) -> Self {
        Self {
            any: vectorcraft_render::decode_failures() > before,
            which: Some(report.which),
            by_object: std::mem::take(&mut report.lost),
            staged_images: std::mem::take(&mut report.staged_images),
        }
    }

    /// Whether the raster effects of written art miss an image: one of `images` (the pixels that
    /// `art` writes) that raster effects draw cannot be decoded, or an effect of one of the written
    /// `objects` had no room to decode an image as [`Self::no_room`] describes.
    pub fn missing_from(&self, art: &Document, images: &[PrintedImage], objects: &HashSet<NodeId>) -> Result<bool> {
        Ok(self.no_room(art, images, objects) || (self.any && any_undecodable(images.iter().filter(|image| image.in_effect))?))
    }

    /// Whether a raster effect had no room to decode an image that prints, one that staging makes
    /// for later effects, or one outside `art`'s images. Count losses of objects that print and
    /// pieces that the flattening cannot attribute to an object of `art`.
    fn no_room(&self, art: &Document, images: &[PrintedImage], objects: &HashSet<NodeId>) -> bool {
        // An object that lost only unreadable images doesn't need the search through the images.
        let mut no_room = self.written(art, objects).filter(|lost| lost.any_no_room());
        no_room.any(|lost| {
            images.iter().any(|image| image.in_effect && lost.no_room_for(&image.blob))
                || self.staged_images.iter().any(|blob| lost.no_room_for(blob))
                || lost.no_room_outside(art.images.values())
        })
    }

    /// The losses of `objects`, and those of pieces that belong to no object of `art`.
    fn written<'a>(&'a self, art: &Document, objects: &'a HashSet<NodeId>) -> impl Iterator<Item = &'a DecodeFailures> {
        let first_new_id = art.peek_next_id();
        self.by_object.iter().filter(move |(id, _)| objects.contains(id) || id.0 >= first_new_id).map(|(_, lost)| lost)
    }

    /// Add the undecoded image note to `warnings`, once, when an export of `doc` over `regions`
    /// (document space; `None`: all of it) misses an image that the raster effects of the art it
    /// writes draw: one as [`Self::missing_from`] describes, or one whose pixels `doc` doesn't
    /// hold. `hidden` names the hidden objects the file holds. With `omit_masks`, for a file without
    /// opacity masks, only those inside an object drawn as an image count. Raster effects are
    /// prepared for the whole document, and the writer finds only the finished pixels. A canceled
    /// check adds no note, so the caller has to check for cancellation afterwards.
    pub fn note_over(&self, doc: &Document, regions: Option<&[Rect]>, hidden: HiddenArtwork, omit_masks: bool, warnings: &mut Vec<String>) {
        if !self.by_object.is_empty()
            && !warnings.iter().any(|w| w == UNDECODED)
            && self.missing_over(doc, regions, hidden, omit_masks).unwrap_or(false)
        {
            warnings.push(UNDECODED.into());
        }
    }

    fn missing_over(&self, doc: &Document, regions: Option<&[Rect]>, hidden: HiddenArtwork, omit_masks: bool) -> Result<bool> {
        let Some(which) = self.which else { return Ok(false) };
        let mounted = doc.with_placed_art();
        let written = exported_art(&mounted, regions, hidden, omit_masks, &|n| imaged(n, which));
        // Effects that the preparation leaves alone (a hidden object's, or those SVG draws live)
        // lose nothing, whatever is lost in art the file leaves out.
        if self.written(doc, &written.objects).next().is_none() {
            return Ok(false);
        }
        Ok(written.missing_in_effect || self.missing_from(doc, &written.images, &written.objects)?)
    }
}

/// Whether one of `images` can't be decoded, so the art it belongs to is written without it.
pub(in crate::cmd) fn any_undecodable<'a>(images: impl IntoIterator<Item = &'a PrintedImage>) -> Result<bool> {
    for image in images {
        vectorcraft_doc::cancel::check()?;
        if !vectorcraft_render::image_decodable(&image.blob) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use craft_geom::Affine;
    use vectorcraft_doc::{Appearance, Effect, ImageObject, LinkInfo, Node, NodeKind, OpacityMask};

    use super::*;

    /// An SVG draws a blur itself and names the linked file of the image under it, so a loss in a
    /// piece of another object doesn't put the note on an export of that image. A PDF draws the
    /// blur into an image, which misses the pixels.
    #[test]
    fn an_image_under_an_effect_the_file_draws_itself_is_not_noted() {
        let mut doc = Document::new(100.0, 100.0);
        let image = ImageObject {
            key: "none".into(),
            width: 20,
            height: 10,
            xf: Affine::translate((10.0, 10.0)),
            link: Some(LinkInfo::new("/nowhere/art.png")),
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
        n.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: serde_json::json!({"radius": 2}), visible: true });
        doc.insert(Some(doc.layers[0].id), 0, n).unwrap();
        let piece = NodeId(doc.peek_next_id());
        for (which, count) in [(Which::Pixel { cmyk: false, filters: true }, 0), (Which::All, 1)] {
            let lost = LostImages { any: true, which: Some(which), by_object: vec![(piece, DecodeFailures::default())], staged_images: vec![] };
            let mut warnings = vec![];
            lost.note_over(&doc, None, HiddenArtwork::Omitted, false, &mut warnings);
            assert_eq!(warnings.len(), count, "{warnings:?}");
        }
    }

    #[test]
    fn a_missing_image_under_a_raster_effect_in_an_omitted_mask_is_not_noted() {
        let mut doc = Document::new(100.0, 100.0);
        let image = ImageObject {
            key: "none".into(),
            width: 20,
            height: 10,
            xf: Affine::translate((10.0, 10.0)),
            link: Some(LinkInfo::new("/nowhere/art.png")),
            placement: Default::default(),
            pixels: None,
        };
        let mut mask = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
        mask.appearance.effects.push(Effect { id: "blur.radial".into(), params: serde_json::json!({"amount": 4}), visible: true });
        let shape = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 20.0));
        let masked = Node::path(doc.alloc_id(), shape, Appearance::default_art()).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        doc.insert(Some(doc.layers[0].id), 0, masked).unwrap();

        let piece = NodeId(doc.peek_next_id());
        for (which, omit_masks, expected) in [
            (Which::Pixel { cmyk: false, filters: false }, true, vec![]),
            (Which::Pixel { cmyk: false, filters: true }, false, vec![UNDECODED]),
            (Which::All, true, vec![]),
            (Which::All, false, vec![UNDECODED]),
        ] {
            let lost = LostImages { any: true, which: Some(which), by_object: vec![(piece, DecodeFailures::default())], staged_images: vec![] };
            let mut warnings = vec![];
            lost.note_over(&doc, None, HiddenArtwork::Omitted, omit_masks, &mut warnings);
            assert_eq!(warnings, expected);
        }
    }
}
