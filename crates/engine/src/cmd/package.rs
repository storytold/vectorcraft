//! File → Package: a saved document copied into a folder of its own with the files its linked
//! images show (`Links/`), the fonts its type uses (`Fonts/`, leaving out fonts whose licence
//! doesn't allow embedding) and a text report (the package's contents, then the Document Info
//! report). The packaged document links to the copies (Relink); the open document doesn't change.
//! Without a folder (the web, agents) the same files come back as a zip archive.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vectorcraft_doc::links::hash_bytes;
use vectorcraft_doc::{Document, LinkInfo};

use serde_json::{Value, json};

use crate::EngineError;

use super::fileio::{
    OwnFiles, ReadyFiles, ReplaceCheck, check_replaceable, document_path, replaced, replaces_reply, share_file, shown_link, shown_path, write_file,
};
use super::links::{LinkBase, LinkPlace, LinkedBytes, LinkedFile, ShownLink, link_place, linked_files};
use super::{CommandSpec, Result, Session, bad, cmd, has_doc, switch_or, text_param, unique_name};

const C: &str = "file.package";

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "file.package",
        "Package",
        [],
        None,
        "{folder?, name?: (default: \"<document> Folder\"), copyLinks?: true, linksFolder?: true (the linked files go in Links/, else next to the document), relink?: true (the packaged document links to the copies), copyFonts?: true (the fonts its type uses go in Fonts/; fonts whose licence doesn't allow embedding are left out, and so is a font used from a document's own Fonts folder when its file is outside the automation read roots), report?: true (<document> Report.txt)} copy the saved document as it is now into folder/name as <document>.vectorcraft with its linked files and fonts; the open document doesn't change → {folder, files: [paths relative to folder/name], links, fonts (counts copied), missingLinks: [file names not found], skippedFonts: [{font, reason}], warnings: [content beyond the packaged document's canvas, nested files copied unchanged, nested files that lost something when their links were relinked, or cycles/depth stopped]}; no folder → the same with {name: \"<name>.zip\", dataBase64} (a zip of the files in <name>/) instead of folder. The warnings and the report name a file outside the automation read roots by its file name. Under automation read roots, the package is refused, before any file is written, while the document, or a linked native document or a linked PDF, .ai or EPS file's native document, links a JavaScript file outside them (svgInteractivity; a URL is not checked), or while a linked native document, or a linked PDF, .ai or EPS file that carries one, can't be read to check it (a damaged file, or a PDF that needs a password to open); a PDF or EPS file without editing data is copied. \
        A package holds up to 10000 copies of linked files, including placed documents and their linked files. \
        Links to one file share a copy, but of a file that is missing or can't be read, each different version the documents hold is a copy of its own and counts as one. Files listed in missingLinks, fonts and the packaged document do not count. The command refuses packages over this limit before writing anything.",
        has_doc,
        package
    )]
}

/// A file of the package: its path in the package folder (`/` separators) and bytes. A linked file
/// copied as it is keeps the buffer it was read into.
type Entry = (String, Arc<Vec<u8>>);

/// `name`, else the first free `stem 2.ext`, `stem 3.ext`… (compared without case, as most
/// desktop file systems do); the name is taken.
pub(crate) fn free_name(name: &str, taken: &mut HashSet<String>) -> String {
    let p = Path::new(name);
    let stem = p.file_stem().map_or_else(|| name.to_string(), |s| s.to_string_lossy().into_owned());
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let out = unique_name(&stem, |s| taken.contains(&format!("{s}{ext}").to_lowercase())) + &ext;
    taken.insert(out.to_lowercase());
    out
}

/// A font file's extension from its first bytes.
fn font_ext(bytes: &[u8]) -> &'static str {
    match bytes.get(..4) {
        Some(b"OTTO") => "otf",
        Some(b"ttcf") => "ttc",
        _ => "ttf",
    }
}

/// The name a font's file gets in the package's `Fonts` folder: the name of the file at `path`,
/// with the extension the font's `data` calls for ([`font_ext`]) when that name has no font
/// extension; without a file, `family-style` with that extension.
fn packaged_name(path: Option<&Path>, family: &str, style: &str, data: &[u8]) -> String {
    match path.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()) {
        Some(name) if vectorcraft_text::is_font_file(Path::new(&name)) => name,
        Some(name) => format!("{name}.{}", font_ext(data)),
        None => format!("{family}-{style}.{}", font_ext(data)).replace(|c: char| !(c.is_alphanumeric() || "-_.".contains(c)), ""),
    }
}

/// The options of a package.
#[derive(Clone)]
struct Options {
    copy_links: bool,
    links_folder: bool,
    relink: bool,
    copy_fonts: bool,
    report: bool,
}

/// An asset that has been copied to the package, including rewritten linked documents.
#[derive(Clone)]
struct Copied {
    name: String,
    size: Option<u64>,
    hash: Option<String>,
    /// Its index in [`Collector::entries`]; `None` for a document that is still being collected.
    entry: Option<usize>,
}

/// The most files a package copies.
const MAX_COPIES: usize = 10_000;

/// [`MAX_COPIES`], or the limit a test set on this thread.
fn max_copies() -> usize {
    #[cfg(test)]
    if let Some(max) = COPIES_ALLOWED.with(std::cell::Cell::get) {
        return max;
    }
    MAX_COPIES
}

/// The parent of a packaged document and its asset both live inside the package.
/// Use paths relative to that *document*, not the package's root: a linked document
/// in Links/ must reference its own sibling image as "image.png".
fn relative_in_package(document: &str, asset: &str) -> String {
    let parent = document.rsplit_once('/').map_or("", |(dir, _)| dir);
    let a: Vec<&str> = parent.split('/').filter(|s| !s.is_empty()).collect();
    let b: Vec<&str> = asset.split('/').filter(|s| !s.is_empty()).collect();
    let common = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let mut out = vec![".."; a.len() - common];
    out.extend_from_slice(&b[common..]);
    out.join("/")
}

/// Where the package entry `rel` goes under `root`. `rel` names its folders with `/`, whatever the
/// platform, so each part is joined on its own: a path joined in one step keeps the `/` as it is on
/// Windows, and the refusals that name the path would show both separators.
fn package_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').filter(|part| !part.is_empty()).fold(root.to_path_buf(), |path, part| path.join(part))
}

fn safe_asset_name(name: &str) -> String {
    let name: String =
        name.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    let name = name.trim().trim_matches('.');
    if name.is_empty() { "asset".into() } else { name.into() }
}

