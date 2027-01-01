//! The pictures of a `.ai` file's page that its linked images show while their files are missing:
//! the editing data keeps a small preview of a linked file, or none, and the page the file's own pixels.

use std::collections::BTreeMap;
use std::io::Cursor;

use vectorcraft_doc::{ImageBlob, ImageObject, LinkInfo};

use super::build::{Frame, page_for};
use super::compare::{non_printing_in, on_page};
use super::{Affine, Arc, BTreeSet, Document, Node, NodeId, NodeKind, Rect, ai};

/// How far apart (points) the corners of a linked image and of the page's picture of it may be.
const CORNER_REACH: f64 = 0.1;

/// The most pairs of a layer image and a page picture compared in one pass. Past it the previews
/// stay, and files without one come in as the page's art.
const MAX_PICTURE_PAIRS: usize = 1_000_000;

/// The most bytes of pixels decoded, over all the pictures of a page, to take them as previews: the
/// linked images whose pictures are past it keep the previews they have.
const MAX_PICTURE_PIXELS: u64 = 1 << 30;

#[cfg(test)]
thread_local! {
    /// In place of [`MAX_PICTURE_PIXELS`] on this thread.
    pub(crate) static PICTURE_PIXELS: std::cell::Cell<u64> = const { std::cell::Cell::new(MAX_PICTURE_PIXELS) };
    /// In place of [`MAX_PICTURE_PAIRS`] on this thread.
    pub(crate) static PICTURE_PAIRS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_PICTURE_PAIRS) };
}

fn max_picture_pixels() -> u64 {
    #[cfg(test)]
    return PICTURE_PIXELS.get();
    #[cfg(not(test))]
    MAX_PICTURE_PIXELS
}

fn max_picture_pairs() -> usize {
    #[cfg(test)]
    return PICTURE_PAIRS.get();
    #[cfg(not(test))]
    MAX_PICTURE_PAIRS
}

/// Where three corners of an image are, its pixels' origin first: images with the same ones show
/// their pixels in the same place, the same way round.
type Corners = [craft_geom::Point; 3];

/// The corners of an image whose pixels `place` takes from a square of side 1, their first row along its top.
fn corners_at(place: Affine) -> Corners {
    [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)].map(|p| place * craft_geom::Point::from(p))
}

fn corners(im: &ImageObject, to_doc: Affine) -> Corners {
    corners_at(to_doc * im.xf * Affine::scale_non_uniform(f64::from(im.width), f64::from(im.height)))
}

fn same_place(a: &Corners, b: &Corners) -> bool {
    a.iter().zip(b).all(|(a, b)| a.distance(*b) <= CORNER_REACH)
}

/// Where an image of the layers can be.
struct Places {
    at: Corners,
    /// The other place that its data gives.
    elsewhere: Option<Corners>,
    /// See [`ShownImage::clear`].
    clear: bool,
}

/// Is the page's `picture` where the image at `places` can be? A fully transparent picture is so only for a fully transparent
/// image, and any other picture only for any other image.
fn is_at(places: &Places, picture: &PagePicture<'_>) -> bool {
    places.clear == picture.clear
        && (same_place(&places.at, &picture.corners) || places.elsewhere.as_ref().is_some_and(|p| same_place(p, &picture.corners)))
}

