//! Placed documents (`file.place` of a VectorCraft document, a PDF, a `.ai` file or an EPS file
//! from a file, with `link`): one locked object showing an artboard of the document, a page of the
//! PDF or the EPS file's art, a [`PlacedDocument`]. An EPS file whose bytes a `.ai` file's editing
//! data includes opens as one too, read from those bytes.
//!
//! The object keeps the file's bytes (in the document's images, like image data) and the link; the
//! art it shows is read from them the way placing the file without Link reads it
//! ([`document_art`]: the artboard's or page's art, with the file's own linked images found), so
//! Break Link and Object › Expand ([`expand`]) give exactly that editable copy. What is drawn leaves
//! out the template sublayers that an appearance would read ([`for_drawing`]). The Links commands
//! ([`super::super::links`]) tell when the file changed and read it again.
//!
//! Each placed file also gets a preview ([`PREVIEW_PX_PER_PT`]; JPEG when opaque, else PNG), kept
//! as the blob's [`ImageBlob::proxy`]: a save writes only the preview (unless Include Linked
//! Files), as for linked images. The file is read again when it is needed ([`read_file_again`]:
//! output, or the screen zoomed past the preview), while it is unchanged, and output falls back to
//! the preview with a warning when it can't be ([`full_documents`]).

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use craft_geom::{Affine, Rect};
use vectorcraft_color::cms::{self, Intent, ProfileKind};
use vectorcraft_doc::links::{hash_bytes, hash_reader};
use vectorcraft_doc::placed_document::nested_reads::{Drawing, Resolving};
use vectorcraft_doc::placed_document::{
    LinkedFile, MAX_DEPTH, MAX_PLACED_READS, PREVIEW_MAX, PREVIEW_PX_PER_PT, ReadDocument, caller_number, full_bytes, full_bytes_cached, key_for,
    link_folder, read, read_cached_same_file, reads_revision, saved_preview, unread_links,
};
use vectorcraft_doc::source::{Source as FileSource, SourceError, need_memory};
use vectorcraft_doc::source_icc::{InkSource, note_inks, watch_inks};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{ColorMode, Document, ImageBlob, LinkInfo, Node, NodeKind, PageBox, PlacedDocument, PlacementOptions};
use vectorcraft_flatten::gradient_inks::noting_inks;
use vectorcraft_flatten::placed::group;
use vectorcraft_pdf::CropTo;
use vectorcraft_render::placed_document::{copy_preview_colors, note_preview_colors, preview_black, preview_shows, with_black};

use super::super::clipboard::resources::used_images;
use super::super::expand::{PaintScope, clear_own_paint, discard_own_paint};
use super::super::fileio;
use super::super::library::layers::{FLOWS_BETWEEN_LAYERS, join_layers};
use super::super::links::{AlternatePaths, LinkBase, OutputSearch};
use super::super::{EngineError, NodeId, Result, bad};
use super::PdfArtUse;
use crate::file_access::ScopeHandle;

/// The largest file placed without a look at the free memory, and the largest in the web app (bytes)
/// ([`file_room`]).
pub(crate) const MAX_FILE: usize = 256 << 20;
/// The format ids of VectorCraft documents.
const NATIVE: [&str; 2] = ["vectorcraft", "template"];
/// The type a placed VectorCraft document's bytes are stored with (a PDF's: its format's).
const MIME: &str = "application/json";
/// The type a placed EPS or PostScript file's bytes are stored with.
pub(crate) const POSTSCRIPT: &str = "application/postscript";
/// What follows the hash in the key of a placed PostScript `.ai` file ([`key_for`]).
const AI_MARK: &str = "-ai";

/// Is `key` (of a placed document) a PostScript `.ai` file's ([`AI_MARK`])? Hashes are hex, so
/// only the mark puts `-ai-` in a key.
pub(crate) fn is_postscript_ai_key(key: &str) -> bool {
    key.contains(&format!("{AI_MARK}-"))
}

/// Is `name` with `bytes` a VectorCraft document?
pub(crate) fn is_native(name: &str, bytes: &[u8]) -> bool {
    fileio::detect(name, bytes).is_some_and(|f| NATIVE.contains(&f.id))
}

/// Is `name` with `bytes` a PDF, or a `.ai` or `.ait` file read as PDF pages (not PostScript)?
pub(crate) fn is_pdf(name: &str, bytes: &[u8]) -> bool {
    fileio::detect(name, bytes).is_some_and(|f| matches!(f.id, "pdf" | "ai" | "ait")) && !vectorcraft_pdf::is_postscript(bytes)
}

/// Is `bytes` an EPS file, a PostScript file or a PostScript `.ai` or `.ait` file, read by the EPS
/// importer (not a DCS file, which is placed as a linked image)?
pub(crate) fn is_postscript(bytes: &[u8]) -> bool {
    vectorcraft_pdf::is_postscript(bytes) && !super::dcs::is_dcs(bytes)
}

/// Is `name` with `bytes` a file that is placed as a document: a VectorCraft document, a PDF, a `.ai`
/// file or an EPS or PostScript file ([`is_native`], [`is_pdf`], [`is_postscript`])?
pub(crate) fn is_document(name: &str, bytes: &[u8]) -> bool {
    is_pdf(name, bytes) || is_native(name, bytes) || is_postscript(bytes)
}

/// The editing data of the `.ai` file `name` (`bytes`) when its PDF part is only a placeholder, or
/// can't be read:
/// the document its pages are read from ([`super::pdf_art`]), with the files it links. `None` for
/// other files. The file is read without a copy of it.
pub(crate) fn editing_data(name: &str, bytes: &Arc<Vec<u8>>) -> Option<Document> {
    if !is_pdf(name, bytes) {
        return None;
    }
    let opts = fileio::LoadOptions::default();
    vectorcraft_doc::cancel::check().ok()?;
    let opened = vectorcraft_pdf::open_shared_pdf(bytes, None).ok();
    let read = match &opened {
        Some(opened) => fileio::opened_page_document(bytes, opened, 0, &opts),
        None => fileio::shared_page_document(bytes, 0, &opts),
    };
    match fileio::page_or_editing_data(name, bytes.into(), opened.as_ref(), &opts, 0, read) {
        Ok((doc, _, true)) => Some(doc),
        _ => None,
    }
}

/// The type the bytes of placed file `name` (`bytes`) are stored with: a PDF's format's,
/// [`POSTSCRIPT`] for an EPS or PostScript file, else [`MIME`].
fn mime(name: &str, bytes: &[u8]) -> &'static str {
    if is_postscript(bytes) {
        return POSTSCRIPT;
    }
    fileio::detect(name, bytes).filter(|_| is_pdf(name, bytes)).map_or(MIME, |f| f.mime)
}

/// The box of a PDF page placed linked for File › Place's `crop` (Bounding Box: the crop box,
/// the art's bounds being [`PlacedDocument::bounding`]).
pub(crate) fn page_box(crop: CropTo) -> PageBox {
    match crop {
        CropTo::Art => PageBox::Art,
        CropTo::Trim => PageBox::Trim,
        CropTo::Bleed => PageBox::Bleed,
        CropTo::Media => PageBox::Media,
        CropTo::Crop | CropTo::Bounding => PageBox::Crop,
    }
}

/// The `crop` a PDF page placed linked showing `b` is read with.
fn crop_to(b: PageBox) -> CropTo {
    match b {
        PageBox::Crop => CropTo::Crop,
        PageBox::Art => CropTo::Art,
        PageBox::Trim => CropTo::Trim,
        PageBox::Bleed => CropTo::Bleed,
        PageBox::Media => CropTo::Media,
    }
}

/// An artboard of a VectorCraft document, or a page of a PDF or `.ai` file, read as art to place.
pub(crate) struct DocumentArt {
    /// The document, its layers taken: the art's resources.
    pub doc: Document,
    /// The art on the artboard (guides, hidden and template layers left out).
    pub nodes: Vec<Node>,
    /// The artboard the art is clipped to (`None`: the art's bounds are shown).
    pub clip: Option<Rect>,
    /// What is shown: the artboard, or the art's bounds.
    pub frame: Rect,
    pub warnings: Vec<String>,
    /// Whether a PDF or `.ai` page was read from the file's editing data (its page only a
    /// placeholder, or its PDF part unreadable) instead of from the page.
    pub editing_data: bool,
    /// Whether the editing copy was read for text size recovery.
    pub(super) recovered_type_sizes: bool,
    /// Uncropped layers used as alternate link sources during output recovery.
    pub source_layers: Vec<Arc<Node>>,
    /// Whether, once the art is on one layer, its type can flow around a wrap object that was on another
    /// layer ([`join_layers`]).
    pub flows_between_layers: bool,
}

impl DocumentArt {
    /// The warnings of the read, and the one of type that can flow around an object of another layer.
    pub(super) fn take_warnings(&mut self) -> Vec<String> {
        let mut warnings = std::mem::take(&mut self.warnings);
        warnings.extend(self.flows_between_layers.then(|| FLOWS_BETWEEN_LAYERS.to_owned()));
        warnings
    }
}

/// Artboard `page` (1-based) of the VectorCraft document `name` (`bytes`, read from `path` when
/// there is one, so its linked images are found), clipped to the artboard unless `bounding`; or
/// page `page` of the PDF or `.ai` file `name`, clipped to its box `page_box` unless `bounding`
/// ([`super::pdf_art`]); or the art of the EPS or PostScript file `name` ([`is_postscript`]) on
/// its page `page`, clipped to its bounding box unless `bounding`, as placing it without Link reads
/// it. A PDF the caller shares is read without a copy of it.
pub(crate) fn document_art<'a>(
    name: &str,
    bytes: impl Into<fileio::FileBytes<'a>>,
    path: Option<&str>,
    page: u32,
    bounding: bool,
    page_box: PageBox,
    cmd: &str,
) -> Result<DocumentArt> {
    opened_document_art(name, (bytes.into(), None, PdfArtUse::Preview), Some(LinkBase::file(path)), page, bounding, page_box, cmd)
}

/// [`document_art`] of `source` and, for a PDF already read, `opened`: the PDF `source` as
/// [`vectorcraft_pdf::open_pdf`] read it without a password, so its page is read without reading
/// the file again. `usage` controls editing data checks and text size recovery for PDF pages.
fn opened_document_art(
    name: &str,
    (source, opened, usage): (fileio::FileBytes<'_>, Option<&vectorcraft_pdf::Opened>, PdfArtUse),
    base: Option<LinkBase<'_>>,
    page: u32,
    bounding: bool,
    page_box: PageBox,
    cmd: &str,
) -> Result<DocumentArt> {
    let file = fileio::file_name(name);
    let bytes = source.bytes();
    let pdf = is_pdf(name, bytes);
    if !pdf && !is_native(name, bytes) && !is_postscript(bytes) {
        return Err(bad(cmd, format!("`{file}` isn't a VectorCraft document, a PDF or a PDF-compatible .ai file")));
    }
    // Outside the web app, a file is checked before it is read: its bytes need no more room now.
    if cfg!(target_family = "wasm") {
        check_size(&file, bytes.len() as u64, cmd)?;
    }
    if pdf {
        let o = fileio::LoadOptions { crop: crop_to(page_box), ..Default::default() };
        return super::pdf_art(name, (source, opened, usage), base, page as usize, o, bounding, cmd);
    }
    // A VectorCraft document, or an EPS or PostScript file: the document our EPS files carry, else
    // what its PostScript draws.
    // Reading an EPS file can draw the placed documents in it, each read here in turn: what is read
    // is kept on the heap, and shown by a function of its own, so that a level takes little stack.
    let l = Box::new(fileio::load(name, bytes)?);
    loaded_art(l, &file, base.map(|base| (base, hash_bytes(bytes))), page, bounding, cmd)
}

/// [`document_art`] of the VectorCraft document at `path`, whose reader takes the parts it needs of the
/// open `file`.
pub(crate) fn native_art(path: &str, file: FileSource<'_>, page: u32, bounding: bool, cmd: &str) -> Result<DocumentArt> {
    let name = fileio::file_name(path);
    check_size(&name, file.len(), cmd)?;
    let read = fileio::load_source(path, file).and_then(|l| {
        // The hash stops a document whose links lead back to it: one without links needs none.
        let hash = if super::super::links::has_links(&l.doc) { hash_reader(file.reader(0)).map_err(SourceError::from)? } else { String::new() };
        Ok((Box::new(l), hash))
    });
    // A file that changed while it was read is the error, whatever the reader made of it.
    file.finish()?;
    let (l, hash) = read?;
    loaded_art(l, &name, Some((LinkBase::file(Some(path)), hash)), page, bounding, cmd)
}

/// The most bytes to read of a file of `len` bytes: [`MAX_FILE`], or all of a longer file that the free
/// memory has room for. The web app reads no more than [`MAX_FILE`].
pub(crate) fn file_room(len: u64) -> usize {
    if len <= MAX_FILE as u64 || cfg!(target_family = "wasm") || need_memory(len).is_err() {
        return MAX_FILE;
    }
    usize::try_from(len).unwrap_or(MAX_FILE)
}

/// Why a file longer than its [`file_room`] is not read.
pub(crate) fn no_room() -> String {
    if cfg!(target_family = "wasm") { format!("the file is larger than {} MB", MAX_FILE >> 20) } else { SourceError::Memory.to_string() }
}

/// Fails for the file at `path` when it is placed as a document and is longer than its [`file_room`].
/// Only the start of it is read.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_placed_file(path: &str, cmd: &str) -> Result<()> {
    let Some((len, _)) = fileio::file_stamp(path).filter(|(len, _)| *len > MAX_FILE as u64) else { return Ok(()) };
    let head = fileio::read_file_head(path, fileio::importer::SNIFF_BYTES)?;
    if is_document(path, &head) {
        check_size(&fileio::file_name(path), len, cmd)?;
    }
    Ok(())
}

/// Fails for the file `name` of `len` bytes when it is longer than its [`file_room`].
pub(crate) fn check_size(name: &str, len: u64, cmd: &str) -> Result<()> {
    if len > file_room(len) as u64 {
        return Err(bad(cmd, format!("`{name}`: {}", no_room())));
    }
    Ok(())
}

/// All of the file `file` named `name`. One on disk that is longer than its [`file_room`] is an error, and
/// isn't read.
pub(super) fn held<'a>(name: &str, file: FileSource<'a>, cmd: &str) -> Result<fileio::FileBytes<'a>> {
    if let FileSource::File(_) = file {
        check_size(name, file.len(), cmd)?;
    }
    fileio::FileBytes::whole(file)
}

/// The art of the document `l`, read from the file `file`, as [`opened_document_art`] gives it.
/// `base`: where its links are looked for from, and the hash of the file.
#[inline(never)]
fn loaded_art(
    mut l: Box<fileio::Loaded>,
    file: &str,
    base: Option<(LinkBase<'_>, String)>,
    page: u32,
    bounding: bool,
    cmd: &str,
) -> Result<DocumentArt> {
    // Its linked images show their files; its placed documents stay as they are, unless their
    // stored bytes are lost, when resolving reads their files, which can place this one again.
    // A document already being read further up, or inside the most nested reads, has its links left as
    // stored ([`Resolving`]).
    let keeps_layers = base.is_none();
    if let Some((base, hash)) = base
        && let Some(_resolving) = Resolving::enter(hash)
    {
        let links = super::super::links::resolve(&mut l.doc, base, false, false);
        l.clear_resolved_link_warnings();
        l.warnings.extend(links.warnings);
    }
    vectorcraft_doc::cancel::check()?;
    l.doc.drop_edit_modes();
    // Measure and crop in this source's composite fonts, not those of the front document.
    // The existing thread-local loan restores its caller's context on every return or unwind.
    let source_fonts = l.doc.composite_fonts.clone();
    let _source_fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&source_fonts);
    // The native file does not store type's layout bounds. Measure them before cropping or
    // copying the art, so the placed group keeps the positions of aligned point type.
    for warning in crate::Session::refresh_text_bounds(&mut l.doc) {
        if !l.warnings.contains(&warning) {
            l.warnings.push(warning);
        }
    }
    let n = l.doc.artboards.len();
    let board = (page as usize).checked_sub(1).and_then(|i| l.doc.artboards.get(i)).map(|a| a.rect);
    let board = board.ok_or_else(|| {
        if n == 1 {
            bad(cmd, format!("page {page}: `{file}` has {n} artboard"))
        } else {
            bad(cmd, format!("page {page}: `{file}` has {n} artboards"))
        }
    })?;
    // Native and restored page artwork stores the fill outside the layers we extract.
    if let Some(filled) = l.doc.with_artboard_fills([page as usize - 1]) {
        l.doc = filled;
    }
    let layers = std::mem::take(&mut l.doc.layers);
    let drawn = l.doc.without_template_sublayers();
    let symbols = drawn.symbol_boxes();
    let (nodes, bounds, approximated) = super::on_artboard(&symbols, &layers, board, !bounding);
    if approximated {
        l.warnings.push(super::OPENED_CLIP_BOUNDS.into());
    }
    let (nodes, flows_between_layers) = join_layers(&l.doc, &layers, nodes);
    // The ids are those in the file, not in the document that it is placed in.
    l.warnings.extend(crate::cmd::typecmd::hidden_text_warning(&l.doc, &nodes, false));
    let frame = if bounding { bounds } else { Some(board) };
    let frame = frame.filter(|r| r.width() > 0.0 || r.height() > 0.0).ok_or_else(|| bad(cmd, format!("`{file}` has no art to place")))?;
    let source_layers = if keeps_layers { layers } else { vec![] };
    let clip = (!bounding).then_some(board);
    Ok(DocumentArt {
        doc: l.doc,
        nodes,
        clip,
        frame,
        warnings: l.warnings,
        editing_data: false,
        recovered_type_sizes: false,
        source_layers,
        flows_between_layers,
    })
}

/// The links of the document of `bytes` being resolved ([`Resolving::enter`]).
pub(super) fn resolving(bytes: &[u8]) -> Option<Resolving> {
    Resolving::enter(hash_bytes(bytes))
}

/// The document of a placed file, `doc`, and the art it shows, `art`, as drawing reads them: the
/// art, symbols, patterns and graph designs without the template sublayers that an appearance would
/// read ([`Document::without_template_sublayers`]), and the art of its stored brushes mounted, whose
/// placed documents are read too. When that leaves something out, the document keeps `doc` and `art`
/// for editable copies ([`Document::keep_editable_read`]).
fn for_drawing(mut doc: Document, art: Node) -> (Document, Node) {
    let stored = vectorcraft_brush::stored_art::StoredArt::read(&doc);
    let art = Arc::new(art);
    let mut drawn = [art.clone()];
    Document::empty_template_sublayers(&mut drawn);
    let [drawn_art] = drawn;
    let filtered = match doc.without_template_sublayers() {
        Cow::Borrowed(_) => None,
        Cow::Owned(filtered) => Some(filtered),
    };
    if filtered.is_none() && Arc::ptr_eq(&art, &drawn_art) {
        stored.mount_as_stored(&mut doc);
        drop(drawn_art);
        return (doc, Arc::unwrap_or_clone(art));
    }
    let mut drawn_doc = filtered.unwrap_or_else(|| doc.clone());
    stored.mount_as_stored(&mut drawn_doc);
    stored.mount_as_stored(&mut doc);
    drawn_doc.keep_editable_read(doc, art);
    (drawn_doc, Arc::unwrap_or_clone(drawn_art))
}

