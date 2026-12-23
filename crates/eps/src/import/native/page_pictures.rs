//! The pictures of a `.ai` file's page that its linked images show while their files are missing:
//! the editing data keeps a small preview of a linked file, and the page the file's own pixels.

use std::collections::BTreeMap;
use std::io::Cursor;

use vectorcraft_doc::{ImageBlob, ImageObject};

use super::build::{Frame, page_for};
use super::{Affine, Arc, BTreeSet, Document, Node, NodeId, NodeKind, Rect, ai};

/// How far apart (points) the corners of a linked image and of the page's picture of it may be.
const CORNER_REACH: f64 = 0.1;

/// The most pairs of a layer image and a page picture compared: past it the previews stay.
const MAX_PICTURE_PAIRS: usize = 1_000_000;

/// Where three corners of an image are, its pixels' origin first: images with the same ones show
/// their pixels in the same place, the same way round.
type Corners = [craft_geom::Point; 3];

fn corners(im: &ImageObject, to_doc: Affine) -> Corners {
    let xf = to_doc * im.xf * Affine::scale_non_uniform(f64::from(im.width), f64::from(im.height));
    [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)].map(|p| xf * craft_geom::Point::from(p))
}

fn same_place(a: &Corners, b: &Corners) -> bool {
    a.iter().zip(b).all(|(a, b)| a.distance(*b) <= CORNER_REACH)
}

/// Every image under `nodes` that shows and prints, opacity-mask art left out.
fn shown_images<'a>(nodes: &'a [Arc<Node>], out: &mut Vec<(&'a Node, &'a ImageObject)>) {
    for n in nodes.iter().filter(|n| n.visible) {
        match &n.kind {
            NodeKind::Layer { printable: false, .. } => {}
            NodeKind::Image(im) => out.push((&**n, &**im)),
            _ => shown_images(n.children().map_or(&[], Vec::as_slice), out),
        }
    }
}

/// The linked images of `doc` that show a preview take the pixels the page has of them, and stay
/// linked, with those pixels as their preview. An image takes the page's picture that is at its
/// place, or at the other place its data gives (`placed`: a move in the preview's pixels, kept
/// right for the new ones), when there is one such picture with more pixels and no other image of
/// the layers is there. The other images of the same file take it too. Those in `skip` keep their
/// preview, as do images whose picture is in ink amounts, which a preview can't hold. `notes` then
/// says which pictures the linked images show.
pub(super) fn take_page_pictures(
    doc: &mut Document,
    frame: &Frame<'_>,
    placed: &mut [(NodeId, Affine)],
    skip: &BTreeSet<NodeId>,
    notes: &mut Vec<String>,
) {
    let mut found: BTreeMap<String, (String, ImageBlob, (u32, u32))> = BTreeMap::new();
    {
        let mut layers = vec![];
        shown_images(&doc.layers, &mut layers);
        let previews =
            |n: &Node, im: &ImageObject| im.link.is_some() && !skip.contains(&n.id) && doc.images.get(&im.key).is_some_and(ImageBlob::is_proxy);
        if !layers.iter().any(|(n, im)| previews(n, im)) {
            return;
        }
        let moves: BTreeMap<NodeId, Affine> = placed.iter().copied().collect();
        let places: Vec<(Corners, Option<Corners>)> = layers
            .iter()
            .map(|(n, im)| {
                let elsewhere = moves.get(&n.id).map(|shift| corners(&ImageObject { xf: im.xf * *shift, ..(*im).clone() }, Affine::IDENTITY));
                (corners(im, Affine::IDENTITY), elsewhere)
            })
            .collect();
        let areas: Vec<Rect> = frame.pages.iter().map(|(page, _)| *page).collect();
        let mut pictures = vec![];
        shown_images(&frame.page.layers, &mut pictures);
        let pictures: Vec<(&Node, &ImageObject, Corners)> = pictures
            .into_iter()
            .filter_map(|(n, im)| {
                let (_, to_doc) = frame.pages.get(page_for(n.visual_bounds()?, &areas))?;
                Some((n, im, corners(im, *to_doc)))
            })
            .collect();
        if layers.len().saturating_mul(pictures.len()) > MAX_PICTURE_PAIRS {
            return;
        }
        let at = |place: &(Corners, Option<Corners>), c: &Corners| same_place(&place.0, c) || place.1.as_ref().is_some_and(|p| same_place(p, c));
        for ((_, im), place) in layers.iter().zip(&places).filter(|((n, im), _)| previews(n, im)) {
            if found.contains_key(&im.key) {
                continue;
            }
            let mut here = pictures.iter().filter(|(_, _, c)| at(place, c));
            let (Some((picture, shown, c)), None) = (here.next(), here.next()) else { continue };
            if places.iter().filter(|p| at(p, c)).count() != 1 {
                continue;
            }
            let Some(old) = doc.images.get(&im.key).and_then(|b| vectorcraft_doc::header_size(&b.bytes)) else { continue };
            if u64::from(shown.width) * u64::from(shown.height) <= u64::from(old.0) * u64::from(old.1) {
                continue;
            }
            let Some((blob, link)) = picture_blob(frame.page, picture, shown).zip(im.link.as_ref()) else { continue };
            let key = ai::linked_key(&blob, &link.path);
            found.insert(im.key.clone(), (key, blob, (shown.width, shown.height)));
        }
    }
    if found.is_empty() {
        return;
    }
    let mut scales: BTreeMap<NodeId, (f64, f64)> = BTreeMap::new();
    for root in doc.art_roots_mut() {
        show_pictures(root, &found, skip, &mut scales);
    }
    for (id, shift) in placed {
        if let Some((sx, sy)) = scales.get(id) {
            // The same move, in the new pixels.
            let [a, b, c, d, e, f] = shift.as_coeffs();
            *shift = Affine::new([a, b, c, d, e / sx, f / sy]);
        }
    }
    let taken: BTreeSet<String> = found.values().map(|(key, ..)| key.clone()).collect();
    for (key, blob, _) in found.into_values() {
        doc.images.entry(key).or_insert(blob);
    }
    let mut low = false;
    doc.visit_images(|_, im| low |= im.link.is_some() && !taken.contains(&im.key) && doc.images.get(&im.key).is_some_and(ImageBlob::is_proxy));
    if !low {
        notes.retain(|n| n != ai::LINKED_PREVIEWS);
    }
    notes.push(ai::LINKED_PAGE_PICTURES.to_string());
}

