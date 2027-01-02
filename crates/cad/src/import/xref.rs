//! External references: the drawings a drawing's xref blocks name, read through [`Xrefs::read`]
//! (relative paths from the folder of the drawing that names them), each drawn where its block is
//! inserted, in this drawing's unit. A referenced drawing's own references are followed too, up to
//! [`MAX_NEST`] deep, except overlays and references back to a drawing that holds them. One that
//! isn't found is left out, listed in [`super::Imported::missing_xrefs`] with a warning; [`ImportOptions::xref_paths`] gives
//! the drawing to read for a reference by its name.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use vectorcraft_doc::cancel;
use vectorcraft_doc::source::{ClosedFile, OpenFile, SPARE_MEMORY, Source, SourceError, free_memory, need_memory};

use super::ImportOptions;
use super::parts::{CANCELED, CHUNK_MEMORY, Parts, Room};
use super::reader::Drawing;
use crate::MAX_NEST;
use crate::dwg::{CANT_READ, NO_DISK, NO_MEMORY};

/// The most referenced drawings one import reads where the free memory isn't known. Elsewhere only the
/// references of a drawing that was followed before count, and this many are read for each drawing
/// ([`Loader::most`]).
pub const MAX_XREF_FILES: usize = 64;
/// The total file-byte allowance for references under the fixed limits. When free memory can
/// accommodate a drawing of this size, the loader's memory allowance no longer caps individual
/// files. Batch sizes are set separately.
pub const MAX_XREF_BYTES: u64 = 256 << 20;
/// About the most memory that a byte of a referenced drawing takes once it is read.
const MEMORY_PER_BYTE: u64 = 8;
/// How much memory the tags of referenced drawings take before the free memory is checked for more: about
/// that of drawings of [`MAX_XREF_BYTES`].
pub(super) const UNCHECKED_MEMORY: u64 = MAX_XREF_BYTES * MEMORY_PER_BYTE;
/// The most external references one import looks for, found or not, counted as [`MAX_XREF_FILES`] is.
pub const MAX_XREF_LOOKUPS: usize = 256;
/// The longest full name (`Plan|Rooms`) of an external reference that is read, in bytes. Every
/// block of the drawing it names is copied under that name.
pub const MAX_XREF_NAME: usize = 512;

const NESTED: &str = "external references nested more than 8 deep, or naming a drawing that holds them, are left out";
const TOO_MANY: &str = "external references past 64 drawings are left out";
const TOO_MANY_LOOKUPS: &str = "external references past the first 256 looked for are left out";
pub(super) const TOO_MANY_REPEATS: &str =
    "some external references of drawings that are referenced more than once are left out: there are too many of them";
/// The warning cause for a reference that exceeds available memory.
const XREF_MEMORY: &str = "needs more memory than is free";
/// The warning cause for a reference whose file isn't a drawing.
const NOT_A_DRAWING: &str = "isn't a drawing that can be read";
const LONG_NAME: &str = "external references whose full names are longer than 512 bytes are left out";

/// The file of a referenced drawing.
#[derive(Clone, Debug)]
pub enum XrefData {
    /// Its bytes.
    Memory(Arc<Vec<u8>>),
    /// On disk, to be read in parts.
    Disk(Arc<OpenFile>),
}

impl XrefData {
    /// The file as readers take it.
    pub fn source(&self) -> Source<'_> {
        match self {
            Self::Memory(bytes) => Source::Shared(bytes),
            Self::Disk(file) => Source::File(file),
        }
    }
}

/// What [`Xrefs::read`] found at a path.
#[derive(Clone, Debug)]
pub enum XrefFile {
    /// No file there (or it may not be read).
    NotFound,
    /// The file at `path` holds more bytes than the import may still read.
    TooLarge { path: String },
    /// The file at `path` was found but could not be read for `why`.
    Unreadable { path: String, why: String },
    /// The file and its path.
    Read { path: String, file: XrefData },
}

impl XrefFile {
    /// The file at `path` that holds `bytes`.
    pub fn in_memory(path: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self::Read { path: path.into(), file: XrefData::Memory(Arc::new(bytes)) }
    }
}

/// Where the import reads the drawings external references name.
pub struct Xrefs<'r> {
    /// The path of the drawing being imported, when it has one.
    pub path: Option<&'r str>,
    /// The file at a path stored in a drawing, a relative one found from the folder of the drawing
    /// at the second argument's path (`None`: a drawing without a path), when it holds at most the
    /// third argument's bytes.
    pub read: &'r dyn Fn(&str, Option<&str>, u64) -> XrefFile,
    /// The file at a path [`ImportOptions::xref_paths`] gives, when it holds at most the second
    /// argument's bytes.
    pub given: &'r dyn Fn(&str, u64) -> XrefFile,
    /// The same string for every path of one file (a link or a `..` resolved), to find references
    /// back to a drawing that holds them.
    pub identity: &'r dyn Fn(&str) -> String,
}