/// A file placed: (page, bounding, page box) of each placed object showing it.
type PlacedPages = Vec<(u32, bool, vectorcraft_doc::PageBox)>;

/// The pages that `links`, those leading to one file, place, each once, from those `placed` by each
/// link. `None` when none of them is a placed document's.
fn pages_placed(placed: &BTreeMap<ShownLink, PlacedPages>, links: &[ShownLink]) -> Option<PlacedPages> {
    let mut all: Option<PlacedPages> = None;
    for pages in links.iter().filter_map(|link| placed.get(link)) {
        let all = all.get_or_insert_default();
        for page in pages {
            if !all.contains(page) {
                all.push(*page);
            }
        }
    }
    all
}

/// What a copy in the package was made from: the path of the file, and for a file that is missing or
/// can't be read the hash of the content the document holds of it.
type CopySource = (String, Option<String>);

/// The [`CopySource`] of `file`. Documents can hold different content of files missing at one path.
fn copy_source(file: &LinkedFile) -> CopySource {
    (file.found_path.as_ref().unwrap_or(&file.path).clone(), file.held_hash.clone())
}

#[cfg(test)]
thread_local! {
    /// Tests: how many placed PDF, `.ai` or EPS pages [`page_fonts`] read on this thread.
    pub(crate) static PAGES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: how many linked `.vectorcraft` files had their preview and PDF read on this thread,
    /// to keep them in the rewritten copy.
    pub(crate) static PARTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: the limit that stands for [`MAX_COPIES`] on this thread.
    pub(crate) static COPIES_ALLOWED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// The native document a linked file is or carries ([`carried_document`]).
enum Carried {
    /// The file is no native document and carries none: an image, or a PDF, `.ai` or EPS file
    /// without editing data.
    Absent,
    /// The native document, read.
    Readable(Box<Document>),
    /// The file is a native document, or carries one, that can't be read: a damaged native file,
    /// a PDF or `.ai` file that can't be opened without a password or can't be read at all, a PDF
    /// or `.ai` file listing an editing file whose data can't be resolved, a PDF or `.ai` file
    /// whose attachments are too many to search to their end, or editing data that doesn't read as
    /// a native document.
    Unreadable,
}

/// The native document that the linked file `name` (`bytes`) is, or carries as the editing data of
/// a PDF, `.ai` or EPS file.
fn carried_document(name: &str, bytes: &Arc<Vec<u8>>) -> Carried {
    // test-lint: allow dropped-notes the document is only checked, and the file is copied as it is
    let read = |data: &[u8]| vectorcraft_format::load(data).map_or(Carried::Unreadable, |d| Carried::Readable(Box::new(d)));
    if super::place::document::is_native(name, bytes) {
        return vectorcraft_format::load_file(bytes).map_or(Carried::Unreadable, |f| Carried::Readable(Box::new(f.doc)));
    }
    if super::place::document::is_pdf(name, bytes) {
        // A PDF that can't be opened may carry editing data all the same.
        return match vectorcraft_pdf::open_shared_pdf(bytes, None) {
            // Attachments left unsearched may list another editing file, which can't be checked.
            Ok(opened) if opened.editing_search_cut() => Carried::Unreadable,
            // An editing file listed whose data can't be resolved can't be checked either.
            Ok(opened) => match opened.editing() {
                Some(e) => read(&e.data),
                None if opened.has_editing_file() => Carried::Unreadable,
                None => Carried::Absent,
            },
            Err(_) => Carried::Unreadable,
        };
    }
    if !vectorcraft_eps::has_native(bytes) {
        return Carried::Absent;
    }
    vectorcraft_eps::native(bytes).map_or(Carried::Unreadable, |data| read(&data))
}

/// The error for a linked file the package would copy whose native document can't be read to
/// check the files and folders it names against the read roots.
const UNREADABLE: &str = "a linked file's editing data can't be read to check it against the read roots";

/// Under read roots, the linked file `name` (`bytes`, found at `path`) is copied only when the
/// native document it is or carries ([`carried_document`]) can be read and links no JavaScript file
/// outside them (a relative path taken from the file's folder): the copy would name it. A file
/// whose native document can't be read is refused, as its links can't be checked. The error names
/// no file or folder.
fn check_carried_scripts(name: &str, bytes: &Arc<Vec<u8>>, path: &str) -> Result<()> {
    if crate::file_access::current().is_none() {
        return Ok(());
    }
    match carried_document(name, bytes) {
        Carried::Readable(carried) => super::fileio::check_scripts_of(C, &carried, Some(path), || true),
        Carried::Unreadable => Err(bad(C, UNREADABLE)),
        Carried::Absent => Ok(()),
    }
}

/// The error for a linked file the package would copy with an Export for Screens folder outside
/// the read roots in the native document it is or carries.
const FOLDER_OUTSIDE: &str = "a linked file's export folder is outside the read roots";

/// Under read roots, the linked file `name` (`bytes`, as the package writes it) is copied only when
/// the native document it is or carries ([`carried_document`]) keeps no Export for Screens folder
/// outside them: a file copied as it is, a PDF, `.ai` or EPS file or a native document not
/// rewritten, would name it. The error names no file or folder.
fn check_carried_folder(name: &str, bytes: &Arc<Vec<u8>>) -> Result<()> {
    if crate::file_access::current().is_none() {
        return Ok(());
    }
    match carried_document(name, bytes) {
        Carried::Readable(carried) if matches!(super::fileio::with_readable_settings_folder(&carried), std::borrow::Cow::Owned(_)) => {
            Err(bad(C, FOLDER_OUTSIDE))
        }
        Carried::Unreadable => Err(bad(C, UNREADABLE)),
        _ => Ok(()),
    }
}

/// The fonts of the type on the pages `placed` of `files` ([`page_fonts`]). Each file found is read
/// once, and the bytes of one are let go before the next is read.
fn linked_page_fonts(mut files: Vec<LinkedFile>, placed: &BTreeMap<ShownLink, PlacedPages>) -> Result<BTreeSet<super::fonts::UsedFont>> {
    let mut fonts = BTreeSet::new();
    let mut add = |file: &LinkedFile, bytes: &Arc<Vec<u8>>| -> Result<()> {
        if let Some(pages) = pages_placed(placed, &file.links) {
            fonts.extend(page_fonts(&file.name, bytes, file.found_path.as_deref().unwrap_or(&file.path), &pages)?);
        }
        Ok(())
    };
    files.retain(|file| file.links.iter().any(|link| placed.contains_key(link)));
    // Several stored paths can lead to one file.
    files.sort_by(|a, b| a.found_path.cmp(&b.found_path));
    for same in files.chunk_by(|a, b| a.found_path.is_some() && a.found_path == b.found_path) {
        let read = same.first().and_then(LinkedFile::read);
        for file in same {
            if let Some(bytes) = &read {
                add(file, bytes)?;
                continue;
            }
            for version in file.held_versions() {
                if let LinkedBytes::Held(Some(bytes)) = &version.bytes {
                    add(&version, bytes)?;
                }
            }
        }
    }
    Ok(fonts)
}

/// The fonts of the type on `pages` of the PDF, `.ai` or EPS file `name` (`bytes`, found at
/// `path`), and on the placed documents that art holds (an EPS file whose bytes a legacy `.ai` or
/// EPS file includes), [`MAX_NESTED_PAGES`] deep; none for other files. A PDF is read without a copy
/// of it.
fn page_fonts(name: &str, bytes: &Arc<Vec<u8>>, path: &str, pages: &PlacedPages) -> Result<BTreeSet<super::fonts::UsedFont>> {
    nested_page_fonts(name, bytes, path, pages, 0)
}

/// The most placed documents [`page_fonts`] reads inside one another.
const MAX_NESTED_PAGES: usize = 8;

/// [`page_fonts`], `depth` placed documents in.
fn nested_page_fonts(name: &str, bytes: &Arc<Vec<u8>>, path: &str, pages: &PlacedPages, depth: usize) -> Result<BTreeSet<super::fonts::UsedFont>> {
    let mut fonts = BTreeSet::new();
    if super::place::document::is_pdf(name, bytes) || super::place::document::is_postscript(bytes) {
        for &(page, bounding, page_box) in pages {
            #[cfg(test)]
            PAGES_READ.with(|c| c.set(c.get() + 1));
            let a = match super::place::document::document_art(name, bytes, Some(path), page, bounding, page_box, C) {
                Ok(a) => a,
                Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
                Err(_) => continue,
            };
            fonts.extend(super::fonts::art_fonts(&a.doc, &a.nodes));
            if depth + 1 >= MAX_NESTED_PAGES {
                continue;
            }
            let mut inner = Vec::new();
            let patterns = a.doc.patterns.iter().flat_map(|p| p.art.iter().map(|n| &**n));
            for n in a.doc.layers.iter().map(|l| &**l).chain(a.doc.symbols.iter().map(|s| &*s.art)).chain(patterns).chain(&a.nodes) {
                vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
                    if let vectorcraft_doc::NodeKind::PlacedDocument(p) = &n.kind {
                        inner.push(p.clone());
                    }
                });
            }
            for p in inner {
                // Only the bytes the art keeps: its own file isn't looked for.
                let Some(blob) = a.doc.images.get(&p.key).filter(|b| !b.is_proxy()) else { continue };
                fonts.extend(nested_page_fonts(p.link.name(), &blob.bytes, &p.link.path, &vec![(p.page(), p.bounding, p.page_box)], depth + 1)?);
            }
        }
    }
    Ok(fonts)
}

