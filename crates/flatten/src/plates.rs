//! The plates that a document's images and their links name.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use vectorcraft_brush::stored_art::StoredArt;
use vectorcraft_doc::cancel::{self, Cancelled};
use vectorcraft_doc::separated::{PlatesStopped, Separated};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, LinkInfo, NodeKind};

/// `d` with the art of its stored brushes set on it ([`vectorcraft_brush::stored_art`]), so that
/// the images and placed documents in that art are visited and found by their ids as stored art;
/// `d` itself when no stored brush's art holds one or the art is set on it already.
pub fn with_brush_art(d: &Document) -> Cow<'_, Document> {
    if !d.mounted_art.is_empty() {
        return Cow::Borrowed(d);
    }
    let mut art = StoredArt::read(d);
    if art.is_empty() {
        return Cow::Borrowed(d);
    }
    let mut d = d.clone();
    art.mount(&mut d);
    Cow::Owned(d)
}

/// Visit image references that are live or can be restored by canceling pattern editing.
pub fn visit_plate_images(d: &Document, mut visit: impl FnMut(&ImageObject)) {
    let artwork = with_brush_art(d);
    artwork.visit_images(|_, image| visit(image));
    for art in d.pattern_edit.iter().filter_map(|edit| edit.original.as_ref()).flat_map(|pattern| &pattern.art) {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |node| {
            if let NodeKind::Image(image) = &node.kind {
                visit(image);
            }
        });
    }
}

pub fn mapped_plate_names(link: &LinkInfo) -> impl Iterator<Item = &str> {
    link.plate_names.iter().filter(|(from, _)| !link.absent_plates.contains(*from)).map(|(_, to)| to.as_str())
}

pub(super) type SpotPlates = Vec<(String, [f32; 4])>;

/// The stored TIFF plates and active link mappings of current and restorable image references.
pub fn document_plate_usage(d: &Document) -> (Vec<SpotPlates>, BTreeSet<String>) {
    let mut keys = BTreeSet::new();
    let mut names = BTreeSet::new();
    visit_plate_images(d, |image| {
        keys.insert(image.key.clone());
        if let Some(link) = &image.link {
            names.extend(mapped_plate_names(link).map(str::to_owned));
        }
    });
    let plates = keys.iter().filter_map(|key| d.images.get(key)).map(ImageBlob::spot_plates).filter(|plates| !plates.is_empty()).collect();
    (plates, names)
}

/// The image of `blob` with its spot plates renamed as `names` says, which has the new name of each old one.
/// `Ok(None)` when no plate has a new name, and an error when the plates can't be read or can't be stored
/// with the new names. A cancel of the current job doesn't stop it.
pub fn rename_image_plates(blob: &ImageBlob, names: &BTreeMap<String, String>) -> std::result::Result<Option<ImageBlob>, &'static str> {
    rename_plates(blob, names, false).map_err(|error| match error {
        RenamePlatesError::Invalid(reason) => reason,
        RenamePlatesError::Cancelled(_) => "image plate renaming was canceled",
    })
}

/// Why an image's renamed plates could not be stored.
#[derive(Debug)]
pub enum RenamePlatesError {
    /// The current job was canceled.
    Cancelled(Cancelled),
    /// The original or renamed plates could not be read or stored.
    Invalid(&'static str),
}

/// What [`rename_image_plates`] gives, or [`RenamePlatesError::Cancelled`] once the current job is canceled.
pub fn rename_image_plates_cancellable(blob: &ImageBlob, names: &BTreeMap<String, String>) -> Result<Option<ImageBlob>, RenamePlatesError> {
    cancel::check().map_err(RenamePlatesError::Cancelled)?;
    rename_plates(blob, names, true)
}

fn rename_plates(blob: &ImageBlob, names: &BTreeMap<String, String>, cancellable: bool) -> Result<Option<ImageBlob>, RenamePlatesError> {
    use RenamePlatesError::{Cancelled as Stopped, Invalid};

    if names.is_empty() || !blob.spot_plates().iter().any(|(name, _)| names.contains_key(name)) {
        return Ok(None);
    }
    let unread = "could not read image plates";
    let plates = if cancellable {
        blob.separated_cancellable().map_err(|error| match error {
            PlatesStopped::Cancelled => Stopped(Cancelled),
            PlatesStopped::TooLarge => Invalid(unread),
        })?
    } else {
        blob.separated()
    };
    let mut separated = plates.as_deref().cloned().ok_or(Invalid(unread))?;
    let equivalents =
        separated.spots().filter_map(|p| Some((names.get(&p.name).unwrap_or(&p.name).clone(), separated.psd_equivalent(&p.name)?))).collect();
    for plate in &mut separated.plates {
        if !vectorcraft_color::cms::PROCESS_PLATES.contains(&plate.name.as_str())
            && let Some(name) = names.get(&plate.name)
        {
            plate.name.clone_from(name);
        }
    }
    let separated = Separated::new(separated.width, separated.height, separated.plates)
        .ok_or(Invalid("image plate names cannot be stored"))?
        .with_psd_equivalents(equivalents);
    let ppi = vectorcraft_import::ppi::resolution(&blob.bytes);
    let clip = blob.separated_clip();
    let mut renamed = if blob.is_psd_separated() {
        let icc = blob.cmyk_icc_profile();
        if cancellable {
            ImageBlob::psd_separated_tiff_cancellable(&separated, ppi, clip.as_ref(), icc.as_deref()).map_err(Stopped)?
        } else {
            ImageBlob::psd_separated_tiff(&separated, ppi, clip.as_ref(), icc.as_deref())
        }
    } else {
        let files = blob.plate_files();
        if cancellable {
            ImageBlob::separated_tiff_cancellable(&separated, ppi, &files, clip.as_ref()).map_err(Stopped)?
        } else {
            ImageBlob::separated_tiff_clipped(&separated, ppi, &files, clip.as_ref())
        }
    }
    .ok_or(Invalid("could not store image plates"))?;
    renamed.proxy = blob.proxy.clone();
    Ok(Some(vectorcraft_import::load::preview_with_dcs_key(renamed)))
}
