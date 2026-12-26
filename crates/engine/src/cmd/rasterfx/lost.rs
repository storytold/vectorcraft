//! The images that failed to decode while raster effects were drawn as images, and whether the art
//! that a print job or an export writes misses one of them.

use std::collections::HashSet;

use craft_geom::Rect;
use vectorcraft_doc::{Document, ImageBlob, NodeId};
use vectorcraft_render::DecodeFailures;

use super::report::FlattenReport;
use super::{Result, UNDECODED};
use crate::cmd::fileio::HiddenArtwork;
use crate::cmd::fonts::{PrintedImage, exported_art};

/// The images that failed to decode while the raster effects of the document were rendered.
#[derive(Default)]
pub(in crate::cmd) struct LostImages {
    /// Whether any image failed to decode.
    any: bool,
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
    /// writes draw. `hidden` names the hidden objects the file holds. Raster effects are prepared
    /// for the whole document, and the writer finds only the finished pixels. An effect counts where
    /// it paints: the padding around its image holds only the background, with the lost image or
    /// without it. A canceled check adds no note, so the caller has to check for cancellation
    /// afterwards.
    pub fn note_over(&self, doc: &Document, regions: Option<&[Rect]>, hidden: HiddenArtwork, warnings: &mut Vec<String>) {
        if !self.by_object.is_empty() && !warnings.iter().any(|w| w == UNDECODED) && self.missing_over(doc, regions, hidden).unwrap_or(false) {
            warnings.push(UNDECODED.into());
        }
    }

    fn missing_over(&self, doc: &Document, regions: Option<&[Rect]>, hidden: HiddenArtwork) -> Result<bool> {
        let mounted = doc.with_placed_art();
        let written = exported_art(&mounted, regions, hidden);
        // Effects that the preparation leaves alone (a hidden object's, or those SVG draws live)
        // lose nothing, whatever is lost in art the file leaves out.
        if self.written(doc, &written.objects).next().is_none() {
            return Ok(false);
        }
        self.missing_from(doc, &written.images, &written.objects)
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