/// `p`'s file (`bytes`) read as the art it shows: how the document model reads placed documents
/// ([`vectorcraft_doc::placed_document::set_loader`]).
/// `None` past the most placed documents read inside one another ([`Drawing`]): opening a file can
/// draw the placed documents in it, whose files can place others.
pub(crate) fn read_document(p: &PlacedDocument, bytes: &Arc<Vec<u8>>) -> Option<(Document, Node, Rect)> {
    let _drawing = Drawing::enter()?;
    // The document model keeps what is read, its type as measured here: in the installed fonts.
    let _fonts = vectorcraft_text::FontWait::current().waiting().enter();
    #[cfg(test)]
    DOCUMENT_READS.with(|n| n.set(n.get() + 1));
    let a = document_art(p.link.name(), bytes, Some(&p.link.path), p.page(), p.bounding, p.page_box, "draw").ok()?;
    let (doc, art) = for_drawing(a.doc, group(a.nodes, a.clip));
    let (doc, art) = doc.read_with_open_fills_hidden(art);
    Some((doc, art, a.frame))
}

#[cfg(test)]
std::thread_local! {
    /// Placed documents read for drawing on this thread, for tests that count work.
    pub(crate) static DOCUMENT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The keys of the placed documents opened to prepare output on this thread, in order.
    pub(crate) static OUTPUT_LOADS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The paths where this thread looked for linked files ([`read_linked_file`]), in order.
    pub(crate) static LINKED_TRIES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Runs once when this thread has checked the size of the next linked file and has not opened it yet
    /// ([`read_linked_file`]).
    static BEFORE_LINKED_READ: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    /// Runs once when this thread has the bytes of the next linked file and the read has not ended yet
    /// ([`read_linked_file`]).
    static DURING_LINKED_READ: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// Supplies a document with a small linked preview for output tests.
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn with_linked_preview<T>(test: impl FnOnce(&mut crate::Session) -> T) -> T {
    use crate::tests_links::{Folder, RED, png, write};

    let folder = Folder::new("brush-cut-output");
    let path = folder.file("source.vectorcraft");
    let bytes = vectorcraft_format::save_file(&Document::new(20.0, 20.0));
    write(&path, &bytes);
    let hash = hash_bytes(&bytes);
    let key = key_for(&hash, 1, false, PageBox::Crop);
    let placement = PlacedDocument {
        link: LinkInfo { page: Some(1), hash: Some(hash), ..LinkInfo::new(path) },
        key: key.clone(),
        bounding: false,
        page_box: PageBox::Crop,
        width: 20.0,
        height: 20.0,
        xf: Affine::translate((10.0, 10.0)),
        placement: Default::default(),
    };
    let mut session = crate::Session::new();
    session.execute("file.new", &serde_json::json!({"width": 100, "height": 100})).unwrap();
    let doc = Arc::make_mut(&mut session.doc_mut().unwrap().doc);
    let mut blob = ImageBlob::png(png(1, 1, RED));
    blob.proxy = Some(blob.bytes.clone());
    doc.images.insert(key, blob);
    let id = doc.alloc_id();
    doc.insert(Some(doc.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placement)))).unwrap();
    test(&mut session)
}

/// Records a brush cut during the encoder's next linked read.
#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn count_brush_cut_on_link_read<T>(encode: impl FnOnce() -> T) -> T {
    use vectorcraft_brush::{restore_strokes_cut, strokes_cut};

    let before = strokes_cut();
    DURING_LINKED_READ.set(Some(Box::new(|| restore_strokes_cut(strokes_cut() + 1))));
    let out = encode();
    let read = DURING_LINKED_READ.take().is_none();
    restore_strokes_cut(before);
    assert!(read, "output reads the linked preview's source");
    out
}

/// `p`'s file read again, while it is the file it was read from (how the document model gets it
/// when only the preview is stored, [`vectorcraft_doc::placed_document::set_file_reader`]).
pub(crate) fn read_file_again(p: &PlacedDocument) -> Option<Arc<Vec<u8>>> {
    // The stored path is followed as stored paths are, but with no document to share a network
    // folder with: a file on another computer is never read here, even one resolving refused
    // (which leaves the stored path in place), so embedding or exporting can't connect to it.
    let path = fileio::document_path(&p.link.path, None).ok()?;
    super::super::links::watch_output_file(&path);
    if p.link.hash.as_ref().is_some_and(|expected| other_file_for_output(&path, |_, read| read == expected)) {
        return None;
    }
    if let Some(expected) = &p.link.hash
        && vectorcraft_doc::placed_document::skips_known_files()
        && fileio::file_stamp(&path).is_some_and(|stamp| is_other_file(&path, stamp, expected))
    {
        return None;
    }
    let file = linked_file(&path)?;
    let fingerprint = || file.fingerprint();
    let size = file.bytes.len() as u64;
    super::super::links::watch_output_hash(&path, size, || fingerprint().clone());
    let same = p.link.hash.as_ref().is_none_or(|expected| {
        vectorcraft_doc::placed_document::note_path_hash_for_output(&path, size, || fingerprint().clone());
        expected == fingerprint()
    });
    if !same {
        note_other_file(&path, (size, file.modified), fingerprint());
    } else {
        forget_other_file(&path, fingerprint);
        // An object that shows another page of the file has a key of its own and asks for the file again.
        vectorcraft_doc::placed_document::keep_file_for_output(&path, || file.for_output());
    }
    same.then_some(file.bytes)
}

/// A file's size and modification time in milliseconds ([`fileio::file_stamp`]).
type FileStamp = (u64, Option<u64>);

/// The files that were read and were not the ones their placed documents show, by path, each with its
/// stamp and its fingerprint then.
static OTHER_FILES: Mutex<BTreeMap<String, (FileStamp, String)>> = Mutex::new(BTreeMap::new());

/// The most files in [`OTHER_FILES`].
const MAX_OTHER_FILES: usize = 1024;

/// Whether the file at `path`, which has the stamp `stamp` now, was read before with that stamp and has
/// another fingerprint than `expected`.
fn is_other_file(path: &str, stamp: FileStamp, expected: &str) -> bool {
    let files = OTHER_FILES.lock().unwrap_or_else(PoisonError::into_inner);
    files.get(path).is_some_and(|(at, hash)| *at == stamp && hash != expected)
}

/// Notes that the file read at `path` has the fingerprint `hash`. The stamp is its size and the time that
/// tells a later change ([`FileRead::modified`]). Without that time, the file is not noted.
fn note_other_file(path: &str, stamp: FileStamp, hash: &str) {
    let mut files = OTHER_FILES.lock().unwrap_or_else(PoisonError::into_inner);
    if stamp.1.is_none() {
        files.remove(path);
        return;
    }
    if files.len() >= MAX_OTHER_FILES && !files.contains_key(path) {
        files.clear();
    }
    files.insert(path.to_owned(), (stamp, hash.to_owned()));
}

/// Let go of what [`note_other_file`] noted of the file at `path`, which was read again and has the fingerprint
/// `hash`, unless it noted that one: the file can be put back with the size and time of the one it noted.
/// `hash` is only called for a file that was noted.
fn forget_other_file<'a>(path: &str, hash: impl FnOnce() -> &'a String) {
    let files = || OTHER_FILES.lock().unwrap_or_else(PoisonError::into_inner);
    if !files().contains_key(path) {
        return;
    }
    let hash = hash();
    let mut files = files();
    if files.get(path).is_some_and(|(_, noted)| noted != hash) {
        files.remove(path);
    }
}

/// Whether this caller read the file at `path` for the output being made on this thread
/// ([`vectorcraft_doc::placed_document::path_hash_for_output`]) and `expected` is false for its size and its
/// fingerprint: reading it again gives the same file.
fn other_file_for_output(path: &str, expected: impl FnOnce(u64, &str) -> bool) -> bool {
    let Some((size, hash)) = vectorcraft_doc::placed_document::path_hash_for_output(path) else { return false };
    if expected(size, &hash) {
        return false;
    }
    super::super::links::watch_output_hash(path, size, || hash);
    true
}

/// A linked file as it was read ([`linked_file`]).
struct FileRead {
    bytes: Arc<Vec<u8>>,
    /// The fingerprint of the bytes, once it is known.
    hash: OnceCell<String>,
    /// [`LinkedFile::modified`].
    modified: Option<u64>,
}

impl FileRead {
    fn fingerprint(&self) -> &String {
        self.hash.get_or_init(|| hash_bytes(&self.bytes))
    }

    /// The file as an output keeps it ([`vectorcraft_doc::placed_document::keep_file_for_output`]).
    fn for_output(&self) -> LinkedFile {
        LinkedFile { bytes: self.bytes.clone(), hash: self.fingerprint().clone(), modified: self.modified }
    }
}

/// The linked file at `path` as this caller read it for the output being made on this thread
/// ([`vectorcraft_doc::placed_document::file_read_for_output`]), else as it is now.
fn linked_file(path: &str) -> Option<FileRead> {
    match vectorcraft_doc::placed_document::file_read_for_output(path) {
        Some(LinkedFile { bytes, hash, modified }) => Some(FileRead { bytes, hash: hash.into(), modified }),
        None => read_linked_file(path),
    }
}

/// The linked file at `path` as it is now, when it can be read and is no longer than its [`file_room`].
/// A path that this caller could not read is not tried again for the same output
/// ([`vectorcraft_doc::placed_document::path_failed_for_output`]).
fn read_linked_file(path: &str) -> Option<FileRead> {
    use vectorcraft_doc::placed_document::{note_path_failed_for_output, path_failed_for_output};

    if let Some(max) = path_failed_for_output(path) {
        super::super::links::watch_output_read_failure(path, max);
        return None;
    }
    #[cfg(test)]
    LINKED_TRIES.with_borrow_mut(|tried| tried.push(path.to_owned()));
    let len = fileio::file_stamp(path).map_or(0, |(len, _)| len);
    let max = file_room(len);
    let failed = || {
        super::super::links::watch_output_read_failure(path, max as u64);
        note_path_failed_for_output(path, max as u64);
    };
    if len > max as u64 {
        failed();
        return None;
    }
    #[cfg(test)]
    if let Some(run) = BEFORE_LINKED_READ.take() {
        run();
    }
    // One byte over the limit tells a file that is too big, without reading it all.
    let (bytes, stamp) = fileio::read_file_head_stamped(path, max.saturating_add(1)).inspect_err(|_| failed()).ok()?;
    #[cfg(test)]
    if let Some(run) = DURING_LINKED_READ.take() {
        run();
    }
    if bytes.len() > max {
        return None;
    }
    // The stamp is that of the file that was opened. When the file at the path has another one after the read,
    // the opened file was changed or replaced, and its time may not be that of these bytes.
    let unchanged =
        |stamp: &crate::SourceStamp| stamp.size == bytes.len() as u64 && fileio::source_stamp(path).is_some_and(|now| now.unchanged_since(stamp));
    let modified = stamp.filter(unchanged).and_then(|stamp| stamp.link_time);
    Some(FileRead { bytes: Arc::new(bytes), hash: OnceCell::new(), modified })
}

/// A VectorCraft document, or a PDF or `.ai` file, read for placing linked.
#[derive(Clone)]
pub(crate) struct Source {
    /// The file's bytes, with their preview.
    pub blob: ImageBlob,
    /// The blob's key ([`key_for`]).
    pub key: String,
    /// The box of a PDF page shown (unless the art's bounds are).
    pub page_box: PageBox,
    /// What is shown, in the file's coordinates: the artboard, the page's box or the art's bounds.
    pub frame: Rect,
    pub warnings: Vec<String>,
    /// The colour mode the file's art was read in (a PDF page painted mostly in CMYK reads in CMYK).
    pub color_mode: ColorMode,
    /// The receiving color settings when reading the placed file resolved PSD spot channels.
    pub spot_psd_settings: Option<cms::ColorSettings>,
    /// Resolved ICC identities, which can change independently of the profile names.
    spot_psd_profile_ids: (Option<u64>, Option<u64>),
    /// [`DocumentArt::editing_data`].
    pub editing_data: bool,
    /// Whether the preview was made from the file with every file it links to.
    whole_preview: bool,
    /// The folder its relative links start in.
    folder: String,
    /// Whether the file links to images or to placed documents, which an equal file in another folder
    /// can have others of ([`own_key`]).
    links: bool,
}

impl Source {
    /// The file that `p`, a placed document read earlier, shows, with its content `blob`, to show again
    /// in a document of `color_mode`. Its key tells the PSD spot settings it was read with and the folder
    /// of its links already.
    pub(crate) fn shown_by(p: &PlacedDocument, blob: ImageBlob, color_mode: ColorMode) -> Self {
        Self {
            blob,
            key: p.key.clone(),
            page_box: p.page_box,
            frame: Rect::new(0.0, 0.0, p.width, p.height),
            warnings: vec![],
            color_mode,
            spot_psd_settings: None,
            spot_psd_profile_ids: (None, None),
            editing_data: false,
            whole_preview: false,
            folder: link_folder(&p.link.path).to_owned(),
            links: false,
        }
    }

    /// Whether reading the file with the color settings `active` gives its PSD spot channels the
    /// same process equivalents.
    fn same_spot_settings(&self, active: &cms::Cms) -> bool {
        let same = |settings: &cms::ColorSettings| settings == active.settings() && self.spot_psd_profile_ids == active.resolved_profile_ids();
        self.spot_psd_settings.as_ref().is_none_or(same)
    }
}

/// The VectorCraft document `name` (`bytes`, from `path` when there is one) read for showing
/// artboard `page`, or the PDF or `.ai` file for showing page `page` clipped to its box
/// `page_box` (its art's bounds when `bounding`). The blob keeps the bytes of an earlier read of
/// the same file when they are remembered, else what [`fileio::FileBytes::to_shared`] gives of `bytes`:
/// the caller's shared buffer, or a copy of borrowed bytes or of a buffer with much spare room.
pub(crate) fn source<'a>(
    name: &str,
    bytes: impl Into<fileio::FileBytes<'a>>,
    path: Option<&str>,
    page: u32,
    bounding: bool,
    page_box: PageBox,
    cmd: &str,
) -> Result<Source> {
    read_source(name, bytes.into(), None, path, (page, bounding, page_box), cmd)
}

/// A PDF (or PDF-compatible `.ai`) whose pages are read for placing linked, read once for them all.
#[derive(Clone, Copy)]
pub(crate) struct SharedFile<'a> {
    /// The file's bytes, which every page's blob keeps without a copy of its own.
    pub bytes: &'a Arc<Vec<u8>>,
    /// The bytes' hash ([`hash_bytes`]).
    pub hash: &'a str,
    /// The bytes as [`vectorcraft_pdf::open_pdf`] read them, without a password.
    pub opened: &'a vectorcraft_pdf::Opened,
}

/// [`source`] of page `page` of `file`: several pages of one file read this way share one copy of
/// it, and the file is hashed and read once for them all.
pub(crate) fn shared_source(
    name: &str,
    file: SharedFile<'_>,
    path: Option<&str>,
    page: u32,
    bounding: bool,
    page_box: PageBox,
    cmd: &str,
) -> Result<Source> {
    read_source(name, file.bytes.into(), Some(file), path, (page, bounding, page_box), cmd)
}

fn document_key(name: &str, bytes: &[u8], hash: String, page: u32, bounding: bool, page_box: PageBox) -> String {
    // A PostScript `.ai` is read with the artboard its header gives, an EPS file on its page: the
    // same bytes under the two names show different art, so they have keys of their own.
    let ai = is_postscript(bytes) && fileio::detect(name, bytes).is_some_and(|f| matches!(f.id, "ai" | "ait"));
    let hash = if ai { format!("{hash}{AI_MARK}") } else { hash };
    key_for(&hash, page, bounding, page_box)
}

/// [`source`], the blob keeping `shared`'s bytes when given (else those remembered of the file, else
/// `file`'s: [`fileio::FileBytes::to_shared`]), its hash used for the key (else `file` hashed) and
/// its pages read from what was read of it; `shown` is the page (or artboard), whether the art's
/// bounds are shown, and the page's box.
fn read_source(
    name: &str,
    file: fileio::FileBytes<'_>,
    shared: Option<SharedFile<'_>>,
    path: Option<&str>,
    shown: (u32, bool, PageBox),
    cmd: &str,
) -> Result<Source> {
    let bytes = file.bytes();
    let (page, bounding, page_box) = shown;
    let hash = shared.map_or_else(|| hash_bytes(bytes), |f| f.hash.to_string());
    let opened = shared.map(|f| f.opened);
    let shared = shared.map(|f| f.bytes);
    let key = document_key(name, bytes, hash, page, bounding, page_box);
    let (active, rich_black) = (cms::active(), vectorcraft_render::rich_black_on_screen());
    // Resolving its links depends on where the file is and on what the caller may read, so a hit
    // needs the same path, nothing is shared with or from a confined (automation) caller, and a
    // script's command and the person share nothing either (`Remembered::scope`). Spot PSDs also
    // depend on the receiving color settings.
    let confined = crate::file_access::current().is_some();
    let scope = ScopeHandle::capture_now();
    let found = |m: &&Remembered| m.is_of(&key, path, &scope) && m.source.same_spot_settings(&active);
    let kept = if confined { None } else { lock_memo().iter().find(found).cloned() };
    // The same bytes, which the documents that place the file go on sharing.
    let kept_bytes = kept.as_ref().map(|m| m.source.blob.bytes.clone());
    let kept_unread = kept.as_ref().map(|m| m.unread);
    let colors = ColorsShown::of(&active);
    // Inks read under other color settings show other colors, and the preview shows the colors and the
    // pure black of the settings it was drawn with: under others, the file is read again.
    if let Some(Remembered { mut source, inks, .. }) = kept.filter(|m| m.colors == colors && m.rich_black == rich_black)
        && inks.as_ref().is_none_or(|inks| !inks.changed(&active))
    {
        // The copy given is kept instead, so the pages that share it go on sharing.
        if let Some(b) = shared {
            source.blob.bytes = b.clone();
        }
        vectorcraft_doc::cancel::check()?;
        // The caller depends on the color settings of the read, as when it is made now.
        if let Some(inks) = &inks {
            note_inks(inks);
        }
        if let Some(preview) = &source.blob.proxy {
            note_preview_colors(&source.key, preview, &active);
        }
        return Ok(source);
    }
    // What the preview shows can depend on more settings than the art: it draws the files placed in
    // this one too.
    let (read, inks) = watch_inks(|| -> Result<(Source, usize)> {
        // Primed reads are the same as reads through the loader.
        let (art, inks) = watch_inks(|| -> Result<_> {
            let usage = if shared.is_some() { PdfArtUse::LinkedPages } else { PdfArtUse::Preview };
            let mut a = opened_document_art(name, (file, opened, usage), Some(LinkBase::file(path)), page, bounding, page_box, cmd)?;
            let warnings = a.take_warnings();
            let spots = a.doc.images.values().any(ImageBlob::is_psd_separated);
            let (doc, art) = for_drawing(a.doc, group(a.nodes, a.clip));
            let (doc, art) = doc.read_with_open_fills_hidden(art);
            Ok((doc, art, a.frame, warnings, a.editing_data, spots))
        });
        let (doc, art, frame, mut warnings, editing_data, spots) = art?;
        let spot_psd_settings = spots.then(|| active.settings().clone());
        let spot_psd_profile_ids = spot_psd_settings.as_ref().map_or((None, None), |_| active.resolved_profile_ids());
        // Two placements of the same bytes can hold different PSD process values and swatches.
        let encoded = spot_psd_settings.as_ref().and_then(|settings| serde_json::to_vec(&(settings, spot_psd_profile_ids)).ok());
        let placed_key = encoded.map_or_else(|| key.clone(), |encoded| format!("{key}-{}", hash_bytes(&encoded)));
        let bytes = shared.cloned().or(kept_bytes).unwrap_or_else(|| file.to_shared());
        let mut blob = ImageBlob { mime: mime(name, &bytes).into(), bytes, proxy: None, file_font: Default::default() };
        let shown = PlacedDocument {
            link: LinkInfo { page: Some(page), ..LinkInfo::new(path.unwrap_or(name)) },
            key: placed_key.clone(),
            bounding,
            page_box,
            width: frame.width(),
            height: frame.height(),
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        };
        let (color_mode, unread) = (doc.color_mode, unread_links(&doc));
        // Drawing it needn't read it again. The preview shows what drawing it does.
        vectorcraft_doc::cancel::check()?;
        let read = vectorcraft_doc::placed_document::prime_with_inks(&shown, blob.bytes.clone(), inks, (doc, art, frame));
        let failed = vectorcraft_render::decode_failures();
        blob.proxy = preview(&read.doc, &read.art, frame, rich_black).map(Arc::new);
        // A preview without a CMYK image, for want of memory for its inks, isn't kept: it would stand
        // in for the file. The file isn't remembered then either, so the next read makes its preview.
        if vectorcraft_render::DecodeFailures::since(failed).no_memory_for_inks() {
            blob.proxy = None;
            warnings.push(NO_PREVIEW_INKS.into());
        }
        vectorcraft_doc::cancel::check()?;
        if let Some(preview) = &blob.proxy {
            note_preview_colors(&placed_key, preview, &active);
        }
        let source = Source {
            blob,
            key: placed_key,
            page_box,
            frame,
            warnings,
            color_mode,
            spot_psd_settings,
            spot_psd_profile_ids,
            editing_data,
            whole_preview: is_whole(&read, 0, &mut BTreeMap::new()),
            folder: link_folder(&shown.link.path).to_owned(),
            links: links_files(&read),
        };
        Ok((source, unread))
    });
    if let Some(inks) = &inks {
        note_inks(inks);
    }
    let (s, unread) = read?;
    // When a file that this one links to can't be read any more, the read that shows it stays
    // remembered.
    // A file with a placed file read without a preview, or with linked files left unread for want of room,
    // isn't remembered either: the warning would come back with every later read, when there is memory again.
    let lacks_preview = s.warnings.iter().any(|w| says_no_preview(w) || super::super::links::says_left_unread(w));
    if !confined && !lacks_preview && kept_unread.is_none_or(|kept| unread <= kept) {
        let mut m = lock_memo();
        vectorcraft_doc::cancel::check()?;
        m.retain(|m| m.source.key != s.key || !m.is_of(&key, path, &scope));
        if m.len() >= MEMO_SIZE {
            m.remove(0);
        }
        m.push(Remembered { path: path.map(str::to_string), key, scope, colors, rich_black, inks, unread, source: s.clone() });
    }
    Ok(s)
}

