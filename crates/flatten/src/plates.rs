//! The plates that a document's images and their links name.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use vectorcraft_brush::stored_art::StoredArt;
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

pub fn rename_image_plates(blob: &ImageBlob, names: &BTreeMap<String, String>) -> std::result::Result<Option<ImageBlob>, &'static str> {
    use vectorcraft_doc::separated::Separated;

    if names.is_empty() || !blob.spot_plates().iter().any(|(name, _)| names.contains_key(name)) {
        return Ok(None);
    }
    let mut separated = blob.separated().map(|ink| (*ink).clone()).ok_or("could not read image plates")?;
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
        .ok_or("image plate names cannot be stored")?
        .with_psd_equivalents(equivalents);
    let ppi = vectorcraft_import::ppi::resolution(&blob.bytes);
    let clip = blob.separated_clip();
    let mut renamed = if blob.is_psd_separated() {
        ImageBlob::psd_separated_tiff(&separated, ppi, clip.as_ref(), blob.cmyk_icc_profile().as_deref())
    } else {
        ImageBlob::separated_tiff_clipped(&separated, ppi, &blob.plate_files(), clip.as_ref())
    }
    .ok_or("could not store image plates")?;
    renamed.proxy = blob.proxy.clone();
    Ok(Some(vectorcraft_import::load::preview_with_dcs_key(renamed)))
}