/// The document whose links are copied beside the placed file `name` (`bytes`), which is copied
/// as it is: a `.ai` file's editing data ([`super::place::document::editing_data`]), or the native
/// document an EPS or PostScript file carries, which placing it reads. `None` for other files and
/// for data that can't be read.
fn editing_data(name: &str, bytes: &Arc<Vec<u8>>) -> Result<Option<Document>> {
    let doc = crate::cancel::quiet(|| super::place::document::editing_data(name, bytes));
    crate::cancel::check()?;
    if doc.is_some() || !super::place::document::is_postscript(bytes) {
        return Ok(doc);
    }
    // test-lint: allow dropped-notes only the links are read, and the file is copied as it is
    let doc = vectorcraft_eps::native(bytes).and_then(|data| vectorcraft_format::load(&data).ok());
    crate::cancel::check()?;
    Ok(doc)
}

/// Collect dependencies depth-first so nested VectorCraft files are rewritten before
/// their parents: each parent can record the final hash of the rewritten child.
/// Cycles, excessive nesting, and unreadable children are reported, not fatal.
struct Collector<'a> {
    opts: &'a Options,
    root: Option<PathBuf>,
    entries: Vec<Entry>,
    /// The files copied, by [`copy_source`].
    copies: BTreeMap<CopySource, Copied>,
    /// The paths of the files found that could not be read.
    unreadable: HashSet<String>,
    /// Where the links of the packaged document that Relink set to copies lead now.
    relinked: BTreeSet<LinkPlace>,
    visiting: BTreeMap<String, String>,
    taken: HashSet<String>,
    link_names: HashSet<String>,
    font_names: HashSet<String>,
    font_entries: BTreeMap<String, Vec<usize>>,
    fonts: usize,
    missing: Vec<String>,
    skipped: Vec<Value>,
    warnings: Vec<String>,
    /// The report's lines, one section per document: the packaged one first, then each placed
    /// document in the order it is reached.
    sections: Vec<Vec<String>>,
}

impl<'a> Collector<'a> {
    fn new(opts: &'a Options, root: Option<PathBuf>, doc_name: &str) -> Self {
        let mut taken = HashSet::new();
        taken.insert(doc_name.to_lowercase());
        Self {
            opts,
            root,
            entries: Vec::new(),
            copies: BTreeMap::new(),
            unreadable: HashSet::new(),
            relinked: BTreeSet::new(),
            visiting: BTreeMap::new(),
            taken,
            link_names: HashSet::new(),
            font_names: HashSet::new(),
            font_entries: BTreeMap::new(),
            fonts: 0,
            missing: Vec::new(),
            skipped: Vec::new(),
            warnings: Vec::new(),
            sections: Vec::new(),
        }
    }

    fn warn(&mut self, lines: &mut Vec<String>, message: String) {
        lines.push(format!("WARNING: {message}"));
        self.warnings.push(message);
    }

    /// Warns about `notes`, what reading the linked document at `path` changed in it: the copy, which
    /// is written again with its links relinked, has the changes too.
    fn warn_changed(&mut self, lines: &mut Vec<String>, path: &str, notes: Vec<String>) {
        for note in notes {
            self.warn(lines, format!("{path}: {note}"));
        }
    }