/// The warning for a placed file read without making a preview of it ([`read_source`]). The document
/// may hold one from an earlier read, which it keeps ([`store`]).
pub(crate) const NO_PREVIEW_INKS: &str = "no preview of the placed file was made: there isn't enough memory for the inks of a CMYK image in it";

/// Whether `warning` is [`NO_PREVIEW_INKS`], of the file read itself or, after its file's name, of a
/// file placed in it.
pub(crate) fn says_no_preview(warning: &str) -> bool {
    warning.strip_suffix(NO_PREVIEW_INKS).is_some_and(|name| name.is_empty() || name.ends_with(": "))
}

/// The most files remembered.
const MEMO_SIZE: usize = 32;

/// What decides the colors a read shows: the identities of the RGB and CMYK profiles, the intent and
/// the black point compensation. It does not keep the profiles loaded.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ColorsShown {
    profiles: [Option<String>; 2],
    intent: Intent,
    bpc: bool,
}

impl ColorsShown {
    /// Those of the color settings `cms`.
    pub(crate) fn of(cms: &cms::Cms) -> Self {
        let profiles = [ProfileKind::Rgb, ProfileKind::Cmyk].map(|kind| cms.source_profile_identity(kind));
        Self { profiles, intent: cms.settings().intent, bpc: cms.settings().bpc }
    }
}

/// Whether the preview of a file shows the same colors in the color settings `a` and `b`.
pub(crate) fn previews_alike(a: &cms::Cms, b: &cms::Cms) -> bool {
    ColorsShown::of(a) == ColorsShown::of(b)
}

/// A file read for placing.
#[derive(Clone)]
struct Remembered {
    /// Where the file is: its links are found from there.
    path: Option<String>,
    /// The key of the file and what is shown of it ([`document_key`]). That of `source` can also
    /// name the color settings.
    key: String,
    /// What the caller that placed it may read: its linked files were read, or not, by that.
    scope: ScopeHandle,
    /// The colors its preview shows.
    colors: ColorsShown,
    /// Whether its preview shows pure CMYK black as RGB black ([`vectorcraft_render::rich_black_on_screen`]).
    rich_black: bool,
    /// The color settings that inks became RGB through, in its art or its preview ([`watch_inks`]).
    inks: Option<InkSource>,
    /// How many of its linked files show their stored previews ([`unread_links`]).
    unread: usize,
    source: Source,
}

impl Remembered {
    fn is_of(&self, key: &str, path: Option<&str>, scope: &ScopeHandle) -> bool {
        self.key == key && self.path.as_deref() == path && self.scope.same_reads(scope)
    }
}

/// Files read lately for placing, at most one read of each key and path for callers that may read the
/// same files, and for a file with a spot PSD one for each color settings.
static MEMO: std::sync::Mutex<Vec<Remembered>> = std::sync::Mutex::new(Vec::new());

fn lock_memo() -> std::sync::MutexGuard<'static, Vec<Remembered>> {
    // Entries are only pushed and removed: a panic while held leaves it whole.
    MEMO.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The preview of `art` (of document `doc`, showing `frame`), with pure CMYK black as RGB black when
/// `rich_black` is set, which its file records ([`with_black`]): [`PREVIEW_PX_PER_PT`], at most
/// [`PREVIEW_MAX`] pixels a side; JPEG when opaque (inside its outer pixels), else PNG.
fn preview(doc: &Document, art: &Node, frame: Rect, rich_black: bool) -> Option<Vec<u8>> {
    let k = PREVIEW_PX_PER_PT.min(PREVIEW_MAX as f64 / frame.width().max(frame.height()).max(1e-9));
    let side = |v: f64| (v * k).round().clamp(1.0, PREVIEW_MAX as f64) as u32;
    let (w, h) = (side(frame.width()), side(frame.height()));
    let view = Affine::scale_non_uniform(w as f64 / frame.width().max(1e-9), h as f64 / frame.height().max(1e-9))
        * Affine::translate((-frame.x0, -frame.y0));
    let mut r = vectorcraft_render::Renderer::new();
    let img = vectorcraft_render::placed_document::render_inside(&mut r, doc, &Arc::new(art.clone()), w as u16, h as u16, view, rich_black)?;
    // Premultiplied → straight.
    let px = img
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, a]| {
            let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
            [un(r), un(g), un(b), a]
        })
        .collect();
    let rgba = image::RgbaImage::from_raw(w, h, px)?;
    let inner = |x: u32, y: u32| x > 0 && y > 0 && x + 1 < w && y + 1 < h;
    let file = if rgba.enumerate_pixels().all(|(x, y, p)| p[3] >= 250 || !inner(x, y)) {
        let rgb = image::DynamicImage::ImageRgba8(rgba).to_rgb8();
        let raw = craft_image_codecs::Image::from_raw(
            rgb.width(),
            rgb.height(),
            craft_image_codecs::ChannelLayout::Rgb,
            craft_image_codecs::SampleType::U8,
            rgb.into_raw(),
        )
        .ok()?;
        let opts = craft_image_codecs::EncodeOptions { jpeg_quality: 80, ..Default::default() };
        craft_image_codecs::encode(&raw, craft_image_codecs::Format::Jpeg, &opts).ok()
    } else {
        let raw = craft_image_codecs::Image::from_raw(
            rgba.width(),
            rgba.height(),
            craft_image_codecs::ChannelLayout::Rgba,
            craft_image_codecs::SampleType::U8,
            rgba.into_raw(),
        )
        .ok()?;
        craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).ok()
    };
    file.map(|file| with_black(file, rich_black))
}

/// Whether a file read as `read` links to images or to placed documents, those in its symbols, patterns
/// and stored brushes included.
fn links_files(read: &ReadDocument) -> bool {
    let mut links = super::super::links::holds_link(&read.art);
    if !links {
        let stored = super::super::links::with_brush_art(&read.doc);
        stored.visit_images(|_, im| links |= im.link.is_some());
        links |= stored.has_placed();
    }
    links
}

/// The key that placed documents linked to `link` show `s` under in `d`, and whether one of them shows it
/// so already. Equal files in two folders can link to other files, so a file that links to any has a key
/// for each folder: its own, else that with a copy number. `replaced` tells the placed documents that
/// are about to show `s`: what they show now doesn't take a key.
pub(crate) fn own_key(d: &Document, s: &Source, link: &LinkInfo, replaced: impl Fn(&Node) -> bool) -> (String, bool) {
    if !s.links {
        return (s.key.clone(), true);
    }
    let folder = link_folder(&link.path);
    // By key: whether objects linking to this folder show it, and whether others do, images too.
    let mut shown: BTreeMap<String, [bool; 2]> = BTreeMap::new();
    let stored = super::super::links::with_brush_art(d);
    stored.visit_images(|_, im| {
        if super::super::links::matches_image_key(&im.key, &s.key) {
            shown.entry(im.key.clone()).or_default()[1] = true;
        }
    });
    stored.visit_placed(|n, p| {
        if !super::super::links::matches_image_key(&p.key, &s.key) {
            return;
        }
        let here = link_folder(&p.link.path) == folder;
        if here || !replaced(n) {
            shown.entry(p.key.clone()).or_default()[usize::from(!here)] = true;
        }
    });
    if let Some((key, _)) = shown.iter().find(|(_, by)| **by == [true, false]) {
        return (key.clone(), true);
    }
    let numbered = (2u32..).map(|n| format!("{} {n}", s.key));
    let free = std::iter::once(s.key.clone()).chain(numbered).find(|key| !shown.contains_key(key));
    (free.unwrap_or_else(|| s.key.clone()), false)
}

/// Have placed documents of `d` that link to equal files in different folders show them under a key for
/// each folder, as [`own_key`] gives them: a document can store one key for them all. The first folder
/// keeps the key, and the others get a copy of what is stored under it, with a preview made again from
/// their file when it can be read. A file that is read and links to no file keeps one key.
/// Each check for links and each preview made again takes one of [`MAX_PLACED_READS`] reads.
/// When they run out, folders get separate keys without a check and keep the previews they have.
/// The art of the stored brushes changes only when it is set on `d`
/// ([`super::super::links::editing_brush_art`]).
pub(crate) fn keep_folders_apart(d: &mut Document) {
    // By key: the folders, the first one first.
    let mut folders: BTreeMap<&str, Vec<&PlacedDocument>> = BTreeMap::new();
    let mut seen = HashSet::new();
    d.visit_placed(|_, p| {
        if seen.insert((p.key.as_str(), link_folder(&p.link.path))) {
            folders.entry(p.key.as_str()).or_default().push(p);
        }
    });
    let mut checks = LinkChecks::new();
    let mut keys: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut taken: HashSet<String> = folders.keys().map(|&key| key.to_owned()).collect();
    for (key, placed) in folders {
        if placed.len() < 2 || checks.links_to_none(placed[0], d.images.get(key)) {
            continue;
        }
        let mut number = 2u32;
        for folder in placed.into_iter().skip(1).map(|p| link_folder(&p.link.path)) {
            let copy = loop {
                let copy = format!("{key} {number}");
                number = number.saturating_add(1);
                if !d.images.contains_key(&copy) && taken.insert(copy.clone()) {
                    break copy;
                }
            };
            keys.entry(key.to_owned()).or_default().insert(folder.to_owned(), copy);
        }
    }
    if keys.is_empty() {
        return;
    }
    for (key, copies) in &keys {
        if let Some(blob) = d.images.get(key).cloned() {
            d.images.extend(copies.values().map(|copy| (copy.clone(), blob.clone())));
        }
    }
    let own = |p: &PlacedDocument| keys.get(&p.key)?.get(link_folder(&p.link.path));
    d.edit_nodes_where(
        |n| matches!(&n.kind, NodeKind::PlacedDocument(p) if own(p).is_some()),
        |n| {
            if let NodeKind::PlacedDocument(p) = &mut n.kind
                && let Some(key) = own(p).cloned()
            {
                p.key = key;
            }
        },
    );
    if checks.remaining > 0 {
        let own: BTreeSet<&String> = keys.keys().chain(keys.values().flat_map(BTreeMap::values)).collect();
        preview_again(d, &own, checks.remaining);
    }
}

/// Reads that tell whether placed files link to files: at most [`MAX_PLACED_READS`], and none while a
/// file is being read, as the files placed in it are not read then.
struct LinkChecks {
    remaining: usize,
}

impl LinkChecks {
    fn new() -> Self {
        Self { remaining: if Resolving::is_under_way() { 0 } else { MAX_PLACED_READS } }
    }

    /// Whether the file of `p`, stored as `blob`, is read and links to no file. A file that can't be read,
    /// and one that no read is left for, may link to files.
    fn links_to_none(&mut self, p: &PlacedDocument, blob: Option<&ImageBlob>) -> bool {
        let Some(left) = self.remaining.checked_sub(1) else { return false };
        self.remaining = left;
        let bytes = blob.and_then(|blob| full_bytes(p, blob));
        bytes.and_then(|bytes| read(p, &bytes)).is_some_and(|read| !links_files(&read))
    }
}

/// The folders that placed documents link to, by key, in pasted art and in the document it goes into.
/// Equal files in two folders can link to other files, so they share a key there only when they link to
/// none, as [`own_key`] gives the keys of files placed one by one.
pub(in crate::cmd) struct PastedFolders {
    /// By key in the pasted art: one of the placed documents, and the folders of them all.
    pasted: BTreeMap<String, (PlacedDocument, BTreeSet<String>)>,
    /// By key in the document.
    held: BTreeMap<String, BTreeSet<String>>,
    checks: LinkChecks,
}

impl PastedFolders {
    /// Those of the trees `art`, to paste into `d`. `d` is not looked through when `art` holds no placed
    /// document.
    pub(in crate::cmd) fn of<'a>(d: &Document, art: impl IntoIterator<Item = &'a Node>) -> Self {
        let mut pasted: BTreeMap<String, (PlacedDocument, BTreeSet<String>)> = BTreeMap::new();
        for root in art {
            walk_with_masks(root, &mut |n| {
                if let NodeKind::PlacedDocument(p) = &n.kind {
                    let (_, folders) = pasted.entry(p.key.clone()).or_insert_with(|| ((**p).clone(), BTreeSet::new()));
                    folders.insert(link_folder(&p.link.path).to_owned());
                }
            });
        }
        let mut held: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        if !pasted.is_empty() {
            super::super::links::with_brush_art(d).visit_placed(|_, p| {
                held.entry(p.key.clone()).or_default().insert(link_folder(&p.link.path).to_owned());
            });
        }
        Self { pasted, held, checks: LinkChecks::new() }
    }

    /// The key without copy numbers of `key`, when that has some and placed documents in the pasted art
    /// show it: another document can show the same file under any of its numbers.
    pub(in crate::cmd) fn unnumbered<'k>(&self, key: &'k str) -> Option<&'k str> {
        let content = super::super::links::without_copy_numbers(key);
        (content != key && self.pasted.contains_key(key)).then_some(content)
    }

    /// Which of `keys`, keys in the document, only placed documents of the one folder that `key` has in the
    /// pasted art show, as [`own_key`] finds the key of a folder, whatever preview is stored under it.
    pub(in crate::cmd) fn of_folder<'k>(&self, key: &str, keys: impl Iterator<Item = &'k str>) -> BTreeSet<String> {
        let folders = self.pasted.get(key).map(|(_, folders)| folders).filter(|folders| folders.len() == 1);
        keys.filter(|k| folders.is_some() && self.held.get(*k) == folders).map(str::to_owned).collect()
    }

    /// `blob`, the content of `key` in the pasted art, with its preview made again from the file, when no
    /// placed document of `d` shows `key` and `d` stores another preview under it. That one can be a newer
    /// one of the same folder, which this one then equals, or one of another folder. `None` in other
    /// cases, and when the file can't be read with every file it links to.
    pub(in crate::cmd) fn made_again(&mut self, d: &Document, key: &str, blob: &ImageBlob) -> Option<ImageBlob> {
        let (placed, folders) = self.pasted.get(key)?;
        if folders.len() != 1 || self.held.contains_key(key) || saved_preview(d.images.get(key)?) == saved_preview(blob) {
            return None;
        }
        self.checks.remaining = self.checks.remaining.checked_sub(1)?;
        let preview =
            full_bytes(placed, blob).and_then(|_| current_preview(placed, blob, &cms::active(), vectorcraft_render::rich_black_on_screen()))?;
        Some(with_preview(blob, preview))
    }

    /// Which of `keys`, keys in the document `d`, can't show `blob`, the content of `key` in the pasted
    /// art: those of placed documents that link to another folder, and those that no placed document
    /// shows and that store another preview, which can be of another folder's images. None when the file
    /// links to no file, which is read only when there is such a key.
    pub(in crate::cmd) fn apart<'k>(&mut self, d: &Document, key: &str, blob: &ImageBlob, keys: impl Iterator<Item = &'k str>) -> BTreeSet<String> {
        let Self { pasted, held, checks } = self;
        let Some((placed, folders)) = pasted.get(key) else { return BTreeSet::new() };
        // The document can store the whole file under the key when the pasted art has only its preview.
        let other_preview = |k: &str| d.images.get(k).and_then(saved_preview) != saved_preview(blob);
        let differs = |k: &str| held.get(k).map_or_else(|| other_preview(k), |held| !folders.is_subset(held));
        let others: BTreeSet<String> = keys.filter(|k| differs(k)).map(str::to_owned).collect();
        if others.is_empty() || checks.links_to_none(placed, Some(blob)) { BTreeSet::new() } else { others }
    }

    /// The placed documents of `key` in the pasted art go in under the key `stored`, which has the content
    /// `blob`. Under another key than `key`, the color settings its preview was made with stay known, and
    /// the file is read so that its art is at hand, as [`read_own`] does.
    pub(in crate::cmd) fn go_in(&mut self, key: &str, stored: &str, blob: &ImageBlob) {
        let Some((placed, folders)) = self.pasted.get(key) else { return };
        self.held.entry(stored.to_owned()).or_default().extend(folders.iter().cloned());
        if key == stored {
            return;
        }
        if let Some(preview) = saved_preview(blob) {
            copy_preview_colors(key, stored, preview);
        }
        if !blob.is_proxy()
            && let Some(left) = self.checks.remaining.checked_sub(1)
        {
            self.checks.remaining = left;
            read(&PlacedDocument { key: stored.to_owned(), ..placed.clone() }, &blob.bytes);
        }
    }
}

/// Make the previews of the placed documents of `keys` in `d` again from their files, in the active
/// color settings and with pure black as it shows on screen, using one of the `remaining` reads for
/// each attempt. A file keeps its preview when the reads run out or when it can't be read with every
/// file it links to.
fn preview_again(d: &mut Document, keys: &BTreeSet<&String>, mut remaining: usize) {
    let mut first: BTreeMap<String, PlacedDocument> = BTreeMap::new();
    d.visit_placed(|_, p| {
        if keys.contains(&p.key) && !first.contains_key(&p.key) {
            first.insert(p.key.clone(), p.clone());
        }
    });
    let (active, rich_black) = (cms::active(), vectorcraft_render::rich_black_on_screen());
    for (key, p) in first {
        if remaining == 0 {
            break;
        }
        let Some(blob) = d.images.get(&key).cloned() else { continue };
        remaining -= 1;
        let preview = full_bytes(&p, &blob).and_then(|_| current_preview(&p, &blob, &active, rich_black));
        if let Some(preview) = preview {
            d.images.insert(key, with_preview(&blob, preview));
        }
    }
}

