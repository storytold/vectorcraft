//! Opening and placing DXF and DWG drawings: the `dxf` options `document.open` and `file.place` read
//! (layout, scale or fit, lineweights, centring, merged layers, the files of external references)
//! and `document.dxfInfo` (layouts, layers, units, external references) for the DXF Import Options
//! dialog. The drawings external references name are read from disk ([`read_xref`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_cad::{ImportOptions, XrefData, XrefFile, Xrefs};
use vectorcraft_doc::{Document, Unit};

use super::super::{CommandSpec, Result, Session, always, bad, cmd, str_param};
use super::reader::{Read, Reading, Source};
use super::{document_path, err, file_stamp, source};

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "document.dxfInfo",
        "DXF Info",
        [],
        None,
        "{path} or {name?, dataBase64} what a DXF or DWG drawing holds → {version (2018, R12…; a DWG's is that of the DXF it converts to), units (its drawing unit: Millimeters, Inches, Unitless…), layouts: [\"Model\", paper layouts…], layers: [name…], xrefs: [{name, path (as stored), found (the file found at its stored path as document.open looks for it, or null; the file is not read and xrefPaths is not applied, so an import can still leave it out), checked (false past the first 256 references with a stored path in the web app or where the free memory isn't known: found is null because the file was not looked for, not because it is missing)}] (its external references and overlays), unit, scale (the default ratio: 1 unit = scale drawing units, the drawing at 1:1)}",
        always,
        dxf_info
    )]
}

/// The `dxf` params, as they come.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Params {
    layout: Option<String>,
    fit: Option<bool>,
    fit_to: Option<[f64; 2]>,
    unit: Option<String>,
    scale: Option<f64>,
    scale_lineweights: Option<bool>,
    center: Option<bool>,
    merge_layers: Option<bool>,
    xref_paths: Option<BTreeMap<String, String>>,
}

/// The DXF import options in `p` (the `dxf` object of `document.open` and `file.place`).
pub fn options(cmd: &str, p: Option<&Value>) -> Result<ImportOptions> {
    let d = ImportOptions::default();
    let Some(p) = p.filter(|v| !v.is_null()) else { return Ok(d) };
    if !p.is_object() {
        return Err(bad(cmd, "dxf must be an object of DXF import options"));
    }
    let q = Params::deserialize(p).map_err(|e| bad(cmd, format!("dxf: {e}")))?;
    let unit = match q.unit.as_deref() {
        None => None,
        Some(u) => Some(Unit::named(u).ok_or_else(|| bad(cmd, format!("dxf unit `{u}`: a unit such as mm, cm, in or pt")))?),
    };
    if let Some(s) = q.scale
        && !(s.is_finite() && vectorcraft_cad::SCALE_RANGE.contains(&s))
    {
        return Err(bad(cmd, format!("dxf scale must be a positive number up to {}, not {s}", vectorcraft_cad::SCALE_RANGE.end())));
    }
    let fit_to = match q.fit_to {
        None => d.fit_to,
        Some([w, h]) if w > 0.0 && h > 0.0 && w.max(h) <= crate::MAX_COORD => (w, h),
        Some(_) => return Err(bad(cmd, "dxf fitTo must be [width, height], positive")),
    };
    let given = q.xref_paths.unwrap_or_default();
    if let Some((name, _)) = given.iter().find(|(n, p)| n.trim().is_empty() || p.trim().is_empty()) {
        return Err(bad(cmd, format!("dxf xrefPaths: `{name}` must name an external reference and give a file's path")));
    }
    // A relative path is taken from the working folder, as the path of the file opened is.
    let xref_paths: Vec<(String, String)> = given.into_iter().map(|(n, p)| (n, super::absolute_path(&p))).collect();
    // Reference names match in any case, so two names that differ only in case must give one file.
    // On Windows `\` and `/` both separate folders, so they spell the same file. `.` segments and
    // repeated separators before the file name are dropped from a local path; a network, device or
    // verbatim path (starting `//` or `\\`) is compared as written. The folders named must
    // otherwise be spelled alike, since nested references are looked for from the folder the path
    // names.
    let spelled = |p: &str| {
        let p = if cfg!(windows) { p.replace('\\', "/") } else { p.to_string() };
        if p.starts_with("//") {
            return p;
        }
        let lead = if p.starts_with('/') { "/" } else { "" };
        let segments: Vec<&str> = p.split('/').collect();
        let last = segments.len().saturating_sub(1);
        // A trailing `/` or `/.` asks for a folder, so it is kept.
        let kept = |(i, s): &(usize, &str)| *i == last || !(s.is_empty() || *s == ".");
        let parts: Vec<&str> = segments.into_iter().enumerate().filter(kept).map(|(_, s)| s).collect();
        format!("{lead}{}", parts.join("/"))
    };
    let mut by_name: BTreeMap<String, String> = BTreeMap::new();
    for (name, path) in &xref_paths {
        let path = spelled(path);
        if let Some(other) = by_name.insert(name.to_uppercase(), path.clone())
            && other != path
        {
            return Err(bad(cmd, format!("dxf xrefPaths: `{name}` names a reference another entry gives a different file")));
        }
    }
    Ok(ImportOptions {
        layout: q.layout.filter(|l| !l.trim().is_empty()),
        fit: q.fit.unwrap_or(d.fit),
        fit_to,
        unit,
        scale: q.scale,
        scale_lineweights: q.scale_lineweights.unwrap_or(d.scale_lineweights),
        center: q.center.unwrap_or(d.center),
        merge_layers: q.merge_layers.unwrap_or(d.merge_layers),
        xref_paths,
    })
}