/// Where the images `layers` can be. Those in `placed` have another place, that move away in their pixels.
fn places_of(layers: &[ShownImage<'_>], placed: &[(NodeId, Affine)]) -> Vec<Places> {
    let moves: BTreeMap<NodeId, Affine> = placed.iter().copied().collect();
    layers
        .iter()
        .map(|ShownImage { node, image, clear, .. }| {
            let elsewhere = moves.get(&node.id).map(|shift| corners(&ImageObject { xf: image.xf * *shift, ..(**image).clone() }, Affine::IDENTITY));
            Places { at: corners(image, Affine::IDENTITY), elsewhere, clear: *clear }
        })
        .collect()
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

/// An image that shows, in layers that the page draws.
struct ShownImage<'a> {
    node: &'a Node,
    image: &'a ImageObject,
    /// An opacity mask of a group it is in covers it.
    masked: bool,
    /// It is fully transparent, or in a fully transparent group or layer.
    clear: bool,
}

/// What the groups and layers around an image do to it.
#[derive(Clone, Copy, Default)]
struct AroundImages {
    /// See [`ShownImage::masked`].
    masked: bool,
    /// See [`ShownImage::clear`].
    clear: bool,
    /// As [`on_page`] takes it.
    non_printing: bool,
}

/// Every image under `nodes` that shows, in layers that the page draws ([`on_page`], with `non_printing`). Opacity-mask art is
/// left out.
fn shown_images(nodes: &[Arc<Node>], non_printing: bool) -> Vec<ShownImage<'_>> {
    let mut shown = vec![];
    collect_shown_images(nodes, AroundImages { non_printing, ..AroundImages::default() }, &mut shown);
    shown
}

/// Puts the images of [`shown_images`] in `out`, with `around` what is around `nodes`.
fn collect_shown_images<'a>(nodes: &'a [Arc<Node>], around: AroundImages, out: &mut Vec<ShownImage<'a>>) {
    for node in nodes.iter().filter(|n| n.visible && on_page(n, around.non_printing)) {
        let clear = around.clear || node.opacity <= 0.0;
        if let NodeKind::Image(image) = &node.kind {
            out.push(ShownImage { node, image, masked: around.masked, clear });
        } else if let Some(children) = node.children() {
            let around = AroundImages { masked: around.masked || has_mask(node), clear, non_printing: non_printing_in(node, around.non_printing) };
            collect_shown_images(children, around, out);
        }
    }
}

/// A picture that the page shows.
struct PagePicture<'a> {
    node: &'a Node,
    image: &'a ImageObject,
    /// See [`ShownImage::masked`].
    masked: bool,
    /// See [`ShownImage::clear`].
    clear: bool,
    /// Where it is in the layers' document.
    corners: Corners,
}

impl<'a> PagePicture<'a> {
    /// The key of the picture's soft mask, if it has one. `None` when [`TakenPictures::take`] can't take the picture for an
    /// image that is `masked` or not, as far as that shows without decoding pixels.
    fn usable_alpha(&self, page: &Document, masked: bool) -> Option<Option<&'a str>> {
        use craft_image_codecs::Format;
        let alpha = picture_alpha(self.node, self.image)?;
        if (masked && alpha.is_some()) || (!masked && self.masked) {
            return None;
        }
        let blob = page.images.get(&self.image.key)?;
        let usable = matches!(craft_image_codecs::detect(&blob.bytes), Some(Format::Png | Format::Jpeg)) && !blob.is_cmyk();
        usable.then_some(alpha)
    }
}

/// The pictures that the page shows, to compare with `images` images of the layers. `None` when those are too many pairs.
fn pictures_on<'a>(frame: &Frame<'a>, images: usize) -> Option<Vec<PagePicture<'a>>> {
    let shown = shown_images(&frame.page.layers, frame.non_printing);
    if images.saturating_mul(shown.len()) > max_picture_pairs() {
        return None;
    }
    let areas: Vec<Rect> = frame.pages.iter().map(|(page, _)| *page).collect();
    let pictures = shown.into_iter().filter_map(|ShownImage { node, image, masked, clear }| {
        let (_, to_doc) = frame.pages.get(page_for(node.visual_bounds()?, &areas))?;
        Some(PagePicture { node, image, masked, clear, corners: corners(image, *to_doc) })
    });
    Some(pictures.collect())
}

