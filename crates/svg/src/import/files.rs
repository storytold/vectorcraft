//! Files `<image>` elements link to (`href="photo.png"`, `file:///…`): read before usvg runs,
//! through [`ImportOptions::read`], relative paths from [`ImportOptions::folder`]. A raster file
//! stays a linked image ([`LinkInfo`]); an SVG file becomes vector art. One that can't be read
//! (missing, remote, not an image) becomes a placeholder that keeps the link and its place, so it
//! can be relinked, and a warning.
//!
//! A linked SVG file's own `<image>` links are read the same way, relative paths from that file's
//! folder, within the same limits, which grow with the length of the linked files
//! ([`chunks::add_file`]). An href that leads back to an SVG file showing it gets the
//! placeholder and a warning. An image left out for the limits gives a limit warning, which also
//! covers an `<feImage>` in the same file with that href.
//!
//! A raster image, linked or a data URL, whose orientation (EXIF, or a TIFF's Orientation tag)
//! turns or flips its pixels is turned before usvg gets it, so it is sized, fitted and stored as
//! it is shown.
//!
//! usvg decodes a data URL each time it converts the element holding it, a `<use>` copy
//! included, before the resolver sees it. So before usvg reads an SVG (the imported one, and
//! each SVG image), each `<image>` and `<feImage>` href that is a data URL is changed to a key,
//! and the resolver decodes the URL once, the first time a key comes, within what the data URLs
//! may decode to together ([`MAX_DATA_URL_BYTES`]); every later use of it gets the same image.
//!
//! A filter kept as an effect shows only the images it holds, so the raster files the `<feImage>`s
//! of the imported SVG's filters link to are read as the ones its `<image>`s link to are, and written
//! into the filters as data URLs ([`Files::hold_filter_files`]). Only files in the SVG's own folder
//! are, and a warning names them: their bytes go where the document goes. No file is read for the link
//! of an `<feImage>` in an SVG image, whose filters aren't kept.
//!
//! An image usvg asks for that comes in as nothing gives a warning, one for each reason however many
//! images it leaves out ([`Files::left_out`]). So do the `<use>`s that link to art outside the SVG they
//! are in, one for all of them. A linked SVG counts once by file identity, using its largest count
//! if it is shown in several places. The imported SVG and SVG data URLs count once per text hash.

use std::any::Any;
use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use usvg::{ImageHrefResolver, ImageKind, roxmltree};
use vectorcraft_doc::cmyk::{TooLarge, image_format};
use vectorcraft_doc::links::missing_placeholder;
use vectorcraft_doc::{LinkInfo, SvgFilter};

use super::circles::{Images, Usage};
use super::gradients::Gradients;
use super::prepass::mixing_in_image;
use super::{Edits, budget, circles, colors, depth, href, links, variables};
use crate::chunks::{self, FileCredit, FileLength, Past, Room};
use crate::{ImportOptions, MAX_ELEMENT_DEPTH, MAX_SVGZ, SvgError, fnv1a};

// Each of these limits holds for each chunk of the imported SVG ([`chunks`]).

/// Most nested SVG images an imported SVG may decode for each chunk of it (#3564).
pub const MAX_NESTED_SVG_IMAGES: usize = 256;

/// Most nested SVG images an imported SVG may read for each chunk of it, decoded or not: each one read is
/// checked and parsed, and an image that fails is read again wherever it is shown.
pub const MAX_NESTED_SVG_READS: usize = 1024;

/// Most bytes of nested SVG image text an imported SVG may read for each chunk of it, decoded or not, all
/// reads together, with what is written into the images' text before usvg reads it.
pub const MAX_NESTED_SVG_TEXT: u64 = 512 << 20;

/// Most bytes the image data URLs an imported SVG shows may decode to for each chunk of it, those in its
/// SVG images included, all together; each URL is decoded once, however often it is shown.
pub const MAX_DATA_URL_BYTES: u64 = 512 << 20;

/// Most bytes for the files that an imported SVG's filters link to: the bytes read, whether or not a
/// filter can hold the file, the data URLs written into the filters in use, once for each `<feImage>`
/// that links to the file, and those in the objects' effects, once for each object that has the filter
/// ([`super::filter_budget`]). In the objects' effects, all the pictures of a filter longer than
/// [`SvgFilter::MAX_XML`] count.
pub(in crate::import) const MAX_FILTER_FILES: usize = 64 << 20;

/// How many times the bytes of a file that a filter links to are in memory while its data URL is made: the bytes,
/// and three texts a third longer ([`FilterFile::data_url`]).
const FILTER_FILE_COPIES: u64 = 5;

/// Most paths looked for because an imported SVG's filters link to them, found or not.
const MAX_FILTER_PATHS: usize = 1024;

/// The start of the warning about the files embedded in filters, whose names follow it.
pub(in crate::import) const EMBEDDED_IN_FILTERS: &str = "images linked from filters are embedded in the document: ";

/// Most files that the warning about the files embedded in filters names.
const MAX_NAMED: usize = 10;

/// The warning for TIFF images whose extra channels, those besides one alpha channel, aren't shown.
pub(in crate::import) const EXTRA_CHANNELS: &str = "extra channels of TIFF images aren't shown";

/// The warning for images that there isn't the memory for.
pub(in crate::import) const NO_MEMORY: &str = "images were left out: they are too large for the available memory";

/// The warning for SVG images that nest too deep in the SVGs around them.
pub(in crate::import) fn too_deep() -> String {
    format!("SVG images were left out: with the SVGs around them, their elements nest more than {MAX_ELEMENT_DEPTH} deep")
}

/// The warning for files linked from filters that the filters can't hold.
pub(in crate::import) const LINKED_FROM_FILTER: &str = "images linked from filters were left out: a filter shows only the images it holds";

/// The warning for a linked SVG file that is shown without the files it links to, as its elements or styles
/// were past the import's limits when it was read.
const SKIPPED_LINKS: &str =
    "images linked from linked SVG files were left out: the SVG files that link to them were past the import's limits when they were read";

/// The warning for objects whose filters' pictures would pass [`MAX_FILTER_FILES`].
pub(in crate::import) const TOO_MANY_PICTURES: &str =
    "filters were left out: the pictures in the filters of all objects take too much memory together";

/// What a data URL's key starts with, the URL's number following it.
const DATA_URL_KEY: &str = "vectorcraft-data-url-";

/// The data URL written for a link of an `<feImage>` that its other link wins over, so that the filter
/// holds no link to a file, and for the images in art copied from another file that nothing draws.
pub(in crate::import) const NO_IMAGE: &str = "data:image/png,";

/// The files an SVG's images link to.
#[derive(Default)]
pub(in crate::import) struct Files {
    /// What usvg gets for each linked href.
    sources: HashMap<String, Source>,
    /// The SVG images usvg is reading, innermost last: a linked SVG file, whose own links an href
    /// inside it is looked up in, or `None` for a data URL.
    within: Mutex<Vec<Option<Arc<SvgFile>>>>,
    /// The link of each linked raster or placeholder, by the address of the bytes usvg got. No other bytes get
    /// the address while the weak reference is here, also once these are dropped with the file they are in.
    links: HashMap<usize, (Weak<Vec<u8>>, Linked)>,
    /// The warning of each placeholder and the path its link keeps, in the order warned of.
    pub(in crate::import) placeholders: Vec<(String, String)>,
    /// An SVG image had text (which isn't imported).
    text: AtomicBool,
    /// How deep the SVGs around the SVG image being read nest, added up: usvg reads an SVG image
    /// while it reads the SVG showing it, on the same stack, so one cap ([`MAX_ELEMENT_DEPTH`])
    /// holds for them all.
    depth: AtomicUsize,
    /// The bytes the SVGZ images (data and files) unpacked to so far, whether or not they
    /// decoded: together they unpack to at most [`Room::unpacked`], however they nest.
    unpacked: AtomicU64,
    /// An SVG image was left out for nesting too deep in the SVGs around it.
    too_deep: AtomicBool,
    /// An SVG image was left out for a circle of patterns, masks, clip paths, filters or markers.
    endless: AtomicBool,
    /// An SVGZ image was left out for unpacking past what the SVGZ images may.
    too_big: AtomicBool,
    /// How many nested SVG images were decoded so far.
    svg_images: AtomicUsize,
    /// SVG images were left out for exceeding [`MAX_NESTED_SVG_IMAGES`].
    too_many_svg_images: AtomicBool,
    /// How many nested SVG images were read so far, decoded or not.
    svg_reads: AtomicUsize,
    /// The bytes of text those reads took, with what changing it before usvg reads it added.
    svg_text: AtomicU64,
    /// SVG images were left out for exceeding [`MAX_NESTED_SVG_READS`] or [`MAX_NESTED_SVG_TEXT`].
    too_much_svg_read: AtomicBool,
    /// The SVG being read, or one that shows it, can scale its images unevenly ([`Files::note_stretching`]).
    stretches: AtomicBool,
    /// Images are left out because the limits on reading linked files prevent reading or decoding them.
    too_much_linked: AtomicBool,
    /// The identity of each linked SVG file and the hrefs of its images left out for the linked-file
    /// limits. A filter in the same file can ask for one of these hrefs without adding a warning.
    capped_links: HashSet<(Arc<str>, Arc<str>)>,
    /// The PNGs usvg got that were written here from pixels that were read, by address (kept here
    /// too, so the address stays its own), each with the CMYK TIFF stored in its place, if any.
    converted: Mutex<HashMap<usize, (Bytes, Option<Bytes>)>>,
    /// The data URLs changed to keys before usvg read them.
    data: Mutex<DataUrls>,
    /// The bytes the image data URLs decoded to so far, whether or not they are images.
    data_bytes: AtomicU64,
    /// Images were left out for their data URLs decoding past [`MAX_DATA_URL_BYTES`].
    too_much_data: AtomicBool,
    /// Images were left out for want of the memory for their samples, or for more pixels than may be
    /// decoded.
    no_memory: AtomicBool,
    /// TIFF images usvg used have extra channels that aren't shown.
    extra_channels: AtomicBool,
    /// Data URLs were left out: not a whole data URL, or data that isn't an image VectorCraft reads.
    unreadable: AtomicBool,
    /// SVG images were left out for data that can't be read as SVG.
    unreadable_svg: AtomicBool,
    /// SVG images were left out for a width or height usvg can't use, 0 included.
    no_size: AtomicBool,
    /// SVG images were left out for a filter whose size overflows ([`super::convolve_matrices_ok`]).
    overflowing_filter: AtomicBool,
    /// Images linked from SVG data URLs were left out: such an SVG has no folder to read files from,
    /// and holds no image at the link.
    not_held: AtomicBool,
    /// Files that the `<feImage>`s of filters link to were left out.
    linked_from_filter: AtomicBool,
    /// An image was left out as the linked SVG file showing it was past a limit when it was read ([`SKIPPED_LINKS`]).
    skipped_links: AtomicBool,
    /// The bytes of the data URLs of files that the filters in use hold so far, each filter's its own.
    held_by_filters: AtomicUsize,
    /// The largest count of `<use>`s that link to art outside each SVG.
    outside: Mutex<HashMap<Holder, usize>>,
    /// What usvg makes of the SVG and of the SVG images read so far, all together ([`budget`]):
    /// elements, bytes of copied style values, selector tests, and the elements made and read
    /// converting patterns, masks, clip paths, filters and markers.
    spent: Mutex<budget::Cost>,
    /// What usvg does with the images of the SVG being read ([`circles::measure`]).
    images: Mutex<Images>,
    /// What it does with the image it last asked for.
    asked: Mutex<Option<Usage>>,
    /// Why an SVG image refused the whole SVG: what usvg would make of it is past [`budget`]'s
    /// limits. The first one.
    refused: Mutex<Option<SvgError>>,
    /// The hash of the link or data URL of each image usvg got ([`Files::note_image`]), once for each time. An
    /// image that is left out takes those in it along.
    images_in: Mutex<Vec<u64>>,
    /// What the import has to know of each SVG image read.
    known: Mutex<Known>,
    /// The colors of SVG images that can't be read, where there is no other.
    unread_colors: Mutex<colors::Unread>,
    /// The warnings about changes to SVG images.
    changes: Mutex<Vec<String>>,
}

/// The identity of the SVG that holds a `<use>`, by file for linked SVGs and by text hash otherwise.
#[derive(PartialEq, Eq, Hash)]
enum Holder {
    File(Arc<str>),
    Text(u64),
}

/// The hrefs changed to keys, by number: an href's key is [`DATA_URL_KEY`] and its number.
#[derive(Default)]
struct DataUrls {
    /// The number of each href.
    numbers: HashMap<Arc<str>, usize>,
    /// The links of `<feImage>`s to files that no filter holds: a filter kept as an effect shows only
    /// the images it holds ([`vectorcraft_effects::svg_filter::check`]).
    links_from_filters: HashSet<Arc<str>>,
    /// Each href: a data URL, then what it decoded to, or a link.
    urls: Vec<DataUrl>,
    /// Each href as the filters kept as effects hold it ([`Files::data_href`]): as it was written, or
    /// the data URL of the file it links to ([`Files::hold_filter_files`]).
    hrefs: Vec<Arc<str>>,
    /// The numbers of the data URLs that [`Files::data_href`] gave.
    given: HashSet<usize>,
}

impl DataUrls {
    /// The number of a new href, `url`, that filters hold as `href`.
    fn add(&mut self, href: Arc<str>, url: DataUrl) -> usize {
        let n = self.urls.len();
        self.hrefs.push(href);
        self.urls.push(url);
        n
    }
}

/// The link of an `<feImage>` to a file.
struct FilterLink<'a> {
    href: &'a str,
    /// Where its value is in the text.
    range: Range<usize>,
    /// Where the element's other link is, which `href` wins over.
    unread: Vec<Range<usize>>,
}

impl<'a> FilterLink<'a> {
    /// The link of element `n`; `None` when it isn't an `<feImage>`, or shows a data URL or an element.
    fn of(n: roxmltree::Node<'a, '_>) -> Option<Self> {
        if !n.has_tag_name((super::SVG_NS, "feImage")) {
            return None;
        }
        let link = super::server_transform::href(n).filter(|a| links_to_file(a.value()))?;
        let range = link.range_value();
        let unread = n.attributes().filter(is_href).map(|a| a.range_value()).filter(|r| *r != range).collect();
        Some(FilterLink { href: link.value(), range, unread })
    }
}

/// A raster file that filters link to, as usvg gets it.
struct FilterFile {
    kind: RasterKind,
    bytes: Bytes,
    mime: &'static str,
    /// Its path in the SVG's folder.
    name: Arc<str>,
    /// Whether it has extra channels that aren't shown.
    extra_channels: bool,
    /// Its data URL, once a filter can hold it.
    url: Option<Arc<str>>,
}

impl FilterFile {
    /// File `name`, whose bytes usvg gets as `bytes`, with whether it has `extra_channels` that aren't
    /// shown; `None` when its data URL is longer than a filter may be.
    fn of(kind: RasterKind, bytes: Bytes, name: Arc<str>, extra_channels: bool) -> Option<Self> {
        let image = kind(bytes.clone());
        let (_, mime) = super::importer::raster(&image)?;
        let file = FilterFile { kind, bytes, mime, name, extra_channels, url: None };
        (file.length() <= SvgFilter::MAX_PICTURES).then_some(file)
    }

    /// How long its data URL is ([`FilterFile::data_url`]).
    fn length(&self) -> usize {
        let base64 = self.bytes.len().div_ceil(3).saturating_mul(4);
        base64.saturating_add("data:;base64,".len() + self.mime.len())
    }

    /// Its data URL, made once.
    fn data_url(&mut self) -> Arc<str> {
        let url = || Arc::from(format!("data:{};base64,{}", self.mime, crate::base64_encode(&self.bytes)));
        self.url.get_or_insert_with(url).clone()
    }
}

/// The files that filters link to, as they are read.
struct FilterFiles {
    /// The SVG's absolute folder before resolving symbolic links.
    given_folder: Option<PathBuf>,
    /// The SVG's folder, with its links and `..` resolved; `None` when there is none to read from.
    folder: Option<PathBuf>,
    /// The file at each path looked for, with links and `..` resolved; `None` when there is none in the
    /// SVG's folder.
    found: HashMap<String, Option<PathBuf>>,
    /// Each file found; `None` for one that no filter can hold.
    read: HashMap<PathBuf, Option<FilterFile>>,
    left: usize,
    /// The bytes of the files that an `<image>` had read, which aren't taken off `left`.
    reused: u64,
}

impl FilterFiles {
    /// Those of an SVG in `folder`, none read yet.
    fn of(folder: Option<&str>) -> Self {
        let given_folder = folder.and_then(|folder| {
            let folder = Path::new(folder);
            if folder.is_absolute() { Some(folder.to_path_buf()) } else { std::path::absolute(folder).ok() }
        });
        let folder = folder.and_then(|folder| std::fs::canonicalize(folder).ok());
        FilterFiles { given_folder, folder, found: HashMap::new(), read: HashMap::new(), left: chunks::count(MAX_FILTER_FILES), reused: 0 }
    }

    /// The file at `path`, and its path in the SVG's folder; `None` when it isn't a file in that folder or
    /// its subfolders, or when more than [`MAX_FILTER_PATHS`] paths for each chunk are looked for. A path that isn't in the
    /// folder by its text isn't looked for, also when it names the folder by a short name or by a symbolic
    /// link.
    fn find(&mut self, path: &str) -> Option<(PathBuf, Arc<str>)> {
        let folder = self.folder.as_deref()?;
        let looked_for = self.found.len();
        let file = match self.found.entry(path.to_string()) {
            Entry::Occupied(file) => file.into_mut(),
            Entry::Vacant(_) if looked_for >= chunks::count(MAX_FILTER_PATHS) => return None,
            Entry::Vacant(place) => {
                let path = Path::new(path);
                if !path_in_folder(path, self.given_folder.as_deref()?) && !path_in_folder(path, folder) {
                    return None;
                }
                place.insert(std::fs::canonicalize(path).ok().filter(|f| f.starts_with(folder) && f.is_file()))
            }
        };
        let file = file.clone()?;
        let steps: Vec<_> = file.strip_prefix(folder).ok()?.iter().map(|step| step.to_string_lossy()).collect();
        let name = Arc::from(steps.join("/"));
        Some((file, name))
    }
}

/// Is the absolute `path` in the absolute `folder` by its text, with `.` and `..` resolved? No file is
/// looked for. The case of letters is ignored, as it is where file names have none: the path that
/// [`FilterFiles::find`] resolves then decides.
fn path_in_folder(path: &Path, folder: &Path) -> bool {
    fn steps(path: &Path) -> Vec<Component<'_>> {
        let mut steps = Vec::new();
        for step in path.components() {
            match step {
                Component::CurDir => {}
                Component::ParentDir => {
                    if matches!(steps.last(), Some(Component::Normal(_))) {
                        steps.pop();
                    }
                }
                _ => steps.push(step),
            }
        }
        steps
    }

    fn same(a: Component<'_>, b: Component<'_>) -> bool {
        fn same_name(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> bool {
            a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
        }

        #[cfg(windows)]
        if let (Component::Prefix(a), Component::Prefix(b)) = (a, b) {
            use std::path::Prefix;

            return match (a.kind(), b.kind()) {
                (Prefix::Disk(a) | Prefix::VerbatimDisk(a), Prefix::Disk(b) | Prefix::VerbatimDisk(b)) => a == b,
                (Prefix::UNC(a, share_a) | Prefix::VerbatimUNC(a, share_a), Prefix::UNC(b, share_b) | Prefix::VerbatimUNC(b, share_b)) => {
                    same_name(a, b) && same_name(share_a, share_b)
                }
                (a, b) => a == b,
            };
        }
        match (a, b) {
            (Component::Normal(a), Component::Normal(b)) => same_name(a, b),
            (a, b) => a == b,
        }
    }

    if !path.is_absolute() || !folder.is_absolute() {
        return false;
    }
    let path = steps(path);
    let folder = steps(folder);
    path.len() >= folder.len() && path.into_iter().zip(folder).all(|(a, b)| same(a, b))
}

/// Does the header of raster `bytes` give more pixels than the images of a filter may have
/// ([`vectorcraft_effects::svg_filter::MAX_IMAGE_PIXELS`])?
fn too_many_pixels(bytes: &[u8]) -> bool {
    let layout = craft_image_codecs::detect(bytes).and_then(|kind| vectorcraft_doc::decode::decoded_layout(bytes, kind));
    layout.is_some_and(|(w, h, _)| u64::from(w) * u64::from(h) > vectorcraft_effects::svg_filter::MAX_IMAGE_PIXELS)
}

/// The warning that the files `names` are embedded in the filters of the objects, naming at most
/// [`MAX_NAMED`]; `None` when there are none.
pub(in crate::import) fn embedded_note(names: &BTreeSet<&str>) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let n = names.len().saturating_sub(MAX_NAMED);
    // test-lint: allow silent-cut the text ends with how many more files there are
    let names = names.iter().take(MAX_NAMED).copied().collect::<Vec<&str>>().join(", ");
    Some(if n > 0 { format!("{EMBEDDED_IN_FILTERS}{names} and {n} more") } else { format!("{EMBEDDED_IN_FILTERS}{names}") })
}

enum DataUrl {
    Encoded(Arc<str>),
    /// What it decoded to, and the hash of the URL.
    Decoded(Decoded, u64),
    /// The file that an `<feImage>` links to, its path in the SVG's folder, whether it has extra
    /// channels that aren't shown, and whether usvg asked for it, as it does for the filters that
    /// something uses.
    File {
        image: Decoded,
        name: Arc<str>,
        extra_channels: bool,
        asked: bool,
    },
    /// A link that starts as a key does, looked up as it is.
    Link(Arc<str>),
}

/// What a data URL decoded to, as usvg gets it.
#[derive(Clone)]
enum Decoded {
    Raster(RasterKind, Bytes),
    /// SVG text (unpacked when it was SVGZ), read where it is shown ([`Files::svg`]).
    Svg(Arc<str>),
    /// Not an image VectorCraft reads, or left out.
    Nothing,
}

/// Encoded image bytes, shared.
type Bytes = Arc<Vec<u8>>;

/// Raster bytes as usvg gets them.
struct Shown {
    kind: RasterKind,
    bytes: Arc<Vec<u8>>,
    /// Whether these bytes are a PNG written from decoded pixels.
    converted: bool,
    /// The CMYK TIFF stored in their place: a turned CMYK image's inks, turned.
    cmyk: Option<Vec<u8>>,
    /// Whether the file has extra channels that aren't shown.
    extra_channels: bool,
}

/// How usvg holds the bytes of a raster of one format (`ImageKind::PNG`…).
type RasterKind = fn(Arc<Vec<u8>>) -> ImageKind;

#[derive(Clone)]
enum Source {
    /// A raster file as usvg reads it, with whether it has extra channels that aren't shown.
    Raster(RasterKind, Arc<Vec<u8>>, bool),
    /// An SVG file, parsed by usvg as an image.
    Svg(Arc<SvgFile>),
}

/// A linked SVG file as usvg reads it.
struct SvgFile {
    /// The file's identity, shared by links to the same file.
    id: Arc<str>,
    /// Its text (unpacked when it is SVGZ), placeholders stretched to their boxes.
    text: Arc<str>,
    /// What usvg gets for each href its own `<image>` elements link to.
    sources: HashMap<String, Source>,
    /// Image links skipped when measuring the file failed.
    skipped_links: HashSet<Arc<str>>,
}

/// What was read of the files `<use>` elements link to ([`linked_uses`](super::linked_uses)), which
/// counts toward the limits on linked files.
#[derive(Default)]
pub(in crate::import) struct Spent {
    /// How many files were asked for.
    pub files: usize,
    /// The bytes of the files and of what was made of them.
    pub text: u64,
    /// The bytes SVGZ files unpacked to.
    pub unpacked: AtomicU64,
    /// The links of the images in the art of those files, read as those of linked SVG files are.
    pub images: HashSet<String>,
    /// The text of the imported SVG while its own file isn't known.
    pub own: Option<OwnText>,
}

/// The text of the imported SVG when only the folder of its file is known. The first file there with this text
/// is taken as that file, whose length the drawing has already.
#[derive(Clone, Copy)]
pub(in crate::import) struct OwnText {
    len: usize,
    hash: u64,
}

impl OwnText {
    /// `None` when the file of `svg` is known or `svg` shows no linked image.
    pub(in crate::import) fn of(svg: &str, opts: &ImportOptions) -> Option<Self> {
        let is_needed = opts.file.is_none() && opts.read.is_some() && svg.contains("image");
        is_needed.then(|| Self { len: svg.len(), hash: fnv1a(svg.as_bytes()) })
    }

    /// Is `file`, with this `text`, the file of the imported SVG, which is in `folder`?
    fn is_of(&self, file: &str, text: &str, folder: Option<&str>) -> bool {
        text.len() == self.len && is_beside(file, folder) && fnv1a(text.as_bytes()) == self.hash
    }
}

/// Is `file` in `folder`, that of the imported SVG?
pub(in crate::import) fn is_beside(file: &str, folder: Option<&str>) -> bool {
    let beside = target("-", folder).1;
    beside.is_some_and(|beside| Path::new(&beside).parent() == Path::new(file).parent())
}

/// Is the root of `xml` an `<svg>`?
pub(in crate::import) fn is_svg(xml: &roxmltree::Document) -> bool {
    let root = xml.root_element().tag_name();
    root.name() == "svg" && matches!(root.namespace(), None | Some(super::SVG_NS))
}

/// Can the SVG image `xml` be shown at its size? usvg refuses one whose `width` or `height` is 0 or less.
fn svg_has_size(xml: &roxmltree::Document) -> bool {
    let root = xml.root_element();
    let is_side = |name: &str| root.attribute(name).and_then(|v| v.parse::<svgtypes::Length>().ok()).is_none_or(|side| side.number > 0.0);
    is_side("width") && is_side("height")
}

impl Clone for Spent {
    fn clone(&self) -> Self {
        let unpacked = AtomicU64::new(self.unpacked.load(Ordering::Relaxed));
        Spent { files: self.files, text: self.text, unpacked, images: self.images.clone(), own: self.own }
    }
}

/// The state of [`Files::read`] across the SVG files it reads the links of.
struct Reading<'a, 'w> {
    opts: &'a ImportOptions<'a>,
    warnings: &'w mut Vec<String>,
    /// The placeholder's bytes, made once.
    placeholder: Option<Option<Vec<u8>>>,
    /// What each file read gave, by the file: hrefs spelled differently (`a.png`, `./a.png`,
    /// `%61.png`), and in different SVG files, share one read and one copy of its bytes. Only an
    /// SVG file whose art depends on where it is shown ([`Reading::placed`]) isn't kept, and a
    /// raster read past the limits, which is left out.
    by_file: HashMap<String, Outcome>,
    /// The SVG files whose links are being read, innermost last, by [`identity`].
    active: Vec<Arc<str>>,
    /// What the file being read gives depends on where it is shown: a link inside it led back to
    /// an SVG file around it, or an SVG file inside it nests too deep there for its links to be
    /// read.
    placed: bool,
    /// How many linked SVG files were read for their links, and the bytes of every linked SVG
    /// file read and of every file read for the links of a linked SVG file. Rasters the imported
    /// SVG links to aren't counted.
    svg_reads: usize,
    svg_text: u64,
    /// The bytes that placeholders added to the texts of linked SVG files. They don't count toward
    /// [`MAX_NESTED_SVG_TEXT`], but past one chunk's they need their memory too.
    added: u64,
    /// The links of the imported SVG that count as those of a linked SVG file ([`Spent::images`]).
    copied: HashSet<String>,
    /// The address ([`key`]) of the bytes of each of the placeholders noted ([`Files::placeholders`]).
    stand_ins: Vec<usize>,
    /// The placeholders in linked SVG files that were let go, by address: the warning and the path of each. A
    /// linked SVG file in one of those can still be shown by another ([`Files::note_again`]).
    let_go: Vec<(usize, (String, String))>,
    /// What the linked SVG files measured for their links make, all together ([`budget`]); of one
    /// past what is left, the selector tests it made.
    measured: budget::Cost,
    /// The text of the imported SVG while its own file isn't known ([`Spent::own`]).
    own: Option<OwnText>,
}

impl Reading<'_, '_> {
    /// Keeps `credit`, the length that SVG file `file`, with `text`, added to the drawing ([`chunks::add_file`]),
    /// and gives that length. The file of the imported SVG itself adds nothing, as its text counts already.
    fn keep_credit(&mut self, credit: FileCredit, file: &str, text: &str) -> Option<FileLength> {
        let folder = self.opts.folder;
        if self.own.take_if(|own| own.is_of(file, text, folder)).is_some() {
            credit.mark_counted();
            return None;
        }
        let length = credit.length();
        credit.keep();
        Some(length)
    }