/// Reads a DXF or DWG drawing (or DWG template) in parts. A DWG drawing is read as the DXF craft-dwg
/// converts it to. External references are found from the drawing's folder (when it has a path).
pub(super) fn read(file: Source<'_>, reading: &Reading<'_>) -> Result<Read> {
    let opts = reading.options;
    let (doc, warnings) = import(file, &opts.dxf, opts.path.as_deref(), opts.xrefs.as_ref())?;
    Ok(Read::of(doc, warnings))
}

/// Import a DXF or DWG drawing, the one at `path` when it has one → the document and import notes.
/// Its external references draw the drawings found by [`read_xref`]. When given, `xrefs` keeps the
/// first import's files and identities for references that fall back to their first read.
fn import(file: Source<'_>, o: &ImportOptions, path: Option<&str>, xrefs: Option<&KeptXrefs>) -> Result<(Document, Vec<String>)> {
    let r = match xrefs {
        None => import_drawing_from(file, o, path),
        Some(kept) => {
            let path = path.map(super::absolute_path);
            let xrefs = Xrefs {
                path: path.as_deref(),
                read: &|stored, from, max| {
                    let key =
                        document_path(stored, from).map_or_else(|_| XrefKey::Unresolved(stored.to_owned(), from.map(str::to_owned)), XrefKey::Stored);
                    kept.keep(key, max, read_xref(stored, from, max))
                },
                given: &|path, max| kept.keep(XrefKey::Given(path.to_owned()), max, read_given_xref(path, max)),
                identity: &|reference| kept.identity(reference, path.as_deref()),
            };
            kept.0.lock().unwrap_or_else(PoisonError::into_inner).start_import();
            let result = vectorcraft_cad::import_from(file, o, &xrefs);
            kept.0.lock().unwrap_or_else(PoisonError::into_inner).complete = true;
            result
        }
    };
    // A canceled read ends with an error of its own words.
    vectorcraft_doc::cancel::check()?;
    let r = r.map_err(err)?;
    Ok((r.document, r.warnings))
}

/// The files of the external references that a drawing's first read found, for a drawing that can be read
/// again ([`super::LoadOptions::xrefs`]). A later read draws a reference from here when its file is gone,
/// can't be read, is too large or isn't a drawing by then. Cycle detection uses the first file identity
/// when a reference uses kept bytes or the current identity lookup fails. Kept self-references follow
/// the drawing's current identity. It keeps files of at most [`vectorcraft_cad::MAX_XREF_BYTES`] together:
/// a later read finds the others on disk only.
#[derive(Clone, Debug, Default)]
pub struct KeptXrefs(Arc<Mutex<XrefFiles>>);

