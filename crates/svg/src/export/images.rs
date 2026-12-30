//! Images the file draws more than once are written once.
//!
//! How often an image is drawn is only known once everything is written: a pattern draws its art
//! again for each tile that reaches into its period and for each placement, masks draw art again,
//! and so on. So the writer puts slots where an image's element name, size and `href` go
//! ([`Writer::image_tag`]), and [`Writer::place_images`] fills them at the end. An image drawn once
//! is an `<image>` where it is drawn. One drawn more often is an `<image>` in the `<defs>`, and each
//! drawing is a `<use>` of it.

use vectorcraft_effects::dataurl::is_data_url;

use super::{Arc, BTreeMap, HashMap, Writer, xml_escape};

/// The attribute that marks an `<image>` in the `<defs>` as one the writer put there, so import
/// takes no `<use>` of it for a layer.
pub(crate) const SHARED_IMAGE: &str = "data-vc-shared-image";

/// How a slot starts, before its image's number, `:`, its [`Part`] and a NUL.
const SLOT: &str = "\0vc-image-";

/// The source identity of an image written as a link: its path, hash and plate names.
type Link = (String, Option<String>, BTreeMap<String, String>);

/// What the pixels of an image object are found by: its key and size, whether it shows through the
/// CMYK profile it embeds, and its link when the file links to it.
pub(super) type PlacedKey = (String, u32, u32, bool, Option<Link>);

/// What the element of a drawn image is made of, for the caller to write with the attributes of
/// its own: `<{name} …{size}…{aspect}… xlink:href="{href}"/>`.
#[derive(Clone)]
pub(super) struct ImageTag {
    /// The element's name: `image` or `use`.
    pub(super) name: String,
    /// The `width` and `height` attributes, with a space before each.
    pub(super) size: String,
    /// The `preserveAspectRatio` attribute, with a space before it.
    pub(super) aspect: String,
    /// The `href`, escaped.
    pub(super) href: String,
}

/// An image as its `<image>` element holds it.
#[derive(PartialEq, Eq, Hash)]
struct Picture {
    href: String,
    width: String,
    height: String,
}

impl Picture {
    /// The `width` and `height` attributes, with a space before each.
    fn size(&self) -> String {
        format!(" width=\"{}\" height=\"{}\"", self.width, self.height)
    }
}

const ASPECT: &str = " preserveAspectRatio=\"none\"";

/// The images written so far.
#[derive(Default)]
pub(super) struct ImageLog {
    /// The pictures slots stand for, by the slots' number.
    pictures: Vec<Arc<Picture>>,
    /// The number of each picture.
    numbers: HashMap<Arc<Picture>, usize>,
    /// The tags of the image objects written, so that one drawn again isn't encoded again.
    placed: HashMap<PlacedKey, ImageTag>,
    /// The bytes of the different images the writer made ([`Writer::image_tag`]), in the file or in
    /// files next to it.
    pub(super) made: usize,
}

/// What a slot holds the place of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Name,
    Size,
    Aspect,
    Href,
}

impl Part {
    /// How a slot names the part.
    const fn code(self) -> &'static str {
        match self {
            Part::Name => "name",
            Part::Size => "size",
            Part::Aspect => "aspect",
            Part::Href => "href",
        }
    }

    /// The part a slot names by `code`.
    fn of(code: &str) -> Option<Part> {
        [Part::Name, Part::Size, Part::Aspect, Part::Href].into_iter().find(|p| p.code() == code)
    }
}

/// The slot at the start of `piece` (text after a [`SLOT`]): its picture's number, its part and the
/// text after it.
fn slot(piece: &str) -> Option<(usize, Part, &str)> {
    let (slot, rest) = piece.split_once('\0')?;
    let (number, part) = slot.split_once(':')?;
    Some((number.parse().ok()?, Part::of(part)?, rest))
}

/// Count in `drawn` the elements in `text` that draw each picture.
fn count_drawn(text: &str, drawn: &mut [usize]) {
    for piece in text.split(SLOT).skip(1) {
        if let Some((number, Part::Href, _)) = slot(piece)
            && let Some(n) = drawn.get_mut(number)
        {
            *n += 1;
        }
    }
}