impl Xrefs<'_> {
    /// No drawing is read: every external reference is missing.
    pub fn none() -> Xrefs<'static> {
        Xrefs { path: None, read: &|_, _, _| XrefFile::NotFound, given: &|_, _| XrefFile::NotFound, identity: &str::to_string }
    }
}

/// An external reference: the drawing a block names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Xref {
    /// The block's name (a nested one's with its parents': `Plan|Doors`).
    pub name: String,
    /// The path it names, as stored.
    pub path: String,
}

/// A drawing read for the references that name it.
pub(super) struct ReadDrawing {
    /// The drawing's tags and any source needed to read its entities again.
    pub parts: Parts<'static>,
    /// Its own external references.
    refs: Vec<Named>,
}

/// What a file of a reference came to when it was read.
struct Known {
    /// The version of the file. Another one is read again.
    version: ReadVersion,
    /// The drawing, or why the file can't be read.
    read: Result<Rc<ReadDrawing>, String>,
}

/// The version of a file that was read, which tells whether it is still the same.
enum ReadVersion {
    Memory(Arc<Vec<u8>>),
    Disk(ClosedFile),
}

impl ReadVersion {
    fn of(file: &XrefData) -> Self {
        match file {
            XrefData::Memory(bytes) => Self::Memory(bytes.clone()),
            XrefData::Disk(file) => Self::Disk(file.to_reopen()),
        }
    }

    fn matches(&self, file: &XrefData) -> bool {
        match (self, file) {
            (Self::Memory(read), XrefData::Memory(file)) => read == file,
            (Self::Disk(read), XrefData::Disk(file)) => read.is_version_of(file),
            _ => false,
        }
    }
}

impl ReadDrawing {
    /// Reads the drawing in `file`, or tells why it can't be read.
    fn read(file: XrefData, room: Room) -> Result<Self, String> {
        let parts = Parts::read_owned(file, room)?;
        let refs = {
            let d = Drawing::read(parts.document());
            (d.sections > 0).then(|| named(&d))
        };
        refs.map(|refs| Self { parts, refs }).ok_or_else(|| NOT_A_DRAWING.into())
    }
}

/// A reference whose drawing was read.
pub(super) struct File {
    /// The drawing, shared by the references to one file.
    pub drawing: Rc<ReadDrawing>,
    /// The drawing naming it: an index into the files, `None` for the imported drawing.
    pub parent: Option<usize>,
    /// Its block in the parent (upper case).
    pub block: String,
    /// The reference's name (a nested one's with its parents': `Plan|Doors`).
    pub name: String,
    /// The path of the file read.
    pub path: String,
}

/// An external reference block of a drawing: its key (upper case), its name, the path it names,
/// whether it is an overlay.
type Named = (String, String, Option<String>, bool);

/// The direct external references of `d`.
pub(super) fn named(d: &Drawing<'_>) -> Vec<Named> {
    let mut out: Vec<Named> = d
        .blocks
        .iter()
        .filter(|(_, b)| b.xref && !b.dependent && !b.name.contains('|'))
        .map(|(k, b)| (k.clone(), b.name.clone(), b.xref_path.clone(), b.overlay))
        .collect();
    // Hash order isn't the file's: sorted, the reads and warnings come in the same order every time.
    out.sort();
    out
}

/// The free memory where a drawing may go by it: the web app keeps to [`MAX_XREF_BYTES`].
fn known_free_memory() -> Option<u64> {
    if cfg!(target_family = "wasm") { None } else { free_memory() }
}

/// How many external references of one drawing an import looks for: [`MAX_XREF_LOOKUPS`] where the free
/// memory isn't known, else all of them.
pub fn xref_lookups() -> usize {
    if known_free_memory().is_some() { usize::MAX } else { MAX_XREF_LOOKUPS }
}

/// The drawing whose references are read.
#[derive(Clone, Copy, Default)]
pub(super) struct Holder<'a> {
    /// Its index into the files, `None` for the imported drawing.
    file: Option<usize>,
    /// Its path, when it has one.
    path: Option<&'a str>,
    /// What the full names of its references start with.
    prefix: &'a str,
    /// How deep its references are.
    depth: u32,
    /// Whether its references were followed before, for another reference to it.
    repeated: bool,
}