#[derive(Debug, Default)]
struct XrefFiles {
    /// The path and the bytes of each file.
    found: HashMap<XrefKey, (String, Arc<Vec<u8>>)>,
    /// Kept snapshots by resolved path.
    snapshots: HashMap<String, Vec<Arc<Vec<u8>>>>,
    /// How many bytes `found` keeps.
    kept: u64,
    /// File identities by path, including those of the drawing itself and references skipped as cycles.
    identities: HashMap<String, String>,
    /// Paths whose latest read returns the kept bytes.
    kept_paths: HashSet<String>,
    /// Paths whose latest read found the file there with the bytes of the first import.
    unchanged_paths: HashSet<String>,
    /// The first identities that this import gave files of `unchanged_paths`, which still have them.
    current_identities: HashSet<String>,
    /// The first identities that this import gave kept files, marked as earlier ones.
    earlier_identities: HashSet<String>,
    /// Whether the drawing itself is read from its first bytes ([`KeptXrefs::use_first_drawing`]).
    drawing_kept: bool,
    /// Whether the first import has finished.
    complete: bool,
    /// Whether a reference was drawn from here since [`KeptXrefs::take_used`].
    used: bool,
}

impl XrefFiles {
    /// Whether `more` bytes fit in [`vectorcraft_cad::MAX_XREF_BYTES`] with those kept.
    fn has_room(&self, more: u64) -> bool {
        self.kept.saturating_add(more) <= vectorcraft_cad::MAX_XREF_BYTES
    }

    /// Keeps the file at `path`, which holds `bytes`, for `key`.
    fn hold(&mut self, key: XrefKey, path: String, bytes: Arc<Vec<u8>>) {
        self.kept = self.kept.saturating_add(bytes.len() as u64);
        self.snapshots.entry(path.clone()).or_default().push(bytes.clone());
        self.found.insert(key, (path, bytes));
    }

    /// Another import of the drawing looks its files up again.
    fn start_import(&mut self) {
        self.current_identities.clear();
        self.earlier_identities.clear();
    }

    /// A later import found `file` at `path`.
    fn note_read_again(&mut self, path: &str, file: Source<'_>) {
        if self.snapshots.get(path).is_some_and(|first| first.iter().any(|bytes| holds(file, bytes))) {
            self.unchanged_paths.insert(path.to_owned());
        } else {
            self.unchanged_paths.remove(path);
        }
    }
}

/// How much of a file on disk is compared or hashed at a time.
pub(super) const COMPARE_STEP: usize = 1 << 20;

/// Whether `file` holds exactly `bytes`; false when it can't be read.
pub(super) fn holds(file: Source<'_>, bytes: &[u8]) -> bool {
    // Each chunk of a file is as long as the step, but the last one.
    file.len() == bytes.len() as u64
        && file.chunks(COMPARE_STEP).zip(bytes.chunks(COMPARE_STEP)).all(|(chunk, own)| chunk.is_ok_and(|chunk| *chunk == *own))
}

/// All the bytes of `file`, shared where they are in memory; `None` when they can't be read.
fn whole(file: &XrefData) -> Option<Arc<Vec<u8>>> {
    match file {
        XrefData::Memory(bytes) => Some(bytes.clone()),
        XrefData::Disk(file) => match Source::File(file).whole() {
            Ok(Source::Shared(bytes)) => Some(bytes.clone()),
            _ => None,
        },
    }
}

/// How an external reference names its file.
#[derive(Debug, PartialEq, Eq, Hash)]
enum XrefKey {
    /// The stored path resolved from the drawing's folder, before searching by file name.
    Stored(String),
    /// The stored path and the drawing's path when the stored path does not resolve.
    Unresolved(String, Option<String>),
    /// A path the user gave ([`Xrefs::given`]).
    Given(String),
}