    /// Warns when a file that placed `.ai` or EPS file `source` links (`name`) was copied as `copy`: the
    /// copy of `source` finds it only by its name, beside it.
    /// `path` is the link's path as the warning names it.
    fn renamed(&mut self, lines: &mut Vec<String>, source: &str, path: &str, name: &str, copy: &str) {
        if Path::new(copy).file_name().and_then(std::ffi::OsStr::to_str) != Some(name) {
            let source = shown_path(source);
            let message = format!(
                "{path}: copied as {copy}; the copy of {source} looks for it as {name} and shows the file of that name, if any, else its preview"
            );
            self.warn(lines, message);
        }
    }

    /// Copy the file of `face` into the package's Fonts folder, once → its path in the package, or why
    /// it isn't copied ([`super::fontfiles::may_copy`]).
    fn copy_font(&mut self, face: Option<&vectorcraft_text::FontFace>) -> std::result::Result<&str, &'static str> {
        let f = face.ok_or("not available on this computer")?;
        if !super::fontfiles::may_copy(f) {
            return Err("the document font file is outside the allowed read scope");
        }
        if !f.embeddable() {
            return Err("its licence doesn't allow embedding");
        }

        let data = f.file_data();
        if data.is_empty() {
            return Err("its font file can't be read");
        }
        // The hash narrows the search. Matching bytes share one copy.
        let copies = self.font_entries.entry(hash_bytes(data)).or_default();
        let index = match copies.iter().copied().find(|&i| self.entries[i].1.as_slice() == data) {
            Some(i) => i,
            None => {
                let file = packaged_name(f.path(), &f.family, &f.style, data);
                let file = free_name(&file, &mut self.font_names);
                let i = self.entries.len();
                self.entries.push((format!("Fonts/{file}"), Arc::new(data.to_vec())));
                copies.push(i);
                self.fonts += 1;
                i
            }
        };
        Ok(&self.entries[index].0)
    }

    /// The bytes of `file`, which has no copy yet, or an error when the package has its most copies.
    /// `None` for a file that was found and can't be read, which is tried once.
    fn read_to_copy(&mut self, file: &LinkedFile) -> Result<Option<Arc<Vec<u8>>>> {
        if let (LinkedBytes::Unread, Some(path)) = (&file.bytes, &file.found_path)
            && self.unreadable.contains(path)
        {
            return Ok(None);
        }
        let bytes = file.read();
        if let (None, Some(path)) = (&bytes, &file.found_path) {
            self.unreadable.insert(path.clone());
        }
        // Count finished copies and placed documents still being collected. The root takes no slot.
        let reserved = self.copies.len() + self.visiting.len().saturating_sub(1);
        if bytes.is_some() && reserved >= max_copies() {
            return Err(bad(C, format!("more than {MAX_COPIES} linked files: package dependencies in smaller parts")));
        }
        Ok(bytes)
    }

    /// Collects the files `doc` links. `by_name`: `doc` is a placed `.ai` or EPS file's editing
    /// data, whose links are not rewritten, so its copy finds them by name beside it. `base`:
    /// where the links are looked for from.
    fn collect(&mut self, doc: &mut Document, source: &str, destination: &str, depth: usize, by_name: bool, base: LinkBase) -> Result<()> {
        // The caller checks cycles and depth before descending; active documents have
        // a destination reserved so back-links can point at their single packaged copy.
        self.visiting.insert(source.to_string(), destination.to_string());
        // This document's section comes before those of the documents it places.
        let section = self.sections.len();
        self.sections.push(vec![]);
        let mut lines = vec![];
        // The packaged document's sections read as before; a placed document's name its file. The
        // report and the warnings name a file outside a confined request's read roots by its name.
        let shown_source = shown_path(source);
        let heading = |lines: &mut Vec<String>, title: &str| {
            lines.push(title.into());
            if depth > 0 {
                lines.push(format!("Document: {shown_source}"));
            }
        };
        // A file's saved path is only meaningful inside its own document.
        // Different linked documents can reuse the same stale absolute path yet
        // resolve it to distinct local assets, and so can the links of one document by
        // their relative paths. The content shown of a missing file can differ at one place.
        // Keep a mapping per document, place and content.
        let mut local = BTreeMap::<ShownLink, Copied>::new();
        // The fonts of the type on the PDF, `.ai` and EPS pages placed linked.
        let mut placed_fonts = BTreeSet::new();
        let mut placed = BTreeMap::<ShownLink, PlacedPages>::new();
        super::links::with_brush_art(doc).visit_placed(|_, p| {
            let page = (p.link.page.unwrap_or(1), p.bounding, p.page_box);
            let pages = placed.entry((link_place(&p.link), p.key.clone())).or_default();
            if !pages.contains(&page) {
                pages.push(page);
            }
        });
        if self.opts.copy_fonts && !self.opts.copy_links && !placed.is_empty() {
            placed_fonts = linked_page_fonts(linked_files(doc, base), &placed)?;
        }
        if self.opts.copy_links {
            heading(&mut lines, "LINKED FILES");
            // Assign copy names in the order linked_files visits the first link for each file.
            let mut files: BTreeMap<usize, LinkedFile> = linked_files(doc, base).into_iter().map(|file| (file.first, file)).collect();
            while let Some((_, file)) = files.pop_first() {
                let pages = pages_placed(&placed, &file.links);
                let copied_from = copy_source(&file);
                let found_path = file.found_path.as_deref().unwrap_or(&file.path);
                // The stored path, whole when the place it names (read from this document's folder) is
                // inside the read roots. A file found elsewhere does not show a stored path outside them.
                let resolved = document_path(&file.path, Some(source)).ok();
                let shown = shown_link(&file.path, resolved.as_deref()).into_owned();
                if let Some(ancestor) = self.visiting.get(found_path).cloned() {
                    // The ancestor is already included (possibly the root document). A
                    // cyclic reference cannot have a final content hash until both files
                    // have been written, so leave its size/hash unspecified, not stale.
                    self.warn(&mut lines, format!("{shown}: circular placed-document link to {ancestor}; stopped following the cycle"));
                    let copy = Copied { name: ancestor, size: None, hash: None, entry: None };
                    local.extend(file.links.into_iter().map(|link| (link, copy.clone())));
                    continue;
                }
                if let Some(existing) = self.copies.get(&copied_from).cloned() {
                    if by_name {
                        self.renamed(&mut lines, source, &shown, &file.name, &existing.name);
                    }
                    // Another document may place other pages of a PDF copied already. Its
                    // copy has the file's own bytes (only native documents, which have no such pages, are
                    // rewritten), so the file isn't read again.
                    if self.opts.copy_fonts
                        && let (Some(pages), Some((_, bytes))) = (&pages, existing.entry.and_then(|i| self.entries.get(i)))
                    {
                        placed_fonts.extend(page_fonts(&file.name, bytes, found_path, pages)?);
                    }
                    local.extend(file.links.into_iter().map(|link| (link, existing.clone())));
                    continue;
                }
                if matches!(file.bytes, LinkedBytes::Held(None)) {
                    lines.push(format!("{}: not found ({shown}), not copied", file.name));
                    self.missing.push(if depth == 0 { file.name.clone() } else { format!("{} ({shown_source})", file.name) });
                    continue;
                }
                let Some(mut bytes) = self.read_to_copy(&file)? else {
                    files.extend(file.held_versions().into_iter().map(|version| (version.first, version)));
                    continue;
                };
                let dir = if self.opts.links_folder { "Links/" } else { "" };
                let name = safe_asset_name(&file.name);
                let unique = free_name(&name, if self.opts.links_folder { &mut self.link_names } else { &mut self.taken });
                let destination_file = format!("{dir}{unique}");
                if by_name {
                    self.renamed(&mut lines, source, &shown, &file.name, &destination_file);
                }
                // A placed PDF, .ai or EPS file is copied as it is, as an image is; the files a .ai
                // file read from its editing data, or an EPS file read from the native document it
                // carries, links are copied beside it.
                let placed_file = pages.is_some();
                check_carried_scripts(&file.name, &bytes, found_path)?;
                if placed_file && let Some(mut art) = editing_data(&file.name, &bytes)? {
                    if depth >= vectorcraft_doc::placed_document::MAX_DEPTH {
                        self.warn(&mut lines, format!("{shown}: nesting limit reached; copied unchanged without collecting its own links"));
                    } else {
                        self.collect(&mut art, found_path, &destination_file, depth + 1, true, LinkBase::file(Some(found_path)))?;
                    }
                } else if self.opts.copy_fonts
                    && let Some(pages) = &pages
                {
                    placed_fonts.extend(page_fonts(&file.name, &bytes, found_path, pages)?);
                }
                if placed_file && super::place::document::is_native(&file.name, &bytes) {
                    if depth >= vectorcraft_doc::placed_document::MAX_DEPTH {
                        self.warn(&mut lines, format!("{shown}: nesting limit reached; copied unchanged without collecting its own links"));
                    } else {
                        match vectorcraft_format::load_file(&bytes) {
                            Ok(saved) => {
                                let compressed = bytes.starts_with(&[0x1f, 0x8b]);
                                let include_linked =
                                    saved.doc.linked_only_images().iter().any(|key| saved.doc.images.get(key).is_some_and(|blob| !blob.is_proxy()));
                                let mut nested = saved.doc;
                                self.collect(&mut nested, found_path, &destination_file, depth + 1, false, LinkBase::file(Some(found_path)))?;
                                if self.opts.relink {
                                    #[cfg(test)]
                                    PARTS_READ.with(|c| c.set(c.get() + 1));
                                    // Preserve auxiliary native-file content when rewriting.
                                    let mut options = vectorcraft_format::SaveOptions::for_doc(&nested);
                                    options.preview = vectorcraft_format::preview(&bytes);
                                    options.pdf = vectorcraft_format::pdf_content(&bytes);
                                    options.profiles = saved.profiles;
                                    options.compress = compressed;
                                    options.include_linked = include_linked;
                                    let nested = super::fileio::with_readable_settings_folder(&nested);
                                    match vectorcraft_format::save_with(&nested, &options) {
                                        Ok(rewritten) => {
                                            bytes = share_file(rewritten);
                                            self.warn_changed(&mut lines, &shown, saved.depth_notes);
                                        }
                                        Err(e) => self.warn(
                                            &mut lines,
                                            format!(
                                                "{shown}: could not rewrite linked document ({e}); copied unchanged, its own links were not relinked"
                                            ),
                                        ),
                                    }
                                }
                            }
                            Err(e) => self.warn(
                                &mut lines,
                                format!("{shown}: unreadable linked document ({e}); copied unchanged, its own links were not collected"),
                            ),
                        }
                    }
                }
                check_carried_folder(&file.name, &bytes)?;
                let entry = Some(self.entries.len());
                let copy = Copied { name: destination_file.clone(), size: Some(bytes.len() as u64), hash: Some(hash_bytes(&bytes)), entry };
                self.copies.insert(copied_from, copy.clone());
                local.extend(file.links.into_iter().map(|link| (link, copy.clone())));
                lines.push(format!("{shown} → {destination_file}"));
                self.entries.push((destination_file, bytes));
            }
            lines.push(String::new());
        }
        if self.opts.copy_fonts {
            let db = vectorcraft_text::FontDb::global();
            heading(&mut lines, "FONTS");
            let mut used_fonts = super::documentfonts::used_fonts(doc);
            used_fonts.append(&mut placed_fonts);
            for used in used_fonts {
                let font = super::fonts::font_label(&used);
                let (family, style, version) = used;
                // Found by any of its names, as the canvas draws it (in the version the type names).
                let resolved = db
                    .resolve(&family, &style)
                    .filter(|(_, m)| *m != vectorcraft_text::FontMatch::Missing)
                    .map(|(f, m)| (db.face_version(&family, &style, version.as_deref()).unwrap_or(f), m));
                // A style the family lacks is shown in its closest style, whose file is copied.
                let shown = match &resolved {
                    Some((f, vectorcraft_text::FontMatch::Style)) => format!(" (shown in {} {})", f.family, f.style),
                    _ => String::new(),
                };
                match self.copy_font(resolved.as_ref().map(|(f, _)| f.as_ref())) {
                    Ok(path) => lines.push(format!("{font}{shown} → {path}")),
                    Err(reason) => {
                        lines.push(format!("{font}{shown}: {reason}, not copied"));
                        self.skipped.push(json!({ "font": font, "reason": reason }));
                    }
                }
            }
            lines.push(String::new());
        }
        if self.opts.relink {
            // The child files have already been rewritten; the hash and size of each
            // target must reflect the *packaged* bytes rather than the original. The links in the
            // art of the stored brushes are written back into the brush library.
            let root = &self.root;
            let place_of = |copy: &Copied| {
                let path = root.as_ref().map_or_else(|| copy.name.clone(), |r| r.join(&copy.name).to_string_lossy().into_owned());
                (path, Some(relative_in_package(destination, &copy.name)))
            };
            if depth == 0 {
                self.relinked = local.values().map(place_of).collect();
            }
            super::links::editing_brush_art(doc, |doc| {
                doc.update_links_with_keys(|key: &str, link: &mut LinkInfo| {
                    if let Some(copy) = local.get(&(link_place(link), key.to_string())) {
                        (link.path, link.relative) = place_of(copy);
                        link.size = copy.size;
                        link.hash = copy.hash.clone();
                        link.modified = None;
                    }
                })
            });
        }
        if let Some(s) = self.sections.get_mut(section) {
            *s = lines;
        }
        self.visiting.remove(source);
        Ok(())
    }
}