/// `blob`, a placed file's, with the preview `preview`: only that when `blob` is only a preview.
fn with_preview(blob: &ImageBlob, preview: Arc<Vec<u8>>) -> ImageBlob {
    if blob.is_proxy() {
        let mime = if preview.starts_with(&[0xff, 0xd8]) { "image/jpeg" } else { "image/png" };
        ImageBlob { mime: mime.into(), bytes: preview.clone(), proxy: Some(preview), file_font: Default::default() }
    } else {
        ImageBlob { proxy: Some(preview), ..blob.clone() }
    }
}

/// `s` stored in `d` under `key` (objects showing the same thing share one blob). When no object shows it
/// there already (`shown`, [`own_key`]), it takes the place of what is stored under the key. A file
/// stored without a preview, for want of memory ([`NO_PREVIEW_INKS`]), takes the one `s` has. So does a
/// file whose preview shows other color settings than the active ones or another pure black than that of
/// `s` ([`preview_black`]), and one that links to files, when the preview of `s` shows the active settings,
/// the black of the screen now and every linked file, and every object showing the key links to the same
/// folder as `s`.
pub(crate) fn store(d: &mut Document, s: &Source, (key, shown): (&str, bool)) {
    let active = cms::active();
    if key != s.key
        && let Some(new) = &s.blob.proxy
        && preview_shows(&s.key, new, &active) == Some(true)
    {
        note_preview_colors(key, new, &active);
    }
    if !shown {
        d.images.insert(key.to_owned(), s.blob.clone());
        return;
    }
    let blob = d.images.entry(key.to_owned()).or_insert_with(|| s.blob.clone());
    let Some(old) = &blob.proxy else {
        blob.proxy.clone_from(&s.blob.proxy);
        return;
    };
    let Some(new) = s.blob.proxy.as_ref().filter(|_| s.whole_preview) else { return };
    let shows_other = || preview_black(old) != preview_black(new) || preview_shows(key, old, &active) == Some(false);
    let outdated = if s.links { old != new } else { shows_other() };
    if !outdated || preview_shows(key, new, &active) != Some(true) || preview_black(new) != Some(vectorcraft_render::rich_black_on_screen()) {
        return;
    }
    let mut other_folder = false;
    super::super::links::with_brush_art(d).visit_placed(|_, p| {
        other_folder |= p.key == key && link_folder(&p.link.path) != s.folder;
    });
    if !other_folder && let Some(blob) = d.images.get_mut(key) {
        if blob.is_proxy() {
            *blob = s.blob.clone();
        } else {
            blob.proxy = Some(new.clone());
        }
    }
}

/// The previews of `d`'s placed documents of which nothing is known, as in a document just opened,
/// count as made with the color settings of `d` ([`preview_shows`]).
pub(crate) fn note_previews(d: &Document) {
    if d.images.values().all(|blob| blob.proxy.is_none()) {
        return;
    }
    let cms = super::super::colormgmt::doc_cms(d);
    let stored = super::super::links::with_brush_art(d);
    let mut seen = BTreeSet::new();
    stored.visit_placed(|_, p| {
        if seen.insert(p.key.as_str())
            && let Some(preview) = d.images.get(&p.key).and_then(saved_preview)
            && preview_shows(&p.key, preview, &cms).is_none()
        {
            note_preview_colors(&p.key, preview, &cms);
        }
    });
}

/// `d` as a file that stores the previews of its placed documents holds it: a preview made with other
/// color settings than those of `d` ([`preview_shows`]), or that records another pure black than the
/// screen shows ([`preview_black`]), is made again from the file, when the file's bytes are at hand, all
/// objects showing it link to one folder, and the caller can read every file it links to. Those are read
/// when no read of the file is kept in the color settings of `d`. A preview without a record, as earlier
/// versions made them, shows the color of the ink. For the sake of its black alone it is made again only
/// while a read of the file is kept ([`is_read`]), as the canvas keeps one that it draws.
pub(crate) fn with_current_previews(d: &Document) -> Cow<'_, Document> {
    if d.images.values().all(|blob| blob.proxy.is_none()) {
        return Cow::Borrowed(d);
    }
    let (cms, rich_black) = (super::super::colormgmt::doc_cms(d), vectorcraft_render::rich_black_on_screen());
    let stored = super::super::links::with_brush_art(d);
    // By key: the first object that shows the file, or None if the links span folders.
    let mut placed: BTreeMap<&str, Option<&PlacedDocument>> = BTreeMap::new();
    stored.visit_placed(|_, p| {
        placed
            .entry(p.key.as_str())
            .and_modify(|first| {
                if first.is_some_and(|first| link_folder(&first.link.path) != link_folder(&p.link.path)) {
                    *first = None;
                }
            })
            .or_insert(Some(p));
    });
    let shows_other_black = |p: &PlacedDocument, blob: &ImageBlob, preview: &[u8]| match preview_black(preview) {
        Some(rich) => rich != rich_black,
        None => rich_black && is_read(p, blob, &cms),
    };
    let mut out: Option<Document> = None;
    for (key, p) in placed {
        let Some(p) = p else { continue };
        let Some(blob) = d.images.get(key) else { continue };
        if !saved_preview(blob).is_some_and(|preview| preview_shows(key, preview, &cms) == Some(false) || shows_other_black(p, blob, preview)) {
            continue;
        }
        let Some(preview) = current_preview(p, blob, &cms, rich_black) else { continue };
        let blob = with_preview(blob, preview);
        out.get_or_insert_with(|| d.clone()).images.insert(key.to_owned(), blob);
    }
    out.map_or(Cow::Borrowed(d), Cow::Owned)
}

/// Whether a read of `p`'s file (`blob`) is kept in the color settings `cms`.
fn is_read(p: &PlacedDocument, blob: &ImageBlob, cms: &Arc<cms::Cms>) -> bool {
    full_bytes_cached(p, blob).is_some_and(|bytes| cms::with_active(cms.clone(), || read_cached_same_file(p, &bytes).is_some()))
}

/// Whether `read`, `depth` files deep, shows every file that its art links to, and so do the files placed
/// in it as deep as they are drawn, those in the art of the brushes, symbols and patterns it uses too
/// ([`used_images`]). What only an unused brush, symbol or pattern links to does not count. A used
/// image with only a preview counts as missing. For a placed document, try to read its file when
/// only a preview is stored, up to the drawing depth. At the drawing depth limit, a used placed
/// document with only a preview counts as missing. `seen` tracks each placed file by key and link
/// folder, with the least depth it was checked at: placed less deep, more of what it holds is drawn.
/// More than [`MAX_PLACED_READS`] distinct pairs count as not whole.
fn is_whole(read: &ReadDocument, depth: usize, seen: &mut BTreeMap<(String, String), usize>) -> bool {
    if read.is_stand_in() {
        return false;
    }
    let used = used_images(&read.doc, &read.art);
    let mut placed = BTreeMap::new();
    let mut add = |n: &Node| {
        if let NodeKind::PlacedDocument(p) = &n.kind
            && used.contains(&p.key)
        {
            placed.entry((p.key.clone(), link_folder(&p.link.path).to_owned())).or_insert_with(|| (**p).clone());
        }
    };
    walk_with_masks(&read.art, &mut add);
    super::super::links::with_brush_art(&read.doc).visit_placed(|n, _| add(n));
    let placed_keys: HashSet<_> = placed.keys().map(|(key, _)| key).collect();
    let at_depth_limit = depth + 1 >= MAX_DEPTH;
    if used.iter().any(|key| (at_depth_limit || !placed_keys.contains(key)) && read.doc.images.get(key).is_some_and(ImageBlob::is_proxy)) {
        return false;
    }
    if at_depth_limit {
        return true;
    }
    placed.into_iter().all(|(file, p)| {
        if seen.get(&file).is_some_and(|checked| *checked <= depth) {
            return true;
        }
        seen.insert(file, depth);
        let inner = || {
            let bytes = full_bytes(&p, read.doc.images.get(&p.key)?)?;
            read_cached_same_file(&p, &bytes).or_else(|| self::read(&p, &bytes))
        };
        seen.len() <= MAX_PLACED_READS && inner().is_some_and(|inner| is_whole(&inner, depth + 1, seen))
    })
}

/// The preview of `p`'s file (`blob`) in the color settings `cms`, with pure CMYK black as RGB black when
/// `rich_black` is set, made from the bytes at hand and remembered while the same reads of it and of the
/// files placed in it are kept. Otherwise it is made again, and the one remembered is given only if it
/// can't be made whole. `None` when there is neither.
fn current_preview(p: &PlacedDocument, blob: &ImageBlob, cms: &Arc<cms::Cms>, rich_black: bool) -> Option<Arc<Vec<u8>>> {
    /// A preview made lately, for the callers that may read the same files.
    struct Made {
        key: String,
        folder: String,
        caller: u64,
        colors: ColorsShown,
        /// Whether it shows pure CMYK black as RGB black.
        rich_black: bool,
        /// The plug-ins, fonts and stroke trimming it was drawn with.
        drawn_with: [u64; 3],
        read: Weak<ReadDocument>,
        /// The reads of the files placed in it ([`reads_revision`]).
        placed_reads: u64,
        preview: Arc<Vec<u8>>,
    }
    /// The most recent one last.
    static MADE: std::sync::Mutex<Vec<Made>> = std::sync::Mutex::new(Vec::new());
    /// The most bytes of previews remembered.
    const MOST_BYTES: usize = 64 << 20;
    // Entries are only pushed and removed: a panic while held leaves it whole.
    let made = || MADE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    let (folder, caller, colors) = (link_folder(&p.link.path), caller_number(), ColorsShown::of(cms));
    let drawn_with =
        [vectorcraft_render::effects::plugin_revision(), vectorcraft_text::shared_layout_inputs(), vectorcraft_doc::stroke_geometry::trim_key()];
    let of_this = |m: &Made| m.key == p.key && m.folder == folder && m.caller == caller && m.colors == colors && m.rich_black == rich_black;
    let is_it = |m: &&Made| of_this(m) && m.drawn_with == drawn_with;
    let remembered = made().iter().find(is_it).map(|m| (m.read.clone(), m.placed_reads, m.preview.clone()));
    let bytes = full_bytes_cached(p, blob);
    // Kept for when the file can't be read again whole.
    let mut last = None;
    if let Some((read, placed_reads, preview)) = remembered {
        let kept = cms::with_active(cms.clone(), || read_cached_same_file(p, bytes.as_ref()?));
        if placed_reads == reads_revision() && kept.as_ref().is_some_and(|kept| read.ptr_eq(&Arc::downgrade(kept))) {
            note_preview_colors(&p.key, &preview, cms);
            return Some(preview);
        }
        // A file it links to can have changed since a read that isn't kept any more, and a file placed in it
        // can have been read again.
        last = Some(preview);
    }
    let made_again = bytes.and_then(|bytes| {
        cms::with_active(cms.clone(), || {
            let whole = |read: &Arc<ReadDocument>| is_whole(read, 0, &mut BTreeMap::new());
            // The read kept for another buffer of the same bytes is the one that the canvas draws.
            let read = read_cached_same_file(p, &bytes).filter(whole).or_else(|| read(p, &bytes).filter(whole))?;
            // The files placed in it are read now.
            let placed_reads = reads_revision();
            let failed = vectorcraft_render::decode_failures();
            let preview = preview(&read.doc, &read.art, read.frame, rich_black)?;
            let whole = !vectorcraft_render::DecodeFailures::since(failed).no_memory_for_inks() && !vectorcraft_doc::cancel::is_cancelled();
            whole.then(|| (Arc::downgrade(&read), placed_reads, Arc::new(preview)))
        })
    });
    let Some((read, placed_reads, preview)) = made_again else {
        let last = last?;
        note_preview_colors(&p.key, &last, cms);
        return Some(last);
    };
    note_preview_colors(&p.key, &preview, cms);
    let mut made = made();
    // The new preview replaces the one for the same file, caller, colors and pure black.
    made.retain(|m| !of_this(m));
    let folder = folder.to_owned();
    made.push(Made { key: p.key.clone(), folder, caller, colors, rich_black, drawn_with, read, placed_reads, preview: preview.clone() });
    while made.iter().map(|m| m.preview.len()).sum::<usize>() > MOST_BYTES {
        made.remove(0);
    }
    Some(preview)
}

/// A new placed document of `d` showing `s` at 100%, where its art lies in the file.
pub(crate) fn node(d: &mut Document, s: &Source, link: LinkInfo, bounding: bool) -> Node {
    let (key, shown) = own_key(d, s, &link, |_| false);
    store(d, s, (&key, shown));
    let placed = PlacedDocument {
        link,
        key,
        bounding,
        page_box: s.page_box,
        width: s.frame.width(),
        height: s.frame.height(),
        xf: Affine::translate((s.frame.x0, s.frame.y0)),
        placement: PlacementOptions::default(),
    };
    read_own(d, s, &placed);
    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)))
}

/// Read what `placed`, an object of `d`, shows of `s`, so that its art is at hand: the read that gave `s`
/// is kept for the file's own key only, not for one with a copy number ([`own_key`]).
pub(crate) fn read_own(d: &Document, s: &Source, placed: &PlacedDocument) {
    if placed.key != s.key
        && let Some(blob) = d.images.get(&placed.key).filter(|blob| !blob.is_proxy())
    {
        read(placed, &blob.bytes);
    }
}

/// `d` for output, its links looked for from `base`: linked images and placed documents that keep
/// only their previews get their files back, else output as their previews, with a warning. The
/// warnings count all the art `d` stores, that of the stored brushes and hidden art too. An export
/// that leaves art out gives those of the art it draws
/// ([`crate::cmd::fonts::drawn_preview_warnings`]).
pub(crate) fn full_documents<'a>(d: &'a Document, base: LinkBase<'_>) -> (Cow<'a, Document>, Vec<String>) {
    let (full, mut warnings) = included_documents(d, base);
    warn_past_limits(&full, false, &mut warnings);
    join_preview_counts(&mut warnings);
    (full, warnings)
}

/// [`full_documents`] for a file that holds the placed files themselves ([`with_files_of`]): the
/// documents inside them that are past the limits of drawing are still in it, so they give no warning.
pub(in crate::cmd) fn included_documents<'a>(d: &'a Document, base: LinkBase<'_>) -> (Cow<'a, Document>, Vec<String>) {
    let (full, mut warnings) = full_documents_for(d, base, super::super::links::OutputArt::All);
    join_preview_counts(&mut warnings);
    (full, warnings)
}

/// The warnings that count linked images and placed documents output as their previews, or as nothing.
pub(in crate::cmd) const PREVIEW_COUNTS: [fn(usize, &mut Vec<String>); 5] = [
    super::super::links::warn_image_previews,
    super::super::links::warn_image_preview_limit,
    warn_placed_previews,
    warn_placed_preview_limit,
    warn_placed_without_file,
];

/// How many previews `warning` counts, if it is one that `tell` gives.
pub(in crate::cmd) fn previews_counted(tell: fn(usize, &mut Vec<String>), warning: &str) -> Option<usize> {
    let count = warning.split(' ').next()?.parse().ok()?;
    let mut told = Vec::new();
    tell(count, &mut told);
    told.iter().any(|text| text == warning).then_some(count)
}

/// Joins the warnings of each kind in [`PREVIEW_COUNTS`] into the first of them, which then counts the
/// previews of all: each placed file whose own links are looked for, and the limits of drawing, give theirs.
fn join_preview_counts(warnings: &mut Vec<String>) {
    for tell in PREVIEW_COUNTS {
        let counted = |w: &String| previews_counted(tell, w);
        let Some(first) = warnings.iter().position(|w| counted(w).is_some()) else { continue };
        let total: usize = warnings.iter().filter_map(counted).sum();
        warnings.retain(|w| counted(w).is_none());
        let mut joined = Vec::new();
        tell(total, &mut joined);
        warnings.splice(first..first, joined);
    }
}

/// Adds `added`, a warning about a copy of the document of `warnings` that the same file holds, unless it is
/// there. When both count previews of one kind ([`PREVIEW_COUNTS`]), only the larger count is kept.
pub(in crate::cmd) fn add_copy_warning(warnings: &mut Vec<String>, added: String) {
    for tell in PREVIEW_COUNTS {
        let Some(count) = previews_counted(tell, &added) else { continue };
        if let Some(told) = warnings.iter_mut().find(|w| previews_counted(tell, w).is_some()) {
            if previews_counted(tell, told) < Some(count) {
                *told = added;
            }
            return;
        }
    }
    if !warnings.contains(&added) {
        warnings.push(added);
    }
}

/// Adds the warning for the documents inside the placed files of `full`, a copy for output, that show
/// their previews because they are past the limits of drawing ([`Document::placed_past_limits`]).
/// `editable`: the copy's placed documents become groups. Only a file that holds a placed document is
/// looked through.
fn warn_past_limits(full: &Document, editable: bool, warnings: &mut Vec<String>) {
    use super::super::links::with_brush_art;

    let holds_placed = |read: &ReadDocument| {
        let mut held = false;
        walk_with_masks(&read.art, &mut |n| held |= matches!(n.kind, NodeKind::PlacedDocument(_)));
        held || with_brush_art(&read.doc).has_placed()
    };
    // An editable copy also has the template sublayers, which the art of a read leaves out.
    if !full.kept_placed_reads().any(|read| editable || holds_placed(read)) {
        return;
    }
    let _reads = full.use_prepared_placed_reads();
    let stored = with_brush_art(full);
    warn_placed_preview_limit(vectorcraft_brush::with_placed_brushes(&stored).placed_past_limits(editable), warnings);
}

/// Adds the warning for the placed files that `saved`, a document to save with the files it links to,
/// holds without files that they link to themselves: the saved file has the bytes of each placed file,
/// in which those are links with their previews. It counts links in template sublayers and in files placed
/// inside a placed file. It looks through each placed file and at most [`MAX_PLACED_READS`] files placed
/// inside them. A second warning counts the placed files of which it did not look through all.
pub(in crate::cmd) fn warn_links_not_included(saved: &Document, warnings: &mut Vec<String>) {
    let stored = super::super::links::with_brush_art(saved);
    let mut placed: BTreeMap<&str, &PlacedDocument> = BTreeMap::new();
    stored.visit_placed(|_, p| {
        placed.entry(p.key.as_str()).or_insert(p);
    });
    let mut left = MAX_PLACED_READS;
    let (mut lacking, mut unknown) = (0, 0);
    for p in placed.into_values() {
        let Some(blob) = saved.images.get(&p.key) else { continue };
        match lacks_linked_files(p, blob, &mut left) {
            Some(lacks) => lacking += usize::from(lacks),
            None => unknown += 1,
        }
    }
    match lacking {
        0 => {}
        1 => warnings.push(
            "1 placed document links to files that the saved file does not include: where they can't be found, their saved previews show".into(),
        ),
        n => warnings.push(format!(
            "{n} placed documents link to files that the saved file does not include: where they can't be found, their saved previews show"
        )),
    }
    match unknown {
        0 => {}
        1 => warnings
            .push("1 placed document may link to files that the saved file does not include: it could not be looked through completely".into()),
        n => warnings.push(format!(
            "{n} placed documents may link to files that the saved file does not include: they could not be looked through completely"
        )),
    }
}