impl<'a> Holder<'a> {
    /// The imported drawing, at `path` when it has one.
    pub fn imported(path: Option<&'a str>) -> Self {
        Self { path, ..Self::default() }
    }
}

/// Reads the drawings of an import's external references.
pub(super) struct Loader<'o, 'r> {
    /// The paths [`ImportOptions::xref_paths`] gives, by name in upper case (the first one given for
    /// a name).
    given: HashMap<String, String>,
    x: &'o Xrefs<'r>,
    pub files: Vec<File>,
    pub missing: Vec<Xref>,
    /// The names of the references whose files were looked for, found or not.
    pub checked: Vec<String>,
    pub warnings: Vec<String>,
    /// How much of a drawing is in memory at a time.
    room: Room,
    /// Whether free memory was known when loading began.
    pub by_memory: bool,
    /// The drawings read, or why they can't be, by their identities ([`Xrefs::identity`]).
    drawings: HashMap<String, Known>,
    bytes: u64,
    /// How many of the drawings read count ([`MAX_XREF_FILES`]).
    reads: usize,
    /// How many of the references looked for count ([`MAX_XREF_LOOKUPS`]).
    lookups: usize,
    /// The warnings given so far, each once.
    warned: HashSet<String>,
    /// The identities ([`Xrefs::identity`]) of the drawings holding the one being read, outermost first.
    chain: Vec<String>,
}

impl<'o, 'r> Loader<'o, 'r> {
    /// A loader that reads each drawing within `room`. Where the free memory decides, no more of one than
    /// a file of [`MAX_XREF_BYTES`] takes is in memory without a check for more.
    pub fn new(o: &'o ImportOptions, x: &'o Xrefs<'r>, room: Room) -> Self {
        let chain = x.path.iter().map(|p| (x.identity)(p)).collect();
        // Names match in any case, by the rule the drawing's block names follow.
        let mut given = HashMap::new();
        for (name, path) in &o.xref_paths {
            given.entry(name.to_uppercase()).or_insert_with(|| path.clone());
        }
        let by_memory = known_free_memory().is_some();
        let room = if by_memory { Room { bytes: room.bytes.min(UNCHECKED_MEMORY), ..room } } else { room };
        Loader {
            given,
            x,
            files: vec![],
            missing: vec![],
            checked: vec![],
            warnings: vec![],
            room,
            by_memory,
            drawings: HashMap::new(),
            bytes: 0,
            reads: 0,
            lookups: 0,
            warned: HashSet::new(),
            chain,
        }
    }

    /// The most of something of which `limit` is allowed: that many in all by the fixed limits, else for
    /// the imported drawing and each one read.
    fn most(&self, limit: usize) -> usize {
        if self.by_memory { limit.saturating_mul(self.drawings.len().saturating_add(1)) } else { limit }
    }

    fn warn(&mut self, w: String) {
        if self.warned.insert(w.clone()) {
            self.warnings.push(w);
        }
    }

    /// The most bytes the next drawing may hold: what is left of [`MAX_XREF_BYTES`], or what the free memory
    /// has room for where that is more. There is no limit where that holds a drawing of [`MAX_XREF_BYTES`]:
    /// a larger one is read in parts, and the memory is checked as it is read.
    fn allowance(&self) -> u64 {
        let room = known_free_memory().map_or(0, |free| free.saturating_sub(SPARE_MEMORY) / MEMORY_PER_BYTE);
        if room >= MAX_XREF_BYTES { u64::MAX } else { MAX_XREF_BYTES.saturating_sub(self.bytes).max(room) }
    }

    /// Read the drawings that `refs`, the references of `of`, name, and theirs.
    pub fn load(&mut self, refs: &[Named], of: Holder<'_>) {
        for named in refs {
            if cancel::is_cancelled() {
                return;
            }
            // A referenced drawing's overlays aren't shown where it is referenced.
            let (.., overlay) = named;
            if *overlay && of.file.is_some() {
                continue;
            }
            if of.repeated
                && self.by_memory
                && (self.reads >= self.most(MAX_XREF_FILES) || (self.given.is_empty() && self.lookups >= self.most(MAX_XREF_LOOKUPS)))
            {
                self.warn(TOO_MANY_REPEATS.into());
                return;
            }
            self.follow(named, of);
        }
    }

