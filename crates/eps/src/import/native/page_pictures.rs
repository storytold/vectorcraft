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

/// The most bytes of pixels decoded, over all the pictures of a page, to take them as previews: the
/// linked images whose pictures are past it keep the previews they have.
const MAX_PICTURE_PIXELS: u64 = 1 << 30;

#[cfg(test)]
thread_local! {
    /// In place of [`MAX_PICTURE_PIXELS`] on this thread.
    pub(crate) static PICTURE_PIXELS: std::cell::Cell<u64> = const { std::cell::Cell::new(MAX_PICTURE_PIXELS) };
}

fn max_picture_pixels() -> u64 {
    #[cfg(test)]
    return PICTURE_PIXELS.get();
    #[cfg(not(test))]
    MAX_PICTURE_PIXELS
}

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

/// What the key of a page's picture taken for a linked image ends with.
const PAGE_PICTURE: &str = "-page";

/// The key of a linked image that shows the page's picture of its file, from the `key` its preview
/// would have.
pub fn page_picture_key(key: &str) -> String {
    format!("{key}{PAGE_PICTURE}")
}

/// Is `key`, of a linked image an import just read, that of the page's picture of its file (see
/// [`ai::LINKED_PAGE_PICTURES`]), and not of the preview the editing data keeps?
pub fn is_page_picture(key: &str) -> bool {
    // Without a copy number.
    key.split(' ').next().is_some_and(|key| key.ends_with(PAGE_PICTURE))
}

/// Does an opacity mask of `n`'s own cover it?
fn has_mask(n: &Node) -> bool {
    n.extras().mask.as_deref().is_some_and(|m| !m.disabled)
}

/// Every image under `nodes` that shows and prints, opacity-mask art left out, and whether an
/// opacity mask of a group it is in covers it; `masked` says so of `nodes`.
fn shown_images<'a>(nodes: &'a [Arc<Node>], masked: bool, out: &mut Vec<(&'a Node, &'a ImageObject, bool)>) {
    for n in nodes.iter().filter(|n| n.visible) {
        match &n.kind {
            NodeKind::Layer { printable: false, .. } => {}
            NodeKind::Image(im) => out.push((&**n, &**im, masked)),
            _ => shown_images(n.children().map_or(&[], Vec::as_slice), masked || has_mask(n), out),
        }
    }
}

/// A page's picture taken for a linked image: its key and its size in pixels.
type Taken = (String, (u32, u32));

/// Does the image `im` (object `n`) of `doc` show the preview of a linked file that the page may
/// have a picture of? Those in `skip`, placed documents, keep their preview.
fn shows_preview(doc: &Document, skip: &BTreeSet<NodeId>, n: &Node, im: &ImageObject) -> bool {
    im.link.is_some() && !skip.contains(&n.id) && doc.images.get(&im.key).is_some_and(ImageBlob::is_proxy)
}

/// Does `doc` show a linked image that [`take_page_pictures`] looks for on the page?
pub(super) fn wants_page_pictures(doc: &Document, skip: &BTreeSet<NodeId>) -> bool {
    let mut layers = vec![];
    shown_images(&doc.layers, false, &mut layers);
    layers.iter().any(|(n, im, _)| shows_preview(doc, skip, n, im))
}

/// A picture as a preview, and the key of its content.
type Made = (ImageBlob, String);

/// The pictures of a page as previews. Each is made once, whatever the files it is taken for, and
/// the pixels decoded for all of them stay within [`MAX_PICTURE_PIXELS`].
struct PagePictures<'a> {
    page: &'a Document,
    /// The bytes of pixels that may still be decoded.
    left: u64,
    /// Each picture, by its own key and its mask's.
    made: BTreeMap<(&'a str, Option<&'a str>), Option<Made>>,
    /// Whether each picture has transparent pixels of its own, by its key.
    clear: BTreeMap<&'a str, bool>,
}

impl<'a> PagePictures<'a> {
    fn of(page: &'a Document) -> Self {
        Self { page, left: max_picture_pixels(), made: BTreeMap::new(), clear: BTreeMap::new() }
    }

