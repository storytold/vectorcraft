//! Placed documents: another VectorCraft file, a page of a PDF or `.ai` file, or an EPS file,
//! placed linked ([`PlacedDocument`]).
//!
//! The object keeps the link to the file and the file's bytes, stored like image data in
//! [`Document::images`] (with a small preview a save writes instead, as for linked images), so the
//! document shows correctly without the file. The art it shows is read from those bytes and never
//! joins the object tree, so editing can't reach it: it is locked by design. Drawing and exporting
//! expand it like a live object ([`crate::live::expanded`]).
//!
//! The file is read by the engine's loader (native documents, PDF and `.ai` pages, EPS files),
//! which lives above this crate and registers itself ([`set_loader`]); the art read is kept in a
//! small cache by content. Before exporting,
//! every exporter calls [`Document::with_placed_art`], which adds the resources the art uses
//! (images, symbols, patterns) under names of their own ([`RESOURCE_PREFIX`]) to a temporary copy
//! of the document, so they never meet the user's or show in panels. Placed documents inside a
//! placed document are read the same way, up to [`MAX_DEPTH`] deep (documents that place each
//! other stop there, showing their previews).

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use craft_geom::{Affine, PathData, Rect, SubPath};
use serde::{Deserialize, Serialize};

use vectorcraft_color::{Color, Paint};

use crate::{Appearance, AppearanceItem, Document, ImageBlob, ImageObject, LinkInfo, Node, NodeKind, PatternDef, PlacementOptions, Symbol};

/// A placed document: an artboard of another VectorCraft file, a page of a PDF or `.ai` file, or
/// an EPS file's art, shown as one locked object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlacedDocument {
    /// The file (its `page` is the artboard or page shown, 1-based).
    pub link: LinkInfo,
    /// Key into [`Document::images`]: the file's bytes (see [`key_for`]).
    pub key: String,
    /// The art's bounds rather than the artboard (File › Place's `crop: "bounding"`).
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub bounding: bool,
    /// The box of a PDF or `.ai` page shown when not `bounding` (File › Place's `crop`); a
    /// VectorCraft document shows its artboard whatever this says.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub page_box: PageBox,
    /// The artboard's size (or the art's) at 100% (pt).
    pub width: f64,
    pub height: f64,
    /// Maps the box (0..width, 0..height) into the document.
    pub xf: Affine,
    /// Links panel → Placement Options: how the file read again takes this object's place.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub placement: PlacementOptions,
}

/// The box of a PDF page a placed PDF or `.ai` file shows (File › Place's `crop`, other than
/// `bounding`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageBox {
    /// The visible page area.
    #[default]
    Crop,
    Art,
    Trim,
    Bleed,
    Media,
}

impl PageBox {
    /// The `crop` param value.
    pub fn id(self) -> &'static str {
        match self {
            PageBox::Crop => "crop",
            PageBox::Art => "art",
            PageBox::Trim => "trim",
            PageBox::Bleed => "bleed",
            PageBox::Media => "media",
        }
    }
}

/// The images key of a file's bytes (`hash`, [`crate::links::hash_bytes`]) placed showing
/// artboard or page `page` (`bounding`: its art's bounds; else the page's box `page_box`):
/// objects showing the same thing share a blob and its preview.
pub fn key_for(hash: &str, page: u32, bounding: bool, page_box: PageBox) -> String {
    let shown = match (bounding, page_box) {
        (true, _) => "b",
        (false, PageBox::Crop) => "",
        (false, b) => b.id(),
    };
    format!("{hash}-{page}{shown}")
}

impl PlacedDocument {
    /// The artboard shown (1-based).
    pub fn page(&self) -> u32 {
        self.link.page.unwrap_or(1)
    }

    /// The box at 100%.
    pub fn natural(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, self.height)
    }

    /// The four corners of the box in the document.
    pub fn corners(&self) -> [craft_geom::Point; 4] {
        let r = self.natural();
        [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|(x, y)| self.xf * craft_geom::Point::new(x, y))
    }

    /// The box in the document (axis-aligned).
    pub fn bounds(&self) -> Rect {
        self.xf.transform_rect_bbox(self.natural())
    }

    /// The transform from the file's coordinates (its artboard or art bounds `frame`) to the
    /// document; `None` when either size is empty.
    pub fn art_xf(&self, frame: Rect) -> Option<Affine> {
        let ok = self.width > 0.0 && self.height > 0.0 && frame.width() > 0.0 && frame.height() > 0.0;
        ok.then(|| {
            self.xf * Affine::scale_non_uniform(self.width / frame.width(), self.height / frame.height()) * Affine::translate((-frame.x0, -frame.y0))
        })
    }

    /// The art the object shows, as plain objects with `n`'s id: one group, its resources named
    /// as [`Document::with_placed_art`] adds them (nothing until that has read it). While
    /// [`Crossed`] is on for this thread, its box crossed from corner to corner instead
    /// ([`Self::crossed_art`]).
    pub fn art(&self, n: &Node) -> Vec<Node> {
        if crossed() {
            return vec![self.crossed_art(n)];
        }
        let prefix = prefix(&self.key);
        read_cached(self).and_then(|e| self.art_node(n, &e, &prefix)).into_iter().collect()
    }

    /// The object's box crossed from corner to corner, as one group with `n`'s id: a path of the
    /// box's outline and its two diagonals with a black 1 pt stroke. Outline mode without Document
    /// Setup → Show Images in Outline Mode shows the object so, and its effects reshape this art.
    pub fn crossed_art(&self, n: &Node) -> Node {
        let q = self.corners();
        let path = PathData::new(vec![SubPath::polyline(&q, true), SubPath::polyline(&[q[0], q[2]], false), SubPath::polyline(&[q[1], q[3]], false)]);
        let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        Node::group(n.id, vec![Arc::new(Node::path(art_id(), path, stroke))])
    }

    /// Read `e`'s art placed as this object `n` shows it (`n`'s id), its resources renamed with
    /// `prefix`.
    fn art_node(&self, n: &Node, e: &ReadDocument, prefix: &str) -> Option<Node> {
        let m = self.art_xf(e.frame)?;
        let mut g = (*e.art).clone();
        rename(&mut g, prefix);
        g.transform(m, true);
        each_mut(&mut g, &mut |c| crate::pattern::transform_pattern_paints(c, m));
        g.id = n.id;
        Some(g)
    }

    /// An image object showing preview `bytes` (stored under this object's key) in this object's
    /// box: what it shows and outputs as when the file can't be read.
    pub fn preview_image(&self, bytes: &[u8]) -> Option<ImageObject> {
        let (w, h) = image_size(bytes).filter(|(w, h)| *w > 0 && *h > 0)?;
        let px = Affine::scale_non_uniform(self.width / w as f64, self.height / h as f64);
        Some(ImageObject { key: self.key.clone(), width: w, height: h, xf: self.xf * px, link: None, placement: Default::default(), pixels: None })
    }
}