/// For each of `pictures`, is just one image of the layers, which can be at `places`, where it is?
fn with_one_image(pictures: &[PagePicture<'_>], places: &[Places]) -> Vec<bool> {
    pictures.iter().map(|p| places.iter().filter(|places| is_at(places, p)).count() == 1).collect()
}

/// A page's picture taken for a linked image: the image's key, its size in pixels, and the picture as its preview.
struct Taken {
    key: String,
    size: (u32, u32),
    blob: ImageBlob,
}

/// Does the image `im` (object `n`) of `doc` show the preview of a linked file that the page may
/// have a picture of? Those in `skip`, placed documents, keep their preview.
fn shows_preview(doc: &Document, skip: &BTreeSet<NodeId>, n: &Node, im: &ImageObject) -> bool {
    im.link.is_some() && !skip.contains(&n.id) && doc.images.get(&im.key).is_some_and(ImageBlob::is_proxy)
}

/// Does `doc` show a linked image that [`take_page_pictures`] looks for on the page?
pub(super) fn wants_page_pictures(doc: &Document, skip: &BTreeSet<NodeId>) -> bool {
    shown_images(&doc.layers, false).iter().any(|im| shows_preview(doc, skip, im.node, im.image))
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

/// The pictures of a page with what the linked images that show them are named by: one for the files with a preview
/// ([`take_page_pictures`]) and those without ([`link_page_pictures`]), which share its limit.
#[derive(Default)]
pub(super) struct TakenPictures<'a> {
    /// `None` until a picture is looked at.
    pictures: Option<PagePictures<'a>>,
    /// Images of one key are looked for together, in one folder beside the document: those that
    /// share a picture but not that folder get keys with copy numbers of their own.
    folders: BTreeMap<String, BTreeMap<Option<String>, usize>>,
}

impl<'a> TakenPictures<'a> {
    /// `picture` of `page` for an image linked to `link`, which an opacity mask covers on the layers when it is `masked`.
    /// `None` for a picture in ink amounts, which a preview can't hold, and for one that a paint colorizes. Also for a masked
    /// image whose picture has a soft mask or transparent pixels: they may be the same mask, which would then cover it twice.
    /// And for an image that no mask covers, whose picture is in a masked group: its pixels alone don't look as they do on
    /// the page.
    fn take(&mut self, page: &'a Document, picture: &PagePicture<'a>, link: &LinkInfo, masked: bool) -> Option<Taken> {
        let alpha = picture.usable_alpha(page, masked)?;
        let pictures = self.pictures.get_or_insert_with(|| PagePictures::of(page));
        if masked && pictures.has_clear_pixels(&picture.image.key) {
            return None;
        }
        let (blob, content) = pictures.picture(&picture.image.key, alpha)?;
        let key = page_picture_key(&ai::linked_content_key(content, &link.path));
        let numbers = self.folders.entry(key.clone()).or_default();
        let next = numbers.len() + 1;
        let number = *numbers.entry(link.relative.clone()).or_insert(next);
        let key = if number == 1 { key } else { format!("{key} {number}") };
        Some(Taken { key, size: (picture.image.width, picture.image.height), blob: blob.clone() })
    }
}

/// Where the box of a placed file is.
#[derive(Clone, Copy, Default)]
struct FileBox {
    /// The object that it is or is in, when nothing but placed files is unread there.
    object: Option<NodeId>,
    /// An opacity mask covers it.
    masked: bool,
    /// It is in a fully transparent group or layer.
    clear: bool,
}

/// Puts in `found` where each of the boxes `files` in `nodes` is, with its object one of `marked`. `around` is the same for
/// `nodes`.
fn objects_of(nodes: &[Arc<Node>], (files, marked): (&BTreeSet<NodeId>, &BTreeSet<NodeId>), around: FileBox, found: &mut BTreeMap<NodeId, FileBox>) {
    for n in nodes {
        let here = FileBox {
            object: marked.get(&n.id).copied().or(around.object),
            masked: around.masked || has_mask(n),
            clear: around.clear || n.opacity <= 0.0,
        };
        if files.contains(&n.id) {
            found.insert(n.id, here);
        }
        objects_of(n.children().map_or(&[], Vec::as_slice), (files, marked), here, found);
    }
}

/// The marks of what isn't read ([`ai::Structure::unread`]), and the other bounds of its boxes
/// ([`ai::Structure::unread_elsewhere`]).
type UnreadArt<'m> = (&'m mut Vec<(NodeId, Vec<String>)>, &'m mut Vec<(NodeId, Rect)>);

/// The placed files `links` ([`ai::Structure::unread_links`]), whose boxes are in `doc`, become linked images that show the
/// page's pictures of them. A file takes the page's picture that is at either of its places ([`is_at`]), when there is one
/// such picture, no other image of the layers can have it and it can be taken ([`TakenPictures::take`]). When each file of an
/// object has one and nothing else in the object is unread, the object needs no art of the page: its mark in `unread` goes,
/// and the other bounds of its boxes in `elsewhere`. Otherwise its boxes stay for the page's art. `placed` is as in
/// [`take_page_pictures`]. `notes` then says which pictures the linked images show. `true` when there are any.
pub(super) fn link_page_pictures<'a>(
    doc: &mut Document,
    frame: &Frame<'a>,
    pictures_taken: &mut TakenPictures<'a>,
    links: &[Vec<ai::UnreadLink>],
    (unread, elsewhere): UnreadArt<'_>,
    placed: &[(NodeId, Affine)],
    notes: &mut Vec<String>,
) -> bool {
    let files: BTreeSet<NodeId> = links.iter().flatten().map(|file| file.id).collect();
    if files.is_empty() {
        return false;
    }
    let only_files = |kinds: &[String]| matches!(kinds, [kind] if kind == ai::PLACED_FILES);
    let marked: BTreeSet<NodeId> = unread.iter().filter(|(_, kinds)| only_files(kinds)).map(|(id, _)| *id).collect();
    let mut objects = BTreeMap::new();
    objects_of(&doc.layers, (&files, &marked), FileBox::default(), &mut objects);
    let file_is_clear = |file: &ai::UnreadLink, at: &FileBox| file.opacity <= 0.0 || at.clear;
    let layers = shown_images(&doc.layers, frame.non_printing);
    let mut places = places_of(&layers, placed);
    places.extend(links.iter().flatten().filter_map(|file| {
        let at = objects.get(&file.id)?;
        let [first, other] = file.places.map(corners_at);
        Some(Places { at: first, elsewhere: Some(other), clear: file_is_clear(file, at) })
    }));
    let Some(pictures) = pictures_on(frame, places.len()) else { return false };
    let alone = with_one_image(&pictures, &places);
    // The one of a file's places where the page has its picture, and that picture.
    let picture_of = |file: &ai::UnreadLink, clear| {
        let mut here = pictures.iter().zip(&alone).filter(|(p, _)| p.clear == clear).filter_map(|(p, alone)| {
            let place = file.places.into_iter().find(|place| same_place(&corners_at(*place), &p.corners))?;
            Some((p, *alone, place))
        });
        let (Some((picture, true, place)), None) = (here.next(), here.next()) else { return None };
        Some((place, picture))
    };
    let mut linked: BTreeMap<NodeId, (&ai::UnreadLink, Affine, Taken)> = BTreeMap::new();
    let mut whole: BTreeSet<NodeId> = BTreeSet::new();
    for in_object in links {
        let Some(object) = in_object.first().and_then(|file| objects.get(&file.id)?.object) else { continue };
        let matches = in_object.iter().map(|file| {
            let at = objects.get(&file.id).filter(|at| at.object == Some(object))?;
            let (place, picture) = picture_of(file, file_is_clear(file, at))?;
            picture.usable_alpha(frame.page, at.masked)?;
            Some((file, at.masked, place, picture))
        });
        let Some(matches) = matches.collect::<Option<Vec<_>>>() else { continue };
        let images = matches.into_iter().map(|(file, masked, place, picture)| {
            let taken = pictures_taken.take(frame.page, picture, &file.link, masked)?;
            Some((file.id, (file, place, taken)))
        });
        if let Some(images) = images.collect::<Option<Vec<_>>>() {
            linked.extend(images);
            whole.insert(object);
        }
    }
    if linked.is_empty() {
        return false;
    }
    for layer in &mut doc.layers {
        change_objects(layer, &linked, &mut |n, (file, place, taken)| {
            let (width, height) = taken.size;
            let xf = *place * Affine::scale_non_uniform(1.0 / f64::from(width), 1.0 / f64::from(height));
            let (key, link) = (taken.key.clone(), Some(file.link.clone()));
            n.kind = NodeKind::Image(Box::new(ImageObject { key, width, height, xf, link, placement: Default::default(), pixels: None }));
            (n.opacity, n.blend, n.knockout_shape) = (file.opacity, file.blend, file.knockout_shape);
        });
    }
    unread.retain(|(id, _)| !whole.contains(id));
    elsewhere.retain(|(id, _)| !linked.contains_key(id));
    doc.images.extend(linked.into_values().map(|(_, _, taken)| (taken.key, taken.blob)));
    notes.push(ai::LINKED_PAGE_PICTURES.to_string());
    true
}