/// `text` with its slots filled: from the `<image>` in the defs whose id `shared` gives for a
/// picture's number, else from the picture. Only the writer makes slots, whole ones: no other text
/// in the file has a NUL, which XML can't hold.
fn filled(text: &str, pictures: &[Arc<Picture>], shared: &[Option<String>]) -> String {
    let mut pieces = text.split(SLOT);
    let mut out = String::with_capacity(text.len());
    out.push_str(pieces.next().unwrap_or_default());
    for piece in pieces {
        let Some((number, part, rest)) = slot(piece) else {
            out.push_str(piece);
            continue;
        };
        if let (Some(picture), Some(shared)) = (pictures.get(number), shared.get(number)) {
            match (part, shared) {
                (Part::Name, Some(_)) => out.push_str("use"),
                (Part::Size | Part::Aspect, Some(_)) => {}
                (Part::Href, Some(id)) => {
                    out.push('#');
                    out.push_str(id);
                }
                (Part::Name, None) => out.push_str("image"),
                (Part::Size, None) => out.push_str(&picture.size()),
                (Part::Aspect, None) => out.push_str(ASPECT),
                (Part::Href, None) => out.push_str(&xml_escape(&picture.href)),
            }
        }
        out.push_str(rest);
    }
    out
}

impl Writer<'_> {
    /// The tag of an image made by the writer (a gradient's pixels, a colorized image, a bitmap
    /// glyph) that shows `href` at `width` × `height`. Only one that holds its data can be shared: a
    /// file the SVG links to is stored once however often it is drawn.
    pub(super) fn image_tag(&mut self, href: String, width: &str, height: &str) -> ImageTag {
        self.tag(href, width, height, false)
    }

    /// The tag of image object `im`, or `None` when it has neither pixels nor a link. Objects that
    /// show one image share it, linked or embedded. With `embedded` a CMYK
    /// image's inks show through the profile its file embeds.
    pub(super) fn placed_image_tag(&mut self, im: &vectorcraft_doc::ImageObject, embedded: bool) -> Option<ImageTag> {
        self.note_image(im);
        // An image with pixels of its own (a glyph's art) has a key that names no image of the
        // document, and other art can use it for other pixels.
        let key = im.pixels.is_none().then(|| self.placed_key(im, embedded));
        if let Some(tag) = key.as_ref().and_then(|key| self.images.placed.get(key)) {
            return Some(tag.clone());
        }
        let href = self.image_href(im, embedded)?;
        let tag = self.tag(href, &im.width.to_string(), &im.height.to_string(), true);
        if let Some(key) = key {
            self.images.placed.insert(key, tag.clone());
        }
        Some(tag)
    }

    /// What the tag of image object `im` is kept by.
    fn placed_key(&self, im: &vectorcraft_doc::ImageObject, embedded: bool) -> PlacedKey {
        let link = self.external_image_link(im).map(|link| (link.path.clone(), link.hash.clone(), link.plate_names.clone()));
        (im.key.clone(), im.width, im.height, embedded, link)
    }

    /// The tag of an image that shows `href`: slots when it can be shared (it holds its data, or
    /// `linked` allows a link too), else the image itself. SVG Source shows each object as its own
    /// element.
    fn tag(&mut self, href: String, width: &str, height: &str, linked: bool) -> ImageTag {
        let picture = Picture { href, width: width.into(), height: height.into() };
        if self.opts.editor_markers || !(linked || is_data_url(&picture.href)) {
            return ImageTag { name: "image".into(), size: picture.size(), aspect: ASPECT.into(), href: xml_escape(&picture.href) };
        }
        let picture = Arc::new(picture);
        let number = match self.images.numbers.get(&picture) {
            Some(number) => *number,
            None => {
                if !linked {
                    self.images.made += picture.href.len();
                }
                let number = self.images.pictures.len();
                self.images.pictures.push(picture.clone());
                self.images.numbers.insert(picture, number);
                number
            }
        };
        let slot = |part: Part| format!("{SLOT}{number}:{}\0", part.code());
        ImageTag { name: slot(Part::Name), size: slot(Part::Size), aspect: slot(Part::Aspect), href: slot(Part::Href) }
    }

    /// Fill the slots of the images in the body and the defs, once both are written: a picture
    /// drawn more than once goes to the start of the defs, and is drawn from there.
    pub(super) fn place_images(&mut self) {
        let pictures = std::mem::take(&mut self.images).pictures;
        if pictures.is_empty() {
            return;
        }
        let mut drawn = vec![0; pictures.len()];
        count_drawn(&self.defs, &mut drawn);
        count_drawn(&self.body, &mut drawn);
        let shared: Vec<Option<String>> = drawn.iter().map(|n| (*n > 1).then(|| self.fresh_id("image"))).collect();
        self.body = filled(&self.body, &pictures, &shared);
        let rest = std::mem::take(&mut self.defs);
        for (picture, id) in pictures.iter().zip(&shared) {
            if let Some(id) = id {
                let (size, href) = (picture.size(), xml_escape(&picture.href));
                self.def(1, &format!("<image id=\"{id}\" {SHARED_IMAGE}=\"true\"{size}{ASPECT} xlink:href=\"{href}\"/>"));
            }
        }
        self.defs.push_str(&filled(&rest, &pictures, &shared));
    }
}