/// The names the resources of the art stored under `key` take in a prepared document.
fn prefix(key: &str) -> String {
    format!("{RESOURCE_PREFIX}{key}/")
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

/// The roots of `d`'s art: layers, symbol definitions, pattern swatches and
/// [`Document::mounted_art`].
fn roots(d: &Document) -> impl Iterator<Item = &Arc<Node>> {
    d.layers
        .iter()
        .chain(d.symbols.iter().map(|s| &s.art))
        .chain(d.graph_designs.iter().map(|g| &g.art))
        .chain(d.patterns.iter().flat_map(|p| &p.art))
        .chain(d.mounted_art.iter().map(|(n, _)| n))
}

fn roots_mut(d: &mut Document) -> impl Iterator<Item = &mut Arc<Node>> {
    d.layers
        .iter_mut()
        .chain(d.symbols.iter_mut().map(|s| &mut s.art))
        .chain(d.graph_designs.iter_mut().map(|g| &mut g.art))
        .chain(d.patterns.iter_mut().flat_map(|p| &mut p.art))
        .chain(d.mounted_art.iter_mut().map(|(n, _)| n))
}

impl Document {
    /// Visit every placed document: in the layers, then in symbol definitions and pattern
    /// swatches, opacity-mask art included.
    pub fn visit_placed<'a>(&'a self, mut f: impl FnMut(&'a Node, &'a PlacedDocument)) {
        for root in roots(self) {
            walk_all(root, &mut |n| {
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    f(n, p);
                }
            });
        }
    }

    /// Does the document hold a placed document anywhere?
    pub fn has_placed(&self) -> bool {
        let mut any = false;
        self.visit_placed(|_, _| any = true);
        any
    }

    /// Every placed document (those in the art they show too) replaced by a plain group of that
    /// art, for apps that don't know them: call it on [`Self::with_placed_art`]'s copy. Only the
    /// subtrees holding one are copied.
    pub fn placed_as_groups(&mut self) {
        fn holds(n: &Node) -> bool {
            let mut hit = false;
            walk_all(n, &mut |c| hit |= matches!(c.kind, NodeKind::PlacedDocument(_)));
            hit
        }
        fn update(n: &mut Arc<Node>) {
            if !holds(n) {
                return;
            }
            if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                let mut g = crate::live::expanded_group(n, None);
                g.appearance = n.appearance.clone();
                *n = Arc::new(g);
            }
            // The art shown may hold placed documents too.
            let n = Arc::make_mut(n);
            if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
                update(&mut m.art);
            }
            for c in n.children_mut().into_iter().flatten() {
                update(c);
            }
        }
        for root in roots_mut(self) {
            update(root);
        }
    }

    /// Placed documents whose key is in `keys` replaced by images of their previews (for output
    /// when their files can't be read).
    pub fn placed_as_previews(&mut self, keys: &BTreeSet<String>) {
        fn update(n: &mut Arc<Node>, keys: &BTreeSet<String>, images: &std::collections::BTreeMap<String, ImageBlob>) {
            let mut hit = false;
            walk_all(n, &mut |c| hit |= matches!(&c.kind, NodeKind::PlacedDocument(p) if keys.contains(&p.key)));
            if !hit {
                return;
            }
            let n = Arc::make_mut(n);
            if let NodeKind::PlacedDocument(p) = &n.kind
                && keys.contains(&p.key)
            {
                if let Some(im) = images.get(&p.key).and_then(|b| p.preview_image(&b.bytes)) {
                    n.kind = NodeKind::Image(Box::new(im));
                }
                return;
            }
            if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
                update(&mut m.art, keys, images);
            }
            for c in n.children_mut().into_iter().flatten() {
                update(c, keys, images);
            }
        }
        let images = self.images.clone();
        for root in roots_mut(self) {
            update(root, keys, &images);
        }
        self.placed_preview_keys.extend(keys.iter().cloned());
    }

    /// Is this image a placed document's saved preview in the prepared output?
    pub fn is_placed_preview(&self, key: &str) -> bool {
        self.placed_preview_keys.contains(key)
    }

    /// Remember which saved previews remain after the output path stopped searching for sources.
    pub fn mark_placed_preview_read_limit(&mut self, keys: BTreeSet<String>) {
        self.placed_preview_read_limit.extend(keys);
    }

    /// Did the source search for this preview stop before it checked every candidate?
    pub fn placed_preview_hit_read_limit(&self, key: &str) -> bool {
        self.placed_preview_read_limit.contains(key)
    }

    /// Remember the linked raster previews whose output search ran out of enclosing copies.
    pub fn mark_image_preview_read_limit(&mut self, keys: &BTreeSet<String>) {
        self.image_preview_read_limit.extend(keys.iter().cloned());
    }

    /// Did the search stop before trying all enclosing copies for the linked raster preview?
    pub fn image_preview_hit_read_limit(&self, key: &str) -> bool {
        self.image_preview_read_limit.contains(key)
    }
}

// ---------- previews and the files' bytes ----------

/// A placed document's preview: this many pixels per point of its box…
pub const PREVIEW_PX_PER_PT: f64 = 1.0;
/// …and at most this many on its longer side.
pub const PREVIEW_MAX: u32 = 1024;
/// How deep placed documents inside placed documents are read; deeper ones show their previews.
pub const MAX_DEPTH: usize = 8;