/// Two values are equal when they keep the same files.
impl PartialEq for KeptXrefs {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl KeptXrefs {
    /// Later reads of the drawing use the bytes it was first read from, so its own identity and that of a
    /// link to it that is still there are the first ones.
    pub(crate) fn use_first_drawing(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).drawing_kept = true;
    }

    /// Uses the first identity for kept bytes, looking up the drawing itself for kept self-references
    /// unless its first bytes are read ([`Self::use_first_drawing`]). Keeps each path's first identity and
    /// falls back to it or to the path when a lookup fails. A first identity used for a later read never
    /// equals a current one, because a new file can have the inode of a deleted one. A reference that is
    /// still the file it was equals a kept one that was the same file under another name: within one
    /// import, both have the identity that the one looked up first got.
    fn identity(&self, path: &str, drawing: Option<&str>) -> String {
        let earlier = |first: Option<&String>, path: &str| first.map_or_else(|| path.to_owned(), |first| format!("first:{first}"));
        let (path, first_drawing, is_drawing) = {
            let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let first = files.identities.get(path).cloned();
            let same = drawing.filter(|drawing| first.is_some() && files.identities.get(*drawing) == first.as_ref());
            let kept = files.kept_paths.contains(path);
            match same {
                Some(drawing) if files.drawing_kept && (kept || drawing == path) => return earlier(first.as_ref(), path),
                Some(drawing) if kept => (drawing, None, true),
                None if kept => {
                    if let Some(first) = &first {
                        if files.current_identities.contains(first) {
                            return first.clone();
                        }
                        files.earlier_identities.insert(first.clone());
                    }
                    return earlier(first.as_ref(), path);
                }
                _ => (path, first.filter(|_| files.drawing_kept && same.is_some()), same.is_some()),
            }
        };
        let current = existing_file_identity(path).filter(|current| first_drawing.as_ref() != Some(current));
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(identity) = current {
            if !files.complete {
                files.identities.entry(path.to_owned()).or_insert_with(|| identity.clone());
            } else if !is_drawing && files.unchanged_paths.contains(path) && files.identities.get(path) == Some(&identity) {
                if files.earlier_identities.contains(&identity) {
                    return earlier(Some(&identity), path);
                }
                files.current_identities.insert(identity.clone());
            }
            return identity;
        }
        earlier(files.identities.get(path), path)
    }

    /// Keeps the first file read for `key` during the first import. When `file` is unreadable or invalid, or
    /// was found at another path because the kept file is gone, returns the kept file if it is a drawing of
    /// at most `max` bytes, with its own path, which its references are found from. Records which paths use
    /// kept bytes.
    fn keep(&self, key: XrefKey, max: u64, mut file: XrefFile) -> XrefFile {
        let first_path = self.0.lock().unwrap_or_else(PoisonError::into_inner).found.get(&key).map(|(path, _)| path.clone());
        let elsewhere = first_path
            .filter(|first| matches!(&file, XrefFile::Read { path, .. } if path != first))
            .is_some_and(|first| existing_file_identity(&first).is_none());
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let drawing = |file: Source<'_>| vectorcraft_cad::info_of(file).is_ok();
        if let Some((first_path, first)) = files.found.get(&key) {
            let same = matches!(&file, XrefFile::Read { file, .. } if holds(file.source(), first));
            if (elsewhere || !matches!(&file, XrefFile::Read { file, .. } if same || drawing(file.source())))
                && first.len() as u64 <= max
                && drawing(Source::Shared(first))
            {
                let (path, bytes) = (first_path.clone(), first.clone());
                files.kept_paths.insert(path.clone());
                files.used |= !same;
                return XrefFile::Read { path, file: XrefData::Memory(bytes) };
            }
        } else if !files.complete
            && let XrefFile::Read { path, file: found } = &mut file
            && files.has_room(found.source().len())
            && let Some(bytes) = whole(found)
        {
            // The import reads what is kept.
            *found = XrefData::Memory(bytes.clone());
            files.hold(key, path.clone(), bytes);
        }
        if let XrefFile::Read { path, file } = &file {
            files.kept_paths.remove(path);
            if files.complete {
                files.note_read_again(path, file.source());
            }
        }
        file
    }