    /// Whether another reference of `of` may be read, with a warning when not. By the fixed limits all of
    /// them count, else those of a drawing whose references were followed before: a few drawings that
    /// name each other several times would otherwise be read any number of times.
    fn may_read(&mut self, of: Holder<'_>) -> bool {
        let counts = of.repeated || !self.by_memory;
        if counts && self.reads >= self.most(MAX_XREF_FILES) {
            self.warn(if self.by_memory { TOO_MANY_REPEATS } else { TOO_MANY }.into());
            return false;
        }
        true
    }

    /// Counts a lookup of a reference of `of`; false (with a warning) past the most.
    fn look_up(&mut self, of: Holder<'_>) -> bool {
        if of.repeated || !self.by_memory {
            if self.lookups >= self.most(MAX_XREF_LOOKUPS) {
                self.warn(if self.by_memory { TOO_MANY_REPEATS } else { TOO_MANY_LOOKUPS }.into());
                return false;
            }
            self.lookups += 1;
        }
        true
    }

    /// Read the drawing that `named`, a reference of `of`, names, and those it references.
    fn follow(&mut self, (key, name, path, _): &Named, of: Holder<'_>) {
        if of.prefix.len().saturating_add(name.len()) > MAX_XREF_NAME {
            self.warn(LONG_NAME.into());
            return;
        }
        let full = format!("{}{name}", of.prefix);
        // A path given for this reference (one found where it was asked for) wins.
        let given = self.given.get(&full.to_uppercase()).cloned();
        // A missing reference is listed with the path its drawing stores, not the one tried.
        let listed = path.clone().unwrap_or_default();
        let Some(stored) = given.clone().or_else(|| path.clone()) else {
            // Where the references of the drawing were listed before, the lookups limit how many are again.
            if self.by_memory && !self.look_up(of) {
                return;
            }
            self.warn(format!("the external reference `{full}` names no drawing: it is left out"));
            self.missing.push(Xref { name: full, path: String::new() });
            return;
        };
        if of.depth >= MAX_NEST {
            self.warn(NESTED.into());
            return;
        }
        if !self.may_read(of) {
            return;
        }
        // A path the user gave is always read: only paths the drawings store use the lookups.
        if given.is_none() && !self.look_up(of) {
            // Listed without a lookup, so that a path can still be given for it. Past the limit for drawings
            // referenced again, the list would grow without one.
            if !self.by_memory {
                self.missing.push(Xref { name: full, path: stored });
            }
            return;
        }
        self.checked.push(full.clone());
        // A given path is the user's own: it is read as given, not as a path a drawing stores.
        let max = self.allowance();
        let file = if given.is_some() { (self.x.given)(&stored, max) } else { (self.x.read)(&stored, of.path, max) };
        let why = match file {
            XrefFile::NotFound => LeftOut::NotFound,
            XrefFile::TooLarge { .. } if self.by_memory => LeftOut::NoMemory,
            XrefFile::TooLarge { .. } => LeftOut::TooLarge,
            XrefFile::Unreadable { why, .. } => LeftOut::Unread(why),
            XrefFile::Read { path, file } => match self.drawing(&path, file, of) {
                Ok(Some((drawing, identity, repeated))) => {
                    let index = self.files.len();
                    self.files.push(File { drawing: drawing.clone(), parent: of.file, block: key.clone(), name: full.clone(), path: path.clone() });
                    self.chain.push(identity);
                    let prefix = format!("{full}|");
                    let holder = Holder { file: Some(index), path: Some(&path), prefix: &prefix, depth: of.depth + 1, repeated };
                    self.load(&drawing.refs, holder);
                    self.chain.pop();
                    return;
                }
                Ok(None) => return,
                Err(why) if why == NO_MEMORY => LeftOut::NoMemory,
                Err(why) if why == NO_DISK || why == SourceError::Changed.to_string() => LeftOut::Unread(why),
                Err(why) if why.starts_with(CANT_READ) => LeftOut::Unread(why),
                Err(_) => LeftOut::NotADrawing,
            },
        };
        // Listed with the missing ones, so that another drawing can be given for it.
        self.warn(left_out(&full, &stored, &why));
        self.missing.push(Xref { name: full, path: listed });
    }

