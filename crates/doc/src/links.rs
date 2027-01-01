//! Linked files: where a placed file lives and what it was when last read ([`LinkInfo`]), the
//! low-resolution preview a linked image keeps for when its file can't be read
//! ([`ImageBlob::proxy`]), and every image object of a document ([`Document::visit_images`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use vectorcraft_color::cms::Intent;

use crate::{Document, ImageBlob, ImageObject, Node, NodeId, NodeKind};

/// The longest side of a linked image's preview (pixels). Smaller images keep no preview: their
/// full pixels are saved instead.
pub const PROXY_SIZE: u32 = 256;
/// The MIME type of previews.
pub const PROXY_MIME: &str = "image/png";

/// A linked file: an image object shows the file at `path` (File → Place with Link) and the
/// document saves only a preview of it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkInfo {
    /// The file's absolute path, or the path an imported file gives for a file that was never read.
    /// An imported path can be relative to the file it came from or be a path from another system.
    pub path: String,
    /// The path relative to the document's folder or the folder of the file it was read from
    /// (`/` separators). A save or an importer can write this path. It is how the file is found
    /// after the document and its links move together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<String>,
    /// The file's modification time when last read (milliseconds since the Unix epoch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<u64>,
    /// The file's size when last read (bytes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The hash of the file's bytes when last read ([`hash_bytes`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// The page shown, for a linked document page (1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    /// Spot plate names in the linked file mapped to their swatch names in the document.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plate_names: BTreeMap<String, String>,
    /// Mapped spot plates that were absent when the linked file was last read.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub absent_plates: BTreeSet<String>,
    /// How the colors of a linked image are made from those its file stores.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub pixels: LinkedPixels,
}

/// How a linked image makes its colors from those its file stores, each time the file is read. A
/// profile is given by its name, as [`crate::ColorProfiles`] gives a document's: the one the
/// document had when the image was linked.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkedPixels {
    /// As the file stores them.
    #[default]
    File,
    /// The RGB numbers of a file without a profile are read in the profile `rgb`. A file with a
    /// profile is shown through its own.
    Untagged { rgb: String },
    /// The RGB numbers are read in the profile `rgb`, whatever profile the file embeds.
    Numbers { rgb: String },
    /// The inks are converted from the profile the file embeds into the profile `cmyk`, with this
    /// rendering intent and with or without black-point compensation.
    Converted { cmyk: String, intent: Intent, bpc: bool },
}

impl LinkedPixels {
    /// The name of the profile it reads the numbers in or converts the inks into.
    pub fn profile(&self) -> Option<&str> {
        match self {
            Self::File => None,
            Self::Untagged { rgb } | Self::Numbers { rgb } => Some(rgb),
            Self::Converted { cmyk, .. } => Some(cmyk),
        }
    }
}

/// The link an object was given, which stays the same while its file is read again
/// ([`Document::link_given`]).
#[derive(Clone, Debug)]
pub enum LinkGiven {
    /// The one with this number, which no other link has ([`Self::new`]).
    New(u64),
    /// The link to this file, which the object had when its document was read or taken in.
    File(ShownFile),
}

/// The links given to a document's objects ([`Document::link_given`]). Any two are equal, so that they
/// never make two documents differ.
#[derive(Clone, Debug, Default)]
pub struct LinksGiven(Arc<BTreeMap<NodeId, LinkGiven>>);

impl PartialEq for LinksGiven {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl LinksGiven {
    /// The one noted for object `id`.
    pub fn get(&self, id: NodeId) -> Option<&LinkGiven> {
        self.0.get(&id)
    }

    /// Object `id` was given `link`.
    pub fn set(&mut self, id: NodeId, link: LinkGiven) {
        Arc::make_mut(&mut self.0).insert(id, link);
    }