fn package(s: &mut Session, p: &Value) -> Result<Value> {
    let package = prepare(s, p, None)?;
    match &mut s.package_hand_off {
        Some(slot) => {
            *slot = Some(package);
            Ok(Value::Null)
        }
        None => {
            let own = OwnFiles::of(s);
            package.write_over(&own, &mut |path, bytes| own.replacing(path, bytes, || write_file(path, bytes))).map(|(reply, _)| reply)
        }
    }
}

/// A package of the active document as `file.package` takes it from the session: the options, the
/// names, the report's Document Info text and the document as it is now
/// ([`Session::prepare_package`]). [`Package::write`] collects and writes it without the session,
/// on any thread.
#[derive(Clone)]
pub struct Package {
    o: Options,
    doc_path: String,
    /// The file the document's links' stored relative paths are taken from.
    links_from: String,
    /// The document's file when `doc` was taken: links are looked for by name beside it.
    links_beside: String,
    /// The files the document was read from whose reading left things out, those of the package it
    /// holds the artwork of included ([`Package::refresh`]): never written over.
    lossy_sources: Vec<super::fileio::LossySource>,
    stem: String,
    name: String,
    root: Option<PathBuf>,
    /// The document's name in `info`.
    title: String,
    info: Option<String>,
    doc: std::sync::Arc<Document>,
    document_fonts: Option<std::sync::Arc<super::documentfonts::DocumentFonts>>,
    /// The read roots in force where the package was prepared: [`Package::write`] collects under
    /// them.
    scope: crate::file_access::ScopeHandle,
    /// [`Package::asking`]'s check.
    replace_check: Option<ReplaceCheck>,
}