/// The linked images of `doc` that show a preview take the pixels the page has of them, and stay
/// linked, with those pixels as their preview. An image takes the page's picture that is at its
/// place, or at the other place its data gives (`placed`: a move in the preview's pixels, kept
/// right for the new ones), when there is one such picture ([`is_at`]) with more pixels and no other
/// image of the layers can have it. Those in `skip` keep their preview, as do images whose picture
/// can't be taken ([`TakenPictures::take`]). `notes` then says which pictures the linked images show.
pub(super) fn take_page_pictures<'a>(
    doc: &mut Document,
    frame: &Frame<'a>,
    pictures_taken: &mut TakenPictures<'a>,
    placed: &mut [(NodeId, Affine)],
    skip: &BTreeSet<NodeId>,
    notes: &mut Vec<String>,
) {
    let mut found: BTreeMap<NodeId, Taken> = BTreeMap::new();
    {
        let layers = shown_images(&doc.layers, frame.non_printing);
        let previews = |im: &ShownImage<'_>| shows_preview(doc, skip, im.node, im.image);
        if !layers.iter().any(previews) {
            return;
        }
        let places = places_of(&layers, placed);
        let Some(pictures) = pictures_on(frame, layers.len()) else { return };
        let alone = with_one_image(&pictures, &places);
        for (ShownImage { node: n, image: im, masked: group_masked, .. }, place) in layers.iter().zip(&places).filter(|(im, _)| previews(im)) {
            let mut here = pictures.iter().zip(&alone).filter(|(p, _)| is_at(place, p));
            let (Some((picture, true)), None) = (here.next(), here.next()) else { continue };
            let Some(old) = doc.images.get(&im.key).and_then(|b| vectorcraft_doc::header_size(&b.bytes)) else { continue };
            if u64::from(picture.image.width) * u64::from(picture.image.height) <= u64::from(old.0) * u64::from(old.1) {
                continue;
            }
            let masked = *group_masked || has_mask(n);
            let Some(taken) = im.link.as_ref().and_then(|link| pictures_taken.take(frame.page, picture, link, masked)) else { continue };
            found.insert(n.id, taken);
        }
    }
    if found.is_empty() {
        return;
    }
    // The size of each new pixel in the preview's.
    let mut scales: BTreeMap<NodeId, (f64, f64)> = BTreeMap::new();
    for layer in &mut doc.layers {
        change_objects(layer, &found, &mut |n, taken| {
            let NodeKind::Image(im) = &mut n.kind else { return };
            let (width, height) = taken.size;
            let scale = (f64::from(im.width) / f64::from(width), f64::from(im.height) / f64::from(height));
            im.xf *= Affine::scale_non_uniform(scale.0, scale.1);
            (im.width, im.height) = (width, height);
            im.key.clone_from(&taken.key);
            scales.insert(n.id, scale);
        });
    }
    for (id, shift) in placed {
        if let Some((sx, sy)) = scales.get(id) {
            // The same move, in the new pixels.
            let [a, b, c, d, e, f] = shift.as_coeffs();
            *shift = Affine::new([a, b, c, d, e / sx, f / sy]);
        }
    }
    doc.images.extend(found.into_values().map(|taken| (taken.key, taken.blob)));
    let mut low = false;
    doc.visit_images(|_, im| low |= im.link.is_some() && !is_page_picture(&im.key) && doc.images.get(&im.key).is_some_and(ImageBlob::is_proxy));
    if !low {
        notes.retain(|n| n != ai::LINKED_PREVIEWS);
    }
    if !notes.iter().any(|n| n == ai::LINKED_PAGE_PICTURES) {
        notes.push(ai::LINKED_PAGE_PICTURES.to_string());
    }
}