    /// The new links that these have and `before` does not, with their objects.
    pub fn new_since(&self, before: &Self) -> Vec<(NodeId, LinkGiven)> {
        if Arc::ptr_eq(&self.0, &before.0) {
            return vec![];
        }
        let new = |(id, link): (&NodeId, &LinkGiven)| {
            let LinkGiven::New(number) = link else { return None };
            let had = matches!(before.get(*id), Some(LinkGiven::New(old)) if old == number);
            (!had).then(|| (*id, link.clone()))
        };
        self.0.iter().filter_map(new).collect()
    }
}

/// A linked file as an object shows it.
#[derive(Clone, Debug)]
pub struct ShownFile {
    pub path: String,
    /// The hash of the content last read from it, which links kept no hash of once.
    pub hash: Option<String>,
    /// The key of the content the object shows.
    pub key: String,
}

impl LinkGiven {
    /// One that no link has yet.
    pub fn new() -> Self {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self::New(LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl Default for LinkGiven {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkInfo {
    /// A link to `path` with nothing known about the file.
    pub fn new(path: impl Into<String>) -> Self {
        Self { path: path.into(), ..Self::default() }
    }

    /// The file name: the path's last component, whichever system's separators it uses
    /// ([`path_separators`]).
    pub fn name(&self) -> &str {
        self.path.rsplit(path_separators(&self.path)).next().unwrap_or(&self.path)
    }

    /// The folder the file is in: the path without its name and the separators before it.
    pub fn folder(&self) -> &str {
        let folder = self.path.get(..self.path.len().saturating_sub(self.name().len())).unwrap_or_default();
        folder.trim_end_matches(path_separators(&self.path))
    }
}

/// The characters that separate the folders of `path`. A path with a colon and no `/` or `\` is a
/// classic Mac OS path (`Disk:Folder:file.tif`, as older documents store links), whose folders are
/// separated by colons. Any other path is separated by `/` and `\`: its file name may hold a colon
/// (`/Users/a/x:y.png`) and never holds a `/` or `\`.
pub fn path_separators(path: &str) -> &'static [char] {
    const SLASHES: &[char] = &['/', '\\'];
    if path.contains(':') && !path.contains(SLASHES) { &[':'] } else { SLASHES }
}

/// Whether `path` is a full path on a Windows drive, such as `C:\art\logo.tif`.
pub fn on_windows_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic())
}

/// `path`, as a file names another one, when it starts at that file's folder: with `/` between its
/// folders, as in [`LinkInfo::relative`]. `None` for an empty path, and for one that starts at the root
/// of a disk or a network share, at a drive (`C:art/photo.png`), with a URL's `https://` or on a classic
/// Mac OS disk (`Disk:Folder:photo.png`). The name of its first folder can hold a colon
/// (`2024:05/photo.png`). Whether the path can be followed on this system is not checked.
pub fn relative_stored_path(path: &str) -> Option<String> {
    let first = path.split(['/', '\\']).next().unwrap_or_default();
    let on_drive = matches!(first.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    let has_root = first.is_empty() || first.ends_with(':') || on_drive || path_separators(path) == [':'];
    (!has_root).then(|| path.replace('\\', "/"))
}

/// The key of an imported link whose file has never been read: `preview`, the hash of the bytes it
/// shows, and that of `path`, the link's own. Links to files at different paths have keys of their own
/// while they show the same placeholder. An image gets another key when its file is read.
pub fn unread_key(preview: &str, path: &str) -> String {
    format!("{preview}-{}", hash_bytes(path.as_bytes()))
}

/// Stands before the hash of the stored path in the keys of [`dropped_path_key`].
pub const DROPPED_PATH: &str = "-from-";

/// The key of an imported link whose stored path names no place on this system, so that the link does
/// not keep it, or loses it when its art is placed (`anchor_missing_relative` of vectorcraft-engine).
/// `preview` is the hash of the preview's bytes. The link then has only the file's name, so the key
/// keeps apart files of one name from different folders. The case of a classic Mac OS path or one on a
/// Windows drive does not count, nor does which slash the latter is written with. An image gets another
/// key when its file is read.
pub fn dropped_path_key(preview: &str, stored_path: &str) -> String {
    let path = if on_windows_drive(stored_path) {
        stored_path.to_lowercase().replace('/', "\\")
    } else if path_separators(stored_path) == [':'] {
        stored_path.to_lowercase()
    } else {
        stored_path.to_string()
    };
    format!("{preview}{DROPPED_PATH}{}", hash_bytes(path.as_bytes()))
}

impl From<&str> for LinkInfo {
    fn from(path: &str) -> Self {
        Self::new(path)
    }
}

/// [`ImageObject::link`] from a link object or, as files saved before links had details, a path.
pub(crate) fn de_link<'de, D: Deserializer<'de>>(d: D) -> Result<Option<LinkInfo>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Path(String),
        Info(LinkInfo),
    }
    Ok(Option::<Repr>::deserialize(d)?.map(|r| match r {
        Repr::Path(path) => LinkInfo::new(path),
        Repr::Info(info) => info,
    }))
}

/// The FNV-1a offset basis: the hash of no bytes ([`fnv1a`]).
const FNV_BASIS: u64 = 0xcbf29ce484222325;

/// The 64-bit FNV-1a hash `h` of some bytes, carried on over `bytes`.
fn fnv1a(h: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(h, |h, x| (h ^ *x as u64).wrapping_mul(0x100000001b3))
}

/// A hash of `bytes` (FNV-1a), the same for identical files: `img` and 16 hex digits.
pub fn hash_bytes(bytes: &[u8]) -> String {
    format!("img{:016x}", fnv1a(FNV_BASIS, bytes))
}

/// [`hash_bytes`] of everything `r` reads, read 64 KB at a time.
pub fn hash_reader(r: impl std::io::Read) -> std::io::Result<String> {
    hash_reader_within(r, u64::MAX).map(|(hash, _)| hash)
}

/// [`hash_reader`] of at most `max` bytes, and how many it read: `max` + 1 when there were more (the
/// hash then covers only the first `max` + 1). A file that grew since its size was looked at isn't
/// read to its new end.
pub fn hash_reader_within(r: impl std::io::Read, max: u64) -> std::io::Result<(String, u64)> {
    use std::io::Read;
    let mut r = r.take(max.saturating_add(1));
    let mut buf = vec![0; 1 << 16];
    let (mut h, mut read) = (FNV_BASIS, 0u64);
    loop {
        match r.read(&mut buf) {
            Ok(0) => return Ok((format!("img{h:016x}"), read)),
            Ok(n) => {
                h = fnv1a(h, buf.get(..n).unwrap_or_default());
                read = read.saturating_add(n as u64);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

impl ImageBlob {
    /// A blob of encoded image `bytes` of type `mime`, without a preview.
    pub fn new(mime: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self { mime: mime.into(), bytes: Arc::new(bytes), proxy: None, file_font: Default::default() }
    }

    /// This blob with a preview of at most [`PROXY_SIZE`] pixels a side (PNG), when the image is
    /// larger than that and decodes; otherwise unchanged.
    pub fn with_proxy(mut self) -> Self {
        if self.proxy.is_none() {
            self.proxy = proxy_png(&self.bytes).map(Arc::new);
        }
        self
    }

    /// This blob with the preview [`Self::with_proxy`] makes, made from `shown` in place of the one it
    /// has: the width, the height and the pixels (straight RGBA in sRGB) the image shows with, such as a
    /// CMYK image's inks through the profile chosen for them. Unchanged when the image is no larger than
    /// a preview.
    pub fn with_shown_proxy(mut self, (width, height, shown): (u32, u32, Vec<u8>)) -> Self {
        if width.max(height) > PROXY_SIZE
            && let Some(img) = image::RgbaImage::from_raw(width, height, shown)
            && let Some(proxy) = proxy_of(&img.into())
        {
            self.proxy = Some(Arc::new(proxy));
        }
        self
    }

    /// This blob after its pixels are decoded once, within [`crate::drawn_allowance`], to check
    /// that they can be read; with `proxy`, it also gets the preview [`Self::with_proxy`] makes,
    /// made from that decode. `None` when the pixels can't be read, as with a file cut short that
    /// has a header but not all its pixels, or one the decoder refuses as a decompression bomb.
    /// An image whose pixels would take more than the allowance as RGBA is not decoded and is
    /// returned as it is.
    pub fn checked_with_proxy(self, proxy: bool) -> Option<Self> {
        self.checked(proxy, false).map(|(blob, _)| blob)
    }

    /// [`Self::checked_with_proxy`], with the pixels it decoded, converted to sRGB from the gray or
    /// RGB ICC profile the file embeds ([`crate::source_icc::in_srgb`]) as the renderer draws them:
    /// `None` beside the blob when it decoded none (an image past the allowance).
    pub fn checked_with_pixels(self, proxy: bool) -> Option<(Self, Option<image::DynamicImage>)> {
        self.checked(proxy, true)
    }

    /// [`Self::checked_with_pixels`]; the pixels are converted only when `pixels` asks for them or a
    /// preview is made from them.
    fn checked(mut self, proxy: bool, pixels: bool) -> Option<(Self, Option<image::DynamicImage>)> {
        let (img, icc) = match crate::decode::decode_within(&self.bytes, crate::drawn_allowance(&self.bytes)) {
            Ok(Some(decoded)) => decoded,
            Ok(None) => return Some((self, None)),
            Err(_) => return None,
        };
        let preview = proxy && self.proxy.is_none() && img.width().max(img.height()) > PROXY_SIZE;
        let img = if pixels || preview { crate::source_icc::in_srgb(img, icc.as_deref()) } else { img };
        if preview {
            self.proxy = proxy_of(&img).map(Arc::new);
        }
        Some((self, Some(img)))
    }

    /// Are the bytes the preview (the linked file hasn't been read)?
    pub fn is_proxy(&self) -> bool {
        self.proxy.as_ref().is_some_and(|p| Arc::ptr_eq(p, &self.bytes))
    }

    /// Does a colorize paint ([`crate::NodeExtras::colorize`]) show on these bytes? Not while
    /// they are a preview whose pixels aren't grayscale, such as [`missing_placeholder`]: until
    /// the file is relinked the image shows the preview as it is, and keeps the paint.
    pub fn takes_colorize(&self) -> bool {
        !self.is_proxy() || self.gray_source().is_some()
    }
}

/// The side of [`missing_placeholder`]'s image, in pixels.
pub const MISSING_SIDE: u32 = 64;

/// What a linked image shows when an importer has no pixels for it (its file is missing or isn't
/// in the data): a light tile, crossed out, [`MISSING_SIDE`] pixels a side, as a PNG. `None` when
/// it can't be encoded.
pub fn missing_placeholder() -> Option<Vec<u8>> {
    crossed_out([236, 236, 236, 255], 1)
}

/// [`missing_placeholder`] with thinner lines and no tile, for a drawing whose own art under the
/// linked image shows until its file is found.
pub fn see_through_placeholder() -> Option<Vec<u8>> {
    crossed_out([0; 4], 0)
}

/// A square of the color `tile`, [`MISSING_SIDE`] pixels a side, with a frame and a cross whose
/// lines reach `spread` pixels to both sides of the diagonals, as a PNG.
fn crossed_out(tile: [u8; 4], spread: u32) -> Option<Vec<u8>> {
    let last = MISSING_SIDE - 1;
    let img = image::RgbaImage::from_fn(MISSING_SIDE, MISSING_SIDE, |x, y| {
        let edge = x == 0 || y == 0 || x == last || y == last;
        let cross = x.abs_diff(y) <= spread || (x + y).abs_diff(last) <= spread;
        image::Rgba(if edge || cross { [200, 60, 60, 255] } else { tile })
    });
    let mut png = Vec::new();
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

/// `bytes` decoded and shrunk to fit [`PROXY_SIZE`] as a PNG; `None` when small enough already or
/// undecodable.
fn proxy_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let format = craft_image_codecs::detect(bytes)?;
    let (w, h, _) = crate::decode::decoded_layout(bytes, format)?;
    if w.max(h) <= PROXY_SIZE {
        return None;
    }
    // The proxy decodes within the project's raster cap, counted as the file's samples and as
    // RGBA like every other decode path (#3597, #1717): the header alone decides whether the
    // pixels could ever fit, and the decoder gets the same budget.
    let (img, icc) = crate::decode::decode_within(bytes, crate::raster_allowance(bytes)).ok()??;
    proxy_of(&crate::source_icc::in_srgb(img, icc.as_deref()))
}

/// Decoded image `img` shrunk to fit [`PROXY_SIZE`] as a PNG. A gray image stays gray, so that its
/// preview shows a colorize paint too ([`ImageBlob::takes_colorize`]).
fn proxy_of(img: &image::DynamicImage) -> Option<Vec<u8>> {
    let (w, h) = crate::resample::fit_size(img.width(), img.height(), PROXY_SIZE, PROXY_SIZE);
    let small = match crate::resample::averaged(img, w, h) {
        // An image with clear pixels is averaged as RGBA.
        rgba @ image::DynamicImage::ImageRgba8(_) if !img.color().has_color() => rgba.into_luma_alpha8().into(),
        small => small,
    };
    let mut png = Vec::new();
    small.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

/// `n` and every descendant, opacity-mask art included.
fn walk_all<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node)) {
    f(n);
    if let Some(m) = &n.extras().mask {
        walk_all(&m.art, f);
    }
    for c in n.children().into_iter().flatten() {
        walk_all(c, f);
    }
}

impl Document {
    /// Visit every image object: in the layers, then in symbol definitions and pattern swatches,
    /// then in [`Document::mounted_art`], opacity-mask art included.
    pub fn visit_images<'a>(&'a self, mut f: impl FnMut(&'a Node, &'a ImageObject)) {
        let roots = self
            .layers
            .iter()
            .chain(self.symbols.iter().map(|s| &s.art))
            .chain(self.graph_designs.iter().map(|g| &g.art))
            .chain(self.patterns.iter().flat_map(|p| &p.art))
            .chain(self.mounted_art.iter().map(|(n, _)| n));
        for root in roots {
            walk_all(root, &mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    f(n, im);
                }
            });
        }
    }

    /// The keys of image blobs only linked images (or placed documents, always linked) show: what a save writes as their preview.
    pub fn linked_only_images(&self) -> BTreeSet<String> {
        if self.images.values().all(|b| b.proxy.is_none()) {
            return BTreeSet::new();
        }
        // Per key: (shown linked, shown embedded).
        let mut uses: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
        self.visit_images(|_, im| {
            let u = uses.entry(im.key.as_str()).or_default();
            if im.link.is_some() {
                u.0 = true;
            } else {
                u.1 = true;
            }
        });
        // A placed document saves its file's preview the same way.
        self.visit_placed(|_, p| uses.entry(p.key.as_str()).or_default().0 = true);
        uses.into_iter().filter(|(_, (linked, embedded))| *linked && !embedded).map(|(k, _)| k.to_string()).collect()
    }
}

/// Links panel → Placement Options: how a file read again (Relink, Update Link) takes the place of
/// the art it replaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementOptions {
    #[serde(default)]
    pub preserve: Preserve,
    /// Where the new art sits in the old bounds (all but [`Preserve::Bounds`]).
    #[serde(default)]
    pub align: Align,
    /// Clip the new art to the old bounds where it is larger.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub clip: bool,
}