/// Reads `p`'s file again (`None`: not found, or changed since it was read). The engine registers
/// one with [`set_file_reader`].
pub type FileReader = fn(&PlacedDocument) -> Option<Vec<u8>>;

static FILE_READER: OnceLock<FileReader> = OnceLock::new();

/// Register how files are read again (the first registration stays).
pub fn set_file_reader(f: FileReader) {
    // Already set: the same engine, registered by another session.
    let _ = FILE_READER.set(f);
}

/// Whether the caller may read the file at a path (`true`: it may). The engine registers one with
/// [`set_read_check`]: the cache below is shared by every caller, and a cached file is handed out
/// only to a caller that may read the file it came from.
pub type ReadCheck = fn(&str) -> bool;

static READ_CHECK: OnceLock<ReadCheck> = OnceLock::new();

/// Register how a caller's right to read a file is checked (the first registration stays).
pub fn set_read_check(f: ReadCheck) {
    let _ = READ_CHECK.set(f);
}

/// The most bytes of files read again kept.
const FULL_BYTES: usize = 512 << 20;

/// Files read again, by key, with the path each was read from, the most recently read last.
type FullFiles = Vec<(String, String, Arc<Vec<u8>>)>;

static FULL: Mutex<FullFiles> = Mutex::new(Vec::new());

fn full() -> MutexGuard<'static, FullFiles> {
    // Entries are only pushed and removed: a panic while held leaves it whole.
    FULL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The file's bytes when they are at hand: stored (`blob` isn't just the preview) or read again