impl Session {
    /// Run `file.package` with `params` as a command (checked and journaled as any other) that
    /// collects and writes nothing → the package it prepared, which [`Package::write`] collects
    /// and writes (on the desktop with Background Export on, File › Package… does this on the
    /// background thread).
    pub fn prepare_package(&mut self, params: &Value) -> Result<Package> {
        self.package_hand_off = Some(None);
        let r = self.execute(C, params);
        let handed = self.package_hand_off.take().flatten();
        match (r, handed) {
            (Err(e), _) => Err(e),
            (Ok(_), Some(package)) => Ok(package),
            // Every run that succeeds hands one over; otherwise the package is prepared here.
            (Ok(_), None) => prepare(self, params, None),
        }
    }
}

/// Refuses the `name` in `file.package`'s params `p` when it can't name the package folder, as the command does, for a
/// caller that changes or saves the document before it prepares the package.
pub fn check_name(p: &Value) -> Result<()> {
    text_param(p, "name", C)?.map_or(Ok(()), names_a_folder)
}

fn names_a_folder(name: &str) -> Result<()> {
    if name.trim().is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err(bad(C, format!("`{name}` can't name a folder")));
    }
    Ok(())
}

/// What `file.package` reads from the session: the options, the checks of the document and the
/// name, the report's Document Info text and the document, or the artwork of the package prepared `earlier`
/// ([`Package::refresh`]).
fn prepare(s: &mut Session, p: &Value, earlier: Option<Package>) -> Result<Package> {
    let given_name = text_param(p, "name", C)?;
    let folder = text_param(p, "folder", C)?;
    let st = s.doc()?;
    let doc_path = st.path.clone().ok_or_else(|| bad(C, "save the document first: Package collects a saved document"))?;
    // Before anything is collected or written, here where the request's read roots are in force.
    let (art, art_path) = earlier.as_ref().map_or((&st.doc, doc_path.as_str()), |p| (&p.doc, p.links_beside.as_str()));
    super::fileio::check_scripts_of(C, art, Some(art_path), || true)?;
    let stem = Path::new(&doc_path).file_stem().map_or_else(|| "Untitled".into(), |s| s.to_string_lossy().into_owned());
    let name = given_name.map_or_else(|| format!("{stem} Folder"), str::to_string);
    names_a_folder(&name)?;
    let root = folder.map(|f| Path::new(f).join(&name));
    let scope = crate::file_access::ScopeHandle::capture();
    let mut lossy_sources: Vec<_> = super::fileio::lossy_source(st, &Value::Null).into_iter().collect();
    let title = st.title();
    // The packaged document leaves out an Export for Screens folder outside the current read roots.
    if let Some(mut earlier) = earlier {
        earlier.rename_info(&title);
        let doc = earlier.doc;
        let doc =
            if let std::borrow::Cow::Owned(kept) = super::fileio::with_readable_settings_folder(&doc) { std::sync::Arc::new(kept) } else { doc };
        lossy_sources.splice(..0, earlier.lossy_sources);
        return Ok(Package { doc_path, lossy_sources, stem, name, root, title, doc, scope, ..earlier });
    }
    let o = Options {
        copy_links: switch_or(p, "copyLinks", true, C)?,
        links_folder: switch_or(p, "linksFolder", true, C)?,
        relink: switch_or(p, "relink", true, C)?,
        copy_fonts: switch_or(p, "copyFonts", true, C)?,
        report: switch_or(p, "report", true, C)?,
    };
    let info = if o.report { Some(super::docinfo::report(s, false)?) } else { None };
    // The package's document leaves out an Export for Screens folder outside the read roots.
    let st = s.doc()?;
    let doc = st.doc.clone();
    let doc = if let std::borrow::Cow::Owned(kept) = super::fileio::with_readable_settings_folder(&doc) { std::sync::Arc::new(kept) } else { doc };
    let links_from = st.links_from.clone().unwrap_or_else(|| doc_path.clone());
    // The documents placed in it are read as the package is written, and their type may be drawn in
    // any open document's fonts.
    let mut places = false;
    super::links::with_brush_art(&doc).visit_placed(|_, _| places = true);
    let document_fonts = if o.copy_fonts && places { super::documentfonts::snapshot_every_font(st) } else { st.document_fonts() };
    let links_beside = doc_path.clone();
    Ok(Package {
        o,
        doc_path,
        links_from,
        links_beside,
        lossy_sources,
        stem,
        name,
        root,
        title,
        info,
        doc,
        document_fonts,
        scope,
        replace_check: None,
    })
}