/// What a relinked image keeps of the art it replaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Preserve {
    /// Its scale (relative to each file's 100% size), rotation and position.
    Transforms,
    /// Its bounds: the new art is stretched into them.
    #[default]
    Bounds,
    /// Nothing but its position: the new art at 100%, unrotated.
    FileDimensions,
    /// Its bounds: the new art scaled proportionally to fit inside them.
    Fit,
    /// Its bounds: the new art scaled proportionally to fill them.
    Fill,
}

impl Preserve {
    pub const ALL: [Preserve; 5] = [Preserve::Transforms, Preserve::Bounds, Preserve::FileDimensions, Preserve::Fit, Preserve::Fill];

    /// The id commands use (`transforms`, `bounds`, `fileDimensions`, `fit`, `fill`).
    pub fn id(self) -> &'static str {
        match self {
            Preserve::Transforms => "transforms",
            Preserve::Bounds => "bounds",
            Preserve::FileDimensions => "fileDimensions",
            Preserve::Fit => "fit",
            Preserve::Fill => "fill",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// A point of the 3×3 alignment grid, row by row from the top left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Align {
    pub const ALL: [Align; 9] =
        [Align::TopLeft, Align::Top, Align::TopRight, Align::Left, Align::Center, Align::Right, Align::BottomLeft, Align::Bottom, Align::BottomRight];

    /// The id commands use (`topLeft` … `bottomRight`).
    pub fn id(self) -> &'static str {
        match self {
            Align::TopLeft => "topLeft",
            Align::Top => "top",
            Align::TopRight => "topRight",
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
            Align::BottomLeft => "bottomLeft",
            Align::Bottom => "bottom",
            Align::BottomRight => "bottomRight",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    /// The fractions (0, ½ or 1) of the free room left of and above the new art.
    pub fn fractions(self) -> (f64, f64) {
        let i = Self::ALL.iter().position(|a| *a == self).unwrap_or(4);
        ((i % 3) as f64 / 2.0, (i / 3) as f64 / 2.0)
    }
}

impl Document {
    /// Rewrite linked file locations in both raster images and placed VectorCraft documents,
    /// including those inside symbols, patterns, opacity masks and [`Document::mounted_art`]. Used to
    /// make packages portable.
    pub fn update_links(&mut self, mut f: impl FnMut(&mut LinkInfo)) {
        self.update_links_with_keys(|_, link| f(link));
    }

    /// [`Self::update_links`], which also gives `f` the key in [`Document::images`] of the content each
    /// linked object shows.
    pub fn update_links_with_keys(&mut self, mut f: impl FnMut(&str, &mut LinkInfo)) {
        fn walk(n: &mut Arc<Node>, f: &mut dyn FnMut(&str, &mut LinkInfo)) {
            let n = Arc::make_mut(n);
            match &mut n.kind {
                NodeKind::Image(image) => {
                    if let Some(link) = &mut image.link {
                        f(&image.key, link);
                    }
                }
                NodeKind::PlacedDocument(placed) => f(&placed.key, &mut placed.link),
                _ => {}
            }
            if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
                walk(&mut mask.art, f);
            }
            for child in n.children_mut().into_iter().flatten() {
                walk(child, f);
            }
        }
        let roots = self
            .layers
            .iter_mut()
            .chain(self.symbols.iter_mut().map(|s| &mut s.art))
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| &mut p.art))
            .chain(self.mounted_art.iter_mut().map(|(n, _)| n));
        for root in roots {
            walk(root, &mut f);
        }
    }

    /// [`Self::update_links`] for the links `pick` holds for only, in one pass; only the nodes on the
    /// way to one are copied.
    pub fn update_links_where(&mut self, pick: impl Fn(&LinkInfo) -> bool, mut f: impl FnMut(&mut LinkInfo)) {
        fn link_of(n: &Node) -> Option<&LinkInfo> {
            match &n.kind {
                NodeKind::Image(image) => image.link.as_ref(),
                NodeKind::PlacedDocument(placed) => Some(&placed.link),
                _ => None,
            }
        }
        /// `n` updated in place, a copy of it when shared; left as it is when it holds no picked link.
        fn update(n: &mut Arc<Node>, pick: &dyn Fn(&LinkInfo) -> bool, f: &mut dyn FnMut(&mut LinkInfo)) {
            // Each child is updated through a second handle, so an updated child is a new node and a new
            // pointer marks a change.
            let mask = n.extras().mask.as_ref().and_then(|m| {
                let mut art = Arc::clone(&m.art);
                update(&mut art, pick, f);
                (!Arc::ptr_eq(&art, &m.art)).then_some(art)
            });
            let mut children = vec![];
            for (i, c) in n.children().into_iter().flatten().enumerate() {
                let mut new = Arc::clone(c);
                update(&mut new, pick, f);
                if !Arc::ptr_eq(&new, c) {
                    children.push((i, new));
                }
            }
            let own = link_of(n).is_some_and(pick);
            if !own && mask.is_none() && children.is_empty() {
                return;
            }
            let n = Arc::make_mut(n);
            let link = match &mut n.kind {
                NodeKind::Image(image) => image.link.as_mut(),
                NodeKind::PlacedDocument(placed) => Some(&mut placed.link),
                _ => None,
            };
            if let Some(link) = link.filter(|_| own) {
                f(link);
            }
            if let (Some(art), Some(m)) = (mask, n.extras_if_any().and_then(|e| e.mask.as_mut())) {
                m.art = art;
            }
            if let Some(slots) = n.children_mut() {
                for (i, c) in children {
                    if let Some(slot) = slots.get_mut(i) {
                        *slot = c;
                    }
                }
            }
        }
        let roots = self
            .layers
            .iter_mut()
            .chain(self.symbols.iter_mut().map(|s| &mut s.art))
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| &mut p.art))
            .chain(self.mounted_art.iter_mut().map(|(n, _)| n));
        for root in roots {
            update(root, &pick, &mut f);
        }
    }

    /// Change image objects that match `pick` in layers, symbols, graph designs, patterns, and
    /// mounted art, including their opacity masks and the original pattern during pattern editing.
    /// Copy only subtrees that contain a matching image.
    pub fn update_images(&mut self, pick: impl Fn(&ImageObject) -> bool, mut f: impl FnMut(&mut ImageObject)) {
        fn holds(n: &Node, pick: &dyn Fn(&ImageObject) -> bool) -> bool {
            let mut hit = false;
            walk_all(n, &mut |c| hit |= matches!(&c.kind, NodeKind::Image(im) if pick(im)));
            hit
        }
        fn update(n: &mut Arc<Node>, pick: &dyn Fn(&ImageObject) -> bool, f: &mut dyn FnMut(&mut ImageObject)) {
            if !holds(n, pick) {
                return;
            }
            let n = Arc::make_mut(n);
            if let NodeKind::Image(im) = &mut n.kind
                && pick(im)
            {
                f(im);
            }
            if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
                update(&mut m.art, pick, f);
            }
            for c in n.children_mut().into_iter().flatten() {
                update(c, pick, f);
            }
        }
        let roots = self
            .layers
            .iter_mut()
            .chain(self.symbols.iter_mut().map(|s| &mut s.art))
            .chain(self.graph_designs.iter_mut().map(|g| &mut g.art))
            .chain(self.patterns.iter_mut().flat_map(|p| &mut p.art))
            .chain(self.pattern_edit.iter_mut().filter_map(|edit| edit.original.as_mut()).flat_map(|p| &mut p.art))
            .chain(self.mounted_art.iter_mut().map(|(n, _)| n));
        for root in roots {
            update(root, &pick, &mut f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::Affine;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![];
        image::RgbaImage::from_pixel(w, h, image::Rgba([10, 200, 30, 255])).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn image(d: &mut Document, key: &str, link: Option<LinkInfo>) -> NodeId {
        let id = d.alloc_id();
        let layer = d.layers[0].id;
        d.insert(
            Some(layer),
            0,
            Node::new(
                id,
                NodeKind::Image(Box::new(ImageObject {
                    key: key.into(),
                    width: 4,
                    height: 4,
                    xf: Affine::IDENTITY,
                    link,
                    placement: Default::default(),
                    pixels: None,
                })),
            ),
        )
        .unwrap()
    }

    /// `update_links_where` changes only the picked links, in a copy of the nodes on the way to them;
    /// the other nodes stay shared with the document it was cloned from.
    #[test]
    fn update_links_where_copies_only_the_nodes_it_changes() {
        let mut d = Document::new(10.0, 10.0);
        image(&mut d, "a", Some(LinkInfo::new("/art/a.png")));
        image(&mut d, "b", Some(LinkInfo::new("/art/b.png")));
        image(&mut d, "c", None);
        let mut copy = d.clone();
        let mut calls = 0;
        copy.update_links_where(
            |l| l.path == "/art/a.png",
            |l| {
                calls += 1;
                l.relative = Some("art/a.png".into());
            },
        );
        assert_eq!(calls, 1);
        let node = |d: &Document, key: &str| {
            d.layers[0].children().unwrap().iter().find(|n| matches!(&n.kind, NodeKind::Image(im) if im.key == key)).unwrap().clone()
        };
        let relative = |n: &Node| match &n.kind {
            NodeKind::Image(im) => im.link.as_ref().and_then(|l| l.relative.clone()),
            _ => None,
        };
        assert_eq!((relative(&node(&copy, "a")), relative(&node(&d, "a"))), (Some("art/a.png".into()), None));
        assert!(Arc::ptr_eq(&node(&copy, "b"), &node(&d, "b")) && Arc::ptr_eq(&node(&copy, "c"), &node(&d, "c")));
        assert!(!Arc::ptr_eq(&copy.layers[0], &d.layers[0]));
        // Nothing picked: nothing is copied.
        let mut same = d.clone();
        same.update_links_where(|_| false, |_| {});
        assert!(Arc::ptr_eq(&same.layers[0], &d.layers[0]));
    }

    #[test]
    fn the_placeholder_is_a_png() {
        let png = missing_placeholder().unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().width(), MISSING_SIDE);
    }

    #[test]
    fn the_see_through_placeholder_paints_its_lines_only() {
        let img = image::load_from_memory(&see_through_placeholder().unwrap()).unwrap().into_rgba8();
        assert_eq!(img.dimensions(), (MISSING_SIDE, MISSING_SIDE));
        let alpha = |x, y| img.get_pixel(x, y)[3];
        assert_eq!([alpha(0, 20), alpha(20, 20), alpha(43, 20)], [255; 3], "the frame and both diagonals");
        assert_eq!([alpha(32, 10), alpha(10, 32), alpha(22, 20)], [0; 3], "beside the lines");
    }

    #[test]
    fn a_path_string_from_older_files_reads_as_a_link() {
        let old: ImageObject = serde_json::from_str(r#"{"key":"k","width":2,"height":1,"xf":[1,0,0,1,0,0],"link":"C:\\art\\photo.png"}"#).unwrap();
        let link = old.link.unwrap();
        assert_eq!((link.path.as_str(), link.name(), link.hash.as_deref()), ("C:\\art\\photo.png", "photo.png", None));
        let new: ImageObject =
            serde_json::from_str(r#"{"key":"k","width":2,"height":1,"xf":[1,0,0,1,0,0],"link":{"path":"/a/b.png","size":9,"page":2}}"#).unwrap();
        assert_eq!(new.link, Some(LinkInfo { size: Some(9), page: Some(2), ..LinkInfo::new("/a/b.png") }));
        let none: ImageObject = serde_json::from_str(r#"{"key":"k","width":2,"height":1,"xf":[1,0,0,1,0,0]}"#).unwrap();
        assert_eq!(none.link, None);
        // Written as an object, with only what is known.
        let v = serde_json::to_value(&new).unwrap();
        assert_eq!(v["link"], serde_json::json!({"path": "/a/b.png", "size": 9, "page": 2}));
    }

    /// A classic Mac OS path is named by its last colon-separated component, and its folder is
    /// what comes before; other paths keep their `/` and `\` separators, and a name never holds
    /// one.
    #[test]
    fn a_classic_mac_path_is_named_by_its_last_component() {
        let parts = |path: &str| {
            let l = LinkInfo::new(path);
            (l.name().to_string(), l.folder().to_string())
        };
        assert_eq!(parts("Macintosh HD:Images:photo.tif"), ("photo.tif".into(), "Macintosh HD:Images".into()));
        assert_eq!(parts("Disk:photo.tif"), ("photo.tif".into(), "Disk".into()));
        assert_eq!(parts("Disk:Art/2024:a\\b.tif"), ("b.tif".into(), "Disk:Art/2024:a".into()));
        assert_eq!(parts("Disk:Images:../other.png"), ("other.png".into(), "Disk:Images:..".into()), "a name reaches no other folder");
        assert_eq!(parts("C:\\art\\photo.png"), ("photo.png".into(), "C:\\art".into()));
        assert_eq!(parts("c:/art/photo.png"), ("photo.png".into(), "c:/art".into()));
        assert_eq!(parts("/Users/a/x:y.png"), ("x:y.png".into(), "/Users/a".into()), "a POSIX name may hold a colon");
        assert_eq!(parts("./art/x:y.png"), ("x:y.png".into(), "./art".into()));
        assert_eq!(parts("..\\art\\x:y.png"), ("x:y.png".into(), "..\\art".into()));
        assert_eq!(parts("\\\\?\\C:\\art\\photo.png"), ("photo.png".into(), "\\\\?\\C:\\art".into()));
        assert_eq!(parts("file:///art/photo.png"), ("photo.png".into(), "file:///art".into()));
        assert_eq!(parts("file:/art/photo.png"), ("photo.png".into(), "file:/art".into()));
        assert_eq!(parts("assets/icon:dark.png"), ("icon:dark.png".into(), "assets".into()), "a relative path with slashes");
        assert_eq!(parts(":Images:photo.tif"), ("photo.tif".into(), ":Images".into()), "a classic path relative to its folder");
        assert_eq!(parts("/Users/a//photo.png").1, "/Users/a", "repeated separators");
        assert_eq!(parts("photo.png"), ("photo.png".into(), String::new()));
        assert_eq!(parts("C:photo.png"), ("photo.png".into(), "C".into()), "a drive-relative path has the same shape");
        assert_eq!(LinkInfo::new("Macintosh HD:Images:photo.tif").path, "Macintosh HD:Images:photo.tif", "the stored path is kept");
    }

    /// A path is relative when it starts at no root, drive, disk or scheme, and gets `/` between its folders.
    #[test]
    fn a_stored_path_is_relative_to_the_file_it_is_in_or_names_a_place_of_its_own() {
        for (path, relative) in [
            ("photo.png", Some("photo.png")),
            (r"img\2026/photo.png", Some("img/2026/photo.png")),
            (r"..\img\photo.png", Some("../img/photo.png")),
            ("./img/x:y.png", Some("./img/x:y.png")),
            ("2024:05/photo.png", Some("2024:05/photo.png")),
            (r"art:v2\photo.png", Some("art:v2/photo.png")),
            ("", None),
            ("/img/photo.png", None),
            (r"\img\photo.png", None),
            (r"\\server\img\photo.png", None),
            (r"C:\img\photo.png", None),
            (r"C:img\photo.png", None),
            ("Disk:img:photo.png", None),
            ("https://example.com/photo.png", None),
        ] {
            assert_eq!(relative_stored_path(path).as_deref(), relative, "{path}");
        }
    }

    #[test]
    fn a_reader_hashes_as_its_bytes_do() {
        // Several 64 KB reads, and none.
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        assert_eq!(hash_reader(&bytes[..]).unwrap(), hash_bytes(&bytes));
        assert_eq!((hash_reader(&b""[..]).unwrap(), hash_bytes(b"")), ("imgcbf29ce484222325".to_string(), "imgcbf29ce484222325".to_string()));
        // Within a size: the whole file at that size; one byte past it when it is longer.
        assert_eq!(hash_reader_within(&bytes[..], bytes.len() as u64).unwrap(), (hash_bytes(&bytes), bytes.len() as u64));
        assert_eq!(hash_reader_within(&bytes[..], 3).unwrap().1, 4);
    }

    #[test]
    fn large_images_get_a_small_png_preview() {
        let big = ImageBlob::new("image/png", png(600, 300)).with_proxy();
        let p = image::load_from_memory(big.proxy.as_ref().unwrap()).unwrap();
        assert_eq!((p.width(), p.height()), (256, 128));
        assert!(!big.is_proxy(), "the bytes are the full image");
        assert!(ImageBlob::new("image/png", png(40, 20)).with_proxy().proxy.is_none(), "small images keep their pixels");
        assert!(ImageBlob::new("image/png", vec![1, 2, 3]).with_proxy().proxy.is_none(), "undecodable");
    }

    /// The preview of a gray image with clear pixels is gray with alpha, so it shows a colorize paint.
    #[test]
    fn the_preview_of_a_gray_image_with_clear_pixels_stays_gray() {
        let mut full = vec![];
        image::GrayAlphaImage::from_fn(1024, 4, |x, _| if x < 512 { image::LumaA([90, 255]) } else { image::LumaA([0, 0]) })
            .write_to(&mut Cursor::new(&mut full), image::ImageFormat::Png)
            .unwrap();
        let preview = ImageBlob::png(full).with_proxy().proxy.unwrap();
        let blob = ImageBlob { proxy: Some(preview.clone()), bytes: preview, ..ImageBlob::png(vec![]) };
        assert!(blob.is_proxy() && blob.takes_colorize());
        let pixels = image::load_from_memory(&blob.bytes).unwrap();
        let image::DynamicImage::ImageLumaA8(pixels) = pixels else { panic!("stored as {:?}", pixels.color()) };
        assert_eq!((pixels.get_pixel(10, 0).0, pixels.get_pixel(200, 0).0), ([90, 255], [0, 0]));
    }

    /// A preview made from the pixels an image shows with has their colors, takes the place of the one
    /// made from the file and is kept when the image is read again; an image no larger than a preview
    /// gets none.
    #[test]
    fn a_preview_is_made_from_the_pixels_shown() {
        let shown = |w: u32, h: u32| (w, h, [200u8, 20, 30, 255].repeat((w * h) as usize));
        let big = ImageBlob::new("image/png", png(600, 300)).with_proxy().with_shown_proxy(shown(600, 300));
        let checked = big.clone().checked_with_proxy(true).unwrap();
        for blob in [&big, &checked] {
            let p = image::load_from_memory(blob.proxy.as_ref().unwrap()).unwrap().to_rgba8();
            assert_eq!((p.dimensions(), p.get_pixel(128, 64).0), ((256, 128), [200, 20, 30, 255]));
        }
        assert!(ImageBlob::new("image/png", png(256, 20)).with_shown_proxy(shown(256, 20)).proxy.is_none(), "small images keep their pixels");
    }

    /// A checked image's pixels are decoded once: the preview comes from that decode, and an image
    /// whose header reads but whose pixels don't is refused.
    #[test]
    fn a_checked_image_is_refused_when_its_pixels_cant_be_read() {
        let full = png(600, 300);
        let big = ImageBlob::new("image/png", full.clone()).checked_with_proxy(true).unwrap();
        let p = image::load_from_memory(big.proxy.as_ref().unwrap()).unwrap();
        assert_eq!((p.width(), p.height()), (256, 128));
        assert!(ImageBlob::new("image/png", full.clone()).checked_with_proxy(false).unwrap().proxy.is_none(), "no preview asked for");
        assert!(ImageBlob::new("image/png", png(40, 20)).checked_with_proxy(true).unwrap().proxy.is_none(), "small images keep their pixels");
        let cut = full[..full.len() / 2].to_vec();
        assert_eq!(image::ImageReader::new(Cursor::new(&cut)).with_guessed_format().unwrap().into_dimensions().unwrap(), (600, 300));
        assert!(ImageBlob::new("image/png", cut).checked_with_proxy(true).is_none(), "cut to half its length");
        assert!(ImageBlob::new("image/png", vec![1, 2, 3]).checked_with_proxy(false).is_none(), "not an image");
    }

    /// A checked image hands on the pixels it decoded, so they need not be decoded again.
    #[test]
    fn a_checked_image_hands_on_its_pixels() {
        let full = png(600, 300);
        let (blob, pixels) = ImageBlob::new("image/png", full.clone()).checked_with_pixels(true).unwrap();
        assert!(blob.proxy.is_some(), "the preview is made as checked_with_proxy makes it");
        assert_eq!(pixels.map(|p| p.to_rgba8()), Some(image::load_from_memory(&full).unwrap().to_rgba8()));
    }

    /// A checked image's pixels and its preview are in sRGB, converted from the gray or RGB
    /// profile its file embeds before the preview averages them; the preview carries no profile.
    /// A profile of another color space, and no profile, leave the samples as they are.
    #[test]
    fn checked_pixels_and_their_preview_are_converted_to_srgb() {
        use image::ImageDecoder;
        use vectorcraft_color::cms::{self, IccProfile, Intent};
        let side = PROXY_SIZE * 2;
        let rgb = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let cmyk = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap().to_vec();
        let raw = [200u8, 60, 40];
        let encode = |layout, pixels, icc: Option<&[u8]>| {
            let img = craft_image_codecs::Image::from_u8(side, side, layout, pixels).unwrap().with_icc(icc.map(<[u8]>::to_vec));
            let opts = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
            craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &opts).unwrap()
        };
        // The preview's first pixel and the checked pixels' first pixel.
        let preview = |bytes: Vec<u8>| {
            let (blob, pixels) = ImageBlob::new("image/png", bytes).checked_with_pixels(true).unwrap();
            let proxy = blob.proxy.expect("a preview");
            let mut decoder = image::codecs::png::PngDecoder::new(Cursor::new(proxy.as_slice())).unwrap();
            assert_eq!(decoder.icc_profile().unwrap(), None, "the preview is untagged");
            let preview_px = image::DynamicImage::from_decoder(decoder).unwrap().into_rgba8().get_pixel(0, 0).0;
            (preview_px, pixels.expect("decoded pixels").into_rgba8().get_pixel(0, 0).0)
        };
        let converted =
            |icc: &[u8], samples: &[f32]| IccProfile::from_bytes(None, icc).unwrap().to_srgb(samples, Intent::RelativeColorimetric).unwrap();
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let expected = converted(&rgb, &raw.map(|v| f32::from(v) / 255.0)).map(byte);
        assert!(expected.iter().zip(raw).any(|(a, b)| a.abs_diff(b) > 8));
        let rgb_png = |icc| encode(craft_image_codecs::ChannelLayout::Rgb, raw.repeat((side * side) as usize), icc);
        let near = |a: [u8; 4], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
        let (display, pixel) = preview(rgb_png(Some(&rgb)));
        assert!(near(display, expected), "preview {display:?}, expected {expected:?}");
        assert!(near(pixel, expected), "checked pixels {pixel:?}, expected {expected:?}");
        assert_eq!(preview(rgb_png(Some(&cmyk))), ([200, 60, 40, 255], [200, 60, 40, 255]), "a CMYK profile on RGB samples");
        assert_eq!(preview(rgb_png(None)), ([200, 60, 40, 255], [200, 60, 40, 255]), "untagged RGB samples");

        // Black and a level of 90 at half opacity, alternating: the preview averages the converted
        // levels, weighted by alpha.
        let gray = gray_profile(0x0100);
        let graya = [0u8, 255, 90, 128].repeat((side * side / 2) as usize);
        let (display, _) = preview(encode(craft_image_codecs::ChannelLayout::GrayA, graya, Some(&gray)));
        let level = |sample: f32| f32::from(byte(converted(&gray, &[sample]).iter().sum::<f32>() / 3.0));
        let expected = byte((level(0.0) * 255.0 + level(90.0 / 255.0) * 128.0) / 383.0 / 255.0);
        assert!(expected > 40, "the profile lightens the level: {expected}");
        assert!(display[..3].iter().all(|v| v.abs_diff(expected) <= 1), "preview {display:?}, expected gray level {expected}");
    }

    /// Builds a gray ICC profile with the given u8Fixed8 gamma and a D50 white point.
    fn gray_profile(gamma: u16) -> Vec<u8> {
        let mut icc = vec![0u8; 192];
        icc[..4].copy_from_slice(&192u32.to_be_bytes());
        icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
        icc[12..16].copy_from_slice(b"mntr");
        icc[16..20].copy_from_slice(b"GRAY");
        icc[20..24].copy_from_slice(b"XYZ ");
        icc[36..40].copy_from_slice(b"acsp");
        let d50 = [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D];
        for (i, v) in d50.iter().enumerate() {
            icc[68 + i * 4..72 + i * 4].copy_from_slice(&v.to_be_bytes());
        }
        icc[128..132].copy_from_slice(&2u32.to_be_bytes());
        for (i, (sig, at, len)) in [(b"kTRC", 156u32, 14u32), (b"wtpt", 172, 20)].into_iter().enumerate() {
            let e = 132 + i * 12;
            icc[e..e + 4].copy_from_slice(sig);
            icc[e + 4..e + 8].copy_from_slice(&at.to_be_bytes());
            icc[e + 8..e + 12].copy_from_slice(&len.to_be_bytes());
        }
        icc[156..160].copy_from_slice(b"curv");
        icc[164..168].copy_from_slice(&1u32.to_be_bytes());
        icc[168..170].copy_from_slice(&gamma.to_be_bytes());
        icc[172..176].copy_from_slice(b"XYZ ");
        for (i, v) in d50.iter().enumerate() {
            icc[180 + i * 4..184 + i * 4].copy_from_slice(&v.to_be_bytes());
        }
        icc
    }

    /// PNG CRC-32 (the same polynomial ZIP uses), so a hand-written header is one a decoder accepts.
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & u32::from(crc & 1 != 0).wrapping_neg());
            }
        }
        !crc
    }

    /// A PNG header and nothing else, declaring `w` × `h` 8-bit gray pixels.
    fn png_header_declaring(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut chunk = Vec::new();
        chunk.extend(b"IHDR");
        chunk.extend(w.to_be_bytes());
        chunk.extend(h.to_be_bytes());
        chunk.extend([8, 0, 0, 0, 0]);
        let crc = crc32(&chunk);
        out.extend(13u32.to_be_bytes());
        out.extend(&chunk);
        out.extend(crc.to_be_bytes());
        out
    }

    /// A linked image past the raster cap gets no proxy: the header alone decides (#3597).
    #[test]
    fn an_image_past_the_raster_cap_gets_no_proxy() {
        // 65536 × 65536 gray pixels are 4 GiB as RGBA, past the 2 GiB cap on every target.
        let huge = png_header_declaring(1 << 16, 1 << 16);
        assert!(proxy_png(&huge).is_none());
        // A header within the cap but with no image data decodes to no preview, as before.
        let truncated = png_header_declaring(600, 300);
        assert!(proxy_png(&truncated).is_none());
    }

    #[test]
    fn only_blobs_no_embedded_image_shows_are_linked_only() {
        let mut d = Document::new(100.0, 100.0);
        for k in ["a", "b", "c"] {
            d.images.insert(k.into(), ImageBlob::new("image/png", png(300, 10)).with_proxy());
        }
        image(&mut d, "a", Some(LinkInfo::new("/a.png")));
        image(&mut d, "b", Some(LinkInfo::new("/b.png")));
        image(&mut d, "b", None);
        image(&mut d, "c", None);
        assert_eq!(d.linked_only_images().into_iter().collect::<Vec<_>>(), ["a"]);
    }

    /// The preview of an image with clear pixels keeps the color of its opaque ones: the clear
    /// black beside them does not darken them, whichever way the preview is made.
    #[test]
    fn a_preview_keeps_the_color_beside_clear_pixels() {
        let mut full = vec![];
        image::RgbaImage::from_fn(1024, 4, |x, _| if x % 2 == 0 { image::Rgba([200, 30, 30, 255]) } else { image::Rgba([0, 0, 0, 0]) })
            .write_to(&mut Cursor::new(&mut full), image::ImageFormat::Png)
            .unwrap();
        for blob in [ImageBlob::png(full.clone()).with_proxy(), ImageBlob::png(full.clone()).checked_with_proxy(true).unwrap()] {
            let p = image::load_from_memory(blob.proxy.as_ref().unwrap()).unwrap().into_rgba8();
            assert_eq!(p.dimensions(), (PROXY_SIZE, 1));
            // test-lint: allow all-unguarded the preview has the width and height asserted above
            assert!(p.pixels().all(|q| q.0 == [200, 30, 30, 128]), "{:?}", p.get_pixel(0, 0));
        }
    }

    /// A PNG that says it is `w` × `h` 1-bit grey pixels (header and a stub IDAT, no rows).
    fn png_header_1bit(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let push = |out: &mut Vec<u8>, chunk: &[u8]| {
            out.extend((chunk.len() as u32 - 4).to_be_bytes());
            out.extend(chunk);
            out.extend(crc32(chunk).to_be_bytes());
        };
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend(w.to_be_bytes());
        ihdr.extend(h.to_be_bytes());
        ihdr.extend([1, 0, 0, 0, 0]);
        push(&mut out, &ihdr);
        push(&mut out, b"IDAT\x78\x9c");
        push(&mut out, b"IEND");
        out
    }

    #[test]
    fn a_gray_header_reports_the_decode_allowance() {
        let width = 16_384;
        let height = u32::try_from(crate::MAX_RASTER_ALLOC / 4 / u64::from(width)).unwrap();
        let within = ImageBlob::png(png_header_1bit(width, height));
        let over = ImageBlob::png(png_header_1bit(width, height + 1));
        assert!(!within.exceeds_decode_limit());
        assert!(over.exceeds_decode_limit());
    }

    /// A header-only 23,170 × 23,170 1-bit gray PNG is within the 2 GiB RGBA allowance, so Place
    /// decodes it and must refuse it (no pixel rows). 23,171 × 23,170 is past the allowance and is
    /// kept unread, not refused. craft-image-codecs reports the cut-short file as LimitExceeded
    /// (its decompression-bomb guard); that is still "pixels can't be read", not "past the allowance".
    #[test]
    fn a_gray_header_within_the_allowance_is_unreadable() {
        let within = png_header_1bit(23_170, 23_170);
        let over = png_header_1bit(23_171, 23_170);
        assert!(crate::decode::decode_within(&within, crate::MAX_RASTER_ALLOC).is_err(), "header-only within the allowance");
        assert!(matches!(crate::decode::decode_within(&over, crate::MAX_RASTER_ALLOC), Ok(None)), "past the allowance is not decoded");
        assert!(ImageBlob::new("image/png", within).checked_with_pixels(false).is_none(), "Place refuses the file");
        let (_, pixels) = ImageBlob::new("image/png", over).checked_with_pixels(false).expect("past the allowance is kept unread");
        assert!(pixels.is_none());
    }
}