    /// The drawing in `file`, found at `path` for a reference of `of`, with its identity and whether its
    /// references were followed before. Returns `None` with a warning when it holds `of`.
    fn drawing(&mut self, path: &str, file: XrefData, of: Holder<'_>) -> Result<Option<(Rc<ReadDrawing>, String, bool)>, String> {
        // Every drawing found uses the allowance, including cycles and unreadable drawings.
        if of.repeated || !self.by_memory {
            self.reads += 1;
        }
        self.bytes = self.bytes.saturating_add(file.source().len());
        let identity = (self.x.identity)(path);
        if self.chain.contains(&identity) {
            self.warn(NESTED.into());
            return Ok(None);
        }
        let known = self.drawings.get(&identity);
        let repeated = of.repeated || known.is_some_and(|known| known.read.is_ok());
        // A file that is another one by now is read again, also when the first one couldn't be read.
        let known = known.filter(|known| known.version.matches(&file)).map(|known| known.read.clone());
        let read = known.unwrap_or_else(|| {
            let version = ReadVersion::of(&file);
            let read = ReadDrawing::read(file, self.room).map(Rc::new);
            if !matches!(&read, Err(why) if *why == SourceError::Changed.to_string()) {
                self.drawings.insert(identity.clone(), Known { version, read: read.clone() });
            }
            read
        });
        read.map(|drawing| Some((drawing, identity, repeated)))
    }
}

/// Why a reference that names a path is left out.
enum LeftOut {
    NotFound,
    /// Its file holds more bytes than [`MAX_XREF_BYTES`] leaves.
    TooLarge,
    /// Reading it takes more memory than is free.
    NoMemory,
    /// Its file holds no drawing that the import reads.
    NotADrawing,
    /// Its file was not read, for this reason.
    Unread(String),
}

/// The warning for the reference `name` to the file at `path`. Each case is a whole sentence, so that a
/// translation catalog can have a row for it.
fn left_out(name: &str, path: &str, why: &LeftOut) -> String {
    match why {
        LeftOut::NotFound => format!("the external reference `{name}` ({path}) wasn't found: it is left out"),
        LeftOut::TooLarge => format!("the external reference `{name}` ({path}) is past the 256 MB allowance: it is left out"),
        LeftOut::NoMemory => format!("the external reference `{name}` ({path}) {XREF_MEMORY}: it is left out"),
        LeftOut::NotADrawing => format!("the external reference `{name}` ({path}) {NOT_A_DRAWING}: it is left out"),
        LeftOut::Unread(why) => format!("the external reference `{name}` ({path}): {why}: it is left out"),
    }
}

/// The drawings of `files`, in order, one per reference. In memory-based mode, require free
/// memory after their tags exceed `unchecked` bytes.
pub(super) fn drawings(files: &[File], unchecked: u64, by_memory: bool) -> Result<Vec<Drawing<'_>>, String> {
    let mut bytes = 0u64;
    let mut out = vec![];
    for f in files {
        cancel::check().map_err(|_| CANCELED.to_string())?;
        bytes = bytes.saturating_add(f.drawing.parts.held_bytes());
        if by_memory && bytes > unchecked {
            need_memory(CHUNK_MEMORY).map_err(|_| NO_MEMORY.to_string())?;
        }
        out.push(Drawing::read(f.drawing.parts.document()));
    }
    cancel::check().map_err(|_| CANCELED.to_string())?;
    Ok(out)
}

/// Why an import fails when the art of the external reference `name` can't be read for `why`.
pub(super) fn not_drawn(name: &str, why: &str) -> String {
    format!("the external reference `{name}`: {why}")
}

/// Draw each file of `files` (children after their parents) in its parent's block, the imported
/// drawing being `root`; `drawings` are the files' drawings, in the same order.
pub(super) fn attach<'a>(root: &mut Drawing<'a>, files: &'a [File], drawings: Vec<Drawing<'a>>) -> Result<(), String> {
    // The points per unit each drawing is read in (children after their parents): a unitless
    // referenced drawing is in the unit of the drawing that references it.
    let root_points = unit_points(&root.header, None);
    let mut points: Vec<f64> = Vec::with_capacity(files.len());
    for (f, d) in files.iter().zip(&drawings) {
        cancel::check().map_err(|_| CANCELED.to_string())?;
        let inherited = f.parent.and_then(|p| points.get(p).copied()).unwrap_or(root_points);
        points.push(unit_points(&d.header, Some(inherited)));
    }
    let mut drawings: Vec<Option<Drawing<'a>>> = drawings.into_iter().map(Some).collect();
    for i in (0..files.len()).rev() {
        cancel::check().map_err(|_| CANCELED.to_string())?;
        let (Some(f), Some(child)) = (files.get(i), drawings.get_mut(i).and_then(Option::take)) else { continue };
        let host_points = f.parent.and_then(|p| points.get(p).copied()).unwrap_or(root_points);
        let child_points = points.get(i).copied().unwrap_or(host_points);
        let parent = match f.parent {
            None => Some(&mut *root),
            Some(p) => drawings.get_mut(p).and_then(Option::as_mut),
        };
        if let Some(parent) = parent {
            let scale = if host_points > 0.0 { child_points / host_points } else { 1.0 };
            parent.attach(&f.block, child, scale, (Some(&f.path), f.drawing.parts.not_held()));
        }
    }
    cancel::check().map_err(|_| CANCELED.to_string())
}