    /// Whether a reference was drawn from a file kept here since this was last asked.
    pub(crate) fn take_used(&self) -> bool {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner).used)
    }
}

/// [`vectorcraft_cad::import_with`] of the drawing at `path` (when it has one; a path relative to
/// the working folder is made absolute), its external references read by [`read_xref`] and
/// [`read_given_xref`].
pub fn import_drawing(bytes: &[u8], o: &ImportOptions, path: Option<&str>) -> std::result::Result<vectorcraft_cad::Imported, String> {
    import_drawing_from(Source::Borrowed(bytes), o, path)
}

/// [`import_drawing`] of the drawing in `file`, which can be on disk.
fn import_drawing_from(file: Source<'_>, o: &ImportOptions, path: Option<&str>) -> std::result::Result<vectorcraft_cad::Imported, String> {
    let path = path.map(super::absolute_path);
    vectorcraft_cad::import_from(file, o, &Xrefs { path: path.as_deref(), read: &read_xref, given: &read_given_xref, identity: &file_identity })
}

/// The most bytes of DXF the referenced DWG conversions a preview keeps may hold together
/// ([`import_drawing_held`]).
pub const MAX_HELD_BYTES: usize = 512 << 20;

/// A drawing imported for a preview, the referenced DWG conversions kept for the dialog's later
/// reads, and why Open and Place refuse the drawing with these options, when they do: a drawing
/// that can't come in at a set scale is fitted instead, so a preview still shows its art and
/// references.
pub type PreviewDrawing = (vectorcraft_cad::Imported, Vec<vectorcraft_cad::dwg::Held>, Option<String>);

/// Import the drawing in `file`, which can be on disk, for a preview, keeping referenced DWG conversions for
/// the dialog's later reads, up to [`MAX_HELD_BYTES`] of DXF: Open or Place converts the others again.
pub fn import_drawing_held(file: Source<'_>, o: &ImportOptions, path: Option<&str>) -> std::result::Result<PreviewDrawing, String> {
    import_drawing_held_within(file, o, path, MAX_HELD_BYTES)
}

/// [`import_drawing_held`], keeping conversions of at most `budget` bytes of DXF together.
pub(super) fn import_drawing_held_within(
    file: Source<'_>,
    o: &ImportOptions,
    path: Option<&str>,
    budget: usize,
) -> std::result::Result<PreviewDrawing, String> {
    let held = std::cell::RefCell::new(HeldConversions::default());
    let keep = |file: XrefFile| {
        if let XrefFile::Read { file, .. } = &file
            && vectorcraft_cad::dwg::is_dwg(file.source().head())
        {
            let source = file.source();
            let key = vectorcraft_cad::dwg::check_input_size(source).ok().and_then(|()| bytes_key(source));
            held.borrow_mut().found(key);
            if let Some(key) = key
                && let Ok(conversion) = vectorcraft_cad::dwg::hold_from(source)
            {
                held.borrow_mut().add(key, conversion, budget);
            }
        }
        file
    };
    let path = path.map(super::absolute_path);
    let xrefs = Xrefs {
        path: path.as_deref(),
        read: &|stored, from, max| keep(read_xref(stored, from, max)),
        given: &|path, max| keep(read_given_xref(path, max)),
        identity: &file_identity,
    };
    let read = vectorcraft_cad::import_or_fitted(file, o, &xrefs);
    file.finish().map_err(|e| e.to_string())?;
    let (imported, refused) = read?;
    Ok((imported, held.into_inner().kept, refused))
}