    /// Takes the pixels of the picture `key`, and of its mask `alpha`, from what may still be
    /// decoded, as large as they decode and at least the four bytes a preview's take: `false` past it.
    fn may_decode(&mut self, key: &str, alpha: Option<&str>) -> bool {
        let decoded = |key: &str| {
            let bytes = &self.page.images.get(key)?.bytes;
            let (w, h, per_pixel) = vectorcraft_doc::decode::decoded_layout(bytes, craft_image_codecs::detect(bytes)?)?;
            Some(u64::from(w).saturating_mul(u64::from(h)).saturating_mul(per_pixel.max(4)))
        };
        let size = decoded(key).and_then(|size| Some(size.saturating_add(alpha.map_or(Some(0), decoded)?)));
        let left = size.and_then(|size| self.left.checked_sub(size));
        self.left = left.unwrap_or(self.left);
        left.is_some()
    }

    /// The picture `key` with the image `alpha` as its alpha ([`picture_blob`]), and the key of its content.
    fn picture(&mut self, key: &'a str, alpha: Option<&'a str>) -> Option<&Made> {
        if !self.made.contains_key(&(key, alpha)) {
            let blob = if alpha.is_none() || self.may_decode(key, alpha) { picture_blob(self.page, key, alpha) } else { None };
            let made = blob.map(|blob| {
                let content = blob.content_key();
                (blob, content)
            });
            self.made.insert((key, alpha), made);
        }
        self.made.get(&(key, alpha))?.as_ref()
    }

    /// Does the picture `key` have transparent pixels of its own, as the PDF import gives one with a
    /// soft mask? Also `true` when they can't be looked at.
    fn has_clear_pixels(&mut self, key: &'a str) -> bool {
        if let Some(clear) = self.clear.get(key) {
            return *clear;
        }
        let jpeg = |b: &ImageBlob| matches!(craft_image_codecs::detect(&b.bytes), Some(craft_image_codecs::Format::Jpeg));
        let clear = match self.page.images.get(key) {
            Some(blob) if jpeg(blob) => false,
            Some(blob) if self.may_decode(key, None) => {
                let img = vectorcraft_doc::decode::decode_within(&blob.bytes, vectorcraft_doc::MAX_RASTER_ALLOC).ok().flatten();
                img.is_none_or(|(img, _)| img.color().has_alpha() && img.into_rgba8().pixels().any(|px| px.0[3] < u8::MAX))
            }
            _ => true,
        };
        self.clear.insert(key, clear);
        clear
    }
}

