//! External references: the drawings a drawing's xref blocks name, read through [`Xrefs::read`]
//! (relative paths from the folder of the drawing that names them), each drawn where its block is
//! inserted, in this drawing's unit. A referenced drawing's own references are followed too, up to
//! [`MAX_NEST`] deep, except overlays and references back to a drawing that holds them. One that
//! isn't found is left out, listed in [`super::Imported::missing_xrefs`] with a warning; [`ImportOptions::xref_paths`] gives
//! the drawing to read for a reference by its name.

use std::collections::{HashMap, HashSet};

use craft_dxf::Tag;
use vectorcraft_doc::source::{SPARE_MEMORY, Source, free_memory};

use super::ImportOptions;
use super::parts::{Parts, Room, Want};
use super::reader::Drawing;
use crate::MAX_NEST;
use crate::dwg::{NO_DISK, NO_MEMORY};

/// The most referenced drawings one import reads.
pub const MAX_XREF_FILES: usize = 64;
/// The bytes the referenced drawings of one import may hold together whatever memory is free. More are
/// read where the free memory is known and holds them ([`Loader::allowance`]).
pub const MAX_XREF_BYTES: u64 = 256 << 20;
/// About the most memory that a byte of a referenced drawing takes once it is read.
const MEMORY_PER_BYTE: u64 = 8;
/// The most external references one import looks for, found or not.
pub const MAX_XREF_LOOKUPS: usize = 256;
/// The longest full name (`Plan|Rooms`) of an external reference that is read, in bytes. Every
/// block of the drawing it names is copied under that name.
pub const MAX_XREF_NAME: usize = 512;

const NESTED: &str = "external references nested more than 8 deep, or naming a drawing that holds them, are left out";
const TOO_MANY: &str = "external references past 64 drawings are left out";
const TOO_MANY_LOOKUPS: &str = "external references past the first 256 looked for are left out";
/// The warning cause for a reference that exceeds available memory.
const XREF_MEMORY: &str = "needs more memory than is free";
const LONG_NAME: &str = "external references whose full names are longer than 512 bytes are left out";

/// What [`Xrefs::read`] found at a path.
#[derive(Clone, Debug, PartialEq)]
pub enum XrefFile {
    /// No file there (or it may not be read).
    NotFound,
    /// The file at `path` holds more bytes than the import may still read.
    TooLarge { path: String },
    /// The file's path and bytes.
    Read { path: String, bytes: Vec<u8> },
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

/// A referenced drawing read.
pub(super) struct File {
    /// Its tags, as [`Parts::held`] has them.
    pub tags: Vec<Vec<Tag>>,
    /// The drawing naming it: an index into the files, `None` for the imported drawing.
    pub parent: Option<usize>,
    /// Its block in the parent (upper case).
    pub block: String,
    /// The reference's name (a nested one's with its parents': `Plan|Doors`).
    pub name: String,
    /// The path of the file read.
    pub path: String,
    /// What the read of it left out.
    pub notes: Vec<String>,
    /// How many bytes of DXF it has.
    pub dxf_bytes: u64,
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

/// Reads the drawings of an import's external references.
pub(super) struct Loader<'o, 'r> {
    /// The paths [`ImportOptions::xref_paths`] gives, by name in upper case (the first one given for
    /// a name).
    given: HashMap<String, String>,
    x: &'o Xrefs<'r>,
    pub files: Vec<File>,
    pub missing: Vec<Xref>,
    pub warnings: Vec<String>,
    bytes: u64,
    reads: usize,
    /// How many references were looked for ([`MAX_XREF_LOOKUPS`]).
    lookups: usize,
    /// The warnings given so far, each once.
    warned: HashSet<String>,
    /// The identities ([`Xrefs::identity`]) of the drawings holding the one being read, outermost first.
    chain: Vec<String>,
}

impl<'o, 'r> Loader<'o, 'r> {
    pub fn new(o: &'o ImportOptions, x: &'o Xrefs<'r>) -> Self {
        let chain = x.path.iter().map(|p| (x.identity)(p)).collect();
        // Names match in any case, by the rule the drawing's block names follow.
        let mut given = HashMap::new();
        for (name, path) in &o.xref_paths {
            given.entry(name.to_uppercase()).or_insert_with(|| path.clone());
        }
        Loader { given, x, files: vec![], missing: vec![], warnings: vec![], bytes: 0, reads: 0, lookups: 0, warned: HashSet::new(), chain }
    }

    fn warn(&mut self, w: String) {
        if self.warned.insert(w.clone()) {
            self.warnings.push(w);
        }
    }

    /// The most bytes the next drawing may hold: what is left of [`MAX_XREF_BYTES`], or what the free memory
    /// has room for where that is more.
    fn allowance(&self) -> u64 {
        let room = known_free_memory().map_or(0, |free| free.saturating_sub(SPARE_MEMORY) / MEMORY_PER_BYTE);
        MAX_XREF_BYTES.saturating_sub(self.bytes).max(room)
    }

