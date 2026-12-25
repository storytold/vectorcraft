//! The spot inks of separated images, which name their plates by ink rather than link to a swatch.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use vectorcraft_doc::separated::Separated;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Document, ImageBlob, Node, NodeKind};

/// Gives the spot plates of images of `images` other ink names: `names` has an image's key and the
/// new names by those its plates have. A renamed image is under a new key: the result is the new
/// keys by the old, for [`show`]. An image whose plates can't take the names keeps its own.
pub(crate) fn rename(
    images: &mut BTreeMap<String, ImageBlob>,
    names: impl IntoIterator<Item = (String, HashMap<String, String>)>,
) -> HashMap<String, String> {
    let renamed: Vec<(String, String, ImageBlob)> = names
        .into_iter()
        .filter_map(|(key, names)| {
            let blob = with_ink_names(images.get(&key)?, &names)?;
            Some((key, blob.content_key(), blob))
        })
        .collect();
    // All the old ones go first: one image's new key can be another's old one.
    for (key, ..) in &renamed {
        images.remove(key);
    }
    let mut keys = HashMap::new();
    for (key, new, blob) in renamed {
        images.entry(new.clone()).or_insert(blob);
        keys.insert(key, new);
    }
    keys
}

/// `blob` with its spot plates under the names `names` has for them; `None` when it has no such
/// plate or can't be stored with them.
fn with_ink_names(blob: &ImageBlob, names: &HashMap<String, String>) -> Option<ImageBlob> {
    if names.is_empty() || !blob.spot_plates().iter().any(|(name, _)| names.contains_key(name)) {
        return None;
    }
    let mut image = (*blob.separated()?).clone();
    for plate in image.plates.iter_mut().filter(|p| p.spot()) {
        if let Some(name) = names.get(&plate.name) {
            plate.name.clone_from(name);
        }
    }
    let image = Separated::new(image.width, image.height, image.plates)?;
    // The images of placed PDFs declare no resolution.
    ImageBlob::separated_tiff_clipped(&image, None, &blob.plate_files(), blob.separated_clip().as_ref())
}

/// Makes the images of `n` and what it holds show those that `keys` has for their keys.
pub(crate) fn show(n: &mut Node, keys: &HashMap<String, String>) {
    if keys.is_empty() {
        return;
    }
    let mut shown = false;
    walk_with_masks(n, &mut |n| shown |= matches!(&n.kind, NodeKind::Image(image) if keys.contains_key(&image.key)));
    if shown {
        repoint(n, keys);
    }
}

fn repoint(n: &mut Node, keys: &HashMap<String, String>) {
    if let NodeKind::Image(image) = &mut n.kind
        && let Some(key) = keys.get(&image.key)
    {
        image.key.clone_from(key);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        repoint(Arc::make_mut(&mut mask.art), keys);
    }
    for c in n.children_mut().into_iter().flatten() {
        repoint(Arc::make_mut(c), keys);
    }
}

/// [`show`] for the art of the layers, symbols and patterns of `doc`.
pub(crate) fn show_in(doc: &mut Document, keys: &HashMap<String, String>) {
    if keys.is_empty() {
        return;
    }
    let symbols = doc.symbols.iter_mut().map(|s| &mut s.art);
    let patterns = doc.patterns.iter_mut().flat_map(|p| &mut p.art);
    for n in doc.layers.iter_mut().chain(symbols).chain(patterns) {
        show(Arc::make_mut(n), keys);
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::separated::InkPlate;

    use super::*;

    /// A separated image of one pixel with a plate for each of `inks`.
    fn image(inks: &[&str]) -> ImageBlob {
        let plates = inks.iter().map(|name| InkPlate { name: (*name).into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![100] }).collect();
        ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap()
    }

    fn inks(image: &ImageBlob) -> Vec<String> {
        image.ink_plates().into_iter().map(|(name, _)| name).collect()
    }

    /// Two images whose inks change names with each other both keep their plates, each under the
    /// other's key, and an image keeps its names when two of its inks would have one name.
    #[test]
    fn images_whose_inks_swap_names_are_both_kept() {
        let (first, second, both) = (image(&["Black", "Harbor"]), image(&["Black", "Harbor 2"]), image(&["Harbor", "Harbor 2"]));
        let (a, b, c) = (first.content_key(), second.content_key(), both.content_key());
        let mut images = BTreeMap::from([(a.clone(), first), (b.clone(), second), (c.clone(), both)]);
        let name = |from: &str, to: &str| HashMap::from([(from.to_string(), to.to_string())]);
        let keys = rename(
            &mut images,
            [(a.clone(), name("Harbor", "Harbor 2")), (b.clone(), name("Harbor 2", "Harbor")), (c.clone(), name("Harbor", "Harbor 2"))],
        );
        assert_eq!(keys, HashMap::from([(a.clone(), b.clone()), (b.clone(), a.clone())]));
        assert_eq!(images.len(), 3);
        assert_eq!([inks(&images[&a]), inks(&images[&b]), inks(&images[&c])], [["Black", "Harbor"], ["Black", "Harbor 2"], ["Harbor", "Harbor 2"]]);
    }
}