/// already. Never reads it.
pub fn full_bytes_cached(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<Vec<u8>>> {
    if !blob.is_proxy() {
        return Some(blob.bytes.clone());
    }
    let allowed = |path: &str| READ_CHECK.get().is_none_or(|ok| ok(path));
    // Copy the candidates, newest first, so the filesystem checks run without the lock.
    let candidates: Vec<(String, Arc<Vec<u8>>)> =
        full().iter().rev().filter(|(k, _, _)| *k == p.key).map(|(_, path, b)| (path.clone(), b.clone())).collect();
    candidates.into_iter().find(|(path, _)| allowed(path)).map(|(_, b)| b)
}

/// The file's bytes: stored, read again already, or read again now ([`set_file_reader`]). `None`
/// when only the preview can be had.
pub fn full_bytes(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<Vec<u8>>> {
    if let Some(b) = full_bytes_cached(p, blob) {
        return Some(b);
    }
    let b = Arc::new(FILE_READER.get()?(p)?);
    let mut c = full();
    c.push((p.key.clone(), p.link.path.clone(), b.clone()));
    let mut total: usize = c.iter().map(|(_, _, b)| b.len()).sum();
    while total > FULL_BYTES && c.len() > 1 {
        total = total.saturating_sub(c.remove(0).2.len());
    }
    Some(b)
}

/// The size in pixels of image bytes `bytes` (a preview), read from its header.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

// ---------- reading files ----------

/// The prefix of the names the resources of placed documents' art take in a prepared document:
/// `placed:<key>/<name>`.
pub const RESOURCE_PREFIX: &str = "placed:";

/// Reads a placed document's file (its bytes) into what it shows: a document holding the
/// resources (no layers), the art as one group in the file's coordinates, and the frame shown
/// (the artboard, or the art's bounds). The native format lives above this crate, so the engine
/// registers one with [`set_loader`].
pub type Loader = fn(&PlacedDocument, &[u8]) -> Option<(Document, Node, Rect)>;

static LOADER: OnceLock<Loader> = OnceLock::new();

std::thread_local! {
    /// Open checks use previews rather than loading placed documents for drawing.
    static PREVIEWS_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Restores whether only previews are used when an open check ends, including on unwind.
struct PreviewsOnly(bool);

impl Drop for PreviewsOnly {
    fn drop(&mut self) {
        PREVIEWS_ONLY.with(|p| p.set(self.0));
    }
}

/// Run an open check using placed documents' previews instead of loading their art on this
/// thread. Nested checks keep the scope active until the outer check ends. This prevents an
/// open check and drawing from recursively loading each other's nested files.
pub fn with_previews<T>(check: impl FnOnce() -> T) -> T {
    let _scope = PreviewsOnly(PREVIEWS_ONLY.with(|p| p.replace(true)));
    check()
}

/// Register how files are read (the first registration stays).
pub fn set_loader(l: Loader) {
    // Already set: the same loader, registered by another session.
    let _ = LOADER.set(l);
}

/// The most files kept read whatever their size.
const CACHE_SIZE: usize = 64;
/// Past [`CACHE_SIZE`], the most bytes of files kept read (their own sizes, standing for what
/// reading them holds).
const CACHE_BYTES: usize = 256 << 20;

/// A placed document's file read: the art it shows, ready to draw with its own resources.
#[derive(Debug, PartialEq)]
pub struct ReadDocument {
    key: String,
    /// Read from the preview, not the file.
    preview: bool,
    /// The bytes read (what tells a cached read is still the one shown).
    bytes: Arc<Vec<u8>>,
    /// The artboard (or art bounds) shown: what the object's box shows.
    pub frame: Rect,
    /// The art as one group, in the file's coordinates. Its images, symbols and patterns are
    /// `doc`'s, under their own names.
    pub art: Arc<Node>,
    /// The file's resources and setup (no layers: the art is `art`).
    pub doc: Arc<Document>,
}

type PreparedReads = Arc<BTreeMap<String, Arc<ReadDocument>>>;

struct PreparedScopeReads {
    verified: PreparedReads,
    /// The reads whose resources were mounted for the current vector output.
    collected: Option<BTreeMap<String, Arc<ReadDocument>>>,
}

thread_local! {
    static PREPARED: RefCell<Option<PreparedScopeReads>> = const { RefCell::new(None) };
}

/// Makes one output document's verified reads available to drawing code that only has the
/// placed object. Nested outputs restore their caller's reads.
#[must_use]
pub struct PlacedReadScope(Option<PreparedScopeReads>, std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for PlacedReadScope {
    fn drop(&mut self) {
        PREPARED.with(|reads| reads.replace(std::mem::take(&mut self.0)));
    }
}

impl Document {
    /// Keep this read with the output document. Its source bytes and resolved child art stay
    /// together even when another instance of the same file is read elsewhere.
    pub fn keep_placed_read(&mut self, p: &PlacedDocument, bytes: Arc<Vec<u8>>, (doc, art, frame): (Document, Node, Rect)) {
        let read = ReadDocument { key: p.key.clone(), preview: false, bytes, frame, art: Arc::new(art), doc: Arc::new(doc) };
        Arc::make_mut(&mut self.prepared_placed).insert(p.key.clone(), Arc::new(read));
    }

    /// Make this output document's verified reads available while measuring and drawing it.
    pub fn use_prepared_placed_reads(&self) -> PlacedReadScope {
        let prepared = PreparedScopeReads { verified: self.prepared_placed.clone(), collected: None };
        PlacedReadScope(PREPARED.with(|reads| reads.replace(Some(prepared))), std::marker::PhantomData)
    }
}

fn prepared_read(p: &PlacedDocument, bytes: Option<&Arc<Vec<u8>>>) -> Option<Arc<ReadDocument>> {
    PREPARED.with_borrow(|reads| {
        prepared_entry(&reads.as_ref()?.verified, &p.key, MAX_DEPTH).filter(|e| bytes.is_none_or(|b| Arc::ptr_eq(b, &e.bytes))).cloned()
    })
}

/// Vector output adds a resource prefix for each parent placement. Follow those prefixes back
/// to the prepared child in its own source document.
fn prepared_entry<'a>(reads: &'a PreparedReads, key: &str, depth: usize) -> Option<&'a Arc<ReadDocument>> {
    if let Some(read) = reads.get(key) {
        return Some(read);
    }
    let (parent, local) = key.rsplit_once('/')?;
    let parent = prepared_entry(reads, parent.strip_prefix(RESOURCE_PREFIX)?, depth.checked_sub(1)?)?;
    parent.doc.prepared_placed.get(local)
}

struct Entry {
    e: Arc<ReadDocument>,
    used: u64,
}

#[derive(Default)]
struct Cache {
    entries: std::collections::HashMap<(String, bool), Entry>,
    clock: u64,
}

static CACHE: std::sync::LazyLock<Mutex<Cache>> = std::sync::LazyLock::new(Default::default);

/// How many times a read has been kept in the cache or let go from it ([`reads_revision`]).
static READS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A number that changes whenever a file or preview read is kept in the cache or let go from it,
/// so that [`read_cached`] and [`PlacedDocument::art`] can give art they did not give before: what
/// is measured from placed documents' art is measured again once it changes.
pub fn reads_revision() -> u64 {
    READS.load(std::sync::atomic::Ordering::Relaxed)
}

fn cache() -> MutexGuard<'static, Cache> {
    // A panic while the cache was held leaves it whole (entries are only inserted and removed).
    CACHE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Cache {
    /// The read of `key` (its preview's when `preview`; made from `bytes` when given), marked used.
    fn get(&mut self, key: &str, preview: bool, bytes: Option<&Arc<Vec<u8>>>) -> Option<Arc<ReadDocument>> {
        self.clock += 1;
        let clock = self.clock;
        let e = self.entries.get_mut(&(key.to_string(), preview))?;
        if bytes.is_some_and(|b| !Arc::ptr_eq(&e.e.bytes, b)) {
            return None;
        }
        e.used = clock;
        Some(e.e.clone())
    }

    fn insert(&mut self, e: Arc<ReadDocument>) {
        READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.clock += 1;
        self.entries.insert((e.key.clone(), e.preview), Entry { e, used: self.clock });
        // The least recently used go while over both limits.
        let mut total: usize = self.entries.values().map(|x| x.e.bytes.len()).sum();
        while self.entries.len() > CACHE_SIZE && total > CACHE_BYTES {
            let Some(k) = self.entries.iter().min_by_key(|(_, x)| x.used).map(|(k, _)| k.clone()) else { break };
            if let Some(x) = self.entries.remove(&k) {
                total = total.saturating_sub(x.e.bytes.len());
            }
        }
    }

    /// Let go of the read of `key` (its preview's when `preview`).
    fn remove(&mut self, key: &str, preview: bool) {
        if self.entries.remove(&(key.to_string(), preview)).is_some() {
            READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// `p`'s file (`bytes`) read, from the cache when it was read already: what the renderer draws a
/// placed document from. `None` when it can't be read, no loader is registered, or an open check
/// uses [`with_previews`].
pub fn read(p: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<Arc<ReadDocument>> {
    if PREVIEWS_ONLY.with(std::cell::Cell::get) {
        return None;
    }
    if let Some(e) = prepared_read(p, Some(bytes)).or_else(|| cache().get(&p.key, false, Some(bytes))) {
        return Some(e);
    }
    let loader = LOADER.get()?;
    let (doc, art, frame) = loader(p, bytes)?;
    let e = Arc::new(ReadDocument { key: p.key.clone(), preview: false, bytes: bytes.clone(), frame, art: Arc::new(art), doc: Arc::new(doc) });
    let mut cache = cache();
    crate::cancel::check().ok()?;
    cache.insert(e.clone());
    Some(e)
}

/// Read the saved preview, whether its bytes are stored directly or beside the full file.
pub fn read_saved_preview(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<ReadDocument>> {
    let preview = if blob.is_proxy() { &blob.bytes } else { blob.proxy.as_ref()? };
    read_preview(p, preview)
}

/// `p`'s preview (`bytes`) read as art: one image filling the box.
fn read_preview(p: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<Arc<ReadDocument>> {
    if let Some(e) = cache().get(&p.key, true, Some(bytes)) {
        return Some(e);
    }
    let (w, h) = image_size(bytes).filter(|(w, h)| *w > 0 && *h > 0)?;
    let frame = p.natural();
    let mut doc = Document::new(frame.width().max(1.0), frame.height().max(1.0));
    doc.layers.clear();
    doc.swatches.clear();
    let mime = if bytes.starts_with(&[0xff, 0xd8]) { "image/jpeg" } else { "image/png" };
    doc.images.insert("preview".into(), ImageBlob { mime: mime.into(), bytes: bytes.clone(), proxy: None, file_font: Default::default() });
    doc.placed_preview_keys.insert("preview".into());
    let xf = Affine::scale_non_uniform(frame.width() / w as f64, frame.height() / h as f64);
    let im = ImageObject { key: "preview".into(), width: w, height: h, xf, link: None, placement: Default::default(), pixels: None };
    let art = Node::new(art_id(), NodeKind::Group { children: vec![Arc::new(Node::new(art_id(), NodeKind::Image(Box::new(im))))], clip: false });
    let e = Arc::new(ReadDocument { key: p.key.clone(), preview: true, bytes: bytes.clone(), frame, art: Arc::new(art), doc: Arc::new(doc) });
    let mut cache = cache();
    crate::cancel::check().ok()?;
    cache.insert(e.clone());
    Some(e)
}

thread_local! {
    /// Whether [`PlacedDocument::art`] gives the crossed box on this thread ([`Crossed`]).
    static CROSSED: Cell<bool> = const { Cell::new(false) };
}

/// While alive, [`PlacedDocument::art`] on this thread gives each placed document's box crossed
/// from corner to corner ([`PlacedDocument::crossed_art`]) when it was made with `true`, and the
/// file's art when made with `false`; once dropped, the setting before it applies again. A
/// renderer holds one while it draws or measures Outline mode without Document Setup → Show Images
/// in Outline Mode, so that effects and live objects make their art from the crossed box.
#[must_use]
pub struct Crossed(bool);

impl Crossed {
    pub fn set(on: bool) -> Self {
        Self(CROSSED.with(|c| c.replace(on)))
    }
}

impl Drop for Crossed {
    fn drop(&mut self) {
        CROSSED.with(|c| c.set(self.0));
    }
}

/// Whether [`PlacedDocument::art`] gives the crossed box on this thread ([`Crossed`]).
pub fn crossed() -> bool {
    CROSSED.with(Cell::get)
}

/// `p`'s file as read already (else its preview's), without reading it.
pub fn read_cached(p: &PlacedDocument) -> Option<Arc<ReadDocument>> {
    // Vector output can only expand art whose resources its collection pass mounted.
    if let Some(read) = PREPARED.with_borrow(|reads| {
        let collected = reads.as_ref()?.collected.as_ref()?;
        Some(collected.get(&p.key).cloned())
    }) {
        return read;
    }
    prepared_read(p, None).or_else(|| {
        let mut c = cache();
        c.get(&p.key, false, None).or_else(|| c.get(&p.key, true, None))
    })
}

/// `p`'s full file as read already from these exact `bytes`, without reading or parsing it.
/// A preview has different bytes and is deliberately excluded. Callers must sample the preview
/// stored in their own document when this lookup misses, rather than reuse an unchecked preview.
pub fn read_cached_file(p: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<Arc<ReadDocument>> {
    prepared_read(p, Some(bytes)).or_else(|| cache().get(&p.key, false, Some(bytes)))
}

/// Keep `read` (what [`Loader`] gives), just read from `bytes` for `p` (when it was placed), so
/// drawing it doesn't read it again.
pub fn prime(p: &PlacedDocument, bytes: Arc<Vec<u8>>, (doc, art, frame): (Document, Node, Rect)) {
    cache().insert(Arc::new(ReadDocument { key: p.key.clone(), preview: false, bytes, frame, art: Arc::new(art), doc: Arc::new(doc) }));
}

/// The id the read art's own nodes take (their object's, once expanded).
fn art_id() -> crate::NodeId {
    crate::NodeId(0)
}

/// Visit `n` and every descendant (opacity-mask art included) mutably.
pub(crate) fn each_mut(n: &mut Node, f: &mut impl FnMut(&mut Node)) {
    f(n);
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        each_mut(Arc::make_mut(&mut m.art), f);
    }
    for c in n.children_mut().into_iter().flatten() {
        each_mut(Arc::make_mut(c), f);
    }
}

/// `n`'s references to images, symbols, patterns and placed files prefixed with `prefix`. Colours
/// keep their swatch links (a spot colour stays a plate, one with the parent's spot of that name).
pub fn rename(n: &mut Node, prefix: &str) {
    let paint = |p: &mut Paint| {
        if let Paint::Pattern { pattern, .. } = p {
            *pattern = format!("{prefix}{pattern}");
        }
    };
    each_mut(n, &mut |n| {
        for it in &mut n.appearance.items {
            match it {
                AppearanceItem::Fill(f) => paint(&mut f.paint),
                AppearanceItem::Stroke(s) => paint(&mut s.paint),
            }
        }
        match &mut n.kind {
            NodeKind::Text(t) => {
                for r in &mut t.runs {
                    paint(&mut r.style.fill);
                    paint(&mut r.style.stroke);
                }
                if let Some(fonts) = &mut t.file_fonts {
                    fonts.map_keys(|key| *key = format!("{prefix}{key}"));
                }
            }
            NodeKind::Image(im) => {
                im.key = format!("{prefix}{}", im.key);
                if let Some(m) = n.extras.0.as_deref_mut().and_then(|e| e.color_mask.as_deref_mut()) {
                    (m.key, m.from) = (format!("{prefix}{}", m.key), format!("{prefix}{}", m.from));
                }
            }
            NodeKind::PlacedDocument(p) => p.key = format!("{prefix}{}", p.key),
            NodeKind::SymbolInstance { symbol, .. } => *symbol = format!("{prefix}{symbol}"),
            _ => {}
        }
    });
}

/// Most placed documents [`Document::with_placed_art`] reads for one export, nested ones included.
pub const MAX_PLACED_READS: usize = 256;

impl Document {
    /// This document ready to export its placed documents: their files read (the file read again
    /// when only the preview is stored, else the preview), and the resources their art uses added
    /// under names of their own ([`RESOURCE_PREFIX`]); the same for the placed documents in that
    /// art, up to [`MAX_DEPTH`] deep. Borrowed when there is none. (The renderer draws them from
    /// [`read`] instead.)
    pub fn with_placed_art(&self) -> Cow<'_, Document> {
        self.collect_placed_art(Some(MAX_PLACED_READS), None).0
    }

    /// Prepare artwork for bitmap print warning inspection. The returned flag indicates that
    /// inspection reached its cumulative nested placement limit. Bitmap drawing reads directly.
    pub fn with_bitmap_placed_art(&self) -> (Cow<'_, Document>, bool) {
        const MAX_BITMAP_INSPECTION_PLACEMENTS: usize = 4096;
        self.collect_placed_art(None, Some(MAX_BITMAP_INSPECTION_PLACEMENTS))
    }

    fn collect_placed_art(&self, nested_read_limit: Option<usize>, nested_inspection_limit: Option<usize>) -> (Cow<'_, Document>, bool) {
        let mut queue: Vec<(PlacedDocument, usize)> = vec![];
        let mut seen = BTreeSet::new();
        self.visit_placed(|_, p| {
            if seen.insert(p.key.clone()) {
                queue.push((p.clone(), 0));
            }
        });
        if queue.is_empty() {
            return (Cow::Borrowed(self), false);
        }
        let mut d = self.clone();
        let mut found = BTreeMap::new();
        // Placed documents are told apart by the names their art's resources get here, so one
        // file placed in itself, or many times in a file placed many times, read again in every
        // branch: past [`MAX_PLACED_READS`] reads, the rest show their previews.
        let mut reads = 0usize;
        let mut nested_placements = 0;
        let mut incomplete = false;
        while let Some((p, depth)) = queue.pop() {
            let Some(blob) = d.images.get(&p.key).cloned() else { continue };
            // Top-level placements are distinct already (by key): only reads nested inside placed
            // documents count, so a catalogue placing many files still reads each of them.
            let read_full = depth < MAX_DEPTH && (depth == 0 || nested_read_limit.is_none_or(|limit| reads < limit));
            reads += usize::from(read_full && depth > 0);
            let full = if read_full { full_bytes(&p, &blob) } else { None };
            let e = full.and_then(|b| read(&p, &b)).or_else(|| {
                // A full read cached for another caller (one allowed to read the file) must not
                // stand in for the one refused or not tried here: the preview shows instead.
                cache().remove(&p.key, false);
                read_saved_preview(&p, &blob)
            });
            // What the art (`PlacedDocument::art`) will show.
            let Some(e) = e else { continue };
            let prefix = prefix(&p.key);
            add_resources(&mut d, &e.doc, &prefix);
            if !read_full && e.preview {
                d.placed_preview_read_limit.insert(format!("{prefix}preview"));
            }
            // The placed documents in that art, under their names here.
            let inner = std::iter::once(&e.art)
                .chain(e.doc.symbols.iter().map(|s| &s.art))
                .chain(e.doc.graph_designs.iter().map(|g| &g.art))
                .chain(e.doc.patterns.iter().flat_map(|p| &p.art))
                .chain(e.doc.mounted_art.iter().map(|(n, _)| n));
            // Even when full reads have stopped, collect the previews of exposed children.
            for root in inner {
                if incomplete {
                    break;
                }
                walk_all(root, &mut |n| {
                    if incomplete {
                        return;
                    }
                    if let NodeKind::PlacedDocument(q) = &n.kind {
                        let key = format!("{prefix}{}", q.key);
                        if seen.contains(&key) {
                            return;
                        }
                        if nested_inspection_limit.is_some_and(|limit| nested_placements >= limit) {
                            incomplete = true;
                            return;
                        }
                        seen.insert(key.clone());
                        queue.push((PlacedDocument { key, ..(**q).clone() }, depth + 1));
                        nested_placements += 1;
                    }
                });
            }
            found.insert(p.key, e);
        }
        // Read last, so all stay read while the art is made (see `PlacedDocument::art`).
        {
            let mut c = cache();
            for e in found.values() {
                c.get(&e.key, e.preview, None);
            }
        }
        PREPARED.with_borrow_mut(|reads| {
            if let Some(reads) = reads {
                reads.collected = Some(found);
            }
        });
        (Cow::Owned(d), incomplete)
    }

    /// Drop the resources [`Self::with_placed_art`] added under its names (what a save leaves out).
    pub fn drop_placed_resources(&mut self) {
        self.symbols.retain(|s| !s.name.starts_with(RESOURCE_PREFIX));
        self.patterns.retain(|p| !p.name.starts_with(RESOURCE_PREFIX));
        self.images.retain(|k, _| !k.starts_with(RESOURCE_PREFIX));
        self.placed_preview_keys.retain(|k| !k.starts_with(RESOURCE_PREFIX));
        self.placed_preview_read_limit.retain(|k| !k.starts_with(RESOURCE_PREFIX));
        self.image_preview_read_limit.retain(|k| !k.starts_with(RESOURCE_PREFIX));
    }
}

/// The resources of `src` (a read file's) added to `d` under `prefix`: symbols, patterns, images;
/// swatches by name, when `d` has none of that name.
fn add_resources(d: &mut Document, src: &Document, prefix: &str) {
    for s in &src.symbols {
        let name = format!("{prefix}{}", s.name);
        if !d.symbols.iter().any(|x| x.name == name) {
            let mut s = s.clone();
            rename(Arc::make_mut(&mut s.art), prefix);
            d.symbols.push(Symbol { name, ..s });
        }
    }
    for p in &src.patterns {
        let name = format!("{prefix}{}", p.name);
        if d.pattern(&name).is_none() {
            let mut p = p.clone();
            p.art.iter_mut().for_each(|a| rename(Arc::make_mut(a), prefix));
            d.patterns.push(PatternDef { name, ..p });
        }
    }
    for (k, b) in &src.images {
        d.images.entry(format!("{prefix}{k}")).or_insert_with(|| b.clone());
    }
    d.placed_preview_keys.extend(src.placed_preview_keys.iter().map(|k| format!("{prefix}{k}")));
    d.placed_preview_read_limit.extend(src.placed_preview_read_limit.iter().map(|k| format!("{prefix}{k}")));
    d.image_preview_read_limit.extend(src.image_preview_read_limit.iter().map(|k| format!("{prefix}{k}")));
    for w in src.swatches_iter() {
        if d.swatch(&w.name).is_none() {
            d.swatches.push(w.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeId;

    fn placed(key: &str) -> PlacedDocument {
        PlacedDocument {
            link: LinkInfo::new("/art/logo.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 80.0,
            height: 40.0,
            xf: Affine::translate((10.0, 10.0)),
            placement: Default::default(),
        }
    }

    /// Whatever the bytes: a 40×20 artboard showing a symbol instance and, when the bytes say
    /// `nest`, a placed document of key `inner`.
    fn stub_loader(_: &PlacedDocument, bytes: &[u8]) -> Option<(Document, Node, Rect)> {
        let mut d = Document::new(40.0, 20.0);
        d.layers.clear();
        let art = Node::new(
            NodeId(50),
            NodeKind::Image(Box::new(ImageObject {
                key: "pic".into(),
                width: 1,
                height: 1,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        d.symbols.push(Symbol { dynamic: false, name: "Star".into(), art: Arc::new(art) });
        d.images.insert("pic".into(), ImageBlob::new("image/png", vec![1, 2, 3]));
        let mut children = vec![Arc::new(Node::new(NodeId(51), NodeKind::SymbolInstance { symbol: "Star".into(), xf: Affine::IDENTITY }))];
        if bytes.starts_with(b"nest") {
            d.images.insert("inner".into(), ImageBlob::new("application/json", b"leaf".to_vec()));
            let inner = PlacedDocument { key: "inner".into(), width: 10.0, height: 10.0, xf: Affine::IDENTITY, ..placed("inner") };
            children.push(Arc::new(Node::new(NodeId(52), NodeKind::PlacedDocument(Box::new(inner)))));
        }
        Some((d, Node::new(NodeId(0), NodeKind::Group { children, clip: false }), Rect::new(0.0, 0.0, 40.0, 20.0)))
    }

    /// Nested open checks skip both new and cached art, and restore ordinary reads afterward.
    #[test]
    fn open_checks_leave_placed_documents_for_drawing_afterward() {
        set_loader(stub_loader);
        let p = placed("open-check-1");
        let bytes = Arc::new(b"leaf".to_vec());
        with_previews(|| assert!(read(&p, &bytes).is_none()));
        assert!(read(&p, &bytes).is_some());
        with_previews(|| {
            assert!(read(&p, &bytes).is_none());
            with_previews(|| assert!(read(&p, &bytes).is_none()));
            assert!(read(&p, &bytes).is_none());
        });
        assert!(read(&p, &bytes).is_some());
    }

    /// A color-masked image in a placed document's art keeps its masked pixels under the prefixed
    /// names its resources get.
    #[test]
    fn a_color_mask_takes_the_prefixed_image_names() {
        let im =
            ImageObject { key: "own".into(), width: 2, height: 2, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(7), NodeKind::Image(Box::new(im)));
        n.extras_mut().color_mask = Some(Box::new(crate::color_mask::ColorMask {
            key: "masked".into(),
            from: "own".into(),
            background: Default::default(),
            colors: vec![],
            contiguous: true,
            measure: Default::default(),
            tolerance: 10.0,
            softness: 10.0,
        }));
        rename(&mut n, "p:");
        let NodeKind::Image(im) = &n.kind else { panic!("an image") };
        let m = Document::color_mask_of(&n).unwrap();
        assert_eq!((im.key.as_str(), m.key.as_str(), m.from.as_str()), ("p:own", "p:masked", "p:own"));
        assert!(m.made_for(im));
    }

    #[test]
    fn round_trips_through_json() {
        let n = Node::new(NodeId(3), NodeKind::PlacedDocument(Box::new(placed("doc1-1"))));
        let v = serde_json::to_value(&n).unwrap();
        assert_eq!(v["kind"]["type"], "placeddocument");
        assert_eq!(v["kind"]["link"]["path"], "/art/logo.vectorcraft");
        // The box of a PDF page is written only when it isn't the crop box.
        assert!(v["kind"].get("page_box").is_none(), "{v}");
        let back: Node = serde_json::from_value(v).unwrap();
        assert_eq!(back, n);
        assert_eq!(key_for("img00", 2, true, PageBox::Crop), "img00-2b");
        assert_eq!(key_for("img00", 2, false, PageBox::Crop), "img00-2");
        assert_eq!(key_for("img00", 2, false, PageBox::Trim), "img00-2trim");
        let mut trim = placed("doc1-1trim");
        trim.page_box = PageBox::Trim;
        let v = serde_json::to_value(&trim).unwrap();
        assert_eq!(v["page_box"], "trim");
        assert_eq!(serde_json::from_value::<PlacedDocument>(v).unwrap(), trim);
    }

    #[test]
    fn the_art_and_its_resources_join_only_a_prepared_copy_under_their_own_names() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        d.symbols.push(Symbol {
            dynamic: false,
            name: "Star".into(),
            art: Arc::new(Node::new(NodeId(60), NodeKind::Group { children: vec![], clip: false })),
        });
        d.images.insert("doc1-1".into(), ImageBlob::new("application/json", b"nest".to_vec()));
        let p = placed("doc1-1");
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())))).unwrap();
        assert!(d.has_placed());
        let prepared = d.with_placed_art();
        let names: Vec<&str> = prepared.symbols.iter().map(|s| s.name.as_str()).collect();
        // The placed document inside is read too, its resources under its own names.
        assert_eq!(names, ["Star", "placed:doc1-1/Star", "placed:placed:doc1-1/inner/Star"]);
        assert!(prepared.images.contains_key("placed:doc1-1/pic"));
        assert_eq!(d.symbols.len(), 1, "the document itself is unchanged");
        // The art: a group of the drawing, its resources renamed.
        let n = d.node(NodeId(7)).unwrap();
        let art = p.art(n);
        let [g] = &art[..] else { panic!("{art:?}") };
        let mut refs = vec![];
        g.walk(&mut |c| match &c.kind {
            NodeKind::SymbolInstance { symbol, .. } => refs.push(symbol.clone()),
            NodeKind::PlacedDocument(q) => {
                // Its 10×10 box at the file's origin, scaled ×2 into the box at (10, 10).
                assert_eq!(q.bounds(), Rect::new(10.0, 10.0, 30.0, 30.0));
                refs.push(q.key.clone())
            }
            _ => {}
        });
        assert_eq!(refs, ["placed:doc1-1/Star", "placed:doc1-1/inner"]);
        // For older apps: plain groups all the way down.
        let mut older = prepared.clone().into_owned();
        older.placed_as_groups();
        assert!(!older.has_placed());
        let mut saved = prepared.into_owned();
        saved.drop_placed_resources();
        assert_eq!((saved.symbols.len(), saved.images.len()), (1, 1));
    }

    #[test]
    fn prepared_nested_reads_past_the_vector_budget_show_their_previews() {
        let mut png = vec![];
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 200, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let png = Arc::new(png);
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let parent_bytes = Arc::new(b"nest".to_vec());
        let child_bytes = Arc::new(b"leaf".to_vec());
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        let mut children = vec![];
        for i in 0..=MAX_PLACED_READS {
            let parent = placed(&format!("budget-parent-{i}"));
            let child = placed("budget-child");
            let mut child_doc = Document::new(40.0, 20.0);
            child_doc.images.insert("pixel".into(), ImageBlob::new("image/png", png.to_vec()));
            let raster = ImageObject {
                key: "pixel".into(),
                width: 2,
                height: 2,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let raster = Node::new(NodeId(0), NodeKind::Image(Box::new(raster)));
            let mut source = Document::new(40.0, 20.0);
            source.images.insert(
                child.key.clone(),
                ImageBlob { mime: "application/json".into(), bytes: child_bytes.clone(), proxy: Some(png.clone()), file_font: Default::default() },
            );
            source.keep_placed_read(&child, child_bytes.clone(), (child_doc, raster, frame));
            let art = Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(child.clone())));
            d.keep_placed_read(&parent, parent_bytes.clone(), (source, art, frame));
            d.images.insert(
                parent.key.clone(),
                ImageBlob { mime: "application/json".into(), bytes: parent_bytes.clone(), proxy: None, file_font: Default::default() },
            );
            children.push(PlacedDocument { key: format!("{}{}", prefix(&parent.key), child.key), ..child });
            d.insert(Some(layer), i, Node::new(NodeId(100 + i as u64), NodeKind::PlacedDocument(Box::new(parent)))).unwrap();
        }
        let _reads = d.use_prepared_placed_reads();
        let output = d.with_placed_art();
        let mut previews = 0;
        for child in &children {
            let art = child.art(&Node::group(NodeId(0), vec![]));
            assert!(!art.is_empty());
            art[0].walk(&mut |n| {
                if let NodeKind::Image(image) = &n.kind {
                    assert!(output.images.contains_key(&image.key), "missing image {}", image.key);
                    previews += usize::from(image.key.ends_with("/preview"));
                }
            });
        }
        assert_eq!(previews, 1);
        assert_eq!(output.placed_preview_read_limit.len(), 1);

        let (capped, incomplete) = d.collect_placed_art(None, Some(12));
        assert!(incomplete);
        assert!(capped.placed_preview_read_limit.is_empty());
        assert_eq!(children.iter().filter(|child| capped.images.contains_key(&format!("{}pixel", prefix(&child.key)))).count(), 12);

        let (bitmap, incomplete) = d.with_bitmap_placed_art();
        assert!(!incomplete);
        assert!(bitmap.placed_preview_read_limit.is_empty());
        for child in &children {
            let key = format!("{}pixel", prefix(&child.key));
            assert!(bitmap.images.contains_key(&key), "bitmap output reads {key}");
        }
    }

    #[test]
    fn more_files_than_the_cache_holds_all_draw() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        let n = CACHE_SIZE + 10;
        for i in 0..n {
            let key = format!("many{i}-1");
            d.images.insert(key.clone(), ImageBlob::new("application/json", format!("doc {i}").into_bytes()));
            d.insert(Some(layer), i, Node::new(NodeId(100 + i as u64), NodeKind::PlacedDocument(Box::new(placed(&key))))).unwrap();
        }
        let _prepared = d.with_placed_art();
        let mut empty = 0;
        d.visit_placed(|n, p| empty += usize::from(p.art(n).is_empty()));
        assert_eq!(empty, 0, "every file of the document is kept read");
    }

    #[test]
    fn a_file_that_cant_be_read_shows_its_preview() {
        set_loader(stub_loader);
        let mut png = vec![];
        image::RgbaImage::from_pixel(8, 4, image::Rgba([0, 200, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut blob = ImageBlob::new("image/png", png);
        blob.proxy = Some(blob.bytes.clone());
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("gone-1".into(), blob);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(placed("gone-1"))))).unwrap();
        // No file reader: only the preview can be had.
        let prepared = d.with_placed_art();
        assert!(prepared.images.contains_key("placed:gone-1/preview"));
        let n = d.node(NodeId(7)).unwrap();
        let NodeKind::PlacedDocument(p) = &n.kind else { panic!("not a placed document") };
        let art = p.art(n);
        assert_eq!(art.first().and_then(Node::geometric_bounds), Some(Rect::new(10.0, 10.0, 90.0, 50.0)));
    }

    /// Letting go of a cached read changes [`reads_revision`] as keeping one does: the art the
    /// placed document shows changes either way.
    #[test]
    fn letting_go_of_a_cached_read_changes_the_reads_revision() {
        set_loader(stub_loader);
        let mut d = Document::new(200.0, 200.0);
        d.images.insert("let-go-1".into(), ImageBlob::new("application/json", b"leaf".to_vec()));
        let layer = d.layers[0].id;
        let p = placed("let-go-1");
        d.insert(Some(layer), 0, Node::new(NodeId(7), NodeKind::PlacedDocument(Box::new(p.clone())))).unwrap();
        let before = reads_revision();
        let _read = d.with_placed_art();
        assert!(read_cached(&p).is_some(), "the file is read");
        assert_ne!(reads_revision(), before, "keeping the read changes the revision");
        let kept = reads_revision();
        // An open check can't read the file: the full read is let go, and no preview is stored.
        let _checked = with_previews(|| d.with_placed_art().into_owned());
        assert!(read_cached(&p).is_none(), "the read is let go");
        assert_ne!(reads_revision(), kept, "letting it go changes the revision");
    }
}
