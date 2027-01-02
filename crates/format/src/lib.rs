//! The native `.vectorcraft` format.
//!
//! A `.vectorcraft` file is UTF-8 JSON, gzip-compressed when saved with Use Compression (told apart
//! by its magic bytes on open, whatever the version):
//! ```json
//! { "format": "vectorcraft", "version": 3, "generator": "VectorCraft 0.1.0",
//!   "preview": { "mime": "image/png", "data": "<base64>" },
//!   "profiles": { "<profile name>": { "mime": "application/vnd.iccprofile", "data": "<base64>" } },
//!   "pdf": { "mime": "application/pdf", "data": "<base64>" },
//!   "document": { …vectorcraft_doc::Document… },
//!   "images": { "<key>": { "mime": "image/png", "data": "<base64>" } } }
//! ```
//! It is lossless for everything in the document model; foreign data lives in `document.unknown`
//! and document keys a newer version added are kept (`Document::extra`). Only the images the
//! document uses are written. `preview` (optional) is a PNG of the first artboard, at most
//! [`PREVIEW_SIDE`] pixels on its longer side, for file browsers. `profiles` (optional, Embed ICC
//! Profiles) holds the ICC files of colour profiles the document is tagged with, for machines that
//! don't have them ([`load_file`] returns them). `pdf` (optional, Create PDF-Compatible File) is a
//! PDF of every artboard for apps that read PDF ([`pdf_content`]). An image only linked images
//! show is saved as its low-resolution preview (`"proxy": true`), unless saved with Include Linked
//! Files; the engine reads the linked file again when the document opens.
//!
//! Versions: v1 wrote anchors as `{p: {x, y}, in: {x, y}, out: {x, y}, kind}`; v2 as
//! `{p: [x, y], in?, out?, kind?}` with default-valued fields left out; v3 keeps the assigned colour
//! profiles in `document.color_profiles` (before: `document.unknown.colorProfiles`) and may be
//! compressed; v4 may keep large data (images, placed documents, the PDF, profiles of at least
//! [`INLINE_MAX`] bytes) after the JSON instead of in it: the JSON is followed by [`BLOB_MAGIC`] and
//! the bytes, and such an entry says where they are (`"blob": [offset, length]`) instead of giving
//! `data`; v5 may hold live stars; v6 may hold a document on an infinite canvas
//! (`document.canvas`, [`INFINITE_CANVAS_SINCE`]), which no older version is written for. A save
//! writes [`version_for`] the document unless told a version: 6 for an infinite canvas, a Pucker &
//! Bloat amount past 100% either way or a Mojikumi set that VectorCraft 0.28 added, 5 for any other
//! document, so apps that read version 5 open it. Every
//! version loads, and [`save_with`] writes any of them for older apps (under the
//! format name `drawcraft`, which every version reads). Readers reject files whose `version` is
//! newer than they support.
//!
//! The document has a version of its own (`document.version`, [`vectorcraft_doc::FORMAT_VERSION`]),
//! which readers do not check. A version 2 document's Twist effects turn clockwise for a positive
//! angle. A version 1 document's Twist angles are negated when it opens, unless the file is of
//! [`PLACED_SINCE`] or later and its `generator` is VectorCraft 0.21.0 or later, which turned them
//! clockwise already; [`save_with`] writes a version 1 document with them negated back for a file
//! version older than [`PLACED_SINCE`] ([`vectorcraft_doc::twist`]). A document before version 4 has
//! its Pucker & Bloat amounts halved when it opens
//! ([`vectorcraft_doc::Document::migrate_pucker_bloat`]); [`save_with`] writes a version 3 document
//! (version 1 with the Twist angles) with them doubled back for a file version older than
//! [`EFFECT_VALUES_SINCE`]. A document before version 5 has its Scribble angles, which turned clockwise,
//! negated when it opens ([`vectorcraft_doc::Document::migrate_scribble_angles`]), and they are
//! negated back for the same file versions.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

#[cfg(not(target_arch = "wasm32"))]
mod atomic;
#[cfg(all(unix, not(target_arch = "wasm32")))]
mod folder_flush;
mod legacy;
mod stream;
#[cfg(not(target_arch = "wasm32"))]
mod unfinished;
mod unflushed;
mod unpack;
#[cfg(windows)]
mod windows_replace;

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::io::Write;
use std::sync::Arc;

use craft_vectorcraft_format::{Contents, Head, Image, ReadError, Tail};
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserializer, Serialize};
use vectorcraft_brush::stored_art::StoredArt;
use vectorcraft_doc::geom::path::MAX_READ_ANCHORS;
use vectorcraft_doc::lost::Lost;
use vectorcraft_doc::node::{MAX_BUFFERED_VALUES, MAX_READ_NODES, with_node_budget_in_chunks};
use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, Source, SourceError, free_memory};
use vectorcraft_doc::{Document, ImageBlob, NodeKind};

#[cfg(all(not(target_arch = "wasm32"), feature = "test-access"))]
pub use atomic::refuse_next_rename;
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub use atomic::sync_parent;
#[cfg(not(target_arch = "wasm32"))]
pub use atomic::{
    OverwriteError, Replacing, keep_permissions, name_taken, names_kept_content, overwrite_cut_short, parent_flushed, put_in_place,
    read_only_location, rename_no_replace, start_parent_flush, sync_file, write_atomic, write_atomic_checked, write_atomic_checked_with,
    write_atomic_with, write_atomic_with_check, write_new_checked, write_new_with,
};
use craft_gzip::Gz;
pub use craft_vectorcraft_format::base64::{decode as base64_decode, decoded_len as base64_decoded_len, encode as base64_encode};
use craft_vectorcraft_format::stream::{FileHeader, Indent, KeyScan, write_file_json};
pub use craft_vectorcraft_format::{
    BLOB_MAGIC, COMPRESSED_SINCE, EXTENSION, ICC_MIME, INFINITE_CANVAS_SINCE, INLINE_MAX, LEGACY_EXTENSION, LIVE_STAR_SINCE, MIN_VERSION,
    PREVIEW_MAX, is_compressed, json_part, sniff,
};
#[cfg(all(unix, not(target_arch = "wasm32"), feature = "test-access"))]
pub use folder_flush::{HeldFolder, fail_next_folder_flush};
use stream::{Counted, Out};
#[cfg(not(target_arch = "wasm32"))]
pub use unfinished::{copies_left_by_a_save, remove_unfinished};
pub use unflushed::{Unflushed, noting_unflushed};
use unpack::Limits;
#[cfg(windows)]
pub use windows_replace::put as replace_keeping_permissions;

/// The newest version VectorCraft writes and opens. The shared envelope crate also accepts version 7,
/// for live hearts, arrows and gears, which this document model does not hold: such a file is
/// refused with [`FormatError::TooNew`].
pub const VERSION: u32 = INFINITE_CANVAS_SINCE;

/// The first version whose files keep placed documents, Color Halftone's Max Radius in pixels and
/// Twist angles as they are. A save for an older version writes placed documents as the art they
/// show, the radius in points and Twist angles negated back, as apps of those versions read them.
pub const PLACED_SINCE: u32 = 4;

/// The first version whose files keep Pucker & Bloat amounts and Scribble angles as they are.
/// VectorCraft 0.25.3 to 0.27 open version 5 files without looking at the document's own version,
/// move an anchor half its amount and turn the angles clockwise. A save for an older version than
/// this writes both values as those apps read them, in a version 3 document. Version 5 files that
/// hold a version 5 document (release candidates of 0.28 wrote them) open with their values as they
/// are.
///
/// A change to what a stored value means needs a new document version, its conversion both ways,
/// and a file version that apps reading the value the old way refuse or get converted.
pub const EFFECT_VALUES_SINCE: u32 = INFINITE_CANVAS_SINCE;

/// The most pixels on the longer side of the preview VectorCraft embeds ([`SaveOptions::preview`]):
/// the largest thumbnail size of the freedesktop.org thumbnail specification (xx-large). Files saved
/// before kept at most [`PREVIEW_MAX`] pixels, and readers take a preview of any size.
pub const PREVIEW_SIDE: u32 = 1024;

/// Bytes of a compressed file that may unpack to [`MAX_JSON`], [`MAX_BLOB`] and [`MAX_BLOBS`]. A longer
/// file may unpack to each of them once for each of these chunks, as far as the free memory has room; the
/// web app takes every file as one chunk ([`Chunks`]).
const COMPRESSED_CHUNK: u64 = 16 << 20;
/// Bytes of a file's JSON that may hold [`MAX_READ_NODES`] objects, [`MAX_READ_ANCHORS`] anchors and
/// [`MAX_BUFFERED_VALUES`] buffered values. Longer JSON may hold that once for each of these chunks, as
/// far as the free memory has room; the web app takes all of it as one chunk ([`Chunks`]).
const DOCUMENT_CHUNK: u64 = 64 << 20;
/// Most bytes the JSON of one chunk of a compressed file may unpack to (a guard against decompression
/// bombs, as are [`MAX_BLOB`] and [`MAX_BLOBS`]). A compressed save refuses a document past any of
/// them, so every file VectorCraft writes reads back. On wasm32 the cap is a quarter of the native
/// one: the JSON is deserialized into a document several times its size, and the 4 GiB address
/// space also holds the file, the JSON, the document and the app (#3587).
pub const MAX_JSON: u64 = if cfg!(target_arch = "wasm32") { 256 << 20 } else { 1 << 30 };
/// Most bytes one entry of the data after the JSON (an image, a placed document, the PDF, a
/// profile) may have for each chunk of a compressed file.
pub const MAX_BLOB: u64 = craft_vectorcraft_format::MAX_ENTRY;
/// Most bytes the entries after the JSON may have together for each chunk of a compressed file: 1 GiB
/// in the web build, whose 4 GiB address space also holds the JSON, the document and the app, so 4 GiB
/// of entries failed to allocate rather than being refused.
pub const MAX_BLOBS: u64 = if cfg!(target_arch = "wasm32") { 1 << 30 } else { 4 << 30 };
/// Most bytes one chunk of a compressed file whose JSON isn't followed by the marker where VectorCraft
/// puts it (hand-made or damaged files) may unpack to: it is unpacked whole.
const MAX_UNPACKED: u64 = 512 << 20;

/// How much reading a native file may unpack: a reader that needs less than [`load`] (a thumbnail
/// read from the embedded preview) gives smaller caps, so a file past them is refused
/// ([`FormatError::TooBig`]) before that much is unpacked or read. A cap larger than its default
/// ([`MAX_JSON`], [`MAX_BLOBS`]) counts as the default. The default caps apply to compressed files
/// only (an uncompressed file is in memory already), to each chunk of one; tighter ones apply to both
/// kinds of file, and to the whole file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadCaps {
    /// Most bytes the JSON may unpack to.
    pub json: u64,
    /// Most bytes the entries after the JSON (images, profiles, the PDF) may have together; each
    /// one is also at most [`MAX_BLOB`].
    pub blobs: u64,
}

impl Default for ReadCaps {
    fn default() -> Self {
        Self { json: MAX_JSON, blobs: MAX_BLOBS }
    }
}

impl ReadCaps {
    /// Each cap at most its default.
    fn within_defaults(self) -> Self {
        Self { json: self.json.min(MAX_JSON), blobs: self.blobs.min(MAX_BLOBS) }
    }
}

/// Is `ext` (without the dot, any case) a native document extension?
pub fn is_native_ext(ext: &str) -> bool {
    ext.eq_ignore_ascii_case(EXTENSION) || ext.eq_ignore_ascii_case(LEGACY_EXTENSION)
}

/// Is `ext` (without the dot, any case) the extension of a native document or template, which can embed a preview?
pub fn is_native_or_template_ext(ext: &str) -> bool {
    is_native_ext(ext) || ext.eq_ignore_ascii_case("vctemplate")
}

/// Does the file name or path end in a native document extension?
pub fn is_native_name(name: &str) -> bool {
    std::path::Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(is_native_ext)
}

#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error("not a VectorCraft file: {0}")]
    NotVectorcraft(String),
    #[error("file version {0} is newer than this VectorCraft supports ({VERSION})")]
    TooNew(u32),
    #[error("invalid image data for `{0}`")]
    BadImage(String),
    #[error("can't save version {0}: VectorCraft writes versions {MIN_VERSION} to {VERSION}")]
    BadVersion(u32),
    #[error("version {0} files can't be compressed: only version {COMPRESSED_SINCE} and later open compressed files")]
    CompressedTooOld(u32),
    #[error("an infinite canvas can't be saved as version {0}: only version {INFINITE_CANVAS_SINCE} and later open it")]
    InfiniteCanvasTooOld(u32),
    #[error("the file exceeds VectorCraft's read size limit")]
    TooBig,
    #[error("the document is too large to save compressed ({0}): save it with Use Compression off")]
    TooBigToCompress(String),
    /// The saved document would have more objects than any memory holds ([`check_size`]), more than the free
    /// memory holds in the version 1 form, or more objects or anchors than the native reader's budget. The last
    /// only happens in the web app: what VectorCraft writes for an object or an anchor takes more of the JSON than
    /// its share of [`DOCUMENT_CHUNK`].
    #[error("the document has more objects or path points than a VectorCraft file can hold. Save it in another format or split it.")]
    TooMuchArt,
    /// Every artboard reaches beyond the canvas, whose coordinate limit this holds. Reading removes such
    /// artboards and refuses a file with none left, so the file couldn't be opened again.
    #[error(
        "every artboard reaches beyond the canvas (more than {0} pt from the origin), so the file couldn't be opened again: make an artboard smaller or move it closer to the origin"
    )]
    ArtboardsBeyondCanvas(f64),
    #[error("can't encode the document: {0}")]
    Encode(String),
    /// The file can't be read any further, or the read was canceled.
    #[error(transparent)]
    Source(#[from] SourceError),
}

impl From<craft_vectorcraft_format::Error> for FormatError {
    fn from(e: craft_vectorcraft_format::Error) -> Self {
        match e {
            craft_vectorcraft_format::Error::Format(format) => FormatError::NotVectorcraft(format!("format is `{format}`")),
            craft_vectorcraft_format::Error::TooNew(version) => FormatError::TooNew(version),
            // The crate's other errors (`TooBig`: entries past the data after the JSON) keep their message.
            e => FormatError::NotVectorcraft(e.to_string()),
        }
    }
}

/// An error for a file of a version after [`VERSION`].
fn check_version(version: u32) -> Result<(), FormatError> {
    if version > VERSION { Err(FormatError::TooNew(version)) } else { Ok(()) }
}

/// Is data of this MIME type compressed already (no use compressing it again)?
fn is_packed(mime: &str) -> bool {
    matches!(mime, "image/jpeg" | "image/png" | "image/gif" | "image/webp")
}

/// The MIME type of a preview's bytes (JPEG or PNG).
fn preview_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xff, 0xd8]) { "image/jpeg" } else { vectorcraft_doc::links::PROXY_MIME }
}

/// How [`save_with`] writes a document.
#[derive(Clone, Debug)]
pub struct SaveOptions {
    /// Indented JSON (readable, diffable); compact otherwise. Compressed files are always compact.
    pub pretty: bool,
    /// gzip the file (Use Compression), for version [`COMPRESSED_SINCE`] and later.
    pub compress: bool,
    /// The version to write ([`MIN_VERSION`]`..=`[`VERSION`]): older ones for older apps.
    pub version: u32,
    /// A PNG preview to embed (at most [`PREVIEW_SIDE`] pixels on its longer side).
    pub preview: Option<Vec<u8>>,
    /// Include Linked Files: linked images keep the file's own bytes, not just their preview.
    pub include_linked: bool,
    /// Embed ICC Profiles: ICC files by profile name.
    pub profiles: BTreeMap<String, Vec<u8>>,
    /// Create PDF-Compatible File: a PDF of the document to carry.
    pub pdf: Option<Vec<u8>>,
    /// The application's PDF save preference, retained even when there are no artboards to draw.
    /// `None` omits this metadata, preserving the lower-level writer's existing output.
    pub pdf_compatible: Option<bool>,
    /// Decimal places to round path anchors and handles to ([`Document::round_geometry`]), at
    /// most [`MAX_PRECISION`] (a larger value rounds to that many); `None` writes them exactly.
    pub precision: Option<u8>,
    /// Settles the groups that placed documents become in a version older than [`PLACED_SINCE`]
    /// ([`placed_as_groups_settled`]). `None` leaves out the Pathfinder effects of those with a 3D effect.
    pub settle_groups: Option<fn(&mut Document)>,
    /// Write a document whose artboards all reach beyond its canvas too, for a program that takes the
    /// JSON itself, as an exporter plug-in does. [`load_file`] refuses such a file, so without this
    /// writing it is the error [`FormatError::ArtboardsBeyondCanvas`].
    pub artboards_beyond_canvas: bool,
}

/// The most decimal places [`SaveOptions::precision`] rounds path geometry to.
pub const MAX_PRECISION: u8 = 9;

impl Default for SaveOptions {
    fn default() -> Self {
        Self {
            pretty: false,
            compress: false,
            version: VERSION,
            preview: None,
            include_linked: false,
            profiles: BTreeMap::new(),
            pdf: None,
            pdf_compatible: None,
            precision: None,
            settle_groups: None,
            artboards_beyond_canvas: false,
        }
    }
}

impl SaveOptions {
    /// Can a file be written this way (a version [`save_with`] writes, compressed only for readers
    /// that open compressed files)?
    pub fn check(&self) -> Result<(), FormatError> {
        if !(MIN_VERSION..=VERSION).contains(&self.version) {
            return Err(FormatError::BadVersion(self.version));
        }
        if self.compress && self.version < COMPRESSED_SINCE {
            return Err(FormatError::CompressedTooOld(self.version));
        }
        Ok(())
    }

    /// The defaults for saving `doc` to disk: pretty when small (see [`Self::pretty_fits`]).
    /// The version is [`version_for`] the document.
    pub fn for_doc(doc: &Document) -> Self {
        let o = Self { version: version_for(doc), ..Self::default() };
        Self { pretty: o.pretty_fits(doc), ..o }
    }

    /// Is `doc` small enough to save pretty-printed with these options: at most
    /// [`PRETTY_MAX_OBJECTS`] objects, and at most [`PRETTY_MAX_BYTES`] of pretty-printed JSON
    /// as [`save_to`] writes the document with them (in their version)?
    /// Compressed files always use compact JSON.
    pub fn pretty_fits(&self, doc: &Document) -> bool {
        if self.compress {
            return false;
        }
        let objects: usize = doc.layers.iter().map(|l| l.count()).sum();
        objects <= PRETTY_MAX_OBJECTS && body(doc, self, save_budget()).is_ok_and(|b| pretty_size_at_most(&b, PRETTY_MAX_BYTES))
    }
}

/// Is the document in `b` at most `limit` bytes as pretty-printed JSON, indented as a pretty file
/// holds it? Serializing stops when a buffer of it passes the limit, so most of a large document is
/// not serialized.
fn pretty_size_at_most(b: &Body, limit: usize) -> bool {
    struct Capped {
        left: usize,
    }
    impl Write for Capped {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.left = self.left.checked_sub(buf.len()).ok_or_else(|| std::io::Error::other("over the limit"))?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    // The document is a member of the file's top-level object, indented one level more.
    write_body(&mut Indent { inner: Capped { left: limit }, on: true }, b.v1.as_ref(), &b.d, true).is_ok()
}

/// The document as [`save_to`] writes it, with the images it lists outside the document.
struct Body {
    d: Document,
    /// The version 1 form of `d`, written instead of it.
    v1: Option<serde_json::Value>,
    blobs: BTreeMap<String, ImageBlob>,
    /// Images only linked images show (see [`Document::linked_only_images`]).
    linked: std::collections::BTreeSet<String>,
    limited: Limited,
}

/// What opens changed from the file [`save_to`] wrote.
///
/// For the settings of effects (a hidden effect's too) and paragraphs that the file's version can't
/// hold, the file has the nearest value the apps of that version take, so its art looks different
/// there and when it opens here again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limited {
    /// Objects, artboards or guides, the ruler origin or the center of the drawing area beyond the
    /// canvas, which reading removes or resets ([`Document::has_beyond_canvas`]).
    pub beyond_canvas: bool,
    /// A Pucker & Bloat amount past 100% either way, before version [`EFFECT_VALUES_SINCE`]
    /// ([`Document::store_legacy_pucker_bloat`]).
    pub pucker_bloat: bool,
    /// A Color Halftone radius outside 4 to 127 pt, before version [`PLACED_SINCE`]
    /// ([`Document::halftone_radii_to_points`]).
    pub halftone_radius: bool,
    /// A Mojikumi set that apps before version [`EFFECT_VALUES_SINCE`] don't know
    /// ([`Document::store_known_mojikumi`]).
    pub mojikumi: bool,
}