/// The referenced DWG conversions a preview import holds.
#[derive(Default)]
pub(super) struct HeldConversions {
    /// Conversions kept for the dialog's later reads, within the budget.
    pub kept: Vec<vectorcraft_cad::dwg::Held>,
    /// How many bytes of DXF `kept` holds.
    charged: usize,
    /// The keys of the DWG drawings of `kept`.
    kept_keys: Vec<BytesKey>,
    /// The last conversion past the budget, by the key of its DWG drawing. The import
    /// reads each drawing right after it is found, so this is held only until another DWG drawing
    /// is found ([`HeldConversions::found`]).
    pub reading: Option<(BytesKey, vectorcraft_cad::dwg::Held)>,
}

/// A hash and the length of a file's bytes.
pub(super) type BytesKey = (u64, u64);

/// The [`BytesKey`] of `file`; `None` when it can't be read.
pub(super) fn bytes_key(file: Source<'_>) -> Option<BytesKey> {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for chunk in file.chunks(COMPARE_STEP) {
        h.write(&chunk.ok()?);
    }
    Some((h.finish(), file.len()))
}

impl HeldConversions {
    /// The import found the DWG drawing of `found`: the last conversion past the budget is let go
    /// before another drawing is converted, and kept for the same drawing or one `kept` holds,
    /// which needs no conversion.
    pub fn found(&mut self, found: Option<BytesKey>) {
        let Some((key, _)) = &self.reading else { return };
        if !found.is_some_and(|found| *key == found || self.kept_keys.contains(&found)) {
            self.reading = None;
        }
    }

    /// Hold `conversion` of the drawing of `key`: in `kept` while `budget` bytes of DXF allow it, else
    /// until another drawing is found.
    pub fn add(&mut self, key: BytesKey, conversion: vectorcraft_cad::dwg::Held, budget: usize) {
        // A drawing referenced again shares the conversion already kept: it is charged once.
        if self.kept.iter().any(|h| h.same(&conversion)) {
            return;
        }
        let total = self.charged.saturating_add(conversion.dxf_len());
        if total <= budget {
            self.charged = total;
            self.kept.push(conversion);
            self.kept_keys.push(key);
        } else {
            self.reading = Some((key, conversion));
        }
    }
}

/// The identity of the file at `path`, or `path` itself when the file can't be looked up.
fn file_identity(path: &str) -> String {
    existing_file_identity(path).unwrap_or_else(|| path.to_owned())
}

/// The identity of the file at `path` when it can be looked up. Uses the device and inode on Unix
/// so hard links have the same identity, or the path with links and `..` resolved.
fn existing_file_identity(path: &str) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(path) {
            return Some(format!("file:{}:{}", m.dev(), m.ino()));
        }
    }
    std::fs::canonicalize(path).ok().and_then(|p| p.into_os_string().into_string().ok())
}

/// The paths an external reference's `stored` path is looked for at, in order: as stored (a
/// relative one from the folder of the drawing at `from`), with `\` read as a folder separator, and
/// its file name alone in that folder.
fn candidates(stored: &str) -> Vec<String> {
    let mut out = vec![stored.to_string()];
    let slashed = stored.replace('\\', "/");
    if slashed != stored {
        out.push(slashed.clone());
    }
    if let Some(name) = slashed.rsplit('/').next().filter(|n| !n.is_empty() && *n != slashed) {
        out.push(name.to_string());
    }
    out
}

/// The file an external reference's `stored` path names, found from the drawing at `from` (a path
/// relative to the working folder is made absolute) as the import finds it ([`read_xref`]).
pub fn find_xref(stored: &str, from: Option<&str>) -> Option<String> {
    let from = from.map(super::absolute_path);
    locate(stored, from.as_deref()).map(|(path, _)| path)
}

/// The file an external reference's `stored` path names, found from the drawing at `from`
/// ([`candidates`]), and its size.
fn locate(stored: &str, from: Option<&str>) -> Option<(String, u64)> {
    candidates(stored).into_iter().find_map(|c| {
        let path = document_path(&c, from).ok()?;
        let (size, _) = file_stamp(&path)?;
        Some((path, size))
    })
}