    /// Read the drawings `refs` (of the drawing at `from`, file `parent`, `depth` deep, its blocks'
    /// names starting `prefix`) name, and theirs.
    pub fn load(&mut self, refs: Vec<Named>, parent: Option<usize>, from: Option<&str>, prefix: &str, depth: u32) {
        for (key, name, path, overlay) in refs {
            // A referenced drawing's overlays aren't shown where it is referenced.
            if overlay && parent.is_some() {
                continue;
            }
            if prefix.len().saturating_add(name.len()) > MAX_XREF_NAME {
                self.warn(LONG_NAME.into());
                continue;
            }
            let full = format!("{prefix}{name}");
            // A path given for this reference (one found where it was asked for) wins.
            let given = self.given.get(&full.to_uppercase()).cloned();
            // A missing reference is listed with the path its drawing stores, not the one tried.
            let listed = path.clone().unwrap_or_default();
            let Some(stored) = given.clone().or(path) else {
                self.warn(format!("the external reference `{full}` names no drawing: it is left out"));
                self.missing.push(Xref { name: full, path: String::new() });
                continue;
            };
            if depth >= MAX_NEST {
                self.warn(NESTED.into());
                continue;
            }
            if self.reads >= MAX_XREF_FILES {
                self.warn(TOO_MANY.into());
                continue;
            }
            // A path the user gave is always read: only paths the drawings store use the lookups.
            if given.is_none() {
                if self.lookups >= MAX_XREF_LOOKUPS {
                    // Listed without a lookup, so that a path can still be given for it.
                    self.warn(TOO_MANY_LOOKUPS.into());
                    self.missing.push(Xref { name: full, path: stored });
                    continue;
                }
                self.lookups += 1;
            }
            // A given path is the user's own: it is read as given, not as a path a drawing stores.
            let max = self.allowance();
            let file = if given.is_some() { (self.x.given)(&stored, max) } else { (self.x.read)(&stored, from, max) };
            let (found, bytes) = match file {
                XrefFile::Read { path, bytes } => (path, bytes),
                // Listed with the missing ones, so that a smaller drawing can be given for it.
                XrefFile::TooLarge { .. } => {
                    let past = if known_free_memory().is_some() { XREF_MEMORY } else { "is past the 256 MB allowance" };
                    self.warn(format!("the external reference `{full}` ({stored}) {past}: it is left out"));
                    self.missing.push(Xref { name: full, path: listed });
                    continue;
                }
                XrefFile::NotFound => {
                    self.warn(format!("the external reference `{full}` ({stored}) wasn't found: it is left out"));
                    self.missing.push(Xref { name: full, path: listed });
                    continue;
                }
            };
            // Every completed read uses the allowance, including cycles and unreadable drawings.
            self.reads += 1;
            self.bytes = self.bytes.saturating_add(bytes.len() as u64);
            let identity = (self.x.identity)(&found);
            if self.chain.contains(&identity) {
                self.warn(NESTED.into());
                continue;
            }
            let read = Parts::read(Source::Borrowed(&bytes), Room::default(), Want::Whole);
            let (separator, why) = match read.as_ref().err().map(String::as_str) {
                Some(NO_MEMORY) => (" ", XREF_MEMORY),
                Some(NO_DISK) => (": ", NO_DISK),
                _ => (" ", "isn't a drawing that can be read"),
            };
            let read = read.ok().and_then(|parts| {
                let inner = {
                    let d = Drawing::read(parts.document());
                    (d.sections > 0).then(|| named(&d))
                };
                let dxf_bytes = parts.dxf_bytes();
                inner.map(|inner| (parts.held, parts.notes, inner, dxf_bytes))
            });
            let Some((tags, notes, inner, dxf_bytes)) = read else {
                self.warn(format!("the external reference `{full}` ({stored}){separator}{why}: it is left out"));
                self.missing.push(Xref { name: full, path: listed });
                continue;
            };
            let index = self.files.len();
            self.files.push(File { tags, parent, block: key, name: full.clone(), path: found.clone(), notes, dxf_bytes });
            self.chain.push(identity);
            self.load(inner, Some(index), Some(&found), &format!("{full}|"), depth + 1);
            self.chain.pop();
        }
    }
}

/// Draw each file of `files` (children after their parents) in its parent's block, the imported
/// drawing being `root`; `drawings` are the files' drawings, in the same order.
pub(super) fn attach<'a>(root: &mut Drawing<'a>, files: &[File], drawings: Vec<Drawing<'a>>) {
    // The points per unit each drawing is read in (children after their parents): a unitless
    // referenced drawing is in the unit of the drawing that references it.
    let root_points = unit_points(&root.header, None);
    let mut points: Vec<f64> = Vec::with_capacity(files.len());
    for (f, d) in files.iter().zip(&drawings) {
        let inherited = f.parent.and_then(|p| points.get(p).copied()).unwrap_or(root_points);
        points.push(unit_points(&d.header, Some(inherited)));
    }
    let mut drawings: Vec<Option<Drawing<'a>>> = drawings.into_iter().map(Some).collect();
    for i in (0..files.len()).rev() {
        let (Some(f), Some(child)) = (files.get(i), drawings.get_mut(i).and_then(Option::take)) else { continue };
        let host_points = f.parent.and_then(|p| points.get(p).copied()).unwrap_or(root_points);
        let child_points = points.get(i).copied().unwrap_or(host_points);
        let parent = match f.parent {
            None => Some(&mut *root),
            Some(p) => drawings.get_mut(p).and_then(Option::as_mut),
        };
        if let Some(parent) = parent {
            let scale = if host_points > 0.0 { child_points / host_points } else { 1.0 };
            parent.attach(&f.block, child, scale, Some(&f.path));
        }
    }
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
    use vectorcraft_doc::source::with_free;

    /// Loads one reference after charging the given number of bytes to the fixed allowance.
    fn load_reference(bytes: &[u8], spent: u64) -> (usize, Vec<Xref>, Vec<String>) {
        let options = ImportOptions::default();
        let read = |path: &str, _: Option<&str>, max| {
            if bytes.len() as u64 <= max {
                XrefFile::Read { path: path.into(), bytes: bytes.to_vec() }
            } else {
                XrefFile::TooLarge { path: path.into() }
            }
        };
        let xrefs = Xrefs { read: &read, ..Xrefs::none() };
        let mut loader = Loader::new(&options, &xrefs);
        loader.bytes = spent;
        loader.load(vec![("PLAN".into(), "Plan".into(), Some("plan.dwg".into()), false)], None, None, "", 0);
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