/// `doc` as [`save_to`] writes it with `o`: without editing-mode working copies, with placed
/// documents as their art for older versions, path geometry rounded to `o.precision`, and its
/// images taken out. An infinite canvas is refused for a version older than
/// [`INFINITE_CANVAS_SINCE`]: apps of those versions would remove its far art. A document whose
/// artboards all reach beyond its canvas is refused too, since reading refuses it, unless
/// `o.artboards_beyond_canvas` is set. So is one with more objects or anchors than `budget` takes, when the
/// reader takes every file as one chunk.
fn body(doc: &Document, o: &SaveOptions, budget: Budget) -> Result<Body, FormatError> {
    let version = o.version;
    if doc.canvas.is_infinite() && version < INFINITE_CANVAS_SINCE {
        return Err(FormatError::InfiniteCanvasTooOld(version));
    }
    if !o.artboards_beyond_canvas && !doc.artboards.is_empty() && !doc.artboards.iter().any(|a| doc.canvas.contains_rect(a.rect)) {
        return Err(FormatError::ArtboardsBeyondCanvas(doc.coord_limit()));
    }
    let mut d = doc.without_edit_modes().into_owned();
    check_objects(&d)?;
    // Ruler guides are saved in the document's `guides` list, as before they were nodes, so every
    // version reads them.
    d.guides_to_saved();
    // Older apps don't know placed documents: they get the art the objects show, with its
    // resources. Otherwise resources only exporting adds are never saved. The images and placed
    // documents in the stored brushes' art, and the designs its graphs name, count as those in the
    // layers do.
    if version < PLACED_SINCE {
        groups_for_placed(&mut d, o.settle_groups);
    }
    let linked = with_brush_art(&mut d, |d| {
        if version >= PLACED_SINCE {
            d.drop_placed_resources();
        }
        d.linked_only_images()
    });
    // A clip's clipping path is saved first, under its art (the art placed documents became too):
    // versions that take a clip's first member as its clipping path read it there, and a compound
    // path or type, whose mark isn't saved, is found there again.
    put_clipping_paths(&mut d, vectorcraft_doc::ClippingPathAt::First);
    // The art placed documents became for older versions is rounded too.
    if let Some(decimals) = o.precision {
        d.round_geometry(decimals.min(MAX_PRECISION));
    }
    let beyond_canvas = d.has_beyond_canvas(d.canvas);
    // The blobs go in the file's `images` (only those the document uses).
    let blobs = std::mem::take(&mut d.images);
    if version < 3 {
        d.store_legacy_color_profiles();
    }
    // Every app that doesn't read version 6 moves an anchor half its Pucker & Bloat amount. Before
    // the conversions below, which mark the document a still earlier version. Those apps also turn a
    // Scribble's lines clockwise, whose conversion comes first: it leaves an earlier document alone.
    let mut limited = Limited { beyond_canvas, ..Limited::default() };
    if version < EFFECT_VALUES_SINCE {
        d.store_legacy_scribble_angles();
        limited.pucker_bloat = d.store_legacy_pucker_bloat();
        // Those apps refuse a file that names a Mojikumi set they don't know.
        limited.mojikumi = d.store_known_mojikumi();
    }
    // Apps before version 4 take Color Halftone's Max Radius in points (#3260), and predate
    // 0.21.0, turning Twist the other way. The radii first: their conversion runs only on a
    // document of version 3 or later, and the Twist one then marks it version 1.
    if version < PLACED_SINCE {
        limited.halftone_radius = d.halftone_radii_to_points();
        d.store_legacy_twist_angles();
    }
    // Older apps don't know live stars: they get the outline a star draws as a plain path.
    if version < LIVE_STAR_SINCE {
        d.live_stars_to_paths();
    }
    d.prune_svg_source_ids();
    // The reader takes more of a longer file, so what doesn't fit the first chunk is only checked once
    // it is written, unless the reader takes every file as one chunk. Before the version 1 form is made,
    // which takes memory for each object.
    if cfg!(target_family = "wasm") || budget.chunk == u64::MAX {
        budget.check_saved(d.native_read_size(), Chunks::default())?;
    }
    let v1 = if version == 1 { Some(v1_form(&d)?) } else { None };
    Ok(Body { d, v1, blobs, linked, limited })
}

/// Bytes of memory for an object in the version 1 form of a document, less than any object takes: its JSON map
/// alone takes more.
const V1_OBJECT: u64 = 256;

/// Bytes of memory for an anchor in that form, less than any anchor takes: it has four JSON maps, one for itself
/// and one for each of its points.
const V1_ANCHOR: u64 = 512;

/// The version 1 form of `d`. It is made in memory, with the art of an opacity mask for each object that has the
/// mask, so a document whose objects, anchors, type and meshes do not fit in the free memory is the error
/// [`FormatError::TooMuchArt`]. Where the free memory isn't known, they have to fit in [`ADDRESS_SPACE`].
fn v1_form(d: &Document) -> Result<serde_json::Value, FormatError> {
    let (objects, anchors) = d.native_read_size();
    let needed =
        (objects as u64).saturating_mul(V1_OBJECT).saturating_add((anchors as u64).saturating_mul(V1_ANCHOR)).saturating_add(type_and_mesh_bytes(d));
    if needed > free_memory().unwrap_or(ADDRESS_SPACE) {
        return Err(FormatError::TooMuchArt);
    }
    let mut v = serde_json::to_value(d).map_err(encode_err)?;
    legacy::anchors_to_v1(&mut v);
    Ok(v)
}

/// Bytes of memory that `value` holds beside itself, without what its maps and lists keep free.
fn held_bytes(value: &serde_json::Value) -> u64 {
    use serde_json::Value;
    match value {
        Value::String(text) => text.len() as u64,
        Value::Array(list) => list.iter().map(|v| size_of::<Value>() as u64 + held_bytes(v)).sum(),
        Value::Object(map) if !map.is_empty() => {
            let entries = (map.len() * size_of::<(String, Value)>()) as u64;
            entries.max(V1_OBJECT) + map.iter().map(|(key, v)| key.len() as u64 + held_bytes(v)).sum::<u64>()
        }
        _ => 0,
    }
}

/// Bytes of memory for the type and the gradient meshes in the version 1 form of `d`, the art of an opacity mask
/// counted for each object that has the mask. Each object's own values are made once, one object at a time.
fn type_and_mesh_bytes(d: &Document) -> u64 {
    // A value that can't be made stops the save when the version 1 form of the document is made.
    fn of(value: impl Serialize) -> u64 {
        serde_json::to_value(value).map_or(0, |v| held_bytes(&v))
    }
    let mut bytes = 0u64;
    vectorcraft_doc::swatches::walk_with_mask_uses(d.saved_roots().map(|root| &**root), &mut |n, uses| {
        let held = match &n.kind {
            NodeKind::Text(text) => of(&**text),
            NodeKind::Mesh(mesh) => of(mesh),
            _ => return,
        };
        bytes = bytes.saturating_add(held.saturating_mul(uses as u64));
    });
    bytes
}

/// The bytes that one program can address at most: 47 bits on a 64-bit processor.
const ADDRESS_SPACE: u64 = if usize::BITS < 64 { usize::MAX as u64 } else { 1 << 47 };

/// Fails with [`FormatError::TooMuchArt`] when the file of `doc` would have more objects than any memory holds,
/// so that nothing could open it. A file has the art of an opacity mask once for each object that shares the
/// mask, so masks in the art of shared masks can make that many objects of a small document. Every save checks
/// this before it writes. Call it before other work on a file that can take long.
pub fn check_size(doc: &Document) -> Result<(), FormatError> {
    check_objects(&doc.without_edit_modes())
}

/// [`check_size`] for a document without editing-mode working copies.
fn check_objects(d: &Document) -> Result<(), FormatError> {
    let (objects, _) = d.native_read_size();
    if objects as u64 > ADDRESS_SPACE / size_of::<vectorcraft_doc::Node>() as u64 { Err(FormatError::TooMuchArt) } else { Ok(()) }
}

/// `f` run on `d` with the art of its stored brushes set on it with the ids it is stored with
/// ([`StoredArt::mount_as_stored`]); the brushes whose art `f` changed are then written back into
/// the library, and the art is taken off `d` again. `f` runs on `d` as it is when no stored brush's
/// art holds an image, a placed document or a graph, or when art is set on `d` already.
pub fn with_brush_art<T>(d: &mut Document, f: impl FnOnce(&mut Document) -> T) -> T {
    if !d.mounted_art.is_empty() {
        return f(d);
    }
    let art = StoredArt::read_with_graphs(d);
    if art.is_empty() {
        return f(d);
    }
    art.mount_as_stored(d);
    let out = f(d);
    art.write_back(d);
    out
}

/// Normalize document clipping order and the override paths in every stored brush. Temporary
/// brush projections retain native-first order: their non-path clipping marks are not serialized.
/// Existing mounted art keeps its owners and follows the requested display or wire order.
pub fn put_clipping_paths(d: &mut Document, at: vectorcraft_doc::ClippingPathAt) {
    let art = StoredArt::read_all(d);
    put_clipping_paths_with(d, art, at);
}

/// [`put_clipping_paths`] with `art`, all the stored brush art of `d` ([`StoredArt::read_all`]).
fn put_clipping_paths_with(d: &mut Document, art: StoredArt, at: vectorcraft_doc::ClippingPathAt) {
    if art.is_empty() {
        d.put_clipping_paths(at);
        return;
    }
    let mounted = std::mem::take(&mut d.mounted_art);
    art.mount_as_stored(d);
    let native_roots = d.mounted_art.len();
    d.mounted_art.extend(mounted);
    d.put_clipping_paths_with_native_art(at, native_roots);
    let mounted = d.mounted_art.split_off(native_roots);
    art.write_back(d);
    d.mounted_art = mounted;
}

/// Every placed document in `d`'s art, the art of its stored brushes included, replaced by a group
/// of the art it shows, with the resources that art uses, as a save for a version older than
/// [`PLACED_SINCE`] writes it. The groups and resources are editable copies: they hold the template
/// sublayers that drawing leaves out ([`Document::with_editable_placed_art`]). The brushes their
/// strokes draw with join the document's ([`vectorcraft_brush::carry_placed_brushes`]). Without a
/// placed document, the resources only exporting adds are dropped
/// ([`Document::drop_placed_resources`]). The groups have no visible Pathfinder effects
/// ([`Document::placed_as_groups`]).
pub fn placed_as_groups(d: &mut Document) {
    groups_for_placed(d, None);
}

/// [`placed_as_groups`], where the group for a placed document with a visible 3D effect of its own keeps
/// the Pathfinder effects that combine the faces of that effect. `settle` settles those groups in the
/// document it is given, whose mounted art holds that of the stored brushes
/// ([`Document::placed_as_groups_awaiting_faces`]).
pub fn placed_as_groups_settled(d: &mut Document, settle: fn(&mut Document)) {
    groups_for_placed(d, Some(settle));
}

/// [`placed_as_groups_settled`] with `settle`, or [`placed_as_groups`] without one.
fn groups_for_placed(d: &mut Document, settle: Option<fn(&mut Document)>) {
    let as_groups = |d: &mut Document| {
        *d = d.with_editable_placed_art().into_owned();
        if let Some(settle) = settle {
            d.placed_as_groups_awaiting_faces();
            settle(d);
        } else {
            d.placed_as_groups();
        }
    };
    let joined = with_brush_art(d, |d| {
        if !d.has_placed() {
            d.drop_placed_resources();
            return false;
        }
        let joined = match vectorcraft_brush::carry_placed_brushes(d, true) {
            std::borrow::Cow::Owned(joined) => Some(joined),
            std::borrow::Cow::Borrowed(_) => None,
        };
        let any = joined.is_some();
        if let Some(joined) = joined {
            *d = joined;
        }
        as_groups(d);
        any
    });
    if joined {
        // The art of the brushes that joined can show placed documents too. The brushes of those
        // files have joined with them.
        with_brush_art(d, |d| {
            if d.has_placed() {
                as_groups(d);
            }
        });
        d.clear_carried_brushes();
    }
}

/// Serialize a document (pretty = human-diffable) in [`version_for`] it. Editing-mode working
/// copies are left out ([`Document::without_edit_modes`]).
pub fn save(doc: &Document, pretty: bool) -> Vec<u8> {
    save_with(doc, &SaveOptions { pretty, version: version_for(doc), ..SaveOptions::default() }).unwrap_or_default()
}

/// The version a save writes `doc` in when no version is asked for: the lowest from
/// [`LIVE_STAR_SINCE`] that holds everything the document has, so that apps that read version 5 open
/// it when they can show it. It is [`INFINITE_CANVAS_SINCE`] for a document on an infinite canvas and
/// [`EFFECT_VALUES_SINCE`] for one with a Pucker & Bloat amount past 100% either way or a Mojikumi
/// set that apps of version 5 don't know. The working copy of an opacity mask or a symbol being
/// edited isn't saved and doesn't count.
pub fn version_for(doc: &Document) -> u32 {
    let doc = doc.without_edit_modes();
    if doc.canvas.is_infinite() {
        INFINITE_CANVAS_SINCE
    } else if doc.has_uncapped_pucker_bloat() || doc.has_late_mojikumi() {
        EFFECT_VALUES_SINCE
    } else {
        LIVE_STAR_SINCE
    }
}

/// Documents up to this many objects are saved pretty-printed (readable, diffable); larger ones
/// compact, where indentation would multiply the file size and slow opening down.
pub const PRETTY_MAX_OBJECTS: usize = 2000;

/// Documents whose pretty-printed JSON is larger than this are saved compact even with few
/// objects: pretty-printing spreads every path anchor over several lines, so traced or generated
/// art (in layers, symbols or patterns alike) grows about fivefold.
pub const PRETTY_MAX_BYTES: usize = 1 << 20;

/// Serialize for saving to disk: pretty when small, compact when large.
pub fn save_file(doc: &Document) -> Vec<u8> {
    save_with(doc, &SaveOptions::for_doc(doc)).unwrap_or_default()
}

/// Serialize a document as `o` says: the version, compression, layout and preview. Editing-mode
/// working copies and images nothing uses are left out.
pub fn save_with(doc: &Document, o: &SaveOptions) -> Result<Vec<u8>, FormatError> {
    let mut out = Vec::new();
    save_to(doc, o, &mut out)?;
    Ok(out)
}

/// Bytes of JSON serialized at a time on their way to the output.
const JSON_CHUNK: usize = 64 << 10;

/// [`save_with`], written to `w` as it is made: the JSON is serialized straight into it (through
/// the compressor when compressing) and the images are copied in from the document, so the file
/// is never held in memory as a whole. Give it a buffered writer. On an error `w` has part of a
/// file: write to a temporary file ([`write_atomic_with`]). Returns the effect settings the version
/// can't hold and whether reopening removes or resets anything beyond the canvas.
pub fn save_to(doc: &Document, o: &SaveOptions, w: impl Write) -> Result<Limited, FormatError> {
    save_to_within(doc, o, Limits::default(), save_budget(), w)
}

/// [`save_to`] for a reader that uses [`load_file_capped`] with the same `max`: a compressed save fails
/// when the document's JSON, or the images and profiles after it, take more than `max` bytes unpacked
/// (at most [`MAX_JSON`] and [`MAX_BLOBS`]). That reader takes the file as one chunk, so a document with
/// more than [`MAX_READ_NODES`] objects or [`MAX_READ_ANCHORS`] anchors fails too.
pub fn save_to_capped(doc: &Document, o: &SaveOptions, max: u64, w: impl Write) -> Result<Limited, FormatError> {
    save_to_within(doc, o, Limits::capped(max), Budget { chunk: u64::MAX, ..save_budget() }, w)
}

/// The budget a save keeps a document within: the reader's, or a smaller one of a test.
fn save_budget() -> Budget {
    let budget = Budget::default();
    #[cfg(feature = "test-access")]
    let budget = Budget { nodes: SAVE_NODE_BUDGET.get().unwrap_or(budget.nodes), ..budget };
    budget
}

/// The most that one chunk of a document's JSON may hold, when it is read and when it is saved.
#[derive(Clone, Copy)]
struct Budget {
    nodes: usize,
    anchors: usize,
    /// Values read before the type of the object they are of.
    values: usize,
    /// The bytes of JSON that make a chunk. `u64::MAX` takes every document as one.
    chunk: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self { nodes: MAX_READ_NODES, anchors: MAX_READ_ANCHORS, values: MAX_BUFFERED_VALUES, chunk: DOCUMENT_CHUNK }
    }
}

impl Budget {
    /// Fails when `chunks` may not hold a document of `size` objects and anchors.
    fn check_saved(self, size: (usize, usize), chunks: Chunks) -> Result<(), FormatError> {
        if size.0 > chunks.count(self.nodes) || size.1 > chunks.count(self.anchors) { Err(FormatError::TooMuchArt) } else { Ok(()) }
    }
}

/// The bytes that a compressed save unpacks to.
struct UnpackedSize {
    json: u64,
    /// The longest entry of the data after the JSON.
    entry: u64,
    entries: u64,
}

impl UnpackedSize {
    /// Fails when a compressed file read in `chunks` may not unpack to this size.
    fn check(&self, limits: Limits, chunks: Chunks) -> Result<(), FormatError> {
        let (json, entry, entries) = (chunks.most(limits.json), chunks.most(limits.blob), chunks.most(limits.blobs));
        let why = if self.json > json {
            format!("{} MB of document, at most {} MB", self.json >> 20, json >> 20)
        } else if self.entry > entry {
            format!("an image of {} MB, at most {} MB", self.entry >> 20, entry >> 20)
        } else if self.entries > entries {
            format!("{} MB of images, at most {} MB", self.entries >> 20, entries >> 20)
        } else {
            return Ok(());
        };
        Err(FormatError::TooBigToCompress(why))
    }
}

#[cfg(feature = "test-access")]
std::thread_local! {
    /// The native save node limit for the current test thread.
    static SAVE_NODE_BUDGET: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with a native save node limit of `max` on this thread.
#[cfg(feature = "test-access")]
#[doc(hidden)]
pub fn with_save_node_budget<T>(max: usize, f: impl FnOnce() -> T) -> T {
    /// Restore the previous budget when the scope ends.
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SAVE_NODE_BUDGET.set(self.0);
        }
    }
    let _restore = Restore(SAVE_NODE_BUDGET.replace(Some(max)));
    f()
}

/// [`save_to`] for a reader that keeps each chunk of the file within `limits` and `budget`.
fn save_to_within(doc: &Document, o: &SaveOptions, limits: Limits, budget: Budget, w: impl Write) -> Result<Limited, FormatError> {
    o.check()?;
    let pretty = o.pretty && !o.compress;
    let Body { d, v1, blobs, linked, limited } = body(doc, o, budget)?;
    let art = d.native_read_size();
    let written = std::cell::Cell::new(0);
    let w = Counted { w, written: &written };
    let entries = Entries { blobs: &blobs, linked: &linked, include_linked: o.include_linked };
    let mut out_blobs = Tail::new(o.version);
    // Images are only referenced by image objects' `key` (wherever the objects are: layers,
    // symbols, patterns, masks, or foreign data). The data after the JSON has the images first,
    // then the profiles and the PDF, which the file lists before the document: with those, the
    // images in use are looked for before the document is written (it is serialized twice).
    let mut images = None;
    if !blobs.is_empty() && (!o.profiles.is_empty() || o.pdf.is_some()) {
        let mut scan = KeyScan::new(std::io::sink());
        write_body(&mut scan, v1.as_ref(), &d, pretty).map_err(encode_err)?;
        images = Some(entries.images(&scan.keys, &mut out_blobs));
    }
    let profiles: BTreeMap<&str, Image> = o.profiles.iter().map(|(name, icc)| (name.as_str(), out_blobs.image(ICC_MIME, icc, false))).collect();
    let pdf = o.pdf.as_deref().map(|p| out_blobs.image("application/pdf", p, false));
    let mut out = if o.compress { Out::Gz(Box::new(Gz::new(w).map_err(encode_err)?)) } else { Out::Plain(w) };
    let generator = format!("VectorCraft {}", env!("CARGO_PKG_VERSION"));
    let preview = o.preview.as_deref().map(|png| Image::inline("image/png", png));
    let header = FileHeader {
        version: o.version,
        generator: &generator,
        pdf_compatible: o.pdf_compatible,
        preview: preview.as_ref(),
        profiles: &profiles,
        pdf: pdf.as_ref(),
    };
    write_file_json(&mut out, &header, pretty, |document| {
        let mut scan = KeyScan::new(document);
        // Without blobs no key matters.
        scan.active = images.is_none() && !blobs.is_empty();
        write_body(&mut scan, v1.as_ref(), &d, pretty)?;
        let used = std::mem::take(&mut scan.keys);
        Ok(images.unwrap_or_else(|| entries.images(&used, &mut out_blobs)))
    })
    .map_err(encode_err)?;
    let json = out.written().unwrap_or_else(|| written.get());
    budget.check_saved(art, Chunks::of(json, budget.chunk))?;
    let entry = out_blobs.parts().iter().map(|p| p.bytes.len() as u64).max().unwrap_or(0);
    let size = UnpackedSize { json, entry, entries: out_blobs.len() };
    if o.compress && (cfg!(target_family = "wasm") || limits.chunk == u64::MAX) {
        size.check(limits, Chunks::default())?;
    }
    out_blobs.write_to_with(&mut out, |out, mime| out.packed(is_packed(mime))).map_err(encode_err)?;
    out.finish().map_err(encode_err)?;
    if o.compress {
        size.check(limits, Chunks::of(written.get(), limits.chunk))?;
    }
    Ok(limited)
}

/// The images a file lists, from the document's blobs.
struct Entries<'a> {
    blobs: &'a BTreeMap<String, ImageBlob>,
    /// Images only linked images show (see [`Document::linked_only_images`]).
    linked: &'a std::collections::BTreeSet<String>,
    include_linked: bool,
}