/// The drawing an external reference's `stored` path names, found from the drawing at `from`, when
/// it holds at most `max` bytes ([`vectorcraft_cad::Xrefs::read`]).
pub fn read_xref(stored: &str, from: Option<&str>, max: u64) -> XrefFile {
    let Some((path, size)) = locate(stored, from) else { return XrefFile::NotFound };
    read_found(path, size, max)
}

/// The drawing at `path`, a path the user gave for an external reference, when it holds at most
/// `max` bytes ([`vectorcraft_cad::Xrefs::given`]). It is read as a file the user opens is: the
/// rules for paths stored in drawings don't apply.
pub fn read_given_xref(path: &str, max: u64) -> XrefFile {
    let Some((size, _)) = file_stamp(path) else { return XrefFile::NotFound };
    read_found(path.to_string(), size, max)
}

/// The file at `path`, `size` bytes, when it holds at most `max` bytes, opened to be read in parts.
fn read_found(path: String, size: u64, max: u64) -> XrefFile {
    if size > max {
        return XrefFile::TooLarge { path };
    }
    match super::access::open_xref(&path) {
        // The file can grow after it is measured.
        Ok(Some(file)) if file.len() > max => XrefFile::TooLarge { path },
        Ok(Some(file)) => XrefFile::Read { path, file: XrefData::Disk(Arc::new(file)) },
        Ok(None) => XrefFile::NotFound,
        Err(why) => XrefFile::Unreadable { path, why: why.to_string() },
    }
}

/// A note for each linked image of a DXF, DWG or FreeHand drawing whose file is missing (the `missing` rows
/// of [`crate::cmd::links::resolve`]): it shows a placeholder.
pub(crate) fn missing_image_notes(missing: &[Value]) -> Vec<String> {
    missing
        .iter()
        .filter_map(|row| row["name"].as_str())
        .map(|name| format!("linked image '{name}' wasn't found: a placeholder keeps its place until it is relinked"))
        .collect()
}

const INFO: &str = "document.dxfInfo";

fn dxf_info(_: &mut Session, p: &Value) -> Result<Value> {
    let path = str_param(p, "path");
    let on_disk = path.map(super::access::open_document_file).transpose()?.flatten();
    let info = match &on_disk {
        Some(file) => {
            let file = Source::File(file);
            let info = vectorcraft_cad::info_of(file);
            file.finish()?;
            info
        }
        None => vectorcraft_cad::info(&source(p, INFO)?.bytes),
    };
    vectorcraft_doc::cancel::check()?;
    let i = info.map_err(err)?;
    // As many references are looked for as an import looks for; the rest are listed unchecked.
    let most = vectorcraft_cad::xref_lookups();
    let mut lookups = 0usize;
    let xrefs: Vec<Value> = i
        .xrefs
        .iter()
        .map(|x| {
            if x.path.is_empty() {
                return json!({"name": x.name, "path": x.path, "found": null, "checked": true});
            }
            if lookups >= most || vectorcraft_doc::cancel::is_cancelled() {
                return json!({"name": x.name, "path": x.path, "found": null, "checked": false});
            }
            lookups += 1;
            json!({"name": x.name, "path": x.path, "found": find_xref(&x.path, path), "checked": true})
        })
        .collect();
    vectorcraft_doc::cancel::check()?;
    Ok(json!({
        "version": i.version,
        "units": i.units,
        "layouts": i.layouts,
        "layers": i.layers,
        "xrefs": xrefs,
        "unit": i.unit.label(),
        "scale": i.scale,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_references_kept_for_a_later_read_stay_within_their_allowance() {
        let max = vectorcraft_cad::MAX_XREF_BYTES;
        let mut files = XrefFiles::default();
        assert_eq!([max, max + 1].map(|n| files.has_room(n)), [true, false]);
        files.hold(XrefKey::Given("plan.dxf".into()), "plan.dxf".into(), Arc::new(vec![0; 10]));
        assert_eq!([max - 10, max - 9].map(|n| files.has_room(n)), [true, false]);
    }
}