/// Whether the art of `p`, whose file is stored as `blob`, or of a file placed in it links to a file of
/// which only the preview is stored. `Some(false)` when only the preview of `p` is stored. `None` when
/// none of the files looked through does, and others were not looked through: those past the number `left`,
/// those inside the most nested reads ([`Drawing`]) and those that cannot be opened.
fn lacks_linked_files(p: &PlacedDocument, blob: &ImageBlob, left: &mut usize) -> Option<bool> {
    if blob.is_proxy() {
        return Some(false);
    }
    let _drawing = Drawing::enter()?;
    // The stored bytes alone, with no linked file read.
    let opened = opened_document_art(p.link.name(), ((&blob.bytes).into(), None, PdfArtUse::Preview), None, p.page(), p.bounding, p.page_box, "draw");
    let mut opened = opened.ok()?;
    // The art of a read has no template sublayers of its layers, only those of its groups.
    let mut nodes = std::mem::take(&mut opened.nodes);
    let symbols = opened.doc.symbol_boxes();
    let on_page = |n: &Node| opened.clip.is_none_or(|page| super::reach(&symbols, n).is_some_and(|b| b.intersect(page).area() > 0.0));
    add_template_sublayers(&opened.source_layers, &on_page, &mut nodes);
    let art = group(nodes, opened.clip);
    let used = used_images(&opened.doc, &art);
    let images = &opened.doc.images;
    if used.iter().any(|key| images.get(key).is_some_and(ImageBlob::is_proxy)) {
        return Some(true);
    }
    let mut inner: BTreeMap<String, PlacedDocument> = BTreeMap::new();
    let mut add = |n: &Node| {
        if let NodeKind::PlacedDocument(p) = &n.kind
            && used.contains(&p.key)
        {
            inner.entry(p.key.clone()).or_insert_with(|| (**p).clone());
        }
    };
    walk_with_masks(&art, &mut add);
    super::super::links::with_brush_art(&opened.doc).visit_placed(|n, _| add(n));
    let mut all_looked_through = true;
    for p in inner.values() {
        let Some(blob) = images.get(&p.key) else { continue };
        let lacks = left.checked_sub(1).and_then(|rest| {
            *left = rest;
            lacks_linked_files(p, blob, left)
        });
        match lacks {
            Some(true) => return Some(true),
            Some(false) => {}
            None => all_looked_through = false,
        }
    }
    all_looked_through.then_some(false)
}

/// Adds to `nodes` the visible template sublayers `on_page` of the visible layers among `layers` that are
/// not templates themselves, and of the sublayers of these.
fn add_template_sublayers(layers: &[Arc<Node>], on_page: &impl Fn(&Node) -> bool, nodes: &mut Vec<Node>) {
    for layer in layers.iter().filter(|layer| super::placeable(layer)) {
        let NodeKind::Layer { children, .. } = &layer.kind else { continue };
        let templates = children.iter().filter(|child| child.visible && matches!(child.kind, NodeKind::Layer { template: true, .. }));
        nodes.extend(templates.filter(|template| on_page(template)).map(|template| (**template).clone()));
        add_template_sublayers(children, on_page, nodes);
    }
}

/// `original` with the files that `full`, its copy for output ([`full_documents`]), got back, for a file
/// that opens as `original` again: objects whose files are missing stay as they are and can be relinked.
/// A placed document that `full` shows as an image of a DCS file's plates keeps the preview it has: the
/// plates belong to that image, and no placed document can be read from them.
pub(in crate::cmd) fn with_files_of(original: &Document, full: &Document) -> Document {
    use super::super::links::with_brush_art;
    let mut shown = HashSet::new();
    with_brush_art(full).visit_stored(|n, _| {
        if let NodeKind::Image(im) = &n.kind {
            shown.insert(im.key.clone());
        }
    });
    let mut out = original.clone();
    out.images = full.images.clone();
    with_brush_art(original).visit_stored(|n, _| {
        if let NodeKind::PlacedDocument(p) = &n.kind
            && shown.contains(&p.key)
        {
            match original.images.get(&p.key) {
                Some(kept) => out.images.insert(p.key.clone(), kept.clone()),
                None => out.images.remove(&p.key),
            };
        }
    });
    out
}

/// [`full_documents`] for a copy whose placed documents become editable groups
/// ([`vectorcraft_format::placed_as_groups`]): the files linked in the template sublayers that
/// drawing leaves out of a placed file's art are found too. Linked images that keep only their
/// previews give a warning when `image_warnings` is set.
pub(in crate::cmd) fn editable_documents<'a>(d: &'a Document, base: LinkBase<'_>, image_warnings: bool) -> (Cow<'a, Document>, Vec<String>) {
    let (full, mut warnings) = full_documents_for(d, base, super::super::links::OutputArt::Editable { image_warnings });
    warn_past_limits(&full, true, &mut warnings);
    join_preview_counts(&mut warnings);
    (full, warnings)
}

fn full_documents_for<'a>(d: &'a Document, base: LinkBase<'_>, art: super::super::links::OutputArt<'_>) -> (Cow<'a, Document>, Vec<String>) {
    let (mut out, mut warnings) = super::super::links::full_linked_images(d, d, base);
    if !art.warns_of_images() {
        warnings.clear();
    }
    recover_placed(&mut out, d, d, base, &mut warnings, (None, PlacementPass::All), art);
    (out, warnings)
}

/// `d` for measuring its output: the placed documents that count in its size
/// ([`vectorcraft_render::encode::measured_placed_keys`]) get their files back as
/// [`full_documents`] gives them, looked for from `base`, and the files that only hidden art shows are
/// not opened. A linked image has the same box with its preview.
fn full_placed_documents<'a>(d: &'a Document, base: LinkBase<'_>) -> Cow<'a, Document> {
    with_placed_files_of(d, d, &vectorcraft_render::encode::measured_placed_keys(d), base)
}

/// `d` with the files of `links` back, some of those that the objects of `part` hold
/// ([`placed_links`]); `part` has some of the objects of `d`. Only the links in `part` are looked
/// through, from `base`, as when `part` is exported.
pub(crate) fn with_placed_files<'a>(d: &'a Document, part: &Document, links: &PlacedLinks, base: LinkBase<'_>) -> Cow<'a, Document> {
    with_placed_files_of(d, part, &links.keys().cloned().collect(), base)
}

/// The path, relative path and hash of the links to the file of each placed document, by its key, and
/// to equal files of other keys ([`equal_places`]), which share one list. A key has each of its links
/// there once, in the order the art holds them.
pub(crate) type PlacedLinks = BTreeMap<String, Rc<Vec<(String, Option<String>, Option<String>)>>>;

/// The links [`with_placed_files`] looks through for the files that the objects of `part` hold. No
/// file is opened.
pub(crate) fn placed_links(part: &Document) -> PlacedLinks {
    let held: BTreeSet<String> = vectorcraft_render::encode::held_placed_keys(part).into_iter().collect();
    let mut links = PlacedLinks::new();
    if held.is_empty() {
        return links;
    }
    let stored = super::super::links::with_brush_art(part);
    for keys in equal_places(&stored, &held).into_values() {
        let link = |p: &PlacedDocument| (p.link.path.clone(), p.link.relative.clone(), p.link.hash.clone());
        let list = Rc::new(keys.values().flatten().map(|p| link(p)).collect::<Vec<_>>());
        links.extend(keys.keys().filter(|key| held.contains(**key)).map(|key| ((*key).to_owned(), list.clone())));
    }
    links
}

/// `d` with the files of its placed documents of `keys` back, found through the links in `part`,
/// which are looked for from `base`.
fn with_placed_files_of<'a>(d: &'a Document, part: &Document, keys: &HashSet<String>, base: LinkBase<'_>) -> Cow<'a, Document> {
    let mut out = Cow::Borrowed(d);
    if !keys.is_empty() {
        let art = super::super::links::OutputArt::Placed(keys);
        recover_placed(&mut out, part, part, base, &mut vec![], (None, PlacementPass::All), art);
    }
    out
}

/// What `measure` finds of `d` as output draws it, with its placed files back, looked for from `base`
/// ([`full_placed_documents`]): the size of a page chosen before the encoder prepares the document.
pub(crate) fn measured_full<T>(d: &Document, base: LinkBase<'_>, measure: impl FnOnce(&Document) -> T) -> T {
    let full = full_placed_documents(d, base);
    let _reads = full.use_prepared_placed_reads();
    measure(&full)
}

/// SVG link output resolves readable image paths independently of saved-pixel recovery.
pub(in crate::cmd) fn full_documents_for_svg_links<'a>(
    d: &'a Document,
    base: LinkBase<'_>,
    checks: &super::super::links::SvgLinkChecks,
) -> (Cow<'a, Document>, Vec<String>) {
    use super::super::links::{OutputArt, output_linked_images};

    let art = OutputArt::AllWithReadableLinks(checks);
    let (mut out, mut warnings) = output_linked_images(d, d, base, art);
    recover_placed(&mut out, d, d, base, &mut warnings, (None, PlacementPass::All), art);
    (out, warnings)
}

/// Resolve the preview keys needed by `d` using links throughout `sources`. Return color warnings
/// from the image reads. Fallback warnings are collected from the sheets after layout.
pub(crate) fn full_print_documents<'a>(d: &'a Document, sources: &Document, base: LinkBase<'_>) -> (Cow<'a, Document>, Vec<String>) {
    use super::super::links::{OutputArt, ProfileNotes, output_linked_images};

    let colors = RefCell::new(ProfileNotes::default());
    let art = OutputArt::Print(&colors);
    let (mut out, mut warnings) = output_linked_images(d, sources, base, art);
    recover_placed(&mut out, d, sources, base, &mut warnings, (None, PlacementPass::All), art);
    (out, colors.into_inner().warnings())
}

#[derive(Default)]
struct PrimaryPlacements {
    loaded: Vec<(PlacedDocument, LoadedPlacedFile)>,
    limited: BTreeSet<String>,
    read_held: HashSet<String>,
}

enum PlacementPass<'a> {
    All,
    PrimaryOnly(&'a mut PrimaryPlacements),
    AfterPrimaries(PrimaryPlacements),
}

/// Placed documents that show equal files: by the key without its copy numbers, which equal files in
/// several folders have in common ([`own_key`]), then by key. Those of one key with the same link are
/// there once.
type EqualPlaces<'a> = BTreeMap<&'a str, BTreeMap<&'a str, Vec<&'a PlacedDocument>>>;

/// The placed documents that `d` stores of files equal to those of `keys`.
fn equal_places<'a>(d: &'a Document, keys: &BTreeSet<String>) -> EqualPlaces<'a> {
    use super::super::links::without_copy_numbers;

    let files: HashSet<&str> = keys.iter().map(|key| without_copy_numbers(key)).collect();
    let mut places = EqualPlaces::new();
    let mut seen = HashSet::new();
    d.visit_stored(|n, _| {
        let NodeKind::PlacedDocument(p) = &n.kind else { return };
        let file = without_copy_numbers(&p.key);
        if files.contains(file) && seen.insert((&p.key, &p.link.path, &p.link.relative, &p.link.hash)) {
            places.entry(file).or_default().entry(p.key.as_str()).or_default().push(p);
        }
    });
    places
}

/// The placed documents in `places` that show files equal to that of `key`, those of `key` itself first.
fn equal_files<'a>(places: &EqualPlaces<'a>, key: &str) -> impl Iterator<Item = &'a PlacedDocument> {
    let file = places.get(super::super::links::without_copy_numbers(key));
    let own = file.and_then(|keys| keys.get(key)).into_iter().flatten().copied();
    let others = file.into_iter().flatten().filter(move |(other, _)| **other != key).flat_map(|(_, placed)| placed.iter().copied());
    own.chain(others)
}

/// For the placed documents of `key`, whose own links lead to no file: an equal file that placed
/// documents of other keys in `places` link to, with one of those of `key`. The files that it links to
/// are looked for in the folder of `key` too ([`LoadedPlacedDocument::look_beside`]). At most
/// [`MAX_PLACED_READS`] of the others are looked through, with one allowance of reads. With
/// `remaining`, the allowance of an enclosing file, what is found joins `staged` instead.
fn load_equal_file<'a>(
    d: &Document,
    key: &str,
    places: &EqualPlaces<'a>,
    at: (LinkBase<'_>, OutputSearch),
    remaining: Option<&AtomicUsize>,
    art: super::super::links::OutputArt<'_>,
    staged: &mut PrimaryPlacements,
) -> Option<(&'a PlacedDocument, LoadedPlacedFile)> {
    let preview = d.images.get(key).filter(|blob| blob.is_proxy())?;
    let own = equal_files(places, key).next().filter(|p| p.key == key)?;
    let budget = AtomicUsize::new(MAX_PLACED_READS);
    let allowance = Some(remaining.unwrap_or(&budget));
    let mut exhausted = false;
    let mut others = equal_files(places, key).filter(|p| p.key != key);
    let found = others.by_ref().take(MAX_PLACED_READS).find_map(|p| load_placed_file(p, preview, at, allowance, art, &mut exhausted));
    exhausted |= found.is_none() && others.next().is_some();
    let file = found.map(|file| match file {
        LoadedPlacedFile::Document(mut file) => {
            file.look_beside(&own.link, at.0);
            LoadedPlacedFile::Document(file)
        }
        // Its link leads to the file that the plates were read with.
        plates @ LoadedPlacedFile::Plates(_) => plates,
    });
    match file {
        Some(file) if remaining.is_some() => staged.loaded.push((own.clone(), file)),
        Some(file) => return Some((own, file)),
        None if exhausted => {
            staged.limited.insert(key.to_owned());
        }
        None => {}
    }
    None
}

fn recover_placed(
    out: &mut Cow<'_, Document>,
    selected: &Document,
    sources: &Document,
    base: LinkBase<'_>,
    warnings: &mut Vec<String>,
    (remaining, pass): (Option<&AtomicUsize>, PlacementPass<'_>),
    art: super::super::links::OutputArt<'_>,
) {
    use super::super::links::{editing_brush_art, use_placed_sources, with_brush_art};

    let in_files = art.in_placed_files();
    let mut previews = BTreeSet::new();
    let mut recoverable = BTreeSet::new();
    let mut without_file = BTreeSet::new();
    with_brush_art(out).visit_stored_where(
        |n, mask, symbol_root| art.includes(n, mask, symbol_root),
        |n, _| {
            let NodeKind::PlacedDocument(p) = &n.kind else { return };
            let Some(blob) = out.images.get(&p.key) else {
                without_file.insert(p.key.clone());
                return;
            };
            recoverable.insert(p.key.clone());
            if blob.is_proxy() {
                previews.insert(p.key.clone());
            }
        },
    );
    let sources_with_brushes = with_brush_art(sources);
    let places = equal_places(&sources_with_brushes, &recoverable);
    let mut recovered = BTreeMap::new();
    let search = match &pass {
        PlacementPass::All => OutputSearch::All,
        PlacementPass::PrimaryOnly(_) => OutputSearch::Primary,
        PlacementPass::AfterPrimaries(_) => OutputSearch::Copies,
    };
    let (mut staged, primary) = match pass {
        PlacementPass::All => (PrimaryPlacements::default(), None),
        PlacementPass::PrimaryOnly(out) => (PrimaryPlacements::default(), Some(out)),
        PlacementPass::AfterPrimaries(staged) => (staged, None),
    };
    for (place, _) in &staged.loaded {
        recoverable.remove(&place.key);
    }
    let mut apply = |out: &mut Cow<'_, Document>, p: &PlacedDocument, file: LoadedPlacedFile| match file {
        LoadedPlacedFile::Document(file) => {
            if let Some(file) = finish_placed_file(*file, equal_files(&places, &p.key), base, warnings, remaining, in_files) {
                apply_placed_file(out, p, file, &mut recovered, &mut previews);
            }
        }
        LoadedPlacedFile::Plates(read) => {
            for note in super::dcs::swatch_notes(out, &read.1.blob.spot_plates()) {
                if !warnings.contains(&note) {
                    warnings.push(note);
                }
            }
            super::super::links::use_placed_plates(out.to_mut(), &p.key, *read);
            previews.remove(&p.key);
        }
    };
    {
        let mut tried = HashSet::new();
        for (source, outside) in [(selected, false), (sources, true)] {
            if recoverable.is_empty() || (outside && std::ptr::eq(selected, sources)) {
                break;
            }
            with_brush_art(source).visit_stored_where(
                |n, mask, symbol_root| outside || art.includes(n, mask, symbol_root),
                |n, _| {
                    let NodeKind::PlacedDocument(p) = &n.kind else { return };
                    if !recoverable.contains(&p.key)
                        || !tried.insert((p.key.clone(), p.link.path.clone(), p.link.relative.clone(), p.link.hash.clone()))
                    {
                        return;
                    }
                    let Some(blob) = out.images.get(&p.key) else { return };
                    if !blob.is_proxy() && !staged.read_held.insert(p.key.clone()) {
                        return;
                    }
                    let mut exhausted = false;
                    if let Some(file) = load_placed_file(p, blob, (base, search), remaining, in_files, &mut exhausted) {
                        recoverable.remove(&p.key);
                        if remaining.is_some() {
                            staged.loaded.push(((**p).clone(), file));
                        } else {
                            apply(out, p, file);
                        }
                    } else if exhausted {
                        staged.limited.insert(p.key.clone());
                    }
                },
            );
        }
        for key in std::mem::take(&mut recoverable) {
            if let Some((p, file)) = load_equal_file(out, &key, &places, (base, search), remaining, in_files, &mut staged) {
                apply(out, p, file);
            }
        }
    }
    if let Some(primary) = primary {
        *primary = staged;
        return;
    }
    for (p, file) in staged.loaded {
        apply(out, &p, file);
    }
    if !recovered.is_empty() {
        use_placed_sources(out.to_mut(), &recovered);
    }
    let warns = matches!(art, super::super::links::OutputArt::All | super::super::links::OutputArt::Editable { .. });
    if warns {
        warn_placed_without_file(without_file.len(), warnings);
    }
    if !previews.is_empty() {
        let mut limited = staged.limited;
        limited.retain(|key| previews.contains(key));
        if warns {
            warn_placed_previews(previews.len() - limited.len(), warnings);
            warn_placed_preview_limit(limited.len(), warnings);
        }
        editing_brush_art(out.to_mut(), |out| out.placed_as_previews(&previews));
        out.to_mut().mark_placed_preview_read_limit(limited);
    }
}

pub(in crate::cmd) fn warn_placed_previews(count: usize, warnings: &mut Vec<String>) {
    match count {
        0 => {}
        1 => warnings
            .push("1 placed document output as its preview: its file can't be found, or changed since it was read (relink or update it)".to_string()),
        n => warnings.push(format!(
            "{n} placed documents output as their previews: their files can't be found, or changed since they were read (relink or update them)"
        )),
    }
}

/// Warns that `count` placed documents are output as their previews, and left out where they have none.
pub(in crate::cmd) fn warn_placed_preview_limit(count: usize, warnings: &mut Vec<String>) {
    match count {
        0 => {}
        1 => warnings.push(
            "1 placed document output as its preview: the source search reached its read limit. A document without a preview is left out".into(),
        ),
        n => warnings.push(format!(
            "{n} placed documents output as their previews: the source search reached its read limit. Documents without a preview are left out"
        )),
    }
}

/// Warns that `count` placed documents show nothing, because the document they are in does not hold their
/// files.
pub(in crate::cmd) fn warn_placed_without_file(count: usize, warnings: &mut Vec<String>) {
    match count {
        0 => {}
        1 => warnings.push("1 placed document shows nothing: neither its file nor a preview of it is in the document (relink it)".into()),
        n => warnings.push(format!("{n} placed documents show nothing: neither their files nor previews of them are in the document (relink them)")),
    }
}

struct RecoveredFile {
    link: LinkInfo,
    blob: ImageBlob,
    art: (Document, Node, Rect),
}

fn apply_placed_file(
    out: &mut Cow<'_, Document>,
    p: &PlacedDocument,
    file: RecoveredFile,
    recovered: &mut BTreeMap<String, LinkInfo>,
    previews: &mut BTreeSet<String>,
) {
    let out = out.to_mut();
    out.keep_placed_read(p, file.blob.bytes.clone(), file.art);
    out.images.insert(p.key.clone(), file.blob);
    recovered.insert(p.key.clone(), file.link);
    previews.remove(&p.key);
}

/// What a placed document's file was read as for output.
enum LoadedPlacedFile {
    Document(Box<LoadedPlacedDocument>),
    /// A DCS file, which is an image of its plates.
    Plates(Box<(LinkInfo, fileio::RasterImage)>),
}

