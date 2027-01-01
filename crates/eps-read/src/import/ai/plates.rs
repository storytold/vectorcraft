//! The spot inks of separated images, which name their plates by ink rather than link to a swatch.

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use vectorcraft_doc::separated::{MAX_NAME, Separated};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Document, ImageBlob, Node, NodeKind};

use super::obj;

/// `base` with the number `i`: "base 2". A name that a plate can have still fits one with its number:
/// where the two are longer than [`MAX_NAME`], the name is shortened and ends with a hash of the whole
/// one, so two long names that start alike stay apart.
pub(crate) fn numbered(base: &str, i: usize) -> String {
    let name = format!("{base} {i}");
    if base.len() > MAX_NAME || name.len() <= MAX_NAME {
        return name;
    }
    let end = format!(" {:016x} {i}", obj::hash(base));
    let start = base.floor_char_boundary(MAX_NAME.saturating_sub(end.len()));
    format!("{}{end}", &base[..start])
}

/// `base`, or the first of its [`numbered`] names from 2 that isn't `taken`.
pub(crate) fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|i| numbered(base, i)).find(|name| !taken(name)).unwrap_or_else(|| base.to_string())
}

/// Gives the spot plates of images of `images` other ink names: `names` has an image's key and the
/// new names by those its plates have. A renamed image is under a new key: the result is the new
/// keys by the old, for [`show`]. An image whose plates can't take the names keeps its own.
pub(crate) fn rename<N: Borrow<HashMap<String, String>>>(
    images: &mut BTreeMap<String, ImageBlob>,
    names: impl IntoIterator<Item = (String, N)>,
) -> HashMap<String, String> {
    let renamed: Vec<(String, String, ImageBlob)> = names
        .into_iter()
        .filter_map(|(key, names)| {
            let blob = with_ink_names(images.get(&key)?, names.borrow())?;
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

/// [`show`] for the art of the layers, symbols, graph designs and patterns of `doc`.
// test-lint: allow skipped-brush-art the reader keeps brush art apart, and `follow_names` shows its images
pub(crate) fn show_in(doc: &mut Document, keys: &HashMap<String, String>) {
    if keys.is_empty() {
        return;
    }
    let symbols = doc.symbols.iter_mut().map(|s| &mut s.art);
    let designs = doc.graph_designs.iter_mut().map(|d| &mut d.art);
    let patterns = doc.patterns.iter_mut().flat_map(|p| &mut p.art);
    for n in doc.layers.iter_mut().chain(symbols).chain(designs).chain(patterns) {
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

    /// The number of a long name fits a plate's name with it, the name shortened between characters,
    /// and long names that differ only at the end get different ones. A name no plate can have, and
    /// one that fits with its number, stay whole.
    #[test]
    fn a_numbered_name_fits_a_plate() {
        let (a, b) = (format!("{}a", "é".repeat(127)), format!("{}b", "é".repeat(127)));
        assert_eq!((a.len(), b.len()), (MAX_NAME, MAX_NAME));
        for i in [2, 10, usize::MAX] {
            let (first, second) = (numbered(&a, i), numbered(&b, i));
            assert!(first.len() <= MAX_NAME && first.ends_with(&format!(" {i}")), "{first}");
            assert!(first.starts_with("éé"), "{first}");
            assert_ne!(first, second);
        }
        let second = numbered(&a, 2);
        assert_eq!(free_name(&a, |name| name == a || name == second), numbered(&a, 3));
        assert_eq!(free_name(&a, |_| false), a);
        let (fits, past) = ("x".repeat(MAX_NAME - 2), "x".repeat(MAX_NAME + 1));
        assert_eq!((numbered(&fits, 2), numbered(&past, 2)), (format!("{fits} 2"), format!("{past} 2")));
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

    /// The images of a document follow their new keys on its layers and in its symbols, graph designs
    /// and patterns.
    #[test]
    fn the_images_of_all_the_art_are_shown_under_their_new_keys() {
        use craft_geom::Affine;
        use vectorcraft_doc::{GraphDesign, ImageObject, NodeId, PatternDef, Symbol};

        let art = |id: u64| {
            let xf = Affine::IDENTITY;
            let image = ImageObject { key: "old".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
            Arc::new(Node::new(NodeId(id), NodeKind::Image(Box::new(image))))
        };
        let mut doc = Document::new(10.0, 10.0);
        doc.layers = vec![art(1)];
        doc.symbols = vec![Symbol { name: "Symbol".into(), art: art(2), dynamic: false }];
        doc.graph_designs = vec![GraphDesign { name: "Design".into(), art: art(3) }];
        doc.patterns = vec![PatternDef::new("Pattern", vec![art(4)])];
        show_in(&mut doc, &HashMap::from([("old".to_string(), "new".to_string())]));
        let mut keys = vec![];
        doc.visit_images(|_, image| keys.push(image.key.clone()));
        assert_eq!(keys, ["new"; 4]);
    }
}