impl<'a> Entries<'a> {
    /// The entries of the images named in `used`, in the order of their names.
    fn images(&self, used: &HashSet<String>, out: &mut Tail<'a>) -> BTreeMap<&'a str, Image> {
        self.blobs
            .iter()
            .filter(|(k, _)| used.contains(k.as_str()))
            .map(|(k, b)| {
                // Include Linked Files keeps the file's bytes whenever they are loaded.
                let preview_only = self.linked.contains(k) && (!self.include_linked || b.is_proxy());
                let image = match b.proxy.as_ref().filter(|_| preview_only) {
                    Some(p) => out.image(preview_mime(p), p, true),
                    None => out.image(&b.mime, &b.bytes, false),
                };
                (k.as_str(), image)
            })
            .collect()
    }
}

fn encode_err(e: impl std::fmt::Display) -> FormatError {
    FormatError::Encode(e.to_string())
}

/// The document's JSON: its version 1 form `v1`, else `d`, through a buffer of [`JSON_CHUNK`] bytes.
/// `w` is a `dyn Write`, because the program holds a copy of the code that writes a document for each
/// type of writer.
fn write_body(w: &mut dyn Write, v1: Option<&serde_json::Value>, d: &Document, pretty: bool) -> std::io::Result<()> {
    let mut buffered = std::io::BufWriter::with_capacity(JSON_CHUNK, w);
    match v1 {
        Some(v) => write_json(&mut buffered, v, pretty),
        None => write_json(&mut buffered, d, pretty),
    }
    .map_err(std::io::Error::other)?;
    buffered.flush()
}

fn write_json(w: &mut std::io::BufWriter<&mut dyn Write>, v: &impl Serialize, pretty: bool) -> serde_json::Result<()> {
    if pretty { serde_json::to_writer_pretty(w, v) } else { serde_json::to_writer(w, v) }
}

pub fn load(bytes: &[u8]) -> Result<Document, FormatError> {
    load_info(bytes).map(|(doc, _)| doc)
}

/// A native file read: its document, what it says about itself and the colour profiles it carries.
#[derive(Debug)]
pub struct NativeFile {
    pub doc: Document,
    /// What was done to bring the document within the nesting caps
    /// ([`Document::limit_depth_noting`]: a file saved before them, or a damaged one) and within
    /// the canvas ([`Document::drop_beyond_canvas`]: a damaged or hand-made file), and the settings
    /// that objects lost because they could not be used ([`vectorcraft_doc::lost::Lost::notes`]).
    pub depth_notes: Vec<String>,
    pub info: FileInfo,
    /// ICC files by profile name (saved with Embed ICC Profiles; undecodable ones are left out).
    pub profiles: BTreeMap<String, Vec<u8>>,
}

/// What a native file says about itself besides its document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileInfo {
    /// The file's format version (see [`VERSION`]).
    pub version: u32,
    /// Written under the project's former name (`"format": "drawcraft"`).
    pub legacy: bool,
    /// The saved `pdfCompatible` preference, or the presence of a non-null `pdf` member in
    /// files without a boolean preference. The PDF payload is not read or validated.
    pub pdf_compatible: bool,
    /// The envelope carries a preview image, before or after `document`. Its bytes are not decoded.
    pub has_preview: bool,
}

impl FileInfo {
    /// Written by a version older than any [`version_for`] gives, or under the former name: saving
    /// rewrites it in today's format.
    pub fn is_old(&self) -> bool {
        self.legacy || self.version < LIVE_STAR_SINCE
    }
}

/// [`load`], also telling the file's version and name.
pub fn load_info(bytes: &[u8]) -> Result<(Document, FileInfo), FormatError> {
    load_file(bytes).map(|f| (f.doc, f.info))
}

/// [`load`], with everything else the file carries.
pub fn load_file(bytes: &[u8]) -> Result<NativeFile, FormatError> {
    load_unpacked(unpack::Unpacked::of(Source::Borrowed(bytes))?, Budget::default())
}

/// Loads a native file and checks for changes on disk.
/// With no blob marker, the JSON can span the whole file. If the marker is out of place,
/// an uncompressed file on disk is buffered whole and a compressed file is unpacked whole.
pub fn load_file_from(file: Source<'_>) -> Result<NativeFile, FormatError> {
    let read = unpack::Unpacked::of(file).and_then(|file| load_unpacked(file, Budget::default()));
    // Checked after a failure too: a file that changed can look damaged.
    file.finish()?;
    read
}

/// [`load_file`] with a compressed file refused when its JSON, or the data after it (images,
/// profiles, the preview), unpacks to more than `max` bytes (at most [`MAX_JSON`] and
/// [`MAX_BLOBS`]), or, when it lacks the marker after its JSON, when all of it does. Finding the
/// entries has one budget, the limits of the JSON and the data together. An entry that starts
/// inside another reads the file again from the start, and each such read counts the bytes
/// unpacked or the compressed bytes, whichever are more. The last pass to the end of the file,
/// which checks it, isn't counted.
pub fn load_file_capped(bytes: &[u8], max: u64) -> Result<NativeFile, FormatError> {
    let caps = Limits::capped(max);
    let file = unpack::Unpacked::within_capped(bytes, caps.json, caps.whole, caps.blobs)?;
    load_unpacked(file, Budget { chunk: u64::MAX, ..Budget::default() })
}

/// [`load_file`] reading at most `max_nodes` objects and buffering at most `max_values` values
/// before objects' types, so a test can exercise the budgets without documents that large
/// ([`MAX_READ_NODES`], [`MAX_BUFFERED_VALUES`]).
#[cfg(test)]
fn load_file_within(bytes: &[u8], max_nodes: usize, max_values: usize) -> Result<NativeFile, FormatError> {
    load_unpacked(unpack::Unpacked::new(bytes)?, Budget { nodes: max_nodes, values: max_values, ..Budget::default() })
}

/// The most of something that a read may take.
struct Room {
    most: usize,
    /// Whether the free memory keeps it below what the file's chunks may hold.
    short: bool,
}

impl Room {
    /// Allows one chunk's `limit` without a memory check. For more items, half the free memory
    /// above `SPARE_MEMORY` must cover all items of `size` bytes, up to the limit of all chunks.
    fn of(limit: usize, chunks: Chunks, size: usize, free: u64) -> Self {
        let all = chunks.count(limit);
        if all <= limit {
            return Self { most: all, short: false };
        }
        let affordable = (free.saturating_sub(SPARE_MEMORY) / 2) / size.max(1) as u64;
        let most = limit.max(usize::try_from(affordable).unwrap_or(usize::MAX)).min(all);
        Self { most, short: most < all }
    }

    /// Checks whether this guard refused a read at a limit set by available memory.
    fn ran_out(&self, why: &str, message: impl FnOnce(usize) -> String) -> bool {
        self.short && guard_error(why, &message(self.most))
    }
}

/// Serde's tagged variants propagate the guard errors through their fields. Buffered fields
/// pass the same error text through `Error::custom`. JSON locations can follow the message.
fn guard_error(why: &str, message: &str) -> bool {
    why.strip_prefix(message).is_some_and(|rest| rest.is_empty() || rest.starts_with(" at line "))
}

/// The error of a document that could not be read: [`SourceError::Memory`] when a file of several
/// `chunks` has more in it than the free memory has room for.
fn document_read_error(error: ReadError, chunks: Chunks, anchors: &Room, values: &Room) -> FormatError {
    match error {
        ReadError::Json(e) => {
            let why = e.to_string();
            if chunks != Chunks::default()
                && (guard_error(&why, &SourceError::Memory.to_string())
                    || anchors.ran_out(&why, |max| format!("the paths have more than {max} anchors"))
                    || values.ran_out(&why, |max| format!("an object has more than {max} values before its type")))
            {
                return FormatError::Source(SourceError::Memory);
            }
            FormatError::NotVectorcraft(if why.contains("recursion limit") { format!("its objects are nested too deep ({why})") } else { why })
        }
        ReadError::Envelope(e) => e.into(),
        e => FormatError::NotVectorcraft(e.to_string()),
    }
}

/// A document read from its JSON, with the saved PDF preference.
type DocumentRead = Result<(Contents<Document>, bool), ReadError>;

/// The document of `file`, each chunk of it within `budget`.
fn load_unpacked(file: unpack::Unpacked<'_>, budget: Budget) -> Result<NativeFile, FormatError> {
    let chunks = Chunks::of(file.json().len() as u64, budget.chunk);
    let free = if chunks == Chunks::default() { 0 } else { free_memory().unwrap_or(0) };
    let anchors = Room::of(budget.anchors, chunks, size_of::<vectorcraft_doc::geom::path::Anchor>(), free);
    let values = Room::of(budget.values, chunks, size_of::<serde_json::Value>(), free);
    // The JSON reader stops at 128 levels (a document's objects use three each), the paths read
    // at `MAX_READ_ANCHORS` anchors together, the document at `MAX_READ_NODES` objects, and the
    // fields read before an object's type at `MAX_BUFFERED_VALUES` values, each for every chunk of
    // the JSON. The preview and the PDF are skipped without being kept. `lost` is set to the
    // settings that objects lost in the last read.
    let lost = std::cell::Cell::new(Lost::default());
    let within_budgets = |read: &dyn Fn(&[u8]) -> DocumentRead| {
        #[cfg(test)]
        DOCUMENT_READS.with(|n| n.set(n.get() + 1));
        let (out, lost_now) = vectorcraft_doc::lost::counting(|| {
            vectorcraft_doc::geom::path::with_anchor_budget(anchors.most, || {
                with_node_budget_in_chunks(budget.nodes, chunks, || {
                    vectorcraft_doc::node::with_buffered_value_budget(values.most, || read(file.json()))
                })
            })
        });
        lost.set(lost_now);
        out
    };
    let read_error = |e| document_read_error(e, chunks, &anchors, &values);
    // The document and the saved PDF preference come from one pass over the JSON.
    let (mut f, pdf_compatible) = match within_budgets(&|json: &[u8]| Contents::<Document>::read_with_pdf_preference(json)) {
        Ok(read) => read,
        // That pass refuses a `pdfCompatible` that is not a boolean, and any other data error.
        // When it stopped at the preference, the file is read again without it, and only then is
        // its JSON scanned for the preference a second time, so such a file opens as before. Any
        // other error, such as a document past a budget, is returned without a second read.
        Err(ReadError::Json(e)) if e.is_data() && refused_preference_at(file.json(), &e) => {
            let (f, _) = within_budgets(&|json: &[u8]| Ok((Contents::<Document>::read(json)?, true))).map_err(read_error)?;
            let (preference, present) = pdf_members(file.json()).map_err(|e| FormatError::NotVectorcraft(e.to_string()))?;
            let pdf_compatible = preference.unwrap_or(present);
            (f, pdf_compatible)
        }
        Err(e) => return Err(read_error(e)),
    };
    check_version(f.version)?;
    let info = FileInfo { version: f.version, legacy: f.format == LEGACY_EXTENSION, pdf_compatible, has_preview: envelope_has_preview(file.json()) };
    // A version 1 document saved before VectorCraft 0.21.0, or for an app before it (an older file
    // version): its Twist angles turned the other way. The app that wrote it is read from the JSON
    // before the data after it is taken; the walk's depth is bounded by the JSON reader's nesting
    // limit.
    let current_file = f.version >= PLACED_SINCE;
    f.document.migrate_twist_angles(|| current_file && vectorcraft_doc::twist::written_clockwise(generator(file.json()).as_deref()));
    // Saved by VectorCraft 0.27 or earlier: art with a built-in painted style takes the look the style
    // has today, as today's filters draw its earlier settings black, white or flat.
    f.document.migrate_painted_styles(|| generator(file.json()));
    // The bytes after the JSON, read in one pass: the images' first, then the profiles'.
    let entries: Vec<[u64; 2]> = f.images.values().chain(f.profiles.values()).filter_map(|i| i.blob).collect();
    let tail = file.entries(&entries)?;
    // Entries naming the same bytes share them; a profile's own copy of shared bytes counts
    // against the data's size, so copies never add up to more than the file has (#3574).
    let mut distinct = HashSet::new();
    let mut spare: u64 = tail.iter().flatten().filter(|b| distinct.insert(Arc::as_ptr(b))).map(|b| b.len() as u64).sum();
    let mut tail = tail.into_iter();
    let mut bytes_of = |img: &Image| match img.blob {
        Some(_) => tail.next().flatten(),
        None => base64_decode(&img.data).map(Arc::new),
    };
    let mut doc = f.document;
    for (k, img) in f.images {
        let bytes = bytes_of(&img).ok_or_else(|| FormatError::BadImage(k.clone()))?;
        let mut blob = ImageBlob { mime: img.mime, bytes, proxy: None, file_font: Default::default() };
        // Until the linked file is read, the preview stands in for it.
        if img.proxy {
            blob.proxy = Some(blob.bytes.clone());
        }
        doc.images.insert(k, blob);
    }
    // Saved mid-edit by an older version: drop the opacity-mask editing layer. Those versions
    // removed it only as a top-level layer, so an id naming anything else is ignored.
    if doc.mask_edit.is_some_and(|me| !doc.layers.iter().any(|l| l.id == me.layer)) {
        doc.mask_edit = None;
    }
    doc.drop_edit_modes();
    // Saved before per-fill/stroke overprint: the Overprint Black list becomes overprint flags.
    doc.migrate_overprint_black();
    // Saved before v3: the assigned profiles move out of `unknown`.
    doc.migrate_color_profiles();
    // A document before version 4: Pucker & Bloat amounts, which moved an anchor half as far, are
    // halved. A document before version 5: Scribble angles, which turned clockwise, are negated. Both
    // before the radii, whose conversion marks the document today's version.
    doc.migrate_pucker_bloat();
    doc.migrate_scribble_angles();
    // A file for an earlier app holds a known preset beside a paragraph style's custom Mojikumi set.
    doc.restore_style_mojikumi();
    // A document before version 3: Color Halftone's Max Radius in points becomes pixels (#3260).
    doc.migrate_halftone_radii();
    doc.fix_next_id();
    // Untrusted: the bleed and type proportions, within the ranges Document Setup takes.
    doc.setup.keep_in_range();
    // Untrusted: capped, named and pointing at objects the file has.
    doc.tidy_saved_selections();
    // Untrusted: capped, named and with a zoom and centre the canvas can show.
    doc.tidy_views();
    doc.tidy_graph_designs();
    doc.raster_effects.add_around = doc.raster_effects.add_around.clamp(0.0, vectorcraft_doc::rastersettings::MAX_ADD_AROUND);
    let mut depth_notes = vec![];
    doc.limit_file_depth_noting(&mut depth_notes);
    if !depth_notes.is_empty() {
        doc.forget_removed_objects();
    }
    // Untrusted: ruler guide nodes only directly in layers, above their art (after the depth limit:
    // the walk recurses; before the canvas check, which takes a layer's first member as its
    // clipping path).
    doc.tidy_ruler_guides();
    // Untrusted: a clipping mark only on a clip's first member, where the file keeps its clipping
    // path (versions before marks left marks on paths moved within or out of their clips; after
    // the depth limit: the walk recurses; before the canvas check, which finds a clip's clipping
    // path by its mark and drops the clip with it when it lies beyond the canvas).
    // Reading a stored brush takes such marks off its art.
    doc.tidy_clipping_marks();
    // Untrusted: nothing beyond the canvas, where no edit may leave anything (after the depth
    // limit: the walk recurses). A file whose artboards all lie there has no page to show (#3575).
    // The canvas is the document's own: an infinite canvas keeps art a standard one removes.
    let had_artboards = !doc.artboards.is_empty();
    let beyond = doc.drop_beyond_canvas();
    if had_artboards && doc.artboards.is_empty() {
        return Err(FormatError::NotVectorcraft(format!(
            "its artboards all lie beyond the canvas (more than {} pt from the origin)",
            doc.coord_limit()
        )));
    }
    depth_notes.extend(beyond.notes());
    // The saved ruler guides become nodes on their layers (after the guides beyond the canvas are
    // dropped, and after `fix_next_id`: new ids start above the file's).
    doc.guides_into_nodes();
    // A clip's clipping path, first in the file, goes on top of its art, marked (after the ruler
    // guides become nodes: it goes under them).
    // The art of the stored brushes is read here, so the settings that objects in it lose count too.
    let (brush_art, lost_in_brushes) = vectorcraft_doc::lost::counting(|| StoredArt::read_all(&doc));
    put_clipping_paths_with(&mut doc, brush_art, vectorcraft_doc::ClippingPathAt::Top);
    depth_notes.extend((lost.get() + lost_in_brushes).notes());
    // Plain layer art with no type, graph labels, named type styles or other stored
    // artwork has nothing for the three recursive type validators to normalize. Detect that
    // case during the required flag scan, and conservatively validate any mask or stored art.
    let stored_art = !doc.symbols.is_empty()
        || !doc.graph_designs.is_empty()
        || !doc.patterns.is_empty()
        || doc.pattern_edit.as_ref().is_some_and(|edit| edit.original.is_some());
    let mut validate_type = !doc.char_styles.is_empty() || !doc.para_styles.is_empty() || stored_art;
    // The tag repair recursively edits layer art, stored art and masks. With no tags,
    // it only raises the next id to its existing value. Reuse this scan to skip that walk.
    let mut validate_tags = stored_art;
    // Untrusted, and unset in a file saved after a dimension was pasted into a document that had
    // none: the flag is set when some object is a dimension (after the depth limit too).
    let mut dimensions = false;
    let mut connectors = false;
    doc.walk(|n| {
        let extras = n.extras();
        dimensions |= extras.dimension.is_some();
        connectors |= extras.connector.is_some();
        validate_type = validate_type || matches!(&n.kind, vectorcraft_doc::NodeKind::Text(_)) || extras.graph.is_some() || extras.mask.is_some();
        validate_tags = validate_tags || extras.mask.is_some() || extras.attrs.as_deref().is_some_and(|attrs| !attrs.tags.is_empty());
    });
    // Untrusted: the type's sizes, leading, baseline shifts and scales, its indents, paragraph
    // spacing and tab stops, its ruby ranges, and the superscript, subscript and small caps
    // proportions of the type, the graph labels and the character styles, each within its range
    // (after the depth limit: the walk recurses).
    if validate_type {
        #[cfg(test)]
        tests::TYPE_VALIDATION_PASSES.with(|n| n.set(n.get() + 1));
        doc.keep_values_in_range();
    }
    doc.dimensions = dimensions;
    doc.connectors = connectors;
    // Untrusted: at most 64 tags an object, each name and value at most 64 KiB, with distinct ids
    // (after the depth limit too).
    if validate_tags {
        #[cfg(test)]
        tests::TAG_VALIDATION_PASSES.with(|n| n.set(n.get() + 1));
        doc.tidy_tags();
    }
    // Untrusted: the raster effects resolution, within 1 to 2400 ppi (72 when it isn't finite).
    doc.raster_effects_ppi = Some(doc.raster_effects_ppi).filter(|v| v.is_finite()).unwrap_or(72.0).clamp(1.0, 2400.0);
    // The conversions above bring an older document to today's version.
    doc.version = doc.version.max(vectorcraft_doc::FORMAT_VERSION);
    let profiles = f
        .profiles
        .into_iter()
        .filter_map(|(name, icc)| Some((name, bytes_of(&icc)?)))
        .map(|(name, icc)| match Arc::try_unwrap(icc) {
            Ok(icc) => Ok((name, icc)),
            Err(icc) => {
                spare = spare.checked_sub(icc.len() as u64).ok_or(FormatError::TooBig)?;
                Ok((name, icc.to_vec()))
            }
        })
        .collect::<Result<_, FormatError>>()?;
    Ok(NativeFile { doc, depth_notes, info, profiles })
}