/// The linked images of `doc` that show a preview take the pixels the page has of them, and stay
/// linked, with those pixels as their preview. An image takes the page's picture that is at its
/// place, or at the other place its data gives (`placed`: a move in the preview's pixels, kept
/// right for the new ones), when there is one such picture with more pixels and no other image of
/// the layers is there. Those in `skip` keep their preview, as do images whose picture is in ink
/// amounts, which a preview can't hold, masked ones whose picture has a soft mask or transparent
/// pixels: they may be the same mask, which would then cover them twice, and ones no mask covers
/// whose picture is in a masked group: its pixels alone don't look as they do on the page. `notes`
/// then says which pictures the linked images show.
pub(super) fn take_page_pictures(
    doc: &mut Document,
    frame: &Frame<'_>,
    placed: &mut [(NodeId, Affine)],
    skip: &BTreeSet<NodeId>,
    notes: &mut Vec<String>,
) {
    let mut found: BTreeMap<NodeId, Taken> = BTreeMap::new();
    let mut blobs: BTreeMap<String, ImageBlob> = BTreeMap::new();
    {
        let mut layers = vec![];
        shown_images(&doc.layers, false, &mut layers);
        let previews = |n: &Node, im: &ImageObject| shows_preview(doc, skip, n, im);
        if !layers.iter().any(|(n, im, _)| previews(n, im)) {
            return;
        }
        let moves: BTreeMap<NodeId, Affine> = placed.iter().copied().collect();
        let places: Vec<(Corners, Option<Corners>)> = layers
            .iter()
            .map(|(n, im, _)| {
                let elsewhere = moves.get(&n.id).map(|shift| corners(&ImageObject { xf: im.xf * *shift, ..(*im).clone() }, Affine::IDENTITY));
                (corners(im, Affine::IDENTITY), elsewhere)
            })
            .collect();
        let areas: Vec<Rect> = frame.pages.iter().map(|(page, _)| *page).collect();
        let mut pictures = vec![];
        shown_images(&frame.page.layers, false, &mut pictures);
        if layers.len().saturating_mul(pictures.len()) > MAX_PICTURE_PAIRS {
            return;
        }
        let at = |place: &(Corners, Option<Corners>), c: &Corners| same_place(&place.0, c) || place.1.as_ref().is_some_and(|p| same_place(p, c));
        // Each picture with whether a group's mask covers it, its place and whether just one image of
        // the layers is there.
        let pictures: Vec<(&Node, &ImageObject, bool, Corners, bool)> = pictures
            .into_iter()
            .filter_map(|(n, im, group_masked)| {
                let (_, to_doc) = frame.pages.get(page_for(n.visual_bounds()?, &areas))?;
                let c = corners(im, *to_doc);
                let alone = places.iter().filter(|p| at(p, &c)).count() == 1;
                Some((n, im, group_masked, c, alone))
            })
            .collect();
        let mut made = PagePictures::of(frame.page);
        // Images of one key are looked for together, in one folder beside the document: those that
        // share a picture but not that folder get keys with copy numbers of their own.
        let mut folders: BTreeMap<String, BTreeMap<&Option<String>, usize>> = BTreeMap::new();
        for ((n, im, group_masked), place) in layers.iter().zip(&places).filter(|((n, im, _), _)| previews(n, im)) {
            let mut here = pictures.iter().filter(|(_, _, _, c, _)| at(place, c));
            let (Some((picture, shown, page_masked, _, true)), None) = (here.next(), here.next()) else { continue };
            let Some(old) = doc.images.get(&im.key).and_then(|b| vectorcraft_doc::header_size(&b.bytes)) else { continue };
            if u64::from(shown.width) * u64::from(shown.height) <= u64::from(old.0) * u64::from(old.1) {
                continue;
            }
            let Some((alpha, link)) = picture_alpha(picture, shown).zip(im.link.as_ref()) else { continue };
            let masked = *group_masked || has_mask(n);
            if (masked && (alpha.is_some() || made.has_clear_pixels(&shown.key))) || (!masked && *page_masked) {
                continue;
            }
            let Some((blob, content)) = made.picture(&shown.key, alpha) else { continue };
            let key = page_picture_key(&ai::linked_content_key(content, &link.path));
            let numbers = folders.entry(key.clone()).or_default();
            let next = numbers.len() + 1;
            let number = *numbers.entry(&link.relative).or_insert(next);
            let key = if number == 1 { key } else { format!("{key} {number}") };
            blobs.entry(key.clone()).or_insert_with(|| blob.clone());
            found.insert(n.id, (key, (shown.width, shown.height)));
        }
    }
    if found.is_empty() {
        return;
    }
    let mut scales: BTreeMap<NodeId, (f64, f64)> = BTreeMap::new();
    for layer in &mut doc.layers {
        show_pictures(layer, &found, &mut scales);
    }
    for (id, shift) in placed {
        if let Some((sx, sy)) = scales.get(id) {
            // The same move, in the new pixels.
            let [a, b, c, d, e, f] = shift.as_coeffs();
            *shift = Affine::new([a, b, c, d, e / sx, f / sy]);
        }
    }
    doc.images.extend(blobs);
    let mut low = false;
    doc.visit_images(|_, im| low |= im.link.is_some() && !is_page_picture(&im.key) && doc.images.get(&im.key).is_some_and(ImageBlob::is_proxy));
    if !low {
        notes.retain(|n| n != ai::LINKED_PREVIEWS);
    }
    notes.push(ai::LINKED_PAGE_PICTURES.to_string());
}