impl Package {
    /// This package for `file.package`'s `params`, named by the file and title that `session`'s active document has now, as
    /// a save that ended in between left them. The artwork, its document fonts, the places its links are looked for in and
    /// the report's Document Info text stay, checked under the file access in force now.
    /// Only the name and folder of `params` are used. The other options stay as prepared.
    pub fn refresh(self, session: &mut Session, params: &Value) -> Result<Self> {
        prepare(session, params, Some(self))
    }

    /// Keep the document fonts alive until the caller releases its staging lock.
    pub fn document_fonts(&self) -> Option<std::sync::Arc<super::documentfonts::DocumentFonts>> {
        self.document_fonts.clone()
    }

    /// Names the document `title` in the report's Document Info text.
    fn rename_info(&mut self, title: &str) {
        if let Some(text) = &mut self.info {
            for label in ["Document Info: ", "\nName: "] {
                let (was, now) = (format!("{label}{}\n", self.title), format!("{label}{title}\n"));
                *text = text.replacen(&was, &now, 1);
            }
        }
    }

    /// The package, whose [`Package::write`] writes nothing into a folder and replies
    /// `{replaces: [path…]}` when `check` holds for files it would write there.
    pub fn asking(self, check: Option<ReplaceCheck>) -> Self {
        Self { replace_check: check, ..self }
    }

    /// Collect the linked files and fonts and write the package's files with `write` into
    /// `folder/name`, making its folders first, or into the zip without a folder → the reply of
    /// `file.package`, with the read roots in force where it was prepared, on any thread. The new files come before
    /// those that replace a file. When one of them fails, the new files that `write` put in place and the folders
    /// are removed again, unless a file was replaced before: the error then names each file that was replaced.
    pub fn write(self, write: &mut dyn FnMut(&str, &[u8]) -> Result<()>) -> Result<Value> {
        self.write_with_destinations(write).map(|(reply, _)| reply)
    }

    /// Write with metadata for checking source-file protection again after a confirmation.
    /// A caller staging the bytes can retain this metadata without retaining a second payload copy.
    pub fn write_with_destinations(self, write: &mut dyn FnMut(&str, &[u8]) -> Result<()>) -> Result<(Value, Option<PackageDestinations>)> {
        self.write_over(&OwnFiles::default(), write)
    }

    /// [`Package::write_with_destinations`], which writes nothing when another program changed one of the files in
    /// `own` that the package would replace.
    fn write_over(self, own: &OwnFiles, write: &mut dyn FnMut(&str, &[u8]) -> Result<()>) -> Result<(Value, Option<PackageDestinations>)> {
        self.scope.clone().run(|| {
            let mut destinations = None;
            let reply = collect_and_write(self, own, write, &mut destinations)?;
            Ok((reply, destinations))
        })
    }
}

/// [`Package::write_over`].
fn collect_and_write(
    package: Package,
    own: &OwnFiles,
    write: &mut dyn FnMut(&str, &[u8]) -> Result<()>,
    destinations: &mut Option<PackageDestinations>,
) -> Result<Value> {
    let Package {
        o,
        doc_path,
        links_from,
        links_beside,
        lossy_sources,
        stem,
        name,
        root,
        title: _,
        info,
        doc: original,
        scope: _,
        replace_check,
        document_fonts: _document_fonts,
    } = package;
    let mut doc = (*original).clone();
    let doc_name = format!("{stem}.{}", vectorcraft_format::EXTENSION);
    let base = LinkBase { doc: Some(&links_beside), relative: Some(&links_from), alternate: None };
    // After a save in another folder, links found away from their paths take the paths where they
    // were found, as a copy of the document has them.
    if links_from != doc_path || links_beside != doc_path {
        super::links::with_found_paths(&mut doc, base);
    }
    let mut collector = Collector::new(&o, root.clone(), &doc_name);
    collector.collect(&mut doc, &doc_path, &doc_name, 0, false, base)?;
    // The links that do not lead to a copy take relative paths from the destination. This comes after
    // the files were looked for by the stored relative paths, and leaves the copies' links as they are.
    if let Some(root) = &root
        && let Some(d) = super::links::with_relative_paths_except(&doc, base, &root.join(&doc_name).to_string_lossy(), &collector.relinked)
    {
        doc = d;
    }
    let mut entries = std::mem::take(&mut collector.entries);
    let doc = super::links::with_previews_apart(&doc);
    let (bytes, warning) =
        super::fileio::save_attachment(&doc, &vectorcraft_format::SaveOptions::for_doc(&doc)).map_err(|e| bad(C, e.to_string()))?;
    collector.warnings.extend(warning.map(str::to_owned));
    entries.insert(0, (doc_name.clone(), share_file(bytes)));
    let mut taken = std::mem::take(&mut collector.taken);
    let lines = collector.sections.concat();
    let missing = std::mem::take(&mut collector.missing);
    let skipped = std::mem::take(&mut collector.skipped);
    let warnings = std::mem::take(&mut collector.warnings);
    let fonts = collector.fonts;
    let links = collector.copies.len();
    let copied_sources: Vec<String> = collector.copies.keys().map(|(path, _)| path.clone()).collect();

    // The report.
    if let Some(info) = info {
        let report_name = free_name(&format!("{stem} Report.txt"), &mut taken);
        let mut text = format!("Package: {doc_name}\nFrom: {}\n\n", shown_path(&doc_path));
        lines.iter().for_each(|l| text.push_str(&format!("{l}\n")));
        text.push_str(&info);
        entries.push((report_name, Arc::new(text.into_bytes())));
    }

    let files: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
    let mut out = json!({ "files": files, "links": links, "fonts": fonts, "missingLinks": missing, "skippedFonts": skipped, "warnings": warnings });
    match root {
        Some(root) => {
            // Never replace the open document, a file it was read from when reading it left things
            // out, or a file it links to: the folder may be the document's own.
            let paths: Vec<String> = entries.iter().map(|(rel, _)| package_path(&root, rel).to_string_lossy().into_owned()).collect();
            let ready = ReadyFiles::new(paths.iter().zip(&entries).map(|(path, (_, bytes))| (path.as_str(), bytes.as_slice(), ())));
            let lossy = lossy_sources.iter().flat_map(|source| source.files()).map(|f| f.file.clone());
            let sources: Vec<String> = std::iter::once(doc_path).chain(lossy).chain(copied_sources).collect();
            let unlisted = lossy_sources.into_iter().filter(|source| !source.lists_every_file()).collect();
            let guard = PackageDestinations { paths: ready.paths().map(PathBuf::from).collect(), sources, unlisted };
            guard.check_remaining(0)?;
            check_replaceable(paths.iter().map(String::as_str))?;
            let check = guard.checking();
            *destinations = Some(guard);
            let replaced = replaced(replace_check.as_ref(), paths.iter().map(String::as_str));
            if !replaced.is_empty() {
                return Ok(replaces_reply(&replaced));
            }
            ready.paths().try_for_each(|path| own.check(path))?;
            let folders: BTreeSet<&str> = paths.iter().filter_map(|path| Path::new(path).parent()?.to_str()).collect();
            let folders: Vec<&str> = folders.into_iter().collect();
            ready.write(&folders, |path, bytes, ()| {
                // Again right before the write: the path may lead to one of those files by now.
                check(Path::new(path))?;
                write(path, bytes).map(|()| true)
            })?;
            out["folder"] = json!(root.to_string_lossy());
        }
        None => {
            let named: Vec<(String, &[u8])> = entries.iter().map(|(rel, b)| (format!("{name}/{rel}"), b.as_slice())).collect();
            let zip = zip(&named)?;
            out["name"] = json!(format!("{name}.zip"));
            out["bytes"] = json!(zip.len());
            out["dataBase64"] = json!(vectorcraft_format::base64_encode(&zip));
        }
    }
    Ok(out)
}