    /// The files read for links passed [`MAX_NESTED_SVG_READS`] or [`MAX_NESTED_SVG_TEXT`] for each chunk.
    fn spent(&self) -> bool {
        self.svg_reads > chunks::count(MAX_NESTED_SVG_READS) || self.svg_text > chunks::most(MAX_NESTED_SVG_TEXT)
    }

    /// Whether there is the memory for `more` bytes, the last ones of what was read and added.
    fn has_memory(&self, more: u64) -> bool {
        chunks::has_memory(self.svg_text.saturating_add(self.added), MAX_NESTED_SVG_TEXT, more)
    }
}

/// What reading a linked file gave: what usvg gets, or why it can't be read.
#[derive(Clone)]
struct Outcome {
    source: Result<Source, &'static str>,
    /// An SVG file whose own links weren't read, past [`Reading::spent`]: inside a linked SVG
    /// file it is left out, and where the imported SVG links to it, it is shown without them.
    capped: bool,
}

impl Outcome {
    fn not_read(why: &'static str) -> Self {
        Outcome { source: Err(why), capped: false }
    }

    fn shown(source: Source) -> Self {
        Outcome { source: Ok(source), capped: false }
    }
}

/// The href of `<image>` element `n`, unless it is a data URL.
fn file_href<'a>(n: roxmltree::Node<'a, '_>) -> Option<&'a str> {
    href(n).filter(|h| !is_data(h))
}

/// Is href `h` a data URL, whole or not? The scheme is read in any case, after any white space and
/// control characters, and without the tabs and line breaks in it, which URLs ignore
/// (<https://url.spec.whatwg.org/#url-parsing>).
pub(super) fn is_data(h: &str) -> bool {
    let h = h.trim_start_matches(|c: char| c <= ' ' || c.is_whitespace());
    !matches!(data_url::DataUrl::process(h), Err(data_url::DataUrlError::NotADataUrl))
}

/// Adds `length` to `held` when that stays within [`MAX_FILTER_FILES`] for each chunk and there is the
/// memory for it.
fn add_within_limit(held: &AtomicUsize, length: usize) -> Result<(), Past> {
    let all = held.load(Ordering::Relaxed).saturating_add(length);
    chunks::fits(all as u64, MAX_FILTER_FILES as u64, length as u64)?;
    held.store(all, Ordering::Relaxed);
    Ok(())
}

/// Does the href `h` of an `<feImage>` link to a file: not a data URL, nor an element of the SVG?
fn links_to_file(h: &str) -> bool {
    circles::outside::is_outside(h) && !is_data(h)
}

/// Is `a` an `href` or an `xlink:href`?
fn is_href(a: &roxmltree::Attribute) -> bool {
    a.name() == "href" && matches!(a.namespace(), None | Some(budget::XLINK_NS))
}

/// The identity of an SVG file: its path with links and `..` resolved, or the path as given when
/// that can't be found.
pub(super) fn identity(file: &str) -> Arc<str> {
    std::fs::canonicalize(file).map_or_else(|_| Arc::from(file), |p| Arc::from(p.to_string_lossy().as_ref()))
}

/// A linked raster image (or the placeholder of a missing one).
pub(in crate::import) struct Linked {
    pub link: LinkInfo,
    /// The file wasn't read: the bytes are a placeholder.
    pub missing: bool,
}