/// Points per unit of a drawing with header `h`. A unitless drawing is in `inherited` (the unit of
/// the drawing that references it); the unitless imported drawing is in the unit the import reports
/// for it: inches when its `$MEASUREMENT` is imperial, millimetres otherwise.
fn unit_points(h: &super::reader::Header, inherited: Option<f64>) -> f64 {
    super::build::insunits_points(h.insunits).or(inherited).unwrap_or_else(|| {
        if h.measurement == Some(0) { vectorcraft_doc::Unit::Inches.points() } else { vectorcraft_doc::Unit::Millimeters.points() }
    })
}

/// Reference loader tests for memory allowances and conversion errors.
#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use std::cell::Cell;
    use vectorcraft_doc::source::with_free;

    /// Loads one reference after charging the given number of bytes to the fixed allowance.
    fn load_reference(bytes: &[u8], spent: u64) -> (usize, Vec<Xref>, Vec<String>) {
        let options = ImportOptions::default();
        let read = |path: &str, _: Option<&str>, max| {
            if bytes.len() as u64 <= max { XrefFile::in_memory(path, bytes.to_vec()) } else { XrefFile::TooLarge { path: path.into() } }
        };
        let xrefs = Xrefs { read: &read, ..Xrefs::none() };
        let mut loader = Loader::new(&options, &xrefs, Room::default());
        loader.bytes = spent;
        loader.load(&[("PLAN".into(), "Plan".into(), Some("plan.dwg".into()), false)], Holder::default());
        (loader.files.len(), loader.missing, loader.warnings)
    }

    /// Free memory extends the fixed allowance for a read, and less memory leaves the reference out.
    #[test]
    fn a_reference_can_use_more_than_the_remaining_fixed_allowance() {
        let bytes = b"0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n";
        let free = SPARE_MEMORY + MEMORY_PER_BYTE * bytes.len() as u64;
        let load = |free| with_free(Some(free), None, || load_reference(bytes, MAX_XREF_BYTES - 1));
        let (loaded, missing, _) = load(free);
        assert_eq!(loaded, 1);
        assert!(missing.is_empty());

        let (loaded, missing, warnings) = load(free - 1);
        assert_eq!(loaded, 0);
        assert_eq!(missing, [Xref { name: "Plan".into(), path: "plan.dwg".into() }]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(XREF_MEMORY), "{warnings:?}");
    }

    /// Where the free memory isn't known, a file past the fixed allowance is left out for its size.
    #[test]
    fn a_reference_past_the_fixed_allowance_says_so() {
        let (loaded, missing, warnings) = with_free(None, None, || load_reference(b"0\nEOF\n", MAX_XREF_BYTES));
        assert_eq!((loaded, missing.len()), (0, 1));
        assert_eq!(warnings, ["the external reference `Plan` (plan.dwg) is past the 256 MB allowance: it is left out"]);
    }

    /// Free memory for a drawing of the fixed allowance lifts the limit on a file's size, and past the
    /// allowance less memory gives an eighth of itself.
    #[test]
    fn the_size_of_a_reference_has_no_limit_where_the_fixed_allowance_fits_in_memory() {
        let options = ImportOptions::default();
        let none = Xrefs::none();
        let allowance = |free| {
            with_free(free, None, || {
                let mut loader = Loader::new(&options, &none, Room::default());
                loader.bytes = MAX_XREF_BYTES;
                loader.allowance()
            })
        };
        let enough = SPARE_MEMORY + MAX_XREF_BYTES * MEMORY_PER_BYTE;
        assert_eq!(allowance(Some(enough)), u64::MAX);
        assert_eq!(allowance(Some(enough - 1)), MAX_XREF_BYTES - 1);
        assert_eq!(allowance(None), 0);
    }

    /// Two references to one file share the drawing that is read from it.
    #[test]
    fn a_file_named_twice_is_read_once() {
        let options = ImportOptions::default();
        let read = |path: &str, _: Option<&str>, _| XrefFile::in_memory(path, b"0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n".to_vec());
        let xrefs = Xrefs { read: &read, ..Xrefs::none() };
        let mut loader = Loader::new(&options, &xrefs, Room::default());
        let named = |name: &str, path: &str| (name.to_uppercase(), name.to_string(), Some(path.to_string()), false);
        loader.load(&[named("A", "plan.dxf"), named("B", "plan.dxf"), named("C", "other.dxf")], Holder::default());
        let [a, b, c] = &loader.files[..] else { panic!("{:?}", loader.warnings) };
        assert!(Rc::ptr_eq(&a.drawing, &b.drawing));
        assert!(!Rc::ptr_eq(&a.drawing, &c.drawing));
        // Each reference to it counts for the memory that the drawings take.
        let each = a.drawing.parts.held_bytes();
        let made = |free, unchecked, by_memory| with_free(free, None, || drawings(&loader.files, unchecked, by_memory).map(|d| d.len()));
        assert_eq!(made(Some(0), each * 3, true), Ok(3));
        assert_eq!(made(Some(0), each * 3 - 1, true), Err(NO_MEMORY.to_string()));
        assert_eq!(made(Some(SPARE_MEMORY + CHUNK_MEMORY), 0, true), Ok(3));
        assert_eq!(made(None, 0, true), Err(NO_MEMORY.to_string()));
        assert_eq!(made(None, 0, false), Ok(3));

        let drawings_ready = drawings(&loader.files, each * 3, true).unwrap();
        let mut root = Drawing::read(a.drawing.parts.document());
        let token = cancel::CancelToken::new();
        token.cancel();
        cancel::scope(&token, None, || {
            assert_eq!(drawings(&loader.files, each * 3, true).err().as_deref(), Some(CANCELED));
            assert_eq!(attach(&mut root, &loader.files, drawings_ready).err().as_deref(), Some(CANCELED));
        });
    }

    /// A file that can't be read is not read again for another reference, unless it was replaced since.
    #[test]
    fn a_file_replaced_after_it_could_not_be_read_is_read_again() {
        let options = ImportOptions::default();
        let replaced = Cell::new(false);
        let read = |path: &str, _: Option<&str>, _| {
            let bytes: &[u8] = if replaced.get() { b"0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n" } else { b"not a drawing" };
            XrefFile::in_memory(path, bytes.to_vec())
        };
        let xrefs = Xrefs { read: &read, ..Xrefs::none() };
        let mut loader = Loader::new(&options, &xrefs, Room::default());
        let mut load = |name: &str| {
            loader.load(&[(name.to_uppercase(), name.to_string(), Some("plan.dxf".to_string()), false)], Holder::default());
            (loader.files.len(), loader.missing.len())
        };
        assert_eq!([load("A"), load("B")], [(0, 1), (0, 2)]);
        replaced.set(true);
        assert_eq!(load("C"), (1, 2));
    }

    /// The warning for a file that the system did not read gives the system's error.
    #[test]
    fn a_reference_the_system_does_not_read_says_why() {
        let options = ImportOptions::default();
        let bytes = Arc::new(b"0\nEOF\n".to_vec());
        let read = |path: &str, _: Option<&str>, _| XrefFile::Read { path: path.into(), file: XrefData::Memory(bytes.clone()) };
        let xrefs = Xrefs { read: &read, ..Xrefs::none() };
        let warning = |why: &str| {
            let mut loader = Loader::new(&options, &xrefs, Room::default());
            loader.drawings.insert("plan.dwg".into(), Known { version: ReadVersion::Memory(bytes.clone()), read: Err(why.into()) });
            loader.load(&[("PLAN".into(), "Plan".into(), Some("plan.dwg".into()), false)], Holder::default());
            loader.warnings
        };
        let why = format!("{CANT_READ}no files");
        assert_eq!(warning(&why), [format!("the external reference `Plan` (plan.dwg): {why}: it is left out")]);
        assert_eq!(warning("damaged"), [format!("the external reference `Plan` (plan.dwg) {NOT_A_DRAWING}: it is left out")]);
    }

    #[test]
    fn a_given_nested_path_bypasses_the_repeat_lookup_limit() {
        let options = ImportOptions { xref_paths: vec![("Plan|Door".into(), "door.dxf".into())], ..ImportOptions::default() };
        let given = |path: &str, _| XrefFile::in_memory(path, b"0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n".to_vec());
        let xrefs = Xrefs { given: &given, ..Xrefs::none() };
        with_free(Some(u64::MAX), None, || {
            let mut loader = Loader::new(&options, &xrefs, Room::default());
            loader.lookups = loader.most(MAX_XREF_LOOKUPS);
            let holder = Holder { prefix: "Plan|", depth: 1, repeated: true, ..Holder::default() };
            let named = |name: &str| (name.to_uppercase(), name.into(), Some("gone.dxf".into()), false);
            loader.load(&[named("A"), named("Door")], holder);
            assert_eq!(loader.warnings, [TOO_MANY_REPEATS]);
            let [door] = &loader.files[..] else { panic!("expected one reference") };
            assert_eq!((&*door.name, &*door.path), ("Plan|Door", "door.dxf"));
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_dwg_reference_that_does_not_fit_in_memory_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.dwg");
        std::fs::write(&path, b"AC1015").unwrap();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len((8 << 30) + 1).unwrap();
        let read = |stored: &str, _: Option<&str>, _| {
            let file = OpenFile::open(&path).unwrap();
            XrefFile::Read { path: stored.into(), file: XrefData::Disk(Arc::new(file)) }
        };
        let xrefs = Xrefs { read: &read, ..Xrefs::none() };
        let options = ImportOptions::default();
        with_free(Some(8 << 30), None, || {
            let mut loader = Loader::new(&options, &xrefs, Room::default());
            loader.load(&[("PLAN".into(), "Plan".into(), Some("plan.dwg".into()), false)], Holder::default());
            assert!(loader.files.is_empty());
            assert_eq!(loader.warnings, [format!("the external reference `Plan` (plan.dwg) {XREF_MEMORY}: it is left out")]);
        });
    }

    #[test]
    fn an_alias_retries_a_file_changed_during_its_first_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.dxf");
        let bytes = b"0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n8\n0\n2\nChild\n70\n4\n10\n0\n20\n0\n3\nChild\n1\nchild.dxf\n0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nENDSEC\n0\nEOF\n";
        std::fs::write(&path, bytes).unwrap();
        let first = Arc::new(OpenFile::open(&path).unwrap());
        let read = |stored: &str, _: Option<&str>, _| {
            let file = match stored {
                "plan.dxf" => first.clone(),
                "./plan.dxf" => Arc::new(OpenFile::open(&path).unwrap()),
                _ => return XrefFile::NotFound,
            };
            XrefFile::Read { path: stored.into(), file: XrefData::Disk(file) }
        };
        let identity = |path: &str| path.trim_start_matches("./").to_owned();
        let xrefs = Xrefs { read: &read, identity: &identity, ..Xrefs::none() };
        let options = ImportOptions::default();
        let changed = Cell::new(false);
        let changed_path = path.clone();
        let sink = Rc::new(move |_, _, step: &str| {
            if step == vectorcraft_doc::source::READ_STEP && !changed.replace(true) {
                std::fs::write(&changed_path, [bytes.as_slice(), b"\n"].concat()).unwrap();
            }
        });
        let refs = [("A".into(), "A".into(), Some("plan.dxf".into()), false), ("B".into(), "B".into(), Some("./plan.dxf".into()), false)];
        with_free(Some(u64::MAX), None, || {
            let mut loader = Loader::new(&options, &xrefs, Room::default());
            cancel::scope(&cancel::CancelToken::new(), Some(sink), || loader.load(&refs, Holder::default()));
            assert_eq!(
                loader.missing,
                [Xref { name: "A".into(), path: "plan.dxf".into() }, Xref { name: "B|Child".into(), path: "child.dxf".into() }]
            );
            assert_eq!(loader.files.len(), 1);
            assert_eq!(loader.files[0].name, "B");
            assert_eq!(loader.lookups, 0);
            assert!(loader.warnings.iter().any(|w| w.contains(&SourceError::Changed.to_string())), "{:?}", loader.warnings);
        });
    }

    /// A referenced DWG that cannot write its temporary DXF reports the disk-space error.
    #[cfg(not(all(target_os = "freebsd", target_arch = "aarch64")))]
    #[test]
    fn a_referenced_dwg_reports_full_temporary_storage() {
        crate::dwg::allow_in_process();
        let dxf = b"0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1018\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nLINE\n8\nDiskTest\n10\n0\n20\n0\n11\n42\n21\n42\n0\nENDSEC\n0\nEOF\n";
        let dwg = craft_dwg::dxf_to_dwg_as(dxf, "AC1018").unwrap();
        let (loaded, missing, warnings) = with_free(None, Some(0), || crate::rendition::on_disk(|| load_reference(&dwg, 0)));
        assert_eq!(loaded, 0);
        assert_eq!(missing, [Xref { name: "Plan".into(), path: "plan.dwg".into() }]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains(NO_DISK), "{warnings:?}");
    }
}