struct LoadedPlacedDocument {
    /// The files that the document links to are looked for from this link's path first.
    link: LinkInfo,
    /// Other paths of the document, whether or not it is there: its files are looked for from these next.
    others: Vec<String>,
    blob: ImageBlob,
    art: DocumentArt,
    remaining: usize,
    primaries: Option<PrimaryPlacements>,
}

impl LoadedPlacedDocument {
    /// Look for the files that this document links to also from the places that `original` names, the link of
    /// a placed document whose own file is missing. A file found there has to show what is stored of it, as
    /// one beside the file that was read does.
    fn look_beside(&mut self, original: &LinkInfo, base: LinkBase<'_>) {
        let mut known: HashSet<String> = self.others.iter().chain([&self.link.path]).cloned().collect();
        for place in super::super::links::stored_places(original, base) {
            if known.insert(place.clone()) {
                self.others.push(place);
            }
        }
    }
}

/// Read and validate the source together with its path. The general full-bytes cache can supply
/// bytes from another path and therefore can't tell where the source's relative links belong.
fn load_placed_file(
    p: &PlacedDocument,
    preview: &ImageBlob,
    (base, search): (LinkBase<'_>, OutputSearch),
    remaining: Option<&AtomicUsize>,
    art: super::super::links::OutputArt<'_>,
    exhausted: &mut bool,
) -> Option<LoadedPlacedFile> {
    let Some(_drawing) = Drawing::enter() else {
        *exhausted = true;
        return None;
    };
    let budget = AtomicUsize::new(vectorcraft_doc::placed_document::MAX_PLACED_READS);
    let remaining = remaining.unwrap_or(&budget);
    let (link, bytes) = if preview.is_proxy() {
        let (path, file) = verified_placed_file(p, preview, base, search, remaining, exhausted)?;
        let link = LinkInfo { path, hash: Some(file.hash), size: Some(file.bytes.len() as u64), modified: file.modified, ..p.link.clone() };
        (link, file.bytes)
    } else {
        (p.link.clone(), preview.bytes.clone())
    };
    if preview.is_proxy() && p.link.hash.is_none() && p.link.size.is_none() && super::dcs::is_dcs(&bytes) {
        let read = super::super::links::read_placed_plates(&bytes, link).ok()?;
        return Some(LoadedPlacedFile::Plates(Box::new(read)));
    }
    let name = link.name();
    #[cfg(test)]
    OUTPUT_LOADS.with_borrow_mut(|keys| keys.push(p.key.clone()));
    // Inspect the saved bytes directly. The canvas loader may have already followed other files.
    let editable = matches!(art, super::super::links::OutputArt::Editable { .. });
    let usage = if editable { PdfArtUse::Editable } else { PdfArtUse::Preview };
    let mut opened = opened_document_art(name, ((&bytes).into(), None, usage), None, p.page(), p.bounding, p.page_box, "draw").ok()?;
    opened.doc.layers.push(Arc::new(group(std::mem::take(&mut opened.nodes), opened.clip)));
    // Files linked only in the template sublayers that drawing leaves out are not looked for.
    if !editable {
        opened.doc = match opened.doc.without_template_sublayers() {
            Cow::Borrowed(_) => opened.doc,
            Cow::Owned(drawn) => drawn,
        };
    }
    let needs_images =
        opened.doc.images.values().any(|blob| {
            blob.is_proxy() || (matches!(art, super::super::links::OutputArt::AllWithReadableLinks(_)) && !blob.plate_files().is_empty())
        });
    if !preview.is_proxy() && !needs_images && !opened.recovered_type_sizes {
        let mut nested = false;
        super::super::links::with_brush_art(&opened.doc).visit_stored_where(
            |n, mask, symbol_root| art.includes(n, mask, symbol_root),
            |n, _| nested |= matches!(n.kind, NodeKind::PlacedDocument(_)),
        );
        if !nested {
            return None;
        }
    }
    let blob = ImageBlob { mime: mime(name, &bytes).into(), bytes, proxy: preview.proxy.clone(), file_font: Default::default() };
    let (others, remaining) = (vec![], remaining.load(Ordering::Relaxed));
    Some(LoadedPlacedFile::Document(Box::new(LoadedPlacedDocument { link, others, blob, art: opened, remaining, primaries: None })))
}

/// Finish the primary-only traversal of all readable descendants before searching beside any
/// enclosing copy. The retained reads and the copy pass share the same per-placement allowance.
fn stage_primary_placements(
    doc: &Document,
    sources: &Document,
    link: &LinkInfo,
    remaining: &AtomicUsize,
    art: super::super::links::OutputArt<'_>,
) -> PrimaryPlacements {
    let mut staged = PrimaryPlacements::default();
    let base = LinkBase::file(Some(&link.path));
    recover_placed(&mut Cow::Borrowed(doc), doc, sources, base, &mut Vec::new(), (Some(remaining), PlacementPass::PrimaryOnly(&mut staged)), art);
    for (_, file) in &mut staged.loaded {
        let LoadedPlacedFile::Document(child) = file else { continue };
        if let Some(_drawing) = Drawing::enter() {
            let doc = &child.art.doc;
            let mut sources = doc.clone();
            sources.layers.clone_from(&child.art.source_layers);
            child.primaries = Some(stage_primary_placements(doc, &sources, &child.link, remaining, art));
        }
    }
    staged
}

fn finish_placed_file<'c>(
    file: LoadedPlacedDocument,
    copies: impl Iterator<Item = &'c PlacedDocument> + Send,
    base: LinkBase<'_>,
    warnings: &mut Vec<String>,
    remaining: Option<&AtomicUsize>,
    art: super::super::links::OutputArt<'_>,
) -> Option<RecoveredFile> {
    use super::super::links::{OutputImageCache, output_linked_images_with_cache};

    let _drawing = Drawing::enter()?;
    let LoadedPlacedDocument { link, others, blob, art: opened, remaining: saved_remaining, primaries } = file;
    let budget = AtomicUsize::new(saved_remaining);
    let remaining = remaining.unwrap_or(&budget);
    let mut source = opened.doc;
    let mut sources = source.clone();
    sources.layers = opened.source_layers;
    let primaries = primaries.unwrap_or_else(|| stage_primary_placements(&source, &sources, &link, remaining, art));
    let prepared = {
        let limited = AtomicBool::new(false);
        let known = others.iter().chain([&link.path]).cloned().collect();
        let candidates = verified_copy_paths(copies, known, &blob.bytes, base, remaining, &limited);
        let copies = Mutex::new((others, candidates.fuse()));
        let alternate = |index| {
            let mut held = copies.lock().unwrap_or_else(PoisonError::into_inner);
            let (paths, candidates) = &mut *held;
            if index == paths.len() {
                if let Some(path) = candidates.next() {
                    paths.push(path);
                } else if base.alternate.is_some_and(|parent| parent.limited.load(Ordering::Relaxed)) {
                    limited.store(true, Ordering::Relaxed);
                }
            }
            paths.get(index).cloned()
        };
        let base = LinkBase { alternate: Some(AlternatePaths { get: &alternate, limited: &limited }), ..LinkBase::file(Some(&link.path)) };
        let mut images = OutputImageCache::for_art(art);
        let (mut prepared, _) = output_linked_images_with_cache(&source, &sources, base, true, art, OutputSearch::Primary, &mut images);
        images.finish_primary();
        recover_placed(&mut prepared, &source, &sources, base, warnings, (Some(remaining), PlacementPass::AfterPrimaries(primaries)), art);
        let (with_copies, image_warnings) = output_linked_images_with_cache(&prepared, &sources, base, true, art, OutputSearch::Copies, &mut images);
        warnings.extend(image_warnings);
        match with_copies {
            Cow::Borrowed(_) => prepared,
            Cow::Owned(output) => Cow::Owned(output),
        }
    };
    if let Cow::Owned(prepared) = prepared {
        source = prepared;
    }
    let art = Arc::unwrap_or_clone(source.layers.pop()?);
    let (source, art) = for_drawing(source, art);
    let (source, art) = source.read_with_open_fills_hidden(art);
    Some(RecoveredFile { link, blob, art: (source, art, opened.frame) })
}

/// Search beside a copy only after a nested link has exhausted the parent's own paths. Both the
/// copy's saved relative path and its original absolute path can identify the same source bytes.
/// The paths in `tried` are not given.
fn verified_copy_paths<'a, 'c: 'a>(
    copies: impl Iterator<Item = &'c PlacedDocument> + Send + 'a,
    mut tried: HashSet<String>,
    bytes: &'a Arc<Vec<u8>>,
    base: LinkBase<'a>,
    remaining: &'a AtomicUsize,
    limited: &'a AtomicBool,
) -> impl Iterator<Item = String> + 'a {
    use super::super::links::{places, watch_output_file, watch_output_hash};
    use vectorcraft_doc::placed_document::{keep_file_for_output, note_path_hash_for_output};

    let hash = OnceLock::new();
    copies
        .flat_map(move |p| places(&p.link, base))
        .filter(move |candidate| tried.insert(candidate.clone()))
        .map_while(move |candidate| {
            let Some(next) = remaining.load(Ordering::Relaxed).checked_sub(1) else {
                limited.store(true, Ordering::Relaxed);
                return None;
            };
            remaining.store(next, Ordering::Relaxed);
            watch_output_file(&candidate);
            let shared = || hash.get_or_init(|| hash_bytes(bytes));
            if other_file_for_output(&candidate, |size, read| size == bytes.len() as u64 && read == shared()) {
                return Some(None);
            }
            let Some(copy) = linked_file(&candidate) else { return Some(None) };
            let verified = copy.bytes == *bytes;
            // A rejected copy can become eligible while keeping the same file metadata.
            // All verified copies share the fingerprint of the enclosing document.
            let fingerprint = || {
                let hash = if verified { shared() } else { copy.fingerprint() };
                hash.clone()
            };
            let size = copy.bytes.len() as u64;
            note_path_hash_for_output(&candidate, size, fingerprint);
            watch_output_hash(&candidate, size, fingerprint);
            if verified {
                keep_file_for_output(&candidate, || LinkedFile { bytes: bytes.clone(), hash: fingerprint(), modified: copy.modified });
            }
            Some(verified.then_some(candidate))
        })
        .flatten()
}

fn verified_placed_file(
    p: &PlacedDocument,
    preview: &ImageBlob,
    base: LinkBase<'_>,
    search: OutputSearch,
    remaining: &AtomicUsize,
    exhausted: &mut bool,
) -> Option<(String, LinkedFile)> {
    use super::super::links::{follow_from, matches_image_key, unread_preview_key, watch_output_hash};
    use vectorcraft_doc::placed_document::{keep_file_for_output, note_path_hash_for_output};

    let original = follow_from(&p.link.path, base.doc, base.doc, fileio::document_path);
    let unread =
        unread_preview_key(&p.link, &preview.bytes).is_some_and(|key| matches_image_key(&p.key, &key_for(&key, p.page(), p.bounding, p.page_box)));
    let mut seen = HashSet::new();
    for path in search.places(&p.link, base).filter(|path| seen.insert(path.clone())) {
        let Some(next) = remaining.load(Ordering::Relaxed).checked_sub(1) else {
            *exhausted = true;
            return None;
        };
        remaining.store(next, Ordering::Relaxed);
        super::super::links::watch_output_file(&path);
        // A file replaced on disk is not the one of any other page placed from it either.
        if p.link.hash.as_ref().is_some_and(|expected| other_file_for_output(&path, |_, read| read == expected)) {
            continue;
        }
        let Some(file) = linked_file(&path).map(|file| file.for_output()) else { continue };
        let size = file.bytes.len() as u64;
        watch_output_hash(&path, size, || file.hash.clone());
        note_path_hash_for_output(&path, size, || file.hash.clone());
        if p.link.hash.as_ref().is_none_or(|h| h == &file.hash)
            && ((unread && original.as_deref() == Some(path.as_str()))
                || matches_image_key(
                    &p.key,
                    &document_key(&fileio::file_name(&path), &file.bytes, file.hash.clone(), p.page(), p.bounding, p.page_box),
                ))
        {
            keep_file_for_output(&path, || file.clone());
            return Some((path, file));
        }
    }
    *exhausted = search != OutputSearch::Primary && base.alternate.is_some_and(|alternate| alternate.limited.load(Ordering::Relaxed));
    None
}

/// Placed document `id` of `d` replaced by an editable copy of its art, as placing its file
/// without Link gives (its resources joining `d`, renamed where `d` uses a name for something
/// else), keeping the object's id, place, name, transparency and effects, but for the visible
/// Pathfinder effects, which would combine the art, unless its 3D effect builds faces for them
/// ([`settle_object_pieces`](vectorcraft_render::effects::settle_object_pieces)), and for the fills and
/// strokes of its own, which a placed document does not draw: Break Link and Object › Expand. In a
/// clipping path, the copy of a document placed at the bounds of its art is clipped to its frame, so
/// the path clips to the same region ([`Document::stored_in_clipping_path`]).
/// A placed document in opacity-mask art or in the art of a symbol, graph design or pattern is
/// replaced where it is stored. Art that nests too deep there is merged or left out, as placing
/// does, and `warnings` get the notes of that, each once. Random Transform
/// effects keep the results they have on the canvas ([`vectorcraft_flatten::placed::settle_random`]).
pub(crate) fn expand(d: &mut Document, id: NodeId, warnings: &mut Vec<String>, cmd: &str) -> Result<()> {
    let mut passes = Passes { warnings: std::mem::take(warnings), ..Default::default() };
    let done = expand_all(d, &[id], &mut passes, cmd, |_, _| Ok(()));
    *warnings = passes.warnings;
    done
}

/// What the [`expand_all`] calls of one command share, and what to do about paint.
#[derive(Default)]
pub(crate) struct Passes {
    /// What they have taken of the limits on fitting the symbols of each file, by the file's
    /// [`file_id`].
    spent: BTreeMap<(String, String), super::symbols::Spent>,
    /// The notes of art that nested too deep, and of type that can flow around art of another layer, each once.
    pub(crate) warnings: Vec<String>,
    /// Refuse a placed document that shows and whose own paint the faces of a 3D effect can follow,
    /// instead of dropping that paint, and a change to what the groups around the documents paint.
    pub(crate) discard_paint: bool,
    /// The placed documents and blends that Object › Expand leaves as they are.
    pub(crate) kept: HashSet<NodeId>,
}

impl Passes {
    pub(crate) fn new(discard_paint: bool) -> Self {
        Self { discard_paint, ..Self::default() }
    }
}

/// [`expand`] for each of `ids`. A file they show is read once, its symbols are fitted to all of
/// its copies together ([`super::symbols::fit_all`]), and its resources join `d` once. The limits
/// on fitting the symbols of a file include what the earlier calls with `passes` fitted. Before the
/// symbols of a file are fitted and its copies are made, `charge` gets each object that shows the
/// file and the number of objects its copy adds, and an error it returns ends the command. It gets the
/// object again with the objects that the art of effects adds to the copy when it is placed.
pub(crate) fn expand_all(
    d: &mut Document,
    ids: &[NodeId],
    passes: &mut Passes,
    cmd: &str,
    mut charge: impl FnMut(NodeId, usize) -> Result<()>,
) -> Result<()> {
    // The objects that show each file, in the order of the first of them.
    let mut files: Vec<Vec<NodeId>> = vec![];
    let mut known = BTreeMap::new();
    for &id in ids {
        let file = *known.entry(file_id(placed_document(d, id, cmd)?)).or_insert(files.len());
        if file == files.len() {
            files.push(vec![]);
        }
        files[file].push(id);
    }
    d.keep_envelope_sources(ids, |d| files.iter().try_for_each(|copies| expand_copies(d, copies, passes, cmd, &mut charge)))
}

fn placed_document<'d>(d: &'d Document, id: NodeId, cmd: &str) -> Result<&'d PlacedDocument> {
    match &d.stored_node(id).ok_or(EngineError::NoNode(id))?.0.kind {
        NodeKind::PlacedDocument(p) => Ok(p),
        _ => Err(bad(cmd, format!("object {} is not a placed document", id.0))),
    }
}

/// What tells the file that `p` shows, and the part of it, from others: its key and path.
fn file_id(p: &PlacedDocument) -> (String, String) {
    (p.key.clone(), p.link.path.clone())
}

/// [`expand_all`] for `ids` that show one file.
fn expand_copies(
    d: &mut Document,
    ids: &[NodeId],
    passes: &mut Passes,
    cmd: &str,
    charge: &mut impl FnMut(NodeId, usize) -> Result<()>,
) -> Result<()> {
    vectorcraft_doc::cancel::check()?;
    let Some(&first) = ids.first() else { return Ok(()) };
    let p = placed_document(d, first, cmd)?;
    let blob = d.images.get(&p.key).ok_or_else(|| bad(cmd, format!("object {} has lost its file's contents: relink it", first.0)))?;
    let bytes = vectorcraft_doc::placed_document::full_bytes(p, blob)
        .ok_or_else(|| bad(cmd, format!("{} can't be read, or changed since it was read: relink or update it first", p.link.path)))?;
    let DocumentArt { doc: mut src, mut nodes, clip, frame, flows_between_layers, .. } = opened_document_art(
        p.link.name(),
        ((&bytes).into(), None, PdfArtUse::Editable),
        Some(LinkBase::file(Some(&p.link.path))),
        p.page(),
        p.bounding,
        p.page_box,
        cmd,
    )?;
    drop(bytes);
    if flows_between_layers && !passes.warnings.iter().any(|w| w == FLOWS_BETWEEN_LAYERS) {
        passes.warnings.push(FLOWS_BETWEEN_LAYERS.to_owned());
    }
    let random_blend_refused = vectorcraft_flatten::placed::settle_random(&mut nodes);
    let spent = passes.spent.entry(file_id(p)).or_default();
    // The transforms the copies are placed by, and the one of each copy.
    let mut placements: Vec<Affine> = vec![];
    let mut known = BTreeMap::new();
    let mut copies = vec![];
    let objects: usize = nodes.iter().map(Node::count_with_masks).sum();
    for &id in ids {
        let m = placed_document(d, id, cmd)?.art_xf(frame).ok_or_else(|| bad(cmd, format!("object {} has no size", id.0)))?;
        let at = *known.entry(m.as_coeffs().map(f64::to_bits)).or_insert(placements.len());
        if at == placements.len() {
            placements.push(m);
        }
        // A clipping path clips by the frame, not by the shapes of the art.
        let clip = clip.or_else(|| d.stored_in_clipping_path(id).then_some(frame));
        charge(id, objects + usize::from(clip.is_some()))?;
        copies.push((id, at, clip));
    }
    let mut fitted = super::symbols::fit_all(&mut src, &mut nodes, &placements, spent, cmd)?;
    let definition_blend_refused = fitted.adopt(d, &src, &mut nodes, cmd)?;
    vectorcraft_flatten::placed::note_random_blend_refused(&mut passes.warnings, random_blend_refused || definition_blend_refused);
    let mut dimensions = false;
    for node in &nodes {
        node.walk(&mut |n| dimensions |= n.extras().dimension.is_some());
    }
    let fitted_objects: usize = nodes.iter().map(Node::count_with_masks).sum();
    // The depths at which the art is within the nesting caps.
    let mut fits = BTreeSet::new();
    for (id, at, clip) in copies {
        vectorcraft_doc::cancel::check()?;
        let (children, threads) = super::copies(d, &src, &nodes, &src.text_threads);
        let mut art: Vec<Node> = children.into_iter().map(Arc::unwrap_or_clone).collect();
        fitted.show(at, &mut art);
        let mut children: Vec<Arc<Node>> = art.into_iter().map(Arc::new).collect();
        if let Some(r) = clip {
            children.insert(0, Arc::new(super::clip_path(d.alloc_id(), r)));
        }
        let art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: clip.is_some() });
        // The group, its clipping path and the art as read.
        let planned = 1 + usize::from(clip.is_some()) + fitted_objects;
        let (made, inks) = noting_inks(|| vectorcraft_flatten::placed::place_art(d, id, art, placements[at]));
        let (mut art, strokes_kept) = made?;
        vectorcraft_flatten::placed::note_strokes_kept(&mut passes.warnings, strokes_kept);
        inks.add_to(&mut passes.warnings);
        // Stretched strokes are outlines now, and paths whose effects can't follow the placement are the
        // art of the effects.
        charge(id, art.count_with_masks().saturating_sub(planned))?;
        art.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
        let mut out = d.stored_node(id).map(|(n, _)| Node::clone(n)).ok_or(EngineError::NoNode(id))?;
        if passes.discard_paint {
            discard_own_paint(&mut out, PaintScope::of(d, id))?;
        } else {
            clear_own_paint(&mut out);
        }
        let placed = out.clone();
        out.take_effects_as_group(&placed);
        // The parts of a placed document never knock each other out.
        out.knockout = vectorcraft_doc::live::group_knockout(&out, d.stored_in_knockout_group(id));
        out.kind = art.kind;
        out.drop_marks_of_other_kinds();
        if let Some(depth) = d.stored_depth(id)
            && !fits.contains(&depth)
            && !super::limit_placed(d, &mut out, depth, &mut passes.warnings)?
        {
            fits.insert(depth);
        }
        vectorcraft_render::effects::settle_object_pieces(d, &mut out, d.stored_in_clipping_path(id));
        replace_placed(d, out, dimensions)?;
        // Threads join frames of the layers only, not of art stored elsewhere.
        if d.node(id).is_some() {
            d.text_threads.extend(threads);
        }
    }
    Ok(())
}