/// `s` with `%XX` escapes decoded (an href is a URL).
pub(crate) fn percent_decoded(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let hex = tail
            .get(..2)
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) if b == b'%' => {
                out.push(v);
                rest = tail.get(2..).unwrap_or_default();
            }
            _ => {
                out.push(b);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where href `h` points: the path its link keeps, and the file to read when it may be read (a
/// local file, or one on the network share the SVG is on). A relative path is taken from
/// `folder`, the SVG's own, made absolute against the working directory when it isn't; without
/// a folder, only absolute paths are read (see `craft_docpath`). The link keeps the path as
/// written (decoded) when the folder does not change the path it resolves to, and the path found
/// when it does (a relative path, or on Windows a path rooted without a drive); the link of a
/// `file:` URL keeps the path it names.
pub(super) fn target(h: &str, folder: Option<&str>) -> (String, Option<String>) {
    let h = h.trim();
    // `craft_docpath` decodes a `file:` URL itself; any other href is decoded here, once.
    let file_url = h.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("file:"));
    let stored = if file_url { h.to_string() } else { percent_decoded(h) };
    if !file_url && stored.contains("://") {
        return (stored, None);
    }
    // Resolved as a document inside `folder`: only the folder is used.
    let document = folder.map(|f| {
        let f = Path::new(f);
        if f.is_absolute() { f.to_path_buf() } else { std::path::absolute(f).unwrap_or_else(|_| f.to_path_buf()) }.join("-")
    });
    match craft_docpath::resolve(&stored, document.as_deref()) {
        Ok(path) => {
            let file = craft_docpath::resolve_absolute(&stored, document.as_deref()).ok().map(|p| p.to_string_lossy().into_owned());
            let as_written = !file_url && craft_docpath::resolve(&stored, None).as_ref() == Ok(&path);
            let link = if as_written { stored } else { path.to_string_lossy().into_owned() };
            (link, file)
        }
        Err(_) => (stored, None),
    }
}

/// The address of image bytes, to find their link again.
fn key(bytes: &Arc<Vec<u8>>) -> usize {
    Arc::as_ptr(bytes) as usize
}

impl Files {
    /// Read the files the `<image>` elements and the filters of `xml` (the text `svg`) link to.
    /// Placeholders stretch to the image's box (`preserveAspectRatio="none"`), which the file fills
    /// once relinked. The data URLs of its images, and the links of its filters to the files read
    /// for them, are changed to keys ([`Files::take_data_urls`]). `before` is what was read of linked
    /// files already.
    pub(in crate::import) fn read(
        svg: &str,
        xml: &roxmltree::Document,
        opts: &ImportOptions,
        before: Spent,
        edits: &mut Edits,
        warnings: &mut Vec<String>,
    ) -> Self {
        let mut files = Files { unpacked: before.unpacked, ..Files::default() };
        let mut reading = Reading {
            opts,
            warnings,
            placeholder: None,
            by_file: HashMap::new(),
            active: vec![],
            placed: false,
            svg_reads: before.files,
            svg_text: before.text,
            added: 0,
            copied: before.images,
            stand_ins: vec![],
            let_go: vec![],
            measured: budget::Cost::default(),
            own: before.own,
        };
        files.sources = files.links_of(svg, xml, opts.folder, None, edits, &mut reading);
        let held = files.hold_filter_files(svg, xml, &reading);
        files.take_data_urls(xml, &held, edits);
        files
    }

    /// Read the raster files that the `<feImage>`s of the filters of `xml` (the text `svg`) link to,
    /// each file once, and one that an `<image>` links to not again, and number the links, which the
    /// filters hold as data URLs ([`Files::data_href`]). Gives the number for each link by where its
    /// value starts in `svg`.
    ///
    /// A filter gets all its files or none: with a link left in it, it isn't kept. It gets none when one
    /// isn't in the SVG's folder ([`FilterFiles::find`]), can't be read or isn't a raster image, or when
    /// it would be longer than a filter may be ([`SvgFilter::fits`]). The files read for filters are
    /// at most [`MAX_FILTER_FILES`] long together.
    fn hold_filter_files(&self, svg: &str, xml: &roxmltree::Document, reading: &Reading<'_, '_>) -> HashMap<usize, usize> {
        let mut held = HashMap::new();
        let mut files = FilterFiles::of(reading.opts.folder);
        // The number of [`NO_IMAGE`], once a filter holds it.
        let mut nothing = None;
        // A filter without an id applies to nothing.
        for filter in xml.descendants().filter(|n| n.has_tag_name((super::SVG_NS, "filter")) && n.has_attribute("id")) {
            let links: Vec<FilterLink> = filter.children().filter_map(FilterLink::of).collect();
            let Some(found) = self.read_filter_files(svg, filter, &links, reading, &mut files) else { continue };
            let Ok(mut data) = self.data.lock() else { break };
            for (link, file) in links.iter().zip(&found) {
                let Some(Some(file)) = files.read.get_mut(file) else { continue };
                let image = Decoded::Raster(file.kind, file.bytes.clone());
                let (name, extra_channels) = (file.name.clone(), file.extra_channels);
                let n = data.add(file.data_url(), DataUrl::File { image, name, extra_channels, asked: false });
                held.insert(link.range.start, n);
                for unread in &link.unread {
                    let n = *nothing.get_or_insert_with(|| data.add(Arc::from(NO_IMAGE), DataUrl::Decoded(Decoded::Nothing, 0)));
                    held.insert(unread.start, n);
                }
            }
        }
        held
    }

    /// The files that `links`, those of `filter` in the text `svg`, link to ([`FilterFiles::find`]); those
    /// read are added to `files`. `None` when `filter` has no links or can't hold all the files.
    fn read_filter_files(
        &self,
        svg: &str,
        filter: roxmltree::Node,
        links: &[FilterLink],
        reading: &Reading<'_, '_>,
        files: &mut FilterFiles,
    ) -> Option<Vec<PathBuf>> {
        let text = filter.range();
        // The value of a link in an entity isn't in the filter's own text, which the effect keeps.
        let inside = |link: &FilterLink| text.start < link.range.start && link.range.end < text.end;
        if links.is_empty() || !links.iter().all(inside) || text.len() > SvgFilter::MAX_WITH_PICTURES {
            return None;
        }
        // The filter's length without its pictures and the links, and the pictures it has, then with the
        // data URLs in place of the links.
        let whole = vectorcraft_effects::svg_filter::element_xml(filter, svg)?;
        let mut pictures = SvgFilter::pictures(&whole);
        let mut length = whole.len() - pictures;
        for range in links.iter().flat_map(|l| l.unread.iter().chain([&l.range])) {
            let picture = svg.get(range.clone()).filter(|v| SvgFilter::is_data_url(v)).map_or(0, str::len);
            pictures = pictures.saturating_sub(picture);
            length = length.saturating_sub(range.len() - picture);
        }
        pictures += links.iter().map(|l| l.unread.len() * NO_IMAGE.len()).sum::<usize>();
        let mut found = Vec::with_capacity(links.len());
        for link in links {
            let path = target(link.href, reading.opts.folder).1?;
            let (file, name) = files.find(&path)?;
            let held = match files.read.entry(file.clone()) {
                Entry::Occupied(held) => held.into_mut(),
                Entry::Vacant(place) => {
                    let held = self.filter_file(&path, &file, name, reading, &mut files.left, &mut files.reused);
                    place.insert(held)
                }
            };
            pictures = pictures.saturating_add(held.as_ref()?.length());
            if !SvgFilter::fits(length, pictures) {
                return None;
            }
            found.push(file);
        }
        Some(found)
    }

    /// Linked file `file`, called `name` and linked to by `path`, for a filter to hold, read as one an
    /// `<image>` links to is ([`shown`]), or taken from `reading` when one links to that path. `None` when
    /// it can't be read, is longer than the bytes that may be read, isn't a raster image, has more
    /// pixels than a filter's images may have, or is longer as a data URL than a filter may be. What is
    /// read is taken off the budget `left`, whether or not a filter can hold it, and what is taken from
    /// `reading` is added to `reused`. Past one chunk's budget with both, `None` also when there isn't
    /// the memory for the file's copies, noted.
    fn filter_file(
        &self,
        path: &str,
        file: &Path,
        name: Arc<str>,
        reading: &Reading<'_, '_>,
        left: &mut usize,
        reused: &mut u64,
    ) -> Option<FilterFile> {
        let spent = (chunks::count(MAX_FILTER_FILES).saturating_sub(*left) as u64).saturating_add(*reused);
        let has_room = |bytes: u64, copies: u64| {
            let is_free = chunks::need(spent.saturating_add(bytes) > MAX_FILTER_FILES as u64, bytes.saturating_mul(copies)).is_ok();
            self.no_memory.fetch_or(!is_free, Ordering::Relaxed);
            is_free
        };
        match reading.by_file.get(path).map(|outcome| &outcome.source) {
            Some(Ok(Source::Raster(kind, bytes, extra_channels))) if !too_many_pixels(bytes) => {
                let file = FilterFile::of(*kind, bytes.clone(), name, *extra_channels)?;
                // The bytes themselves are in memory already.
                let size = bytes.len() as u64;
                if !has_room(size, FILTER_FILE_COPIES - 1) {
                    return None;
                }
                *reused = reused.saturating_add(size);
                Some(file)
            }
            Some(_) => None,
            None => {
                let size = std::fs::metadata(file).ok()?.len();
                if size > *left as u64 {
                    return None;
                }
                if !has_room(size, FILTER_FILE_COPIES) {
                    return None;
                }
                let (bytes, _) = reading.opts.read.and_then(|read| read(path))?;
                if bytes.len() > *left {
                    *left = 0;
                    return None;
                }
                *left -= bytes.len();
                // The reader can give more bytes than the file's size on disk.
                if bytes.len() as u64 > size && !has_room(bytes.len() as u64, FILTER_FILE_COPIES) {
                    return None;
                }
                let format = image_format(&bytes)?;
                if too_many_pixels(&bytes) {
                    return None;
                }
                let shown = shown(Arc::new(bytes), format).ok().flatten()?;
                let file = FilterFile::of(shown.kind, shown.bytes.clone(), name, shown.extra_channels)?;
                self.keep(Shown { cmyk: None, ..shown });
                Some(file)
            }
        }
    }

    /// Change each href of the `<image>` and `<feImage>` elements of `xml` that usvg would decode
    /// as a data URL to that URL's key, numbering the URLs not seen before: usvg gives a key to
    /// the resolver as it is ([`Files::data_url`]). An href that starts as a key does, a link,
    /// gets a key too, which the resolver reads as that link. A link in `held`, by where its value
    /// starts, gets the key of the number there ([`Files::hold_filter_files`]). The other links of
    /// `<feImage>`s to files are kept for the resolver to know them by.
    fn take_data_urls(&self, xml: &roxmltree::Document, held: &HashMap<usize, usize>, edits: &mut Edits) {
        let Ok(mut data) = self.data.lock() else { return };
        let hrefs = xml
            .descendants()
            .filter(|n| n.is_element() && matches!(n.tag_name().name(), "image" | "feImage"))
            .flat_map(|n| n.attributes().map(move |a| (n, a)))
            .filter(|(_, a)| is_href(a));
        for (image, a) in hrefs {
            if let Some(n) = held.get(&a.range_value().start) {
                edits.set_value(a, &format!("{DATA_URL_KEY}{n}"));
                continue;
            }
            let url = data_url::DataUrl::process(a.value()).is_ok();
            if image.tag_name().name() == "feImage" && links_to_file(a.value()) {
                data.links_from_filters.insert(Arc::from(a.value()));
            }
            if !url && !a.value().starts_with(DATA_URL_KEY) {
                continue;
            }
            let n = match data.numbers.get(a.value()) {
                Some(n) => *n,
                None => {
                    let href: Arc<str> = Arc::from(a.value());
                    let url = if url { DataUrl::Encoded(href.clone()) } else { DataUrl::Link(href.clone()) };
                    let n = data.add(href.clone(), url);
                    data.numbers.insert(href, n);
                    n
                }
            };
            edits.set_value(a, &format!("{DATA_URL_KEY}{n}"));
        }
    }

    /// What usvg gets for each href the `<image>` elements of `xml` (the text `svg`) link to,
    /// relative paths taken from `folder`. `inside` is how deep the SVG images `xml` shows nest in
    /// it and the SVGs around it, measured when an SVG file is read (`None` for `xml` itself).
    fn links_of(
        &mut self,
        svg: &str,
        xml: &roxmltree::Document,
        folder: Option<&str>,
        mut inside: Option<usize>,
        edits: &mut Edits,
        reading: &mut Reading<'_, '_>,
    ) -> HashMap<String, Source> {
        let mut sources: HashMap<String, Source> = HashMap::new();
        // The files that there isn't the memory for: no other link here reads them again.
        let mut refused: HashSet<String> = HashSet::new();
        let nested = !reading.active.is_empty();
        for n in xml.descendants().filter(|n| n.is_element() && n.tag_name().name() == "image") {
            let Some(h) = file_href(n) else { continue };
            if !sources.contains_key(h) {
                let (path, file) = target(h, folder);
                // A failed read is cached too, but each href gets its own placeholder: its own link
                // path (an Arc shared between hrefs would share the first href's link) and warning.
                let back = nested && file.as_deref().is_some_and(|f| reading.active.contains(&identity(f)));
                let cached = file.as_ref().and_then(|f| reading.by_file.get(f)).cloned();
                let outcome = match cached {
                    _ if back => {
                        reading.placed = true;
                        Ok(Outcome::not_read("leads back to an SVG file that shows it"))
                    }
                    Some(outcome) => {
                        if let Ok(Source::Svg(shown)) = &outcome.source {
                            self.note_again(shown, reading);
                        }
                        Ok(outcome)
                    }
                    None if file.as_ref().is_some_and(|f| refused.contains(f)) => Err(Past::Memory),
                    None => {
                        let around = std::mem::replace(&mut reading.placed, false);
                        let nested = nested || reading.copied.contains(h);
                        let outcome = self.file(file.as_deref(), nested, xml, &mut inside, reading);
                        // Kept unless what it shows depends on where it is.
                        let placed = reading.placed;
                        reading.placed |= around;
                        match (file, &outcome) {
                            (Some(file), Ok(outcome)) if !placed => {
                                reading.by_file.insert(file, outcome.clone());
                            }
                            (Some(file), Err(Past::Memory)) => {
                                refused.insert(file);
                            }
                            _ => {}
                        }
                        outcome
                    }
                };
                // Inside a linked SVG file, an image past the limits is left out with a warning.
                let source = match (outcome, reading.active.last()) {
                    (Ok(Outcome { capped: true, .. }), Some(id)) => {
                        self.capped_links.insert((id.clone(), Arc::from(h)));
                        self.too_much_svg_read.store(true, Ordering::Relaxed);
                        continue;
                    }
                    (Err(past), id) => {
                        if let Some(id) = id {
                            self.capped_links.insert((id.clone(), Arc::from(h)));
                        }
                        self.flag(past, &self.too_much_linked).store(true, Ordering::Relaxed);
                        continue;
                    }
                    (Ok(outcome), _) => outcome.source,
                };
                let source = source.or_else(|why| {
                    let warning = format!("linked image '{h}' {why}: a placeholder keeps its place until it is relinked");
                    reading.warnings.push(warning.clone());
                    let bytes = Arc::new(reading.placeholder.get_or_insert_with(missing_placeholder).clone().ok_or(why)?);
                    self.placeholders.push((warning, path.clone()));
                    reading.stand_ins.push(key(&bytes));
                    self.note_link(&bytes, LinkInfo::new(path), true);
                    Ok::<_, &str>(Source::Raster(ImageKind::PNG, bytes, false))
                });
                let Ok(source) = source else { continue };
                sources.insert(h.to_string(), source);
            }
            if sources.get(h).is_some_and(|s| self.missing(s)) {
                edits.set(svg, n, "preserveAspectRatio", "none");
            }
        }
        sources
    }

    /// Notes the placeholders in linked SVG file `file`, and in those it shows, again when they went with a file that
    /// was let go ([`Reading::let_go`]).
    fn note_again(&mut self, file: &Arc<SvgFile>, reading: &mut Reading<'_, '_>) {
        if reading.let_go.is_empty() {
            return;
        }
        let (mut in_it, mut seen, mut todo) = (HashSet::new(), HashSet::new(), vec![file]);
        while let Some(file) = todo.pop() {
            if !seen.insert(Arc::as_ptr(file)) {
                continue;
            }
            for source in file.sources.values() {
                match source {
                    Source::Svg(file) => todo.push(file),
                    Source::Raster(_, bytes, _) => {
                        in_it.insert(key(bytes));
                    }
                }
            }
        }
        let (again, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut reading.let_go).into_iter().partition(|(at, _)| in_it.contains(at));
        reading.let_go = rest;
        for (at, placeholder) in again {
            reading.stand_ins.push(at);
            reading.warnings.push(placeholder.0.clone());
            self.placeholders.push(placeholder);
        }
    }

    /// What reading linked file `file` gives, linked from `xml`, whose SVG images nest `inside`
    /// deep (measured here when an SVG file is read). `Err` for an image left out. Inside
    /// a linked SVG file each file read counts toward [`MAX_NESTED_SVG_TEXT`] before it is looked
    /// at, and once the files read for links pass [`MAX_NESTED_SVG_READS`] or
    /// [`MAX_NESTED_SVG_TEXT`] no file is read there; a raster whose read passes them is left out
    /// undecoded. Every file the imported SVG links to is read. `nested`: the link is in a linked SVG
    /// file, or in art copied from one. A file that counts toward the limits, by its bytes or its text,
    /// first adds its own chunks to them ([`chunks::add_file`]), which one that can't be shown loses again.
    fn file(
        &mut self,
        file: Option<&str>,
        nested: bool,
        xml: &roxmltree::Document,
        inside: &mut Option<usize>,
        reading: &mut Reading<'_, '_>,
    ) -> Result<Outcome, Past> {
        let (Some(file), Some(read)) = (file, reading.opts.read) else { return Ok(Outcome::not_read("not found")) };
        if nested && reading.spent() {
            return Err(Past::Limit);
        }
        let Some((bytes, link)) = read(file) else { return Ok(Outcome::not_read("not found")) };
        if bytes.is_empty() && link.size.is_some_and(|size| size > 0) {
            return Ok(Outcome::not_read("is too large to read"));
        }
        let credit = (nested || image_format(&bytes).is_none()).then(|| chunks::add_file(identity(file), &bytes)).flatten();
        let counted = if nested { bytes.len() as u64 } else { 0 };
        reading.svg_text = reading.svg_text.saturating_add(counted);
        if nested {
            if reading.spent() && image_format(&bytes).is_some() {
                return Err(Past::Limit);
            }
            if !reading.has_memory(counted) {
                return Err(Past::Memory);
            }
        }
        let before = reading.svg_text.saturating_sub(counted).saturating_add(reading.added);
        let source = match self.source(file, bytes, link, before, credit.as_ref()) {
            Ok(Some(source)) => source,
            Ok(None) => return Ok(Outcome::not_read("is not an image VectorCraft reads")),
            // Left out as nested text is that there isn't the memory for before it is unpacked.
            Err(TooLarge) if nested && credit.as_ref().is_some_and(|credit| credit.is_packed) => return Err(Past::Memory),
            Err(TooLarge) => return Ok(Outcome::not_read("is too large for the available memory")),
        };
        Ok(match source {
            Source::Svg(svg) => {
                let inside = *inside.get_or_insert_with(|| depth::height(xml, MAX_ELEMENT_DEPTH).unwrap_or(MAX_ELEMENT_DEPTH));
                self.svg_file(svg, file, inside, counted, credit, reading)
            }
            source => {
                if let Some(credit) = credit {
                    credit.keep();
                }
                Outcome::shown(source)
            }
        })
    }

    /// Linked SVG file `file`, read as `svg`, with the files its own `<image>` elements link to
    /// read from its folder; `inside` is how deep it nests in the SVGs around it, and `counted` the
    /// bytes of it already counted toward [`MAX_NESTED_SVG_TEXT`]. Its text counts toward
    /// [`MAX_NESTED_SVG_TEXT`], and reading its links toward [`MAX_NESTED_SVG_READS`]; once they
    /// are passed, its links aren't read ([`Outcome::capped`], noted when it links to files). Its
    /// links aren't read either when it nests too deep to be shown, or when it isn't XML. Text that grows past
    /// the limit of one chunk is let go again where there isn't the memory for it. `credit`, what the file added
    /// to the limits, is kept only when the file is an SVG with a size that can be shown there, and is taken back when
    /// its text is let go.
    fn svg_file(
        &mut self,
        svg: Arc<SvgFile>,
        file: &str,
        inside: usize,
        counted: u64,
        credit: Option<FileCredit>,
        reading: &mut Reading<'_, '_>,
    ) -> Outcome {
        // `Files::source` checked the memory for it.
        reading.svg_text = reading.svg_text.saturating_add((svg.text.len() as u64).saturating_sub(counted));
        let links = svg.text.contains("image");
        let left = MAX_ELEMENT_DEPTH.saturating_sub(inside);
        // Read from its own handle: the text stays borrowed while `svg` may be given back.
        let text = svg.text.clone();
        let is_read = links || credit.is_some();
        let too_deep = is_read && depth::xml_deeper_than(&text, left);
        let xml = if is_read && !too_deep { super::parse(&text).ok() } else { None };
        let can_show = xml.as_ref().is_some_and(|xml| is_svg(xml) && svg_has_size(xml));
        // Dropping the credit takes the file's length back.
        let length = credit.filter(|_| can_show).and_then(|credit| reading.keep_credit(credit, file, &text));
        reading.svg_reads += usize::from(links);
        if reading.spent() {
            if links && let Some(xml) = xml.or_else(|| super::parse(&text).ok()) {
                let hrefs = xml.descendants().filter(|n| n.is_element() && n.tag_name().name() == "image").filter_map(file_href);
                for h in hrefs {
                    self.capped_links.insert((svg.id.clone(), Arc::from(h)));
                    self.too_much_linked.store(true, Ordering::Relaxed);
                }
            }
            return Outcome { source: Ok(Source::Svg(svg)), capped: true };
        }
        reading.placed |= too_deep;
        // Nothing shows the files that one which can't be shown links to, so they add nothing either.
        if !links || !can_show {
            return Outcome::shown(Source::Svg(svg));
        }
        let Some(xml) = xml else { return Outcome::shown(Source::Svg(svg)) };
        // Measured before `depth::height` matches the rules, as an SVG image is when usvg
        // reads it ([`Files::svg_tree`]), which then refuses one past the limits, within what the
        // linked SVG files measured before it left: past it, its links aren't read, and the
        // selector tests it made still count.
        let (result, tests) = budget::check_spending(&xml, budget::Cost::limits().less(reading.measured), left);
        match result {
            Ok(cost) => reading.measured = reading.measured.add(cost),
            Err(e) => {
                reading.measured = reading.measured.add(tests);
                if matches!(e, SvgError::TooDeep(_)) {
                    reading.placed = true;
                    return Outcome::shown(Source::Svg(svg));
                }
                let skipped_links =
                    xml.descendants().filter(|n| n.has_tag_name("image")).filter_map(file_href).filter(|h| links_to_file(h)).map(Arc::from).collect();
                return Outcome::shown(Source::Svg(Arc::new(SvgFile {
                    id: svg.id.clone(),
                    text: svg.text.clone(),
                    sources: HashMap::new(),
                    skipped_links,
                })));
            }
        }
        let Some(height) = depth::height(&xml, left) else {
            reading.placed = true;
            return Outcome::shown(Source::Svg(svg));
        };
        let folder = Path::new(file).parent().map(|p| p.to_string_lossy().into_owned());
        let mut edits = Edits::default();
        let noted = (reading.warnings.len(), self.placeholders.len());
        reading.active.push(svg.id.clone());
        let sources = self.links_of(&text, &xml, folder.as_deref(), Some(inside + height), &mut edits, reading);
        reading.active.pop();
        let more = edits.bytes() as u64;
        let text = if more == 0 {
            text.clone()
        } else {
            reading.added = reading.added.saturating_add(more);
            // The edited text is written, then copied.
            if !reading.has_memory((text.len() as u64).saturating_add(more).saturating_mul(2)) {
                reading.added -= more;
                // The placeholders in it go with it, and so does its length.
                reading.warnings.truncate(noted.0);
                let stand_ins = reading.stand_ins.split_off(noted.1);
                reading.let_go.extend(stand_ins.into_iter().zip(self.placeholders.drain(noted.1..)));
                if let Some(length) = length {
                    length.take_back();
                }
                return Outcome::not_read("is too large for the available memory");
            }
            Arc::from(edits.apply(&text).as_ref())
        };
        Outcome::shown(Source::Svg(Arc::new(SvgFile { id: svg.id.clone(), text, sources, skipped_links: HashSet::new() })))
    }

    /// The copy that is kept of `text`, the text of SVG image data `bytes`. Past the limit of one chunk on what is
    /// read, of which `read` bytes are and one chunk may have `limit`, or on what SVGZ data unpacks to, it needs the
    /// memory for the copy, past the limit of all the chunks too.
    fn kept_text(&self, bytes: &[u8], text: &str, read: u64, limit: u64) -> Result<Arc<str>, SvgError> {
        let is_short = |total: u64, limit: u64| !chunks::has_memory(total, limit, text.len() as u64);
        if is_short(read, limit) || (crate::is_svgz(bytes) && is_short(self.unpacked.load(Ordering::Relaxed), MAX_SVGZ)) {
            return Err(SvgError::NoMemory);
        }
        Ok(Arc::from(text))
    }

    /// What usvg gets for `file` (`bytes`, linked by `link`): a raster as [`shown`] gives it
    /// (formats usvg doesn't read are stored as PNG) or an SVG, its own links not read yet; `None`
    /// for anything else, and an error for an image there isn't enough memory for. The linked files before it have
    /// `before` bytes of SVG text. With the `credit` of an SVGZ file, the text it unpacks to counts in it.
    fn source(&mut self, file: &str, bytes: Vec<u8>, link: LinkInfo, before: u64, credit: Option<&FileCredit>) -> Result<Option<Source>, TooLarge> {
        let Some(format) = image_format(&bytes) else {
            // Unpacked once, here, within what the SVGZ images may unpack to.
            let text = match crate::text_within(&bytes, &self.unpacked) {
                Ok(text) => text,
                Err(SvgError::NoMemory) => return Err(TooLarge),
                Err(_) => return Ok(None),
            };
            if !text.contains("<svg") {
                return Ok(None);
            }
            // First, as the memory for the copy is asked for within the chunks it makes.
            if credit.is_some_and(|credit| credit.is_packed) {
                chunks::add_unpacked(&text);
            }
            let text = self.kept_text(&bytes, &text, before.saturating_add(text.len() as u64), MAX_NESTED_SVG_TEXT).map_err(|_| TooLarge)?;
            return Ok(Some(Source::Svg(Arc::new(SvgFile { id: identity(file), text, sources: HashMap::new(), skipped_links: HashSet::new() }))));
        };
        let Some(shown) = shown(Arc::new(bytes), format)? else { return Ok(None) };
        let extra_channels = shown.extra_channels;
        let (kind, bytes) = self.keep(shown);
        self.note_link(&bytes, link, false);
        Ok(Some(Source::Raster(kind, bytes, extra_channels)))
    }

    /// [`shown`] for a data URL's image: one that can't be read, or that there isn't enough memory
    /// for, is left out, noted.
    fn shown(&self, bytes: Bytes, format: image::ImageFormat) -> Option<Shown> {
        match shown(bytes, format) {
            Ok(Some(shown)) => return Some(shown),
            Ok(None) => self.unreadable.store(true, Ordering::Relaxed),
            Err(TooLarge) => self.no_memory.store(true, Ordering::Relaxed),
        }
        None
    }

    /// A data URL that gives no image, noted.
    fn no_image(&self) -> Decoded {
        self.unreadable.store(true, Ordering::Relaxed);
        Decoded::Nothing
    }

    /// The XML of SVG image text `text`; `None`, noted, when it can't be read or there isn't the memory for it.
    fn xml<'t>(&self, text: &'t str) -> Option<roxmltree::Document<'t>> {
        match super::parse(text) {
            Ok(xml) => return Some(xml),
            Err(SvgError::NoMemory) => self.no_memory.store(true, Ordering::Relaxed),
            Err(_) => self.unreadable_svg.store(true, Ordering::Relaxed),
        }
        None
    }

    /// The tree usvg made of an SVG image; `None`, noted, when it refused it.
    fn tree(&self, read: Result<usvg::Tree, usvg::Error>) -> Option<usvg::Tree> {
        match read {
            Ok(tree) => return Some(tree),
            Err(usvg::Error::InvalidSize) => self.no_size.store(true, Ordering::Relaxed),
            Err(_) => self.unreadable_svg.store(true, Ordering::Relaxed),
        }
        None
    }

    /// What usvg gets for `shown`, noted when it is a PNG written here ([`Files::converted`]), with
    /// the CMYK TIFF to store in its place ([`Files::stored`]).
    fn keep(&self, shown: Shown) -> (RasterKind, Arc<Vec<u8>>) {
        if shown.converted
            && let Ok(mut converted) = self.converted.lock()
        {
            converted.insert(key(&shown.bytes), (shown.bytes.clone(), shown.cmyk.map(Arc::new)));
        }
        (shown.kind, shown.bytes)
    }

    /// Does `kind` hold a PNG written here, whose pixels need no check?
    pub(in crate::import) fn converted(&self, kind: &ImageKind) -> bool {
        matches!(kind, ImageKind::PNG(b) if self.converted.lock().is_ok_and(|images| images.contains_key(&key(b))))
    }

    /// The CMYK TIFF stored in place of the image whose data usvg got as `kind`: a CMYK JPEG or
    /// TIFF its orientation turns, which usvg got as PNG.
    pub(in crate::import) fn stored(&self, kind: &ImageKind) -> Option<Arc<Vec<u8>>> {
        let ImageKind::PNG(b) = kind else { return None };
        self.converted.lock().ok()?.get(&key(b)).and_then(|(_, tiff)| tiff.clone())
    }

    /// Note `link`, the link of the image whose data usvg gets as `bytes`, and whether they are a placeholder.
    fn note_link(&mut self, bytes: &Arc<Vec<u8>>, link: LinkInfo, missing: bool) {
        self.links.insert(key(bytes), (Arc::downgrade(bytes), Linked { link, missing }));
    }

    /// The link noted for `bytes` ([`Self::note_link`]).
    fn link_of(&self, bytes: &Arc<Vec<u8>>) -> Option<&Linked> {
        self.links.get(&key(bytes)).map(|(_, linked)| linked)
    }

    /// Is `source` a placeholder?
    fn missing(&self, source: &Source) -> bool {
        matches!(source, Source::Raster(_, b, _) if self.link_of(b).is_some_and(|l| l.missing))
    }

    /// What usvg gets for href `h` where it is read: inside a linked SVG file, from that file's
    /// own links; outside any SVG image, from the imported SVG's. Inside an SVG data URL, which
    /// has no folder of its own, nothing.
    fn find(&self, h: &str) -> Option<Source> {
        let within = self.within.lock().ok()?;
        let sources = match within.last() {
            None => &self.sources,
            Some(file) => &file.as_ref()?.sources,
        };
        sources.get(h).or_else(|| sources.get(h.trim())).cloned()
    }

    /// Is the SVG image usvg is reading a data URL?
    fn in_data_url(&self) -> bool {
        self.within.lock().is_ok_and(|w| w.last().is_some_and(Option::is_none))
    }

    /// Does the linked SVG file usvg is reading leave out `link` past the limits on reading its links?
    fn is_capped_link(&self, link: &Arc<str>) -> bool {
        self.within
            .lock()
            .is_ok_and(|w| w.last().and_then(Option::as_ref).is_some_and(|file| self.capped_links.contains(&(file.id.clone(), link.clone()))))
    }

    /// Is `link` one of the [`SvgFile::skipped_links`] of the linked SVG file usvg is reading?
    fn is_skipped_link(&self, link: &Arc<str>) -> bool {
        self.within.lock().is_ok_and(|w| w.last().and_then(Option::as_ref).is_some_and(|file| file.skipped_links.contains(link)))
    }

    /// The link of the image whose data usvg got as `kind`.
    pub(in crate::import) fn linked(&self, kind: &ImageKind) -> Option<&Linked> {
        match kind {
            ImageKind::PNG(b) | ImageKind::JPEG(b) | ImageKind::GIF(b) | ImageKind::WEBP(b) => self.link_of(b),
            ImageKind::SVG(_) => None,
        }
    }

    /// Did an SVG image have text (which isn't imported)?
    pub(in crate::import) fn nested_text(&self) -> bool {
        self.text.load(Ordering::Relaxed)
    }

    /// The warning about the colors that can't be read: `unread`, those of the SVG that holds the
    /// images, and the images' own.
    pub(in crate::import) fn unread_colors(&self, mut unread: colors::Unread) -> Option<String> {
        if let Ok(found) = self.unread_colors.lock() {
            unread.extend(&found);
        }
        unread.warning()
    }

    /// The warnings about the images: those left out, and what others couldn't keep.
    pub(in crate::import) fn left_out(&self) -> Vec<String> {
        let mut notes = vec![];
        if self.too_deep.load(Ordering::Relaxed) {
            notes.push(too_deep());
        }
        if self.endless.load(Ordering::Relaxed) {
            notes.push("SVG images were left out: their patterns, masks, clip paths, filters or markers use each other in a circle".into());
        }
        if self.too_big.load(Ordering::Relaxed) {
            notes.push(format!("SVGZ images were left out: together they unpack to more than {} MB", chunks::most_unpacked() >> 20));
        }
        if self.too_many_svg_images.load(Ordering::Relaxed) {
            notes.push(format!("SVG images were left out: more than {} nested SVG images", chunks::count(MAX_NESTED_SVG_IMAGES)));
        }
        let (reads, text) = (chunks::count(MAX_NESTED_SVG_READS), chunks::most(MAX_NESTED_SVG_TEXT) >> 20);
        if self.too_much_svg_read.load(Ordering::Relaxed) {
            notes.push(format!("SVG images were left out: nested SVG images, valid or not, are read at most {reads} times and {text} MB of text"));
        }
        if self.too_much_linked.load(Ordering::Relaxed) {
            notes.push(format!(
                "images linked from linked SVG files were left out: once {reads} SVG files or {text} MB have been read for their links, the files they link to aren't read"
            ));
        }
        if self.too_much_data.load(Ordering::Relaxed) {
            notes.push(format!("images were left out: together their data URLs decode to more than {} MB", chunks::most(MAX_DATA_URL_BYTES) >> 20));
        }
        if self.no_memory.load(Ordering::Relaxed) {
            notes.push(NO_MEMORY.into());
        }
        if self.extra_channels.load(Ordering::Relaxed) {
            notes.push(EXTRA_CHANNELS.into());
        }
        if self.unreadable.load(Ordering::Relaxed) {
            notes.push("images were left out: their data URLs are damaged, or hold no image VectorCraft reads".into());
        }
        if self.unreadable_svg.load(Ordering::Relaxed) {
            notes.push("SVG images were left out: they aren't well-formed SVG, or their entities expand to too much text".into());
        }
        if self.no_size.load(Ordering::Relaxed) {
            notes.push("SVG images were left out: their width or height is 0 or can't be used".into());
        }
        if self.overflowing_filter.load(Ordering::Relaxed) {
            notes.push("SVG images were left out: the order of a feConvolveMatrix filter in them is too large".into());
        }
        if self.not_held.load(Ordering::Relaxed) {
            notes.push("images linked from embedded SVG images were left out: an embedded SVG image shows only the images it holds".into());
        }
        if self.linked_from_filter.load(Ordering::Relaxed) {
            notes.push(LINKED_FROM_FILTER.into());
        }
        if self.skipped_links.load(Ordering::Relaxed) {
            notes.push(SKIPPED_LINKS.into());
        }
        notes.extend(self.outside_note());
        if let Ok(warnings) = self.changes.lock() {
            notes.extend(warnings.iter().cloned());
        }
        notes
    }

    /// The warning about the `<use>`s that link to art outside the SVG they are in.
    fn outside_note(&self) -> Option<String> {
        match self.outside.lock().map_or(0, |uses| uses.values().sum::<usize>()) {
            0 => None,
            1 => Some("1 use element was left out: the art it links to in another file wasn't read".into()),
            n => Some(format!("{n} use elements were left out: the art they link to in another file wasn't read")),
        }
    }

    /// Notes that `uses` `<use>`s link to art outside `svg`, the text usvg reads of the SVG or of an
    /// SVG image ([`circles::Reuse::outside`]). Keeps the largest count for the linked `file` when
    /// present, or for the text hash otherwise.
    pub(in crate::import) fn note_outside(&self, svg: &str, file: Option<Arc<str>>, uses: usize) {
        if uses == 0 {
            return;
        }
        if let Ok(mut outside) = self.outside.lock() {
            let holder = file.map_or_else(|| Holder::Text(fnv1a(svg.as_bytes())), Holder::File);
            let count = outside.entry(holder).or_insert(uses);
            *count = (*count).max(uses);
        }
    }

    /// Notes whether `xml` can scale the SVG images in it unevenly ([`super::outlined::stretches_images`]).
    /// An SVG that holds images is noted before they are read. Returns whether an SVG around `xml` can.
    pub(in crate::import) fn note_stretching(&self, xml: &roxmltree::Document) -> bool {
        self.stretches.fetch_or(super::outlined::stretches_images(xml), Ordering::Relaxed)
    }

    /// What usvg makes of the SVG holding the images ([`budget::check`], [`circles::measure`]): its
    /// images make at most what is left of [`budget::Cost::limits()`]. `images` is what usvg does
    /// with them, by the `href`s it asks for them by.
    pub(in crate::import) fn spent_by_svg(&self, spent: budget::Cost, images: Images) {
        self.set_spent(spent);
        self.set_images(images);
    }

    /// Changes [`Files::images`], giving what it was.
    fn set_images(&self, images: Images) -> Images {
        self.images.lock().map(|mut i| std::mem::replace(&mut *i, images)).unwrap_or_default()
    }

    /// Notes that usvg asks for the image `href`.
    fn ask(&self, href: &str) {
        let usage = self.images.lock().ok().map(|mut i| i.ask(href));
        if let Ok(mut asked) = self.asked.lock() {
            *asked = usage;
        }
    }

    /// Refuses the SVG holding the images for `e`, unless an earlier image did.
    fn refuse(&self, e: SvgError) {
        if let Ok(mut refused) = self.refused.lock() {
            refused.get_or_insert(e);
        }
    }

    fn spent(&self) -> budget::Cost {
        self.spent.lock().map(|s| *s).unwrap_or(budget::Cost::limits())
    }

    fn set_spent(&self, spent: budget::Cost) {
        if let Ok(mut s) = self.spent.lock() {
            *s = spent;
        }
    }

    /// The error of the first SVG image past [`budget`]'s limits, which refuses the SVG holding it.
    pub(in crate::import) fn refused(&self) -> Option<SvgError> {
        self.refused.lock().ok().and_then(|r| r.clone())
    }

    fn note_text(&self, svg: &str) {
        if svg.contains("<text") {
            self.text.store(true, Ordering::Relaxed);
        }
    }

    /// usvg's image resolver, for an SVG whose elements nest `height` deep: data URLs by their
    /// keys ([`Files::data_url`]), and those usvg decoded itself as it reads them, within
    /// [`MAX_DATA_URL_BYTES`]; other hrefs only from the files read. A linked TIFF's extra
    /// channels are noted when usvg uses it. SVG images are read here ([`Files::svg`]), never by
    /// usvg's own resolver, which caps neither how deep they nest nor what they unpack to.
    pub(in crate::import) fn resolver(&self, height: usize) -> ImageHrefResolver<'_> {
        self.depth.store(height, Ordering::Relaxed);
        ImageHrefResolver {
            resolve_data: Box::new(move |mime, bytes, opts| {
                let spent = self.data_bytes.load(Ordering::Relaxed).saturating_add(bytes.len() as u64);
                if let Err(past) = chunks::fits(spent, MAX_DATA_URL_BYTES, 0) {
                    return leave_out(self.flag(past, &self.too_much_data), true);
                }
                self.data_bytes.store(spent, Ordering::Relaxed);
                let hash = fnv1a(&bytes);
                self.note_image(hash, self.show(self.decoded(mime, bytes), opts))
            }),
            resolve_string: Box::new(move |h, opts| {
                self.ask(h);
                let link = match self.data_number(h).map(|n| self.data_url(n, opts)) {
                    Some(Ok(image)) => return image,
                    Some(Err(link)) => link,
                    None => Arc::from(h),
                };
                let source = self.find(&link);
                let is_placeholder = source.as_ref().is_some_and(|source| self.missing(source));
                match source {
                    Some(Source::Raster(kind, bytes, _)) if is_placeholder => Some(kind(bytes)),
                    Some(Source::Raster(kind, bytes, extra_channels)) => {
                        if extra_channels {
                            self.extra_channels.store(true, Ordering::Relaxed);
                        }
                        self.note_image(fnv1a(link.as_bytes()), Some(kind(bytes)))
                    }
                    Some(Source::Svg(file)) => self.note_image(fnv1a(link.as_bytes()), self.svg(&file.text.clone(), Some(file), opts)),
                    // `data:` without a comma: not a URL usvg decodes.
                    None if is_data(&link) => leave_out(&self.unreadable, true),
                    // Blank links and `#id` references name no external file.
                    None if self.in_data_url() => leave_out(&self.not_held, circles::outside::is_outside(&link)),
                    None if self.is_skipped_link(&link) => leave_out(&self.skipped_links, true),
                    // A warning for the limit covers each capped image href in this file.
                    None => leave_out(&self.linked_from_filter, !self.is_capped_link(&link) && self.is_from_filter(&link)),
                }
            }),
        }
    }

    /// Is `link` one of an `<feImage>` to a file?
    fn is_from_filter(&self, link: &str) -> bool {
        self.data.lock().is_ok_and(|d| d.links_from_filters.contains(link))
    }

    /// The number of the href whose key is `h`.
    fn data_number(&self, h: &str) -> Option<usize> {
        let n: usize = h.strip_prefix(DATA_URL_KEY)?.parse().ok()?;
        let known = n < self.data.lock().ok()?.urls.len();
        (known && h.len() == DATA_URL_KEY.len() + n.to_string().len()).then_some(n)
    }

    /// The href whose key is `h`, as it was written, or the data URL of the file it links to with that
    /// file's name: a filter kept as an effect holds it for its `<feImage>`s, not their keys
    /// ([`super::fx::sources`]). `None` for a file in a filter that nothing uses, for one that would
    /// take the filters past [`MAX_FILTER_FILES`], noted, and for a data URL longer than a filter may hold.
    /// A data URL can be written more than once, also by an entity: past the first time, it counts toward
    /// that limit too.
    pub(in crate::import) fn data_href(&self, h: &str) -> Option<(Arc<str>, Option<Arc<str>>)> {
        let n = self.data_number(h)?;
        let mut data = self.data.lock().ok()?;
        let href = data.hrefs.get(n)?.clone();
        let name = match data.urls.get(n)? {
            DataUrl::File { asked: false, .. } => return None,
            DataUrl::File { name, .. } => Some(name.clone()),
            _ => None,
        };
        let held = &self.held_by_filters;
        let is_given = if name.is_some() {
            self.fits(held, href.len())
        } else {
            href.len() <= SvgFilter::MAX_PICTURES && (data.given.insert(n) || add_within_limit(held, href.len()).is_ok())
        };
        if !is_given {
            return None;
        }
        Some((href, name))
    }

    /// Adds `length` to `held` when that stays within [`MAX_FILTER_FILES`] for each chunk; otherwise notes
    /// that files linked from filters are left out, or that there isn't the memory for them.
    fn fits(&self, held: &AtomicUsize, length: usize) -> bool {
        let fitted = add_within_limit(held, length);
        if let Err(past) = fitted {
            self.flag(past, &self.linked_from_filter).store(true, Ordering::Relaxed);
        }
        fitted.is_ok()
    }

    /// The note for images that are `past` a limit whose own note is `limit`.
    fn flag<'a>(&'a self, past: Past, limit: &'a AtomicBool) -> &'a AtomicBool {
        match past {
            Past::Limit => limit,
            Past::Memory => &self.no_memory,
        }
    }

    /// The image of data URL `n`: decoded the first time ([`Files::decode`]), then kept; the link
    /// when href `n` is one.
    fn data_url(&self, n: usize, opts: &usvg::Options) -> Result<Option<ImageKind>, Arc<str>> {
        // The lock is let go before the image is shown: an SVG image takes it again.
        let state = match self.data.lock().ok().as_deref_mut().and_then(|d| d.urls.get_mut(n)) {
            Some(DataUrl::Decoded(decoded, hash)) => Ok((decoded.clone(), *hash)),
            Some(DataUrl::File { image, name, extra_channels, asked }) => {
                *asked = true;
                if *extra_channels {
                    self.extra_channels.store(true, Ordering::Relaxed);
                }
                Ok((image.clone(), fnv1a(name.as_bytes())))
            }
            Some(DataUrl::Encoded(url)) => Err(url.clone()),
            Some(DataUrl::Link(link)) => return Err(link.clone()),
            None => return Ok(None),
        };
        let url = match state {
            Ok((decoded, hash)) => return Ok(self.note_image(hash, self.show(decoded, opts))),
            Err(url) => url,
        };
        let (decoded, hash) = (self.decode(&url), fnv1a(url.as_bytes()));
        if let Ok(mut data) = self.data.lock()
            && let Some(slot) = data.urls.get_mut(n)
        {
            *slot = DataUrl::Decoded(decoded.clone(), hash);
        }
        Ok(self.note_image(hash, self.show(decoded, opts)))
    }

    /// `image`, noted by the `hash` of its link or data URL and the linked SVG file it is shown in when there is one.
    fn note_image(&self, hash: u64, image: Option<ImageKind>) -> Option<ImageKind> {
        if image.is_some() {
            let within = self.within.lock().ok().and_then(|w| w.iter().rev().find_map(Clone::clone));
            let place = fnv1a(format!("{}\n{hash:x}", within.as_ref().map_or("", |file| &*file.id)).as_bytes());
            if let Ok(mut images) = self.images_in.lock() {
                images.push(place);
            }
        }
        image
    }

    /// How many times usvg got each image, by the hashes that [`Self::note_image`] notes. Placeholders don't count.
    pub(in crate::import) fn came_in(&self) -> HashMap<u64, usize> {
        let mut counts = HashMap::new();
        for image in self.images_in.lock().iter().flat_map(|images| images.iter()) {
            *counts.entry(*image).or_insert(0) += 1;
        }
        counts
    }

    /// What data URL `url` decodes to, as usvg decodes it, in what is left of
    /// [`MAX_DATA_URL_BYTES`] for each chunk: decoding stops where it would go past, the image left out,
    /// noted. Tabs and line breaks mean nothing in it, also in the percent escapes, where `data_url` doesn't
    /// skip them.
    fn decode(&self, url: &str) -> Decoded {
        let Ok(url) = vectorcraft_effects::dataurl::with_whole_escapes(url) else {
            self.no_memory.store(true, Ordering::Relaxed);
            return Decoded::Nothing;
        };
        let Ok(parsed) = data_url::DataUrl::process(&url) else { return self.no_image() };
        let spent = self.data_bytes.load(Ordering::Relaxed);
        let room = Room::here(MAX_DATA_URL_BYTES).after(spent);
        let mut body = Vec::new();
        let decoded = parsed.decode(|bytes| room.add(&mut body, bytes));
        self.data_bytes.store(spent.saturating_add(body.len() as u64), Ordering::Relaxed);
        match decoded {
            Ok(_) => {}
            Err(data_url::forgiving_base64::DecodeError::WriteError(past)) => {
                self.flag(past, &self.too_much_data).store(true, Ordering::Relaxed);
                return Decoded::Nothing;
            }
            Err(_) => return self.no_image(),
        }
        let mime = format!("{}/{}", parsed.mime_type().type_, parsed.mime_type().subtype);
        self.decoded(&mime, Arc::new(body))
    }

    /// What usvg gets for data `bytes` of type `mime`: by type as usvg reads them, and TIFF; one
    /// without a type (`text/plain`) by its bytes: one of those rasters, else SVG. A raster as
    /// [`shown`] gives it, with extra channels that aren't shown noted; SVG or SVGZ as
    /// [`Files::svg_text`] gives it.
    fn decoded(&self, mime: &str, bytes: Bytes) -> Decoded {
        use image::ImageFormat as F;
        let format = match mime {
            "image/jpg" | "image/jpeg" => F::Jpeg,
            "image/png" => F::Png,
            "image/gif" => F::Gif,
            "image/webp" => F::WebP,
            "image/tiff" => F::Tiff,
            "image/svg+xml" => return self.svg_text(&bytes),
            "text/plain" => match image_format(&bytes).filter(|f| raster(*f).is_some() || *f == F::Tiff) {
                Some(format) => format,
                None => return self.svg_text(&bytes),
            },
            _ => return self.no_image(),
        };
        match self.shown(bytes, format) {
            Some(shown) => {
                if shown.extra_channels {
                    self.extra_channels.store(true, Ordering::Relaxed);
                }
                let (kind, bytes) = self.keep(shown);
                Decoded::Raster(kind, bytes)
            }
            None => Decoded::Nothing,
        }
    }

    /// The text of SVG image data `bytes` (SVG or SVGZ). Unpacked here, within what the SVGZ
    /// images have left, so usvg unpacks nothing itself; past it, or when it isn't text, nothing,
    /// noted.
    fn svg_text(&self, bytes: &[u8]) -> Decoded {
        let read = self.data_bytes.load(Ordering::Relaxed);
        match crate::text_within(bytes, &self.unpacked).and_then(|text| self.kept_text(bytes, &text, read, MAX_DATA_URL_BYTES)) {
            Ok(text) => Decoded::Svg(text),
            Err(e) => {
                let why = match e {
                    SvgError::TooBig(_) => &self.too_big,
                    SvgError::NoMemory => &self.no_memory,
                    _ => &self.unreadable_svg,
                };
                leave_out(why, true);
                Decoded::Nothing
            }
        }
    }

    /// The image usvg gets for `decoded`: an SVG image read here, where it is shown.
    fn show(&self, decoded: Decoded, opts: &usvg::Options) -> Option<ImageKind> {
        match decoded {
            Decoded::Raster(kind, bytes) => Some(kind(bytes)),
            Decoded::Svg(text) => self.svg(&text, None, opts),
            Decoded::Nothing => None,
        }
    }

    /// The SVG image `text` as usvg reads it with `opts`. `None`, the image left out, noted, when
    /// usvg can't read it (it isn't SVG, or gives no size) or when its elements nest deeper than the
    /// SVGs around it leave: usvg reads it while it reads them, on the same stack. Only a decoded
    /// image, with the images decoded inside it, counts toward [`MAX_NESTED_SVG_IMAGES`]; every image
    /// read counts toward [`MAX_NESTED_SVG_READS`] and [`MAX_NESTED_SVG_TEXT`]. `file` is the linked
    /// SVG file the text is, whose own links the hrefs in it are looked up in.
    fn svg(&self, text: &str, file: Option<Arc<SvgFile>>, opts: &usvg::Options) -> Option<ImageKind> {
        let decoded = self.svg_images.load(Ordering::Relaxed);
        if decoded >= chunks::count(MAX_NESTED_SVG_IMAGES) {
            return leave_out(&self.too_many_svg_images, true);
        }
        let reads = self.svg_reads.load(Ordering::Relaxed);
        if reads >= chunks::count(MAX_NESTED_SVG_READS) {
            return leave_out(&self.too_much_svg_read, true);
        }
        let read = self.svg_text.load(Ordering::Relaxed).saturating_add(text.len() as u64);
        if let Err(past) = chunks::fits(read, MAX_NESTED_SVG_TEXT, text.len() as u64) {
            return leave_out(self.flag(past, &self.too_much_svg_read), true);
        }
        self.svg_reads.store(reads + 1, Ordering::Relaxed);
        self.svg_text.store(read, Ordering::Relaxed);
        // The image's place is taken while usvg reads it, so the images inside it get what is left.
        // usvg reads them all on this thread, so no other read comes between these steps.
        self.svg_images.store(decoded + 1, Ordering::Relaxed);
        let images = self.images_in.lock().map_or(0, |images| images.len());
        let tree = self.svg_tree(text, file, opts);
        if tree.is_none() {
            self.svg_images.store(decoded, Ordering::Relaxed);
            if let Ok(mut all) = self.images_in.lock() {
                all.truncate(images);
            }
        }
        tree
    }

    /// The groups of SVG image `tree`.
    pub(in crate::import) fn groups(&self, tree: &usvg::Tree) -> Groups {
        self.known.lock().ok().and_then(|known| known.groups(tree).cloned()).unwrap_or_default()
    }

    /// What `xml` says about the gradients in `tree`, which usvg made of it and of the SVG images read
    /// before.
    pub(in crate::import) fn gradients(&self, xml: &roxmltree::Document, tree: &usvg::Tree) -> Arc<Gradients> {
        let known = self.known.lock();
        let of_image = |at: usize| known.as_ref().is_ok_and(|known| known.parts.contains_key(&at));
        Arc::new(Gradients::new(xml, tree, of_image))
    }

    /// What was spent before SVG image `xml`, nested up to `left` deep, and what usvg would make of
    /// it ([`budget::check_spending`]). The selector tests made count from here on. `None` when it
    /// is past a limit: the image is noted as too deep, or the whole SVG as refused.
    fn measured(&self, xml: &roxmltree::Document, left: usize) -> Option<(budget::Cost, budget::Cost)> {
        let spent = self.spent();
        let (result, tests) = budget::check_spending(xml, budget::Cost::limits().less(spent), left);
        self.set_spent(spent.add(tests));
        Some((spent, self.within_limits(result)?))
    }

    /// The cost `result` of an SVG image, `None` when it is past a limit: the image is noted as too
    /// deep or as too large for the memory, or the whole SVG as refused.
    fn within_limits(&self, result: Result<budget::Cost, SvgError>) -> Option<budget::Cost> {
        match result {
            Ok(cost) => Some(cost),
            Err(SvgError::TooDeep(_)) => {
                self.too_deep.store(true, Ordering::Relaxed);
                None
            }
            Err(SvgError::NoMemory) => {
                self.no_memory.store(true, Ordering::Relaxed);
                None
            }
            Err(e) => {
                self.refuse(e);
                None
            }
        }
    }

    /// The bytes an SVG image may write, including its own text and one byte past the budget.
    fn room_for(&self, text: &str) -> (usize, Past) {
        let (left, past) = chunks::writable_after(MAX_NESTED_SVG_TEXT, self.svg_text.load(Ordering::Relaxed));
        (usize::try_from(left).unwrap_or(usize::MAX).saturating_add(text.len()).saturating_add(1), past)
    }

    /// Counts what a rewrite adds to the image text.
    fn count_text(&self, text: &str, written: usize) -> Option<()> {
        let more = written.saturating_sub(text.len()) as u64;
        let read = self.svg_text.load(Ordering::Relaxed).saturating_add(more);
        self.svg_text.store(read, Ordering::Relaxed);
        let fits = if more == 0 && read <= chunks::most(MAX_NESTED_SVG_TEXT) { Ok(()) } else { chunks::fits(read, MAX_NESTED_SVG_TEXT, more) };
        match fits {
            Ok(()) => Some(()),
            Err(past) => {
                self.flag(past, &self.too_much_svg_read).store(true, Ordering::Relaxed);
                None
            }
        }
    }

    /// Reads edited image text and notes a memory failure.
    fn edited_xml<'t>(&self, text: &'t str) -> Option<roxmltree::Document<'t>> {
        super::parse(text)
            .inspect_err(|e| {
                if matches!(e, SvgError::NoMemory) {
                    self.no_memory.store(true, Ordering::Relaxed);
                }
            })
            .ok()
    }

    /// [`Files::svg`]'s image once it is counted.
    fn svg_tree(&self, text: &str, file: Option<Arc<SvgFile>>, opts: &usvg::Options) -> Option<ImageKind> {
        // The SVG holding it is refused already: no more images are read.
        if self.refused().is_some() {
            return None;
        }
        // Measured as the SVG holding it is (`import`): the text before the XML reader.
        let used = self.depth.load(Ordering::Relaxed);
        let left = MAX_ELEMENT_DEPTH.saturating_sub(used);
        if depth::xml_deeper_than(text, left) {
            return leave_out(&self.too_deep, true);
        }
        let xml = self.xml(text)?;
        // What usvg would make of it, measured as the SVG holding it is (`import`), before
        // `depth::height` matches its rules. Its elements and copied styles count while usvg reads
        // it and stay counted when it decodes. An image that is too deep, or that there isn't the
        // memory for, is left out. An image past the other limits causes the whole SVG to be refused. Selector tests count whether
        // or not the image is shown.
        let (spent, cost) = self.measured(&xml, left)?;
        let moves = budget::moves(&xml);
        // The colors usvg can't read, as in the SVG holding it (`import`).
        let (colored, unread, dropped) = colors::readable_counting(text, &xml);
        // What changing them adds counts as text read, whether or not it is used, and each time where an
        // entity repeats an element, though the text holds it once.
        self.count_text(text, colored.as_ref().map_or(text.len(), String::len).saturating_add(dropped))?;
        let note = |after: &roxmltree::Document| {
            if let Some(mut found) = self.unread_colors.lock().ok().filter(|_| unread) {
                found.find(&xml, after);
            }
        };
        let read = colored.as_deref().and_then(|text| {
            let xml = self.edited_xml(text)?;
            let (result, tests) = budget::check_spending(&xml, budget::Cost::limits().less(spent), left);
            Some((text, xml, result.ok()?, tests))
        });
        note(read.as_ref().map_or(&xml, |(_, xml, ..)| xml));
        let (text, xml, cost) = match read {
            Some((text, xml, cost, tests)) => {
                // The image counts once.
                self.set_spent(spent.add(tests));
                (text, xml, cost)
            }
            None => {
                if let Some(mut warnings) = self.changes.lock().ok().filter(|_| colored.is_some()) {
                    warnings.push(colors::UNCHANGED.into());
                }
                (text, xml, cost)
            }
        };
        // Its text with the custom properties worked out, unless that can't be read or is past a limit.
        // What that adds counts as text read, as above.
        let (most, _) = self.room_for(text);
        let mut room = most;
        let resolved = variables::resolve(text, text, &xml, &mut room);
        let written = resolved.as_ref().map_or(0, |r| r.svg.len().saturating_add(r.dropped)).max(most - room);
        self.count_text(text, written)?;
        let read = resolved.as_ref().and_then(|r| {
            let xml = self.edited_xml(&r.svg)?;
            let (result, tests) = budget::check_spending(&xml, budget::Cost::limits().less(spent), left);
            Some((r.svg.as_str(), xml, result.ok()?, tests))
        });
        if let Some(resolved) = &resolved
            && let Ok(mut warnings) = self.changes.lock()
        {
            match read {
                Some(_) => warnings.extend(resolved.warnings.iter().cloned()),
                None => warnings.push(variables::UNRESOLVED.into()),
            }
        }
        if let Some(resolved) = resolved.as_ref().filter(|_| read.is_some())
            && let Ok(mut found) = self.unread_colors.lock()
        {
            found.extend(&resolved.unread);
        }
        let (text, xml, cost) = match read {
            Some((text, xml, cost, tests)) => {
                // The image counts once.
                self.set_spent(spent.add(tests));
                (text, xml, cost)
            }
            None => (text, xml, cost),
        };
        // The rules put in order again in style sheets that the changes above emptied stay counted.
        let left_out = budget::moves_left_out(moves, &xml);
        self.set_spent(self.spent().add(left_out));
        let spent = spent.add(left_out);
        let Some(height) = depth::height(&xml, left) else { return leave_out(&self.too_deep, true) };
        // usvg's parser would overflow on it, as on the SVG holding it (`import`).
        if super::convolve_matrices_ok(&xml).is_err() {
            return leave_out(&self.overflowing_filter, true);
        }
        let mut edits = Edits::default();
        let (most, past) = self.room_for(text);
        let mut room = most;
        let mut warnings = Vec::new();
        let Some(mixing) = mixing_in_image(text, &xml, left.saturating_sub(height), left, &mut edits, &mut room, &mut warnings) else {
            let total = self.svg_text.load(Ordering::Relaxed).saturating_add(most.saturating_sub(text.len()) as u64);
            self.svg_text.store(total, Ordering::Relaxed);
            return leave_out(self.flag(past, &self.too_much_svg_read), true);
        };
        if !warnings.is_empty()
            && let Ok(mut changes) = self.changes.lock()
        {
            changes.extend(warnings);
        }
        self.take_data_urls(&xml, &HashMap::new(), &mut edits);
        super::fx::rename_function_results(&xml, &mut edits);
        let kept = super::outlined::reopen(text, &xml, &mut edits, self.stretches.load(Ordering::Relaxed));
        super::server_transform::write_inherited(text, &xml, &mut edits);
        let (keyed, repeated) = edits.apply_counting(text);
        // What the edits add counts as text read, as above. What usvg makes of it is measured below.
        self.count_text(text, keyed.len().saturating_add(repeated))?;
        // In the text usvg gets: the edits can write what a style sheet gives where usvg drops the rule.
        let edited = match &keyed {
            Cow::Owned(edited) => Some(self.xml(edited)?),
            Cow::Borrowed(_) => None,
        };
        let cost_of = |edited: &roxmltree::Document, cost| match self.measure_edited(edited, cost, spent) {
            Ok(cost) => Some(cost),
            // Check depth only when the styles are safe to read.
            Err(e)
                if !matches!(e, SvgError::StylesTooComplex | SvgError::TooManyStyles(_) | SvgError::NoMemory)
                    && depth::height(edited, left).is_none() =>
            {
                self.within_limits(Err(SvgError::TooDeep(MAX_ELEMENT_DEPTH)))
            }
            past => self.within_limits(past),
        };
        let cost = match &edited {
            Some(edited) => cost_of(edited, cost)?,
            None => cost,
        };
        let read = edited.as_ref().unwrap_or(&xml);
        let filters = Arc::new(super::fx::filter_metadata(read, text));
        let filter_sources = super::fx::outlined_sources(read, &kept, |h| self.data_href(h));
        let reuse = circles::measure(read);
        // As in the SVG holding it (`import`): found in the text usvg gets, whose rules decide what is drawn.
        let mut circles_opened = Edits::default();
        let opens = reuse.as_ref().is_err_and(|lost| links::open_circles(&keyed, read, lost, &mut circles_opened));
        let (opened, repeated) = circles_opened.apply_counting(&keyed);
        self.count_text(&keyed, opened.len().saturating_add(repeated))?;
        let opened_xml = if opens { Some(self.edited_xml(&opened)?) } else { None };
        let (cost, reuse, read) = match &opened_xml {
            Some(xml) => (cost_of(xml, cost)?, circles::measure(xml), xml),
            None => (cost, reuse, read),
        };
        let Ok(reuse) = reuse else { return leave_out(&self.endless, true) };
        let outside = reuse.outside;
        // In a `style`, the edits can write links that the image has in text usvg doesn't read.
        let height = super::height_as_read(read, opens || matches!(keyed, Cow::Owned(_)), height, left);
        drop(opened_xml);
        // usvg reads the text into an XML tree of its own beside the one here, as in the SVG holding it.
        let height = match height.and_then(|height| chunks::need_tree(&opened).map(|()| height)) {
            Ok(height) => height,
            Err(e) => {
                // It isn't shown: only its text and selector tests stay counted.
                self.set_spent(budget::Cost { elements: spent.elements, bytes: spent.bytes, ..self.spent() });
                // The text was read before the edits: any other error is about what they add to it.
                let why = match e {
                    SvgError::TooDeep(_) => &self.too_deep,
                    SvgError::NoMemory => &self.no_memory,
                    _ => &self.too_much_svg_read,
                };
                return leave_out(why, true);
            }
        };
        let usage = self.asked.lock().ok().and_then(|a| *a).unwrap_or(Usage::ONCE);
        let around = self.within.lock().map_or(0, |w| w.len()) as u64 + 1;
        let all = spent.add(cost).add(reuse.cost(cost.elements, usage).inside(around));
        let Some(all) = self.within_limits(all.conversions_after(spent, vectorcraft_render::installed_memory())) else {
            // It isn't shown: only its text and selector tests stay counted.
            self.set_spent(budget::Cost { elements: spent.elements, bytes: spent.bytes, ..self.spent() });
            return None;
        };
        self.set_spent(all);
        // An image left out above has no links to tell of.
        if opens && let Ok(mut warnings) = self.changes.lock() {
            warnings.push(links::OPENED.into());
        }
        let inside = reuse.into_images(usage);
        self.depth.store(used + height, Ordering::Relaxed);
        let file_id = file.as_ref().map(|f| f.id.clone());
        let within = self.within.lock().ok().map(|mut w| w.push(file)).is_some();
        // usvg's `Tree::from_data_nested`, except that hrefs to files go to the resolver.
        let nested = usvg::Options {
            resources_dir: None,
            dpi: opts.dpi,
            font_size: opts.font_size,
            languages: opts.languages.clone(),
            shape_rendering: opts.shape_rendering,
            text_rendering: opts.text_rendering,
            image_rendering: opts.image_rendering,
            default_size: opts.default_size,
            max_elements: opts.max_elements,
            max_style_parts: opts.max_style_parts,
            image_href_resolver: ImageHrefResolver {
                resolve_data: Box::new(|mime, bytes, o| (opts.image_href_resolver.resolve_data)(mime, bytes, o)),
                resolve_string: Box::new(|h, o| (opts.image_href_resolver.resolve_string)(h, o)),
            },
            ..usvg::Options::default()
        };
        let around = self.set_images(inside);
        let stretched = self.note_stretching(&xml);
        let tree = usvg::Tree::from_str(&opened, &nested);
        // How this image stretches those in it says nothing about the images after it.
        self.stretches.store(stretched, Ordering::Relaxed);
        self.set_images(around);
        if within && let Ok(mut w) = self.within.lock() {
            w.pop();
        }
        self.depth.store(used, Ordering::Relaxed);
        let Some(tree) = self.tree(tree) else {
            // Keep only the selector tests and the searches of this image and the images inside it:
            // usvg fails before it converts anything.
            let after = self.spent();
            self.set_spent(budget::Cost { tests: after.tests, rule_tests: after.rule_tests, searched: after.searched, ..spent });
            return None;
        };
        self.note_text(text);
        self.note_outside(&keyed, file_id, outside);
        let gradients = self.gradients(&xml, &tree);
        if let Ok(mut known) = self.known.lock() {
            known.add(&tree, Groups { mixing, gradients, filters, filter_sources });
        }
        Some(ImageKind::SVG(tree))
    }

    /// What usvg would make of SVG image `edited`, the text with [`Files::svg_tree`]'s edits, in place
    /// of `cost`, what it would make of the text without them: the edits can write what the style sheets
    /// give in `style`s, which every copy of an element gets, and add a clip path. Of the selector tests
    /// of the two texts, the most counts. How deep it nests is measured after this, on the same text
    /// ([`super::height_as_read`]). An error when it is past a limit after `spent`: the selector tests'
    /// when it is past those and the elements or the copied styles, whichever is found first.
    fn measure_edited(&self, edited: &roxmltree::Document, cost: budget::Cost, spent: budget::Cost) -> Result<budget::Cost, SvgError> {
        let most =
            |c: budget::Cost, than: budget::Cost| budget::Cost { tests: c.tests.max(than.tests), rule_tests: c.rule_tests.max(than.rule_tests), ..c };
        let left = budget::Cost::limits().less(spent);
        let (result, tests) = budget::check_spending(edited, left, usize::MAX);
        // When the image isn't shown, only the tests made here count, not those usvg would make for each copy.
        self.set_spent(most(spent.add(tests), self.spent()));
        match result {
            Ok(edited) => Ok(most(edited, cost)),
            Err(e @ (SvgError::StylesTooComplex | SvgError::TooManyStyles(_) | SvgError::TooDeep(_) | SvgError::NoMemory)) => Err(e),
            // The elements or the copied styles stopped it before it made all the tests: only those limit it now.
            Err(e) => {
                let (result, tests) = budget::check_spending(edited, budget::Cost { elements: u64::MAX, bytes: u64::MAX, ..left }, usize::MAX);
                self.set_spent(most(spent.add(tests), self.spent()));
                Err(if matches!(result, Err(SvgError::StylesTooComplex)) { SvgError::StylesTooComplex } else { e })
            }
        }
    }
}

