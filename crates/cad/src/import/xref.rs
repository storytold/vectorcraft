//! External references: the drawings a drawing's xref blocks name, read through [`Xrefs::read`]
//! (relative paths from the folder of the drawing that names them), each drawn where its block is
//! inserted, in this drawing's unit. A referenced drawing's own references are followed too, up to
//! [`MAX_NEST`] deep, except overlays and references back to a drawing that holds them. One that
//! isn't found is left out, listed in [`super::Imported::missing_xrefs`] with a warning; [`ImportOptions::xref_paths`] gives
//! the drawing to read for a reference by its name.

use craft_dxf::Tag;

use super::ImportOptions;
use super::reader::Drawing;
use crate::MAX_NEST;

/// The most referenced drawings one import reads.
pub const MAX_XREF_FILES: usize = 64;
/// The most bytes the referenced drawings of one import may hold together.
pub const MAX_XREF_BYTES: u64 = 256 << 20;

const NESTED: &str = "external references nested more than 8 deep, or naming a drawing that holds them, are left out";
const TOO_MANY: &str = "external references past 64 drawings or 256 MB in all are left out";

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
    pub tags: Vec<Tag>,
    /// The drawing naming it: an index into the files, `None` for the imported drawing.
    pub parent: Option<usize>,
    /// Its block in the parent (upper case).
    pub block: String,
    /// The reference's name (a nested one's with its parents': `Plan|Doors`).
    pub name: String,
    /// What the read of it left out.
    pub notes: Vec<String>,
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

/// Reads the drawings of an import's external references.
pub(super) struct Loader<'o, 'r> {
    o: &'o ImportOptions,
    x: &'o Xrefs<'r>,
    pub files: Vec<File>,
    pub missing: Vec<Xref>,
    pub warnings: Vec<String>,
    bytes: u64,
    reads: usize,
    /// The identities ([`Xrefs::identity`]) of the drawings holding the one being read, outermost first.
    chain: Vec<String>,
}

impl<'o, 'r> Loader<'o, 'r> {
    pub fn new(o: &'o ImportOptions, x: &'o Xrefs<'r>) -> Self {
        let chain = x.path.iter().map(|p| (x.identity)(p)).collect();
        Loader { o, x, files: vec![], missing: vec![], warnings: vec![], bytes: 0, reads: 0, chain }
    }

    fn warn(&mut self, w: String) {
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    /// Read the drawings `refs` (of the drawing at `from`, file `parent`, `depth` deep, its blocks'
    /// names starting `prefix`) name, and theirs.
    pub fn load(&mut self, refs: Vec<Named>, parent: Option<usize>, from: Option<&str>, prefix: &str, depth: u32) {
        for (key, name, path, overlay) in refs {
            // A referenced drawing's overlays aren't shown where it is referenced.
            if overlay && parent.is_some() {
                continue;
            }
            let full = format!("{prefix}{name}");
            // A path given for this reference (one found where it was asked for) wins.
            let given = self.o.xref_paths.iter().find(|(n, _)| n.eq_ignore_ascii_case(&full)).map(|(_, p)| p.clone());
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
            // A given path is the user's own: it is read as given, not as a path a drawing stores.
            let max = MAX_XREF_BYTES.saturating_sub(self.bytes);
            let file = if given.is_some() { (self.x.given)(&stored, max) } else { (self.x.read)(&stored, from, max) };
            let (found, bytes) = match file {
                XrefFile::Read { path, bytes } => (path, bytes),
                XrefFile::TooLarge { .. } => {
                    self.warn(TOO_MANY.into());
                    continue;
                }
                XrefFile::NotFound => {
                    self.warn(format!("the external reference `{full}` ({stored}) wasn't found: it is left out"));
                    self.missing.push(Xref { name: full, path: stored });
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
            let read = super::tags(&bytes).ok().and_then(|(tags, notes)| {
                let inner = {
                    let d = Drawing::read(craft_dxf::model::Document::read(&tags));
                    (d.sections > 0).then(|| named(&d))
                };
                inner.map(|inner| (tags, notes, inner))
            });
            let Some((tags, notes, inner)) = read else {
                self.warn(format!("the external reference `{full}` ({stored}) isn't a drawing that can be read: it is left out"));
                continue;
            };
            let index = self.files.len();
            self.files.push(File { tags, parent, block: key, name: full.clone(), notes });
            self.chain.push(identity);
            self.load(inner, Some(index), Some(&found), &format!("{full}|"), depth + 1);
            self.chain.pop();
        }
    }
}

/// Draw each file of `files` (children after their parents) in its parent's block, the imported
/// drawing being `root`; `drawings` are the files' drawings, in the same order.
pub(super) fn attach<'a>(root: &mut Drawing<'a>, files: &[File], drawings: Vec<Drawing<'a>>) {
    let mut drawings: Vec<Option<Drawing<'a>>> = drawings.into_iter().map(Some).collect();
    for i in (0..files.len()).rev() {
        let (Some(f), Some(child)) = (files.get(i), drawings.get_mut(i).and_then(Option::take)) else { continue };
        let parent = match f.parent {
            None => Some(&mut *root),
            Some(p) => drawings.get_mut(p).and_then(Option::as_mut),
        };
        if let Some(parent) = parent {
            let scale = unit_ratio(parent.header.insunits, child.header.insunits);
            parent.attach(&f.block, child, scale);
        }
    }
}

/// Units of a drawing in `host` units per unit of one in `child` units (1 when either is unitless).
fn unit_ratio(host: i64, child: i64) -> f64 {
    match (super::build::insunits_points(host), super::build::insunits_points(child)) {
        (Some(h), Some(c)) if h > 0.0 => c / h,
        _ => 1.0,
    }
}