/// Replace the art in its existing slot, preserving the positions of its siblings.
fn replace_placed(d: &mut Document, out: Node, dimensions: bool) -> Result<()> {
    let id = out.id;
    if d.node(id).is_none() {
        *d.stored_node_mut(id).ok_or(EngineError::NoNode(id))? = out;
        return Ok(());
    }
    let (par, index, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
    if needs_reinsert(d, par, index) {
        d.remove(id)?;
        d.insert(par, index, out)?;
        return Ok(());
    }
    let dimension = dimensions || out.extras().dimension.is_some();
    // Document::reid_connector_parts notes the connectors in the copied art. The root keeps its extras.
    let connector = out.extras().connector.is_some();
    *d.stored_node_mut(id).ok_or(EngineError::NoNode(id))? = out;
    d.dimensions |= dimension;
    d.connectors |= connector;
    Ok(())
}

/// Whether removal must check a Repeater boundary or insertion may move art below ruler guides.
fn needs_reinsert(d: &Document, parent: Option<NodeId>, index: usize) -> bool {
    if let Some(p) = parent.and_then(|id| d.node(id)) {
        if matches!(&p.kind, NodeKind::Repeat(r) if r.boundary().is_some() && index == r.source.len().saturating_sub(1)) {
            return true;
        }
        if matches!(p.kind, NodeKind::Compound { .. }) {
            let above = d.parent_of(p.id).and_then(|id| d.node(id));
            if matches!(above.map(|n| &n.kind), Some(NodeKind::Repeat(r)) if r.boundary().is_some_and(|b| b.id == p.id)) {
                return true;
            }
        }
    }
    index.checked_sub(1).and_then(|i| d.children(parent)?.get(i)).is_some_and(|n| n.is_ruler_guide())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use craft_geom::{Affine, Rect};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::placed_document::{KnownFiles, MAX_DEPTH, OutputReads, prime_with_inks, read, unread_links};
    use vectorcraft_doc::{
        Appearance, Document, ImageBlob, ImageObject, LinkInfo, Node, NodeId, NodeKind, OpacityMask, PageBox, PlacedDocument, PlacementOptions,
    };

    use super::{
        LINKED_TRIES, LinkBase, MIME, add_copy_warning, is_whole, links_files, placed_links, verified_copy_paths, warn_placed_preview_limit,
        warn_placed_previews,
    };
    use crate::tests_links::Folder;

    /// The warnings of a copy in the same file join those that are there: of one kind of preview the larger
    /// count stays, and another warning is added once.
    #[test]
    fn a_warning_of_a_copy_keeps_the_larger_count_of_previews() {
        let limits = |counts: &[usize]| {
            let mut told = Vec::new();
            counts.iter().for_each(|&n| warn_placed_preview_limit(n, &mut told));
            told
        };
        for (page, copy, kept) in [(2, 1, 2), (1, 3, 3), (2, 2, 2)] {
            let mut warnings = limits(&[page]);
            limits(&[copy]).into_iter().for_each(|w| add_copy_warning(&mut warnings, w));
            assert_eq!(warnings, limits(&[kept]), "{page} and {copy}");
        }
        let mut warnings = limits(&[1]);
        let mut missing = Vec::new();
        warn_placed_previews(1, &mut missing);
        for _ in 0..2 {
            add_copy_warning(&mut warnings, missing[0].clone());
        }
        assert_eq!(warnings, [limits(&[1]), missing].concat());
    }

    /// A file placed in an opacity mask or in the art of a brush that a stroke uses counts as the others
    /// do, and one that only an unused brush holds does not count.
    #[test]
    fn a_placement_with_a_missing_link_in_a_mask_or_a_brush_is_not_whole() {
        let placement = |name: &str| PlacedDocument {
            link: LinkInfo::new(format!("{name}.vectorcraft")),
            key: name.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        };
        let inner = placement("is-whole-inner");
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);

        let mut inner_doc = Document::new(40.0, 20.0);
        let mut photo = ImageBlob::new("image/png", crate::tests_links::png(1, 1, crate::tests_links::RED));
        photo.proxy = Some(photo.bytes.clone());
        inner_doc.images.insert("photo".into(), photo);
        let image = Node::new(
            NodeId(1),
            NodeKind::Image(Box::new(ImageObject {
                key: "photo".into(),
                width: 1,
                height: 1,
                xf: Affine::IDENTITY,
                link: Some(LinkInfo::new("missing.png")),
                placement: PlacementOptions::default(),
                pixels: None,
            })),
        );
        let inner_blob = ImageBlob::new(MIME, b"inner placement".to_vec());
        prime_with_inks(&inner, inner_blob.bytes.clone(), None, (inner_doc, image, frame));
        assert_eq!(unread_links(&read(&inner, &inner_blob.bytes).unwrap().doc), 1);

        for (place, whole) in [("mask", false), ("brush", false), ("unused brush", true), ("nothing", true)] {
            let mut doc = Document::new(40.0, 20.0);
            doc.images.insert(inner.key.clone(), inner_blob.clone());
            let placed = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(inner.clone())));
            let mut art = Node::group(NodeId(3), vec![]);
            match place {
                "mask" => art.extras_mut().mask = Some(Box::new(OpacityMask::new(placed, true))),
                "brush" | "unused brush" => {
                    if place == "brush" {
                        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
                        look.stroke_mut().unwrap().brush = Some("Dots".into());
                        let line = Node::path(NodeId(4), craft_geom::shapes::line((0.0, 10.0).into(), (40.0, 10.0).into()), look);
                        art = Node::group(NodeId(3), vec![Arc::new(line)]);
                    }
                    let scatter = Scatter { art: placed, ..Default::default() };
                    vectorcraft_brush::store(&mut doc, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(scatter) }]);
                }
                _ => {}
            }
            let outer = placement(&format!("is-whole-outer-{place}"));
            let bytes = Arc::new(format!("outer art, {place}").into_bytes());
            let outer_read = prime_with_inks(&outer, bytes, None, (doc, art, frame));
            assert_eq!(is_whole(&outer_read, 0, &mut BTreeMap::new()), whole, "the file is placed in: {place}");
        }
    }

    fn placement(key: &str) -> PlacedDocument {
        PlacedDocument {
            link: LinkInfo::new(format!("{key}.vectorcraft")),
            key: key.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        }
    }

    /// The name and the bytes of a placed file, which are no document.
    fn file(name: &str) -> (String, ImageBlob) {
        (name.into(), ImageBlob::new(MIME, format!("the file {name}").into_bytes()))
    }

    /// Reads `file` as art that shows the placed files `inner` over a square in `color`. The bytes can't be
    /// read again, so the caller holds the read.
    fn prime_file(file: &(String, ImageBlob), inner: &[&(String, ImageBlob)], color: Color) -> Arc<vectorcraft_doc::placed_document::ReadDocument> {
        let mut doc = Document::new(40.0, 20.0);
        let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        let mut art = vec![Arc::new(Node::path(NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), look))];
        for (i, (name, blob)) in inner.iter().enumerate() {
            doc.images.insert(name.clone(), blob.clone());
            art.push(Arc::new(Node::new(NodeId(2 + i as u64), NodeKind::PlacedDocument(Box::new(placement(name))))));
        }
        let read = (doc, Node::group(NodeId(100), art), Rect::new(0.0, 0.0, 40.0, 20.0));
        prime_with_inks(&placement(&file.0), file.1.bytes.clone(), None, read)
    }

    /// A file placed at the drawing depth limit is looked into when it is also placed less deep, whichever
    /// is found first.
    #[test]
    fn a_file_placed_less_deep_too_is_checked_for_what_it_shows_there() {
        for (deep, shared) in [("a", "m"), ("z", "m")] {
            let named = |part: &str| file(&format!("depth-{deep}-{part}"));
            let chain: Vec<_> = (1..MAX_DEPTH - 1).map(|i| named(&format!("{deep}{i}"))).collect();
            let (shared, inner) = (named(shared), named("inner"));
            let mut missing = Document::new(40.0, 20.0);
            missing.images.insert("photo".into(), {
                let mut photo = ImageBlob::new("image/png", crate::tests_links::png(1, 1, crate::tests_links::RED));
                photo.proxy = Some(photo.bytes.clone());
                photo
            });
            let image = ImageObject {
                key: "photo".into(),
                width: 1,
                height: 1,
                xf: Affine::IDENTITY,
                link: Some(LinkInfo::new("missing.png")),
                placement: PlacementOptions::default(),
                pixels: None,
            };
            let image = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
            let photo = (missing, image, Rect::new(0.0, 0.0, 40.0, 20.0));
            let mut held = vec![prime_with_inks(&placement(&inner.0), inner.1.bytes.clone(), None, photo)];
            held.push(prime_file(&shared, &[&inner], Color::BLACK));
            for (i, link) in chain.iter().enumerate() {
                held.push(prime_file(link, &[chain.get(i + 1).unwrap_or(&shared)], Color::BLACK));
            }
            let only_deep = prime_file(&named("only-deep"), &[&chain[0]], Color::BLACK);
            assert!(is_whole(&only_deep, 0, &mut BTreeMap::new()), "CONTROL {deep}: past the depth limit the photo is not drawn");
            let both = prime_file(&named("both"), &[&chain[0], &shared], Color::BLACK);
            assert!(!is_whole(&both, 0, &mut BTreeMap::new()), "{deep}: the photo is drawn");
        }
    }

    /// A preview is made again once a file placed in it is read again, and is the remembered one until then.
    #[test]
    fn a_remembered_preview_follows_a_new_read_of_a_file_placed_in_it() {
        let (outer, inner) = (file("preview-outer"), file("preview-inner"));
        let first = prime_file(&inner, &[], Color::rgb(1.0, 0.0, 0.0));
        let _kept = prime_file(&outer, &[&inner], Color::BLACK);
        let cms = vectorcraft_color::cms::active();
        let now = || super::current_preview(&placement(&outer.0), &outer.1, &cms, true).expect("a preview");
        let red = now();
        assert_eq!(now(), red);
        drop(first);
        let _second = prime_file(&inner, &[], Color::rgb(0.0, 0.0, 1.0));
        let blue = now();
        assert_ne!(blue, red, "the preview shows the new art of the placed file");
        assert_eq!(now(), blue);
    }

    /// Two buffers of the same file produce identical preview bytes from its held read.
    #[test]
    fn a_file_in_a_second_buffer_has_the_preview_of_its_read() {
        let (first, second) = (file("preview-two-buffers"), file("preview-two-buffers"));
        assert!(!Arc::ptr_eq(&first.1.bytes, &second.1.bytes));
        let _kept = prime_file(&first, &[], Color::rgb(1.0, 0.0, 0.0));
        let cms = vectorcraft_color::cms::active();
        let of = |blob: &ImageBlob| super::current_preview(&placement(&first.0), blob, &cms, true);
        let made = of(&second.1).expect("a preview of the read");
        for blob in [&first.1, &second.1] {
            assert_eq!(of(blob).as_deref(), Some(made.as_ref()), "both buffers show the same preview");
        }
    }

    /// A search for a file among more equal files than it looks through says that it reached its limit.
    #[test]
    fn a_search_that_leaves_equal_files_out_reached_its_limit() {
        use vectorcraft_doc::placed_document::MAX_PLACED_READS;

        let document = |copies: usize| {
            let mut d = Document::new(100.0, 100.0);
            let layer = d.layers[0].id;
            for i in 0..=copies {
                let key = if i == 0 { "card".to_owned() } else { format!("card {}", i + 1) };
                let mut blob = ImageBlob::new("image/png", crate::tests_links::png(1, 1, crate::tests_links::RED));
                blob.proxy = Some(blob.bytes.clone());
                d.images.insert(key.clone(), blob);
                let link = LinkInfo::new(format!("/no-such-folder/{i}/card.vectorcraft"));
                let id = d.alloc_id();
                d.insert(Some(layer), i, Node::new(id, NodeKind::PlacedDocument(Box::new(PlacedDocument { link, ..placement(&key) })))).unwrap();
            }
            d
        };
        let selected = document(0);
        for (copies, limited) in [(MAX_PLACED_READS, false), (MAX_PLACED_READS + 1, true)] {
            let (out, _) = super::full_print_documents(&selected, &document(copies), LinkBase::of_files(None, None));
            assert_eq!(out.placed_preview_hit_read_limit("card"), limited, "{copies} equal files");
        }
    }

    /// A copy of a linked file with other bytes is read once while an output is made, and again for the
    /// next one. The search for a file that it can be reads it, and then it stays as it was read.
    #[test]
    fn a_copy_that_differs_is_read_once_in_an_output() {
        let dir = Folder::new("differing-copy");
        let path = dir.file("copy.pdf");
        std::fs::write(&path, b"other").unwrap();
        let copy = PlacedDocument {
            link: LinkInfo::new(path.as_str()),
            key: "differing-copy".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        };
        // How many copies have the bytes `wanted`, and how often the copy was read.
        let search = |wanted: &[u8]| {
            LINKED_TRIES.take();
            let wanted = Arc::new(wanted.to_vec());
            let (remaining, limited) = (AtomicUsize::new(100), AtomicBool::new(false));
            let copies = std::iter::once(&copy);
            let found = verified_copy_paths(copies, HashSet::new(), &wanted, LinkBase::file(None), &remaining, &limited).count();
            (found, LINKED_TRIES.take().iter().filter(|tried| std::path::Path::new(tried).is_file()).count())
        };

        let output = OutputReads::begin();
        assert_eq!([b"first", b"third"].map(|wanted| search(wanted)), [(0, 1), (0, 0)]);
        assert_eq!(search(b"other"), (1, 1));
        std::fs::write(&path, b"later").unwrap();
        assert_eq!(search(b"other"), (1, 0), "the copy stays as it was read");
        drop(output);
        assert_eq!(search(b"first"), (0, 1), "the next output reads it");
    }

    /// A placed document that links to the file at `path` and stores no fingerprint of it.
    fn linked_to(path: &str) -> PlacedDocument {
        PlacedDocument {
            link: LinkInfo::new(path),
            key: path.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        }
    }

    /// What a caller that may read only the files in `folder` gets when it reads `placed`'s file again. A
    /// [`crate::Session`] has to be there, which registers how the document model asks what may be read.
    fn read_in(folder: &std::path::Path, placed: &PlacedDocument) -> Option<String> {
        let roots = crate::file_access::AutomationRoots::new(&[folder], &[]).unwrap();
        let bytes = crate::file_access::confine(roots.as_ref(), || super::read_file_again(placed))?;
        Some(String::from_utf8(bytes.to_vec()).unwrap())
    }

    /// Writes `bytes` to the file at `path`, and gives it the time `seconds` after the Unix epoch.
    fn write_at(path: &str, bytes: &[u8], seconds: u64) {
        std::fs::write(path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds)).unwrap();
    }

    /// Once the bytes of the next linked file have been read, puts another file in its place at `path`: one
    /// that holds `bytes` and has the time `seconds` after the Unix epoch.
    fn replace_during_the_next_read(path: &str, bytes: &[u8], seconds: u64) {
        let (path, other, bytes) = (path.to_owned(), format!("{path}.new"), bytes.to_vec());
        super::DURING_LINKED_READ.set(Some(Box::new(move || {
            write_at(&other, &bytes, seconds);
            std::fs::rename(&other, &path).unwrap();
        })));
    }

    /// A placed document in an output links to the file that was read for it with the time that the file had
    /// then, also once another file of the same size has taken its place. When that happens before the read
    /// ends, the link has no time.
    #[test]
    fn a_link_in_an_output_keeps_the_time_of_the_file_that_was_read() {
        let _clock = crate::cmd::links::test_clock::at(1_000_000_100_000);
        super::with_linked_preview(|s| {
            let doc = &s.doc().unwrap().doc;
            let link = |doc: &Document| {
                let mut found = None;
                doc.visit_stored(|n, _| {
                    if let NodeKind::PlacedDocument(p) = &n.kind {
                        found = Some(p.link.clone());
                    }
                });
                found.expect("the placed document")
            };
            let path = link(doc).path;
            let prepared = || link(&super::full_documents(doc, LinkBase::file(None)).0);
            let bytes = std::fs::read(&path).unwrap();
            let mut other = bytes.clone();
            *other.last_mut().unwrap() ^= 1;

            write_at(&path, &bytes, 1_000_000_000);
            let output = OutputReads::begin();
            let first = prepared();
            assert_eq!(first.modified, Some(1_000_000_000_000));
            write_at(&path, &other, 1_000_000_010);
            assert_eq!(prepared(), first);
            drop(output);

            write_at(&path, &bytes, 1_000_000_000);
            replace_during_the_next_read(&path, &other, 999_999_990);
            let _output = OutputReads::begin();
            let replaced = prepared();
            assert_eq!(std::fs::read(&path).unwrap(), other, "the file was replaced during the read");
            assert_eq!(replaced, LinkInfo { modified: None, ..first });
        });
    }

    /// The file that an output keeps has the time of its own read, for the document model and for the search
    /// for a copy too. It has none when another file of the same size takes its place before the read ends,
    /// also when that file has the same time.
    #[test]
    fn a_file_kept_for_an_output_has_the_time_of_its_read() {
        use vectorcraft_doc::placed_document::file_read_for_output;

        let _clock = crate::cmd::links::test_clock::at(1_000_000_100_000);
        let dir = Folder::new("kept-file-time");
        let path = dir.file("card.pdf");
        let placed = linked_to(&path);
        let wanted = Arc::new(b"shown".to_vec());
        let (remaining, limited) = (AtomicUsize::new(100), AtomicBool::new(false));
        let as_copy = || {
            let copies = std::iter::once(&placed);
            let found = verified_copy_paths(copies, HashSet::new(), &wanted, LinkBase::file(None), &remaining, &limited).next();
            assert!(found.is_some(), "the copy has the same bytes");
        };
        let again = || assert_eq!(super::read_file_again(&placed).as_ref(), Some(&wanted));
        for (what, read) in [("read again", &again as &dyn Fn()), ("a copy", &as_copy)] {
            // The time of the file that takes its place, when one does, and the time of the kept file.
            for (other, time) in [(None, Some(1_000_000_000_000)), (Some(999_999_990), None), (Some(1_000_000_000), None)] {
                write_at(&path, &wanted, 1_000_000_000);
                if let Some(seconds) = other {
                    replace_during_the_next_read(&path, b"other", seconds);
                }
                let _output = OutputReads::begin();
                read();
                let at = crate::cmd::fileio::document_path(&path, None).unwrap();
                let kept = file_read_for_output(&at).expect("the output keeps the file");
                assert_eq!((&kept.bytes, kept.modified), (&wanted, time), "{what}, replaced by a file of the time {other:?}");
            }
        }
    }

    /// An output keeps the bytes without a time when another file of the same size is at the path only while
    /// the file is opened and read. A 3D effect's settings then read the file that is back at the path.
    #[test]
    fn a_file_that_is_there_only_during_a_read_leaves_no_time() {
        use vectorcraft_doc::placed_document::file_read_for_output;

        let _clock = crate::cmd::links::test_clock::at(1_000_000_100_000);
        let dir = Folder::new("there-only-during-read");
        std::fs::create_dir(dir.file("shown")).unwrap();
        std::fs::create_dir(dir.file("other")).unwrap();
        let path = dir.file("shown/card.pdf");
        write_at(&path, b"shown", 1_000_000_000);
        write_at(&dir.file("other/card.pdf"), b"other", 1_000_000_010);
        let placed = linked_to(&path);

        // The folders are renamed, which leaves the change time of the files as it is on Unix.
        let rename = |moves: [(&str, &str); 2]| -> Box<dyn FnOnce()> {
            let moves = moves.map(|(from, to)| (dir.file(from), dir.file(to)));
            Box::new(move || {
                for (from, to) in moves {
                    std::fs::rename(from, to).unwrap();
                }
            })
        };
        let swap_for_read = || {
            super::BEFORE_LINKED_READ.set(Some(rename([("shown", "away"), ("other", "shown")])));
            super::DURING_LINKED_READ.set(Some(rename([("shown", "other"), ("away", "shown")])));
        };

        let output = OutputReads::begin();
        swap_for_read();
        assert_eq!(super::read_file_again(&placed).unwrap().as_slice(), b"other");
        let at = crate::cmd::fileio::document_path(&path, None).unwrap();
        let kept = file_read_for_output(&at).expect("the output keeps the file");
        assert_eq!(kept.bytes.as_slice(), b"other");
        assert_eq!(kept.modified, None);
        assert!(super::BEFORE_LINKED_READ.take().is_none());
        assert!(super::DURING_LINKED_READ.take().is_none());
        assert_eq!(std::fs::read(&path).unwrap().as_slice(), b"shown");
        drop(output);

        let _known = KnownFiles::skip();
        let shown = PlacedDocument { link: LinkInfo { hash: Some(super::hash_bytes(b"shown")), ..placed.link }, ..placed };
        swap_for_read();
        assert_eq!(super::read_file_again(&shown), None);
        assert_eq!(super::read_file_again(&shown).unwrap().as_slice(), b"shown");
    }

    /// Where only some folders may be read, a symbolic link that leads nowhere is refused. An output that read
    /// the file through it before shows those bytes, and the next one does not find the file.
    #[cfg(unix)]
    #[test]
    fn a_file_read_through_a_link_stays_for_its_output_once_the_link_leads_nowhere() {
        // A session registers how the document model asks what may be read.
        let _session = crate::Session::new();
        let dir = Folder::new("kept-through-link");
        let target = dir.file("target.pdf");
        let path = dir.file("card.pdf");
        std::fs::write(&target, b"shown").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let placed = linked_to(&path);
        let roots = crate::file_access::AutomationRoots::new(&[dir.0.as_path()], &[]).unwrap();
        crate::file_access::confine(roots.as_ref(), || {
            let output = OutputReads::begin();
            let bytes = super::read_file_again(&placed).unwrap();
            assert_eq!(bytes.as_slice(), b"shown");
            std::fs::remove_file(&target).unwrap();
            assert!(crate::file_access::check_read(&path).is_err());
            assert_eq!(super::read_file_again(&placed), Some(bytes));
            drop(output);
            assert_eq!(super::read_file_again(&placed), None);
        });
    }

    /// A symbolic link that an output read a file through can lead to another file later. A caller that may
    /// read the same folders still gets the first file. One that may read another folder gets the file that the
    /// link leads to then, or none when the placed document shows the first file by its fingerprint.
    #[cfg(unix)]
    #[test]
    fn a_file_read_through_a_link_stays_only_for_the_caller_that_read_it() {
        let _session = crate::Session::new();
        let dir = Folder::new("kept-for-its-caller");
        let open = dir.0.join("open");
        std::fs::create_dir(&open).unwrap();
        let (first, other, path) = (dir.file("first.pdf"), dir.file("open/other.pdf"), dir.file("open/card.pdf"));
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&other, b"other").unwrap();
        for (hash, elsewhere) in [(None, Some("other")), (Some(super::hash_bytes(b"first")), None)] {
            let placed = PlacedDocument { link: LinkInfo { hash, ..LinkInfo::new(path.as_str()) }, ..linked_to(&path) };
            std::os::unix::fs::symlink(&first, &path).unwrap();
            let _output = OutputReads::begin();
            let before = read_in(&dir.0, &placed);
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&other, &path).unwrap();
            let shown = [before, read_in(&open, &placed), read_in(&dir.0, &placed)];
            assert_eq!(shown.each_ref().map(Option::as_deref), [Some("first"), elsewhere, Some("first")]);
            std::fs::remove_file(&path).unwrap();
        }
    }

    /// In one output, a caller gets again what it read at a path, and nothing again where it could read
    /// nothing. Another caller, which may read other folders, reads the file that is there then.
    #[test]
    fn a_path_in_an_output_is_read_for_each_caller() {
        let _session = crate::Session::new();
        let dir = Folder::new("read-by-caller");
        for folder in ["open", "closed"] {
            std::fs::create_dir(dir.file(folder)).unwrap();
        }
        let path = dir.file("open/card.pdf");
        // The file that the placed document shows, when it stores a fingerprint. The folder that the first caller
        // may read. The file that is there for that caller, and the one that is there after that. What the first
        // caller, one that may read only the folder of the file, and the first one again get.
        let rows = [
            (None, ".", ["first", "other"], [Some("first"), Some("other"), Some("first")]),
            (Some("first"), ".", ["first", "other"], [Some("first"), None, Some("first")]),
            (Some("first"), ".", ["other", "first"], [None, Some("first"), None]),
            (None, "closed", ["first", "first"], [None, Some("first"), None]),
        ];
        for (shown, folder, [before, after], wanted) in rows {
            let hash = shown.map(|bytes| super::hash_bytes(bytes.as_bytes()));
            let placed = PlacedDocument { link: LinkInfo { hash, ..LinkInfo::new(path.as_str()) }, ..linked_to(&path) };
            let read = |folder: &str| read_in(&dir.0.join(folder), &placed);
            let _output = OutputReads::begin();
            std::fs::write(&path, before).unwrap();
            let first = read(folder);
            std::fs::write(&path, after).unwrap();
            let got = [first, read("open"), read(folder)];
            assert_eq!(got.each_ref().map(Option::as_deref), wanted, "{shown:?} shown, {folder} read, {before} and then {after}");
        }
    }

    /// A caller that may read any file while a setting is on is given nothing for an output while the setting is off,
    /// also not what it read for that output before. A caller that may read no file is not given it either. Once the
    /// setting is on again, the output gives the first caller its first read again. A file is not kept for the output
    /// when the setting is turned off before the read ends. The document model still has the bytes of such a file at
    /// hand for a caller that may read its path.
    #[test]
    fn what_an_output_read_is_given_only_while_its_setting_is_on() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use vectorcraft_doc::placed_document::full_bytes;

        use crate::file_access::{AutomationRoots, confine};

        type Read = fn(&PlacedDocument, &ImageBlob) -> Option<Arc<Vec<u8>>>;

        // A session registers how the document model reads files and asks what may be read.
        let _session = crate::Session::new();
        let dir = Folder::new("read-by-a-setting");
        let on = Arc::new(AtomicBool::new(true));
        let setting = on.clone();
        let (any, none) = (AutomationRoots::any_file(move || setting.load(Ordering::SeqCst)), AutomationRoots::none());
        let turn = |to: bool| on.store(to, Ordering::SeqCst);
        let mut preview = ImageBlob::new("image/png", vec![1]);
        preview.proxy = Some(preview.bytes.clone());
        // How the file is read, whether the setting is turned off before the first read ends, and what the first caller
        // is given once the setting is on again and the file is another one.
        let rows: [(&str, Read, bool, &str); _] = [
            ("the file", |placed, _| super::read_file_again(placed), false, "first"),
            ("the file", |placed, _| super::read_file_again(placed), true, "other"),
            ("the bytes", full_bytes, false, "first"),
            ("the bytes", full_bytes, true, "first"),
        ];
        for (i, (what, read, during, again)) in rows.into_iter().enumerate() {
            let path = dir.file(&format!("card-{i}.pdf"));
            let placed = linked_to(&path);
            let given = |roots: &Arc<AutomationRoots>| {
                let bytes = confine(Some(roots), || read(&placed, &preview))?;
                Some(String::from_utf8(bytes.to_vec()).unwrap())
            };
            turn(true);
            std::fs::write(&path, "first").unwrap();
            let _output = OutputReads::begin();
            if during {
                let setting = on.clone();
                super::DURING_LINKED_READ.set(Some(Box::new(move || setting.store(false, Ordering::SeqCst))));
            }
            let first = given(&any);
            assert!(super::DURING_LINKED_READ.take().is_none(), "{what}: the file was read");
            turn(false);
            let off = [given(&any), given(&none)];
            assert_eq!(off, [None, None], "{what}, turned off before the read ends: {during}");
            std::fs::write(&path, "other").unwrap();
            turn(true);
            let got = [first, given(&any)];
            assert_eq!(got.each_ref().map(Option::as_deref), [Some("first"), Some(again)], "{what}, turned off before the read ends: {during}");
        }
    }

    /// Objects that show different pages of one linked file show one read of it in an output, also when the
    /// file is removed in between and when the links store no fingerprint. The next output looks for the file.
    #[test]
    fn the_pages_of_a_file_in_an_output_show_one_read_of_it() {
        let dir = Folder::new("pages-of-one-read");
        let path = dir.file("cards.pdf");
        let bytes = Arc::new(b"two pages".to_vec());
        for hash in [Some(super::hash_bytes(&bytes)), None] {
            let page = |page: u32| PlacedDocument {
                link: LinkInfo { page: Some(page), hash: hash.clone(), ..LinkInfo::new(path.as_str()) },
                key: format!("pages-of-one-read-{page}"),
                ..linked_to(&path)
            };
            std::fs::write(&path, bytes.as_slice()).unwrap();
            let output = OutputReads::begin();
            let first = super::read_file_again(&page(1));
            std::fs::remove_file(&path).unwrap();
            let second = super::read_file_again(&page(2));
            drop(output);
            let next = super::read_file_again(&page(2));
            assert_eq!([first, second, next], [Some(bytes.clone()), Some(bytes.clone()), None], "{hash:?}");
        }
    }

    /// A linked file that was replaced by another one is not read again for a 3D effect's settings while
    /// its size and its modification time stay. An output reads it, and so does a placed document that shows
    /// the file that is there now.
    #[test]
    fn a_replaced_file_is_read_again_for_settings_once_it_changes() {
        use std::time::{Duration, UNIX_EPOCH};

        let dir = Folder::new("replaced-known");
        let path = dir.file("card.pdf");
        let replace = |bytes: &[u8], seconds: u64| {
            std::fs::write(&path, bytes).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds)).unwrap();
        };
        let linked = |bytes: &[u8]| PlacedDocument {
            link: LinkInfo { hash: Some(super::hash_bytes(bytes)), ..LinkInfo::new(path.as_str()) },
            key: "replaced-known".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        };
        // The bytes that the document gets, and how often the file was opened.
        let read_again = |p: &PlacedDocument| {
            LINKED_TRIES.take();
            let bytes = super::read_file_again(p).map(|bytes| bytes.to_vec());
            (bytes, LINKED_TRIES.take().len())
        };
        let shown = linked(b"shown");
        replace(b"other", 1_000_000_000);

        let known = KnownFiles::skip();
        assert_eq!(read_again(&shown), (None, 1), "the first setting");
        assert_eq!(read_again(&shown), (None, 0), "the same file");
        assert_eq!(read_again(&linked(b"other")), (Some(b"other".to_vec()), 1), "the file that is there");
        let output = OutputReads::begin();
        assert_eq!(read_again(&shown), (None, 1), "an output");
        drop(output);
        replace(b"shown", 1_000_000_010);
        assert_eq!(read_again(&shown), (Some(b"shown".to_vec()), 1), "a later file of the same size");
        drop(known);
        replace(b"other", 1_000_000_020);
        assert_eq!([read_again(&shown), read_again(&shown)], [(None, 1), (None, 1)], "outside the settings");
        // The file is put back with the size and time of the other one, and read outside the settings.
        replace(b"shown", 1_000_000_020);
        assert_eq!(read_again(&shown), (Some(b"shown".to_vec()), 1), "put back");
        let _known = KnownFiles::skip();
        assert_eq!(read_again(&shown), (Some(b"shown".to_vec()), 1), "a setting after that");
        // The same, with the file read for a placed document that stores no fingerprint of it.
        replace(b"other", 1_000_000_030);
        assert_eq!([read_again(&shown), read_again(&shown)], [(None, 1), (None, 0)], "another file");
        let unmarked = PlacedDocument { link: LinkInfo::new(path.as_str()), key: "replaced-unmarked".into(), ..shown.clone() };
        assert_eq!(read_again(&unmarked), (Some(b"other".to_vec()), 1), "without a fingerprint");
        assert_eq!(read_again(&shown), (None, 0), "still the other file");
        replace(b"shown", 1_000_000_030);
        assert_eq!(read_again(&unmarked), (Some(b"shown".to_vec()), 1), "put back");
        assert_eq!(read_again(&shown), (Some(b"shown".to_vec()), 1), "a setting after the read without a fingerprint");
    }

    /// A linked file that was written less than two seconds before its read began is read again for a 3D
    /// effect's settings, also when the read ends later than that: a write during the read can give the file
    /// the same size and time.
    #[test]
    fn a_file_written_just_before_a_long_read_is_read_again() {
        use crate::cmd::links::test_clock;
        use std::time::{Duration, UNIX_EPOCH};

        const WRITTEN: u64 = 1_000_000_000_000;
        let dir = Folder::new("replaced-long-read");
        let path = dir.file("card.pdf");
        let write = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_millis(WRITTEN)).unwrap();
        };
        let shown = PlacedDocument {
            link: LinkInfo { hash: Some(super::hash_bytes(b"shown")), ..LinkInfo::new(path.as_str()) },
            key: "replaced-long-read".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: PlacementOptions::default(),
        };
        let _known = KnownFiles::skip();
        for (before, kept) in [(1_999, false), (2_000, true)] {
            write(b"other");
            let clock = test_clock::at(WRITTEN + before);
            super::DURING_LINKED_READ.set(Some(Box::new(|| test_clock::NOW.set(Some(WRITTEN + 10_000)))));
            assert_eq!(super::read_file_again(&shown), None, "{before} ms: another file");
            assert!(super::DURING_LINKED_READ.take().is_none(), "{before} ms: the clock moved during the read");
            write(b"shown");
            assert_eq!(super::read_file_again(&shown).is_none(), kept, "{before} ms: the same size and time");
            drop(clock);
        }
    }

    /// An image in the art of a stored brush counts as a link of the file, also when nothing is stored
    /// of the image.
    #[test]
    fn a_file_whose_only_link_is_in_a_brush_links_to_files() {
        for link in [None, Some(LinkInfo::new("missing.png"))] {
            let linked = link.is_some();
            let image = ImageObject {
                key: "photo".into(),
                width: 1,
                height: 1,
                xf: Affine::IDENTITY,
                link,
                placement: PlacementOptions::default(),
                pixels: None,
            };
            let scatter = Scatter { art: Node::new(NodeId(1), NodeKind::Image(Box::new(image))), ..Default::default() };
            let mut doc = Document::new(40.0, 20.0);
            vectorcraft_brush::store(&mut doc, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(scatter) }]);
            let outer = PlacedDocument {
                link: LinkInfo::new("brush.vectorcraft"),
                key: format!("links-files-brush-{linked}"),
                bounding: false,
                page_box: PageBox::Crop,
                width: 40.0,
                height: 20.0,
                xf: Affine::IDENTITY,
                placement: PlacementOptions::default(),
            };
            let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
            let read = prime_with_inks(&outer, Arc::new(outer.key.clone().into_bytes()), None, (doc, Node::group(NodeId(2), vec![]), frame));
            assert_eq!(links_files(&read), linked);
        }
    }

    /// Equal files with a key for each folder share their links, in which the size of an export looks
    /// for the files, and another file has its own.
    #[test]
    fn the_links_of_equal_files_with_numbered_keys_are_listed_together() {
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for (i, (key, path)) in [
            ("card", "/a/card.vectorcraft"),
            ("card 2", "/b/card.vectorcraft"),
            ("card 2", "/b/card.vectorcraft"),
            ("card two", "/c/other.vectorcraft"),
        ]
        .into_iter()
        .enumerate()
        {
            let placed = PlacedDocument {
                link: LinkInfo::new(path),
                key: key.into(),
                bounding: false,
                page_box: PageBox::Crop,
                width: 40.0,
                height: 20.0,
                xf: Affine::IDENTITY,
                placement: PlacementOptions::default(),
            };
            let id = d.alloc_id();
            d.insert(Some(layer), i, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
        }
        let links = placed_links(&d);
        let paths = |key: &str| links[key].iter().map(|(path, _, _)| path.as_str()).collect::<Vec<_>>();
        let both = ["/a/card.vectorcraft", "/b/card.vectorcraft"];
        assert_eq!((paths("card"), paths("card 2")), (both.to_vec(), both.to_vec()));
        assert_eq!(paths("card two"), ["/c/other.vectorcraft"]);
    }

    #[test]
    fn a_placed_document_with_only_a_preview_is_whole_while_its_file_can_be_read() {
        use crate::tests_links::{Folder, RED, png, write};
        use vectorcraft_doc::links::hash_bytes;

        let _session = crate::Session::new();
        let folder = Folder::new("is-whole-placed-preview");
        let path = folder.file("inner.vectorcraft");
        let bytes = vectorcraft_format::save_file(&Document::new(40.0, 20.0));
        write(&path, &bytes);

        let whole = |case: &str, depth| {
            let mut inner = PlacedDocument {
                link: LinkInfo::new(path.clone()),
                key: format!("is-whole-placed-preview-inner-{case}"),
                bounding: false,
                page_box: PageBox::Crop,
                width: 40.0,
                height: 20.0,
                xf: Affine::IDENTITY,
                placement: PlacementOptions::default(),
            };
            inner.link.hash = Some(hash_bytes(&bytes));
            let outer =
                PlacedDocument { link: LinkInfo::new("outer.vectorcraft"), key: format!("is-whole-placed-preview-outer-{case}"), ..inner.clone() };
            let mut doc = Document::new(40.0, 20.0);
            let mut blob = ImageBlob::new("image/png", png(1, 1, RED));
            blob.proxy = Some(blob.bytes.clone());
            doc.images.insert(inner.key.clone(), blob);
            let art = Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(inner)));
            let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
            let read = prime_with_inks(&outer, Arc::new(vec![]), None, (doc, art, frame));
            is_whole(&read, depth, &mut BTreeMap::new())
        };
        assert!(whole("present", 0));
        assert!(!whole("present", MAX_DEPTH - 1));
        std::fs::remove_file(&path).unwrap();
        // The bytes read under the first key can stay in the cache.
        assert!(!whole("missing", 0));
    }
}