/// Which groups of an SVG image SVG doesn't isolate ([`Importer::isolates`](super::Importer::isolates)), and
/// what its gradients and filters record.
#[derive(Clone, Default)]
pub(in crate::import) struct Groups {
    /// The ids of the clip paths of those export marked as not isolated.
    pub(in crate::import) mixing: HashSet<String>,
    /// What it says about its gradients.
    pub(in crate::import) gradients: Arc<Gradients>,
    /// What export recorded on its filters.
    pub(in crate::import) filters: Arc<super::fx::RecordedFilters>,
    /// The filters needed by outlined effects that stay as SVG artwork.
    pub(in crate::import) filter_sources: HashMap<String, super::fx::Source>,
}

/// The [`Groups`] of the SVG images read so far, found by the clip paths, filters and gradients in the
/// tree of each. usvg moves the tree into that of the SVG around it, and copies it with a pattern that
/// holds the image, but all the copies share these.
#[derive(Default)]
struct Known {
    groups: Vec<Groups>,
    /// The index in `groups` of the image that each of them is of, by address. Held here, so that nothing
    /// made later gets the address of one.
    parts: HashMap<usize, (usize, Part)>,
}

/// A clip path, filter or gradient of a tree.
type Part = Arc<dyn Any + Send + Sync>;

impl Known {
    /// Adds `groups`, those of the image that usvg made `tree` of.
    fn add(&mut self, tree: &usvg::Tree, groups: Groups) {
        for part in parts(tree) {
            // Those of the images inside it are known already.
            self.parts.entry(address(&part)).or_insert((self.groups.len(), part));
        }
        self.groups.push(groups);
    }

    /// Those of `tree`: of the images its parts are of, it is the last one read. One without any part of
    /// its own needs none.
    fn groups(&self, tree: &usvg::Tree) -> Option<&Groups> {
        let image = parts(tree).filter_map(|part| self.parts.get(&address(&part))).map(|(image, _)| *image).max()?;
        self.groups.get(image)
    }
}

/// The clip paths, filters and gradients in `tree`, those of the images inside it included.
fn parts(tree: &usvg::Tree) -> impl Iterator<Item = Part> {
    let clips = tree.clip_paths().iter().map(|part| part.clone() as Part);
    let filters = tree.filters().iter().map(|part| part.clone() as Part);
    let linear = tree.linear_gradients().iter().map(|part| part.clone() as Part);
    let radial = tree.radial_gradients().iter().map(|part| part.clone() as Part);
    clips.chain(filters).chain(linear).chain(radial)
}

fn address(part: &Part) -> usize {
    Arc::as_ptr(part).cast::<()>() as usize
}

/// How usvg holds a raster of `format`, for the formats it reads.
fn raster(format: image::ImageFormat) -> Option<RasterKind> {
    use image::ImageFormat as F;
    match format {
        F::Png => Some(ImageKind::PNG),
        F::Jpeg => Some(ImageKind::JPEG),
        F::Gif => Some(ImageKind::GIF),
        F::WebP => Some(ImageKind::WEBP),
        _ => None,
    }
}

/// Encoded raster `bytes`, `format` by their type (or by their bytes when they have none), as usvg
/// gets them, as Open and Place store them: unchanged when usvg reads the format and the image's
/// orientation ([`vectorcraft_doc::cmyk::exif_orientation`], read for PNG, JPEG, GIF, WebP and
/// TIFF) leaves the pixels as stored. Otherwise the pixels are read ([`decoded`],
/// [`tiff_pixels`]), turned or flipped as the orientation says, and written as PNG, so usvg sizes
/// and fits the image as it is shown, with the resolution the file declares
/// ([`vectorcraft_doc::ppi::resolution`]), its axes swapped by a quarter turn, and the ICC profile
/// the file carries when its color space is the written samples' (gray or RGB). A CMYK TIFF also
/// keeps its inks as a CMYK TIFF ([`vectorcraft_doc::cmyk::stored_cmyk_tiff`]), and a CMYK JPEG
/// or TIFF that is turned keeps them turned ([`vectorcraft_doc::cmyk::turned_cmyk`]). `None` when
/// the pixels can't be read, and for a TIFF with more strips or tiles than the decoder can count
/// ([`vectorcraft_doc::cmyk::oversized_tiff`]), before any decoder opens it, or when usvg finds no
/// size in the bytes it would get as they are ([`has_size`]). An error when there isn't enough
/// memory for the samples of a CMYK image, of a TIFF with extra samples or of a TIFF compressed
/// with CCITT Group 3, or when the header gives more pixels than [`vectorcraft_doc::raster_allowance`]
/// allows, whatever strips or tiles it has.
fn shown(bytes: Arc<Vec<u8>>, format: image::ImageFormat) -> Result<Option<Shown>, TooLarge> {
    use image::ImageFormat as F;
    if let Some((w, h)) = vectorcraft_doc::cmyk::oversized_tiff(&bytes) {
        let rgba = (u64::from(w) * u64::from(h)).saturating_mul(4);
        return if rgba > vectorcraft_doc::raster_allowance(&bytes) { Err(TooLarge) } else { Ok(None) };
    }
    let orientation =
        matches!(format, F::Png | F::Jpeg | F::Gif | F::WebP | F::Tiff).then(|| vectorcraft_doc::cmyk::exif_orientation(&bytes)).flatten();
    if let Some(kind) = raster(format)
        && orientation.is_none()
    {
        return Ok(has_size(kind, &bytes).then_some(Shown { kind, bytes, converted: false, cmyk: None, extra_channels: false }));
    }
    let tiff = image_format(&bytes) == Some(F::Tiff);
    let pixels = if tiff { tiff_pixels(&bytes)? } else { decoded(&bytes, format)? };
    let Some((mut img, icc)) = pixels else { return Ok(None) };
    let ppi = vectorcraft_doc::ppi::resolution(&bytes);
    // The resolution describes the stored pixels; a quarter turn swaps its axes.
    let quarter = orientation.is_some_and(|o| o.to_exif() >= 5);
    let shown_ppi = ppi.map(|(x, y)| if quarter { (y, x) } else { (x, y) });
    // Without the memory for its inks a CMYK image is left out, not shown without them.
    let cmyk = match orientation {
        Some(o) if matches!(format, F::Jpeg | F::Tiff) => vectorcraft_doc::cmyk::turned_cmyk(&bytes, o, shown_ppi)?.map(|(tiff, _)| tiff),
        None if tiff => vectorcraft_doc::cmyk::stored_cmyk_tiff(&bytes, ppi)?,
        _ => None,
    };
    if let Some(orientation) = orientation {
        img.apply_orientation(orientation);
    }
    use image::DynamicImage as D;
    let img = match img {
        D::ImageLuma8(_) | D::ImageLumaA8(_) | D::ImageRgb8(_) | D::ImageRgba8(_) => img,
        D::ImageLuma16(_) | D::ImageLumaA16(_) | D::ImageRgb16(_) | D::ImageRgba16(_) => img,
        other => D::ImageRgba8(other.into_rgba8()),
    };
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    if let Some(icc) = icc.filter(|icc| png_takes_icc(&img, icc)) {
        // A profile the encoder doesn't take leaves the image without one.
        let _ = image::ImageEncoder::set_icc_profile(&mut encoder, icc);
    }
    if img.write_with_encoder(encoder).is_err() {
        return Ok(None);
    }
    if let Some(ppi) = shown_ppi {
        png = vectorcraft_doc::ppi::with_png_resolution(&png, ppi);
    }
    let extra_channels = tiff && vectorcraft_doc::cmyk::tiff_channels_left_out(&bytes) > 0;
    Ok(Some(Shown { kind: ImageKind::PNG, bytes: Arc::new(png), converted: true, cmyk, extra_channels }))
}

/// Does usvg find a size above 0 in the header of raster `bytes`? It leaves out an image without one.
/// Asked of usvg itself, with an SVG of that one image; it decodes no pixels.
fn has_size(kind: RasterKind, bytes: &Bytes) -> bool {
    let opts = usvg::Options {
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(move |_, _| Some(kind(bytes.clone()))),
        },
        ..usvg::Options::default()
    };
    let svg =
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><image href="i" width="1" height="1" preserveAspectRatio="none"/></svg>"#;
    usvg::Tree::from_str(svg, &opts).is_ok_and(|tree| tree.root().has_children())
}

/// Can a PNG of `img`'s samples carry ICC profile `icc`? Its color space must be the samples':
/// `GRAY` for gray samples, `RGB ` for RGB ones.
fn png_takes_icc(img: &image::DynamicImage, icc: &[u8]) -> bool {
    let want = if img.color().has_color() { *b"RGB " } else { *b"GRAY" };
    vectorcraft_doc::cmyk::icc_color_space(icc) == Some(want)
}

/// An image's pixels with the ICC profile their samples are in, when it has one.
type Pixels = (image::DynamicImage, Option<Vec<u8>>);

/// The pixels of encoded image `bytes` (`format` when their bytes don't say), as stored, decoded
/// within [`vectorcraft_doc::raster_allowance`], counted as decoded and as RGBA, as Open and Place
/// decode them, with the ICC profile their samples are in when the file carries one the decoder
/// can read (a TIFF's read by [`vectorcraft_doc::cmyk::tiff_icc_profile`]); `None` when they
/// can't be, and an error when they would take more than the allowance.
fn decoded(bytes: &[u8], format: image::ImageFormat) -> Result<Option<Pixels>, TooLarge> {
    let max = vectorcraft_doc::raster_allowance(bytes);
    let kind = craft_image_codecs::detect(bytes).or_else(|| format.extensions_str().iter().find_map(|e| craft_image_codecs::from_extension(e)));
    let Some(kind) = kind else { return Ok(None) };
    let Some((w, h, per_pixel)) = vectorcraft_doc::decode::decoded_layout(bytes, kind) else { return Ok(None) };
    let pixels = u64::from(w) * u64::from(h);
    if pixels.saturating_mul(per_pixel.max(4)) > max {
        return Err(TooLarge);
    }
    let (img, icc) = match vectorcraft_doc::decode::decode_image(kind, bytes, max) {
        Ok(read) => read,
        // The count above takes samples as 16 bits at most. Deeper ones can be past the allowance too. The
        // decoder gives this error for damaged data as well, so the header has to agree.
        Err(craft_image_codecs::CodecError::LimitExceeded(_)) => {
            let deep = craft_image_codecs::inspect_raster(bytes).ok().flatten();
            let per_pixel = deep.map_or(0, |i| u64::from(i.channels) * u64::from(i.bits_per_sample).div_ceil(8));
            return if pixels.saturating_mul(per_pixel) > max { Err(TooLarge) } else { Ok(None) };
        }
        Err(_) => return Ok(None),
    };
    // A TIFF's profile is read by the TIFF reader, as before.
    let icc = if kind == craft_image_codecs::Format::Tiff { vectorcraft_doc::cmyk::tiff_icc_profile(bytes) } else { icc };
    Ok(Some((img, icc)))
}

/// The pixels of TIFF `bytes`, as stored, read as Open and Place read them: a TIFF with extra
/// samples (gray with them, or CMYK with alpha) as gray, or as RGBA through the CMYK profile it
/// embeds or the active color settings ([`vectorcraft_doc::cmyk::extra_samples_tiff_image`]); a
/// 1-bit TIFF compressed with CCITT Group 3 as gray
/// ([`vectorcraft_doc::cmyk::group3_tiff_gray_within`]); others by [`decoded`], a CMYK TIFF
/// that stores one plane per ink with its inks written together first
/// ([`vectorcraft_doc::cmyk::stored_cmyk_tiff`]). Gray with extra samples and pixels the image
/// decoder reads come with the TIFF's ICC profile; the others are sRGB pixels, without one. `None`
/// when they can't be read, and an error when there isn't enough memory for extra samples, inks or a
/// Group 3 image's pixels, or when the decoder's pixels would take more than the allowance.
fn tiff_pixels(bytes: &[u8]) -> Result<Option<Pixels>, TooLarge> {
    use vectorcraft_doc::cmyk::Group3Error;
    if let Some(read) = vectorcraft_doc::cmyk::extra_samples_tiff_image(bytes, u64::MAX)? {
        return Ok(Some(read));
    }
    if let Some(read) = vectorcraft_doc::cmyk::group3_tiff_gray_within(bytes, u64::MAX) {
        return match read {
            Ok(img) => Ok(Some((img.into(), None))),
            Err(Group3Error::TooLarge { .. }) => Err(TooLarge),
            Err(Group3Error::Damaged(_)) => Ok(None),
        };
    }
    let read = decoded(bytes, image::ImageFormat::Tiff);
    if let Ok(Some(_)) = read {
        return read;
    }
    match vectorcraft_doc::cmyk::stored_cmyk_tiff(bytes, None)? {
        Some(tiff) => decoded(&tiff, image::ImageFormat::Tiff),
        None => read,
    }
}