/// The linked images of the files `found` names (by the key of their preview) in `node` and
/// everything in it show the page's picture, in the same place. `scales`: the size of each new
/// pixel in the preview's.
fn show_pictures(
    node: &mut Arc<Node>,
    found: &BTreeMap<String, (String, ImageBlob, (u32, u32))>,
    skip: &BTreeSet<NodeId>,
    scales: &mut BTreeMap<NodeId, (f64, f64)>,
) {
    let mut holds = false;
    vectorcraft_doc::swatches::walk_with_masks(node, &mut |n| {
        holds |= matches!(&n.kind, NodeKind::Image(im) if im.link.is_some() && found.contains_key(&im.key));
    });
    if !holds {
        return;
    }
    let n = Arc::make_mut(node);
    let id = n.id;
    if let NodeKind::Image(im) = &mut n.kind
        && im.link.is_some()
        && !skip.contains(&id)
        && let Some((key, _, (w, h))) = found.get(&im.key)
    {
        let scale = (f64::from(im.width) / f64::from(*w), f64::from(im.height) / f64::from(*h));
        im.xf *= Affine::scale_non_uniform(scale.0, scale.1);
        (im.width, im.height) = (*w, *h);
        im.key.clone_from(key);
        scales.insert(id, scale);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        show_pictures(&mut mask.art, found, skip, scales);
    }
    for child in n.children_mut().into_iter().flatten() {
        show_pictures(child, found, skip, scales);
    }
}

/// The page's picture `im` (object `n` of `page`) as a linked image's preview: a PNG or JPEG as
/// the page has it, or a PNG with the page's soft mask of it as its alpha. `None` for a picture
/// that isn't one of them, that a paint colorizes, or whose mask isn't an image over it.
fn picture_blob(page: &Document, n: &Node, im: &ImageObject) -> Option<ImageBlob> {
    use craft_image_codecs::Format;
    let blob = page.images.get(&im.key)?;
    if !matches!(craft_image_codecs::detect(&blob.bytes), Some(Format::Png | Format::Jpeg)) || blob.cmyk().is_some() {
        return None;
    }
    let extras = n.extras();
    if extras.colorize.is_some() {
        return None;
    }
    let (mime, bytes) = match extras.mask.as_deref() {
        None => (blob.mime.clone(), blob.bytes.clone()),
        Some(mask) => {
            let NodeKind::Image(alpha) = &mask.art.kind else { return None };
            if mask.invert || mask.disabled || !same_place(&corners(im, Affine::IDENTITY), &corners(alpha, Affine::IDENTITY)) {
                return None;
            }
            ("image/png".into(), Arc::new(with_alpha(&blob.bytes, &page.images.get(&alpha.key)?.bytes)?))
        }
    };
    Some(ImageBlob { mime, bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() })
}

/// The picture `bytes` as a PNG whose alpha is the grayscale image `mask`, spread over it.
fn with_alpha(bytes: &[u8], mask: &[u8]) -> Option<Vec<u8>> {
    use vectorcraft_doc::{MAX_RASTER_ALLOC, decode::decode_within, resample, source_icc::in_srgb};
    let (img, icc) = decode_within(bytes, MAX_RASTER_ALLOC).ok()??;
    let mut rgba = in_srgb(img, icc.as_deref()).into_rgba8();
    let (mask, _) = decode_within(mask, MAX_RASTER_ALLOC).ok()??;
    let mask = if (mask.width(), mask.height()) == rgba.dimensions() { mask } else { resample::averaged(&mask, rgba.width(), rgba.height()) };
    for (px, a) in rgba.pixels_mut().zip(mask.into_luma8().pixels()) {
        px.0[3] = u8::try_from(u16::from(px.0[3]) * u16::from(a.0[0]) / 255).unwrap_or(u8::MAX);
    }
    let mut png = vec![];
    rgba.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}