/// Call `change` with each object of `found` in `node`, itself included, and what it has there.
fn change_objects<T>(node: &mut Arc<Node>, found: &BTreeMap<NodeId, T>, change: &mut impl FnMut(&mut Node, &T)) {
    let mut holds = false;
    node.walk(&mut |n| holds |= found.contains_key(&n.id));
    if !holds {
        return;
    }
    let n = Arc::make_mut(node);
    if let Some(with) = found.get(&n.id) {
        change(n, with);
    }
    for child in n.children_mut().into_iter().flatten() {
        change_objects(child, found, change);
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
/// PNG with the image `alpha` as its alpha. [`PagePicture::usable_alpha`] has checked that it is one of them.
fn picture_blob(page: &Document, key: &str, alpha: Option<&str>) -> Option<ImageBlob> {
    let blob = page.images.get(key)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::{LayerColor, OpacityMask};

    /// An image in a hidden group, in an opacity mask, on a template layer or on a layer that doesn't print isn't among those that show. One
    /// on a layer in a group is, and with `non_printing` so is one on a layer that doesn't print. Each tells of a masked or fully
    /// transparent group around it.
    #[test]
    fn shown_images_follow_page_layer_visibility_and_enclosing_transparency() {
        let image = |id| {
            Arc::new(Node::new(
                NodeId(id),
                NodeKind::Image(Box::new(ImageObject {
                    key: id.to_string(),
                    width: 20,
                    height: 20,
                    xf: Affine::IDENTITY,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                })),
            ))
        };
        let layer = |id, printable, template, children| {
            let mut layer = Node::layer(NodeId(id), "Layer", LayerColor::Preset(0));
            let NodeKind::Layer { printable: prints, template: is_template, children: members, .. } = &mut layer.kind else { panic!("a layer") };
            (*prints, *is_template, *members) = (printable, template, children);
            Arc::new(layer)
        };
        let mut masked = Node::group(NodeId(15), vec![image(8)]);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::clone(&image(9)), true)));
        let mut doc = Document::new(100.0, 100.0);
        doc.layers = vec![
            layer(
                10,
                true,
                false,
                vec![
                    image(1),
                    layer(11, true, true, vec![image(2)]),
                    Arc::new(Node::group(NodeId(12), vec![layer(16, false, false, vec![image(4)]), layer(17, true, true, vec![image(5)])])),
                    Arc::new(Node { visible: false, ..Node::group(NodeId(13), vec![image(6)]) }),
                    Arc::new(Node { opacity: 0.0, ..Node::group(NodeId(14), vec![image(7)]) }),
                    Arc::new(masked),
                ],
            ),
            layer(18, false, false, vec![image(3)]),
        ];
        let shown = |non_printing| shown_images(&doc.layers, non_printing).iter().map(|im| (im.node.id.0, im.masked, im.clear)).collect::<Vec<_>>();
        let printed = [(1, false, false), (4, false, false), (7, false, true), (8, true, false)];
        assert_eq!(shown(false), printed);
        assert_eq!(shown(true), [printed.as_slice(), &[(3, false, false)]].concat());
    }
}