/// Source and destination names retained independently of collected file bytes.
pub struct PackageDestinations {
    /// In the order in which [`Package::write`] gives its files to the writer.
    paths: Vec<PathBuf>,
    sources: Vec<String>,
    /// Those that no longer list every file they protect: any other file that is there may be one.
    unlisted: Vec<super::fileio::LossySource>,
}

impl PackageDestinations {
    /// Refuse remaining destinations resolving to the original document, a file it was read from
    /// when reading it left things out, or a collected source, as a hard link does too.
    pub fn check_remaining(&self, completed: usize) -> Result<()> {
        let check = self.checking();
        self.paths.iter().skip(completed).try_for_each(|path| check(path))
    }

    /// The check of [`PackageDestinations::check_remaining`] for one destination, to run right
    /// before each write. The files to keep are resolved once, here.
    pub fn checking(&self) -> impl Fn(&Path) -> Result<()> + use<> {
        let sources = super::fileio::KnownFiles::new(self.sources.iter().map(String::as_str));
        let unlisted = self.unlisted.clone();
        move |path| {
            if sources.contains(path) || unlisted.iter().any(|source| source.losses(&path.to_string_lossy()).is_some()) {
                return Err(bad(C, format!("`{}` would be overwritten by the package: choose a different folder or name", path.display())));
            }
            Ok(())
        }
    }
}

// ---------- zip archives ----------

/// The MS-DOS time and date a zip entry records: now (UTC), else 1980-01-01.
fn dos_time() -> (u16, u16) {
    let Some(t) = vectorcraft_doc::metadata::output_time() else { return (0, 0x21) };
    let [y, mo, d, h, mi, s] = vectorcraft_doc::metadata::civil(t);
    let date = (((y - 1980).clamp(0, 127) << 9) | (mo << 5) | d) as u16;
    (((h << 11) | (mi << 5) | (s / 2)) as u16, date)
}

/// A zip archive of `files` ((path with `/` separators, bytes)), each deflated, or stored when
/// that isn't smaller, every entry dated now.
pub(crate) fn zip(files: &[(String, &[u8])]) -> Result<Vec<u8>> {
    super::fileio::zip::deflate(files, dos_time(), || false).map_err(|_| bad(C, "too large for a zip archive: package to a folder"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font read from a file without a font extension (one a font manager keeps, for example) is
    /// packaged with the extension its data calls for.
    #[test]
    fn packaged_fonts_have_a_font_extension() {
        let (otf, ttc, ttf) = (b"OTTO....".as_slice(), b"ttcf....".as_slice(), b"\0\x01\0\0....".as_slice());
        let name = |path: Option<&str>, data: &[u8]| packaged_name(path.map(Path::new), "Some Family", "Bold", data);
        assert_eq!(name(Some("/fonts/A8F3C2"), otf), "A8F3C2.otf");
        assert_eq!(name(Some("/fonts/Shared Fonts.dat"), ttc), "Shared Fonts.dat.ttc");
        assert_eq!(name(Some("/fonts/Kept.TTF"), otf), "Kept.TTF");
        assert_eq!(name(Some("/fonts/Kept.otc"), ttc), "Kept.otc");
        assert_eq!(name(None, ttf), "SomeFamily-Bold.ttf");
    }

    /// The pages of a file are those placed by the links that lead to it, not those placed by other
    /// links with its stored path, nor by links of its own place that show other content.
    #[test]
    fn a_file_has_the_pages_its_own_links_place() {
        let page = |n: u32| (n, false, vectorcraft_doc::PageBox::Crop);
        let link = |relative: &str, key: &str| (("gone/a.pdf".to_string(), Some(relative.to_string())), key.to_string());
        let placed = BTreeMap::from([
            (link("one/a.pdf", "old"), vec![page(1), page(2)]),
            (link("one/a.pdf", "new"), vec![page(4)]),
            (link("two/a.pdf", "old"), vec![page(3)]),
            (link("same/a.pdf", "old"), vec![page(2)]),
        ]);
        assert_eq!(pages_placed(&placed, &[link("one/a.pdf", "old"), link("same/a.pdf", "old")]), Some(vec![page(1), page(2)]));
        assert_eq!(pages_placed(&placed, &[link("one/a.pdf", "new")]), Some(vec![page(4)]));
        assert_eq!(pages_placed(&placed, &[link("two/a.pdf", "old")]), Some(vec![page(3)]));
        assert_eq!(pages_placed(&placed, &[link("three/a.pdf", "old")]), None);
    }
}