#[cfg(test)]
thread_local! {
    /// Tests: how many times a file's JSON was scanned again for its PDF preference on this thread.
    static PDF_MEMBER_SCANS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Tests: how many times a file's document was read on this thread.
    static DOCUMENT_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Whether reading `json`'s `pdfCompatible` as a boolean or null fails with a data error at the
/// line and column of `e`, that is, whether the read that gave `e` stopped at the preference. Only
/// the bytes up to that position, and the one there, are read, and they are skipped without being
/// kept.
fn refused_preference_at(json: &[u8], e: &serde_json::Error) -> bool {
    // serde_json gives a 1-based line and the bytes before the position on that line.
    let Some(line_start) = (match e.line() {
        0 => None,
        1 => Some(0),
        n => json.iter().enumerate().filter(|(_, b)| **b == b'\n').nth(n - 2).map(|(i, _)| i + 1),
    }) else {
        return false;
    };
    let end = line_start.saturating_add(e.column()).saturating_add(1).min(json.len());
    struct StrictPreference;
    impl<'de> Visitor<'de> for StrictPreference {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a native file envelope")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(key) = map.next_key::<String>()? {
                if key == "pdfCompatible" {
                    map.next_value::<Option<bool>>()?;
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok(())
        }
    }
    serde_json::Deserializer::from_slice(&json[..end])
        .deserialize_any(StrictPreference)
        .is_err_and(|s| s.is_data() && s.line() == e.line() && s.column() == e.column())
}

/// The explicitly saved PDF compatibility preference, without loading the document or its PDF.
/// Older files that carry no preference return `None`, whether or not they hold a PDF.
pub fn pdf_compatibility_preference(bytes: &[u8]) -> Option<bool> {
    let file = unpack::Unpacked::open(bytes, ReadCaps::default()).ok()?;
    pdf_members(file.json()).ok()?.0
}

/// The saved PDF preference and whether the file includes a PDF payload, without retaining or
/// decoding it. The array form has neither member. Repeated members use their last value.
fn pdf_members(json: &[u8]) -> Result<(Option<bool>, bool), serde_json::Error> {
    #[cfg(test)]
    PDF_MEMBER_SCANS.with(|n| n.set(n.get() + 1));
    struct PdfMember;
    impl<'de> Visitor<'de> for PdfMember {
        type Value = (Option<bool>, bool);

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a native file envelope")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut present = false;
            let mut preference = None;
            while let Some(key) = map.next_key::<String>()? {
                match key.as_str() {
                    "pdfCompatible" => preference = map.next_value_seed(Preference)?,
                    "pdf" => present = map.next_value::<Option<IgnoredAny>>()?.is_some(),
                    _ => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok((preference, present))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok((None, false))
        }
    }
    serde_json::Deserializer::from_slice(json).deserialize_any(PdfMember)
}

/// Whether the file envelope carries the preview [`preview_checked`] reads: the last `preview`
/// member, before or after the document, that is an image. Its members are checked as [`Image`]
/// reads them, borrowed, so the preview's base64 is neither copied nor decoded.
fn envelope_has_preview(json: &[u8]) -> bool {
    // A preview key must appear literally or use a Unicode escape. If neither occurs, skip
    // parsing the envelope again, including walking past the document's JSON.
    if memchr::memmem::find(json, br#""preview""#).is_none() && memchr::memmem::find(json, br"\u").is_none() {
        return false;
    }
    use std::borrow::Cow;
    #[derive(serde::Deserialize)]
    struct ImageShape<'a> {
        #[serde(borrow, rename = "mime")]
        _mime: Cow<'a, str>,
        #[serde(borrow, default, rename = "data")]
        _data: Cow<'a, str>,
        #[serde(default, rename = "blob")]
        _blob: Option<[u64; 2]>,
        #[serde(default, rename = "proxy")]
        _proxy: bool,
    }
    let Ok(Some(preview)) = last_preview_member(json) else { return false };
    serde_json::from_str::<ImageShape>(preview.get()).is_ok()
}

/// A `pdfCompatible` value: `Some` for a boolean, `None` for null or any other value, which is
/// skipped without being kept, as an unknown member is.
struct Preference;

impl<'de> DeserializeSeed<'de> for Preference {
    type Value = Option<bool>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<bool>, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Preference {
    type Value = Option<bool>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any value")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Option<bool>, E> {
        Ok(Some(v))
    }

    fn visit_i64<E>(self, _: i64) -> Result<Option<bool>, E> {
        Ok(None)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Option<bool>, E> {
        Ok(None)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Option<bool>, E> {
        Ok(None)
    }

    fn visit_str<E>(self, _: &str) -> Result<Option<bool>, E> {
        Ok(None)
    }

    fn visit_unit<E>(self) -> Result<Option<bool>, E> {
        Ok(None)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Option<bool>, A::Error> {
        IgnoredAny.visit_seq(seq).map(|_| None)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Option<bool>, A::Error> {
        IgnoredAny.visit_map(map).map(|_| None)
    }
}

/// The file's first `generator` member, the app that wrote it (`None`: it has none, it is not a
/// string, or the file is not an object of members). The other members, and any further
/// `generator`, are skipped without being kept, as reading the file skips them.
fn generator(json: &[u8]) -> Option<String> {
    struct Generator(Option<String>);
    struct Members;
    impl<'de> serde::de::Visitor<'de> for Members {
        type Value = Generator;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a file's members")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Generator, A::Error> {
            let mut first: Option<serde_json::Value> = None;
            while let Some(key) = m.next_key::<std::borrow::Cow<'de, str>>()? {
                if key == "generator" && first.is_none() {
                    first = Some(m.next_value()?);
                } else {
                    m.next_value::<serde::de::IgnoredAny>()?;
                }
            }
            Ok(Generator(first.and_then(|v| v.as_str().map(str::to_owned))))
        }
    }
    impl<'de> serde::Deserialize<'de> for Generator {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_map(Members)
        }
    }
    serde_json::from_slice::<Generator>(json).ok()?.0
}

/// The bytes of the member of the file's head `pick` picks (only that entry of the data after
/// the JSON is kept).
fn head_member(bytes: &[u8], pick: impl FnOnce(Head) -> Option<Image>) -> Option<Vec<u8>> {
    let file = unpack::Unpacked::open(bytes, ReadCaps::default()).ok()?;
    let head: Head = serde_json::from_slice(file.json()).ok()?;
    let img = pick(head)?;
    match img.blob {
        Some(at) => file.entries(&[at]).ok()?.pop().flatten().map(Arc::unwrap_or_clone),
        None => base64_decode(&img.data),
    }
}

/// The preview PNG embedded in a native file (`None`: it has none, or isn't a native file).
pub fn preview(bytes: &[u8]) -> Option<Vec<u8>> {
    head_member(bytes, |h| h.preview)
}

/// The preview PNG embedded in a native file, after checking its format, version and document field:
/// `Ok(None)` when a file this version reads has no preview; an error when the bytes aren't a
/// native file, were written by a newer version ([`FormatError::TooNew`]), unpack past
/// [`MAX_JSON`], [`MAX_BLOB`] or [`MAX_BLOBS`] ([`FormatError::TooBig`]), or the preview's bytes
/// are missing. The document itself is not read (Finder's thumbnails, #663).
pub fn preview_checked(bytes: &[u8]) -> Result<Option<Vec<u8>>, FormatError> {
    preview_checked_within(bytes, ReadCaps::default())
}

/// Read the preview from a plain or gzip stream within the given decoded byte limits.
/// The stream is consumed only through the JSON and, for a blob-backed preview, through that
/// entry. Callers can also cap the input stream to bound bytes read from disk.
pub fn preview_from_reader(mut source: impl std::io::BufRead, caps: ReadCaps) -> Result<Option<Vec<u8>>, FormatError> {
    use std::io::{BufReader, Cursor, Read as _};

    let mut magic = [0; 2];
    source.read_exact(&mut magic).map_err(preview_read_error)?;
    let compressed = is_compressed(&magic);
    let source = Cursor::new(magic).chain(source);
    if compressed {
        scan_preview(BufReader::new(flate2::bufread::GzDecoder::new(source)), caps.within_defaults())
    } else {
        scan_preview(source, caps.within_defaults())
    }
}

fn preview_read_error(e: std::io::Error) -> FormatError {
    FormatError::NotVectorcraft(format!("incomplete preview data: {e}"))
}

fn scan_preview(mut source: impl std::io::BufRead, caps: ReadCaps) -> Result<Option<Vec<u8>>, FormatError> {
    use std::io::{BufRead as _, Read as _};

    // A literal NUL is illegal in JSON. The writer puts the first one in the trailer marker.
    let mut json = Vec::new();
    source.by_ref().take(caps.json + 2).read_until(0, &mut json).map_err(preview_read_error)?;
    let has_tail = json.last() == Some(&0);
    if has_tail {
        let n = json.len();
        if !json.ends_with(&BLOB_MAGIC[..2]) {
            return Err(FormatError::NotVectorcraft("invalid blob marker".into()));
        }
        json.truncate(n - 2);
        let mut marker = [0; BLOB_MAGIC.len() - 2];
        source.read_exact(&mut marker).map_err(preview_read_error)?;
        if marker != BLOB_MAGIC[2..] {
            return Err(FormatError::NotVectorcraft("invalid blob marker".into()));
        }
    }
    if json.len() as u64 > caps.json {
        return Err(FormatError::TooBig);
    }
    let Some(img) = checked_preview_member(&json)? else { return Ok(None) };
    let png = if let Some([offset, length]) = img.blob {
        if offset.saturating_add(length) > caps.blobs || length > MAX_BLOB {
            return Err(FormatError::TooBig);
        }
        if !has_tail || std::io::copy(&mut source.by_ref().take(offset), &mut std::io::sink()).map_err(preview_read_error)? != offset {
            return Err(FormatError::BadImage("preview".into()));
        }
        let mut bytes = Vec::new();
        source.take(length).read_to_end(&mut bytes).map_err(preview_read_error)?;
        (bytes.len() as u64 == length).then_some(bytes)
    } else {
        base64_decode(&img.data)
    };
    png.map(Some).ok_or_else(|| FormatError::BadImage("preview".into()))
}

/// [`preview_checked`] unpacking no more than `caps` allow ([`FormatError::TooBig`] past them):
/// the JSON within `caps.json`, and the data after it (read only when the preview is kept there)
/// within `caps.blobs`. On desktop, the default caps let a compressed file use a blob allowance
/// for each chunk.
pub fn preview_checked_within(bytes: &[u8], caps: ReadCaps) -> Result<Option<Vec<u8>>, FormatError> {
    let caps = caps.within_defaults();
    let file = unpack::Unpacked::open(bytes, caps)?;
    let Some(img) = checked_preview_member(file.json())? else { return Ok(None) };
    let png = match img.blob {
        Some([offset, length]) => {
            let per_chunk = !cfg!(target_family = "wasm") && caps == ReadCaps::default() && is_compressed(bytes);
            let max_blobs = if per_chunk { file.blob_cap() } else { caps.blobs };
            if offset.saturating_add(length) > max_blobs {
                return Err(FormatError::TooBig);
            }
            file.entries(&[[offset, length]])?.pop().flatten().map(Arc::unwrap_or_clone)
        }
        None => base64_decode(&img.data),
    };
    png.map(Some).ok_or_else(|| FormatError::BadImage("preview".into()))
}

/// Scan just the envelope and preview member. Like the document reader, accept either envelope
/// layout and use the last preview, treating an incompatible preview value as absent.
fn checked_preview_member(json: &[u8]) -> Result<Option<Image>, FormatError> {
    Ok(last_preview_member(json)?.and_then(|value| serde_json::from_str(value.get()).ok()))
}

/// The JSON of the last `preview` member of the envelope [`checked_preview_member`] reads, unparsed.
fn last_preview_member(json: &[u8]) -> Result<Option<&serde_json::value::RawValue>, FormatError> {
    use serde::de::{Error as _, value::SeqAccessDeserializer};
    use serde_json::value::RawValue;

    struct Envelope;

    impl<'de> Visitor<'de> for Envelope {
        type Value = (String, u32, Option<&'de RawValue>);

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a native document envelope")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let (mut format, mut version, mut document, mut preview) = (None, None, false, None);
            while let Some(key) = map.next_key::<String>()? {
                match key.as_str() {
                    "format" if format.is_none() => format = Some(map.next_value()?),
                    "version" if version.is_none() => version = Some(map.next_value()?),
                    "document" if !document => {
                        map.next_value::<IgnoredAny>()?;
                        document = true;
                    }
                    "preview" => preview = Some(map.next_value()?),
                    "format" => return Err(A::Error::duplicate_field("format")),
                    "version" => return Err(A::Error::duplicate_field("version")),
                    "document" => return Err(A::Error::duplicate_field("document")),
                    _ => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            let format = format.ok_or_else(|| A::Error::missing_field("format"))?;
            let version = version.ok_or_else(|| A::Error::missing_field("version"))?;
            if !document {
                return Err(A::Error::missing_field("document"));
            }
            Ok((format, version, preview))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
            // The native array layout carries the document at index 2 and has no preview.
            #[derive(serde::Deserialize)]
            struct ArrayHead {
                format: String,
                version: u32,
                _document: IgnoredAny,
                #[serde(default)]
                _images: Option<IgnoredAny>,
                #[serde(default)]
                _profiles: Option<IgnoredAny>,
            }
            let head = serde::Deserialize::deserialize(SeqAccessDeserializer::new(seq))?;
            let ArrayHead { format, version, .. } = head;
            Ok((format, version, None))
        }
    }

    let invalid = |e: serde_json::Error| FormatError::NotVectorcraft(e.to_string());
    let mut de = serde_json::Deserializer::from_slice(json);
    let (format, version, preview) = de.deserialize_any(Envelope).map_err(invalid)?;
    de.end().map_err(invalid)?;
    craft_vectorcraft_format::check(&format, version)?;
    check_version(version)?;
    Ok(preview)
}

/// The PDF a native file saved with Create PDF-Compatible File carries (`None`: it has none, or
/// isn't a native file).
pub fn pdf_content(bytes: &[u8]) -> Option<Vec<u8>> {
    head_member(bytes, |h| h.pdf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A brush in a file clips by the first member of each clip in its art, whatever marks other
    /// members carry, and an entry that isn't a brush stays as it is.
    #[test]
    fn stale_marks_in_a_files_brush_art_name_no_clipping_path() {
        use std::sync::Arc;
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
        use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};
        let leaf = |id| {
            Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()))
        };
        let mut stale = leaf(4);
        Arc::make_mut(&mut stale).set_clipping_path(true);
        let mask = Node::new(NodeId(2), NodeKind::Compound { children: vec![leaf(3)], rule: Default::default() });
        let art = Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(mask), stale], clip: true });
        let brush = Brush { name: "test".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) };
        let mut d = Document::new(100.0, 100.0);
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), serde_json::json!([brush, {"invalid": true}]));
        // Write raw legacy state. Save-time normalization would already have picked the stale mark.
        let wire = serde_json::json!({"format": "vectorcraft", "version": VERSION, "document": d});
        let loaded = load(&serde_json::to_vec(&wire).unwrap()).unwrap();
        assert_eq!(loaded.unknown[vectorcraft_brush::DOC_KEY][1], serde_json::json!({"invalid": true}), "unrecognized entries survive cleanup");
        let brushes = vectorcraft_brush::library(&loaded);
        let art = brushes[0].art()[0];
        assert_eq!(art.clipping_path().unwrap().id, NodeId(2));
        assert!(!art.children().unwrap()[1].is_clipping_path());
        let again = load(&save(&loaded, false)).unwrap();
        assert_eq!(vectorcraft_brush::library(&again)[0], brushes[0]);
    }

    thread_local! {
        pub(super) static TYPE_VALIDATION_PASSES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        pub(super) static TAG_VALIDATION_PASSES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn native_path_only_load_avoids_text_validation_walks() {
        let mut doc = Document::new(200.0, 200.0);
        let layer = doc.layers[0].id;
        for i in 0..256 {
            let id = doc.alloc_id();
            let x = f64::from(i % 16) * 8.0;
            let y = f64::from(i / 16) * 8.0;
            doc.insert(Some(layer), usize::MAX, Node::path(id, shapes::rectangle(Rect::new(x, y, x + 4.0, y + 4.0)), Appearance::default_art()))
                .unwrap();
        }
        doc.dimensions = true;
        doc.connectors = true;
        TYPE_VALIDATION_PASSES.with(|n| n.set(0));
        let loaded = load(&save_file(&doc)).unwrap();
        assert_eq!(loaded.node_count(), doc.node_count());
        assert!(!loaded.dimensions && !loaded.connectors);
        assert_eq!(loaded.peek_next_id(), doc.peek_next_id());
        assert_eq!(TYPE_VALIDATION_PASSES.with(std::cell::Cell::get), 0, "plain path art needs no type normalization traversal");
    }

    #[test]
    fn native_load_without_tags_avoids_tag_repair_walk() {
        use vectorcraft_doc::{CharStyle, TextObject};

        for with_type in [false, true] {
            let mut doc = Document::new(200.0, 200.0);
            let layer = doc.layers[0].id;
            let id = doc.alloc_id();
            let mut path = Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default_art());
            path.edit_attrs(|a| a.note = "An attribute without tags".into());
            let group = doc.alloc_id();
            doc.insert(Some(layer), 0, Node::group(group, vec![Arc::new(path)])).unwrap();
            if with_type {
                let text_id = doc.alloc_id();
                let text = TextObject::point(craft_geom::Point::new(50.0, 50.0), "Type", CharStyle::default());
                doc.insert(Some(layer), 1, Node::new(text_id, NodeKind::Text(Box::new(text)))).unwrap();
            }
            doc.raise_next_id(1000);
            TAG_VALIDATION_PASSES.with(|n| n.set(0));
            let loaded = load(&save_file(&doc)).unwrap();
            assert_eq!(loaded.node_count(), doc.node_count());
            assert_eq!(loaded.node(id).unwrap().extras().attrs.as_ref().unwrap().note, "An attribute without tags");
            assert_eq!(loaded.peek_next_id(), 1000);
            assert_eq!(TAG_VALIDATION_PASSES.with(std::cell::Cell::get), 0, "no tags, with type: {with_type}");
        }
    }

    #[test]
    fn native_load_repairs_tag_limits_and_ids_in_all_stored_art_locations() {
        use vectorcraft_doc::{GraphDesign, MAX_TAG_TEXT, MAX_TAGS, ObjectTag, OpacityMask, PatternDef, PatternEdit, Symbol};

        #[derive(Clone, Copy, Debug)]
        enum Location {
            Layer,
            Mask,
            Symbol,
            GraphDesign,
            Pattern,
            PatternOriginal,
        }
        for location in [Location::Layer, Location::Mask, Location::Symbol, Location::GraphDesign, Location::Pattern, Location::PatternOriginal] {
            let mut doc = Document::new(200.0, 200.0);
            let layer = doc.layers[0].id;
            let id = doc.alloc_id();
            let mut object = Node::path(id, shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default_art());
            object.edit_attrs(|attrs| {
                attrs.note = "Still here".into();
                attrs.tags = vec![
                    ObjectTag { id: 700, name: "kept".into(), value: "keep".into() },
                    ObjectTag { id: 700, name: "duplicate".into(), value: "second".into() },
                    ObjectTag { id: 0, name: "missing".into(), value: "third".into() },
                    ObjectTag { id: 701, name: "x".repeat(MAX_TAG_TEXT + 1), value: "oversized name".into() },
                    ObjectTag { id: 702, name: "oversized value".into(), value: "y".repeat(MAX_TAG_TEXT + 1) },
                ];
                attrs.tags.extend((0..MAX_TAGS).map(|i| ObjectTag { id: 1000 + i as u64, name: format!("tag {i}"), value: "valid".into() }));
            });
            match location {
                Location::Layer => {
                    doc.insert(Some(layer), 0, object).unwrap();
                }
                Location::Mask => {
                    let owner = doc.alloc_id();
                    let rect = Node::path(owner, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
                    doc.insert(Some(layer), 0, rect.with_mask(Some(Box::new(OpacityMask::new(object, true))))).unwrap();
                }
                Location::Symbol => doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(object), dynamic: false }),
                Location::GraphDesign => doc.graph_designs.push(GraphDesign { name: "G".into(), art: Arc::new(object) }),
                Location::Pattern => doc.patterns.push(PatternDef::new("P", vec![Arc::new(object)])),
                Location::PatternOriginal => {
                    doc.pattern_edit = Some(PatternEdit { pattern: "P".into(), layer, original: Some(PatternDef::new("P", vec![Arc::new(object)])) });
                }
            }
            TAG_VALIDATION_PASSES.with(|n| n.set(0));
            let loaded = load(&save_file(&doc)).unwrap();
            assert_eq!(TAG_VALIDATION_PASSES.with(std::cell::Cell::get), 1, "{location:?}");
            let mut found = 0;
            for root in loaded.art_roots() {
                vectorcraft_doc::swatches::walk_with_masks(root, &mut |node| {
                    if let Some(attrs) = node.extras().attrs.as_ref().filter(|a| !a.tags.is_empty()) {
                        found += 1;
                        assert_eq!(attrs.note, "Still here", "{location:?}");
                        let tags = &attrs.tags;
                        assert_eq!(tags.len(), MAX_TAGS, "{location:?}");
                        assert_eq!((tags[0].id, tags[0].name.as_str(), tags[0].value.as_str()), (700, "kept", "keep"), "{location:?}");
                        assert_eq!((tags[1].id, tags[1].name.as_str()), (1061, "duplicate"), "{location:?}");
                        assert_eq!((tags[2].id, tags[2].name.as_str()), (1062, "missing"), "{location:?}");
                        for (i, tag) in tags[3..].iter().enumerate() {
                            assert_eq!(tag.id, 1000 + i as u64, "{location:?}");
                            assert_eq!(tag.name, format!("tag {i}"), "{location:?}");
                            assert_eq!(tag.value, "valid", "{location:?}");
                        }
                    }
                });
            }
            assert_eq!(found, 1, "{location:?}");
            assert_eq!(loaded.peek_next_id(), 1063, "{location:?}");
        }
    }
    fn load_with_type_checks(doc: &Document) -> Document {
        TYPE_VALIDATION_PASSES.with(|n| n.set(0));
        let loaded = load(&save_file(doc)).unwrap();
        assert_eq!(TYPE_VALIDATION_PASSES.with(std::cell::Cell::get), 1);
        loaded
    }

    #[test]
    fn native_load_still_normalizes_text_in_every_stored_art_location() {
        use vectorcraft_doc::{CharStyle, GraphDesign, OpacityMask, PatternDef, PatternEdit, RubySpan, Symbol, TextObject};

        #[derive(Clone, Copy, Debug)]
        enum Location {
            Layer,
            Mask,
            Symbol,
            GraphDesign,
            Pattern,
            PatternOriginal,
        }
        for location in [Location::Layer, Location::Mask, Location::Symbol, Location::GraphDesign, Location::Pattern, Location::PatternOriginal] {
            let mut doc = Document::new(200.0, 200.0);
            let layer = doc.layers[0].id;
            let id = doc.alloc_id();
            let style = CharStyle { aki_left: 5000.0, small_caps: Some(500.0), ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::new(20.0, 20.0), "abc", style);
            text.ruby.push(RubySpan::new(2, 99, " ruby "));
            let node = Node::new(id, NodeKind::Text(Box::new(text)));
            match location {
                Location::Layer => {
                    doc.insert(Some(layer), 0, node).unwrap();
                }
                Location::Mask => {
                    let owner = doc.alloc_id();
                    let rect = Node::path(owner, shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
                    doc.insert(Some(layer), 0, rect.with_mask(Some(Box::new(OpacityMask::new(node, true))))).unwrap();
                }
                Location::Symbol => doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(node), dynamic: false }),
                Location::GraphDesign => doc.graph_designs.push(GraphDesign { name: "G".into(), art: Arc::new(node) }),
                Location::Pattern => doc.patterns.push(PatternDef::new("P", vec![Arc::new(node)])),
                Location::PatternOriginal => {
                    doc.pattern_edit = Some(PatternEdit { pattern: "P".into(), layer, original: Some(PatternDef::new("P", vec![Arc::new(node)])) });
                }
            }
            let loaded = load_with_type_checks(&doc);
            let mut found = 0;
            for root in loaded.art_roots() {
                vectorcraft_doc::swatches::walk_with_masks(root, &mut |node| {
                    if let NodeKind::Text(text) = &node.kind {
                        found += 1;
                        assert_eq!(text.runs[0].style.aki_left, vectorcraft_doc::text::MAX_AKI, "{location:?}");
                        assert_eq!(text.runs[0].style.small_caps, Some(200.0), "{location:?}");
                        assert_eq!(text.ruby.len(), 1, "{location:?}");
                        let ruby = &text.ruby[0];
                        assert_eq!((ruby.start, ruby.end, ruby.text.as_str()), (2, 3, "ruby"), "{location:?}");
                    }
                });
            }
            assert_eq!(found, 1, "{location:?}");
        }
    }

    #[test]
    fn native_load_keeps_the_width_of_whole_point_advances_in_range() {
        use vectorcraft_doc::{CharStyle, MAX_COORD, TextObject};

        for (saved, opened) in [(1.5, 1.5), (0.0, 1.0), (-2.0, 1.0), (1e308, MAX_COORD)] {
            let mut doc = Document::new(200.0, 200.0);
            let layer = doc.layers[0].id;
            let id = doc.alloc_id();
            let mut text = TextObject::point(craft_geom::Point::new(20.0, 20.0), "abc", CharStyle::default());
            text.set_whole_widths(false, false);
            text.whole_width = saved;
            doc.insert(Some(layer), 0, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
            let loaded = load_with_type_checks(&doc);
            let NodeKind::Text(text) = &loaded.node(id).unwrap().kind else { panic!("text") };
            assert_eq!(text.whole_width, opened, "saved as {saved}");
        }
    }

    #[test]
    fn native_load_still_normalizes_graph_labels_and_style_definitions_without_text_nodes() {
        use vectorcraft_doc::{CharStyle, GraphSpec, TextStyleDef};

        let mut graph_doc = Document::new(200.0, 200.0);
        let layer = graph_doc.layers[0].id;
        let path_id = graph_doc.alloc_id();
        let path = Node::path(path_id, shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default_art());
        let graph_id = graph_doc.alloc_id();
        let mut graph = Node::group(graph_id, vec![Arc::new(path)]);
        let mut spec = GraphSpec::default();
        spec.label_styles.values = Some(CharStyle { small_caps: Some(500.0), ..Default::default() });
        graph.extras_mut().graph = Some(Box::new(spec));
        graph_doc.insert(Some(layer), 0, graph).unwrap();
        let loaded = load_with_type_checks(&graph_doc);
        let styles = &loaded.node(graph_id).unwrap().extras().graph.as_ref().unwrap().label_styles;
        assert_eq!(styles.values.as_ref().unwrap().small_caps, Some(200.0));

        let mut char_doc = Document::new(200.0, 200.0);
        char_doc.char_styles.push(TextStyleDef::new("C", serde_json::json!({"akiLeft":5000.0,"small_caps":500.0}).as_object().unwrap().clone()));
        let loaded = load_with_type_checks(&char_doc);
        assert_eq!(loaded.char_styles[0].attrs["akiLeft"].as_f64(), Some(vectorcraft_doc::text::MAX_AKI));
        assert_eq!(loaded.char_styles[0].attrs["small_caps"].as_f64(), Some(200.0));

        let mut para_doc = Document::new(200.0, 200.0);
        let mut para = TextStyleDef::new("P", serde_json::json!({"left_indent":1.0e10}).as_object().unwrap().clone());
        para.char_attrs = serde_json::json!({"akiLeft":5000.0,"small_caps":500.0}).as_object().unwrap().clone();
        para_doc.para_styles.push(para);
        let loaded = load_with_type_checks(&para_doc);
        assert_eq!(loaded.para_styles[0].char_attrs["akiLeft"].as_f64(), Some(vectorcraft_doc::text::MAX_AKI));
        assert_eq!(loaded.para_styles[0].char_attrs["small_caps"].as_f64(), Some(200.0));
        assert_eq!(loaded.para_styles[0].attrs["left_indent"].as_f64(), Some(vectorcraft_doc::MAX_COORD));
    }

    #[test]
    fn files_from_before_the_rename_still_open() {
        let d = Document::new(100.0, 50.0);
        let legacy = String::from_utf8(save(&d, false)).unwrap().replacen("\"format\":\"vectorcraft\"", "\"format\":\"drawcraft\"", 1);
        assert!(legacy.contains("\"drawcraft\""));
        assert!(sniff(legacy.as_bytes()));
        assert_eq!(load(legacy.as_bytes()).unwrap().artboards[0].rect, d.artboards[0].rect);
        assert!(is_native_name("old/Poster.DrawCraft") && is_native_name("new.vectorcraft") && !is_native_name("x.svg"));
        assert!(is_native_or_template_ext("VCTemplate") && is_native_or_template_ext("DrawCraft") && !is_native_or_template_ext("svg"));
        assert!(load(br#"{"format":"other","version":1,"document":{}}"#).is_err());
    }

    #[test]
    fn preview_checked_reads_only_files_this_version_reads() {
        let d = Document::new(10.0, 10.0);
        let small = vec![7u8; 100];
        // Past INLINE_MAX (the writer keeps a preview in the JSON whatever its size).
        let big: Vec<u8> = (0..INLINE_MAX + 100).map(|i| (i % 251) as u8).collect();
        for compress in [false, true] {
            for png in [&small, &big] {
                let o = SaveOptions { compress, preview: Some(png.clone()), ..SaveOptions::default() };
                let bytes = save_with(&d, &o).unwrap();
                assert_eq!(preview_checked(&bytes).unwrap().as_ref(), Some(png), "compress {compress}, {} bytes", png.len());
                assert_eq!(preview(&bytes).as_ref(), Some(png));
            }
        }
        let plain = save(&d, false);
        assert!(preview_checked(&plain).unwrap().is_none(), "no preview is no error");
        let text = String::from_utf8(save_with(&d, &SaveOptions { preview: Some(small.clone()), ..SaveOptions::default() }).unwrap()).unwrap();
        let legacy = text.replacen("\"format\":\"vectorcraft\"", "\"format\":\"drawcraft\"", 1);
        assert_eq!(preview_checked(legacy.as_bytes()).unwrap(), Some(small.clone()), "the former name");
        let newer = text.replacen(&format!("\"version\":{VERSION}"), "\"version\":99", 1);
        assert!(matches!(preview_checked(newer.as_bytes()), Err(FormatError::TooNew(99))));
        assert!(preview(newer.as_bytes()).is_some(), "the unchecked read doesn't look");
        let other = text.replacen("\"format\":\"vectorcraft\"", "\"format\":\"other\"", 1);
        assert!(matches!(preview_checked(other.as_bytes()), Err(FormatError::NotVectorcraft(_))));
        for junk in [&b""[..], b"{", b"\x1f\x8b\x08garbage", b"{\"format\":\"vectorcraft\"}", b"[1,2]"] {
            assert!(preview_checked(junk).is_err(), "{junk:?}");
        }
        // A cut file.
        let o = SaveOptions { preview: Some(big.clone()), ..SaveOptions::default() };
        let whole = save_with(&d, &o).unwrap();
        let cut = &whole[..whole.len() - 50];
        assert!(preview_checked(cut).is_err());
    }

    #[test]
    fn checked_preview_accepts_native_array_envelopes_without_a_preview() {
        let document = serde_json::to_value(Document::new(10.0, 10.0)).unwrap();
        let file = serde_json::json!(["vectorcraft", 3, document, {}, {}]);
        let bytes = serde_json::to_vec(&file).unwrap();
        assert!(load(&bytes).is_ok());
        assert_eq!(preview_checked(&bytes).unwrap(), None);

        let newer = serde_json::json!(["vectorcraft", 99, document]);
        let bytes = serde_json::to_vec(&newer).unwrap();
        assert!(matches!(preview_checked(&bytes), Err(FormatError::TooNew(99))));
    }

    #[test]
    fn checked_preview_uses_the_last_preview_and_requires_a_document() {
        let d = Document::new(10.0, 10.0);
        let png = vec![7u8; 100];
        let text = String::from_utf8(save_with(&d, &SaveOptions { preview: Some(png.clone()), ..SaveOptions::default() }).unwrap()).unwrap();
        let body = text.strip_prefix('{').unwrap();
        let valid_last = format!("{{\"preview\":7,{body}");
        let invalid_last = format!("{},\"preview\":7}}", text.strip_suffix('}').unwrap());
        assert_eq!(preview_checked(valid_last.as_bytes()).unwrap(), Some(png));
        assert_eq!(preview_checked(invalid_last.as_bytes()).unwrap(), None);

        let mut without_document = serde_json::from_str::<serde_json::Value>(&text).unwrap();
        without_document.as_object_mut().unwrap().remove("document");
        let bytes = serde_json::to_vec(&without_document).unwrap();
        assert!(matches!(preview_checked(&bytes), Err(FormatError::NotVectorcraft(message)) if message.contains("missing field `document`")));
    }

    /// A v4 file whose preview is kept after the JSON (as another writer may keep it): `d` saved
    /// without one, with `preview` naming `png` placed after `before` bytes of other data.
    fn with_preview_after_the_json(d: &Document, before: usize, png: &[u8], compress: bool) -> Vec<u8> {
        let text = String::from_utf8(save_with(d, &SaveOptions { version: 4, ..SaveOptions::default() }).unwrap()).unwrap();
        let body = text.strip_prefix('{').unwrap();
        let json = format!("{{\"preview\":{{\"mime\":\"image/png\",\"blob\":[{before},{}]}},{body}", png.len());
        let mut file = json.into_bytes();
        file.extend_from_slice(BLOB_MAGIC);
        file.extend(std::iter::repeat_n(0x55u8, before));
        file.extend_from_slice(png);
        if !compress {
            return file;
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &file).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn previews_after_the_json_are_read_within_the_caps() {
        use std::io::Read as _;
        let d = Document::new(10.0, 10.0);
        let png: Vec<u8> = (0..INLINE_MAX + 100).map(|i| (i % 251) as u8).collect();
        for compress in [false, true] {
            let file = with_preview_after_the_json(&d, 1000, &png, compress);
            assert_eq!(preview_checked(&file).unwrap(), Some(png.clone()), "compress {compress}");
            assert_eq!(preview(&file), Some(png.clone()));
            assert!(load(&file).is_ok(), "the document reads too");
            // Past the end of the data.
            let cut = &file[..file.len() - 50];
            assert!(preview_checked(cut).is_err(), "cut, compress {compress}");
        }
        // Compressed, the caps apply as the file is unpacked.
        let file = with_preview_after_the_json(&d, 1 << 20, &png, true);
        let json_len = {
            let mut all = Vec::new();
            flate2::read::GzDecoder::new(file.as_slice()).read_to_end(&mut all).unwrap();
            all.windows(BLOB_MAGIC.len()).position(|w| w == BLOB_MAGIC).unwrap() as u64
        };
        let roomy = ReadCaps { json: json_len, blobs: (1 << 20) + png.len() as u64 };
        assert_eq!(preview_checked_within(&file, roomy).unwrap(), Some(png.clone()));
        let short_json = ReadCaps { json: json_len - 1, ..roomy };
        assert!(matches!(preview_checked_within(&file, short_json), Err(FormatError::TooBig)));
        // Room for the preview itself, not for the data before it.
        let short_blobs = ReadCaps { blobs: png.len() as u64, ..roomy };
        assert!(matches!(preview_checked_within(&file, short_blobs), Err(FormatError::TooBig)));
        // A tighter JSON cap applies to an uncompressed file too; the default one doesn't.
        let plain = with_preview_after_the_json(&d, 1000, &png, false);
        let plain_json = plain.windows(BLOB_MAGIC.len()).position(|w| w == BLOB_MAGIC).unwrap() as u64;
        let fits = ReadCaps { json: plain_json, ..ReadCaps::default() };
        assert_eq!(preview_checked_within(&plain, fits).unwrap(), Some(png.clone()));
        let tight = ReadCaps { json: plain_json - 1, ..ReadCaps::default() };
        assert!(matches!(preview_checked_within(&plain, tight), Err(FormatError::TooBig)));
        // So does a tighter cap on the data after the JSON.
        let room = ReadCaps { blobs: 1000 + png.len() as u64, ..ReadCaps::default() };
        assert_eq!(preview_checked_within(&plain, room).unwrap(), Some(png.clone()));
        let short = ReadCaps { blobs: room.blobs - 1, ..ReadCaps::default() };
        assert!(matches!(preview_checked_within(&plain, short), Err(FormatError::TooBig)));
        let mut trailing = plain;
        trailing.push(0);
        assert!(matches!(preview_checked_within(&trailing, room), Err(FormatError::TooBig)));
        assert_eq!(preview_checked(&trailing).unwrap(), Some(png));
        let mut distant = serde_json::to_vec(&serde_json::json!({
            "format": "vectorcraft", "version": 4, "document": {}, "preview": { "mime": "image/png", "blob": [MAX_BLOBS, 1] },
        }))
        .unwrap();
        distant.extend_from_slice(BLOB_MAGIC);
        assert!(matches!(preview_checked(&distant), Err(FormatError::TooBig)));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&distant).unwrap();
        let compressed = gz.finish().unwrap();
        assert_eq!(Chunks::of(compressed.len() as u64, COMPRESSED_CHUNK), Chunks::default());
        assert!(matches!(preview_checked(&compressed), Err(FormatError::TooBig)));
        // Caps past the defaults are the defaults.
        let huge = ReadCaps { json: u64::MAX, blobs: u64::MAX };
        assert_eq!(huge.within_defaults(), ReadCaps::default());
    }

    /// A preview as large as [`PREVIEW_SIDE`] gives stays in the JSON, so reading it unpacks none of
    /// the images, profiles or PDF saved after the JSON.
    #[test]
    fn large_previews_stay_in_the_json() {
        let mut d = Document::new(10.0, 10.0);
        let l = d.layers[0].id;
        let image: Vec<u8> = (0..(1u32 << 20)).map(|i| (i % 241) as u8).collect();
        d.images.insert("photo".into(), ImageBlob::new("image/png", image.clone()));
        let id = d.alloc_id();
        let im =
            ImageObject { key: "photo".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        // About the size of a 1024-pixel preview of detailed art.
        let png: Vec<u8> = (0..(400u32 << 10)).map(|i| (i % 251) as u8).collect();
        let mut pdf = b"%PDF-1.7\n".to_vec();
        pdf.resize(INLINE_MAX + 1, b' ');
        for compress in [false, true] {
            let o = SaveOptions { compress, preview: Some(png.clone()), pdf: Some(pdf.clone()), ..SaveOptions::default() };
            let bytes = save_with(&d, &o).unwrap();
            let head: serde_json::Value = serde_json::from_slice(unpack::Unpacked::new(&bytes).unwrap().json()).unwrap();
            assert!(head["preview"]["blob"].is_null() && head["preview"]["data"].is_string(), "compress {compress}: in the JSON");
            let nothing_after_the_json = ReadCaps { blobs: 0, ..ReadCaps::default() };
            assert_eq!(preview_checked_within(&bytes, nothing_after_the_json).unwrap(), Some(png.clone()), "compress {compress}");
            let file = load_file(&bytes).unwrap();
            assert_eq!(file.doc.images["photo"].bytes.as_slice(), image.as_slice(), "the image after the JSON still reads");
        }
    }

    #[test]
    fn file_info_keeps_pdf_presence_without_reading_its_payload() {
        let d = Document::new(10.0, 10.0);
        for version in [3, 4] {
            for compress in [false, true] {
                for present in [false, true] {
                    let options = SaveOptions { version, compress, pdf: present.then(|| vec![7; 128 * 1024]), ..SaveOptions::default() };
                    let bytes = save_with(&d, &options).unwrap();
                    assert_eq!(load_info(&bytes).unwrap().1.pdf_compatible, present);
                    assert_eq!(pdf_compatibility_preference(&bytes), None, "a payload is not an explicit preference");
                }
            }
        }
        let mut value: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        let array = serde_json::json!([EXTENSION, VERSION, value["document"], value["images"], {}]);
        assert!(!load_info(&serde_json::to_vec(&array).unwrap()).unwrap().1.pdf_compatible);
        value["pdf"] = serde_json::json!({"mime":"application/pdf", "data":"not base64"});
        assert!(load_info(&serde_json::to_vec(&value).unwrap()).unwrap().1.pdf_compatible);
        value["pdf"] = serde_json::Value::Null;
        value["unrecognized"] = serde_json::json!({"pdf":{"data":"nested"}});
        assert!(!load_info(&serde_json::to_vec(&value).unwrap()).unwrap().1.pdf_compatible);
        // A preference that is not a boolean is skipped like an unknown member: the file opens,
        // and the presence of the PDF decides.
        for odd in [serde_json::json!(1), serde_json::json!("yes"), serde_json::json!([true]), serde_json::json!({"on": true})] {
            for (pdf, present) in [(serde_json::Value::Null, false), (serde_json::json!({"mime":"application/pdf"}), true)] {
                value["pdf"] = pdf;
                value["pdfCompatible"] = odd.clone();
                let bytes = serde_json::to_vec(&value).unwrap();
                assert_eq!(load_info(&bytes).unwrap().1.pdf_compatible, present, "{odd}");
                assert_eq!(pdf_compatibility_preference(&bytes), None, "{odd}");
            }
        }
    }

    #[test]
    fn only_a_preference_that_is_not_a_boolean_scans_the_json_again() {
        let scans_for = |bytes: &[u8]| {
            PDF_MEMBER_SCANS.with(|n| n.set(0));
            let compatible = load_info(bytes).unwrap().1.pdf_compatible;
            (compatible, PDF_MEMBER_SCANS.with(|n| n.get()))
        };
        let d = Document::new(10.0, 10.0);
        assert_eq!(scans_for(&save(&d, false)), (false, 0));
        assert_eq!(scans_for(&save(&d, true)), (false, 0));
        for compatible in [false, true] {
            let bytes = save_with(&d, &SaveOptions { pdf_compatible: Some(compatible), ..SaveOptions::default() }).unwrap();
            assert_eq!(scans_for(&bytes), (compatible, 0));
        }
        let with_pdf = save_with(&d, &SaveOptions { pdf: Some(vec![7; 1024]), ..SaveOptions::default() }).unwrap();
        assert_eq!(scans_for(&with_pdf), (true, 0));
        let mut value: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        for odd in [serde_json::json!("yes"), serde_json::json!(1), serde_json::json!([true])] {
            value["pdfCompatible"] = odd.clone();
            assert_eq!(scans_for(&serde_json::to_vec(&value).unwrap()), (false, 1), "{odd}");
        }
        // A document that can't be read still fails. Read before the preference, it is not read
        // a second time.
        value["document"] = serde_json::json!("not a document");
        DOCUMENT_READS.with(|n| n.set(0));
        assert!(load_info(&serde_json::to_vec(&value).unwrap()).is_err());
        assert_eq!(DOCUMENT_READS.with(|n| n.get()), 1);
        // Read after a preference that is not a boolean, it fails on the second read, which is
        // the first to reach it.
        let mut first = serde_json::to_vec(&value).unwrap();
        assert!(first.starts_with(br#"{"document""#));
        first.splice(1..1, br#""pdfCompatible":"yes","#.iter().copied());
        DOCUMENT_READS.with(|n| n.set(0));
        assert!(load_info(&first).is_err());
        assert_eq!(DOCUMENT_READS.with(|n| n.get()), 2);
    }

    #[test]
    fn retrying_a_file_counts_each_unusable_mockup_once() {
        let mut d = Document::new(100.0, 100.0);
        d.add_layer(None);
        let mut file: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        file["document"]["layers"][0]["kind"]["children"] = serde_json::json!([
            {"id": 90, "kind": {"type": "group", "children": []}, "mockup": {}},
            {"id": 91, "kind": {"type": "group", "children": []}, "mockup": {}}
        ]);
        let mut bytes = serde_json::to_vec(&file).unwrap();
        assert_eq!(bytes.pop(), Some(b'}'));
        bytes.extend_from_slice(br#","pdfCompatible":"yes"}"#);
        let Err(ReadError::Json(e)) = Contents::<Document>::read_with_pdf_preference(&bytes) else {
            panic!("the first read must refuse the preference");
        };
        assert!(e.is_data() && refused_preference_at(&bytes, &e));

        DOCUMENT_READS.with(|n| n.set(0));
        let loaded = load_file(&bytes).unwrap();
        assert_eq!(DOCUMENT_READS.with(|n| n.get()), 2);
        assert_eq!(loaded.depth_notes, Lost { mockups: 2, ..Lost::default() }.notes());
    }

    /// The Mockups in the art of stored brushes count with those of the drawing, each once: also in a brush whose art is
    /// read twice to find its key color, and in one that the load writes back with its clipping path moved.
    #[test]
    fn an_unusable_mockup_in_a_stored_brush_is_in_the_warning() {
        use std::sync::Arc;
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
        use vectorcraft_doc::{Appearance, Node, NodeId, NodeKind};
        let leaf = |id| {
            Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()))
        };
        let brush = |name: &str| {
            let art = Node::new(NodeId(1), NodeKind::Group { children: vec![leaf(2), leaf(3)], clip: true });
            let mut value = serde_json::to_value(Brush { name: name.into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }).unwrap();
            value["art"]["mockup"] = serde_json::json!({});
            value
        };
        let mut keyless = brush("Keyless");
        keyless["colorization"] = serde_json::json!({"method": "hueShift"});
        let mut d = Document::new(100.0, 100.0);
        d.add_layer(None);
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), serde_json::json!([brush("Plain"), keyless]));
        let mut wire = serde_json::json!({"format": "vectorcraft", "version": VERSION, "document": d});
        let notes = |wire: &serde_json::Value| load_file(&serde_json::to_vec(wire).unwrap()).unwrap().depth_notes;
        assert_eq!(notes(&wire), Lost { mockups: 2, ..Lost::default() }.notes(), "the brushes alone");
        wire["document"]["layers"][0]["kind"]["children"] = serde_json::json!([{"id": 90, "kind": {"type": "group", "children": []}, "mockup": {}}]);
        assert_eq!(notes(&wire), Lost { mockups: 3, ..Lost::default() }.notes(), "one warning for the drawing and its brushes");
    }

    /// An image in the art of a stored brush whose distortion can't be used is in the warning too.
    #[test]
    fn an_unusable_distortion_in_a_stored_brush_is_in_the_warning() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
        use vectorcraft_doc::{ImageObject, Node, NodeId, NodeKind};
        let image = ImageObject {
            key: "photo".into(),
            width: 10,
            height: 10,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let art = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        let mut brush = serde_json::to_value(Brush { name: "Photo".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }).unwrap();
        brush["art"]["image_quad"] = serde_json::json!("corners");
        let mut d = Document::new(100.0, 100.0);
        d.add_layer(None);
        d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), serde_json::json!([brush]));
        let wire = serde_json::json!({"format": "vectorcraft", "version": VERSION, "document": d});
        let loaded = load_file(&serde_json::to_vec(&wire).unwrap()).unwrap();
        assert_eq!(loaded.depth_notes, Lost { distortions: 1, ..Lost::default() }.notes());
    }

    /// A document past a read budget is refused after one read, also in a file whose preference
    /// is not a boolean.
    #[test]
    fn a_document_past_a_budget_is_read_once() {
        let mut d = Document::new(100.0, 100.0);
        let l = d.add_layer(None);
        for i in 0..20 {
            let id = d.alloc_id();
            d.insert(Some(l), i, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
        }
        let n = d.node_count();
        let mut value: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        for preference in [serde_json::Value::Null, serde_json::json!(true), serde_json::json!("yes")] {
            value["pdfCompatible"] = preference.clone();
            let bytes = serde_json::to_vec(&value).unwrap();
            DOCUMENT_READS.with(|r| r.set(0));
            let Err(FormatError::NotVectorcraft(why)) = load_file_within(&bytes, n - 1, vectorcraft_doc::node::MAX_BUFFERED_VALUES) else {
                panic!("one object past the budget must be refused")
            };
            assert!(why.contains(&format!("more than {} objects", n - 1)), "{why}");
            assert_eq!(DOCUMENT_READS.with(|r| r.get()), 1, "{preference}");
        }
    }

    #[test]
    fn file_info_keeps_the_pdf_preference_without_artboards() {
        for bytes in [b"".as_slice(), b"not a native file", b"{\"pdfCompatible\":false,\"document\":", b"\x1f\x8b"] {
            assert_eq!(pdf_compatibility_preference(bytes), None, "unreadable data has no preference");
        }
        let mut d = Document::new(10.0, 10.0);
        d.artboards.clear();
        for compatible in [false, true] {
            let bytes = save_with(&d, &SaveOptions { pdf_compatible: Some(compatible), ..SaveOptions::default() }).unwrap();
            assert_eq!(load_info(&bytes).unwrap().1.pdf_compatible, compatible);
            assert_eq!(pdf_compatibility_preference(&bytes), Some(compatible));
            assert!(pdf_content(&bytes).is_none());
        }
    }

    #[test]
    fn file_info_tells_old_files() {
        let d = Document::new(10.0, 10.0);
        let current = save(&d, false);
        assert_eq!(load_info(&current).unwrap().1, FileInfo { version: LIVE_STAR_SINCE, legacy: false, pdf_compatible: false, has_preview: false });
        assert!(!load_info(&current).unwrap().1.is_old());
        let text = String::from_utf8(current).unwrap();
        let legacy = text.replacen("\"format\":\"vectorcraft\"", "\"format\":\"drawcraft\"", 1);
        assert!(load_info(legacy.as_bytes()).unwrap().1.is_old());
        // A version 6 file is current too.
        let v6 = text.replacen(&format!("\"version\":{LIVE_STAR_SINCE}"), &format!("\"version\":{VERSION}"), 1);
        assert!(!load_info(v6.as_bytes()).unwrap().1.is_old());
        let v4 = text.replacen(&format!("\"version\":{LIVE_STAR_SINCE}"), "\"version\":4", 1);
        assert!(load_info(v4.as_bytes()).unwrap().1.is_old());
        let v1 = text.replacen(&format!("\"version\":{LIVE_STAR_SINCE}"), "\"version\":1", 1);
        assert_eq!(load_info(v1.as_bytes()).unwrap().1, FileInfo { version: 1, legacy: false, pdf_compatible: false, has_preview: false });
        assert!(load_info(v1.as_bytes()).unwrap().1.is_old());
    }

    #[test]
    fn file_info_reports_a_preview_in_the_envelope() {
        let d = Document::new(10.0, 10.0);
        for compress in [false, true] {
            let options = SaveOptions { compress, preview: Some(vec![7; 100]), ..SaveOptions::default() };
            let bytes = save_with(&d, &options).unwrap();
            assert!(load_info(&bytes).unwrap().1.has_preview);
            let bytes = save_with(&d, &SaveOptions { preview: None, ..options }).unwrap();
            assert!(!load_info(&bytes).unwrap().1.has_preview);
        }
        // A preview after the document, where a JSON round trip can move it, counts as well.
        let bytes = save_with(&d, &SaveOptions { preview: Some(vec![7; 100]), ..SaveOptions::default() }).unwrap();
        let mut envelope: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(bytes.split(|&b| b == 0).next().unwrap()).unwrap();
        let preview = envelope.remove("preview").unwrap();
        envelope.insert("preview".into(), preview);
        let moved = serde_json::to_vec(&envelope).unwrap();
        let at = |key: &[u8]| moved.windows(key.len()).position(|w| w == key);
        assert!(at(b"\"document\"") < at(b"\"preview\""));
        assert!(load_info(&moved).unwrap().1.has_preview);
        let escaped = String::from_utf8(moved).unwrap().replacen(r#""preview""#, r#""previ\u0065w""#, 1);
        assert!(load_info(escaped.as_bytes()).unwrap().1.has_preview);
        // A null preview, or one that isn't an image, is none, as `preview_checked` reads it.
        let with = |preview: &str| format!(r#"{{"format":"vectorcraft","version":{VERSION},"document":{{}},"preview":{preview}}}"#);
        for (preview, image) in [
            ("null", false),
            ("{}", false),
            (r#"{"mime":1,"data":"Bw=="}"#, false),
            (r#"{"mime":"image/png","data":null}"#, false),
            (r#"{"mime":"image/png","blob":[0]}"#, false),
            (r#"{"mime":"image/png","data":"Bw=="}"#, true),
            (r#"{"mime":"image/png","blob":[0,1],"proxy":false,"other":2}"#, true),
        ] {
            let json = with(preview);
            assert_eq!(envelope_has_preview(json.as_bytes()), image, "{preview}");
            assert_eq!(checked_preview_member(json.as_bytes()).unwrap().is_some(), image, "{preview}");
        }
    }

    /// A file is native when its top-level `format` member names VectorCraft, read as JSON reads
    /// it; the word elsewhere in the head does not count.
    #[test]
    fn sniff_reads_the_format_member() {
        // `vectorcraft` with its second `c` written as a JSON escape.
        let escaped = [br#"{"format":"vector\"#.as_slice(), br#"u0063raft","version":4,"document":{}}"#].concat();
        assert!(sniff(&escaped));
        assert!(!sniff(br#"{"format":"other","generator":"vectorcraft"}"#));
        assert!(!sniff(br#"{"names":["vectorcraft"],"format":"svg"}"#));
    }

    /// Every layout VectorCraft has written puts `format` first: the version 1 and 2 files from
    /// before the rename (a struct of `format`, `version`, `generator`, `document` and `images`,
    /// compact or pretty), and each version `save_with` writes, compact, pretty and compressed.
    #[test]
    fn sniff_takes_every_layout_written() {
        let before_rename = [
            r#"{"format":"drawcraft","version":1,"generator":"DrawCraft 0.1.0","document":{},"images":{}}"#,
            "{\n  \"format\": \"drawcraft\",\n  \"version\": 2,\n  \"generator\": \"DrawCraft 0.1.0\",\n  \"document\": {},\n  \"images\": {}\n}",
        ];
        for text in before_rename {
            assert!(sniff(text.as_bytes()), "{text}");
        }
        let d = Document::new(10.0, 10.0);
        for version in MIN_VERSION..=VERSION {
            for (pretty, compress) in [(false, false), (true, false), (false, true)] {
                let o = SaveOptions { pretty, compress, version, ..SaveOptions::default() };
                if o.check().is_err() {
                    continue;
                }
                let bytes = save_with(&d, &o).unwrap();
                assert!(sniff(&bytes), "version {version}, pretty {pretty}, compress {compress}");
            }
        }
    }

    /// An envelope error other than the format and version keeps the crate's message.
    #[test]
    fn envelope_errors_keep_their_message() {
        let e = FormatError::from(craft_vectorcraft_format::Error::TooBig);
        assert!(matches!(e, FormatError::NotVectorcraft(_)), "{e}");
        assert!(e.to_string().contains(&craft_vectorcraft_format::Error::TooBig.to_string()), "{e}");
        let e = FormatError::from(craft_vectorcraft_format::Error::Format("x".into()));
        assert_eq!(e.to_string(), "not a VectorCraft file: format is `x`");
        assert!(matches!(FormatError::from(craft_vectorcraft_format::Error::TooNew(9)), FormatError::TooNew(9)));
    }

    /// `save_to` writes the file member by member and streams the document in. For every version
    /// it writes, compact, pretty and compressed, its bytes are those of the crate's `File`
    /// holding the same members, serialized with `serde_json::to_vec` or `to_vec_pretty` and
    /// followed by the crate's `Tail`.
    #[test]
    fn save_to_writes_the_bytes_of_the_crates_file() {
        use std::io::Read;

        /// The document as `save_to` writes it: its version 1 form, or the document.
        struct Written<'a>(&'a Body);
        impl Serialize for Written<'_> {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                match &self.0.v1 {
                    Some(v) => v.serialize(s),
                    None => self.0.d.serialize(s),
                }
            }
        }
        let mut d = Document::new(100.0, 100.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
        // An image large enough to go after the JSON from version 4, a small one, and one that
        // nothing uses.
        let big: Vec<u8> = (0..INLINE_MAX as u32 + 5).map(|i| (i % 251) as u8).collect();
        for (key, bytes) in [("big", big), ("small", vec![1, 2, 3, 250]), ("unused", vec![9])] {
            d.images.insert(key.into(), ImageBlob::new("image/png", bytes));
        }
        for (i, key) in ["big", "small"].into_iter().enumerate() {
            let img = d.alloc_id();
            let im =
                ImageObject { key: key.into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            d.insert(Some(l), i + 1, Node::new(img, NodeKind::Image(Box::new(im)))).unwrap();
        }
        let png = vec![0x89, b'P', b'N', b'G'];
        let icc = vec![7u8; INLINE_MAX];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        pdf.resize(INLINE_MAX + 1, b' ');
        let full = SaveOptions {
            preview: Some(png.clone()),
            profiles: [("Gray".to_string(), icc.clone())].into(),
            pdf: Some(pdf.clone()),
            ..SaveOptions::default()
        };
        let mut checked = 0;
        for version in MIN_VERSION..=VERSION {
            for members in [&full, &SaveOptions::default()] {
                for pretty in [false, true] {
                    let o = SaveOptions { version, pretty, ..members.clone() };
                    let b = body(&d, &o, save_budget()).unwrap();
                    let mut file = craft_vectorcraft_format::File::new(Written(&b));
                    file.format = if version < 3 { LEGACY_EXTENSION } else { EXTENSION }.into();
                    file.version = version;
                    file.generator = Some(format!("VectorCraft {}", env!("CARGO_PKG_VERSION")));
                    file.preview = o.preview.as_deref().map(|p| Image::inline("image/png", p));
                    // The images come first in the data after the JSON, then the profiles and the PDF.
                    let mut tail = file.tail();
                    for key in ["big", "small"] {
                        file.images.insert(key.into(), tail.image("image/png", b.blobs[key].bytes.as_slice(), false));
                    }
                    for (name, icc) in &o.profiles {
                        file.profiles.insert(name.clone(), tail.image(ICC_MIME, icc, false));
                    }
                    file.pdf = o.pdf.as_deref().map(|p| tail.image("application/pdf", p, false));
                    let mut expected = if pretty { serde_json::to_vec_pretty(&file) } else { serde_json::to_vec(&file) }.unwrap();
                    tail.write_to(&mut expected).unwrap();
                    assert_eq!(tail.is_empty(), version < 4, "version {version}");
                    assert!(save_with(&d, &o).unwrap() == expected, "version {version}, pretty {pretty}, {} profiles", o.profiles.len());
                    checked += 1;
                    if version >= COMPRESSED_SINCE && !pretty {
                        let gz = save_with(&d, &SaveOptions { compress: true, ..o.clone() }).unwrap();
                        let mut unpacked = Vec::new();
                        flate2::read::GzDecoder::new(gz.as_slice()).read_to_end(&mut unpacked).unwrap();
                        assert!(unpacked == expected, "version {version}, compressed, {} profiles", o.profiles.len());
                        checked += 1;
                    }
                }
            }
        }
        // Four for each version, and two compressed for each version from 3.
        assert_eq!(checked, 4 * (VERSION - MIN_VERSION + 1) + 2 * (VERSION - COMPRESSED_SINCE + 1));
    }

    /// Files are read through the crate's `Contents` with the messages VectorCraft gave before,
    /// and a top-level array holds the format, version, document, images and profiles in that
    /// order.
    #[test]
    fn files_read_through_the_crates_contents_as_before() {
        let message = |json: &str| load(json.as_bytes()).err().map(|e| e.to_string());
        assert_eq!(
            message(r#""x""#).as_deref(),
            Some(r#"not a VectorCraft file: invalid type: string "x", expected struct File at line 1 column 3"#)
        );
        assert!(
            message(r#"{"format":"vectorcraft","version":4}"#).is_some_and(|m| m.starts_with("not a VectorCraft file: missing field `document`"))
        );
        let v: serde_json::Value = serde_json::from_slice(&save(&Document::new(10.0, 10.0), false)).unwrap();
        let doc = v["document"].to_string();
        let file = |format: &str, version: u32| format!(r#"{{"format":"{format}","version":{version},"document":{doc}}}"#);
        assert_eq!(message(&file("svg", 4)).as_deref(), Some("not a VectorCraft file: format is `svg`"));
        assert_eq!(
            message(&file("vectorcraft", 9)).as_deref(),
            Some(format!("file version 9 is newer than this VectorCraft supports ({VERSION})").as_str())
        );
        // A document that does not read is reported first, as before.
        assert!(
            message(r#"{"format":"vectorcraft","version":9,"document":7}"#).is_some_and(|m| m.starts_with("not a VectorCraft file: invalid type"))
        );
        for json in [format!(r#"["vectorcraft",3,{doc},{{}},{{}}]"#), format!(r#"["vectorcraft",3,{doc}]"#)] {
            assert_eq!(load(json.as_bytes()).map(|d| d.artboards.len()).ok(), Some(1), "{json}");
        }
        assert!(load(format!(r#"["vectorcraft",3,{{}},{doc},{{}}]"#).as_bytes()).is_err());
    }
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_doc::{Appearance, ImageObject, Node, NodeKind};

    /// Color Halftone's Max Radius is in pixels of the raster effects resolution since document
    /// version 3 (#3260): a file from before (version 1, or version 2 from 0.21.0 on) opens with
    /// its radius in points converted, one saved since opens as it was. At 72 ppi a point is a
    /// pixel, so the number stays.
    #[test]
    fn halftone_radii_of_older_documents_open_in_pixels() {
        for ppi in [72.0, 300.0] {
            let mut d = Document::new(100.0, 100.0);
            d.raster_effects_ppi = ppi;
            let (l, id) = (d.layers[0].id, d.alloc_id());
            let mut look = Appearance::default_art();
            look.effects.push(vectorcraft_doc::Effect {
                id: "pixelate.colorHalftone".into(),
                params: serde_json::json!({"maxRadius": 8.0}),
                visible: true,
            });
            d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), look)).unwrap();
            let radius = |d: &Document| d.node(id).unwrap().appearance.effects[0].params["maxRadius"].as_f64().unwrap();
            assert_eq!(radius(&load(&save(&d, false)).unwrap()), 8.0, "{ppi} ppi: saved in pixels, opened in pixels");
            // Version 2 (0.21.0's Twist) still held the radius in points.
            d.version = 2;
            let v2 = load(&save(&d, false)).unwrap();
            assert!((radius(&v2) - 8.0 * ppi / 72.0).abs() < 1e-9, "version 2, 8 pt at {ppi} ppi: {}", radius(&v2));
            d.version = 1;
            let old = load(&save(&d, false)).unwrap();
            assert_eq!(old.version, vectorcraft_doc::FORMAT_VERSION);
            assert!((radius(&old) - 8.0 * ppi / 72.0).abs() < 1e-9, "8 pt at {ppi} ppi: {}", radius(&old));
            // Saved for an older app, in every version before 4: the radius in points, which opens
            // here in pixels again. Version 4 and later keep it in pixels.
            let px = radius(&old);
            for version in MIN_VERSION..=VERSION {
                let bytes = save_with(&old, &SaveOptions { version, ..SaveOptions::default() }).unwrap();
                let json = String::from_utf8(unpack::Unpacked::new(&bytes).unwrap().json().to_vec()).unwrap();
                let at = json.find("\"maxRadius\":").unwrap() + "\"maxRadius\":".len();
                let saved: f64 = json[at..].split([',', '}']).next().unwrap().trim().parse().unwrap();
                let want = if version < 4 { 8.0 } else { px };
                assert!((saved - want).abs() < 1e-9, "{ppi} ppi, version {version} holds {want}: {saved}");
                let back = load(&bytes).unwrap();
                assert!((radius(&back) - px).abs() < 1e-9, "{ppi} ppi, version {version}: {}", radius(&back));
            }
            assert_eq!(radius(&old), px, "{ppi} ppi: saving leaves the open document as it is");
        }
    }

    /// Pucker & Bloat moves an anchor its whole amount of the way to the center since document
    /// version 4: a document from before opens with its amount halved, one saved since as it was,
    /// and a save for an older file version doubles the amount back.
    #[test]
    fn pucker_bloat_amounts_follow_the_document_version() {
        let mut d = Document::new(100.0, 100.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mut look = Appearance::default_art();
        let params = serde_json::json!({"amount": 40.0});
        look.effects.push(vectorcraft_doc::Effect { id: "distort.puckerBloat".into(), params, visible: true });
        d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), look)).unwrap();
        let amount = |d: &Document| d.node(id).unwrap().appearance.effects[0].params["amount"].as_f64().unwrap();
        for version in MIN_VERSION..=VERSION {
            let bytes = save_with(&d, &SaveOptions { version, ..SaveOptions::default() }).unwrap();
            let json = String::from_utf8(unpack::Unpacked::new(&bytes).unwrap().json().to_vec()).unwrap();
            let at = json.find("\"amount\":").unwrap() + "\"amount\":".len();
            let saved: f64 = json[at..].split([',', '}']).next().unwrap().trim().parse().unwrap();
            assert_eq!(saved, if version < 6 { 80.0 } else { 40.0 }, "file version {version}");
            assert_eq!(amount(&load(&bytes).unwrap()), 40.0, "file version {version} opens as it was");
        }
        for version in 1..4 {
            d.version = version;
            let old = load(&save(&d, false)).unwrap();
            assert_eq!((old.version, amount(&old)), (vectorcraft_doc::FORMAT_VERSION, 20.0), "document version {version}");
        }
    }

    /// Without a version asked for, a document is written as version 5 while that holds its Pucker &
    /// Bloat amounts and Mojikumi sets, and as version 6 when it doesn't. A version 5 file asked for
    /// has the nearest values and is reported.
    #[test]
    fn a_save_without_a_version_writes_6_for_values_that_5_cannot_hold() {
        use vectorcraft_doc::{CharStyle, Mojikumi, NodeKind, TextObject};
        let doc = |amount: f64, mojikumi: Mojikumi| {
            let mut d = Document::new(100.0, 100.0);
            let (l, id) = (d.layers[0].id, d.alloc_id());
            let mut type_object = TextObject::point(craft_geom::Point::new(10.0, 10.0), "「あ」", CharStyle::default());
            type_object.para.mojikumi = mojikumi;
            let mut n = Node::new(id, NodeKind::Text(Box::new(type_object)));
            let params = serde_json::json!({"amount": amount});
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.puckerBloat".into(), params, visible: true });
            d.insert(Some(l), 0, n).unwrap();
            d
        };
        let mojikumi = Limited { mojikumi: true, ..Limited::default() };
        for (d, version, limited, set) in [
            (doc(100.0, Mojikumi::YakumonoHankaku), 5, Limited::default(), Mojikumi::YakumonoHankaku),
            (doc(-100.5, Mojikumi::LineEndHalf), 6, Limited { pucker_bloat: true, ..Limited::default() }, Mojikumi::LineEndHalf),
            (doc(50.0, Mojikumi::TsumeGumi), 6, mojikumi, Mojikumi::YakumonoHankaku),
            (doc(50.0, Mojikumi::GyomatsuYakumonoZenkakuOrHankaku), 6, mojikumi, Mojikumi::LineEndHalf),
        ] {
            assert_eq!(load_info(&save(&d, false)).unwrap().1.version, version, "{limited:?}");
            assert_eq!(save_to(&d, &SaveOptions { version: 6, ..SaveOptions::default() }, Vec::new()).unwrap(), Limited::default());
            let mut five = Vec::new();
            assert_eq!(save_to(&d, &SaveOptions { version: 5, ..SaveOptions::default() }, &mut five).unwrap(), limited);
            let back = load(&five).unwrap();
            assert_eq!(version_for(&back), 5, "the values it was given fit");
            let NodeKind::Text(type_object) = &back.layers[0].children().unwrap()[0].kind else { panic!("the type") };
            assert_eq!(type_object.para.mojikumi, set, "a set earlier apps know");
        }
    }

    /// The working copy of an opacity mask being edited isn't saved, so its values don't ask for
    /// version 6.
    #[test]
    fn the_layer_of_a_mask_being_edited_does_not_choose_the_version() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.alloc_id();
        let mut copy = Node::layer(layer, "Mask", vectorcraft_doc::LayerColor::Preset(1));
        let params = serde_json::json!({"amount": 150.0});
        copy.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.puckerBloat".into(), params, visible: true });
        d.layers.push(std::sync::Arc::new(copy));
        assert_eq!(version_for(&d), 6, "an ordinary layer");
        d.mask_edit = Some(vectorcraft_doc::MaskEdit { object: vectorcraft_doc::NodeId(99), layer });
        assert_eq!(version_for(&d), 5);
        assert_eq!(load_info(&save(&d, false)).unwrap().1.version, 5);
    }

    /// Release candidates of 0.28 wrote version 5 files with a version 5 document, whose values are
    /// those of today: they open as they are.
    #[test]
    fn a_version_5_file_with_a_version_5_document_keeps_its_values() {
        let mut d = Document::new(100.0, 100.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mut look = Appearance::default_art();
        for (effect, params) in
            [("distort.puckerBloat", serde_json::json!({"amount": 150.0})), ("stylize.scribble", serde_json::json!({"angle": 40.0}))]
        {
            look.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
        }
        d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), look.clone())).unwrap();
        let mut file: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        assert_eq!((&file["version"], &file["document"]["version"]), (&6.into(), &5.into()));
        file["version"] = 5.into();
        let back = load(&serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(back.node(id).unwrap().appearance.effects, look.effects);
    }

    /// A Scribble's angle turns counterclockwise since document version 5: a document from before
    /// opens with its angle negated, one saved since as it was, and a save for an older file version
    /// negates it back.
    #[test]
    fn scribble_angles_follow_the_document_version() {
        let mut d = Document::new(100.0, 100.0);
        let (l, id) = (d.layers[0].id, d.alloc_id());
        let mut look = Appearance::default_art();
        let params = serde_json::json!({"angle": 40.0});
        look.effects.push(vectorcraft_doc::Effect { id: "stylize.scribble".into(), params, visible: true });
        d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), look)).unwrap();
        let angle = |d: &Document| d.node(id).unwrap().appearance.effects[0].params["angle"].as_f64().unwrap();
        for version in MIN_VERSION..=VERSION {
            let bytes = save_with(&d, &SaveOptions { version, ..SaveOptions::default() }).unwrap();
            let json = String::from_utf8(unpack::Unpacked::new(&bytes).unwrap().json().to_vec()).unwrap();
            let at = json.find("\"angle\":").unwrap() + "\"angle\":".len();
            let saved: f64 = json[at..].split([',', '}']).next().unwrap().trim().parse().unwrap();
            assert_eq!(saved, if version < 6 { -40.0 } else { 40.0 }, "file version {version}");
            let back = load(&bytes).unwrap();
            assert_eq!((back.version, angle(&back)), (vectorcraft_doc::FORMAT_VERSION, 40.0), "file version {version} opens as it was");
        }
        for version in 1..5 {
            d.version = version;
            let old = load(&save(&d, false)).unwrap();
            assert_eq!((old.version, angle(&old)), (vectorcraft_doc::FORMAT_VERSION, -40.0), "document version {version}");
            assert_eq!(angle(&load(&save(&old, false)).unwrap()), -40.0, "saved again, it is not turned twice");
        }
    }

    /// Art with a built-in painted style saved by 0.27 opens with the style's look of today, still linked to it.
    #[test]
    fn painted_styles_of_an_earlier_app_open_with_their_looks_of_today() {
        use serde_json::json;
        use vectorcraft_doc::{Effect, GraphicStyle};
        let library = vectorcraft_doc::style_libs::builtin_style_library("painted-sketched").unwrap();
        let watercolor = json!({"brushDetail": 8.0, "shadowIntensity": 2.0, "texture": 2.0});
        let pastels = json!({
            "strokeLength": 8.0,
            "strokeDetail": 9.0,
            "texture": "canvas",
            "scaling": 100.0,
            "relief": 5.0,
            "lightDirection": "topLeft",
            "invert": false
        });
        for (name, effect, params) in [("Washed Blue", "artistic.watercolor", watercolor), ("Pastel Heather", "artistic.roughPastels", pastels)] {
            let today = library.style(name).unwrap().appearance.clone();
            let before = Appearance { effects: vec![Effect { id: effect.into(), params, visible: true }], ..today.clone() };
            let mut d = Document::new(100.0, 100.0);
            d.version = 3;
            d.graphic_styles.push(GraphicStyle { id: 7, ..GraphicStyle::new(name, before.clone()) });
            let (l, id) = (d.layers[0].id, d.alloc_id());
            let mut node = Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), before.clone());
            node.extras_mut().graphic_style = Some(7);
            d.insert(Some(l), 0, node).unwrap();
            let mut file: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
            for (app, want) in [("VectorCraft 0.27.0", &today), ("VectorCraft 0.28.0", &before)] {
                file["generator"] = app.into();
                let back = load(&serde_json::to_vec(&file).unwrap()).unwrap();
                let style = back.graphic_style(name).unwrap();
                let node = back.node(id).unwrap();
                assert_eq!((&*node.appearance, &style.appearance, node.extras().graphic_style), (want, want, Some(style.id)), "{name}, {app}");
            }
        }
    }

    #[test]
    fn roundtrip() {
        let mut d = Document::new(100.0, 100.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
        d.images.insert("k".into(), ImageBlob::new("image/png", vec![1, 2, 3, 250]));
        // Only images in use are saved.
        let img = d.alloc_id();
        let im = ImageObject { key: "k".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 1, Node::new(img, NodeKind::Image(Box::new(im)))).unwrap();
        let bytes = save(&d, true);
        assert!(sniff(&bytes));
        let back = load(&bytes).unwrap();
        assert_eq!(back.node_count(), d.node_count());
        assert_eq!(back.images["k"].bytes.as_slice(), &[1, 2, 3, 250]);
        assert_eq!(back.node(id).unwrap().path_data(), d.node(id).unwrap().path_data());
    }

    /// A document with one image of `len` bytes that no compression shrinks, saved to a file in a
    /// folder of its own.
    #[cfg(not(target_arch = "wasm32"))]
    fn saved_with_image(len: usize, compress: bool) -> (tempfile::TempDir, std::path::PathBuf, Vec<u8>) {
        let mut d = Document::new(100.0, 100.0);
        let l = d.layers[0].id;
        let mut state = 7u32;
        let image: Vec<u8> = std::iter::repeat_with(|| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state.to_be_bytes()[0]
        })
        .take(len)
        .collect();
        d.images.insert("k".into(), ImageBlob::new("image/png", image.clone()));
        let id = d.alloc_id();
        let im = ImageObject { key: "k".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.vectorcraft");
        std::fs::write(&path, save_with(&d, &SaveOptions { compress, ..Default::default() }).unwrap()).unwrap();
        (dir, path, image)
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_file_on_disk_loads_without_being_held_whole() {
        use vectorcraft_doc::source::OpenFile;
        for compress in [false, true] {
            let (_dir, path, image) = saved_with_image(3 << 20, compress);
            let open = OpenFile::open(&path).unwrap();
            assert_eq!(is_compressed(open.head()), compress);
            let read = load_file_from(Source::File(&open)).unwrap();
            assert!(read.doc.images["k"].bytes.as_slice() == image, "the image, compressed: {compress}");
            assert!(!open.is_held_whole(), "compressed: {compress}");
            let whole = load_file(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&whole.doc).unwrap(), "compressed: {compress}");
        }
    }

    /// The file is changed at the first report of the progress, once its JSON is read and before its
    /// image is.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_file_that_changes_while_it_loads_gives_no_document() {
        use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
        use vectorcraft_doc::source::OpenFile;
        type Change = fn(&std::path::Path);
        let changes: [(&str, Change); 2] = [
            ("cut short", |p| std::fs::File::options().write(true).open(p).unwrap().set_len(1 << 20).unwrap()),
            ("removed", |p| std::fs::remove_file(p).unwrap()),
        ];
        for (what, change) in changes {
            for compress in [false, true] {
                let (_dir, path, _) = saved_with_image(3 << 20, compress);
                let open = OpenFile::open(&path).unwrap();
                let changed = std::cell::Cell::new(false);
                let sink: ProgressSink = std::rc::Rc::new(move |_, _, _| {
                    if !changed.replace(true) {
                        change(&path);
                    }
                });
                let read = scope(&CancelToken::new(), Some(sink), || load_file_from(Source::File(&open)));
                assert!(matches!(read, Err(FormatError::Source(SourceError::Changed))), "{what}, compressed: {compress}");
            }
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_canceled_load_of_a_file_on_disk_says_so() {
        use vectorcraft_doc::cancel::{CancelToken, scope};
        use vectorcraft_doc::source::OpenFile;
        for compress in [false, true] {
            let (_dir, path, _) = saved_with_image(1 << 10, compress);
            let open = OpenFile::open(&path).unwrap();
            let token = CancelToken::new();
            token.cancel();
            let read = scope(&token, None, || load_file_from(Source::File(&open)));
            assert!(matches!(read, Err(FormatError::Source(SourceError::Cancelled))), "compressed: {compress}");
        }
    }

    /// A capped read refuses a compressed file whose images unpack past the cap, before reading
    /// them, and reads the same file under a cap it fits.
    #[test]
    fn a_capped_load_caps_the_data_after_the_json() {
        use std::io::Write as _;
        let mut d = Document::new(100.0, 100.0);
        let l = d.layers[0].id;
        d.images.insert("k".into(), ImageBlob::new("image/png", vec![7; 1 << 16]));
        let img = d.alloc_id();
        let im = ImageObject { key: "k".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        d.insert(Some(l), 0, Node::new(img, NodeKind::Image(Box::new(im)))).unwrap();
        // The file gzipped whole, image and all, so the image unpacks from a few bytes.
        let raw = save_with(&d, &SaveOptions::default()).unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        gz.write_all(&raw).unwrap();
        let bytes = gz.finish().unwrap();
        assert!(is_compressed(&bytes) && bytes.len() < 1 << 12, "{}", bytes.len());
        let json = unpack::Unpacked::new(&bytes).unwrap().json().len();
        assert!(json < 1 << 15, "{json}");
        assert!(matches!(load_file_capped(&bytes, (1 << 16) - 1), Err(FormatError::TooBig)));
        assert_eq!(load_file_capped(&bytes, 3 << 15).unwrap().doc.images["k"].bytes.len(), 1 << 16);
        assert_eq!(load_file(&bytes).unwrap().doc.images["k"].bytes.len(), 1 << 16);
    }

    /// #3587: objects are read within a budget. A compressed file of many small objects stays
    /// small on disk while they take far more memory once read, so past the budget it is refused
    /// with a message naming it, before the rest of the document is read.
    #[test]
    fn a_documents_objects_are_capped() {
        assert_eq!(vectorcraft_doc::node::MAX_READ_NODES, if cfg!(target_arch = "wasm32") { 512 << 10 } else { 4 << 20 });
        let mut d = Document::new(100.0, 100.0);
        let l = d.add_layer(None);
        for i in 0..200 {
            let id = d.alloc_id();
            d.insert(Some(l), i, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
        }
        let n = d.node_count();
        let bytes = save_with(&d, &SaveOptions { compress: true, ..SaveOptions::default() }).unwrap();
        assert!(is_compressed(&bytes));
        assert_eq!(
            load_file_within(&bytes, n, vectorcraft_doc::node::MAX_BUFFERED_VALUES).unwrap().doc.node_count(),
            n,
            "a document of exactly the budget opens"
        );
        let Err(FormatError::NotVectorcraft(why)) = load_file_within(&bytes, n - 1, vectorcraft_doc::node::MAX_BUFFERED_VALUES) else {
            panic!("one object past the budget must be refused")
        };
        assert!(why.contains(&format!("more than {} objects", n - 1)), "{why}");
        assert_eq!(load(&bytes).unwrap().node_count(), n, "the real budget opens ordinary documents");
    }

    #[test]
    fn svg_source_ids_fit_alongside_a_full_node_budget() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.default_layer().unwrap();
        let id = doc.alloc_id();
        let mut path = Node::path(id, shapes::ellipse(Rect::new(0., 0., 10., 10.)), Appearance::default_art());
        path.visible = false;
        doc.insert(Some(layer), 0, path).unwrap();
        doc.retain_svg_source_ids(vec![vectorcraft_doc::SvgSourceId { node: id, base: "shape".into(), id: "shape-2".into() }]);

        let n = doc.node_count();
        let bytes = save_with(&doc, &SaveOptions { compress: true, ..SaveOptions::default() }).unwrap();
        let read = |limit| load_file_within(&bytes, limit, vectorcraft_doc::node::MAX_BUFFERED_VALUES);
        let opened = read(n).unwrap().doc;
        assert!(!opened.node(id).unwrap().visible);
        assert_eq!(opened.svg_source_id(id, "shape"), Some("shape-2"));
        assert!(read(n - 1).is_err(), "the object limit still applies");
    }

    /// The saved ruler guides become objects when read, so each counts against the same budget.
    #[test]
    fn saved_ruler_guides_count_against_the_object_budget() {
        let mut d = Document::new(100.0, 100.0);
        let l = d.add_layer(None);
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
        for i in 0..50 {
            d.add_ruler_guide(&vectorcraft_doc::Guide::new(i % 2 == 0, f64::from(i)));
        }
        let n = d.node_count() + d.ruler_guides().len();
        let bytes = save_with(&d, &SaveOptions { compress: true, ..SaveOptions::default() }).unwrap();
        let opened = load_file_within(&bytes, n, vectorcraft_doc::node::MAX_BUFFERED_VALUES).unwrap().doc;
        assert_eq!(opened.ruler_guides().len(), 50, "a document of exactly the budget opens with its guides");
        let Err(FormatError::NotVectorcraft(why)) = load_file_within(&bytes, n - 1, vectorcraft_doc::node::MAX_BUFFERED_VALUES) else {
            panic!("one guide past the budget must be refused")
        };
        assert!(why.contains(&format!("more than {} objects", n - 1)), "{why}");
    }

    #[test]
    fn saving_past_the_object_or_anchor_budget_writes_nothing() {
        use craft_geom::{Point, Rect, shapes};
        use vectorcraft_doc::{Appearance, Guide, Node, OpacityMask, Symbol};

        let mut doc = Document::new(100.0, 100.0);
        let rect = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let triangle = shapes::polygon(Point::new(5.0, 5.0), 5.0, 3, 0.0);
        let layer = doc.default_layer().unwrap();
        let id = doc.alloc_id();
        let mut path = Node::path(id, rect.clone(), Appearance::default_art());
        let mask = Node::path(doc.alloc_id(), triangle.clone(), Appearance::default_art());
        path.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        doc.insert(Some(layer), 0, path).unwrap();
        let art = Arc::new(Node::path(doc.alloc_id(), triangle.clone(), Appearance::default_art()));
        doc.symbols.push(Symbol { name: "Triangle".into(), art, dynamic: false });
        doc.add_ruler_guide(&Guide::new(true, 20.0));
        let nodes = 5;
        let anchors = rect.anchor_count() + 2 * triangle.anchor_count();
        for compress in [false, true] {
            let options = SaveOptions { compress, ..SaveOptions::default() };
            let mut bytes = Vec::new();
            // One chunk whatever its length, as the web app and a capped save take it.
            let whole = Budget { nodes, anchors, chunk: u64::MAX, ..Budget::default() };
            for past in [Budget { nodes: nodes - 1, ..whole }, Budget { anchors: anchors - 1, ..whole }] {
                assert!(matches!(save_to_within(&doc, &options, Limits::default(), past, &mut bytes), Err(FormatError::TooMuchArt)));
                assert!(bytes.is_empty());
                // The chunks are only known once the document is written.
                let chunked = Budget { chunk: DOCUMENT_CHUNK, ..past };
                assert!(matches!(save_to_within(&doc, &options, Limits::default(), chunked, std::io::sink()), Err(FormatError::TooMuchArt)));
            }
            save_to_within(&doc, &options, Limits::default(), whole, &mut bytes).unwrap();
            assert!(load_file_within(&bytes, nodes, vectorcraft_doc::node::MAX_BUFFERED_VALUES).is_ok());
        }
    }

    /// Masks that objects share, in one another, can make more objects in the file than any memory holds. Every
    /// save refuses such a document before it writes, and a smaller one is saved with a mask for each object.
    #[test]
    fn a_document_whose_shared_masks_make_too_many_objects_is_refused_before_it_is_written() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::shared_mask_art::{nested, rows};
        use vectorcraft_doc::{Appearance, Node, NodeId};

        let square = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let options = SaveOptions { compress: false, ..SaveOptions::default() };
        for row in rows(&mut Document::new(100.0, 100.0), &square) {
            let mut doc = Document::new(100.0, 100.0);
            doc.layers = vec![Arc::new(row.art)];
            let mut bytes = vec![];
            let mut capped = vec![];
            let saves = [
                check_size(&doc),
                save_to(&doc, &options, &mut bytes).map(|_| ()),
                save_to_capped(&doc, &options, MAX_JSON, &mut capped).map(|_| ()),
            ];
            let refused = saves.map(|save| matches!(save, Err(FormatError::TooMuchArt)));
            assert_eq!(refused, [row.shared > 0; 3], "{}", row.name);
            assert_eq!([bytes.is_empty(), capped.is_empty()], [row.shared > 0; 2], "{}", row.name);
        }

        let mut doc = Document::new(100.0, 100.0);
        let art = nested(&mut doc, square, 3);
        doc.insert(doc.default_layer(), 0, art).unwrap();
        check_size(&doc).unwrap();
        let mut bytes = vec![];
        save_to(&doc, &options, &mut bytes).unwrap();
        // The layer, and for each level three objects of its own and the art of its mask twice.
        let objects = 1 + 3 + 2 * (3 + 2 * (3 + 2));
        load_file_within(&bytes, objects, vectorcraft_doc::node::MAX_BUFFERED_VALUES).unwrap();
        assert!(load_file_within(&bytes, objects - 1, vectorcraft_doc::node::MAX_BUFFERED_VALUES).is_err());
    }

    /// A version 1 save makes the whole document in memory, so it refuses one whose art, that of shared masks
    /// counted for each object that has the mask, does not fit in the free memory. Other versions are written
    /// without that, and where the free memory isn't known a small document is saved in every version.
    #[test]
    fn a_version_1_save_needs_free_memory_for_the_art_of_shared_masks() {
        use std::sync::Arc;

        use craft_geom::{Point, Rect, Vec2, shapes};
        use vectorcraft_doc::color::Color;
        use vectorcraft_doc::shared_mask_art::nested;
        use vectorcraft_doc::source::with_free;
        use vectorcraft_doc::{Appearance, CharStyle, GradientMesh, MeshPoint, Node, NodeId, PatternDef, PatternEdit, TextObject};

        let square = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::default());
        let text = TextObject::point(Point::ZERO, &"n".repeat(1000), CharStyle::default());
        let points = (0..4).map(|i| MeshPoint::new(Point::new(f64::from(i % 2), f64::from(i / 2)), Color::BLACK, 1.0, [Vec2::ZERO; 4])).collect();
        let mesh = GradientMesh { rows: 1, cols: 1, points };
        assert_eq!(held_bytes(&serde_json::json!("\\\n\"")), 3, "a character that JSON escapes is one byte in memory");
        let [text_bytes, mesh_bytes] = [serde_json::to_value(&text), serde_json::to_value(&mesh)].map(|v| held_bytes(&v.unwrap()));
        assert!(text_bytes > 1000, "the text counts");
        assert!(mesh_bytes > 4 * V1_OBJECT, "each point of the mesh counts as a map");
        let [text, mesh] = [NodeKind::Text(Box::new(text)), NodeKind::Mesh(mesh)].map(|kind| Node::new(NodeId(900), kind));
        // The bytes that each object needs beside those for an object. It is on a layer, or in the art that the
        // pattern in editing had before.
        let objects = [(square, 4 * V1_ANCHOR), (text, text_bytes), (mesh, mesh_bytes)];
        for ((object, own), before_edit) in objects.into_iter().flat_map(|object| [(object.clone(), false), (object, true)]) {
            let mut doc = Document::new(100.0, 100.0);
            let art = nested(&mut doc, object, 3);
            let layer = doc.default_layer().unwrap();
            if before_edit {
                let original = PatternDef::new("Tile", vec![Arc::new(art)]);
                doc.pattern_edit = Some(PatternEdit { pattern: "Tile".into(), layer, original: Some(original) });
            } else {
                doc.insert(Some(layer), 0, art).unwrap();
            }
            let (objects, _) = doc.native_read_size();
            // Three levels of shared masks give eight ways to the object.
            let enough = objects as u64 * V1_OBJECT + 8 * own;
            for (version, free, saved) in [(1, Some(enough), true), (1, Some(enough - 1), false), (1, None, true), (2, Some(0), true)] {
                let options = SaveOptions { version, ..SaveOptions::default() };
                let mut bytes = vec![];
                let out = with_free(free, None, || save_to(&doc, &options, &mut bytes));
                let what = format!("version {version}, {free:?} bytes free, {own} bytes for the object, before an edit: {before_edit}");
                assert_eq!(out.is_ok(), saved, "{what}");
                assert_eq!(matches!(out, Err(FormatError::TooMuchArt)), bytes.is_empty(), "{what}");
            }
        }
    }

    /// A save for a reader that takes the file as one chunk refuses a document with more objects than that reader
    /// takes before it makes the version 1 form in memory, also where the free memory isn't known.
    #[test]
    fn a_capped_version_1_save_is_refused_before_its_document_is_made_in_memory() {
        use vectorcraft_doc::shared_mask_art::nested;
        use vectorcraft_doc::source::with_free;
        use vectorcraft_doc::{Node, NodeId};

        let mut doc = Document::new(100.0, 100.0);
        let art = nested(&mut doc, Node::group(NodeId(900), vec![]), 3);
        doc.insert(doc.default_layer(), 0, art).unwrap();
        let (objects, _) = doc.native_read_size();
        let options = SaveOptions { version: 1, ..SaveOptions::default() };
        for (nodes, made) in [(objects, true), (objects - 1, false)] {
            let budget = Budget { nodes, chunk: u64::MAX, ..Budget::default() };
            let out = with_free(None, None, || body(&doc, &options, budget));
            assert_eq!(out.as_ref().is_ok_and(|b| b.v1.is_some()), made, "{nodes} objects at most");
            assert_eq!(matches!(out, Err(FormatError::TooMuchArt)), !made, "{nodes} objects at most");
        }
    }

    /// A document of `n` ellipses on one layer.
    #[cfg(not(target_family = "wasm"))]
    fn many_ellipses(n: usize) -> Document {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.default_layer().unwrap();
        for i in 0..n {
            let id = doc.alloc_id();
            let x = i as f64;
            doc.insert(Some(layer), i, Node::path(id, shapes::ellipse(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art())).unwrap();
        }
        doc
    }

    /// Each chunk of a document's JSON may hold the budget's objects, anchors and buffered values, so a
    /// document past one chunk's budget is saved and opens again. Without the memory for the rest, the
    /// error names it; as one chunk, the document is refused both ways.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn each_chunk_of_the_json_may_hold_the_budget() {
        use vectorcraft_doc::source::with_free;
        let doc = many_ellipses(200);
        let (nodes, anchors) = doc.native_read_size();
        let room = SPARE_MEMORY + (64 << 20);
        let anchor_room = SPARE_MEMORY + 2 * (anchors * size_of::<vectorcraft_doc::geom::path::Anchor>()) as u64;
        let cases = [
            (Budget { nodes: nodes.div_ceil(4), ..Budget::default() }, room, SPARE_MEMORY),
            (Budget { anchors: anchors.div_ceil(4), ..Budget::default() }, anchor_room, anchor_room - 1),
        ];
        for compress in [false, true] {
            let options = SaveOptions { compress, ..SaveOptions::default() };
            let json = unpack::Unpacked::new(&save_with(&doc, &options).unwrap()).unwrap().json().len() as u64;
            let quarter = json.div_ceil(4);
            for (one, enough, too_little) in cases {
                let budget = Budget { chunk: quarter, ..one };
                let mut bytes = Vec::new();
                save_to_within(&doc, &options, Limits::default(), budget, &mut bytes).unwrap();
                let read = |budget, free| with_free(Some(free), None, || load_unpacked(unpack::Unpacked::new(&bytes).unwrap(), budget));
                assert_eq!(read(budget, enough).unwrap().doc.native_read_size(), (nodes, anchors));
                assert!(matches!(read(budget, too_little), Err(FormatError::Source(SourceError::Memory))), "no memory for all items");
                let whole = Budget { chunk: json, ..one };
                assert!(matches!(read(whole, room), Err(FormatError::NotVectorcraft(_))));
                assert!(matches!(save_to_within(&doc, &options, Limits::default(), whole, std::io::sink()), Err(FormatError::TooMuchArt)));
            }
        }
    }

    /// Each budget allows the first chunk and counts it toward the items that fit in half the free
    /// memory above the reserve. A read that exceeds the memory allowance reports a memory error.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn what_a_read_may_take_past_its_first_chunk_follows_the_free_memory() {
        let room = |chunks, free| Room::of(100, Chunks::of(chunks, 1), 32, free);
        let of = |r: &Room| (r.most, r.short);
        assert_eq!(of(&room(1, 0)), (100, false));
        assert_eq!(of(&room(3, SPARE_MEMORY)), (100, true));
        assert_eq!(of(&room(3, SPARE_MEMORY + 2 * 32 * 50)), (100, true));
        assert_eq!(of(&room(3, SPARE_MEMORY + 2 * 32 * 300 - 1)), (299, true));
        assert_eq!(of(&room(3, SPARE_MEMORY + 2 * 32 * 300)), (300, false));
        assert_eq!(of(&room(3, SPARE_MEMORY + 2 * 32 * 400)), (300, false));
        let short = room(3, SPARE_MEMORY + 2 * 32 * 150);
        assert_eq!(of(&short), (150, true));
        let message = |max| format!("an object has more than {max} values before its type");
        assert!(short.ran_out("an object has more than 150 values before its type at line 1 column 9", message));
        assert!(!short.ran_out("an object has more than 1500 values before its type", message));
        assert!(!short.ran_out("invalid type: string \"an object has more than 150 values before its type\"", message));
        assert!(!room(1, 0).ran_out("an object has more than 100 values before its type", message));
    }

    #[test]
    fn a_quoted_memory_error_is_invalid_document_data() {
        let mut wire = serde_json::to_value(Document::new(100.0, 100.0)).unwrap();
        let message = SourceError::Memory.to_string();
        wire["layers"][0]["kind"]["type"] = serde_json::json!(message);
        let bytes = serde_json::to_vec(&serde_json::json!({"format": "vectorcraft", "version": VERSION, "document": wire})).unwrap();
        for chunk in [u64::MAX, (bytes.len() as u64).div_ceil(4)] {
            let file = unpack::Unpacked::new(&bytes).unwrap();
            let Err(FormatError::NotVectorcraft(why)) = load_unpacked(file, Budget { chunk, ..Budget::default() }) else {
                panic!("the object type must be refused as invalid document data");
            };
            assert!(why.contains(&message), "{why}");
        }
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn buffered_values_past_the_first_chunk_need_free_memory() {
        use vectorcraft_doc::source::with_free;
        let mut wire = serde_json::to_value(Document::new(100.0, 100.0)).unwrap();
        wire["layers"][0]["kind"]["children"] = serde_json::json!([
            {"id": 90, "kind": {"padding": vec![0; 48], "type": "group", "children": []}},
        ]);
        let bytes = serde_json::to_vec(&serde_json::json!({"format": "vectorcraft", "version": VERSION, "document": wire})).unwrap();
        let chunk = (bytes.len() as u64).div_ceil(4);
        assert_eq!(Chunks::of(bytes.len() as u64, chunk).count(1), 4);
        let budget = Budget { values: 32, chunk, ..Budget::default() };
        let free_for = |values| SPARE_MEMORY + 2 * (values * size_of::<serde_json::Value>()) as u64;
        let read = |budget, free| with_free(Some(free), None, || load_unpacked(unpack::Unpacked::new(&bytes).unwrap(), budget));
        assert!(matches!(read(budget, free_for(40)), Err(FormatError::Source(SourceError::Memory))));
        assert!(read(budget, free_for(128)).is_ok());
        assert!(matches!(read(Budget { chunk: u64::MAX, ..budget }, free_for(128)), Err(FormatError::NotVectorcraft(_))));
    }

    /// A compressed save takes as many chunks as its reader finds in the file, so a document past one
    /// chunk's limit is saved and opens again, and what the reader refuses is not saved.
    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_compressed_save_may_unpack_to_the_limits_for_each_chunk() {
        use vectorcraft_doc::source::with_free;
        let doc = many_ellipses(200);
        let options = SaveOptions { compress: true, ..SaveOptions::default() };
        let bytes = save_with(&doc, &options).unwrap();
        let (len, json) = (bytes.len() as u64, unpack::Unpacked::new(&bytes).unwrap().json().len() as u64);
        let limits = |chunk| Limits { json: json.div_ceil(3), chunk, ..Limits::default() };
        let save = |chunk| save_to_within(&doc, &options, limits(chunk), Budget::default(), std::io::sink());
        let open = |chunk| {
            let source = Source::Borrowed(&bytes);
            with_free(Some(SPARE_MEMORY + (64 << 20)), None, || unpack::Unpacked::of_within(source, limits(chunk)).map(|f| f.json().len() as u64))
        };
        assert_eq!(save(len.div_ceil(3)).unwrap(), Limited::default());
        assert_eq!(open(len.div_ceil(3)).unwrap(), json);
        for one_chunk in [len, u64::MAX] {
            assert!(matches!(save(one_chunk), Err(FormatError::TooBigToCompress(_))));
            assert!(matches!(open(one_chunk), Err(FormatError::TooBig)));
        }
    }

    /// Ruler guide nodes a file holds out of place are put right as it is read: one below a layer's
    /// art moves up to the layer's guides, and one in a group, beside the layers or in a symbol is
    /// removed. Saving again writes no ruler guide node, which builds from before ruler guides
    /// were nodes could not read.
    #[test]
    fn ruler_guide_nodes_out_of_place_in_a_file_are_put_right() {
        let mut d = Document::new(100.0, 100.0);
        let l = d.add_layer(None);
        let (a, b, group) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
        let path = |id| Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        d.insert(Some(l), 0, path(a)).unwrap();
        d.insert(Some(l), usize::MAX, Node::group(group, vec![Arc::new(path(b))])).unwrap();
        let li = d.layers.iter().position(|x| x.id == l).unwrap();
        let mut v: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        let guide = |id: u64| serde_json::json!({"id": id, "kind": {"type": "rulerguide", "vertical": true, "pos": 5.0}});
        let kids = &mut v["document"]["layers"][li]["kind"]["children"];
        kids.as_array_mut().unwrap().insert(0, guide(50));
        kids[2]["kind"]["children"].as_array_mut().unwrap().push(guide(51));
        v["document"]["layers"].as_array_mut().unwrap().push(guide(52));
        let opened = load(&serde_json::to_vec(&v).unwrap()).unwrap();
        let listed: Vec<u64> = opened.ruler_guides().iter().filter_map(|g| g.id).map(|id| id.0).collect();
        assert_eq!(listed, [50]);
        let layer = opened.layers.iter().find(|x| x.id == l).unwrap();
        assert_eq!(layer.children().unwrap().iter().map(|c| c.id.0).collect::<Vec<_>>(), [a.0, group.0, 50], "art first, then the guide");
        assert_eq!(opened.node(group).unwrap().children().unwrap().len(), 1, "the group keeps only its path");
        assert!(opened.layers.iter().all(|x| !x.is_ruler_guide()));
        assert!(!String::from_utf8(save(&opened, false)).unwrap().contains("rulerguide"));

        // A ruler guide in a symbol's art is removed too.
        let mut d = Document::new(100.0, 100.0);
        let sym = d.alloc_id();
        let art = Node::group(sym, vec![Arc::new(path(d.alloc_id()))]);
        d.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(art), dynamic: false });
        let mut v: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        v["document"]["symbols"][0]["art"]["kind"]["children"].as_array_mut().unwrap().push(guide(60));
        let opened = load(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(opened.symbols[0].art.children().unwrap().len(), 1);
        assert!(!opened.symbols[0].art.children().unwrap().iter().any(|c| c.is_ruler_guide()));
    }

    /// #3587: a reordered file (its objects' fields before their `type`, as a JSON tool that
    /// sorts keys writes them) still opens; one whose fields before a `type` hold more values than
    /// the budget, such as a long array of numbers, is refused as they are read.
    #[test]
    fn values_buffered_before_an_objects_type_are_capped() {
        let mut d = Document::new(100.0, 100.0);
        let l = d.add_layer(None);
        let id = d.alloc_id();
        d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art())).unwrap();
        // Through `serde_json::Value`, whose objects sort their keys: `children` before `type`.
        let sorted = serde_json::to_vec(&serde_json::from_slice::<serde_json::Value>(&save(&d, false)).unwrap()).unwrap();
        assert_eq!(load(&sorted).unwrap().node_count(), d.node_count());
        let mut v: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        let zeros = vec![0; 1000];
        v["document"]["layers"][0]["kind"]["children"] = serde_json::json!([{"id": 90, "kind": {"children": zeros, "type": "group"}}]);
        let bomb = serde_json::to_vec(&v).unwrap();
        let Err(FormatError::NotVectorcraft(why)) = load_file_within(&bomb, vectorcraft_doc::node::MAX_READ_NODES, 100) else {
            panic!("past the budget must be refused")
        };
        assert!(why.contains("more than 100 values before its type"), "{why}");
    }

    /// A version 1 document written before VectorCraft 0.21.0 (or by an app the file does not
    /// name) has its Twist angles negated when it opens; one written by 0.21.0 or later, and a
    /// later document, keep them. Each opens as the current version. A save for an older file
    /// version negates them back.
    #[test]
    fn twist_angles_follow_the_document_version_and_generator() {
        use vectorcraft_doc::Effect;
        let mut d = Document::new(100.0, 100.0);
        let l = d.layers[0].id;
        let id = d.alloc_id();
        let mut a = Appearance::default_art();
        a.effects.push(Effect { id: "distort.twist".into(), params: serde_json::json!({"angle": 30.0}), visible: true });
        d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0)), a)).unwrap();
        let angle = |d: &Document| d.node(id).and_then(|n| n.appearance.effects[0].params["angle"].as_f64());
        let now = vectorcraft_doc::FORMAT_VERSION;
        let current = save(&d, false);
        let back = load(&current).unwrap();
        assert_eq!((back.version, angle(&back)), (now, Some(30.0)), "a current document is read as saved");
        let mut v2: serde_json::Value = serde_json::from_slice(&current).unwrap();
        v2["document"]["version"] = 2.into();
        let back = load(&serde_json::to_vec(&v2).unwrap()).unwrap();
        assert_eq!((back.version, angle(&back)), (now, Some(30.0)), "a version 2 document keeps its angles");
        let opened = |generator: Option<&str>| {
            let mut v: serde_json::Value = serde_json::from_slice(&current).unwrap();
            v["document"]["version"] = 1.into();
            match generator {
                Some(g) => v["generator"] = g.into(),
                None => {
                    v.as_object_mut().unwrap().remove("generator");
                }
            }
            let d = load(&serde_json::to_vec(&v).unwrap()).unwrap();
            (d.version, angle(&d))
        };
        for g in [Some("VectorCraft 0.20.0"), Some("VectorCraft 0.9.12"), Some("DrawCraft 0.1.0"), Some("VectorCraft"), None] {
            assert_eq!(opened(g), (now, Some(-30.0)), "{g:?}");
        }
        for g in ["VectorCraft 0.21.0", "VectorCraft 0.21.3", "VectorCraft 1.0.0"] {
            assert_eq!(opened(Some(g)), (now, Some(30.0)), "{g}");
        }
        // A file may repeat `generator`: the first one names the app.
        let mut v: serde_json::Value = serde_json::from_slice(&current).unwrap();
        v["document"]["version"] = 1.into();
        v["generator"] = "VectorCraft 0.21.0".into();
        let text = serde_json::to_string(&v).unwrap();
        let first = r#""generator":"VectorCraft 0.21.0""#;
        let twice = text.replacen(first, &format!(r#"{first},"generator":"DrawCraft 0.1.0""#), 1);
        assert_ne!(twice, text);
        assert_eq!(angle(&load(twice.as_bytes()).unwrap()), Some(30.0));
        v["generator"] = "VectorCraft 0.20.0".into();
        let old = load(&serde_json::to_vec(&v).unwrap()).unwrap();
        let again = load(&save(&old, false)).unwrap();
        assert_eq!((again.version, angle(&again)), (now, Some(-30.0)), "saved again, it is the current version");
        // Saved for an older file version (apps before 0.21.0): version 1 with the angle negated
        // back, whatever the generator, and it reopens as it was. Version 4 (a version 3 document)
        // and later keep it.
        for version in MIN_VERSION..=VERSION {
            let bytes = save_with(&d, &SaveOptions { version, ..SaveOptions::default() }).unwrap();
            let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let (document, saved) = match version {
                ..4 => (1, r#""angle":-30.0"#),
                4 | 5 => (3, r#""angle":30.0"#),
                _ => (now, r#""angle":30.0"#),
            };
            assert_eq!(v["document"]["version"], document, "file version {version}");
            assert!(String::from_utf8_lossy(&bytes).contains(saved), "file version {version}");
            let back = load(&bytes).unwrap();
            assert_eq!((back.version, angle(&back)), (now, Some(30.0)), "file version {version}");
        }
        // A version 4 file from 0.21.0 or later turned its version 1 document's angles already.
        let mut v4: serde_json::Value = serde_json::from_slice(&current).unwrap();
        (v4["version"], v4["document"]["version"], v4["generator"]) = (4.into(), 1.into(), "VectorCraft 0.25.2".into());
        assert_eq!(angle(&load(&serde_json::to_vec(&v4).unwrap()).unwrap()), Some(30.0));
    }

    #[test]
    fn rejects_foreign_and_future() {
        assert!(load(b"{}").is_err());
        let d = Document::new(1.0, 1.0);
        let mut v: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
        v["version"] = 99.into();
        assert!(matches!(load(&serde_json::to_vec(&v).unwrap()), Err(FormatError::TooNew(99))));
    }

    /// A standard canvas is saved as version 5, which VectorCraft 0.25.3 to 0.27 read, and a
    /// version 6 file reads, in each form a reader takes, with every version newer than 6 refused.
    #[test]
    fn standard_files_are_version_5_and_version_6_files_read() {
        let d = Document::new(10.0, 10.0);
        let pretty = save_file(&d);
        let compact = save(&d, false);
        let compressed = save_with(&d, &SaveOptions { compress: true, ..SaveOptions::for_doc(&d) }).unwrap();
        for bytes in [&pretty, &compact, &compressed] {
            assert_eq!(load_info(bytes).unwrap().1.version, 5);
        }
        assert_eq!(load_info(&save_with(&d, &SaveOptions { version: 6, ..SaveOptions::default() }).unwrap()).unwrap().1.version, 6);
        let next = VERSION + 1;
        let too_new = |found: Option<FormatError>| matches!(found, Some(FormatError::TooNew(version)) if version == next);
        let refused = save_with(&d, &SaveOptions { version: next, ..SaveOptions::default() });
        assert!(matches!(refused, Err(FormatError::BadVersion(version)) if version == next));

        let mut v: serde_json::Value = serde_json::from_slice(&compact).unwrap();
        let array = |version: u32| serde_json::to_vec(&serde_json::json!(["vectorcraft", version, v["document"]])).unwrap();
        assert!(load(&array(5)).is_ok());
        assert!(too_new(load(&array(next)).err()));
        let infinite_array = array(6);
        v["version"] = 6.into();
        let infinite = serde_json::to_vec(&v).unwrap();
        // A saved PDF preference that isn't a boolean is read in a second pass.
        v["pdfCompatible"] = "yes".into();
        let second_pass = serde_json::to_vec(&v).unwrap();
        for bytes in [&infinite, &infinite_array, &second_pass] {
            assert_eq!(load_info(bytes).unwrap().1.version, 6);
            assert!(preview_checked(bytes).is_ok());
        }
        v["version"] = next.into();
        let newer = serde_json::to_vec(&v).unwrap();
        assert!(too_new(load(&newer).err()));
        assert!(too_new(preview_checked(&newer).err()));
    }

    #[test]
    fn base64() {
        for s in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            assert_eq!(base64_decode(&base64_encode(s)).unwrap(), s);
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn base64_rejects_misplaced_padding() {
        for s in ["====", "A===", "AA=A", "=AAA", "QQ==QUJD", "QUI=QUJD"] {
            assert_eq!(base64_decode(s), None, "{s}");
        }
        assert_eq!(base64_decode("QQ=="), Some(vec![0x41]));
        assert_eq!(base64_decode("QUI="), Some(vec![0x41, 0x42]));
        assert_eq!(base64_decode("QUJD"), Some(vec![0x41, 0x42, 0x43]));
    }

    /// A layer clipping by a path beyond the canvas is emptied on open and stops clipping, also
    /// when the file puts a ruler guide before the clipping path: no other object becomes it.
    #[test]
    fn a_guide_before_a_clipping_path_beyond_the_canvas_does_not_change_the_clipping_path() {
        let opened = |guide_first: bool| {
            let mut d = Document::new(100.0, 100.0);
            let rect = |d: &mut Document, y: f64| {
                Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, y, 10.0, y + 10.0)), Appearance::default_art()))
            };
            let (far, near) = (rect(&mut d, 1e17), rect(&mut d, 0.0));
            if let NodeKind::Layer { children, clip, .. } = &mut Arc::make_mut(&mut d.layers[0]).kind {
                *children = vec![far, near];
                *clip = true;
            }
            // Saving writes ruler guides to the saved list: the guide node is put in the file.
            let mut v: serde_json::Value = serde_json::from_slice(&save(&d, false)).unwrap();
            let guide = serde_json::json!({"id": 50, "kind": {"type": "rulerguide", "vertical": true, "pos": 5.0}});
            let kids = v["document"]["layers"][0]["kind"]["children"].as_array_mut().unwrap();
            if guide_first {
                kids.insert(0, guide)
            } else {
                kids.push(guide)
            }
            let d = load(&serde_json::to_vec(&v).unwrap()).unwrap();
            let NodeKind::Layer { children, clip, .. } = &d.layers[0].kind else { panic!("a layer") };
            (*clip, children.iter().map(|c| c.is_ruler_guide()).collect::<Vec<_>>())
        };
        assert_eq!(opened(false), (false, vec![true]), "the clipping path and what it clipped go; the guide stays");
        assert_eq!(opened(true), opened(false));
    }
}