/// No image: left out, noted in `why` when `noted`.
fn leave_out(why: &AtomicBool, noted: bool) -> Option<ImageKind> {
    if noted {
        why.store(true, Ordering::Relaxed);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_SVGZ;

    /// A path is in a folder by its text, however its `..` and, on Windows, its prefix are written.
    #[test]
    fn filter_paths_stay_in_the_folder_lexically() {
        #[cfg(windows)]
        let (folder, inside, outside, back_inside) =
            (r"\\?\C:\art\own\.", "C:/art/own/img/a.png", r"C:\art\own\..\other\a.png", r"C:\art\own\..\own\img\a.png");
        #[cfg(not(windows))]
        let (folder, inside, outside, back_inside) = ("/art/own/.", "/art/own/img/a.png", "/art/own/../other/a.png", "/art/own/../own/img/a.png");
        let inside_folder = |path: &str| path_in_folder(Path::new(path), Path::new(folder));
        assert!(inside_folder(inside));
        assert!(!inside_folder(outside));
        assert!(inside_folder(back_inside));
        #[cfg(windows)]
        assert!(path_in_folder(Path::new("C:/art/café/img/a.png"), Path::new("C:/art/cafÉ")));
    }

    /// The warning for SVG images whose data can't be read as SVG.
    const NOT_SVG: &str = "SVG images were left out: they aren't well-formed SVG, or their entities expand to too much text";

    #[test]
    fn percent_decoding_needs_two_hex_digits() {
        assert_eq!(percent_decoded("a%41b"), "aAb");
        assert_eq!(percent_decoded("a%+1b"), "a%+1b");
        assert_eq!(percent_decoded("a%-1b"), "a%-1b");
    }

    #[test]
    fn hrefs_resolve_against_the_folder() {
        let sep = std::path::MAIN_SEPARATOR;
        let art = std::env::temp_dir().join("art");
        let art = art.to_str().unwrap();
        let found = format!("{art}{sep}photo one.png");
        assert_eq!(target("photo%20one.png", Some(art)), (found.clone(), Some(found)));
        assert!(target("photo.png", None).1.is_none());
        assert_eq!(target("file:///C:/art/a.png", None), (r"C:\art\a.png".into(), cfg!(windows).then(|| r"C:\art\a.png".into())));
        assert_eq!(target("https://example.com/a.png", Some(art)), ("https://example.com/a.png".into(), None));
        #[cfg(unix)]
        {
            assert_eq!(target("/abs/photo.png", Some("/art")), ("/abs/photo.png".into(), Some("/abs/photo.png".into())));
            assert_eq!(target("file:///home/a.png", None), ("/home/a.png".into(), Some("/home/a.png".into())));
        }
    }

    /// Without a folder, a link keeps its path as the href spells it, on every system; with one, a
    /// drive path keeps it too. The file to read is the absolute path that `craft_docpath`
    /// resolves on the running system.
    #[test]
    fn links_keep_hrefs_as_written() {
        let art = std::env::temp_dir().join("art");
        let art = art.to_str();
        for h in ["/abs/photo.png", r"\abs\photo.png", "C:/art/a.png", r"C:\art\a.png", "img/a.png"] {
            assert_eq!(target(h, None).0, h);
        }
        for h in ["C:/art/a.png", r"C:\art\a.png"] {
            assert_eq!(target(h, art).0, h);
        }
        assert_eq!(target("/abs/photo%20one.png", None).0, "/abs/photo one.png", "decoded");
        // The SVG's folder gives a rooted path its drive on Windows, and the link keeps that.
        let (link, file) = target("/abs/photo.png", art);
        let file = file.unwrap();
        assert!(Path::new(&file).is_absolute() && Path::new(&file).ends_with("abs/photo.png"), "{file}");
        assert_eq!(link, if cfg!(windows) { file } else { "/abs/photo.png".into() });
    }

    /// A folder that isn't absolute (`/tmp` on Windows, `art`) is taken from the working
    /// directory, so the files its SVG links to are read.
    #[test]
    fn a_folder_that_is_not_absolute_is_made_absolute() {
        let here = std::env::current_dir().unwrap();
        let (link, file) = target("photo.png", Some("art"));
        assert_eq!(file.as_deref().map(Path::new), Some(here.join("art").join("photo.png").as_path()));
        assert_eq!(link, file.unwrap());
        let (_, file) = target("photo.png", Some("/tmp"));
        let file = file.unwrap();
        assert!(Path::new(&file).is_absolute() && file.ends_with("photo.png"), "{file}");
    }

    #[test]
    fn hrefs_to_other_computers_are_not_read() {
        let art = std::env::temp_dir().join("art");
        for h in [
            r"\\192.0.2.1\share\x.png",
            "//192.0.2.1/share/x.png",
            "file:////192.0.2.1/share/x.png",
            "file://192.0.2.1/share/x.png",
            "%5C%5C192.0.2.1%5Cshare%5Cx.png",
        ] {
            assert!(target(h, art.to_str()).1.is_none(), "{h}");
            assert!(target(h, None).1.is_none(), "{h}");
        }
    }

    #[test]
    fn percent_escapes_decode() {
        assert_eq!(percent_decoded("a%20b%2"), "a b%2");
        assert_eq!(percent_decoded("%E2%82%AC"), "€");
    }

    /// SVGZ images unpack, all together, to at most what one SVGZ file may: past it, an image is
    /// left out and noted, where usvg unpacked it without a cap (#3563). Text that isn't packed
    /// isn't counted, and a broken SVGZ image is left out as one that isn't SVG.
    #[test]
    fn svgz_images_share_the_unpacking_cap() {
        let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="1" height="1"/></svg>"#;
        let (gz, plain) = (Arc::new(crate::compress(inner)), Arc::new(inner.as_bytes().to_vec()));
        let files = Files::default();
        let resolver = files.resolver(2);
        let opts = usvg::Options::default();
        let read = |mime: &str, bytes: &Arc<Vec<u8>>| matches!((resolver.resolve_data)(mime, bytes.clone(), &opts), Some(ImageKind::SVG(_)));
        assert!(read("image/svg+xml", &gz) && read("text/plain", &gz) && read("image/svg+xml", &plain));
        assert_eq!(files.unpacked.load(Ordering::Relaxed), 2 * inner.len() as u64);
        assert!(!read("image/svg+xml", &Arc::new(vec![0x1f, 0x8b, 8, 0, 1, 2])));
        assert_eq!(files.left_out(), [NOT_SVG], "broken, not too big");
        // What they unpack to is counted, not the text it decodes to (UTF-16 is twice as long),
        // and counted when it doesn't decode.
        let counted = |bytes: &[u8], svg: bool| {
            let before = files.unpacked.load(Ordering::Relaxed);
            assert_eq!(read("image/svg+xml", &Arc::new(crate::compress_bytes(bytes))), svg);
            files.unpacked.load(Ordering::Relaxed) - before
        };
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain(inner.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(counted(&utf16, true), utf16.len() as u64);
        assert_eq!(counted(&[0xff; 100], false), 100);
        files.unpacked.store(MAX_SVGZ - inner.len() as u64 + 1, Ordering::Relaxed);
        assert!(!read("image/svg+xml", &gz) && !read("text/plain", &gz));
        assert!(read("image/svg+xml", &plain), "not packed");
        let too_big = format!("SVGZ images were left out: together they unpack to more than {} MB", MAX_SVGZ >> 20);
        assert_eq!(files.left_out(), [too_big.as_str(), NOT_SVG]);
    }

    /// A linked SVGZ file is unpacked once, when it is read, within the same cap.
    #[test]
    fn a_linked_svgz_file_unpacks_once() {
        let inner = r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="1" height="1"/></svg>"#;
        let mut files = Files::default();
        let source = files.source("a.svgz", crate::compress(inner), LinkInfo::new("a.svgz"), 0, None).unwrap().unwrap();
        files.sources.insert("a.svgz".into(), source);
        assert_eq!(files.unpacked.load(Ordering::Relaxed), inner.len() as u64);
        let resolver = files.resolver(2);
        assert!(matches!((resolver.resolve_string)("a.svgz", &usvg::Options::default()), Some(ImageKind::SVG(_))));
        assert_eq!(files.unpacked.load(Ordering::Relaxed), inner.len() as u64);
        drop(resolver);
        files.unpacked.store(MAX_SVGZ, Ordering::Relaxed);
        assert!(files.source("b.svgz", crate::compress(inner), LinkInfo::new("b.svgz"), 0, None).unwrap().is_none(), "past the cap");
    }

    /// An SVG image gets what the SVGs around it leave of the depth cap.
    #[test]
    fn svg_images_get_what_is_left_of_the_depth_cap() {
        let svg = |n: usize| format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{}{}</svg>"#, "<g>".repeat(n), "</g>".repeat(n));
        let read = |around: usize, n: usize| {
            let files = Files::default();
            let resolver = files.resolver(around);
            let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg(n).into_bytes()), &usvg::Options::default());
            (matches!(kind, Some(ImageKind::SVG(_))), files.left_out().len())
        };
        assert_eq!(read(1, MAX_ELEMENT_DEPTH - 2), (true, 0));
        assert_eq!(read(2, MAX_ELEMENT_DEPTH - 2), (false, 1));
        assert_eq!(read(MAX_ELEMENT_DEPTH, 0), (false, 1));
    }

    /// The selector tests made measuring an SVG image count toward the limits when the image is
    /// left out as too deep, as they do when it is shown.
    #[test]
    fn selector_tests_of_svg_images_left_out_still_count() {
        let paths = "<path class='a' d='M0 0h1'/>".repeat(20);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><use href="#u2"/><use id="u2" href="#u1"/><use id="u1" href="#p"/><style>.a{{fill:red}}</style><path id="p" d="M0 0h1"/>{paths}</svg>"##
        );
        let files = Files::default();
        // Three levels left: the XML is two deep, the `<use>` copies four.
        let resolver = files.resolver(MAX_ELEMENT_DEPTH - 3);
        let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
        assert!(kind.is_none() && files.left_out().len() == 1, "{:?}", files.left_out());
        assert!(files.spent().rule_tests >= 20, "{:?}", files.spent());
    }

    /// An SVG image read again without a color that can't be read counts its selector tests once.
    #[test]
    fn selector_tests_of_an_image_with_an_unreadable_color_count_once() {
        let tests = |fill: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><style>svg > path{{fill:red;fill:{fill}}}</style><path d="M0 0h1v1z"/></svg>"#
            );
            let files = Files::default();
            let resolver = files.resolver(1);
            let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            assert!(matches!(kind, Some(ImageKind::SVG(_))), "{fill}");
            let spent = files.spent();
            (spent.tests, spent.rule_tests)
        };
        assert!(tests("blue").1 > 0);
        assert_eq!(tests("lab(1 2 3)"), tests("blue"));
    }

    /// The rules that the style sheets of an SVG image put in order again stay counted when its custom
    /// properties are worked out and its style sheets emptied.
    #[test]
    fn rules_moved_in_style_sheets_emptied_for_variables_still_count() {
        let sheets = "<style>#a{stroke:blue;fill:var(--x)}#b{fill:blue}</style><style>[fill]{stroke:red;--x:red}</style>";
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2">{sheets}<path id="a" fill="green" d="M0 0h1v1z"/></svg>"#);
        let xml = crate::import::parse(&svg).unwrap();
        let mut room = MAX_NESTED_SVG_TEXT as usize;
        let resolved = variables::resolve(&svg, &svg, &xml, &mut room).unwrap();
        let moves = budget::moves(&xml);
        assert!(moves.rule_tests > 0);
        assert_eq!(budget::moves(&crate::import::parse(&resolved.svg).unwrap()).rule_tests, 0, "{}", resolved.svg);
        let files = Files::default();
        let resolver = files.resolver(1);
        let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
        assert!(matches!(kind, Some(ImageKind::SVG(_))));
        assert!(files.spent().rule_tests >= moves.rule_tests, "{:?}", files.spent());
    }

    /// An SVG image that usvg rejects still counts its selector tests.
    #[test]
    fn selector_tests_of_svg_images_usvg_rejects_still_count() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="2"><style>svg > path{fill:red}</style><path d="M0 0h1"/></svg>"#;
        let files = Files::default();
        let resolver = files.resolver(1);
        let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
        assert!(kind.is_none());
        let spent = files.spent();
        assert_eq!((spent.elements, spent.bytes), (0, 0));
        assert!(spent.tests > 0 && spent.rule_tests > 0, "{spent:?}");
    }

    /// An SVG image with a `feConvolveMatrix` order usvg's multiply overflows is left out before
    /// usvg reads it, as the SVG holding it would be refused.
    #[test]
    fn svg_images_with_an_overflowing_convolve_order_are_left_out() {
        let read = |order: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><filter id="f"><feConvolveMatrix order="{order}" kernelMatrix="1"/></filter><rect width="4" height="4" filter="url(#f)"/></svg>"#
            );
            let files = Files::default();
            let resolver = files.resolver(1);
            let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            (matches!(kind, Some(ImageKind::SVG(_))), files.left_out())
        };
        let note = "SVG images were left out: the order of a feConvolveMatrix filter in them is too large";
        assert_eq!(read("2147483647"), (false, vec![note.to_string()]));
        assert_eq!(read("1"), (true, vec![]));
    }

    /// An SVG image with a gradient that links into a circle of links it isn't part of is read.
    #[test]
    fn svg_images_with_links_into_a_circle_are_read() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><linearGradient id="a" href="#b"/><linearGradient id="b" href="#c"><stop stop-color="#f00"/><stop offset="1"/></linearGradient><linearGradient id="c" href="#b"/><rect width="4" height="4" fill="url(#a)"/></svg>"##;
        let files = Files::default();
        let resolver = files.resolver(1);
        let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
        let Some(ImageKind::SVG(tree)) = kind else { panic!("{:?}", files.left_out()) };
        assert_eq!(tree.linear_gradients().len(), 1);
    }

    /// usvg reads an SVG image with the ids as they are written: a later element of another kind with
    /// the id a gradient has ends the links to it, so `y` keeps its link and the spread of `z`.
    #[test]
    fn links_in_svg_images_end_at_any_later_element_with_the_id() {
        // Of the copy a `<use>` makes, usvg keeps the ids inside the text.
        let shown = r#"<defs><text id="t"><tspan id="x">t</tspan></text></defs>"#;
        for (first, last) in [
            ("", r#"<text id="x"/>"#),
            ("", r#"<text><tspan id="x">t</tspan></text>"#),
            ("", r#"<use id="x"/>"#),
            ("", r#"<circle xml:id="x"/>"#),
            (shown, r##"<use href="#t"/>"##),
        ] {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4">{first}<linearGradient id="a" href="#y"/><linearGradient id="x" href="#y"/><linearGradient id="y" href="#z"><stop stop-color="#f00"/><stop offset="1"/></linearGradient><linearGradient id="z" href="#x" spreadMethod="reflect"/>{last}<rect width="4" height="4" fill="url(#y)"/></svg>"##
            );
            let files = Files::default();
            let resolver = files.resolver(1);
            let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            let Some(ImageKind::SVG(tree)) = kind else { panic!("{:?}", files.left_out()) };
            let spreads: Vec<_> = tree.linear_gradients().iter().map(|g| g.spread_method()).collect();
            assert_eq!(spreads, [usvg::SpreadMethod::Reflect], "{last}");
        }
    }

    /// The styles usvg copies count as in the text it reads, where a link left out can match a rule.
    #[test]
    fn styles_that_match_a_link_left_out_count() {
        let bytes = |c: &str| {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><style>[href=""]{{font-family:{}}}</style><filter id="a" href="#b"/><filter id="b" href="#c"/><filter id="c" href="{c}"/><rect width="4" height="4" filter="url(#a)"/></svg>"##,
                "f".repeat(1000)
            );
            let files = Files::default();
            let resolver = files.resolver(1);
            let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            assert!(matches!(kind, Some(ImageKind::SVG(_))), "{:?}", files.left_out());
            files.spent().bytes
        };
        assert_eq!(bytes("#b"), bytes(""));
    }

    /// Asserts that a file and an SVG image of `body` are read, the image with the warnings `notes`, but
    /// are too deep with the style `rules`.
    fn assert_rules_nest_too_deep(rules: &str, body: &str, notes: &[&str]) {
        for (rules, fits) in [("", true), (rules, false)] {
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><style>{rules}</style>{body}<rect width='4' height='4'/></svg>"
            );
            let read = crate::import(&svg);
            assert!(if fits { read.is_ok() } else { matches!(read, Err(SvgError::TooDeep(_))) }, "{fits}");
            let files = Files::default();
            let resolver = files.resolver(1);
            let kind = (resolver.resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            assert_eq!(matches!(kind, Some(ImageKind::SVG(_))), fits);
            let (left_out, kept): (Vec<_>, Vec<_>) = files.left_out().into_iter().partition(|w| w.starts_with("SVG images were left out"));
            assert_eq!(left_out.len(), usize::from(!fits), "{left_out:?}");
            assert_eq!(kept, if fits { notes } else { &[] }, "{fits}");
        }
    }

    /// Once the link of `y` is left out, rules paint every pattern in it with the next one: that chain is
    /// past the depth cap, in a file and in an SVG image.
    #[test]
    fn patterns_nested_by_the_links_left_out_count_toward_the_depth_cap() {
        let rules: String = (0..=MAX_ELEMENT_DEPTH).map(|i| format!("#y[href=''] #p{i}{{fill:url(#p{})}}", i + 1)).collect();
        let patterns: String = (0..=MAX_ELEMENT_DEPTH).map(|i| format!("<pattern id='p{i}'><rect/></pattern>")).collect();
        let body = format!(
            "<pattern id='x' href='#y'/><pattern id='y' href='#z'>{patterns}</pattern><pattern id='z' href='#y'/>\
             <rect width='4' height='4' fill='url(#x)'/>"
        );
        assert_rules_nest_too_deep(&rules, &body, &[links::OPENED]);
    }

    /// The same without a circle of links: the rules match the key written in place of a data URL, and
    /// mask the image in each mask with the next mask.
    #[test]
    fn masks_nested_by_the_keys_of_data_urls_count_toward_the_depth_cap() {
        let rules: String = (0..=MAX_ELEMENT_DEPTH).map(|i| format!("#i{i}[href='{DATA_URL_KEY}0']{{mask:url(#m{})}}", i + 1)).collect();
        let masks: String = (0..=MAX_ELEMENT_DEPTH)
            .map(|i| format!("<mask id='m{i}'><image id='i{i}' href='data:image/png,' width='1' height='1'/></mask>"))
            .collect();
        assert_rules_nest_too_deep(&rules, &masks, &[]);
    }

    /// An SVG file of 2 × 2 showing `hrefs`.
    fn linking(hrefs: &[&str]) -> Vec<u8> {
        let images: String = hrefs.iter().map(|h| format!(r#"<image href="{h}" width="1" height="1"/>"#)).collect();
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2">{images}</svg>"#).into_bytes()
    }

    /// The links of the SVG showing `hrefs` read as [`Files::read`] reads them, the files `served`
    /// by name, with the SVG files and bytes read for links starting at `reads` and `text`: the
    /// names of the files read, in order, and the files.
    fn read_links(hrefs: &[&str], served: &[(&str, Vec<u8>)], reads: usize, text: u64) -> (Vec<String>, Files) {
        let log = Mutex::new(vec![]);
        let read = |path: &str| {
            let name = Path::new(path).file_name()?.to_string_lossy().into_owned();
            log.lock().ok()?.push(name.clone());
            served.iter().find(|(n, _)| *n == name).map(|(_, bytes)| (bytes.clone(), LinkInfo::new(path)))
        };
        let folder = std::env::temp_dir().join("vectorcraft-svg-limits");
        let folder = folder.to_string_lossy();
        let opts = ImportOptions { folder: Some(&folder), file: None, read: Some(&read) };
        let svg = String::from_utf8(linking(hrefs)).unwrap();
        let xml = super::super::parse(&svg).unwrap();
        let mut warnings = vec![];
        let mut reading = Reading {
            opts: &opts,
            warnings: &mut warnings,
            placeholder: None,
            by_file: HashMap::new(),
            active: vec![],
            placed: false,
            svg_reads: reads,
            svg_text: text,
            added: 0,
            copied: HashSet::new(),
            stand_ins: vec![],
            let_go: vec![],
            measured: budget::Cost::default(),
            own: None,
        };
        let mut files = Files::default();
        files.sources = files.links_of(&svg, &xml, opts.folder, None, &mut Edits::default(), &mut reading);
        (log.into_inner().unwrap(), files)
    }

    /// The linked SVG files measured for their links share the limits: each of these keeps about
    /// 40 MB of declarations in the import's own cascade (its `:not()` rule), so the second one is
    /// shown without its links, and neither it nor the cascade reads them.
    #[test]
    fn linked_svg_files_share_the_limits_for_their_links() {
        let file = |png: &str| {
            let groups = "<g/>".repeat(400);
            let rule = format!("g:not(.x){{font-family:{}}}", "a".repeat(100_000));
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><style>{rule}</style>{groups}<image href="{png}" width="1" height="1"/></svg>"#)
                .into_bytes()
        };
        let served = [("a.svg", file("a.png")), ("b.svg", file("b.png")), ("a.png", png()), ("b.png", png())];
        let (log, _) = read_links(&["a.svg"], &served, 0, 0);
        assert_eq!(log, ["a.svg", "a.png"]);
        let (log, _) = read_links(&["a.svg", "b.svg"], &served, 0, 0);
        assert_eq!(log, ["a.svg", "a.png", "b.svg"]);
    }

    /// A linked SVG file past the limits alone (a `<use>` chain past the element limit) is shown
    /// without its links, and the linked SVG files after it still get what it left.
    #[test]
    fn a_linked_svg_file_past_the_limits_leaves_the_others_their_links() {
        let links: String = (1..=20).map(|i| format!(r##"<g id="g{i}"><use href="#g{0}"/><use href="#g{0}"/></g>"##, i - 1)).collect();
        let chain = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><defs><rect id="g0" width="1" height="1"/>{links}</defs><use href="#g20"/><image href="a.png" width="1" height="1"/></svg>"##
        );
        let served = [("a.svg", chain.into_bytes()), ("b.svg", linking(&["b.png"])), ("a.png", png()), ("b.png", png())];
        let (log, _) = read_links(&["a.svg", "b.svg"], &served, 0, 0);
        assert_eq!(log, ["a.svg", "b.svg", "b.png"]);
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn skipped_links_warn_when_a_later_file_makes_room_to_show_the_svg() {
        use vectorcraft_doc::source::with_free;

        let style = ";".repeat(budget::MAX_STYLE_PARTS + 1);
        let a = doc(&format!(r#"<rect width="1" height="1" style="{style}"/><image href="a.png" width="1" height="1"/>"#));
        let root = "<svg/>";
        let chunk = (root.len() + a.len()) as u64;
        let served = [("a.svg", a.into_bytes()), ("b.svg", doc(r#"<rect width="1" height="1"/>"#).into_bytes()), ("a.png", png())];
        for (hrefs, shown) in [(&["a.svg"][..], false), (&["a.svg", "b.svg"][..], true)] {
            with_free(Some(u64::MAX), None, || {
                chunks::with_chunks_of(chunk, u64::MAX, || {
                    chunks::reading(root, || {
                        let (log, files) = read_links(hrefs, &served, 0, 0);
                        assert_eq!(log.as_slice(), hrefs);
                        assert!(files.left_out().is_empty());
                        let opts = usvg::Options {
                            max_style_parts: budget::max_style_parts(),
                            image_href_resolver: files.resolver(2),
                            ..usvg::Options::default()
                        };
                        let image = (opts.image_href_resolver.resolve_string)("a.svg", &opts);
                        assert_eq!(matches!(image, Some(ImageKind::SVG(_))), shown);
                        if shown {
                            assert_eq!(files.left_out(), [SKIPPED_LINKS]);
                            assert!(files.refused().is_none());
                        } else {
                            assert!(files.left_out().is_empty());
                            assert!(matches!(files.refused(), Some(SvgError::TooManyStyles(budget::MAX_STYLE_PARTS))));
                        }
                    });
                });
            });
        }
    }

    fn png() -> Vec<u8> {
        let mut out = vec![];
        image::RgbaImage::new(1, 1).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn linked_note() -> String {
        format!(
            "images linked from linked SVG files were left out: once {MAX_NESTED_SVG_READS} SVG files or {} MB have been read for their links, the files they link to aren't read",
            MAX_NESTED_SVG_TEXT >> 20
        )
    }

    /// Every file read for a linked SVG file's links counts toward [`MAX_NESTED_SVG_TEXT`], a
    /// raster too, after the linked SVG file's own text: the file that passes it is left out, and
    /// no file after it is read.
    #[test]
    fn linked_files_past_the_text_limit_are_not_read() {
        let a = linking(&["one.png", "two.png", "three.png"]);
        let served = [("a.svg", a.clone()), ("one.png", png()), ("two.png", png()), ("three.png", png())];
        let (log, files) = read_links(&["a.svg"], &served, 0, MAX_NESTED_SVG_TEXT - (png().len() + a.len()) as u64);
        assert_eq!(log, ["a.svg", "one.png", "two.png"]);
        let Some(Source::Svg(a)) = files.sources.get("a.svg") else { panic!("a.svg is shown") };
        assert!(a.sources.contains_key("one.png") && a.sources.len() == 1, "{:?}", a.sources.keys());
        assert_eq!(files.left_out(), [linked_note()]);
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn linked_files_past_one_chunks_text_limit_need_memory() {
        use vectorcraft_doc::source::with_free;

        // Each file is read once, whatever links to it and whether or not there is the memory for it.
        let a = linking(&["one.png", "two.png", "two.png", "./two.png"]);
        let image = png();
        let text = MAX_NESTED_SVG_TEXT - (a.len() + image.len()) as u64;
        let served = [("a.svg", a), ("one.png", image.clone()), ("two.png", image)];
        for (free, shows_two) in [(0, false), (u64::MAX, true)] {
            let (log, files) =
                with_free(Some(free), None, || chunks::with_at_least(2, || chunks::reading("<svg/>", || read_links(&["a.svg"], &served, 0, text))));
            assert_eq!(log, ["a.svg", "one.png", "two.png"]);
            let Some(Source::Svg(a)) = files.sources.get("a.svg") else { panic!("a.svg is shown") };
            assert!(matches!(a.sources.get("one.png"), Some(Source::Raster(..))));
            assert_eq!(["two.png", "./two.png"].map(|link| a.sources.contains_key(link)), [shows_two; 2]);
            let notes = files.left_out();
            if shows_two {
                assert!(notes.is_empty(), "{notes:?}");
            } else {
                assert_eq!(notes, ["images were left out: they are too large for the available memory"]);
            }
        }
        // The text of the linked SVG file itself, which counts once it is unpacked.
        let served = [("a.svg", crate::compress(&doc("")))];
        for free in [0, u64::MAX] {
            let read = || read_links(&["a.svg"], &served, 0, MAX_NESTED_SVG_TEXT);
            let (_, files) = with_free(Some(free), None, || chunks::with_at_least(2, || chunks::reading("<svg/>", read)));
            assert_eq!(matches!(files.sources.get("a.svg"), Some(Source::Svg(_))), free > 0);
            assert_eq!(files.placeholders.len(), usize::from(free == 0));
        }
        // What its edits add: a placeholder stretches to its image's box.
        let a = linking(&["gone.png"]);
        let before = MAX_NESTED_SVG_TEXT - a.len() as u64;
        let served = [("a.svg", a)];
        for (chunks, free, is_kept) in [(1, 0, true), (2, 0, false), (2, u64::MAX, true)] {
            let read = || read_links(&["a.svg"], &served, 0, before);
            let (_, files) = with_free(Some(free), None, || chunks::with_at_least(chunks, || chunks::reading("<svg/>", read)));
            let is_edited = matches!(files.sources.get("a.svg"), Some(Source::Svg(a)) if a.text.contains("preserveAspectRatio"));
            assert_eq!(is_edited, is_kept, "{chunks} {free}");
            // An SVG file that is let go takes the placeholders in it along.
            let [(_, path)] = &files.placeholders[..] else { panic!("one placeholder: {:?}", files.placeholders) };
            assert!(path.ends_with(if is_kept { "gone.png" } else { "a.svg" }), "{path}");
        }
        // They add up: `b.svg` with its own fits in one chunk's limit, but not with those of `a.svg` too.
        let [a, b] = [linking(&["gone.png"]), linking(&["gone.png"])];
        let added = r#" preserveAspectRatio="none""#.len();
        let before = MAX_NESTED_SVG_TEXT + 1 - (a.len() + b.len() + 2 * added) as u64;
        let served = [("a.svg", a), ("b.svg", b)];
        let read = || read_links(&["a.svg", "b.svg"], &served, 0, before);
        let (_, files) = with_free(Some(0), None, || chunks::with_at_least(2, || chunks::reading("<svg/>", read)));
        assert_eq!(["a.svg", "b.svg"].map(|name| matches!(files.sources.get(name), Some(Source::Svg(_)))), [true, false]);
    }

    /// An SVG file in one that is let go keeps the placeholder in it where another image shows it.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_file_let_go_leaves_the_placeholders_of_a_file_shown_elsewhere() {
        use vectorcraft_doc::source::with_free;

        let [outer, inner] = [linking(&["inner.svg", "gone_outer.png"]), linking(&["gone_inner.png"])];
        // What `inner.svg` adds fits in one chunk's limit, and what `outer.svg` adds after it doesn't.
        let added = r#" preserveAspectRatio="none""#.len();
        let before = MAX_NESTED_SVG_TEXT + 1 - (outer.len() + inner.len() + 2 * added) as u64;
        let served = [("outer.svg", outer), ("inner.svg", inner)];
        let shown = |free: u64, links: &[&str]| {
            let read = || read_links(links, &served, 0, before);
            let (log, files) = with_free(Some(free), None, || chunks::with_at_least(2, || chunks::reading("<svg/>", read)));
            assert_eq!(log, ["outer.svg", "inner.svg", "gone_inner.png", "gone_outer.png"], "{free} {links:?}");
            let names = files.placeholders.iter().filter_map(|(_, path)| Path::new(path).file_name()).map(|name| name.to_string_lossy().into_owned());
            names.collect::<Vec<_>>()
        };
        assert_eq!(shown(0, &["outer.svg"]), ["outer.svg"]);
        assert_eq!(shown(0, &["outer.svg", "inner.svg"]), ["outer.svg", "gone_inner.png"]);
        assert_eq!(shown(0, &["outer.svg", "inner.svg", "./inner.svg"]), ["outer.svg", "gone_inner.png"]);
        assert_eq!(shown(u64::MAX, &["outer.svg", "inner.svg"]), ["gone_inner.png", "gone_outer.png"]);
    }

    /// A linked SVG file that is let go, as there isn't the memory for its placeholders, adds nothing to the limits.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_linked_svg_file_let_go_adds_no_chunks() {
        use vectorcraft_doc::source::with_free;

        let text = linking(&["gone.png"]);
        let length = text.len() as u64;
        let packed = crate::compress(std::str::from_utf8(&text).unwrap());
        for bytes in [text, packed] {
            let served = [("a.svg", bytes)];
            let chunks_after = |free: u64| {
                let read = || (read_links(&["a.svg"], &served, 0, MAX_NESTED_SVG_TEXT - length), chunks::most(1));
                let ((_, files), most) = with_free(Some(free), None, || chunks::with_chunks_of(length, u64::MAX, || chunks::reading("<svg/>", read)));
                (matches!(files.sources.get("a.svg"), Some(Source::Svg(_))), most)
            };
            assert_eq!([chunks_after(u64::MAX), chunks_after(0)], [(true, 2), (false, 1)]);
        }
    }

    /// The bytes of another image take no link from a placeholder that was let go with the SVG file that showed it,
    /// wherever they are in memory.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn other_bytes_take_no_link_from_a_file_that_is_let_go() {
        use vectorcraft_doc::source::with_free;

        let a = linking(&["gone.png"]);
        let before = MAX_NESTED_SVG_TEXT - a.len() as u64;
        let served = [("a.svg", a)];
        let read = || read_links(&["a.svg"], &served, 0, before);
        let (_, files) = with_free(Some(0), None, || chunks::with_at_least(2, || chunks::reading("<svg/>", read)));
        assert!(!matches!(files.sources.get("a.svg"), Some(Source::Svg(_))), "the file is let go");
        // The links of the placeholder in the file and of the one for the file, each with its place still taken.
        assert_eq!(files.links.len(), 2);
        assert!(files.links.iter().all(|(place, (bytes, _))| bytes.as_ptr() as usize == *place));
        // Enough that one of them gets the place of the placeholder when that is free.
        let others: Vec<Arc<Vec<u8>>> = (0..4096u32).map(|i| Arc::new(i.to_le_bytes().to_vec())).collect();
        let linked = others.iter().filter(|b| files.linked(&ImageKind::PNG(Arc::clone(b))).is_some()).count();
        assert_eq!(linked, 0);
    }

    /// A file that takes the files linked from linked SVG files past the limit of all the chunks is read before it is
    /// left out, so it needs its memory too.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_linked_file_past_the_limit_of_all_chunks_needs_memory() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let a = linking(&["b.svg"]);
        let before = 2 * MAX_NESTED_SVG_TEXT - a.len() as u64;
        let served = [("a.svg", a), ("b.svg", doc(&" ".repeat(5 << 20)).into_bytes())];
        // The first amount has room for `a.svg` alone.
        for (free, is_short) in [(SPARE_MEMORY + (8 << 20), true), (u64::MAX, false)] {
            let read = || read_links(&["a.svg"], &served, 0, before);
            let (log, files) = with_free(Some(free), None, || chunks::with_at_least(2, || chunks::reading("<svg/>", read)));
            assert_eq!(log, ["a.svg", "b.svg"]);
            let Some(Source::Svg(a)) = files.sources.get("a.svg") else { panic!("a.svg is shown") };
            assert!(a.sources.is_empty(), "{:?}", a.sources.keys());
            let noted = [&files.no_memory, &files.too_much_svg_read].map(|note| note.load(Ordering::Relaxed));
            assert_eq!(noted, [is_short, !is_short]);
        }
    }

    /// A linked file that is no image, or that can't be unpacked, leaves the limits as they were.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_rejected_linked_file_adds_no_chunks() {
        let packed = crate::compress(&"no image ".repeat(20));
        for bytes in [vec![b' '; 100], packed] {
            let served = [("a.svg", bytes)];
            let limits = chunks::with_chunks_of(10, 10, || {
                chunks::reading("<svg/>", || {
                    let (log, files) = read_links(&["a.svg"], &served, 0, 0);
                    assert_eq!(log, ["a.svg"]);
                    assert!(!matches!(files.sources.get("a.svg"), Some(Source::Svg(_))));
                    (chunks::most(1), chunks::most_unpacked())
                })
            });
            assert_eq!(limits, (1, crate::MAX_SVGZ));
        }
    }

    /// A linked file with SVG text that can't be shown, as it isn't XML, its root is another element or it has no
    /// size, leaves the limits as they were too, whether or not it has images. Those aren't read.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_linked_svg_file_that_cannot_be_shown_adds_no_chunks() {
        use vectorcraft_doc::source::with_free;

        let good = doc(r#"<rect width="1" height="1"/>"#);
        for (text, expected) in [
            (good.as_str(), 2),
            ("<svg><rect></svg>", 1),
            ("<svg><image></svg>", 1),
            ("<g><svg/></g>", 1),
            ("<svg width='0' height='2'/>", 1),
            ("<svg width='0%' height='2' viewBox='0 0 9 9'><image href='b.svg'/></svg>", 1),
            ("<svg height='-1'><image href='b.svg'/></svg>", 1),
        ] {
            for bytes in [text.as_bytes().to_vec(), crate::compress(text)] {
                let served = [("a.svg", bytes)];
                let read = || {
                    let (log, _) = read_links(&["a.svg"], &served, 0, 0);
                    assert_eq!(log, ["a.svg"]);
                    chunks::most(1)
                };
                let most =
                    with_free(Some(u64::MAX), None, || chunks::with_chunks_of(text.len() as u64, u64::MAX, || chunks::reading("<svg/>", read)));
                assert_eq!(most, expected, "{text}");
            }
        }
    }

    /// A file that nests too deep where it is found first adds its chunks where it is shown.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_linked_svg_file_too_deep_in_one_place_counts_in_another() {
        use vectorcraft_doc::source::with_free;

        let groups = |depth: usize, body: &str| format!("{}{body}{}", "<g>".repeat(depth), "</g>".repeat(depth));
        // Alone it fits, but not in the deep file that shows it first.
        let sheet = doc(&groups(MAX_ELEMENT_DEPTH / 2, r#"<rect width="1" height="1"/>"#));
        let deep = doc(&groups(MAX_ELEMENT_DEPTH / 2, r#"<image href="sheet.svg" width="1" height="1"/>"#));
        let read = |hrefs: &[&str]| {
            let served = [("deep.svg", deep.clone().into_bytes()), ("sheet.svg", sheet.clone().into_bytes())];
            let read = || {
                let (log, _) = read_links(hrefs, &served, 0, 0);
                (log.len(), chunks::most(1))
            };
            // Room in one chunk for either file, but not for both.
            let chunk = (deep.len().max(sheet.len()) + 6) as u64;
            with_free(Some(u64::MAX), None, || chunks::with_chunks_of(chunk, u64::MAX, || chunks::reading("<svg/>", read)))
        };
        assert_eq!(read(&["deep.svg"]), (2, 1));
        assert_eq!(read(&["deep.svg", "sheet.svg"]), (3, 2));
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_nested_svgz_needs_memory_for_its_new_chunks() {
        use vectorcraft_doc::source::with_free;

        let main = "<svg/>";
        let xml = super::super::parse(main).unwrap();
        let text = linking(&[]);
        let packed = crate::compress(std::str::from_utf8(&text).unwrap());
        let read = |path: &str| Some((packed.clone(), LinkInfo::new(path)));
        let opts = ImportOptions { read: Some(&read), ..ImportOptions::default() };
        let mut reading = Reading {
            opts: &opts,
            warnings: &mut vec![],
            placeholder: None,
            by_file: HashMap::new(),
            active: vec![],
            placed: false,
            svg_reads: 0,
            svg_text: MAX_NESTED_SVG_TEXT,
            added: 0,
            copied: HashSet::new(),
            stand_ins: vec![],
            let_go: vec![],
            measured: budget::Cost::default(),
            own: None,
        };
        let mut files = Files::default();
        chunks::with_chunks_of(text.len() as u64, packed.len() as u64 - 1, || {
            chunks::reading(main, || {
                chunks::add_file(identity("earlier.svg"), b" ").unwrap().keep();
                let mut read = |free, nested| with_free(Some(free), None, || files.file(Some("sheet.svgz"), nested, &xml, &mut None, &mut reading));
                assert!(matches!(read(0, true), Err(Past::Memory)));
                assert_eq!((chunks::most(1), chunks::most_unpacked()), (1, crate::MAX_SVGZ));
                assert!(chunks::add_file(identity("earlier.svg"), b" ").is_none());

                let outcome = read(u64::MAX, false).ok().unwrap();
                assert!(matches!(outcome.source, Ok(Source::Svg(_))));
                assert!(!outcome.capped);
                assert_eq!((chunks::most(1), chunks::most_unpacked()), (2, 2 * crate::MAX_SVGZ));
            });
        });
    }

    /// A linked file adds chunks to a short drawing, by its text when it is an SVGZ file.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_long_linked_file_raises_the_text_limit_of_a_short_drawing() {
        use vectorcraft_doc::source::with_free;

        let a = linking(&["one.png", "two.png"]);
        let image = png();
        for bytes in [a.clone(), crate::compress(std::str::from_utf8(&a).unwrap())] {
            // Room for the file's text and the first image in one chunk.
            let text = MAX_NESTED_SVG_TEXT - (a.len().max(bytes.len()) + image.len()) as u64;
            let served = [("a.svg", bytes), ("one.png", image.clone()), ("two.png", image.clone())];
            let read = |chunk: u64, free: u64| {
                let (_, files) = with_free(Some(free), None, || {
                    chunks::with_chunks_of(chunk, u64::MAX, || chunks::reading("<svg/>", || read_links(&["a.svg"], &served, 0, text)))
                });
                let Some(Source::Svg(a)) = files.sources.get("a.svg") else { panic!("a.svg is shown") };
                (a.sources.contains_key("two.png"), files.left_out())
            };
            let half = a.len() as u64 / 2;
            assert_eq!(read(half, u64::MAX), (true, vec![]));
            assert_eq!(read(u64::MAX, u64::MAX), (false, vec![linked_note()]), "one chunk");
            assert_eq!(read(half, 0), (false, vec!["images were left out: they are too large for the available memory".to_string()]));
        }
    }

    /// Once more than [`MAX_NESTED_SVG_READS`] SVG files are read for their links, the SVG file
    /// past it is left out inside a linked SVG file, and no file a linked SVG file links to is
    /// read (a nested link past the limit); rasters the imported SVG links to still are.
    #[test]
    fn linked_files_past_the_read_limit_are_not_read() {
        let served = [("a.svg", linking(&["b.svg", "two.png"])), ("b.svg", linking(&["one.png"])), ("one.png", png()), ("two.png", png())];
        let (log, files) = read_links(&["a.svg", "two.png"], &served, MAX_NESTED_SVG_READS - 1, 0);
        assert_eq!(log, ["a.svg", "b.svg", "two.png"]);
        let Some(Source::Svg(a)) = files.sources.get("a.svg") else { panic!("a.svg is shown") };
        assert!(a.sources.is_empty(), "{:?}", a.sources.keys());
        assert!(matches!(files.sources.get("two.png"), Some(Source::Raster(..))));
        assert_eq!(files.left_out().len(), 2, "{:?}", files.left_out());
        assert!(files.left_out().contains(&linked_note()));

        let served = [("a.svg", linking(&["b.svg"])), ("b.svg", linking(&["data:image/png;base64,"]))];
        let (log, files) = read_links(&["a.svg"], &served, MAX_NESTED_SVG_READS - 1, 0);
        assert_eq!(log, ["a.svg", "b.svg"]);
        let Some(Source::Svg(a)) = files.sources.get("a.svg") else { panic!("a.svg is shown") };
        let notes = files.left_out();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with("SVG images were left out: nested SVG images"));

        let svg = doc(r#"<filter id="f"><feImage href="b.svg"/></filter>"#);
        let xml = super::super::parse(&svg).unwrap();
        files.take_data_urls(&xml, &HashMap::new(), &mut Edits::default());
        files.within.lock().unwrap().push(Some(a.clone()));
        assert!((files.resolver(0).resolve_string)("b.svg", &usvg::Options::default()).is_none());
        assert_eq!(files.left_out(), notes);
    }

    #[test]
    fn the_linked_file_limit_only_suppresses_filter_warnings_for_capped_links() {
        let a = linking(&["one.png", "two.png"]);
        let text = MAX_NESTED_SVG_TEXT - a.len() as u64;
        let served = [("a.svg", a), ("one.png", png()), ("two.png", png())];
        let (log, files) = read_links(&["a.svg"], &served, 0, text);
        assert_eq!(log, ["a.svg", "one.png"]);
        let svg = doc(r#"<filter id="f"><feImage href="two.png"/><feImage href="filter.png"/></filter>"#);
        let xml = super::super::parse(&svg).unwrap();
        files.take_data_urls(&xml, &HashMap::new(), &mut Edits::default());
        let resolver = files.resolver(0);
        let opts = usvg::Options::default();
        let Some(Source::Svg(a)) = files.sources.get("a.svg") else { panic!("a.svg is shown") };
        files.within.lock().unwrap().push(Some(a.clone()));
        assert!((resolver.resolve_string)("two.png", &opts).is_none());
        assert_eq!(files.left_out(), [linked_note()]);
        assert!((resolver.resolve_string)("filter.png", &opts).is_none());
        assert!(files.left_out().iter().any(|note| note.starts_with(LINKED_FROM_FILTER)));
        files.within.lock().unwrap().pop();
        files.linked_from_filter.store(false, Ordering::Relaxed);
        assert!((resolver.resolve_string)("two.png", &opts).is_none());
        let notes = files.left_out();
        assert!(notes.contains(&linked_note()));
        assert!(notes.iter().any(|note| note.starts_with(LINKED_FROM_FILTER)));
    }

    /// Reading the SVG files the imported SVG links to, and their links, counts toward the
    /// limits: past them, such a file is still shown, but the files it links to aren't read.
    #[test]
    fn svg_files_the_imported_svg_links_to_are_shown_without_their_links_past_the_limits() {
        let served = [("a.svg", linking(&["one.png"])), ("one.png", png())];
        for (reads, text) in [(MAX_NESTED_SVG_READS, 0), (0, MAX_NESTED_SVG_TEXT)] {
            let (log, files) = read_links(&["a.svg"], &served, reads, text);
            assert_eq!(log, ["a.svg"], "one.png isn't read");
            let Some(Source::Svg(a)) = files.sources.get("a.svg") else { panic!("a.svg is shown") };
            assert!(a.sources.is_empty(), "{:?}", a.sources.keys());
            assert_eq!(files.left_out(), [linked_note()]);
        }
        // More of them than the limit: those past it are shown without their links.
        let names: Vec<String> = (0..MAX_NESTED_SVG_READS + 2).map(|i| format!("s{i}.svg")).collect();
        let hrefs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut served: Vec<(&str, Vec<u8>)> = hrefs.iter().map(|h| (*h, linking(&["one.png"]))).collect();
        served.push(("one.png", png()));
        let (log, files) = read_links(&hrefs, &served, 0, 0);
        assert_eq!(log.len(), hrefs.len() + 1, "one.png is read once");
        let with_links = hrefs.iter().filter(|h| matches!(files.sources.get(**h), Some(Source::Svg(s)) if s.sources.contains_key("one.png")));
        assert_eq!(with_links.count(), MAX_NESTED_SVG_READS);
        assert!(hrefs.iter().all(|h| matches!(files.sources.get(*h), Some(Source::Svg(_)))), "all shown");
        assert_eq!(files.left_out(), [linked_note()]);
    }

    /// An SVG file read once is kept by its file wherever it was read: another spelling of its
    /// href doesn't read it again, past the limits too.
    #[test]
    fn an_svg_file_is_read_once_past_the_limits() {
        let served = [("a.svg", linking(&["one.png"])), ("one.png", png())];
        let (log, files) = read_links(&["a.svg", "./a.svg", "%61.svg"], &served, MAX_NESTED_SVG_READS, 0);
        assert_eq!(log, ["a.svg"]);
        assert!(["a.svg", "./a.svg", "%61.svg"].iter().all(|h| matches!(files.sources.get(*h), Some(Source::Svg(_)))));
        // Read inside a linked SVG file, where its read passes the text limit: left out there,
        // and shown, not read again, where the imported SVG links to it.
        let x = linking(&["a.svg"]);
        let served = [("x.svg", x.clone()), ("a.svg", linking(&["one.png"])), ("one.png", png())];
        let (log, files) = read_links(&["x.svg", "./a.svg"], &served, 0, MAX_NESTED_SVG_TEXT - x.len() as u64);
        assert_eq!(log, ["x.svg", "a.svg"]);
        let Some(Source::Svg(x)) = files.sources.get("x.svg") else { panic!("x.svg is shown") };
        assert!(x.sources.is_empty(), "{:?}", x.sources.keys());
        let Some(Source::Svg(a)) = files.sources.get("./a.svg") else { panic!("a.svg is shown") };
        assert!(a.sources.is_empty(), "{:?}", a.sources.keys());
        assert_eq!(files.left_out().len(), 2, "{:?}", files.left_out());
    }

    /// A base64 data URL of `bytes` of type `mime`.
    fn data(mime: &str, bytes: &[u8]) -> String {
        format!("data:{mime};base64,{}", crate::base64_encode(bytes))
    }

    /// A PNG of `w` × 1.
    fn png_of(w: u32) -> Vec<u8> {
        let mut out = vec![];
        image::RgbaImage::new(w, 1).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    /// SVG text of 2 × 2 holding `body`.
    fn doc(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="2">{body}</svg>"#)
    }

    /// `svg` read as the import reads it, its data URLs changed to keys first, `spent` bytes of
    /// [`MAX_DATA_URL_BYTES`] already decoded: the files, and the PNG bytes of the images usvg
    /// made, filters' included, in order.
    fn read_keyed(svg: &str, spent: u64) -> (Files, Vec<Arc<Vec<u8>>>) {
        let xml = super::super::parse(svg).unwrap();
        let mut edits = Edits::default();
        let files = Files::read(svg, &xml, &ImportOptions::default(), Spent::default(), &mut edits, &mut vec![]);
        files.data_bytes.store(spent, Ordering::Relaxed);
        let text = edits.apply(svg).into_owned();
        let tree = {
            let height = depth::height(&xml, MAX_ELEMENT_DEPTH).unwrap();
            let opts = usvg::Options { image_href_resolver: files.resolver(height), ..usvg::Options::default() };
            usvg::Tree::from_str(&text, &opts).unwrap()
        };
        // Filters' images and SVG images' trees are subroots.
        fn pngs(g: &usvg::Group, out: &mut Vec<Arc<Vec<u8>>>) {
            for n in g.children() {
                match n {
                    usvg::Node::Group(g) => pngs(g, out),
                    usvg::Node::Image(im) => {
                        if let ImageKind::PNG(b) = im.kind() {
                            out.push(b.clone());
                        }
                    }
                    _ => {}
                }
                n.subroots(|g| pngs(g, out));
            }
        }
        let mut out = vec![];
        pngs(tree.root(), &mut out);
        (files, out)
    }

    /// A data URL shown by many `<use>` elements is decoded once, and every use gets the same
    /// image, where usvg decoded it again for each.
    #[test]
    fn a_data_url_is_decoded_once_however_often_it_is_used() {
        let png = png();
        let uses = r##"<use href="#p"/>"##.repeat(64);
        let svg = doc(&format!(r#"<defs><image id="p" href="{}" width="1" height="1"/></defs>{uses}"#, data("image/png", &png)));
        let (files, shown) = read_keyed(&svg, 0);
        assert_eq!(shown.len(), 64);
        assert!(shown.iter().all(|b| Arc::ptr_eq(b, &shown[0]) && **b == png));
        assert_eq!(files.data_bytes.load(Ordering::Relaxed), png.len() as u64);
        assert!(files.left_out().is_empty(), "{:?}", files.left_out());
    }

    /// A data URL in the drawing counts apart from the same one in a linked SVG file, so copies in the file don't
    /// stand in for the drawing's own.
    #[test]
    fn an_image_counts_apart_in_each_file_that_shows_it() {
        let url = data("image/png", &png());
        let (_, files) = read_links(&["a.svg", &url], &[("a.svg", linking(&[&url, &url]))], 0, 0);
        // The drawing as usvg gets it, with the key of its data URL.
        let keyed = String::from_utf8(linking(&["a.svg", &format!("{DATA_URL_KEY}0")])).unwrap();
        let opts = usvg::Options { image_href_resolver: files.resolver(2), ..usvg::Options::default() };
        usvg::Tree::from_str(&keyed, &opts).unwrap();
        let mut counts: Vec<usize> = files.came_in().into_values().collect();
        counts.sort_unstable();
        assert_eq!(counts, [1, 1, 2], "the file, the image in the drawing, and that in the file");
    }

    /// Tabs and line breaks in a data URL are skipped, also those inside a percent escape, in the data and
    /// in the base64 of it.
    #[test]
    fn breaks_inside_the_escapes_of_a_data_url_are_skipped() {
        let png = png();
        let escaped = |split: &str| png.iter().map(|b| format!("%{split}{b:02X}")).collect::<String>();
        let halves = png.iter().map(|b| format!("%{:X}&#13;{:X}", b >> 4, b & 15)).collect::<String>();
        let base64 = crate::base64_encode(&png).replacen('A', "%4&#9;1", 1);
        for href in [
            format!("data:image/png,{}", escaped("")),
            format!("data:image/png,{}", escaped("&#9;")),
            format!("data:image/png,{halves}"),
            format!("data:image/png;base64,{base64}"),
        ] {
            let (_, shown) = read_keyed(&doc(&format!(r#"<image href="{href}" width="1" height="1"/>"#)), 0);
            assert_eq!(shown.iter().map(|b| b.as_slice()).collect::<Vec<_>>(), [png.as_slice()], "{href}");
        }
    }

    /// The data URLs inside an SVG image get keys too: each is decoded once, together with the
    /// SVG image's own URL.
    #[test]
    fn data_urls_in_svg_images_are_decoded_once() {
        let png = png();
        let uses = r##"<use href="#p"/>"##.repeat(16);
        let inner = doc(&format!(r#"<defs><image id="p" href="{}" width="1" height="1"/></defs>{uses}"#, data("image/png", &png)));
        let svg = doc(&format!(r#"<image href="{}" width="2" height="2"/>"#, data("image/svg+xml", inner.as_bytes())));
        let (files, shown) = read_keyed(&svg, 0);
        assert_eq!(shown.len(), 16);
        assert_eq!(files.data_bytes.load(Ordering::Relaxed), (inner.len() + png.len()) as u64);
    }

    /// An `<feImage>`'s data URL gets a key too.
    #[test]
    fn fe_image_data_urls_are_decoded_once() {
        let png = png();
        let rects: String = (1..=8).map(|i| format!(r#"<rect width="{i}" height="1" filter="url(#f)"/>"#)).collect();
        let svg = doc(&format!(r#"<filter id="f"><feImage href="{}"/></filter>{rects}"#, data("image/png", &png)));
        let (files, shown) = read_keyed(&svg, 0);
        assert_eq!(shown.len(), 8);
        assert_eq!(files.data_bytes.load(Ordering::Relaxed), png.len() as u64);
    }

    /// Both hrefs get keys, and usvg still takes the plain `href` over `xlink:href`, in either
    /// order: only its URL is decoded.
    #[test]
    fn the_plain_href_still_wins_over_xlink_href() {
        let (one, two) = (png_of(1), png_of(2));
        let (one_url, two_url) = (data("image/png", &one), data("image/png", &two));
        for image in [
            format!(r#"<image href="{one_url}" xlink:href="{two_url}" width="1" height="1"/>"#),
            format!(r#"<image xlink:href="{two_url}" href="{one_url}" width="1" height="1"/>"#),
        ] {
            let (files, shown) = read_keyed(&doc(&image), 0);
            assert_eq!(shown.len(), 1);
            assert_eq!(*shown[0], one);
            assert_eq!(files.data_bytes.load(Ordering::Relaxed), one.len() as u64);
        }
    }

    /// An image whose data URL is written in an entity, and so in every element the entity
    /// makes, gets a key too.
    #[test]
    fn data_urls_written_in_entities_are_decoded_once() {
        let png = png();
        let uses = r##"<use href="#p"/>"##.repeat(16);
        let svg = format!(
            r#"<!DOCTYPE svg [<!ENTITY img "<image id='p' href='{}' width='1' height='1'/>">]>{}"#,
            data("image/png", &png),
            doc(&format!("<defs>&img;</defs>{uses}"))
        );
        let (files, shown) = read_keyed(&svg, 0);
        assert_eq!(shown.len(), 16);
        assert_eq!(files.data_bytes.load(Ordering::Relaxed), png.len() as u64);
    }

    /// An image with more pixels than one image may take now is called too large, also a TIFF with
    /// more strips than the decoder is given, which is unreadable when its pixels fit.
    #[test]
    fn tiffs_are_too_large_past_the_current_limit() {
        let channels = [vec![100; 16]];
        let gray = vectorcraft_testkit::tiff::Tiff { width: 4, height: 4, photometric: 1, bits: 8, channels: &channels, ..Default::default() };
        let small = vectorcraft_testkit::tiff::tiff(&gray);
        // 3,000,000 rows of 4 pixels, a strip each: ImageLength (257) and RowsPerStrip (278) as LONGs.
        let mut tall = small.clone();
        let directory = u32::from_le_bytes(tall[4..8].try_into().unwrap()) as usize;
        let entries = usize::from(u16::from_le_bytes([tall[directory], tall[directory + 1]]));
        let mut changed = vec![];
        for at in (0..entries).map(|i| directory + 2 + 12 * i) {
            let tag = u16::from_le_bytes([tall[at], tall[at + 1]]);
            let value: u32 = match tag {
                257 => 3_000_000,
                278 => 1,
                _ => continue,
            };
            tall[at + 2..at + 4].copy_from_slice(&4u16.to_le_bytes());
            tall[at + 8..at + 12].copy_from_slice(&value.to_le_bytes());
            changed.push(tag);
        }
        assert_eq!(changed, [257, 278]);
        assert_eq!(vectorcraft_doc::cmyk::oversized_tiff(&tall), Some((4, 3_000_000)));

        let read = |tif: &[u8], max: u64| {
            vectorcraft_doc::with_max_raster_alloc(max, || shown(Arc::new(tif.to_vec()), image::ImageFormat::Tiff).map(|shown| shown.is_some()))
        };
        assert_eq!(read(&small, vectorcraft_doc::MAX_RASTER_ALLOC), Ok(true));
        assert_eq!(read(&small, 63), Err(TooLarge), "64 bytes as RGBA");
        assert_eq!(read(&tall, 48_000_000), Ok(false));
        assert_eq!(read(&tall, 47_999_999), Err(TooLarge));
    }

    /// The data URLs decode to at most [`MAX_DATA_URL_BYTES`] together: a URL that fits what is
    /// left is decoded, and decoding stops where a URL would go past it, that image left out and
    /// noted.
    #[test]
    fn data_urls_past_the_limit_are_left_out() {
        let (small, big) = (png(), png_of(64));
        assert!(small.len() < big.len());
        let svg = doc(&format!(
            r#"<image href="{}" width="1" height="1"/><image href="{}" width="1" height="1"/>"#,
            data("image/png", &small),
            data("image/png", &big)
        ));
        let spent = MAX_DATA_URL_BYTES - (small.len() + big.len()) as u64 + 1;
        let (files, shown) = read_keyed(&svg, spent);
        assert_eq!(shown.len(), 1);
        assert_eq!(*shown[0], small);
        assert!(files.data_bytes.load(Ordering::Relaxed) <= MAX_DATA_URL_BYTES);
        assert_eq!(files.left_out(), [format!("images were left out: together their data URLs decode to more than {} MB", MAX_DATA_URL_BYTES >> 20)]);
        // A data URL usvg decodes itself counts too.
        let files = Files::default();
        files.data_bytes.store(MAX_DATA_URL_BYTES, Ordering::Relaxed);
        let resolver = files.resolver(1);
        assert!((resolver.resolve_data)("image/png", Arc::new(small.clone()), &usvg::Options::default()).is_none());
        drop(resolver);
        assert_eq!(files.left_out().len(), 1);
    }

    #[test]
    fn a_nested_svg_image_uses_the_resolvers_element_limit() {
        let svg = doc(r#"<rect width="1" height="1"/><rect width="2" height="2"/>"#);
        let shows = |opts: &usvg::Options| {
            let files = Files::default();
            let resolver = files.resolver(1);
            matches!((resolver.resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), opts), Some(ImageKind::SVG(_)))
        };
        assert!(shows(&usvg::Options::default()));
        assert!(!shows(&usvg::Options { max_elements: 1, ..usvg::Options::default() }));
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn added_image_text_needs_memory_past_one_chunk() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let svg = doc(r##"<linearGradient id="a" gradientTransform="scale(2)"/><linearGradient href="#a"/><rect width="1" height="1"/>"##);
        let read = |free| {
            chunks::with_at_least(2, || {
                chunks::reading(&svg, || {
                    with_free(Some(free), None, || {
                        let files = Files::default();
                        files.svg_text.store(MAX_NESTED_SVG_TEXT - svg.len() as u64, Ordering::Relaxed);
                        let (room, _) = files.room_for(&svg);
                        let image = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
                        (room, image.is_some(), files.no_memory.load(Ordering::Relaxed), files.too_much_svg_read.load(Ordering::Relaxed))
                    })
                })
            })
        };
        let available = 8 << 20;
        // The room holds the image's own text and one byte more.
        assert_eq!(read(SPARE_MEMORY + chunks::WRITTEN_COPIES * available as u64), (available + svg.len() + 1, true, false, false));
        assert_eq!(read(0), (2 * svg.len() + 1, false, true, false));
    }

    /// The images of an SVG of two chunks may take twice as much, while there is the memory for it. What is
    /// past one chunk's limit without that memory is left out, and the warning says so.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn the_limits_on_images_hold_for_each_chunk() {
        use vectorcraft_doc::source::with_free;

        let svg = doc(r#"<rect width="1" height="1"/>"#);
        let packed = crate::compress(&svg);
        let opts = usvg::Options::default();
        // What is spent when the image is read, by what its limit counts.
        type Spend = fn(&Files);
        let spends: [(Spend, &[u8]); 5] = [
            (|files| files.data_bytes.store(MAX_DATA_URL_BYTES, Ordering::Relaxed), svg.as_bytes()),
            (|files| files.svg_text.store(MAX_NESTED_SVG_TEXT, Ordering::Relaxed), svg.as_bytes()),
            (|files| files.unpacked.store(MAX_SVGZ, Ordering::Relaxed), &packed),
            (|files| files.svg_reads.store(MAX_NESTED_SVG_READS, Ordering::Relaxed), svg.as_bytes()),
            (|files| files.svg_images.store(MAX_NESTED_SVG_IMAGES, Ordering::Relaxed), svg.as_bytes()),
        ];
        let read = |chunks: u64, free: u64, (spend, bytes): (Spend, &[u8])| {
            let read = || {
                let files = Files::default();
                spend(&files);
                let shown = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(bytes.to_vec()), &opts).is_some();
                (shown, files.left_out())
            };
            chunks::with_at_least(chunks, || chunks::reading("<svg/>", || with_free(Some(free), None, read)))
        };
        for (at, spend) in spends.into_iter().enumerate() {
            let (shown, notes) = read(1, u64::MAX, spend);
            assert!(!shown && notes.len() == 1 && notes != [NO_MEMORY], "{at} {notes:?}");
            assert_eq!(read(2, u64::MAX, spend), (true, vec![]), "{at}");
            // The counts take no memory of their own.
            let expected = if at < 3 { (false, vec![NO_MEMORY.to_string()]) } else { (true, vec![]) };
            assert_eq!(read(2, 0, spend), expected, "{at}");
        }
        // The text of an SVGZ image is copied once it is unpacked, which takes memory of its own.
        let copied = |free: u64| read(2, vectorcraft_doc::source::SPARE_MEMORY + free, spends[2]);
        assert_eq!(copied(1 << 20), (false, vec![NO_MEMORY.to_string()]));
        assert_eq!(copied(8 << 20), (true, vec![]));
        // So is the text of a linked SVG file, once the files before it have one chunk's worth.
        let linked = |chunks: u64, before: u64, free: u64| {
            let read = || Files::default().source("a.svg", svg.as_bytes().to_vec(), LinkInfo::new("a.svg"), before, None).is_ok();
            chunks::with_at_least(chunks, || chunks::reading("<svg/>", || with_free(Some(free), None, read)))
        };
        let full = MAX_NESTED_SVG_TEXT;
        assert_eq!([linked(2, full - svg.len() as u64, 0), linked(2, full, 0), linked(2, full, u64::MAX)], [true, false, true]);
        // Past the limit of both chunks it is still read, with the memory for it. One chunk needs no look at that.
        assert_eq!([linked(2, 2 * full, 0), linked(2, 2 * full, u64::MAX), linked(1, 2 * full, 0)], [false, true, true]);
        // An image whose elements take the drawing past one chunk's limit.
        let shown = |free: u64| {
            let files = Files::default();
            files.set_spent(budget::Cost { elements: crate::import::MAX_SVG_ELEMENTS as u64, ..budget::Cost::default() });
            let read = || {
                let shown = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &opts).is_some();
                assert!(files.refused().is_none(), "the drawing opens without the image");
                (shown, files.left_out())
            };
            chunks::with_at_least(2, || chunks::reading("<svg/>", || with_free(Some(free), None, read)))
        };
        let element_room = chunks::with_at_least(2, || chunks::reading("<svg/>", budget::max_elements));
        if element_room >= crate::import::MAX_SVG_ELEMENTS as u64 + 2 {
            assert_eq!(shown(u64::MAX), (true, vec![]));
            assert_eq!(shown(0), (false, vec![NO_MEMORY.to_string()]));
        }
        // A data URL in the SVG's text is decoded in the same room.
        let url = data("image/png", &png());
        let decoded = |free: u64| {
            let files = Files::default();
            files.data_bytes.store(MAX_DATA_URL_BYTES, Ordering::Relaxed);
            let read = || (matches!(files.decode(&url), Decoded::Raster(..)), files.left_out());
            chunks::with_at_least(2, || chunks::reading("<svg/>", || with_free(Some(free), None, read)))
        };
        assert_eq!(decoded(u64::MAX), (true, vec![]));
        assert_eq!(decoded(0), (false, vec![NO_MEMORY.to_string()]));
        // The files that filters hold.
        let fits = |free: u64| {
            let files = Files::default();
            files.held_by_filters.store(MAX_FILTER_FILES, Ordering::Relaxed);
            let read = || (files.fits(&files.held_by_filters, 1), files.left_out());
            chunks::with_at_least(2, || chunks::reading("<svg/>", || with_free(Some(free), None, read)))
        };
        assert_eq!(fits(u64::MAX), (true, vec![]));
        assert_eq!(fits(0), (false, vec![NO_MEMORY.to_string()]));
    }

    /// A link that looks like a key, spelled plainly or with character references, in the
    /// imported SVG or in an SVG image, stays that link: it never shows a data URL's image.
    #[test]
    fn links_that_look_like_keys_stay_links() {
        let png = png();
        let url = data("image/png", &png);
        let inner = doc(&format!(r#"<image href="{DATA_URL_KEY}0" width="1" height="1"/>"#));
        let svg = doc(&format!(
            r#"<image href="{url}" width="1" height="1"/><image href="{DATA_URL_KEY}0" width="1" height="1"/><image href="&#118;{}0" width="1" height="1"/><image href="{}" width="2" height="2"/>"#,
            &DATA_URL_KEY[1..],
            data("image/svg+xml", inner.as_bytes())
        ));
        let (files, shown) = read_keyed(&svg, 0);
        // The data URL's image, then the placeholder of the missing file, twice; the SVG image's
        // link names no file there, so it shows nothing.
        assert_eq!(shown.len(), 3);
        assert_eq!(*shown[0], png);
        assert!(shown[1..].iter().all(|b| **b != png && files.link_of(b).is_some_and(|l| l.missing)));
        assert_eq!(files.data_number(&format!("{DATA_URL_KEY}00")), None);
        assert_eq!(files.data_number(&format!("{DATA_URL_KEY}+0")), None);
        assert_eq!(files.data_number(&format!("{DATA_URL_KEY}9")), None);
    }

    /// A PNG of `w` × `h` pixels that don't compress.
    fn noise(w: u32, h: u32) -> Vec<u8> {
        let mut v = 1u32;
        let mut next = || {
            v = v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (v >> 24) as u8
        };
        let mut out = vec![];
        let image = image::RgbaImage::from_fn(w, h, |_, _| image::Rgba([next(), next(), next(), next()]));
        image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    /// A new folder with the files `served` in it.
    fn folder_of(served: &[(&str, Vec<u8>)]) -> PathBuf {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("vectorcraft-svg-filter-files-{}-{made}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for (name, bytes) in served {
            std::fs::write(folder.join(name), bytes).unwrap();
        }
        folder
    }

    /// `svg` read as the import reads it, with the files `served` in its folder: the names of the files
    /// read, in order, the files, and the text usvg gets.
    fn read_filters(svg: &str, served: &[(&str, Vec<u8>)]) -> (Vec<String>, Files, String) {
        let log = Mutex::new(vec![]);
        let read = |path: &str| {
            log.lock().ok()?.push(Path::new(path).file_name()?.to_string_lossy().into_owned());
            Some((std::fs::read(path).ok()?, LinkInfo::new(path)))
        };
        let dir = folder_of(served);
        let folder = dir.to_string_lossy();
        let opts = ImportOptions { folder: Some(&folder), file: None, read: Some(&read) };
        let xml = super::super::parse(svg).unwrap();
        let mut edits = Edits::default();
        let files = Files::read(svg, &xml, &opts, Spent::default(), &mut edits, &mut vec![]);
        let text = edits.apply(svg).into_owned();
        std::fs::remove_dir_all(&dir).unwrap();
        (log.into_inner().unwrap(), files, text)
    }

    /// What a filter holds for the href whose key has number `n`.
    fn held_href(files: &Files, n: usize) -> Option<String> {
        files.data_href(&format!("{DATA_URL_KEY}{n}")).map(|(href, _)| href.to_string())
    }

    /// Asks for the image of the href whose key has number `n`, as usvg does for a filter that something
    /// uses.
    fn ask_for(files: &Files, n: usize) {
        let image = (files.resolver(0).resolve_string)(&format!("{DATA_URL_KEY}{n}"), &usvg::Options::default());
        assert!(matches!(image, Some(ImageKind::PNG(_))), "{n}");
    }

    /// The file that an `<image>` and two `<feImage>`s link to is read once, and both `<feImage>`s hold
    /// it as a data URL, once something uses their filter. The image stays linked.
    #[test]
    fn a_file_that_filters_and_an_image_link_to_is_read_once() {
        let image = r#"<image href="a.png" width="1" height="1"/>"#;
        let svg = |one: &str, two: &str| {
            let filter = format!(r#"<filter id="f"><feImage href="{one}"/><feImage xlink:href="{two}"/></filter>"#);
            doc(&format!("{filter}{image}"))
        };
        let (log, files, text) = read_filters(&svg("a.png", "./a.png"), &[("a.png", png())]);
        assert_eq!(log, ["a.png"]);
        assert_eq!(text, svg(&format!("{DATA_URL_KEY}0"), &format!("{DATA_URL_KEY}1")));
        for n in [0, 1] {
            assert_eq!(held_href(&files, n), None, "{n}: nothing uses the filter");
            ask_for(&files, n);
            assert_eq!(held_href(&files, n), Some(data("image/png", &png())), "{n}");
        }
        assert!(matches!(files.sources.get("a.png"), Some(Source::Raster(..))));
        assert!(!files.is_from_filter("a.png"));
    }

    /// Of the two links of an `<feImage>`, only the file of the one that wins is read, and the other,
    /// a file's, an SVG data URL or an element's, isn't left in the filter.
    #[test]
    fn a_filter_reads_the_link_that_wins() {
        for other in ["b.png", "data:image/svg+xml,x", "#b"] {
            let svg = doc(&format!(r#"<filter id="f"><feImage xlink:href="{other}" href="a.png"/></filter>"#));
            let (log, files, text) = read_filters(&svg, &[("a.png", png()), ("b.png", png_of(2))]);
            assert_eq!(log, ["a.png"], "{other}");
            let keyed = format!(r#"<filter id="f"><feImage xlink:href="{DATA_URL_KEY}1" href="{DATA_URL_KEY}0"/></filter>"#);
            assert_eq!(text, doc(&keyed), "{other}");
            ask_for(&files, 0);
            assert_eq!(held_href(&files, 0), Some(data("image/png", &png())), "{other}");
            assert_eq!(held_href(&files, 1).as_deref(), Some(NO_IMAGE), "{other}");
        }
    }

    /// A filter holds all the files it links to or none: none when one is missing, isn't a raster image
    /// or would make the filter too long, and when the link is where the filter's own text doesn't hold
    /// it. An SVG file's own links aren't read, nor is a file on another computer. An image with more
    /// pixels than a filter's images may have isn't held, however short its file is.
    #[test]
    fn a_filter_holds_all_its_files_or_none() {
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        let mut wide = vec![];
        let best = PngEncoder::new_with_quality(&mut wide, CompressionType::Best, FilterType::NoFilter);
        image::GrayImage::new(4097, 4096).write_with_encoder(best).unwrap();
        let served =
            [("a.png", png()), ("half.png", noise(300, 250)), ("big.png", noise(520, 520)), ("wide.png", wide), ("b.svg", linking(&["a.png"]))];
        assert!(data("image/png", &served[3].1).len() < SvgFilter::MAX_PICTURES, "only its pixels are too many");
        let fe = |hrefs: &[&str]| -> String { hrefs.iter().map(|h| format!(r#"<feImage href="{h}"/>"#)).collect() };
        let filter = |hrefs: &[&str]| doc(&format!(r#"<filter id="f">{}</filter>"#, fe(hrefs)));
        let entity = format!(r#"<!DOCTYPE svg [<!ENTITY img "<feImage href='a.png'/>">]>{}"#, doc(r#"<filter id="f">&img;</filter>"#));
        let beside_image = doc(&format!(r#"<filter id="f">{}</filter><image href="wide.png" width="1" height="1"/>"#, fe(&["wide.png"])));
        for (what, svg, held, read) in [
            ("two files that fit", filter(&["half.png", "a.png"]), 2, vec!["half.png", "a.png"]),
            ("one file twice", filter(&["half.png", "half.png"]), 2, vec!["half.png"]),
            ("too long together", filter(&["half.png", "half.png", "half.png"]), 0, vec!["half.png"]),
            ("too long alone", filter(&["big.png"]), 0, vec!["big.png"]),
            ("too many pixels", filter(&["wide.png"]), 0, vec!["wide.png"]),
            ("too many pixels in a file an image shows", beside_image, 0, vec!["wide.png"]),
            ("one missing", filter(&["a.png", "none.png"]), 0, vec!["a.png"]),
            ("an SVG file", filter(&["b.svg"]), 0, vec!["b.svg"]),
            ("another computer's", filter(&["https://example.com/a.png"]), 0, vec![]),
            ("in an entity", entity, 0, vec![]),
        ] {
            let (log, files, text) = read_filters(&svg, &served);
            assert_eq!(text.matches(DATA_URL_KEY).count(), held, "{what}");
            assert_eq!(log, read, "{what}");
            let left = files.data.lock().unwrap().links_from_filters.len();
            assert_eq!(left > 0, held == 0, "{what}: the links left are known as a filter's");
        }
    }

    /// A long link that another one wins over doesn't count toward how long a filter may be: only what is
    /// written in its place does. A data URL there counts with the pictures, another link with the rest.
    #[test]
    fn a_replaced_link_does_not_make_a_filter_too_long() {
        let served = [("a.png", noise(300, 250))];
        let room = SvgFilter::MAX_PICTURES - data("image/png", &served[0].1).len();
        for other in ["b".repeat(SvgFilter::MAX_XML), format!("data:image/svg+xml,{}", "b".repeat(room))] {
            let svg = doc(&format!(r#"<filter id="f"><feImage href="a.png" xlink:href="{other}"/></filter>"#));
            let (_, _, text) = read_filters(&svg, &served);
            assert_eq!(text, doc(&format!(r#"<filter id="f"><feImage href="{DATA_URL_KEY}0" xlink:href="{DATA_URL_KEY}1"/></filter>"#)));
        }
    }

    /// The pictures a filter holds as data URLs count with the files it links to.
    #[test]
    fn a_filter_holds_a_file_beside_its_own_pictures() {
        let served = [("a.png", noise(300, 250))];
        let room = SvgFilter::MAX_PICTURES - data("image/png", &served[0].1).len();
        for (length, held) in [(room, true), (room + 1, false)] {
            let head = "data:image/png,";
            let own = format!("{head}{}", "b".repeat(length - head.len()));
            let svg = doc(&format!(r#"<filter id="f"><feImage href="{own}"/><feImage href="a.png"/></filter>"#));
            let (_, _, text) = read_filters(&svg, &served);
            assert_eq!(text.contains("a.png"), !held, "{length}");
        }
    }

    /// A data URL that an entity writes many times counts toward the limit each time but the first, and one
    /// longer than a filter may hold isn't given.
    #[test]
    fn repeated_data_urls_share_the_limit_of_the_filters() {
        let url = data("image/png", &png());
        let long = format!("data:image/png;base64,{}", "A".repeat(SvgFilter::MAX_PICTURES));
        let (_, files, _) = read_filters(&doc(&format!(r#"<filter id="f"><feImage href="{url}"/><feImage href="{long}"/></filter>"#)), &[]);
        files.held_by_filters.store(MAX_FILTER_FILES - url.len(), Ordering::Relaxed);
        assert_eq!([0, 0, 0, 1].map(|n| held_href(&files, n)), [Some(url.clone()), Some(url), None, None]);
    }

    /// Every file read for a filter counts toward how much may be read for filters, one that no filter can
    /// hold too, and a file longer than what is left isn't read. A file is read once by whatever path. Once
    /// [`MAX_FILTER_PATHS`] paths are looked for, no other is.
    #[test]
    fn files_read_for_filters_share_a_limit() {
        let log = Mutex::new(vec![]);
        let read = |path: &str| {
            log.lock().ok()?.push(Path::new(path).file_name()?.to_string_lossy().into_owned());
            Some((std::fs::read(path).ok()?, LinkInfo::new(path)))
        };
        let text = b"not an image".to_vec();
        let left = text.len() + 2 * png().len() - 1;
        let dir = folder_of(&[("text.png", text), ("a.png", png()), ("b.png", png()), ("c.png", png())]);
        let folder = dir.to_string_lossy();
        let opts = ImportOptions { folder: Some(&folder), file: None, read: Some(&read) };
        let mut warnings = vec![];
        let reading = Reading {
            opts: &opts,
            warnings: &mut warnings,
            placeholder: None,
            by_file: HashMap::new(),
            active: vec![],
            placed: false,
            svg_reads: 0,
            svg_text: 0,
            added: 0,
            copied: HashSet::new(),
            stand_ins: vec![],
            let_go: vec![],
            measured: budget::Cost::default(),
            own: None,
        };
        let holds = |href: &str, held: &mut FilterFiles| {
            let svg = doc(&format!(r#"<filter id="f"><feImage href="{href}"/></filter>"#));
            let xml = super::super::parse(&svg).unwrap();
            let filter = xml.descendants().find(|n| n.has_tag_name((super::super::SVG_NS, "filter"))).unwrap();
            let links: Vec<FilterLink> = filter.children().filter_map(FilterLink::of).collect();
            Files::default().read_filter_files(&svg, filter, &links, &reading, held).is_some()
        };
        let mut held = FilterFiles::of(Some(&folder));
        held.left = left;
        let linked = ["text.png", "a.png", "b.png", "./a.png", "text.png"];
        assert_eq!(linked.map(|href| holds(href, &mut held)), [false, true, false, true, false]);
        assert_eq!(held.left, png().len() - 1);
        let looked_for = (0..MAX_FILTER_PATHS).map(|i| (i.to_string(), None)).collect();
        let mut held = FilterFiles { found: looked_for, ..FilterFiles::of(Some(&folder)) };
        assert!(!holds("c.png", &mut held));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(log.into_inner().unwrap(), ["text.png", "a.png"]);
    }

    /// A file that the reader gives more bytes of than may still be read isn't held, though its size on
    /// disk fits, and no more files are read.
    #[test]
    fn a_filter_read_larger_than_its_budget_uses_up_the_limit() {
        let dir = folder_of(&[("a.png", vec![0])]);
        let file = dir.join("a.png");
        let path = file.to_str().unwrap();
        let reads = AtomicUsize::new(0);
        let read = |path: &str| {
            reads.fetch_add(1, Ordering::Relaxed);
            Some((png(), LinkInfo::new(path)))
        };
        let opts = ImportOptions { folder: dir.to_str(), file: None, read: Some(&read) };
        let mut warnings = vec![];
        let reading = Reading {
            opts: &opts,
            warnings: &mut warnings,
            placeholder: None,
            by_file: HashMap::new(),
            active: vec![],
            placed: false,
            svg_reads: 0,
            svg_text: 0,
            added: 0,
            copied: HashSet::new(),
            stand_ins: vec![],
            let_go: vec![],
            measured: budget::Cost::default(),
            own: None,
        };
        let mut left = png().len() - 1;
        let files = Files::default();
        let result = files.filter_file(path, &file, Arc::from("a.png"), &reading, &mut left, &mut 0);
        assert!(result.is_none());
        assert_eq!(left, 0);
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        #[cfg(not(target_family = "wasm"))]
        chunks::with_at_least(2, || {
            chunks::reading("<svg/>", || {
                use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

                let held = with_free(Some(0), None, || FilterFiles::of(dir.to_str()));
                assert_eq!(held.left, 2 * MAX_FILTER_FILES);
                let size = png().len();
                // The size on disk still fits in one chunk's limit with this left, and the bytes read don't.
                let one_more = MAX_FILTER_FILES + 1;
                let room = SPARE_MEMORY + FILTER_FILE_COPIES * size as u64;
                for (free, mut left, read, remaining, short, shows) in [
                    (0, 0, 0, 0, false, false),
                    (0, size - 1, 0, size - 1, true, false),
                    (u64::MAX, size - 1, 1, 0, false, false),
                    (u64::MAX, size, 1, 0, false, true),
                    (room - 1, one_more, 1, one_more - size, true, false),
                    (room, one_more, 1, one_more - size, false, true),
                ] {
                    let files = Files::default();
                    let before = reads.load(Ordering::Relaxed);
                    let held = with_free(Some(free), None, || files.filter_file(path, &file, Arc::from("a.png"), &reading, &mut left, &mut 0));
                    assert_eq!(held.is_some(), shows);
                    assert_eq!(reads.load(Ordering::Relaxed) - before, read);
                    assert_eq!(left, remaining);
                    assert_eq!(files.no_memory.load(Ordering::Relaxed), short);
                }
            });
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A file that an `<image>` had read isn't read again for a filter. Past one chunk's budget it needs the
    /// memory for the texts of its data URL, and those of the files before it count. A drawing of one chunk
    /// needs none.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_reused_file_past_one_chunks_budget_needs_memory() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let read = |_: &str| -> Option<(Vec<u8>, LinkInfo)> { panic!("read again") };
        let opts = ImportOptions { folder: None, file: None, read: Some(&read) };
        let mut warnings = vec![];
        let image = shown(Arc::new(png()), image_format(&png()).unwrap()).ok().flatten().unwrap();
        let reading = Reading {
            opts: &opts,
            warnings: &mut warnings,
            placeholder: None,
            by_file: HashMap::from([("a.png".to_string(), Outcome::shown(Source::Raster(image.kind, image.bytes.clone(), false)))]),
            active: vec![],
            placed: false,
            svg_reads: 0,
            svg_text: 0,
            added: 0,
            copied: HashSet::new(),
            stand_ins: vec![],
            let_go: vec![],
            measured: budget::Cost::default(),
            own: None,
        };
        let size = image.bytes.len() as u64;
        let within = MAX_FILTER_FILES as u64 - size;
        let room = SPARE_MEMORY + (FILTER_FILE_COPIES - 1) * size;
        let hold = |free: u64, before: u64| {
            let files = Files::default();
            let (mut left, mut reused) = (chunks::count(MAX_FILTER_FILES), before);
            let held =
                with_free(Some(free), None, || files.filter_file("a.png", Path::new("a.png"), Arc::from("a.png"), &reading, &mut left, &mut reused));
            assert_eq!(left, chunks::count(MAX_FILTER_FILES));
            assert_eq!(reused, before + if held.is_some() { size } else { 0 });
            (held.is_some(), files.no_memory.load(Ordering::Relaxed))
        };
        assert_eq!(hold(0, within + 1), (true, false));
        chunks::with_at_least(2, || {
            chunks::reading("<svg/>", || {
                assert_eq!(hold(0, within), (true, false));
                assert_eq!(hold(room - 1, within + 1), (false, true));
                assert_eq!(hold(room, within + 1), (true, false));
            });
        });
    }

    /// The warning about the files embedded in filters names each once, and no more than [`MAX_NAMED`].
    #[test]
    fn the_files_embedded_in_filters_are_named() {
        let mut names = BTreeSet::new();
        assert_eq!(embedded_note(&names), None);
        names.extend(["b.png", "a.png", "b.png"]);
        assert_eq!(embedded_note(&names).as_deref(), Some("images linked from filters are embedded in the document: a.png, b.png"));
        let more: Vec<String> = (0..MAX_NAMED).map(|i| format!("c{i}.png")).collect();
        names.extend(more.iter().map(String::as_str));
        let note = embedded_note(&names).unwrap();
        assert!(note.ends_with("c7.png and 2 more"), "{note}");
    }

    /// The files that the filters in use hold take at most [`MAX_FILTER_FILES`] bytes. One that would pass
    /// that is left out, noted.
    #[test]
    fn files_held_by_filters_share_a_limit() {
        let url = data("image/png", &png());
        let svg = doc(r#"<filter id="f"><feImage href="a.png"/><feImage href="a.png"/></filter>"#);
        let (_, files, _) = read_filters(&svg, &[("a.png", png())]);
        ask_for(&files, 0);
        ask_for(&files, 1);
        files.held_by_filters.store(MAX_FILTER_FILES - url.len(), Ordering::Relaxed);
        assert_eq!(held_href(&files, 0), Some(url));
        assert!(files.left_out().is_empty());
        assert_eq!(held_href(&files, 1), None);
        assert_eq!(files.left_out(), [LINKED_FROM_FILTER]);
    }

    /// The nested SVG images read, decoded or not, take at most [`MAX_NESTED_SVG_TEXT`] bytes of
    /// text together: an image whose text goes past it is left out and noted. A broken image's
    /// text counts too, and its decoded place is given back.
    #[test]
    fn svg_images_share_the_text_cap() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="1" height="1"/></svg>"#;
        let broken = &svg[..20];
        let files = Files::default();
        let resolver = files.resolver(1);
        let opts = usvg::Options::default();
        let read =
            |text: &str| matches!((resolver.resolve_data)("image/svg+xml", Arc::new(text.as_bytes().to_vec()), &opts), Some(ImageKind::SVG(_)));
        assert!(!read(broken));
        assert_eq!(files.svg_text.load(Ordering::Relaxed), broken.len() as u64);
        assert_eq!((files.svg_reads.load(Ordering::Relaxed), files.svg_images.load(Ordering::Relaxed)), (1, 0));
        files.svg_text.store(MAX_NESTED_SVG_TEXT - svg.len() as u64, Ordering::Relaxed);
        assert!(read(svg));
        assert_eq!((files.svg_reads.load(Ordering::Relaxed), files.svg_images.load(Ordering::Relaxed)), (2, 1));
        assert_eq!(files.left_out(), [NOT_SVG]);
        assert!(!read(svg) && !read(broken));
        assert_eq!(files.svg_text.load(Ordering::Relaxed), MAX_NESTED_SVG_TEXT, "past the cap, nothing is read");
        let past = format!(
            "SVG images were left out: nested SVG images, valid or not, are read at most {MAX_NESTED_SVG_READS} times and {} MB of text",
            MAX_NESTED_SVG_TEXT >> 20
        );
        assert_eq!(files.left_out(), [past.as_str(), NOT_SVG]);
    }

    /// An SVG image's copied styles are measured in the text usvg reads: with a group marked as not
    /// isolated ([`crate::export::MIXES`]), every rule goes in the `style`s of the elements it matches,
    /// one after a comment in the style sheet too, which usvg doesn't read there. The selector tests of
    /// the image's own text still count.
    #[test]
    fn styles_written_in_svg_images_count_toward_the_copied_style_limit() {
        let svg = |mark: &str| {
            let sheet = format!("g{{fill:red}}<!-- -->rect{{font-family:{}!important}}", "a".repeat(1000));
            let uses = r##"<use href="#r"/>"##.repeat(10);
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><style>{sheet}</style><defs><rect id="r" width="1" height="1"/></defs><g{mark}>{uses}</g></svg>"#
            )
        };
        // Whether the image of `svg` is shown with `room` bytes of copied styles left, the files, and
        // the bytes it took.
        let show = |svg: String, room: u64| {
            let files = Files::default();
            let before = budget::MAX_COPIED_STYLES - room;
            files.set_spent(budget::Cost { bytes: before, ..budget::Cost::default() });
            let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            let bytes = files.spent().bytes - before;
            (matches!(kind, Some(ImageKind::SVG(_))), files, bytes)
        };
        let marked = svg(&format!(r#" {}="true""#, crate::export::MIXES));
        // Not marked: usvg reads no `font-family`.
        let (shown, files, bytes) = show(svg(""), 5_000);
        assert!(shown && bytes < 5_000 && files.refused().is_none(), "{bytes}");
        // Marked: each of the ten copies gets one.
        let (shown, files, bytes) = show(marked.clone(), 1 << 20);
        assert!(shown && bytes >= 10_000, "{bytes}");
        assert!(files.spent().rule_tests >= 20, "{:?}", files.spent());
        let (shown, files, bytes) = show(marked, 5_000);
        assert!(!shown && bytes == 0, "{bytes}");
        assert!(matches!(files.refused(), Some(SvgError::StylesTooLarge(64))), "{:?}", files.refused());
    }

    /// An SVG image left out because the text usvg reads nests too deep, here in the clip path given to a
    /// marked group ([`crate::export::MIXES`]), keeps only the selector tests made to measure it, not the
    /// ones usvg would make for each copy.
    #[test]
    fn an_svg_image_too_deep_after_its_edits_keeps_only_the_tests_made() {
        let show = |mark: &str| {
            let art = r#"<rect width="1" height="1"/>"#.repeat(30);
            let uses = r##"<use href="#a"/>"##.repeat(30);
            let svg = doc(&format!(r#"<style>rect{{fill:red}}</style><defs><g id="a">{art}</g></defs><g><g{mark}/></g>{uses}"#));
            let files = Files::default();
            // Room for the four levels of its own text.
            let kind = (files.resolver(MAX_ELEMENT_DEPTH - 4).resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            (matches!(kind, Some(ImageKind::SVG(_))), files.too_deep.load(Ordering::Relaxed), files.spent())
        };
        let (shown, too_deep, spent) = show("");
        assert!(shown && !too_deep && spent.rule_tests >= 30 * 30, "{spent:?}");
        let (shown, too_deep, spent) = show(&format!(r#" {}="true""#, crate::export::MIXES));
        assert!(!shown && too_deep && (1..30 * 30).contains(&spent.rule_tests), "{spent:?}");
        assert_eq!((spent.elements, spent.bytes), (0, 0));
    }

    /// An SVG image whose edited text both nests too deep and has more elements than are left, here for
    /// the clip path given to a marked group ([`crate::export::MIXES`]), is left out, and the SVG showing
    /// it is not refused. With room for its depth, the elements refuse the SVG.
    #[test]
    fn an_svg_image_too_deep_and_too_large_after_its_edits_is_left_out() {
        let svg = doc(&format!(r#"<g><g {}="true"/></g><g><g><rect width="1" height="1"/></g></g>"#, crate::export::MIXES));
        let most = budget::Cost::limits();
        let own = budget::check(&super::super::parse(&svg).unwrap(), most, usize::MAX).unwrap().elements;
        // Whether the image is shown, with room for its own text's elements and `levels` of depth, whether
        // it is noted as too deep, and the files.
        let show = |levels: usize| {
            let files = Files::default();
            files.set_spent(budget::Cost { elements: most.elements - own, ..budget::Cost::default() });
            let bytes = Arc::new(svg.clone().into_bytes());
            let kind = (files.resolver(MAX_ELEMENT_DEPTH - levels).resolve_data)("image/svg+xml", bytes, &usvg::Options::default());
            (matches!(kind, Some(ImageKind::SVG(_))), files.too_deep.load(Ordering::Relaxed), files)
        };
        // The four levels of its own text: the clip path makes a fifth.
        let (shown, too_deep, files) = show(4);
        assert!(!shown && too_deep && files.refused().is_none(), "{:?}", files.refused());
        assert_eq!(files.spent().elements, most.elements - own);
        let (shown, too_deep, files) = show(10);
        let too_large = matches!(files.refused(), Some(SvgError::TooLarge(_) | SvgError::TooLargeForMemory(..)));
        assert!(!shown && !too_deep && too_large, "{:?}", files.refused());
    }

    /// An SVG image whose edited text nests too deep and has more elements than are left, for the clip path
    /// given to a marked group ([`crate::export::MIXES`]), refuses the SVG showing it when its selector
    /// tests are past what is left too. With room for them it is left out.
    #[test]
    fn an_svg_image_past_the_selector_tests_after_its_edits_refuses_the_import() {
        let most = budget::Cost::limits();
        // Past the tests before any is made, and only with the tests of each copy a `<use>` shows.
        let rects = r#"<rect width="1" height="1"/>"#.repeat(3);
        let copied = format!(r##"<g id="a">{rects}</g>{}"##, r##"<use href="#a"/>"##.repeat(5));
        for art in [format!("<g><g>{rects}</g></g>"), copied] {
            let svg = doc(&format!(r#"<style>*{{fill:red}}</style><g><g {}="true"/></g>{art}"#, crate::export::MIXES));
            let own = budget::check(&super::super::parse(&svg).unwrap(), most, usize::MAX).unwrap();
            // The rule is tested once on each element.
            assert_eq!(own.rule_tests, own.elements, "{art}");
            // With the clip path and the path in it.
            let edited = own.elements + 2;
            // Whether the image is shown, with `tests` rule tests left, its own text's elements and its four
            // levels of depth, whether it is noted as too deep, and the files.
            let show = |tests: u64| {
                let files = Files::default();
                files.set_spent(budget::Cost {
                    elements: most.elements - own.elements,
                    rule_tests: most.rule_tests - tests,
                    ..budget::Cost::default()
                });
                let bytes = Arc::new(svg.clone().into_bytes());
                let kind = (files.resolver(MAX_ELEMENT_DEPTH - 4).resolve_data)("image/svg+xml", bytes, &usvg::Options::default());
                (matches!(kind, Some(ImageKind::SVG(_))), files.too_deep.load(Ordering::Relaxed), files)
            };
            let (shown, too_deep, files) = show(edited);
            assert!(!shown && too_deep && files.refused().is_none(), "{art}: {:?}", files.refused());
            let (shown, too_deep, files) = show(edited - 1);
            assert!(!shown && !too_deep, "{art}");
            assert!(matches!(files.refused(), Some(SvgError::StylesTooComplex)), "{art}: {:?}", files.refused());
        }
    }

    /// What an SVG image uses is followed in the text usvg reads: with a group marked as not isolated
    /// ([`crate::export::MIXES`]), the rules after a comment in the style sheet, which usvg doesn't read
    /// there, go in the `style`s of the elements they match.
    #[test]
    fn masks_written_in_svg_images_count_at_each_use() {
        let converted = |mark: &str| {
            let sheet = "g{fill:red}<!-- -->rect{mask:url(#m)!important}";
            let rects = r#"<rect width="1" height="1"/>"#.repeat(3);
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><style>{sheet}</style><mask id="m"><circle r="1"/></mask><g{mark}>{rects}</g></svg>"#
            );
            let files = Files::default();
            let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            assert!(matches!(kind, Some(ImageKind::SVG(_))));
            files.spent().converted
        };
        assert_eq!(converted(""), 0);
        // The mask and its circle, twice more.
        assert_eq!(converted(&format!(r#" {}="true""#, crate::export::MIXES)), 2 * 2);
    }

    /// usvg searches an SVG image for resources that use themselves before it finds out that the image
    /// has no size, so the searches of one it doesn't show count too, and nothing else it would make.
    #[test]
    fn searches_in_svg_images_without_a_size_count() {
        let spent = |width: usize| {
            let rects = r##"<rect width="1" height="1" fill="url(#b)"/>"##.repeat(20);
            let patterns = format!(r#"<pattern id="a">{rects}</pattern><pattern id="b">{rects}</pattern>"#);
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="2">{patterns}{rects}</svg>"#);
            let files = Files::default();
            let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            (kind.is_some(), files.spent())
        };
        let ((shown, all), (left_out, searches)) = (spent(2), spent(0));
        assert!(shown && !left_out && all.searched > 0 && all.walked > 0);
        assert_eq!(searches.searched, all.searched);
        assert_eq!((searches.elements, searches.converted, searches.walked), (0, 0, 0));
        assert_eq!(searches.listed, budget::Cost::default().listed);
    }

    /// What usvg reads at each use in an SVG image counts once for each SVG around the image.
    #[test]
    fn reads_in_svg_images_count_for_each_svg_around_them() {
        let read = |around: usize| {
            let shapes = r##"<circle r="1" mask="url(#m)"/>"##.repeat(2);
            let mut svg = doc(&format!(r#"<mask id="m" maskUnits="userSpaceOnUse" width="1" height="1"><circle r="1"/></mask>{shapes}"#));
            for _ in 1..around {
                svg = doc(&format!(r#"<image href="{}" width="1" height="1"/>"#, data("image/svg+xml", svg.as_bytes())));
            }
            let files = Files::default();
            // The images inside one are read with the same options.
            let opts = usvg::Options { image_href_resolver: files.resolver(1), ..usvg::Options::default() };
            let kind = (opts.image_href_resolver.resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &opts);
            assert!(matches!(kind, Some(ImageKind::SVG(_))));
            assert_eq!(files.svg_images.load(Ordering::Relaxed), around);
            files.spent().walked
        };
        // The mask and its circle, for each of the two shapes.
        assert_eq!(read(1), 2 * 2);
        assert_eq!(read(3), 3 * read(1));
    }

    /// The transforms written for linked gradients ([`super::super::server_transform`]) count toward
    /// the text cap.
    #[test]
    fn what_is_written_in_svg_images_counts_toward_the_text_cap() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><linearGradient id="a" gradientTransform="scale(2)"/><linearGradient href="#a"/><rect width="1" height="1"/></svg>"##;
        for (room, shown) in [(1000, true), (0, false)] {
            let files = Files::default();
            files.svg_text.store(MAX_NESTED_SVG_TEXT - svg.len() as u64 - room, Ordering::Relaxed);
            let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
            assert_eq!(matches!(kind, Some(ImageKind::SVG(_))), shown, "{room}");
            assert_eq!(files.left_out().is_empty(), shown, "{room}");
            // The elements of an image left out leave room for others.
            assert_eq!(files.spent().elements > 0, shown, "{room}");
        }
    }

    /// The style sheets of an SVG image stay where they are when moving them for art of zero size takes more
    /// text than is left. The image is shown, with a warning about the rules that this affects.
    #[test]
    fn style_sheets_that_dont_fit_beside_art_of_zero_size_are_warned_about() {
        let long = "a".repeat(1000);
        let rects = r#"<rect width="1" height="1"/>"#.repeat(50);
        let used = r##"<defs><svg id="n" width="1" height="1"/></defs><use href="#n" width="0"/>"##;
        let nested = r#"<svg id="n" width="0" height="1"/>"#;
        for (rule, art, warning) in [
            (r##"use[href="#n"] + rect{fill:red}"##, used, "style rules may not apply beside art of zero size"),
            ("#n{display:inline!important}", nested, "an SVG of zero size may be shown"),
        ] {
            let svg = doc(&format!("<style>{rule}rect{{font-family:{long}}}</style>{art}{rects}"));
            // Room for the rules in all the rectangles, and for those in some.
            for (room, warned) in [(1 << 20, false), (10 * long.len() as u64, true)] {
                let files = Files::default();
                files.svg_text.store(MAX_NESTED_SVG_TEXT - svg.len() as u64 - room, Ordering::Relaxed);
                let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
                assert!(matches!(kind, Some(ImageKind::SVG(_))), "{rule} {room}");
                let notes = files.left_out();
                let found = notes.iter().filter(|note| note.starts_with(warning)).count();
                assert_eq!((found, notes.len()), (usize::from(warned), usize::from(warned)), "{rule} {room}: {notes:?}");
            }
        }
    }

    /// An SVG of zero size in an SVG image goes in a group only where the group fits in the levels left for the
    /// image: another branch may take them all. Otherwise it is left out with a warning.
    #[test]
    fn wrappers_of_zero_size_svgs_fit_in_the_levels_of_the_image() {
        let nested = r#"<svg width="0" height="1" style="display:inline!important"><rect width="1" height="1"/></svg>"#;
        let deeper = r#"<g><g><rect width="1" height="1"/></g></g>"#;
        let flat = r#"<rect width="1" height="1"/>"#;
        for (beside, levels, warned) in [(flat, 3, 1), (flat, 4, 0), (deeper, 4, 0)] {
            let svg = doc(&format!("{nested}{beside}"));
            let files = Files::default();
            let bytes = Arc::new(svg.into_bytes());
            let kind = (files.resolver(MAX_ELEMENT_DEPTH - levels).resolve_data)("image/svg+xml", bytes, &usvg::Options::default());
            assert!(matches!(kind, Some(ImageKind::SVG(_))), "{beside} {levels}");
            assert_eq!(files.left_out().len(), warned, "{beside} {levels}: {:?}", files.left_out());
        }
    }

    /// An SVG image whose text grows past the text cap before usvg reads it is left out, and isn't read
    /// again where it is shown again. Style sheets stop being written in `style`s at the cap.
    #[test]
    fn an_svg_image_that_grows_past_the_text_cap_is_read_once() {
        let long = "a".repeat(1000);
        let rects = r#"<rect width="1" height="1"/>"#.repeat(50);
        let set = r#"<rect width="1" height="1" font-family="var(--f)"/>"#.repeat(50);
        let links = r##"<linearGradient href="#a"/>"##.repeat(200);
        let mixes = crate::export::MIXES;
        // The image, bytes it grows by at least, and whether its style sheet is what is written.
        let images = [
            (format!(r#"<style>rect{{font-family:{long}!important}}</style><g {mixes}="true">{rects}</g>"#), 45 * long.len(), true),
            (format!(r#"<style>rect[style]{{stroke:red}}rect{{font-family:{long}}}</style><g style="--c:red">{rects}</g>"#), 45 * long.len(), true),
            (format!(r#"<g style="--f:{long}">{set}</g>"#), 45 * long.len(), false),
            (format!(r#"<linearGradient id="a" gradientTransform="scale(2)"/>{links}<rect width="1" height="1"/>"#), 200 * 40, false),
            (format!("<style>g{{fill:unset!important;stroke:unset!important}}</style>{}{rects}", "<g/>".repeat(200)), 200 * 30, false),
        ];
        for (body, written, sheet) in images {
            let svg = doc(&body);
            let len = svg.len() as u64;
            let read = |files: &Files| {
                let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
                (matches!(kind, Some(ImageKind::SVG(_))), files.svg_reads.load(Ordering::Relaxed), files.svg_text.load(Ordering::Relaxed))
            };
            let files = Files::default();
            let (shown, _, text) = read(&files);
            assert!(shown && text >= len + written as u64, "{text}: {:?}", files.left_out());
            assert!(files.left_out().is_empty());
            // Room for its own text twice, and not for what is written.
            assert!(len < written as u64);
            let files = Files::default();
            files.svg_text.store(MAX_NESTED_SVG_TEXT - 2 * len, Ordering::Relaxed);
            let (shown, reads, text) = read(&files);
            assert!(!shown && reads == 1, "{reads}");
            assert!(if sheet { text == MAX_NESTED_SVG_TEXT + 1 } else { text > MAX_NESTED_SVG_TEXT }, "{text}");
            assert_eq!(files.left_out().len(), 1, "{:?}", files.left_out());
            assert_eq!(read(&files), (false, 1, text));
        }
    }

    /// An SVG image whose `style` gets past the limit on parts with what is written in it before usvg
    /// reads it is refused, as one past it as it came is.
    #[test]
    fn a_style_written_past_the_limit_on_parts_is_refused() {
        let mixes = crate::export::MIXES;
        let read = |parts: usize| {
            let svg = doc(&format!(r#"<g {mixes}="true" style="{}"><rect width="1" height="1"/></g>"#, ";".repeat(parts)));
            let files = Files::default();
            let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            (matches!(kind, Some(ImageKind::SVG(_))), files.refused())
        };
        // `;clip-path:…` after a last `;` makes two parts more.
        let (shown, refused) = read(budget::MAX_STYLE_PARTS - 2);
        assert!(shown && refused.is_none(), "{refused:?}");
        let (shown, refused) = read(budget::MAX_STYLE_PARTS - 1);
        assert!(!shown && matches!(refused, Some(SvgError::TooManyStyles(budget::MAX_STYLE_PARTS))), "{refused:?}");
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn an_svg_image_without_memory_for_its_written_styles_is_left_out() {
        use vectorcraft_doc::source::with_free;

        let mixes = crate::export::MIXES;
        // usvg reads nothing of a `style` that starts with a `;`.
        let style = format!("a:b{}", ";".repeat(budget::MAX_STYLE_PARTS - 1));
        let svg = doc(&format!(r#"<g><g {mixes}="true" style="{style}"/></g><g><g><rect width="1" height="1"/></g></g>"#));
        let bytes = Arc::new(svg.into_bytes());
        for (free, memory) in [(0, true), (u64::MAX, false)] {
            chunks::with_at_least(2, || {
                chunks::reading("<svg/>", || {
                    with_free(Some(free), None, || {
                        let files = Files::default();
                        // The original fits in four levels. The added clip path needs five.
                        let resolver = files.resolver(MAX_ELEMENT_DEPTH - 4);
                        let opts = usvg::Options { max_style_parts: budget::max_style_parts(), ..usvg::Options::default() };
                        assert!((resolver.resolve_data)("image/svg+xml", bytes.clone(), &opts).is_none());
                        assert!(files.refused().is_none());
                        let notes = files.left_out();
                        assert_eq!(notes.len(), 1, "{notes:?}");
                        assert_eq!(files.too_deep.load(Ordering::Relaxed), !memory, "{notes:?}");
                        if memory {
                            assert_eq!(notes, ["images were left out: they are too large for the available memory"]);
                        }
                    });
                });
            });
        }
    }

    /// An SVG image whose style sheets, all their texts read as one for what is written in it, have more
    /// rules and declarations than are kept is refused too, though the text usvg reads is short.
    #[test]
    fn an_image_whose_styles_would_be_cut_short_is_refused() {
        let mixes = crate::export::MIXES;
        let read = |rule: &str| {
            let svg = doc(&format!(r#"<style>a{{b:c!important}}<!-- -->{rule}</style><g {mixes}="true"><rect width="1" height="1"/></g>"#));
            let files = Files::default();
            let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.into_bytes()), &usvg::Options::default());
            (matches!(kind, Some(ImageKind::SVG(_))), files.refused())
        };
        let (shown, refused) = read("a,a{b:c}");
        assert!(shown && refused.is_none(), "{refused:?}");
        let (shown, refused) = read(&budget::rule_cut_short());
        assert!(!shown && matches!(refused, Some(SvgError::TooManyStyles(budget::MAX_STYLE_PARTS))), "{refused:?}");
    }

    /// Styles written for an element an entity repeats count each time, though the text holds them once.
    #[test]
    fn styles_written_for_repeated_entities_count_toward_the_text_cap() {
        let long = "a".repeat(1000);
        let uses = "&r;".repeat(20);
        let mixes = crate::export::MIXES;
        let svg = format!(
            r#"<!DOCTYPE svg [<!ENTITY r "<rect width='1' height='1' style='opacity:1'/>">]><svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><style>rect{{font-family:{long}!important}}</style><g {mixes}="true"/>{uses}</svg>"#
        );
        let files = Files::default();
        let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
        assert!(matches!(kind, Some(ImageKind::SVG(_))), "{:?}", files.left_out());
        assert!(files.svg_text.load(Ordering::Relaxed) >= 20 * long.len() as u64);
    }

    /// What each step writes for an element an entity repeats counts each time, with all else that is
    /// written, and an image that comes to the text cap exactly is shown.
    #[test]
    fn text_written_for_repeated_entities_counts_up_to_the_text_cap() {
        let long = "a".repeat(1000);
        let links = format!(r#"<linearGradient id="a" gradientTransform="scale(2)"/>{}"#, r##"<linearGradient href="#a"/>"##.repeat(200));
        let mixes = crate::export::MIXES;
        // An image that shows the element with the attributes `repeated` 20 times after `before`. Its own
        // text is longer than all that is written.
        let image = |repeated: &str, before: &str| {
            let (uses, own) = ("&r;".repeat(20), "x".repeat(40_000));
            format!(
                r#"<!DOCTYPE svg [<!ENTITY r "<rect width='1' height='1' {repeated}/>">]><svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><!--{own}-->{before}{uses}</g></svg>"#
            )
        };
        // Whether the image is shown with `spent` bytes read before it, and the bytes read then.
        let read = |svg: &str, spent: u64| {
            let files = Files::default();
            files.svg_text.store(spent, Ordering::Relaxed);
            let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
            (matches!(kind, Some(ImageKind::SVG(_))), files.svg_text.load(Ordering::Relaxed))
        };
        let mixing = format!(r#"<style>rect{{font-family:{long}!important}}</style><g {mixes}="true"/><g>"#);
        let images = [
            ("a variable", image("font-family='var(--f)'", &format!(r#"<g style="--f:{long}">"#))),
            (
                "a style sheet with a variable",
                image("style='opacity:1'", &format!(r#"<style>rect[style]{{stroke:red}}rect{{font-family:{long}}}</style><g style="--c:red">"#)),
            ),
            ("a style sheet with a mark", image("style='opacity:1'", &mixing)),
        ];
        // Those past the first, which takes the place of a style sheet or a custom property.
        let again = 19 * (long.len() - "var(--f)".len()) as u64;
        for (what, svg) in &images {
            let (shown, text) = read(svg, 0);
            assert!(shown && text >= svg.len() as u64 + again, "{what}: {text}");
            assert_eq!(read(svg, MAX_NESTED_SVG_TEXT - text), (true, MAX_NESTED_SVG_TEXT), "{what}");
            assert!(!read(svg, MAX_NESTED_SVG_TEXT - text + 1).0, "{what}");
        }
        // The transforms written count besides the repeated styles.
        let grown = |svg: &str| read(svg, 0).1 - svg.len() as u64;
        let transforms = grown(&doc(&links));
        assert!(transforms > 200 * 20, "{transforms}");
        assert!(grown(&image("style='opacity:1'", &format!("{links}{mixing}"))) >= again + transforms);
        // Colors: 19 copies of `fill:inherit`, and the first in place of `fill:unset`.
        assert_eq!(grown(&image("style='fill:unset'", "<g>")), 19 * 12 + 2);
    }

    /// The transforms written for what an entity repeats, and the names they get in style sheets, count as
    /// they do where the file holds each copy.
    #[test]
    fn transforms_written_for_repeated_entities_count_as_those_of_copies() {
        let grown = |svg: &str| {
            let files = Files::default();
            let kind = (files.resolver(1).resolve_data)("image/svg+xml", Arc::new(svg.as_bytes().to_vec()), &usvg::Options::default());
            assert!(matches!(kind, Some(ImageKind::SVG(_))), "{:?}", files.left_out());
            files.svg_text.load(Ordering::Relaxed) - svg.len() as u64
        };
        let server = "<linearGradient id='a' gradientTransform='scale(2)'/>";
        let sheet = "<style>[gradientTransform]{opacity:1}</style>";
        for (before, repeated) in [
            (server.to_string(), "<linearGradient href='#a'/>"),
            // One that is empty is written over.
            (server.to_string(), "<linearGradient href='#a' gradientTransform=''/>"),
            // One with its own gets a copy under another name.
            (format!("{sheet}{server}<linearGradient href='#a'/>"), "<linearGradient gradientTransform='scale(3)'/>"),
            (format!("{server}<linearGradient href='#a'/>"), sheet),
        ] {
            let svg = |doctype: &str, copies: &str| {
                format!(r#"{doctype}<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2">{before}{copies}<rect width="1" height="1"/></svg>"#)
            };
            let entity = svg(&format!(r#"<!DOCTYPE svg [<!ENTITY r "{repeated}">]>"#), &"&r;".repeat(20));
            let copies = svg("", &repeated.repeat(20));
            assert!(grown(&copies) > grown(&svg("", repeated)), "{repeated}");
            assert_eq!(grown(&entity), grown(&copies), "{repeated}");
        }
    }

    /// SVG import's pixels through craft-image-codecs (#778) are those the image crate decoded:
    /// the same layout and samples for PNG, GIF, WebP, TIFF and BMP at each depth the image
    /// crate writes, and JPEG samples within two steps.
    #[test]
    fn decoded_pixels_are_those_the_image_crate_read() {
        use image::{DynamicImage as D, ImageFormat as F};
        let rgba =
            image::RgbaImage::from_fn(9, 5, |x, y| image::Rgba([(x * 29) as u8, (y * 47) as u8, ((x + 2 * y) * 9) as u8, 255 - (x * y * 6) as u8]));
        let deep = image::ImageBuffer::<image::Rgba<u16>, _>::from_fn(9, 5, |x, y| {
            image::Rgba([(x * 7_001) as u16, (y * 12_007) as u16, 5, 65_535 - (x * y) as u16])
        });
        let images = [
            D::ImageRgba8(rgba.clone()),
            D::ImageRgb8(D::ImageRgba8(rgba.clone()).to_rgb8()),
            D::ImageLuma8(D::ImageRgba8(rgba.clone()).to_luma8()),
            D::ImageLumaA8(D::ImageRgba8(rgba).to_luma_alpha8()),
            D::ImageRgba16(deep.clone()),
            D::ImageLuma16(D::ImageRgba16(deep).to_luma16()),
        ];
        let mut checked = 0;
        for img in &images {
            for f in [F::Png, F::Gif, F::WebP, F::Tiff, F::Bmp, F::Jpeg] {
                let mut bytes = Vec::new();
                if img.write_to(&mut std::io::Cursor::new(&mut bytes), f).is_err() {
                    continue;
                }
                let what = format!("{f:?} {:?}", img.color());
                let want = image::load_from_memory_with_format(&bytes, f).unwrap();
                let (got, _) = super::decoded(&bytes, f).unwrap().unwrap_or_else(|| panic!("{what}"));
                let tolerance = if f == F::Jpeg { 2 * 257 } else { 0 };
                if f != F::Jpeg {
                    assert_eq!(got.color(), want.color(), "{what}");
                }
                let worst = got.to_rgba16().as_raw().iter().zip(want.to_rgba16().as_raw()).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(worst.is_some_and(|w| w <= tolerance), "{what}: {worst:?}");
                checked += 1;
            }
        }
        assert!(checked >= 20, "{checked}");
    }
}