/// The images of `node` and everything in it that `found` names show the page's picture, in the
/// same place. `scales`: the size of each new pixel in the preview's.
fn show_pictures(node: &mut Arc<Node>, found: &BTreeMap<NodeId, Taken>, scales: &mut BTreeMap<NodeId, (f64, f64)>) {
    let mut holds = false;
    node.walk(&mut |n| holds |= found.contains_key(&n.id));
    if !holds {
        return;
    }
    let n = Arc::make_mut(node);
    let id = n.id;
    if let NodeKind::Image(im) = &mut n.kind
        && let Some((key, (w, h))) = found.get(&id)
    {
        let scale = (f64::from(im.width) / f64::from(*w), f64::from(im.height) / f64::from(*h));
        im.xf *= Affine::scale_non_uniform(scale.0, scale.1);
        (im.width, im.height) = (*w, *h);
        im.key.clone_from(key);
        scales.insert(id, scale);
    }
    for child in n.children_mut().into_iter().flatten() {
        show_pictures(child, found, scales);
    }
}

/// The key of the image that is the soft mask of the page's picture `im` (object `n`), if it has
/// one. `None` for a picture that a paint colorizes, or whose mask isn't an image over it that
/// shows whole: with an opacity mask or an opacity of its own, its pixels aren't the mask.
fn picture_alpha<'a>(n: &'a Node, im: &ImageObject) -> Option<Option<&'a str>> {
    let extras = n.extras();
    if extras.colorize.is_some() {
        return None;
    }
    let Some(mask) = extras.mask.as_deref() else { return Some(None) };
    let NodeKind::Image(alpha) = &mask.art.kind else { return None };
    let whole = mask.clip && !has_mask(&mask.art) && mask.art.opacity >= 1.0;
    let over = whole && !mask.invert && !mask.disabled && same_place(&corners(im, Affine::IDENTITY), &corners(alpha, Affine::IDENTITY));
    over.then_some(Some(&alpha.key))
}

/// The picture `key` of `page` as a linked image's preview: a PNG or JPEG as the page has it, or a
/// PNG with the image `alpha` as its alpha. `None` for a picture that isn't one of them.
fn picture_blob(page: &Document, key: &str, alpha: Option<&str>) -> Option<ImageBlob> {
    use craft_image_codecs::Format;
    let blob = page.images.get(key)?;
    if !matches!(craft_image_codecs::detect(&blob.bytes), Some(Format::Png | Format::Jpeg)) || blob.cmyk().is_some() {
        return None;
    }
    let (mime, bytes) = match alpha {
        None => (blob.mime.clone(), blob.bytes.clone()),
        Some(alpha) => ("image/png".into(), Arc::new(with_alpha(&blob.bytes, &page.images.get(alpha)?.bytes)?)),
    };
    Some(ImageBlob { mime, bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() })
}

/// The share `b` of `a`, both of 255.
fn share(a: u8, b: u8) -> u8 {
    u8::try_from(u16::from(a) * u16::from(b) / 255).unwrap_or(u8::MAX)
}

/// The picture `bytes` as a PNG whose alpha is the image `mask`, spread over it: how light its
/// pixels are, and how opaque. The PDF import gives a mask of shapes' alpha as white pixels whose
/// alpha is the mask.
fn with_alpha(bytes: &[u8], mask: &[u8]) -> Option<Vec<u8>> {
    use vectorcraft_doc::{MAX_RASTER_ALLOC, decode::decode_within, resample, source_icc::in_srgb};
    let (img, icc) = decode_within(bytes, MAX_RASTER_ALLOC).ok()??;
    let mut rgba = in_srgb(img, icc.as_deref()).into_rgba8();
    let (mask, _) = decode_within(mask, MAX_RASTER_ALLOC).ok()??;
    let mask = if mask.color().has_alpha() {
        let mask = mask.into_luma_alpha8();
        let cover = |x, y| {
            let [light, alpha] = mask.get_pixel(x, y).0;
            image::Luma([share(light, alpha)])
        };
        image::DynamicImage::ImageLuma8(image::GrayImage::from_fn(mask.width(), mask.height(), cover))
    } else {
        mask
    };
    let mask = if (mask.width(), mask.height()) == rgba.dimensions() { mask } else { resample::averaged(&mask, rgba.width(), rgba.height()) };
    for (px, a) in rgba.pixels_mut().zip(mask.into_luma8().pixels()) {
        px.0[3] = share(px.0[3], a.0[0]);
    }
    let mut png = vec![];
    rgba.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}
