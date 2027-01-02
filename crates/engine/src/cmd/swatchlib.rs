//! Swatch libraries (Window → Swatch Libraries, the Swatches panel's library button): read-only
//! sets of swatches the library panel shows. The built-in libraries are computed in
//! [`vectorcraft_color::libraries`] and the pattern libraries in [`super::patternlib`]; User
//! Defined ones are the library files in the user library folder ([`Libraries`]), and Other
//! Library… loads more from files. `swatch.library.add` copies swatches (and a pattern swatch's
//! pattern) into the document; `swatch.library.save` writes the document's ([`palette_io`]).
//! `swatch.library.copyToUser` copies a loaded library into the user library folder, and
//! `swatch.library.rename` and `swatch.library.delete` change the libraries there ([`user`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read as _;
use std::sync::Arc;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use vectorcraft_color::cms::with_active;
use vectorcraft_color::gradient::MAX_SPREAD_STOPS;
use vectorcraft_color::libraries::{BuiltinLibrary, GRADIENT_LIBRARIES, SWATCH_LIBRARIES, builtin_library};
use vectorcraft_color::palette_io::{self, PaletteFormat};
use vectorcraft_color::recolor::Palette;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{GradientStop, Paint, Swatch, SwatchGroup, SwatchLibrary, default_swatches};
use vectorcraft_doc::inks;
use vectorcraft_doc::links::path_separators;
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::source::{Source, SourceError};

use super::clipboard::resources::{Imported, SwatchIndex, SwatchPlace, numbered_name};
use super::colormgmt::doc_cms;
use super::fileio::{self, DataFiles, create_dir, extension, read_file, write_new_file};
use super::menucmds::squash;
use super::package::free_name;
use super::patternlib;
use super::swatch::{map_default_paints, map_default_paints_by, map_swatch_links, map_swatch_paints, relink_ramp, relink_ramps, swatch_json};
use super::textwrap::AddedWrap;
use super::{Color, CommandSpec, Result, Session, always, bad, cmd, has_doc, switch_or, text_param};

mod native;
mod user;

pub use native::UNREAD_PATTERNS;
pub use user::{CHANGED_OUTSIDE, CHANGED_SINCE_LOADED, CONTROL_CHARACTER, FILE_GONE, READ_ONLY, UserLibraries};
pub(crate) use user::{Commands, has_folder, json_renamed};

/// The commands for User Defined swatch libraries.
const USER: Commands<SwatchLibrary> = Commands {
    rename: "swatch.library.rename",
    delete: "swatch.library.delete",
    list: "swatch.library.list",
    noun: "swatch library",
    of: |s| &mut s.swatch_libraries,
    all: libraries,
    find: library,
};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "swatch.library.list",
            "Swatch Libraries",
            [],
            None,
            "{} → {libraries: [{id, name, category: \"builtIn\"|\"gradients\"|\"patterns\"|\"user\" (User Defined: the library files in the user library folder, rescanned now)|\"loaded\" (swatch.library.load), count, path?}], userFolder} every library the library panel opens, in menu order",
            always,
            list
        ),
        cmd!(
            query "swatch.library.get",
            "Swatch Library",
            [],
            None,
            "{library: id or name} → {id, name, category, swatches: [{name, kind, group, global, spot, color?, hex?, gradient?, pattern?}] (as swatch.list), groups: [{name, swatches: [names]}]}",
            always,
            get
        ),
        cmd!(
            "swatch.library.add",
            "Add to Swatches",
            ["Window", "Swatch Libraries"],
            None,
            "{library: id or name, names?: [swatch or colour group names in the library] (default: all of it; a group comes as a colour group, a single swatch ungrouped), apply?: \"fill\"|\"stroke\" (also apply the first one to the selection and the defaults, as paint.setFill / paint.setStroke), focus?: true (with apply: false keeps the active proxy), meshPoints?: [{id, index | points: [index…]}…] (with apply \"fill\" and a color as the first swatch, as paint.setFill; the journal records the picked ones), defaultsOnly?: bool (with apply: apply it to the defaults only, as paint.setFill does; the journal records it for swatches applied while the Live Paint Bucket is the active tool)} copy library swatches into the document as one undo step. A swatch the document already has (same name and paint, and for a color the same process, global or spot kind, or a numbered copy of that name with the same color when the name has another color there) isn't added again; a name taken by another swatch gets a number (\"Clay 1 2\"); a tint or gradient whose global or spot color comes in under a numbered name, or is in the document as such a numbered copy, links to that copy; a global or spot color it links to that the document lacks comes in with it; it has the color the document shows for a Lab spot color it links to (swatch.spotOptions), as a pattern's art does. A pattern swatch brings its pattern, as pasting art painted with it does: the same pattern the document has is used, also when its art links to the document's own color of a name, and a name another pattern or swatch has gets a number; a global or spot color its art links to whose name the document gives another color comes in numbered, skipping the names of the library's other swatches, and the pattern links to it, not to a numbered copy that is the library's other swatch of that name; a swatch of a numbered library name that the art brings, such as a tint \"Ink 2\" or a pattern's swatch when its pattern comes in under another name, keeps that name when the document does not use it, and a pattern swatch or a pattern the art is painted with that comes in numbered skips the library's other names too → {library, added: [names in the document, the colors patterns, tints and gradients brought included], existing: [names already there], applied?: name, warning?: as symbol.addFromLibrary}",
            has_doc,
            add
        ),
        cmd!(
            "swatch.resetDefaults",
            "Default Swatches",
            ["Window", "Swatch Libraries"],
            None,
            "{replace?: false} bring back the default swatches and colour groups of the document's colour mode that are missing (by name), as one undo step; replace: true makes the swatches exactly the defaults (art linked to a removed global or gradient swatch keeps its color or gradient, unlinked) → {added: [names]}",
            has_doc,
            reset_defaults
        ),
        cmd!(
            "swatch.library.save",
            "Save Swatch Library…",
            ["Window", "Swatches"],
            None,
            "{path?, format?: \"vcswatches\" (lossless JSON: color models, global, spot, gradients, groups, and pattern swatches with their patterns and everything the tiles use) | \"gpl\" (8-bit RGB palette; groups as `# Group:` comments) | \"ase\" (swatch exchange, binary: solid colors in their own model (RGB, CMYK, Lab, Gray) as global, spot or process colors, and color groups; gradients are left out, and a tint swatch is saved as the color it shows) | \"css\" (custom properties on :root; adds stops where neighboring stops of a Classic gradient use two spot inks, showing them printed over each other. Perceptual and hue gradients keep their own mix); gpl and css hold the colors the document shows (a Lab spot color as its CMYK equivalent when Spot Colors uses CMYK values) (default: the path's extension, else vcswatches), names?: [swatch or color group names] (default: all; None is never saved, and only vcswatches holds pattern swatches), name?: library name (default: the document's), user?: false (save into the user library folder. VectorCraft lists vcswatches, gpl and ase files there under User Defined. CSS files are written there and do not appear under User Defined)} save the document's swatches as a library → {path, format, count: the swatches written (gpl and ase hold solid colors only, and css leaves freeform and contour gradients out), warnings: [text] (the pattern swatches that were left out, and in css the gradients that need more than 16384 stops; each warning names the first 20 affected swatches and counts the rest), library?: id when saved to the user folder}; without path or user → {data: the file's text, format, count, warnings}, or {dataBase64, format, count, warnings} for ase",
            has_doc,
            save
        ),
        cmd!(
            "swatch.library.load",
            "Other Library…",
            ["Window", "Swatch Libraries"],
            None,
            "{path? | data?: file text | dataBase64?, name?: file name (default: the path's)} load a .vcswatches, .gpl, .ase (swatch exchange) or .acb (color book, read only) library, or the swatches of any document VectorCraft opens (see document.formats), such as a .ai or .eps swatch library, for the library panel (Window → Swatch Libraries lists it until the app quits; a file of the user library folder, or a file with the same extension and bytes as one there, opens as that User Defined library). A document's colors, tints, gradients and pattern swatches come in, in its order and color groups; swatch.library.add brings a pattern swatch's pattern with it. The graph designs of a document, and of a .vcswatches file copied from one, are offered by Object › Graph › Column… and Marker… (graph.column, graph.marker and graph.design take the library's id) until the app quits. A document with no swatches is an error, and so is a .ai, .eps or PostScript file whose swatches are only the default ones (it has no palette of its own), unless it has graph designs, which then load with no swatches. A file larger than 256 MB is refused before it is read when the free memory has no room for it, and always in the web app → {library: id, name, count, graphDesigns: how many graph designs come with it, warnings: [the document's import notes, those of what was left out first (for a library file, that its pattern swatches could not all be read); path finds the files an SVG, DXF or DWG links to]}",
            always,
            load
        ),
        cmd!(
            "swatch.library.copyToUser",
            "Copy to User Defined",
            ["Window", "Swatch Libraries"],
            None,
            "{library: id or name of a loaded library (category \"loaded\", swatch.library.load)} copy it, unless its file changed since it was loaded, into the user library folder of the desktop app, whose libraries VectorCraft lists as User Defined every time it starts (a loaded library is listed until the app quits): a library file as it is, the swatches of a document or a library loaded from data as a .vcswatches file, with the patterns of its pattern swatches and the document's graph designs. A name the folder already has gets a number (\"Brand 2.ase\") and no file is replaced; when the folder already holds the same file, that file is used. The library is then listed as User Defined only, and until the app quits commands given its loaded id use the copy; a User Defined library comes back as it is → {library: its User Defined id, name, count, path (left out when it is outside the read roots), copied: false when nothing was written, warning?: the pattern swatches left out because the document lacks their pattern}",
            has_user_folder,
            copy_to_user
        ),
        cmd!(
            "swatch.library.rename",
            "Rename Swatch Library",
            ["Window", "Swatch Libraries"],
            None,
            "{library: id or name of a User Defined library, name: its new name (1 to 256 characters, without white space around it; another swatch library can't have it, compared without case)} rename a library in the user library folder → {library: its id now, name, renamed: false when it has that name already, path?}. Its file gets the name too, with `-` for characters a file name can't have, and never replaces another file. In a .vcswatches or .gpl file the name inside changes and nothing else; an .ase or .acb library is named after its file. Open panels and settings follow. An error, with the libraries listed again, when the file was changed since it was listed. Not an undo step",
            has_user_folder,
            |s, p| USER.rename(s, p)
        ),
        cmd!(
            "swatch.library.delete",
            "Delete Swatch Library",
            ["Window", "Swatch Libraries"],
            None,
            "{library: id or name of a User Defined library, sha256?: the hexadecimal SHA-256 of the only version of its file to delete} delete a library and its file from the user library folder → {library, name, deleted: false when the file was gone already}. This can't be undone, and runs without asking. Swatches and art already in documents stay. Built-in and loaded libraries can't be deleted. An error, with the libraries listed again, when the file was changed since it was listed",
            has_user_folder,
            |s, p| USER.delete(s, p)
        ),
    ]
}

/// The graph designs of the libraries Other Library… loaded (`swatch.library.load`), which the
/// Graph Column and Graph Marker dialogs offer besides the document's own; not saved. Those of User
/// Defined libraries come from their files ([`design_libraries`] lists both).
#[derive(Clone, Debug, Default)]
pub struct DesignLibraries {
    libs: Vec<DesignLibrary>,
    /// How many times a library was set; the next library's [`DesignLibrary::generation`].
    loads: u64,
}

/// A swatch library that holds graph designs ([`design_libraries`]).
#[derive(Clone, Debug)]
pub struct DesignLibrary {
    /// The id of the swatch library.
    pub id: String,
    pub name: String,
    /// The designs and the resources their art uses.
    pub doc: Arc<vectorcraft_doc::Document>,
    /// Which load of the library this is: it differs from every other load's, so a picture of a design of
    /// this library is stale once the library is loaded again. For a User Defined library it changes with
    /// the contents of the file.
    pub generation: u64,
    /// What the file of a User Defined library lost while it was read, for the commands that use its
    /// designs. The reply of `swatch.library.load` had that of a loaded library.
    pub notes: Vec<String>,
}

/// The libraries with graph designs: the loaded ones, in the order they were loaded, then the User
/// Defined ones.
pub fn design_libraries(s: &Session) -> impl Iterator<Item = DesignLibrary> + '_ {
    s.graph_design_libraries.iter().cloned().chain(s.swatch_libraries.user_designs())
}

/// The library with graph designs that `key` names: its id, an id a reply showed for it, an id it had
/// before it was copied or renamed, or its name in any case.
pub(crate) fn design_library(s: &Session, key: &str) -> Option<DesignLibrary> {
    let all: Vec<DesignLibrary> = design_libraries(s).collect();
    let at = |id: &str| all.iter().find(|l| l.id == id);
    let own = concealed_library_id(s, key);
    let now = || s.swatch_libraries.get(own.as_deref().unwrap_or(key)).and_then(|(info, _)| at(&info.id));
    let named = || all.iter().find(|l| l.name.eq_ignore_ascii_case(key));
    at(key).or_else(|| own.as_deref().and_then(at)).or_else(now).or_else(named).cloned()
}

impl DesignLibraries {
    /// The libraries, in the order they were loaded.
    pub fn iter(&self) -> impl Iterator<Item = &DesignLibrary> {
        self.libs.iter()
    }

    /// The library loaded as swatch library `id`.
    pub fn get(&self, id: &str) -> Option<&DesignLibrary> {
        self.libs.iter().find(|l| l.id == id)
    }

    /// Keep `doc`'s graph designs as library `id` named `name`, in place of the ones loaded as `id`
    /// before; with no designs, `id` no longer has any.
    fn set(&mut self, id: &str, name: &str, doc: Option<Arc<vectorcraft_doc::Document>>) {
        self.forget(id);
        self.loads += 1;
        if let Some(doc) = doc {
            self.libs.push(DesignLibrary { id: id.to_string(), name: name.to_string(), doc, generation: self.loads, notes: vec![] });
        }
    }

    /// Library `id` no longer has designs here.
    fn forget(&mut self, id: &str) {
        self.libs.retain(|l| l.id != id);
    }
}

/// The libraries beyond the built-in ones: User Defined (the library files in the user library
/// folder, as last scanned) and loaded ones (`swatch.library.load`). Graphic style libraries use
/// the same with [`vectorcraft_doc::StyleLibrary`] ([`super::stylelib`]).
#[derive(Clone, Debug, Default)]
pub struct Libraries<L = SwatchLibrary> {
    /// The user library folder. The desktop app sets it; without one (the web, headless sessions)
    /// there are no User Defined libraries.
    user_dir: Option<String>,
    extra: Vec<Extra<L>>,
    /// Loaded libraries copied into the user library folder ([`Libraries::copy_to_user`]): the
    /// loaded id and the User Defined id [`Libraries::get`] finds for it.
    copied: Vec<(String, String)>,
    /// The name each User Defined file was saved under ([`Libraries::write`]), lower case id first,
    /// with a hash of the bytes written. A format that keeps no title (`.ase`) reads its name from
    /// the file name instead. [`Libraries::rescan`] drops an entry whose file no longer holds those
    /// bytes, and keeps one whose file is missing so a file put back can be checked.
    saved_as: HashMap<String, SavedAs>,
    /// The former id and the id now of each User Defined library renamed in this session, under which
    /// [`Libraries::get`] still finds it.
    renamed: Vec<(String, String)>,
    /// The ids of the libraries deleted in this session ([`UserLibraries::was_deleted`]).
    deleted: HashSet<String>,
    /// The renames and deletions so far ([`UserLibraries::changes`]).
    changes: u64,
}

/// A User Defined file this session wrote: the library's name, and the SHA-256
/// of what was written, so a file replaced since then is no longer that library's.
#[derive(Clone, Debug)]
struct SavedAs {
    name: String,
    hash: [u8; 32],
}

#[derive(Clone, Debug)]
struct Extra<L> {
    info: LibraryInfo,
    path: Option<String>,
    /// The hash of the bytes parsed from a User Defined file, and from a library file loaded from
    /// elsewhere, which [`Libraries::copy_to_user`] copies.
    file_hash: Option<[u8; 32]>,
    lib: Arc<L>,
    /// What a User Defined file lost while it was read, for the commands that use its art. The reply
    /// of the command that loaded another library had them.
    notes: Vec<String>,
    /// The document a swatch library's patterns live in ([`Libraries::pattern_doc`]): the one in its
    /// file, or the one a loaded library was read from.
    doc: Option<Arc<vectorcraft_doc::Document>>,
}

/// Why the log says a User Defined library file is skipped that can be read but holds no library.
const DAMAGED_LIBRARY: &str = "it is damaged or not a library of this kind";

/// A kind of library that lives in files ([`Libraries`]).
pub trait LibraryFile: Sized {
    /// The extensions of its files (lower case).
    const EXTS: &'static [&'static str];
    /// Read the bytes of a library file whose name without the extension is `stem` (an unnamed
    /// library's name), with notes about what of the file could not be used.
    fn read(bytes: &[u8], stem: &str) -> std::result::Result<(Self, Vec<String>), String>;
    /// [`Self::read`], with the document that a file holds beside the library.
    fn read_with_document(bytes: &[u8], stem: &str) -> std::result::Result<LibraryWithDocument<Self>, String> {
        Self::read(bytes, stem).map(|(lib, notes)| LibraryWithDocument { lib, notes, doc: None })
    }
    fn name(&self) -> &str;
    /// The bytes of a library file with the library's name in it changed to `name` and every other
    /// byte as it was. `None` for a format that keeps no name of its own to change: such a library is
    /// named after its file.
    fn renamed(_bytes: &[u8], _name: &str) -> Option<Vec<u8>> {
        None
    }
}

/// A library read from a file ([`LibraryFile::read_with_document`]).
pub struct LibraryWithDocument<L> {
    pub lib: L,
    /// What of the file could not be used.
    pub notes: Vec<String>,
    /// The document that holds the patterns of the library's pattern swatches, and graph designs.
    pub doc: Option<vectorcraft_doc::Document>,
}

impl LibraryFile for SwatchLibrary {
    const EXTS: &'static [&'static str] = LIBRARY_EXTS;
    /// Without the pattern swatches, which need the document they come with.
    fn read(bytes: &[u8], stem: &str) -> std::result::Result<(Self, Vec<String>), String> {
        palette_io::read_bytes(bytes, stem).map(|lib| (lib, vec![]))
    }
    fn read_with_document(bytes: &[u8], stem: &str) -> std::result::Result<LibraryWithDocument<Self>, String> {
        native::read(bytes, stem)
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn renamed(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
        if palette_io::is_gpl(&String::from_utf8_lossy(bytes)) { Some(user::gpl_renamed(bytes, name)) } else { json_renamed(bytes, name) }
    }
}

/// The extensions of library files [`palette_io::read_bytes`] reads.
pub const LIBRARY_EXTS: &[&str] = &["vcswatches", "gpl", "ase", "acb"];

/// The extensions the Swatch Libraries filter of Other Library… lists: the library files, and the
/// `.ai`, `.ait` and `.eps` (`.epsf`) documents whose swatches load as a library (`swatch.library.load`).
pub const LIBRARY_PICK_EXTS: &[&str] = &["vcswatches", "gpl", "ase", "acb", "ai", "ait", "eps", "epsf"];

impl Libraries<SwatchLibrary> {
    /// Keep `doc`, the document loaded library `id` was read from, for its pattern swatches and for
    /// copying its graph designs.
    fn set_pattern_doc(&mut self, id: &str, doc: Option<Arc<vectorcraft_doc::Document>>) {
        if let Some(e) = self.extra.iter_mut().find(|e| e.info.id == id) {
            e.doc = doc;
        }
    }

    /// The document holding the patterns of the pattern swatches of User Defined or loaded library
    /// `id`.
    pub fn pattern_doc(&self, id: &str) -> Option<Arc<vectorcraft_doc::Document>> {
        self.extra.iter().find(|e| e.info.id == id).and_then(|e| e.doc.clone())
    }

    /// The User Defined libraries whose files hold graph designs.
    fn user_designs(&self) -> impl Iterator<Item = DesignLibrary> + '_ {
        self.extra.iter().filter(|e| e.info.category == "user").filter_map(|e| {
            let doc = e.doc.as_ref().filter(|d| !d.graph_designs.is_empty())?.clone();
            let generation = e.file_hash.and_then(|hash| hash.first_chunk().copied()).map_or(0, u64::from_le_bytes);
            Some(DesignLibrary { id: e.info.id.clone(), name: e.info.name.clone(), doc, generation, notes: e.notes.clone() })
        })
    }

    /// The document holding the pattern of swatch `w`, when `w` is one of a User Defined or loaded
    /// library's own pattern swatches (a library panel draws them from it). Only the libraries that
    /// have such a document are looked at, each by the address ranges of its swatch lists.
    pub fn pattern_source(&self, w: &Swatch) -> Option<Arc<vectorcraft_doc::Document>> {
        let Paint::Pattern { pattern, .. } = &w.paint else { return None };
        let at = std::ptr::from_ref(w);
        let holds = |v: &[Swatch]| v.as_ptr_range().contains(&at);
        let own = |lib: &SwatchLibrary| holds(&lib.swatches) || lib.groups.iter().any(|g| holds(&g.swatches));
        let (_, doc) = self.extra.iter().filter_map(|e| Some((&e.lib, e.doc.as_ref()?))).find(|(lib, _)| own(lib))?;
        Some(doc.clone()).filter(|d| d.pattern(pattern).is_some())
    }
}

/// A library file the save commands write ([`Libraries::write`]).
pub(crate) enum FileData {
    /// Text (`.vcswatches`, `.gpl`, CSS, `.vcstyles`), returned as `data`.
    Text(String),
    /// Bytes (`.ase`), returned as `dataBase64`.
    Binary(Vec<u8>),
}

impl<L: LibraryFile> Libraries<L> {
    pub fn user_dir(&self) -> Option<&str> {
        self.user_dir.as_deref()
    }

    /// Set the user library folder and list its libraries.
    pub fn set_user_dir(&mut self, dir: Option<String>) {
        self.user_dir = dir;
        self.saved_as.clear();
        self.renamed.clear();
        self.deleted.clear();
        self.rescan();
    }

    /// Re-read the library files of the user library folder (unreadable ones are skipped, and the
    /// log names each with the reason). The folder is the app's own: automation roots don't apply to
    /// it ([`crate::file_access`]). Each file is read inside [`crate::guard::catch_panic`], and a file
    /// whose reading panics is skipped too. A file with the same bytes keeps its parsed library. A
    /// file this session saved, whose bytes are no longer the ones written, is forgotten
    /// ([`Libraries::write`]); a missing file is left remembered until it is back.
    pub fn rescan(&mut self) {
        log_skipped(&self.rescan_files());
    }

    /// [`Libraries::rescan`] → the name of each file that is skipped, with the reason. Neither says
    /// where the folder is, which can have the user's name in it, or what the file holds.
    fn rescan_files(&mut self) -> Vec<(String, String)> {
        let mut skipped = vec![];
        let user_files = self.extra.extract_if(.., |entry| entry.info.category == "user");
        let mut previous: HashMap<_, _> =
            user_files.filter_map(|entry| Some((entry.path?, (entry.file_hash?, entry.lib, entry.notes, entry.doc)))).collect();
        let Some(dir) = self.user_dir.clone() else { return skipped };
        for path in library_files(&dir, L::EXTS) {
            let file = file_name(&path);
            let known = previous.remove(&path);
            // A file with a parsed library is held whole only when its bytes are no longer the same.
            let read = || {
                crate::file_access::unconfined(|| {
                    let same = known.as_ref().map(|(hash, ..)| *hash).filter(|hash| fileio::file_sha256(&path) == Some(*hash));
                    if let Some(hash) = same {
                        return Ok((hash, vec![]));
                    }
                    let bytes = read_file(&path).map_err(|e| e.to_string())?;
                    Ok((Sha256::digest(&bytes).into(), bytes))
                })
            };
            let read: std::result::Result<([u8; 32], Vec<u8>), String> = crate::guard::catch_panic(read).flatten();
            let (hash, bytes) = match read {
                Ok(read) => read,
                Err(why) => {
                    let why = why.replace(&path, &file);
                    skipped.push((file, why));
                    continue;
                }
            };
            let id = format!("user/{file}").to_lowercase();
            // Compared before parsing, so a file that no longer reads as a library is forgotten too.
            if self.saved_as.get(&id).is_some_and(|saved| saved.hash != hash) {
                self.saved_as.remove(&id);
            }
            let (lib, notes, doc) = match known {
                Some((old_hash, lib, notes, doc)) if old_hash == hash => (lib, notes, doc),
                _ => {
                    let parsed = || L::read_with_document(&bytes, stem(&file)).ok();
                    // The reader's own error can quote what the file holds.
                    let Some(LibraryWithDocument { lib, notes, doc }) = crate::guard::catch_panic(parsed).ok().flatten() else {
                        skipped.push((file, DAMAGED_LIBRARY.into()));
                        continue;
                    };
                    (Arc::new(lib), notes, doc.map(Arc::new))
                }
            };
            let info = LibraryInfo { id: format!("user/{file}"), name: library_tab_name(&file, lib.name()), category: "user" };
            self.extra.push(Extra { info, path: Some(path), file_hash: Some(hash), lib, notes, doc });
        }
        self.drop_listed_ids();
        skipped
    }

    /// What the file of User Defined library `id` lost while it was read. The reply of the command
    /// that adds art of the library warns with it.
    pub(super) fn notes(&self, id: &str) -> &[String] {
        self.extra.iter().find(|e| e.info.id == id).map_or(&[], |e| &e.notes)
    }

    /// The User Defined and loaded libraries, in menu order.
    pub fn infos(&self) -> impl Iterator<Item = &LibraryInfo> {
        self.extra.iter().map(|e| &e.info)
    }

    /// The User Defined or loaded library `id`. The id of a loaded library copied into the user
    /// library folder finds the User Defined copy, and the former id of a renamed library finds it.
    pub fn get(&self, id: &str) -> Option<(LibraryInfo, Arc<L>)> {
        let find = |id: &str| self.extra.iter().find(|e| e.info.id == id).map(|e| (e.info.clone(), e.lib.clone()));
        find(id).or_else(|| self.copied.iter().chain(&self.renamed).find(|(former, _)| former == id).and_then(|(_, now)| find(now)))
    }

    /// The file library `id` was read from.
    pub fn path(&self, id: &str) -> Option<&str> {
        self.extra.iter().find(|e| e.info.id == id).and_then(|e| e.path.as_deref())
    }

    /// The ids [`Libraries::get`] finds: the User Defined and loaded libraries', and the loaded ids of
    /// libraries copied into the user library folder.
    fn ids(&self) -> impl Iterator<Item = String> + '_ {
        self.extra.iter().map(|e| e.info.id.clone()).chain(self.copied.iter().map(|(loaded, _)| loaded.clone()))
    }

    /// The file library `id` was read from, when the request being served may read it.
    pub fn shown_path(&self, id: &str) -> Option<&str> {
        self.path(id).filter(|p| readable(p))
    }

    /// The user library folder, when the request being served may read it.
    pub fn shown_user_dir(&self) -> Option<&str> {
        self.user_dir().filter(|d| readable(d))
    }

    /// The User Defined library whose file has the extension of file name `file` and the contents of
    /// `held`. An error when `held` can't be read.
    fn user_file(&self, file: &str, held: Source<'_>) -> Result<Option<&Extra<L>>> {
        let ext = extension(file);
        for e in self.extra.iter().filter(|e| e.info.category == "user") {
            if let Some(p) = e.path.as_deref()
                && extension(p) == ext
                && crate::file_access::unconfined(|| fileio::same_contents(p, held))?
            {
                return Ok(Some(e));
            }
        }
        Ok(None)
    }

    /// Write library file `data` as the save commands do: into the user library folder as
    /// `name`.`ext` with `user: true` (→ `path`, and `library`: its id), to `path`, else back as
    /// `data` (text) or `dataBase64` (bytes); the results go into `out`. `files` writes the file.
    pub(crate) fn write(&mut self, p: &Value, name: &str, ext: &str, data: FileData, out: &mut Value, files: &DataFiles<'_>) -> Result<()> {
        let cmd = files.cmd();
        let bytes = match &data {
            FileData::Text(text) => text.as_bytes(),
            FileData::Binary(bytes) => bytes.as_slice(),
        };
        let path = text_param(p, "path", cmd)?;
        if switch_or(p, "user", false, cmd)? {
            let dir = self
                .user_dir()
                .ok_or_else(|| bad(cmd, "no user library folder here (save with a path, or without one to get the data)"))?
                .to_string();
            let mut file = library_file_name(name, ext);
            // `COM¹` is saved as `COM¹-`, which can be another library's own name, and a library put
            // under a numbered name holds a file another name can ask for: such a file is kept.
            // `saved_as` is that memory for this run, and only while the file still holds what was
            // written. A file that could not be read has no name to trust: one a device name could
            // make is kept too. Any other unreadable file is replaced, as it was before.
            self.rescan();
            let device = crate::file_access::is_device_name;
            let id = format!("user/{file}").to_lowercase();
            let fallback = |other: &str| library_file_name(other, ext).to_lowercase() != file.to_lowercase();
            // A format with no title reads its name from the file name, so a file a device name could
            // have made has no known owner until it is saved here.
            let untitled = L::read(bytes, "\0").is_ok_and(|(lib, _)| lib.name() == "\0");
            let owner = |e: &Extra<L>| match self.saved_as.get(&e.info.id.to_lowercase()) {
                Some(saved) => Some(saved.name.clone()),
                None if untitled && device_file_name(e.lib.name()) => None,
                None => Some(e.lib.name().to_string()),
            };
            // A case variant of the file that is listed (`com¹-.gpl` for `COM¹-.gpl`) is not the file
            // itself on a case-sensitive file system, so an unreadable file at the exact name is still held.
            let file_key = file.to_lowercase();
            let on_disk_names = library_files(&dir, L::EXTS);
            let on_disk = on_disk_names.iter().any(|p| file_name(p).to_lowercase() == file_key);
            let listed = self.extra.iter().any(|e| e.info.category == "user" && e.info.id.to_lowercase() == id);
            let on_disk_exact = on_disk_names.iter().any(|p| file_name(p) == file);
            let listed_exact = self.extra.iter().any(|e| e.info.category == "user" && e.path.as_deref().is_some_and(|p| file_name(p) == file));
            let unread = (device(name) || device_file_name(stem(&file))) && ((on_disk && !listed) || (on_disk_exact && !listed_exact));
            let held = unread
                || self.extra.iter().any(|e| {
                    e.info.id.to_lowercase() == id
                        && owner(e).is_none_or(|other| other != name && (device(name) || device(&other) || fallback(&other)))
                });
            if held {
                // Saved again, it goes back to the file it was given the first time.
                let own = self
                    .extra
                    .iter()
                    .find(|e| e.info.category == "user" && owner(e).as_deref() == Some(name) && extension(&e.info.id) == extension(&file));
                file = match own.and_then(|e| e.info.id.strip_prefix("user/")) {
                    Some(own) => own.to_string(),
                    None => {
                        let mut taken: HashSet<String> = library_files(&dir, L::EXTS).iter().map(|p| file_name(p).to_lowercase()).collect();
                        free_name(&file, &mut taken)
                    }
                };
            }
            let path = std::path::Path::new(&dir).join(&file).to_string_lossy().to_string();
            // The app's own folder, under a name made safe: no root applies.
            crate::file_access::unconfined(|| create_dir(&dir).and_then(|()| files.write(&path, bytes)))?;
            self.saved_as.insert(format!("user/{file}").to_lowercase(), SavedAs { name: name.to_string(), hash: Sha256::digest(bytes).into() });
            self.rescan();
            // The folder is the app's own: a confined request sees the file only inside its read roots.
            if readable(&path) {
                out["path"] = json!(path);
            }
            out["library"] = json!(format!("user/{file}"));
        } else if let Some(path) = path {
            files.write(path, bytes)?;
            out["path"] = json!(path);
        } else {
            match data {
                FileData::Text(text) => out["data"] = json!(text),
                FileData::Binary(bytes) => out["dataBase64"] = json!(vectorcraft_format::base64_encode(&bytes)),
            }
        }
        Ok(())
    }

    /// Load a library from `p` (`path`, `data` or `dataBase64`; `name`: the file's name) as the
    /// load commands do, using `parse(file, file name)`. A document at `path` stays on disk if its
    /// reader takes parts of it, so [`Source::head`] gives only its first bytes. Other files are held
    /// whole. A file in the user library folder, or one with the same extension and bytes, opens as
    /// that User Defined library. Other libraries are listed as loaded until the app quits.
    pub(crate) fn load(&mut self, p: &Value, cmd: &str, parse: impl FnOnce(Source<'_>, &str) -> Result<L>) -> Result<(LibraryInfo, Arc<L>)> {
        self.load_within(p, cmd, None, parse)
    }

    /// [`Self::load`], with a file at `path` read up to `max` bytes and refused when it is longer.
    pub(crate) fn load_within(
        &mut self,
        p: &Value,
        cmd: &str,
        max: Option<usize>,
        parse: impl FnOnce(Source<'_>, &str) -> Result<L>,
    ) -> Result<(LibraryInfo, Arc<L>)> {
        let path = text_param(p, "path", cmd)?;
        let data = text_param(p, "data", cmd)?;
        let data_base64 = text_param(p, "dataBase64", cmd)?;
        let name = text_param(p, "name", cmd)?;
        let file = name.map(str::to_string).or_else(|| path.map(file_name)).unwrap_or_else(|| "Library".into());
        match (path, data, data_base64) {
            (Some(path), ..) => fileio::read_library_file(path, max, |held| self.take_in(Some(path), &file, held, parse)).map_err(|e| match max {
                Some(max) if e.to_string() == fileio::READ_TOO_LARGE => bad(cmd, too_big_message(max)),
                _ => e,
            }),
            (None, Some(text), _) => {
                if text.len() > fileio::freehand_input_limit() {
                    fileio::check_document_prefix(name.unwrap_or("Library"), text.as_bytes()).map_err(|e| bad(cmd, e.to_string()))?;
                }
                self.take_in(None, &file, Source::Borrowed(text.as_bytes()), parse)
            }
            (None, None, Some(b64)) => {
                fileio::check_document_data(name.unwrap_or("Library"), b64, fileio::freehand_input_limit())?;
                let bytes = vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(cmd, "bad dataBase64"))?;
                self.take_in(None, &file, Source::Borrowed(&bytes), parse)
            }
            _ => Err(bad(cmd, "give `path`, `data` or `dataBase64`")),
        }
    }

    /// The library `parse` reads from `held`, the file at `path` (`None` for data) named `file`: listed
    /// as loaded, unless it is that of a User Defined one ([`Self::load`]).
    fn take_in(
        &mut self,
        path: Option<&str>,
        file: &str,
        held: Source<'_>,
        parse: impl FnOnce(Source<'_>, &str) -> Result<L>,
    ) -> Result<(LibraryInfo, Arc<L>)> {
        let lib = parse(held, file)?;
        self.rescan();
        if let Some(path) = path {
            let listed = self.extra.iter().find(|e| e.info.category == "user" && e.path.as_deref() == Some(path));
            let user = match listed {
                Some(e) => Some(e),
                None => self.user_file(path, held)?,
            };
            if let Some(e) = user {
                return Ok((e.info.clone(), e.lib.clone()));
            }
        }
        let library_file = path.is_some_and(|p| L::EXTS.contains(&extension(p).as_str()));
        let file_hash = if library_file { Some(source_sha256(held)?) } else { None };
        let info = LibraryInfo { id: format!("loaded/{}", path.unwrap_or(file)), name: library_tab_name(file, lib.name()), category: "loaded" };
        let lib = Arc::new(lib);
        self.extra.retain(|x| x.info.id != info.id);
        self.extra.push(Extra { info: info.clone(), path: path.map(str::to_string), file_hash, lib: lib.clone(), notes: vec![], doc: None });
        Ok((info, lib))
    }

    /// Copy loaded library `id` into the user library folder, where it is listed as User Defined in
    /// place of the loaded entry; `id` then finds the copy ([`Libraries::get`]). A library read
    /// from a library file (an extension of `L::EXTS`) is copied as that file's bytes under the
    /// file's name, unless they changed since ([`CHANGED_SINCE_LOADED`]); any other (the swatches of a document, a library loaded from data) is written
    /// by `encode` as a `.{ext}` file named after the library. A name the folder already has,
    /// compared without case, gets a number ("Brand 2.ase"), and no file is replaced. When a file
    /// of the folder with the same extension holds the same bytes, its library is used and nothing
    /// is written. → the User Defined library, and whether a file was written.
    pub(crate) fn copy_to_user(
        &mut self,
        id: &str,
        ext: &str,
        encode: impl FnOnce(&L) -> Result<Vec<u8>>,
        cmd: &str,
    ) -> Result<(LibraryInfo, Arc<L>, bool)> {
        let dir = self.user_dir().ok_or_else(|| bad(cmd, "no user library folder here"))?.to_string();
        let (source, loaded_hash, lib) = self
            .extra
            .iter()
            .find(|e| e.info.id == id && e.info.category == "loaded")
            .map(|e| (e.path.clone(), e.file_hash, e.lib.clone()))
            .ok_or_else(|| bad(cmd, format!("`{id}` isn't a loaded library")))?;
        let (file, bytes) = match source.filter(|p| L::EXTS.contains(&extension(p).as_str())) {
            Some(p) => {
                // The file's bytes are read: outside the request's read roots, the error names no
                // path. A document's swatches (the arm below) are written from the loaded library,
                // and the document is not read again.
                if !readable(&p) {
                    return Err(bad(cmd, "the library's file is outside the read roots"));
                }
                let ext = extension(&p);
                let base = file_name(&p);
                // A sandbox copy of an import often lands as tmp….tmp.acb (#2996): store it under the
                // book title. A normal .acb path keeps its file name so the tab matches Illustrator
                // (#3395).
                let file = if temporary_library_file_name(&base) { library_file_name(lib.name(), &ext) } else { base };
                let bytes = read_file(&p)?;
                if loaded_hash.is_some_and(|hash| <[u8; 32]>::from(Sha256::digest(&bytes)) != hash) {
                    return Err(bad(cmd, CHANGED_SINCE_LOADED));
                }
                (file, bytes)
            }
            None => (library_file_name(lib.name(), ext), encode(&lib)?),
        };
        self.rescan();
        let (user_id, written) = match self.user_file(&file, Source::Borrowed(&bytes))?.map(|e| e.info.id.clone()) {
            Some(same) => (same, None),
            None => {
                let mut taken: HashSet<String> = library_files(&dir, L::EXTS).iter().map(|p| file_name(p).to_lowercase()).collect();
                let file = free_name(&file, &mut taken);
                let path = std::path::Path::new(&dir).join(&file).to_string_lossy().to_string();
                // The app's own folder, under a name made safe: no root applies.
                crate::file_access::unconfined(|| create_dir(&dir).and_then(|()| write_new_file(&path, &bytes)))?;
                self.rescan();
                (format!("user/{file}"), Some(path))
            }
        };
        let Some((info, lib)) = self.get(&user_id) else {
            if let Some(path) = &written {
                // Best effort: the copy that can't be read is all there is to clean up.
                let _ = std::fs::remove_file(path);
            }
            return Err(bad(cmd, format!("the copy `{user_id}` can't be read as a library")));
        };
        self.extra.retain(|x| x.info.id != id);
        self.copied.retain(|(loaded, _)| loaded != id);
        self.copied.push((id.to_string(), info.id.clone()));
        Ok((info, lib, written.is_some()))
    }
}

/// The SHA-256 of `held`, which is not held whole for it. An error when it can't be read or changed.
fn source_sha256(held: Source<'_>) -> Result<[u8; 32]> {
    let (mut reader, mut sha) = (held.reader(0), Sha256::new());
    let mut part = vec![0; 1 << 16];
    loop {
        let n = reader.read(&mut part).map_err(SourceError::from)?;
        if n == 0 {
            break;
        }
        sha.update(part.get(..n).unwrap_or_default());
    }
    held.finish()?;
    Ok(sha.finalize().into())
}

/// Log the library files that [`Libraries::rescan_files`] skipped, each with the reason.
fn log_skipped(skipped: &[(String, String)]) {
    for (file, why) in skipped {
        log::warn!("Skipping library `{file}`: {why}");
    }
}

/// A library file name that looks like a host temporary (e.g. macOS `tmp1F2C.tmp.acb`).
fn temporary_library_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains(".tmp.")
}

/// The name library panels and menus show: color books (.acb) use the file name without its
/// extension (Illustrator), except when the path is a host temporary (#2996), then the book title.
fn library_tab_name(file: &str, lib_name: &str) -> String {
    let base = file_name(file);
    if extension(&base) == "acb" && !temporary_library_file_name(&base) { stem(&base).to_string() } else { lib_name.to_string() }
}

/// The file name of library `name` with extension `ext`: characters file systems reject become
/// `-`, and dots and spaces at either end are dropped. A name with nothing left is `Library`, and
/// one that is a Windows device name (`CON`, `NUL`, `COM1`…, also with an extension) gets a `-`
/// after its first part (`CON-.json`, `CON-.txt.json`).
pub fn library_file_name(name: &str, ext: &str) -> String {
    let base: String = name.chars().map(|c| if "/\\:*?\"<>|".contains(c) || c.is_control() { '-' } else { c }).collect();
    let base = base.trim_matches(['.', ' ']);
    if base.is_empty() {
        format!("Library.{ext}")
    } else if crate::file_access::is_device_name(base) {
        // The part before the first dot is what makes it a device, so the `-` goes there.
        let (stem, rest) = base.split_once('.').map_or((base, String::new()), |(stem, rest)| (stem, format!(".{rest}")));
        format!("{stem}-{rest}.{ext}")
    } else {
        format!("{base}.{ext}")
    }
}

/// Is `stem` a file name [`library_file_name`] gives a device name (`COM¹-`, `COM¹-.x`), or one of
/// those with the number [`free_name`] adds (`COM¹- 2`)?
fn device_file_name(stem: &str) -> bool {
    let base = stem.rsplit_once(' ').filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).map_or(stem, |(base, _)| base);
    base.split('.').next().and_then(|first| first.strip_suffix('-')).is_some_and(crate::file_access::is_device_name)
}

/// The library files with extensions `exts` in folder `dir`, sorted by name.
#[cfg(not(target_arch = "wasm32"))]
fn library_files(dir: &str, exts: &[&str]) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut files: Vec<String> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| exts.contains(&x.to_string_lossy().to_ascii_lowercase().as_str())))
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    files.sort_by_key(|f| f.to_lowercase());
    files
}

#[cfg(target_arch = "wasm32")]
fn library_files(_: &str, _: &[&str]) -> Vec<String> {
    vec![]
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().to_string())
}

/// The file name a concealed library or path is shown by: the last part of `path` as this platform
/// splits a path, so that outside Windows a `\` or a `:` stays part of the name. Another platform's absolute
/// path ([`crate::file_access::written_elsewhere`]), a path this platform gives no file name (one
/// that ends in `..`) and, on Windows, a classic Mac OS path (`Disk:Folder:file.js`) are split at their own
/// separators instead ([`path_separators`]). `path` itself when it has no such part, or names only a disk (`C:`).
pub fn concealed_file_name(path: &str) -> String {
    concealed_name(path, cfg!(windows))
}

/// [`concealed_file_name`] on Windows (`windows`) or on another system.
fn concealed_name(path: &str, windows: bool) -> String {
    let separators = path_separators(path);
    let classic = separators == [':'];
    let native = (!(windows && classic) && !crate::file_access::written_elsewhere(path)).then(|| std::path::Path::new(path).file_name()).flatten();
    let last = || {
        let mut parts = path.rsplit(separators).filter(|part| !part.is_empty());
        let name = parts.next()?;
        (!classic || parts.next().is_some()).then_some(name)
    };
    native.map_or_else(|| last().unwrap_or(path).to_string(), |n| n.to_string_lossy().into_owned())
}

/// May the request being served read `path` ([`crate::file_access::check_read`])? Always, without
/// roots in force. Another platform's absolute path ([`crate::file_access::written_elsewhere`]) is
/// never readable under a read root.
fn readable(path: &str) -> bool {
    !crate::file_access::written_elsewhere(path) && crate::file_access::check_read(path).is_ok()
}

/// The loaded library ids (`loaded/<path>`) whose file the request being served may not read, each
/// with the id a reply shows instead: `loaded/<file name>`, as a library loaded without a path is
/// named. The file name is [`concealed_file_name`], and a path saved as another platform's absolute
/// path counts as one the request may not read. The ids are those of the
/// session's swatch, brush, symbol and graphic style libraries, then `others` (ids the UI state refers
/// to). When another id already is or shows that id, the next free
/// one of `loaded/<file name> (2)`, `(3)` and so on is shown, so that two libraries stay two. A library
/// keeps the id it was first shown under for the rest of the session, so an id a client was given
/// finds the same library after another one with the same file name is loaded; only a library that
/// shows that id itself (one loaded later without a file under that name) moves it to the next free
/// one. Libraries shown for the first time are numbered the session's first, in the sorted order of
/// their full ids, then `others`, in the same order. Without roots in force, none.
pub fn concealed_library_ids(s: &Session, others: impl IntoIterator<Item = String>) -> Vec<(String, String)> {
    if crate::file_access::current().is_none() {
        return vec![];
    }
    let session: BTreeSet<String> =
        s.swatch_libraries.ids().chain(s.brush_libraries.ids()).chain(s.symbol_libraries.ids()).chain(s.style_libraries.ids()).collect();
    let others: BTreeSet<String> = others.into_iter().filter(|id| !session.contains(id)).collect();
    let mut hidden = Vec::new();
    let mut taken = BTreeSet::new();
    for ids in [session, others] {
        for id in ids {
            let name = id.strip_prefix("loaded/").filter(|path| !path.is_empty()).map(|path| (concealed_file_name(path), path));
            match name {
                Some((name, path)) if name != path && !readable(path) => hidden.push((id, name)),
                _ => {
                    taken.insert(id);
                }
            }
        }
    }
    let mut assigned = s.shown_library_ids.lock().unwrap_or_else(|e| e.into_inner());
    let mut kept = vec![None; hidden.len()];
    for (slot, (id, _)) in kept.iter_mut().zip(&hidden) {
        if let Some(shown) = assigned.get(id).filter(|shown| !taken.contains(*shown)) {
            taken.insert(shown.clone());
            *slot = Some(shown.clone());
        }
    }
    // A new id is never one given to another library earlier in the session.
    let mut given: BTreeSet<String> = assigned.values().cloned().collect();
    hidden
        .into_iter()
        .zip(kept)
        .map(|((id, name), kept)| {
            let shown = kept.unwrap_or_else(|| {
                let mut shown = format!("loaded/{name}");
                let mut n = 2;
                while taken.contains(&shown) || given.contains(&shown) {
                    shown = format!("loaded/{name} ({n})");
                    n += 1;
                }
                taken.insert(shown.clone());
                given.insert(shown.clone());
                assigned.insert(id.clone(), shown.clone());
                shown
            });
            (id, shown)
        })
        .collect()
}

/// The id a reply shows for library `id`, given the [`concealed_library_ids`] in force.
pub(crate) fn shown_id(concealed: &[(String, String)], id: &str) -> String {
    concealed.iter().find(|(own, _)| own == id).map_or_else(|| id.to_string(), |(_, shown)| shown.clone())
}

/// The id a reply shows for library `id` ([`concealed_library_ids`]).
pub(crate) fn shown_library_id(s: &Session, id: &str) -> String {
    shown_id(&concealed_library_ids(s, []), id)
}

/// The library id behind `key` when `key` is the id a reply shows for a concealed loaded library.
pub(crate) fn concealed_library_id(s: &Session, key: &str) -> Option<String> {
    if !key.starts_with("loaded/") {
        return None;
    }
    concealed_library_ids(s, []).into_iter().find(|(_, shown)| shown == key).map(|(own, _)| own)
}

/// `name` without its extension.
pub(crate) fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// A library as the menus and the library panel list it.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryInfo {
    pub id: String,
    pub name: String,
    /// "builtIn", "gradients", "patterns", "user" or "loaded".
    pub category: &'static str,
}

/// The built-in libraries with their categories.
fn builtins() -> impl Iterator<Item = (&'static str, &'static BuiltinLibrary)> {
    SWATCH_LIBRARIES.iter().map(|b| ("builtIn", b)).chain(GRADIENT_LIBRARIES.iter().map(|b| ("gradients", b)))
}

fn builtin_info((category, b): (&'static str, &BuiltinLibrary)) -> LibraryInfo {
    LibraryInfo { id: b.id.into(), name: b.name.into(), category }
}

/// Every library, in menu order: built-in, gradients, patterns, User Defined, loaded.
pub fn libraries(s: &Session) -> Vec<LibraryInfo> {
    builtins().map(builtin_info).chain(patternlib::infos()).chain(s.swatch_libraries.infos().cloned()).collect()
}

/// Library `key` (an id, or a name in any case) with its info.
pub fn library(s: &Session, key: &str) -> Option<(LibraryInfo, Arc<SwatchLibrary>)> {
    if let Some(found) = s.swatch_libraries.get(key) {
        return Some(found);
    }
    if let Some(found) = concealed_library_id(s, key).and_then(|id| s.swatch_libraries.get(&id)) {
        return Some(found);
    }
    if let Some(b) = builtins().find(|(_, b)| b.id == key) {
        return Some((builtin_info(b), builtin_library(key)?));
    }
    if let Some(found) = patternlib::library(key) {
        return Some(found);
    }
    let id = libraries(s).into_iter().find(|l| l.name.eq_ignore_ascii_case(key))?.id;
    library(s, &id)
}

/// The Limit to Library key for the active document's own swatches.
pub const DOCUMENT_SWATCHES: &str = "document";

/// The colours Limit to Library snaps to: the solid colours of library `key` (an id or name) or, for
/// [`DOCUMENT_SWATCHES`], of the active document's swatches and colour groups. `None` when there is
/// no such library (or document).
pub fn limit_palette(s: &Session, key: &str) -> Option<Palette> {
    Some(Palette::new(library_colors(s, key)?))
}

/// The solid colours of library `key` (an id or name) or, for [`DOCUMENT_SWATCHES`], of the
/// active document's swatches and colour groups. `None` when there is no such library (or
/// document).
pub fn library_colors(s: &Session, key: &str) -> Option<Vec<Color>> {
    let colors = |sw: &Swatch| sw.paint.color();
    if key == DOCUMENT_SWATCHES {
        return Some(s.active()?.doc.swatches_iter().filter_map(colors).collect());
    }
    Some(library(s, key)?.1.iter().filter_map(colors).collect())
}

/// The colour swatches of library `key` (an id or name) or, for [`DOCUMENT_SWATCHES`], of the
/// active document (tint swatches left out: they stand for their base). `None` when there is no
/// such library (or document).
pub fn library_swatches(s: &Session, key: &str) -> Option<Vec<Swatch>> {
    let own = |sw: &&Swatch| matches!(sw.paint, Paint::Solid { swatch: None, .. });
    if key == DOCUMENT_SWATCHES {
        return Some(s.active()?.doc.swatches_iter().filter(own).cloned().collect());
    }
    Some(library(s, key)?.1.iter().filter(own).cloned().collect())
}

/// The document holding the pattern of library swatch `w`: a built-in pattern library's or a loaded
/// library's own pattern swatch (a library panel draws them from it).
pub fn pattern_source(s: &Session, w: &Swatch) -> Option<Arc<vectorcraft_doc::Document>> {
    patternlib::swatch_source(w).or_else(|| s.swatch_libraries.pattern_source(w))
}

/// The `limitTo` parameter's palette ([`limit_palette`]); `None` without one (or for "").
/// A `limitTo` that is not a string, such as `5`, names no library.
pub(crate) fn limit_param(s: &Session, p: &Value, cmd: &str) -> Result<Option<Palette>> {
    let no_library = |key: &str| {
        bad(cmd, format!("limitTo: no swatch library `{key}` (see swatch.library.list; \"{DOCUMENT_SWATCHES}\": the document's swatches)"))
    };
    let key = match crate::cmd::given(p, "limitTo") {
        None => return Ok(None),
        Some(Value::String(k)) if k.is_empty() => return Ok(None),
        Some(Value::String(k)) => k.as_str(),
        Some(v) => return Err(no_library(&v.to_string())),
    };
    let palette = limit_palette(s, key).ok_or_else(|| no_library(key))?;
    if palette.is_empty() {
        return Err(bad(cmd, format!("`{key}` has no colours")));
    }
    Ok(Some(palette))
}

/// The `names` parameter: empty when it is left out; anything but a list of strings is an error.
pub(super) fn names_param(p: &Value, cmd: &str) -> Result<Vec<String>> {
    let names = match crate::cmd::given(p, "names") {
        None => return Ok(vec![]),
        Some(names) => names.as_array().and_then(|a| a.iter().map(|n| n.as_str().map(str::to_string)).collect()),
    };
    names.ok_or_else(|| bad(cmd, "`names` must be a list of names"))
}

/// [`names_param`] for names that older versions recorded without checking them: a saved step leaves out
/// what is not a list of strings, and the entries of the list that are not strings.
pub(super) fn recorded_names(p: &Value, cmd: &str) -> Result<Vec<String>> {
    if !crate::cmd::is_reading_saved_step() {
        return names_param(p, cmd);
    }
    Ok(p["names"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect())
}

fn library_param(s: &Session, p: &Value, cmd: &str) -> Result<(LibraryInfo, Arc<SwatchLibrary>)> {
    let key = text_param(p, "library", cmd)?.ok_or_else(|| bad(cmd, "missing `library` (see swatch.library.list)"))?;
    library(s, key).ok_or_else(|| bad(cmd, format!("no swatch library `{key}` (see swatch.library.list)")))
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    s.swatch_libraries.rescan();
    let concealed = concealed_library_ids(s, []);
    let libs: Vec<Value> = libraries(s)
        .into_iter()
        .map(|l| {
            let count = library(s, &l.id).map_or(0, |(_, lib)| lib.len());
            let (id, path) = (shown_id(&concealed, &l.id), s.swatch_libraries.shown_path(&l.id));
            json!({"id": id, "name": l.name, "category": l.category, "count": count, "path": path})
        })
        .collect();
    Ok(json!({ "libraries": libs, "userFolder": s.swatch_libraries.shown_user_dir() }))
}

/// The document's swatches `names` (swatches or colour groups; empty: all) as a library named
/// `name`, without None, and with the swatches of the patterns that `patterns` is true for. → the
/// library, and the names of the pattern swatches it leaves out.
fn document_library(
    d: &vectorcraft_doc::Document,
    names: &[String],
    name: String,
    patterns: impl Fn(&str) -> bool,
    cmd: &str,
) -> Result<(SwatchLibrary, Vec<String>)> {
    if let Some(n) = names.iter().find(|n| !d.swatch_name_taken(n)) {
        return Err(bad(cmd, format!("no swatch or colour group `{n}`")));
    }
    let want = |n: &str| names.is_empty() || names.iter().any(|x| x == n);
    let left_out = RefCell::new(vec![]);
    let savable = |w: &&Swatch| match &w.paint {
        Paint::Solid { .. } | Paint::Gradient(_) => true,
        Paint::Pattern { pattern, .. } => {
            let held = patterns(pattern);
            if !held {
                left_out.borrow_mut().push(w.name.clone());
            }
            held
        }
        Paint::None => false,
    };
    let swatches = d.swatches.iter().filter(|w| want(&w.name)).filter(savable).cloned().collect();
    let groups = d
        .swatch_groups
        .iter()
        .filter_map(|g| {
            let all = want(&g.name);
            let swatches: Vec<Swatch> = g.swatches.iter().filter(|w| all || want(&w.name)).filter(savable).cloned().collect();
            (!swatches.is_empty() || (all && !names.is_empty())).then(|| SwatchGroup { name: g.name.clone(), swatches })
        })
        .collect();
    Ok((SwatchLibrary { name, swatches, groups }, left_out.into_inner()))
}

/// Give the swatches of `lib`, taken from document `d`, the colors `d` shows, for a file of a
/// `format` that holds only the colors on screen: a gradient with two spot inks printed over each
/// other ([`inks::shown_gradient`]), in at most [`MAX_SPREAD_STOPS`] stops or as many as it has of
/// its own, and a spot color as its linked art shows it
/// ([`vectorcraft_doc::Document::linked_color`]). Gives the positions in [`SwatchLibrary::iter`] of
/// the gradients that needed more stops than that.
fn show_colors(d: &vectorcraft_doc::Document, lib: &mut SwatchLibrary, format: PaletteFormat) -> Vec<usize> {
    let mut limited = Vec::new();
    let swatches = lib.swatches.iter_mut().chain(lib.groups.iter_mut().flat_map(|g| &mut g.swatches));
    for (i, w) in swatches.enumerate().filter(|(_, w)| format.holds(&w.paint)) {
        match &mut w.paint {
            Paint::Solid { color, swatch: None, .. } => *color = d.linked_color(*color, w.spot),
            Paint::Gradient(g) => {
                if let Some(mut shown) = inks::shown_gradient(d, &g.gradient) {
                    // Fit the expanded stops in display RGB to match browser interpolation.
                    let curve = shown.without_links().expanded_stops().into_iter();
                    shown.stops = curve
                        .map(|(offset, color, opacity)| GradientStop {
                            opacity,
                            ..GradientStop::new(offset, Color::from_display_rgb(color.to_rgb()))
                        })
                        .collect();
                    let (fitted, thinned) = shown.fitted_thinned(MAX_SPREAD_STOPS.max(g.gradient.stops.len()));
                    g.gradient = fitted.into_owned();
                    if thinned {
                        limited.push(i);
                    }
                }
            }
            _ => {}
        }
    }
    limited
}

/// The first 20 of `names`, and how many more there are.
fn first_names(names: &[String]) -> String {
    const NAMED: usize = 20;
    let (named, rest) = names.split_at(names.len().min(NAMED));
    let mut list = named.join(", ");
    if !rest.is_empty() {
        list += &format!(" and {} more", rest.len());
    }
    list
}

/// The warning that the gradient swatches `names` are written without some of the stops that show
/// their colors; `None` without names. It names the first 20 and counts the rest.
fn stop_limit_warning(names: &[String]) -> Option<String> {
    let (list, limit) = (first_names(names), MAX_SPREAD_STOPS);
    (!names.is_empty()).then(|| format!("some color stops were left out of gradient swatches that need more than {limit} of them in CSS: {list}"))
}

/// The warning that the pattern swatches `names` are not in a library file of `format`; `None` without
/// names. It names the first 20 and counts the rest.
fn patterns_left_out_warning(names: &[String], format: PaletteFormat) -> Option<String> {
    let list = first_names(names);
    (!names.is_empty()).then(|| match format {
        PaletteFormat::Native => format!("pattern swatches whose pattern is missing from the document were left out: {list}"),
        _ => format!("pattern swatches were left out because .{} files can't hold them: {list}", format.id()),
    })
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.library.save";
    let path = text_param(p, "path", C)?;
    let file = path.and_then(|p| std::path::Path::new(p).file_name()?.to_str());
    let ext = file.and_then(|f| f.rsplit_once('.').map(|(_, ext)| ext)).filter(|f| !f.is_empty());
    let format = match text_param(p, "format", C)?.or(ext) {
        Some(f) => PaletteFormat::parse(f).ok_or_else(|| bad(C, format!("unknown format `{f}` (vcswatches, gpl, ase or css)")))?,
        None => PaletteFormat::Native,
    };
    let names = names_param(p, C)?;
    let st = s.doc()?;
    let name = text_param(p, "name", C)?.map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| st.save_stem(), str::to_string);
    // Only the native format holds patterns, and only those the document has.
    let held = if format == PaletteFormat::Native { native::pattern_names(&st.doc) } else { HashSet::new() };
    let (mut lib, left_out) = document_library(&st.doc, &names, name, |p| held.contains(p), C)?;
    // The colors on screen are those of the document's own profiles.
    let (bytes, limited) = with_active(doc_cms(&st.doc), || {
        if format == PaletteFormat::Native {
            return native::encode(&st.doc, &lib, false, C).map(|bytes| (bytes, BTreeSet::new()));
        }
        let limited = if matches!(format, PaletteFormat::Gpl | PaletteFormat::Css) { show_colors(&st.doc, &mut lib, format) } else { vec![] };
        let written = palette_io::write_noting(&lib, format).map_err(|e| bad(C, e))?;
        // A gradient cut to fit the limit can need stops for its opacity too: it is named once.
        let limited: BTreeSet<_> = limited.into_iter().chain(written.limited).collect();
        Ok((written.bytes, limited))
    })?;
    let data = if format.binary() { FileData::Binary(bytes) } else { FileData::Text(String::from_utf8_lossy(&bytes).into_owned()) };
    let limited_names: Vec<_> = lib.iter().enumerate().filter(|(i, _)| limited.contains(i)).map(|(_, w)| w.name.clone()).collect();
    let warnings: Vec<String> = patterns_left_out_warning(&left_out, format).into_iter().chain(stop_limit_warning(&limited_names)).collect();
    // The pattern swatches in `lib` are those the file holds.
    let count = lib.iter().filter(|w| format.holds(&w.paint) || native::pattern_of(w).is_some()).count();
    let mut out = json!({"format": format.id(), "count": count, "warnings": warnings});
    let files = DataFiles::of(s, C);
    s.swatch_libraries.write(p, &lib.name, format.id(), data, &mut out, &files)?;
    Ok(out)
}

/// The error for a library file larger than `max` bytes.
fn too_big_message(max: usize) -> String {
    format!("the file is larger than {} MB", max >> 20)
}

/// The bytes of the library `p` gives (`path`, `data` or `dataBase64`), counted before the file is read,
/// copied or decoded: 0 when there is none.
pub(crate) fn library_len(p: &Value, cmd: &str) -> Result<u64> {
    if let Some(path) = text_param(p, "path", cmd)? {
        return Ok(super::fileio::file_stamp(path).map_or(0, |(len, _)| len));
    }
    if let Some(text) = text_param(p, "data", cmd)? {
        return Ok(text.len() as u64);
    }
    // Base64 holds 3 bytes in every 4 characters (padding and white space hold none).
    let digits = |b: &str| b.bytes().filter(|c| *c != b'=' && !c.is_ascii_whitespace()).count() as u64;
    Ok(text_param(p, "dataBase64", cmd)?.map_or(0, |b| digits(b) * 3 / 4))
}

fn load(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.library.load";
    let len = library_len(p, C)?;
    let max = super::place::document::file_room(len);
    if len > max as u64 {
        return Err(bad(C, super::place::document::no_room()));
    }
    let mut designs = None;
    // The document a library with pattern swatches or graph designs was read from.
    let mut patterns = None;
    let mut warnings = vec![];
    // The file is read no further than the limit, so a file that grew since it was checked is
    // refused too.
    let (info, lib) = s.swatch_libraries.load_within(p, C, Some(max), |held, file| {
        // A library file, or a document whose swatches become the library and whose graph
        // designs the Graph Column and Graph Marker dialogs offer. A document whose reader takes
        // parts stays on disk, so Source::head gives only its first bytes.
        let palette = (!matches!(held, Source::File(_))).then_some(held.head()).filter(|bytes| palette_io::sniff_bytes(bytes));
        if let Some(bytes) = palette {
            let LibraryWithDocument { lib, notes, doc } = native::read(bytes, stem(file)).map_err(|e| bad(C, e))?;
            warnings = notes;
            patterns = doc.map(Arc::new);
            designs = patterns.clone().filter(|d| !d.graph_designs.is_empty());
            return Ok(lib);
        }
        let mut loaded = super::fileio::load_library_document(file, held, p, C)?;
        if loaded.preview_only {
            return Err(bad(C, "only this Affinity file's embedded preview could be read; use File › Open to see it with its warning"));
        }
        // A `.ai`, EPS or PostScript file without a palette of its own opens with the default swatches.
        let defaults = matches!(loaded.format.id, "ai" | "ait" | "eps" | "ps") && has_only_default_swatches(&loaded.doc);
        let (mut lib, _) = document_library(&loaded.doc, &[], stem(file).to_string(), |_| true, C)?;
        let doc_designs = super::clipboard::resources::graph_design_library(&loaded.doc).map_err(|e| bad(C, e.to_string()))?;
        if defaults || lib.is_empty() {
            // A document with graph designs loads for them, with no swatches.
            if doc_designs.is_none() {
                return Err(bad(C, format!("`{file}` has no swatches of its own")));
            }
            lib.swatches.clear();
            lib.groups.clear();
        }
        designs = doc_designs.map(Arc::new);
        warnings = loaded.take_library_notes();
        // Copy to User Defined writes the graph designs from it too, with the document's color settings.
        if designs.is_some() || lib.iter().any(|w| native::pattern_of(w).is_some()) {
            patterns = Some(Arc::new(loaded.doc));
        }
        Ok(lib)
    })?;
    let count = designs.as_ref().map_or(0, |d| d.graph_designs.len());
    // A User Defined library has those of its own file already.
    if info.category == "loaded" {
        s.swatch_libraries.set_pattern_doc(&info.id, patterns);
        s.graph_design_libraries.set(&info.id, &info.name, designs);
    }
    Ok(json!({"library": shown_library_id(s, &info.id), "name": info.name, "count": lib.len(), "graphDesigns": count, "warnings": warnings}))
}

/// `d`'s swatches and color groups are exactly the default ones of a color mode, as a new
/// document's are.
fn has_only_default_swatches(d: &vectorcraft_doc::Document) -> bool {
    use vectorcraft_color::cms::Model;
    [Model::Rgb, Model::Cmyk].into_iter().any(|model| {
        let (swatches, groups) = default_swatches(model);
        d.swatches[..] == swatches[..] && d.swatch_groups[..] == groups[..]
    })
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    let (info, lib) = library_param(s, p, "swatch.library.get")?;
    let ungrouped = lib.swatches.iter().map(|w| swatch_json(w, None));
    let grouped = lib.groups.iter().flat_map(|g| g.swatches.iter().map(|w| swatch_json(w, Some(&g.name))));
    let groups: Vec<Value> =
        lib.groups.iter().map(|g| json!({"name": g.name, "swatches": g.swatches.iter().map(|w| &w.name).collect::<Vec<_>>()})).collect();
    Ok(
        json!({"id": shown_library_id(s, &info.id), "name": info.name, "category": info.category, "swatches": ungrouped.chain(grouped).collect::<Vec<_>>(), "groups": groups}),
    )
}

/// There is a user library folder to copy libraries into (the desktop app sets one).
fn has_user_folder(s: &Session) -> std::result::Result<(), String> {
    has_folder(&s.swatch_libraries)
}

fn copy_to_user(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.library.copyToUser";
    let (info, lib) = library_param(s, p, C)?;
    let mut warning = None;
    let (info, lib, copied) = match info.category {
        "loaded" => {
            // The document the library was read from has both its patterns and its graph designs.
            let source = s.swatch_libraries.pattern_doc(&info.id);
            let native = |lib: &SwatchLibrary| match &source {
                Some(source) => native::encode(source, lib, true, C),
                None => palette_io::write(lib, PaletteFormat::Native).map_err(|e| bad(C, e)),
            };
            let held = source.as_deref().map(native::pattern_names).unwrap_or_default();
            let lacking = lib.iter().filter(|w| native::pattern_of(w).is_some_and(|p| !held.contains(p)));
            warning = patterns_left_out_warning(&lacking.map(|w| w.name.clone()).collect::<Vec<_>>(), PaletteFormat::Native);
            let copy = s.swatch_libraries.copy_to_user(&info.id, PaletteFormat::Native.id(), native, C)?;
            // The copy offers the graph designs now.
            s.graph_design_libraries.forget(&info.id);
            copy
        }
        "user" => (info, lib, false),
        _ => return Err(bad(C, format!("`{}` is built in and always listed", info.name))),
    };
    let mut out = json!({"library": info.id, "name": info.name, "count": lib.len(), "copied": copied});
    Imported::warn(warning.as_slice(), &mut out);
    // As the saves with `user: true`: no `path` when the request may not read the file.
    if let Some(path) = s.swatch_libraries.shown_path(&info.id) {
        out["path"] = json!(path);
    }
    Ok(out)
}

/// The library swatches `names` stand for, each once, with the colour group it goes into (`None`:
/// ungrouped): a group's name brings the group, a swatch's name the swatch alone; no names, all.
fn picked<'a>(lib: &'a SwatchLibrary, names: &[String], cmd: &str) -> Result<Vec<(Option<&'a str>, &'a Swatch)>> {
    let mut out: Vec<(Option<&str>, &Swatch)> = vec![];
    let mut seen: HashSet<&str> = HashSet::new();
    let mut push = |g: Option<&'a str>, w: &'a Swatch| {
        if seen.insert(w.name.as_str()) {
            out.push((g, w));
        }
    };
    if names.is_empty() {
        lib.swatches.iter().for_each(|w| push(None, w));
        lib.groups.iter().for_each(|g| g.swatches.iter().for_each(|w| push(Some(&g.name), w)));
    }
    for n in names {
        match (lib.group(n), lib.swatch(n)) {
            (Some(g), _) => g.swatches.iter().for_each(|w| push(Some(&g.name), w)),
            (None, Some(w)) => push(None, w),
            (None, None) => return Err(bad(cmd, format!("no swatch or colour group `{n}` in `{}`", lib.name))),
        }
    }
    Ok(out)
}

/// The swatch of `d` that library pattern swatch `w` stands for once its pattern is `target` in `d`
/// ([`PatternSwatches::library_swatch`]).
pub(crate) fn library_pattern_swatch(d: &vectorcraft_doc::Document, w: &Swatch, target: &str) -> Option<String> {
    PatternSwatches::of(d).library_swatch(w, target).map(str::to_string)
}

/// A pattern as a swatch places it: its name, and the coefficients of its transform, zero without its
/// sign.
type PlacedPattern = (String, [u64; 6]);

/// The document's pattern swatches by the pattern they paint and how they place it, while
/// `swatch.library.add` looks up a swatch for each pattern it adds. A swatch added to the document is
/// noted with [`PatternSwatches::push`].
#[derive(Debug, Default)]
struct PatternSwatches {
    of: HashMap<PlacedPattern, PatternSwatchNames>,
    /// How many swatches have been noted, which orders those of one list.
    noted: usize,
}

/// The swatches that place one pattern alike, in the document's order: each one's list (0 for the
/// ungrouped swatches, a color group's place + 1) and its number in the order they were noted.
#[derive(Debug, Default)]
struct PatternSwatchNames {
    names: BTreeMap<(usize, usize), String>,
    /// Those of each name, the numbered copies of it ("Tiles 2") included.
    named: HashMap<String, BTreeSet<(usize, usize)>>,
}

impl PatternSwatches {
    fn of(d: &vectorcraft_doc::Document) -> Self {
        let mut all = Self::default();
        d.swatches.iter().for_each(|w| all.push(0, w));
        for (i, g) in d.swatch_groups.iter().enumerate() {
            g.swatches.iter().for_each(|w| all.push(i + 1, w));
        }
        all
    }

    /// The pattern `paint` paints; `None` for another paint, or one that equals no paint.
    fn placed(paint: &Paint) -> Option<PlacedPattern> {
        let Paint::Pattern { pattern, xf } = paint else { return None };
        let coeffs = xf.as_coeffs();
        // Adding zero takes the sign off a negative zero.
        (!coeffs.iter().any(|c| c.is_nan())).then(|| (pattern.clone(), coeffs.map(|c| (c + 0.0).to_bits())))
    }

    /// The name that numbered copy `name` ("Tiles 2") is numbered after.
    fn numbered_after(name: &str) -> Option<&str> {
        numbered_name(name).then(|| name.rsplit_once(' '))?.map(|(base, _)| base)
    }

    /// Note swatch `w`, the last of its list.
    fn push(&mut self, list: usize, w: &Swatch) {
        #[cfg(test)]
        counts::SWATCHES_NOTED.with(|c| c.set(c.get() + 1));
        let Some(placed) = Self::placed(&w.paint) else { return };
        let at = (list, self.noted);
        self.noted += 1;
        let alike = self.of.entry(placed).or_default();
        for name in std::iter::once(w.name.as_str()).chain(Self::numbered_after(&w.name)) {
            alike.named.entry(name.to_string()).or_default().insert(at);
        }
        alike.names.insert(at, w.name.clone());
    }

    /// The name of the first swatch that paints `paint`.
    fn first(&self, paint: &Paint) -> Option<&str> {
        self.of.get(&Self::placed(paint)?)?.names.first_key_value().map(|(_, name)| name.as_str())
    }

    /// Forget the first swatch that paints `paint`, which has left the document.
    fn forget_first(&mut self, paint: &Paint) {
        let Some(alike) = Self::placed(paint).and_then(|placed| self.of.get_mut(&placed)) else { return };
        let Some((at, own)) = alike.names.pop_first() else { return };
        for name in std::iter::once(own.as_str()).chain(Self::numbered_after(&own)) {
            if let Some(places) = alike.named.get_mut(name) {
                places.remove(&at);
            }
        }
    }

    /// The document's swatch that library pattern swatch `w` stands for once its pattern is `target`
    /// in the document: one that paints `target` placed as `w` places its pattern, named as `w` or a
    /// numbered copy of that name ("Tiles 2"); for a swatch named after its pattern, under any name.
    fn library_swatch(&self, w: &Swatch, target: &str) -> Option<&str> {
        let Paint::Pattern { pattern, xf } = &w.paint else { return None };
        let paint = Paint::Pattern { pattern: target.to_string(), xf: *xf };
        if w.name == *pattern {
            return self.first(&paint);
        }
        let alike = self.of.get(&Self::placed(&paint)?)?;
        alike.names.get(alike.named.get(&w.name)?.first()?).map(String::as_str)
    }
}

/// How much `swatch.library.add` reads, for the tests.
#[cfg(test)]
pub(crate) mod counts {
    use std::cell::Cell;

    thread_local! {
        /// How many swatches [`super::PatternSwatches`] has been given on this thread.
        pub(super) static SWATCHES_NOTED: Cell<usize> = const { Cell::new(0) };
    }

    pub(crate) fn swatches_noted() -> usize {
        SWATCHES_NOTED.with(Cell::get)
    }
}

/// The swatches that patterns, tints and gradients bring with them as `swatch.library.add` adds a
/// library's swatches, found by their library name without searching all of them.
#[derive(Debug, Default)]
struct Brought {
    /// (library name, document name).
    list: Vec<(String, String)>,
    /// Where each library name is in `list`.
    at: HashMap<String, BTreeSet<usize>>,
}

impl Brought {
    fn push(&mut self, from: String, to: String) {
        self.at.entry(from.clone()).or_default().insert(self.list.len());
        self.list.push((from, to));
    }

    /// Whether it holds a swatch of library name `from`.
    fn has(&self, from: &str) -> bool {
        self.at.get(from).is_some_and(|places| !places.is_empty())
    }

    /// Takes out the first swatch of library name `from` whose document name `fits` → that name.
    /// The last of the list takes its place.
    fn take(&mut self, from: &str, fits: impl Fn(&str) -> bool) -> Option<String> {
        let places = self.at.get_mut(from)?;
        let i = places.iter().copied().find(|&i| self.list.get(i).is_some_and(|(_, to)| fits(to)))?;
        places.remove(&i);
        let last = self.list.len() - 1;
        let (_, to) = self.list.swap_remove(i);
        if let Some((moved, _)) = self.list.get(i)
            && let Some(places) = self.at.get_mut(moved)
        {
            places.remove(&last);
            places.insert(i);
        }
        Some(to)
    }
}

/// Where the document's swatches are by name while `swatch.library.add` moves the ones a pattern brought
/// to the places of the library's. A swatch taken out stays in the document until [`Places::settle`]
/// removes all of them at once, so that the places of the others hold until then.
#[derive(Debug, Default)]
struct Places {
    /// `None` until a lookup needs it.
    index: Option<SwatchIndex>,
    /// The places among the ungrouped swatches of those taken out.
    left: HashSet<usize>,
}

impl Places {
    /// Read the swatches of `d` for the lookups that follow, unless they have been read.
    fn read(&mut self, d: &vectorcraft_doc::Document) {
        self.index.get_or_insert_with(|| SwatchIndex::of(d));
    }

    /// Swatch `name` of `d` as `Document::swatch` finds it, those taken out aside. `None` when `d` has
    /// not been read.
    fn get<'d>(&self, d: &'d vectorcraft_doc::Document, name: &str) -> Option<&'d Swatch> {
        self.index.as_ref()?.get(d, name)
    }

    /// Note a swatch added to the document at `place` under a name no other has.
    fn added(&mut self, name: &str, place: SwatchPlace) {
        if let Some(index) = &mut self.index {
            index.note(name, place);
        }
    }

    /// Take ungrouped swatch `name` out of `d` → the swatch.
    fn take_out(&mut self, d: &vectorcraft_doc::Document, name: &str) -> Option<Swatch> {
        let i = self.index.as_mut()?.forget_ungrouped(name)?;
        let w = d.swatches.get(i)?.clone();
        self.left.insert(i);
        Some(w)
    }

    /// Remove the swatches taken out from `d`, whose swatches are read again for the next lookup.
    fn settle(&mut self, d: &mut vectorcraft_doc::Document) {
        self.index = None;
        let left = std::mem::take(&mut self.left);
        if !left.is_empty() {
            let mut places = 0..;
            d.swatches.retain(|_| places.next().is_none_or(|i: usize| !left.contains(&i)));
        }
    }
}

/// Every name a swatch or colour group of `d` uses (they share one namespace, with the registration swatch).
pub(in crate::cmd) fn taken_names(d: &vectorcraft_doc::Document) -> HashSet<String> {
    let names = d.swatches_iter().map(|w| &w.name).chain(d.swatch_groups.iter().map(|g| &g.name));
    names.cloned().chain([REGISTRATION.to_string()]).collect()
}

/// [`vectorcraft_doc::Document::free_swatch_name`] against `taken`, which takes the name returned.
fn free_in(taken: &mut HashSet<String>, base: &str) -> String {
    let name = if taken.contains(base) {
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken.contains(n)).unwrap_or_else(|| base.to_string())
    } else {
        base.to_string()
    };
    taken.insert(name.clone());
    name
}

/// [`free_in`] for a library swatch's copy: a numbered name also skips the names `reserved` says
/// the library's other swatches have, so that a later add finds the copy as this swatch's.
fn free_copy_in(taken: &mut HashSet<String>, base: &str, reserved: impl Fn(&str) -> bool) -> String {
    let name = if taken.contains(base) {
        (2..).map(|i| format!("{base} {i}")).find(|n| !taken.contains(n) && !reserved(n)).unwrap_or_else(|| base.to_string())
    } else {
        base.to_string()
    };
    taken.insert(name.clone());
    name
}

/// The name of the document's swatch for library pattern swatch `w`, whose pattern came in as
/// `target`, the import having made swatch `made` for it (removed again). A numbered name skips
/// the names of the library's other swatches (`lib_by_name`), as for a color; so does a swatch
/// named after its pattern when the pattern's name is one of them. The swatch takes the library
/// swatch's numbered name when it is free and the library has no other swatch of that name, and leaves a
/// numbered name the library gives an earlier swatch to that one.
fn pattern_swatch_name(w: &Swatch, target: &str, made: Option<String>, taken: &mut HashSet<String>, lib_by_name: &HashMap<&str, &Swatch>) -> String {
    let reserved = |n: &str| lib_by_name.contains_key(n);
    let owns = lib_by_name.get(w.name.as_str()).is_some_and(|o| *o == w);
    let named_after = matches!(&w.paint, Paint::Pattern { pattern, .. } if *pattern == w.name);
    match made {
        _ if named_after && owns && numbered_name(&w.name) && !taken.contains(&w.name) => w.name.clone(),
        _ if !owns && numbered_name(&w.name) && !taken.contains(&w.name) => {
            // Its own name is held back for the numbering only.
            taken.insert(w.name.clone());
            let name = free_copy_in(taken, &w.name, reserved);
            taken.remove(&w.name);
            name
        }
        Some(made) if named_after => made,
        None if named_after && (target == w.name || !reserved(target)) => free_copy_in(taken, target, reserved),
        _ => free_copy_in(taken, &w.name, reserved),
    }
}

/// Link the swatches of `d` that `pending` names (document name, library swatch) to their colors
/// under the names `links` gives them, for each whose colors `links` names now. Those leave
/// `pending` and are returned.
fn settle<'a>(
    d: &mut vectorcraft_doc::Document,
    pending: &mut Vec<(String, &'a Swatch)>,
    links: &HashMap<String, String>,
) -> Vec<(String, &'a Swatch)> {
    let mut done = vec![];
    pending.retain(|(name, w)| {
        let all = all_linked(&w.paint, links);
        if all {
            done.push((name.clone(), *w));
        }
        !all
    });
    relink_in(d, &done, links);
    done
}

/// Give the swatches of `d` that `list` names (document name, library swatch) the library swatch's
/// paint with its colors linked to the names `links` gives them, in one pass over the document's
/// swatches.
fn relink_in(d: &mut vectorcraft_doc::Document, list: &[(String, &Swatch)], links: &HashMap<String, String>) {
    if list.is_empty() {
        return;
    }
    let paints: HashMap<&str, Paint> = list.iter().map(|(name, w)| (name.as_str(), relinked(&w.paint, links))).collect();
    for x in d.swatches_iter_mut() {
        if let Some(paint) = paints.get(x.name.as_str()) {
            x.paint = paint.clone();
        }
    }
}

/// Whether paint `a` shows what paint `b` shows: the same color, or the same gradient with the
/// colors its stops show, whichever swatches those colors link to.
fn shows(a: &Paint, b: &Paint) -> bool {
    let unlinked = |p: &Paint| match p {
        Paint::Gradient(g) => {
            let mut g = g.clone();
            g.swatch = None;
            g.gradient.stops.iter_mut().for_each(|s| s.swatch = None);
            Paint::Gradient(g)
        }
        other => other.clone(),
    };
    match (a.color(), b.color()) {
        (Some(x), Some(y)) => x == y,
        _ => unlinked(a) == unlinked(b),
    }
}

/// The names of the swatches the colors of paint `p` link to: a tint's base color, or the colors
/// of a gradient's stops.
fn linked_names(p: &Paint) -> Vec<&str> {
    match p {
        Paint::Solid { swatch: Some(b), .. } => vec![b.as_str()],
        Paint::Gradient(g) => g.gradient.stops.iter().filter_map(|s| s.swatch.as_deref()).collect(),
        _ => vec![],
    }
}

/// The Lab spot colors that paints of a library link to, by name, and how a document's Spot Colors option shows them.
/// A library stores a tint or gradient stop with the color its spot color had in the document it was saved from: the Lab
/// color, or the CMYK equivalent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LabSpots {
    /// The Lab color of each spot color.
    spots: BTreeMap<String, Color>,
    /// Whether the document shows them in Lab values ([`vectorcraft_doc::Document::spot_use_lab`]).
    use_lab: bool,
}

impl LabSpots {
    /// The Lab spot colors that `paints`, those of swatches of `lib`, link to, as `d` shows them: a name is the library's
    /// first swatch of it when that is a global or spot color, else the first one of `d`, as `swatch.library.add` links
    /// them.
    pub fn of<'a>(d: &vectorcraft_doc::Document, lib: &'a SwatchLibrary, paints: impl Iterator<Item = &'a Paint>) -> Self {
        let mut names: HashSet<&str> = paints.flat_map(linked_names).collect();
        if names.is_empty() {
            return Self::default();
        }
        let (own, process): (Vec<&Swatch>, Vec<_>) = lib.iter().filter(|w| names.remove(w.name.as_str())).partition(|w| w.global || w.spot);
        names.extend(process.iter().map(|w| w.name.as_str()));
        Self::among(d, own.into_iter().chain(d.swatches_iter().filter(|w| names.remove(w.name.as_str()))))
    }

    /// The Lab spot colors among `swatches`, as `d` shows them.
    fn among<'a>(d: &vectorcraft_doc::Document, swatches: impl Iterator<Item = &'a Swatch>) -> Self {
        let lab = swatches.filter(|w| w.spot).filter_map(|w| match w.paint {
            Paint::Solid { color: color @ Color::Lab { .. }, swatch: None, .. } => Some((w.name.clone(), color)),
            _ => None,
        });
        Self { spots: lab.collect(), use_lab: d.spot_use_lab }
    }

    /// `paint` with each color linked to one of these swatches as a tint of the color the document shows for the swatch;
    /// `None` when `paint` has those colors.
    pub fn shown(&self, paint: &Paint) -> Option<Paint> {
        if self.spots.is_empty() || matches!(paint, Paint::Pattern { .. } | Paint::None) {
            return None;
        }
        let mut out = paint.clone();
        out.map_links_keeping_mixes(&mut self.follow());
        (out != *paint).then_some(out)
    }

    /// Recolors the colors linked to these swatches as [`Self::shown`] shows them; true when a color changed.
    fn follow(&self) -> impl FnMut(&mut Color, &mut Option<String>, &mut f32) -> bool + '_ {
        let mut inks: HashMap<&str, Color> = HashMap::new();
        move |color, link, tint| {
            let Some((name, lab)) = link.as_deref().and_then(|n| self.spots.get_key_value(n)) else { return false };
            let ink = if self.use_lab { *lab } else { *inks.entry(name.as_str()).or_insert_with(|| vectorcraft_doc::Document::cmyk_ink(*lab)) };
            let new = ink.tinted(*tint);
            std::mem::replace(color, new) != new
        }
    }
}

/// `lib` with its tints and gradients in the colors that document `d` shows them in ([`LabSpots`]); `None` when they
/// stay as they are.
fn shown_library(d: &vectorcraft_doc::Document, lib: &SwatchLibrary) -> Option<SwatchLibrary> {
    let labs = LabSpots::of(d, lib, lib.iter().map(|w| &w.paint));
    if labs.spots.is_empty() {
        return None;
    }
    let mut out = lib.clone();
    let mut follow = labs.follow();
    let swatches = out.swatches.iter_mut().chain(out.groups.iter_mut().flat_map(|g| &mut g.swatches));
    for w in swatches {
        w.paint.map_links_keeping_mixes(&mut follow);
    }
    Some(out)
}

/// `src`, the document that holds a library's patterns, with the art of the patterns in the colors that document `d`
/// shows it in ([`LabSpots`]); `None` when it stays as it is.
pub fn shown_patterns(d: &vectorcraft_doc::Document, src: &vectorcraft_doc::Document) -> Option<vectorcraft_doc::Document> {
    // Lab values are the same in both; a CMYK equivalent can come from another profile.
    if d.spot_use_lab && src.spot_use_lab {
        return None;
    }
    let mut seen = HashSet::new();
    let labs = LabSpots::among(d, src.swatches_iter().filter(|w| seen.insert(w.name.as_str())));
    if labs.spots.is_empty() {
        return None;
    }
    let mut out = src.clone();
    out.spot_use_lab = d.spot_use_lab;
    let mut follow = labs.follow();
    let changed = map_swatch_paints(&mut out, &mut |p| p.map_links_keeping_mixes(&mut follow)) > 0;
    // The option also decides the colors between stops of different inks.
    (changed || src.spot_use_lab != d.spot_use_lab).then_some(out)
}

/// Paint `p` with each link to a swatch that `links` names changed to the name it maps to.
fn relinked(p: &Paint, links: &HashMap<String, String>) -> Paint {
    let mut out = p.clone();
    let swap = |name: &mut String| {
        if let Some(to) = links.get(name.as_str()) {
            *name = to.clone();
        }
    };
    match &mut out {
        Paint::Solid { swatch: Some(b), .. } => swap(b),
        Paint::Gradient(g) => g.gradient.stops.iter_mut().filter_map(|s| s.swatch.as_mut()).for_each(swap),
        _ => {}
    }
    out
}

/// Whether `links` names every swatch the colors of paint `p` link to, the built-in Registration
/// swatch aside (every document has it under its own name).
fn all_linked(p: &Paint, links: &HashMap<String, String>) -> bool {
    linked_names(p).iter().all(|n| *n == REGISTRATION || links.contains_key(*n))
}

/// Whether swatches `x` and `w` are both global or both not, and both spot or both not.
fn same_kind(x: &Swatch, w: &Swatch) -> bool {
    x.global == w.global && x.spot == w.spot
}

/// [`same_kind`] when `w` is a color, which is the same swatch only as the same kind: a library
/// global color is not the document's process color of the same name and paint, which a tint cannot
/// link to.
fn same_color_kind(x: &Swatch, w: &Swatch) -> bool {
    w.paint.color().is_none() || same_kind(x, w)
}

/// Whether the document's swatch `x`, numbered after library swatch `w`, is the copy of `w` that an
/// earlier add or a pattern's art brought in: it has `paint`, `w`'s paint as linked in the document,
/// and `w`'s kind. A copy whose name the library gives a swatch of the same paint (`named`) stands
/// for that swatch alone, as adding that swatch finds it under its own name. That paint is compared
/// with its colors linked as `links` says ([`relinked`]).
fn stands_for(x: &Swatch, w: &Swatch, paint: &Paint, named: Option<&Swatch>, links: &HashMap<String, String>) -> bool {
    x.paint == *paint && same_kind(x, w) && !named.is_some_and(|l| relinked(&l.paint, links) == x.paint && same_color_kind(x, l))
}

/// Swatches of a document by name (the first of a name wins, as in `Document::swatch`), looked up once
/// so that a large palette takes linear time.
struct DocSwatches<'a> {
    by_name: HashMap<&'a str, &'a Swatch>,
    /// The numbered copies ("Ink 2") by the name they are numbered after, in order.
    copies: HashMap<&'a str, Vec<&'a Swatch>>,
}

impl<'a> DocSwatches<'a> {
    /// The swatches of `d` whose names `wanted` takes.
    fn new(d: &'a vectorcraft_doc::Document, wanted: impl Fn(&str) -> bool) -> Self {
        let mut by_name = HashMap::new();
        let mut copies: HashMap<&str, Vec<&Swatch>> = HashMap::new();
        for w in d.swatches_iter().filter(|w| wanted(&w.name)) {
            let std::collections::hash_map::Entry::Vacant(e) = by_name.entry(w.name.as_str()) else { continue };
            e.insert(w);
            if let Some((base, _)) = w.name.rsplit_once(' ').filter(|_| numbered_name(&w.name)) {
                copies.entry(base).or_default().push(w);
            }
        }
        Self { by_name, copies }
    }
}

/// The swatches of `lib` whose names `wanted` takes, by name (the first of a name wins).
fn library_by_name(lib: &SwatchLibrary, wanted: impl Fn(&str) -> bool) -> HashMap<&str, &Swatch> {
    let mut by_name = HashMap::new();
    for w in lib.iter().filter(|w| wanted(&w.name)) {
        by_name.entry(w.name.as_str()).or_insert(w);
    }
    by_name
}

/// The first of `copies` ([`DocSwatches::copies`]) that [`stands_for`] library swatch `w`.
fn numbered_copy<'a>(
    copies: &HashMap<&str, Vec<&'a Swatch>>,
    lib_by_name: &HashMap<&str, &Swatch>,
    w: &Swatch,
    paint: &Paint,
    links: &HashMap<String, String>,
) -> Option<&'a str> {
    let found = copies.get(w.name.as_str())?.iter().find(|x| stands_for(x, w, paint, lib_by_name.get(x.name.as_str()).copied(), links));
    found.map(|x| x.name.as_str())
}

/// The names that some global and spot colors of a library get in a document when `swatch.library.add`
/// adds a tint or gradient that links to them, without the colors themselves. It holds only the swatches
/// and color groups with one of their names or a numbered one after it, as a panel makes it every frame.
pub struct LinkNames<'a> {
    doc: DocSwatches<'a>,
    groups: HashSet<&'a str>,
    lib_by_name: HashMap<&'a str, &'a Swatch>,
}

impl<'a> LinkNames<'a> {
    /// The names in `d` of `colors`, swatches of `lib`.
    pub fn new(d: &'a vectorcraft_doc::Document, lib: &'a SwatchLibrary, colors: &[&Swatch]) -> Self {
        let names: HashSet<&str> = colors.iter().map(|w| w.name.as_str()).collect();
        let wanted = |n: &str| names.contains(n) || n.rsplit_once(' ').is_some_and(|(base, _)| names.contains(base));
        Self {
            doc: DocSwatches::new(d, wanted),
            groups: d.swatch_groups.iter().map(|g| g.name.as_str()).filter(|n| wanted(n)).collect(),
            lib_by_name: library_by_name(lib, wanted),
        }
    }

    /// The name that `w`, one of the colors given to [`Self::new`], gets: its own when the document has the
    /// same color under it, else its numbered copy's, else its own or, when the document gives that name
    /// to another swatch or a color group, the first free numbered one.
    pub fn name_of(&self, w: &Swatch) -> String {
        let existing = self.doc.by_name.get(w.name.as_str());
        if existing.is_some_and(|x| x.paint == w.paint && same_kind(x, w)) {
            return w.name.clone();
        }
        if let Some(copy) = numbered_copy(&self.doc.copies, &self.lib_by_name, w, &w.paint, &HashMap::new()) {
            return copy.to_string();
        }
        let taken = |n: &str| self.doc.by_name.contains_key(n) || self.groups.contains(n);
        if !taken(&w.name) {
            return w.name.clone();
        }
        let free = (2..).map(|i| format!("{} {i}", w.name)).find(|n| !taken(n) && !self.lib_by_name.contains_key(n.as_str()));
        free.unwrap_or_else(|| w.name.clone())
    }
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "swatch.library.add";
    let (info, lib) = library_param(s, p, C)?;
    let apply = match text_param(p, "apply", C)? {
        None => None,
        Some("fill") => Some("paint.setFill"),
        Some("stroke") => Some("paint.setStroke"),
        Some(other) => return Err(bad(C, format!("apply is \"fill\" or \"stroke\", not `{other}`"))),
    };
    let focus = switch_or(p, "focus", true, C)?;
    switch_or(p, "defaultsOnly", false, C)?;
    let d = &s.doc()?.doc;
    // The tints, gradients and pattern art come in with the colors that art linked to the same swatches shows here.
    let lib = shown_library(d, &lib).map_or(lib, Arc::new);
    let picked = picked(&lib, &names_param(p, C)?, C)?;
    let fills_with_color = apply == Some("paint.setFill") && picked.first().is_some_and(|(_, w)| w.paint.color().is_some());
    super::paint::check_selection_mesh_points(s, p, fills_with_color, C)?;
    // Swatches the document already has (same name and paint; for a pattern swatch, a swatch of the
    // same pattern) are reused, not added again. The patterns are in a built-in pattern library's
    // document, or in the document a loaded library was read from.
    let patterns = patternlib::library_doc(&info.id).or_else(|| s.swatch_libraries.pattern_doc(&info.id));
    let picks_pattern = picked.iter().any(|(_, w)| matches!(w.paint, Paint::Pattern { .. }));
    let patterns = patterns.map(|src| picks_pattern.then(|| shown_patterns(d, &src)).flatten().map_or(src, Arc::new));
    let DocSwatches { by_name, copies } = DocSwatches::new(d, |_| true);
    let lib_by_name = library_by_name(&lib, |_| true);
    // A swatch a pattern's art brings under a numbered name skips the library's numbered names,
    // which a later add looks up as those swatches'. Only the names a picked pattern's swatches and
    // patterns can come in under, their own or one numbered after them, are needed.
    let mut brings_names: HashSet<String> = HashSet::new();
    if let Some(src) = patterns.as_ref().filter(|_| lib_by_name.keys().any(|n| numbered_name(n))) {
        let picked_patterns: BTreeSet<&str> = picked
            .iter()
            .filter_map(|(_, w)| match &w.paint {
                Paint::Pattern { pattern, .. } => Some(pattern.as_str()),
                _ => None,
            })
            .collect();
        for pattern in picked_patterns {
            brings_names.extend(patternlib::brought_resource_names(src, pattern));
        }
    }
    let can_take = |n: &str| brings_names.contains(n) || n.rsplit_once(' ').is_some_and(|(base, _)| brings_names.contains(base));
    let lib_names: patternlib::Reserved =
        Arc::new(lib_by_name.iter().filter(|(n, _)| numbered_name(n) && can_take(n)).map(|(n, w)| (n.to_string(), (*w).clone())).collect());
    let group_names: HashSet<&str> = d.swatch_groups.iter().map(|g| g.name.as_str()).collect();
    // A color whose name the document gives another color, or a color group, is the numbered copy
    // of it that an earlier add or a pattern's art brought in, when that copy is the same color
    // ([`stands_for`]).
    let numbered =
        |w: &Swatch, paint: &Paint, links: &HashMap<String, String>| numbered_copy(&copies, &lib_by_name, w, paint, links).map(str::to_string);
    let unlinked = HashMap::new();
    // Whether a library global or spot color that paint `p` links to has no place in `links`
    // while the document gives its name another swatch, which such a link would find instead.
    let misplaced = |p: &Paint, links: &HashMap<String, String>| {
        linked_names(p)
            .into_iter()
            .any(|n| !links.contains_key(n) && by_name.contains_key(n) && lib_by_name.get(n).is_some_and(|b| b.global || b.spot))
    };
    let picked_names: HashSet<&str> = picked.iter().map(|(_, w)| w.name.as_str()).collect();
    // The picked patterns the document already has, each probed once: library pattern name → its
    // name in the document and the colors of the document its art takes under other names.
    let mut present: HashMap<&str, Option<(String, patternlib::SwatchNames)>> = HashMap::new();
    if let Some(src) = &patterns {
        for (_, w) in &picked {
            let Paint::Pattern { pattern, .. } = &w.paint else { continue };
            present.entry(pattern.as_str()).or_insert_with(|| patternlib::present_pattern(d, src, pattern, &lib_names));
        }
    }
    // Whether the document's swatch `x` of the name of library swatch `w` is `w` with its colors
    // linked to swatches of the document → the library's global and spot colors to bring back,
    // those this call picks included.
    // `x` shows `w`'s paint with each color linked to: the name `links` gives it; its own name when
    // that is the document's color of the library color's paint and kind; or, for a library color
    // the document has under no name, that color's own name, which then comes in under it.
    // Registration and colors the library does not have keep their names.
    let fit = |x: &Swatch, w: &Swatch, links: &HashMap<String, String>| -> Option<Vec<String>> {
        let (ours, theirs) = (linked_names(&w.paint), linked_names(&x.paint));
        if ours.len() != theirs.len() {
            return None;
        }
        let map: HashMap<String, String> = ours.iter().zip(&theirs).map(|(l, t)| (l.to_string(), t.to_string())).collect();
        if relinked(&w.paint, &map) != x.paint {
            return None;
        }
        let mut restore = vec![];
        for (&l, &t) in ours.iter().zip(&theirs) {
            let ok = match (links.get(l), lib_by_name.get(l).filter(|b| b.global || b.spot)) {
                (Some(to), _) => to == t,
                (None, None) => l == t,
                (None, Some(b)) => match by_name.get(t) {
                    Some(y) => l == t && y.paint == b.paint && same_kind(y, b),
                    None if l == t && !group_names.contains(t) => {
                        restore.push(l.to_string());
                        true
                    }
                    None => false,
                },
            };
            if !ok {
                return None;
            }
        }
        Some(restore)
    };
    let mut pattern_swatches = PatternSwatches::of(d);
    // `paint` is `w`'s paint with the colors it links to as `links` has them in the document → the
    // name of the document's swatch, and the library colors to bring back for it ([`fit`]).
    let there = |w: &Swatch, paint: &Paint, links: &HashMap<String, String>| -> Option<(String, Vec<String>)> {
        if let (Paint::Pattern { pattern, .. }, Some(_)) = (&w.paint, &patterns) {
            let (target, _) = present.get(pattern.as_str())?.as_ref()?;
            return pattern_swatches.library_swatch(w, target).map(|n| (n.to_string(), vec![]));
        }
        if let Some(restore) = by_name.get(w.name.as_str()).filter(|x| same_color_kind(x, w)).and_then(|x| fit(x, w, links)) {
            return Some((w.name.clone(), restore));
        }
        if misplaced(&w.paint, links) {
            return None;
        }
        let found = match by_name.get(w.name.as_str()) {
            Some(_) => numbered(w, paint, links),
            None if group_names.contains(w.name.as_str()) => numbered(w, paint, links),
            None => (w.name == REGISTRATION && d.swatch(&w.name).is_some_and(|x| x.paint == *paint)).then(|| w.name.clone()),
        };
        // A numbered copy brings back the colors it links to that the document deleted, as a
        // swatch of `w`'s own name does.
        found.map(|n| {
            let back = by_name.get(n.as_str()).and_then(|x| fit(x, w, links)).unwrap_or_default();
            (n, back)
        })
    };
    // The global or spot color of the document that library color `b` is: its own name, or the
    // numbered copy of it that adding `b` would find. While no color or color group has its name,
    // a numbered copy is looked for only when this call does not add `b` under its own name.
    let base_in_doc = |b: &Swatch| match by_name.get(b.name.as_str()) {
        Some(x) if x.paint == b.paint && same_kind(x, b) => Some(b.name.clone()),
        Some(_) => numbered(b, &b.paint, &unlinked),
        None if group_names.contains(b.name.as_str()) || !picked_names.contains(b.name.as_str()) => numbered(b, &b.paint, &unlinked),
        None => None,
    };
    // The library's global and spot colors that the picked tints and gradients link to, with the
    // name each has in the document: library name → document name. Each is looked up for itself,
    // whether or not this call picks it, once.
    let mut base_names: HashMap<String, String> = HashMap::new();
    let mut looked_up: HashSet<&str> = HashSet::new();
    for (_, w) in &picked {
        for base in linked_names(&w.paint) {
            if !looked_up.insert(base) {
                continue;
            }
            if let Some(n) = lib_by_name.get(base).filter(|b| b.global || b.spot).and_then(|b| base_in_doc(b)) {
                base_names.insert(base.to_string(), n);
            }
        }
    }
    // A color that the art of a picked pattern the document holds takes under another name (a
    // numbered copy that the library also names) is the one the picked tints and gradients link
    // to, as when the pattern came in, unless this call adds the color itself. The colors the art
    // takes are those of an import into a copy of the document, which adds nothing.
    if looked_up.iter().any(|n| !base_names.contains_key(*n)) {
        for (_, w) in &picked {
            let Paint::Pattern { pattern, .. } = &w.paint else { continue };
            let Some(Some((_, took))) = present.get(pattern.as_str()) else { continue };
            for (from, to) in took.iter().cloned() {
                let fits = |b: &&Swatch| by_name.get(to.as_str()).is_some_and(|x| (x.global || x.spot) && x.paint == b.paint && same_kind(x, b));
                if looked_up.contains(from.as_str()) && !picked_names.contains(from.as_str()) && lib_by_name.get(from.as_str()).is_some_and(fits) {
                    base_names.entry(from).or_insert(to);
                }
            }
        }
    }
    // Library name → the name of the document's swatch.
    let mut existing: Vec<(String, String)> = vec![];
    let mut fresh = vec![];
    // The library colors that the document's tints and gradients found here link to by name while
    // the document has no swatch of that name (one deleted without unlinking them): they come back
    // under their own names.
    let mut restore: Vec<String> = vec![];
    let mut restoring: HashSet<String> = HashSet::new();
    // Those that this call picks: they are added first, so that they keep their names, which the
    // art of a pattern added before them could otherwise take.
    let mut reserved: HashSet<String> = HashSet::new();
    for &(group, w) in &picked {
        // A tint or gradient is compared with its colors linked to the names they have here.
        let paint = relinked(&w.paint, &base_names);
        match there(w, &paint, &base_names) {
            Some((name, back)) => {
                existing.push((w.name.clone(), name));
                for n in back {
                    if picked_names.contains(n.as_str()) {
                        reserved.insert(n);
                    } else if restoring.insert(n.clone()) {
                        restore.push(n);
                    }
                }
            }
            None => fresh.push((group, w)),
        }
    }
    if !reserved.is_empty() {
        let (first, rest): (Vec<_>, Vec<_>) = fresh.into_iter().partition(|(_, w)| reserved.contains(&w.name));
        fresh = first;
        fresh.extend(rest);
    }
    let undo_before = s.doc()?.history.undo.len();
    // Library name → the name it got in the document. The colors the patterns brought that no
    // library swatch of this call stands for are added too; they are listed after the others and
    // are never the one `apply` paints with.
    let mut brought_alone: Vec<(String, String)> = vec![];
    // Library name → the name of the document's global or spot color for it, which the tints and
    // gradients added here link to: one that is global or spot as the library color is.
    let base_of = |l: &str, n: &str| {
        let (Some(w), Some(x)) = (lib_by_name.get(l), by_name.get(n)) else { return false };
        (x.global || x.spot) && same_kind(x, w)
    };
    let mut links: HashMap<String, String> = existing.iter().filter(|(l, n)| base_of(l, n)).cloned().collect();
    links.extend(base_names);
    let mut wrap = AddedWrap::new();
    let mut warnings = vec![];
    let added: Vec<(String, String)> = if fresh.is_empty() && restore.is_empty() {
        vec![]
    } else {
        let (added, reused, brought) = s.edit("Add to Swatches", |d, _| {
            let mut out = vec![];
            // Library pattern swatches that stand for a swatch added earlier in this call.
            let mut reused = vec![];
            // Each library group goes into one document group: the group of that name the document
            // already had, or one made here.
            let mut had_groups: HashMap<String, usize> = HashMap::new();
            for (i, g) in d.swatch_groups.iter().enumerate() {
                had_groups.entry(g.name.clone()).or_insert(i);
            }
            let mut placed: HashMap<&str, usize> = HashMap::new();
            let mut taken = taken_names(d);
            // The swatches the patterns imported in this call brought with their art: (library
            // name, document name).
            let mut brought = Brought::default();
            let mut places = Places::default();
            // The colors to bring back come first, under their own names, which no swatch or color
            // group of the document has; the tints and gradients added here link to them too.
            for n in &restore {
                let Some(b) = lib_by_name.get(n.as_str()) else { continue };
                let name = free_in(&mut taken, &b.name);
                let sw = Swatch { name: name.clone(), ..(*b).clone() };
                pattern_swatches.push(0, &sw);
                d.swatches.push(sw);
                links.insert(n.clone(), name.clone());
                brought.push(n.clone(), name);
            }
            // The swatches added here with a link `links` did not name yet: (document name, library
            // swatch).
            let mut pending: Vec<(String, &Swatch)> = vec![];
            for (group, w) in fresh {
                let (name, sw) = if let (Paint::Pattern { pattern, .. }, Some(src)) = (&w.paint, &patterns) {
                    // The pattern comes with its swatch; a pattern the document has without one
                    // gets one. The swatch a pattern that comes in brings is named after the pattern:
                    // it takes the library swatch's name and color group instead.
                    // The tints and gradients added so far link to their colors first, so that the
                    // pattern's art finds them. A color they wait for that the pattern's art brings
                    // is named by importing the pattern into a copy first.
                    let brings = if pending.is_empty() { Default::default() } else { patternlib::brought_names(src, pattern) };
                    let waited = |n: &&str| !links.contains_key(*n) && brings.contains(*n);
                    // A global or spot color the pattern brought, or took from the document under
                    // a numbered name: library name → document name. A color this call picks is
                    // added under its own name instead of the one the pattern took. A library global
                    // or spot color is only a document color of its paint and kind, as for `base_of`.
                    let colors_of = |d: &vectorcraft_doc::Document, colors: &[(String, String)], took: &[(String, String)]| {
                        let mut out: HashMap<String, String> = HashMap::new();
                        let took = took.iter().filter(|(from, _)| !picked_names.contains(from.as_str()));
                        let named: Vec<&(String, String)> = colors.iter().chain(took).collect();
                        let swatches = d.swatches_named(named.iter().map(|(_, to)| to.as_str()));
                        for (from, to) in named {
                            let library = lib_by_name.get(from.as_str()).filter(|b| b.global || b.spot);
                            let fits = |x: &Swatch| (x.global || x.spot) && library.is_none_or(|b| x.paint == b.paint && same_kind(x, b));
                            if swatches.get(to.as_str()).copied().is_some_and(fits) {
                                out.entry(from.clone()).or_insert_with(|| to.clone());
                            }
                        }
                        out
                    };
                    // The import reads the document without the swatches moved so far.
                    places.settle(d);
                    // The names learned from the copy, which the import into the document confirms.
                    let mut learned = vec![];
                    if pending.iter().any(|(_, w)| linked_names(&w.paint).iter().any(waited)) {
                        let mut probe = d.clone();
                        let (_, colors, took) = patternlib::try_import(&mut probe, src, pattern, &lib_names)?;
                        for (from, to) in colors_of(&probe, &colors, &took) {
                            if let std::collections::hash_map::Entry::Vacant(e) = links.entry(from.clone()) {
                                e.insert(to);
                                learned.push(from);
                            }
                        }
                    }
                    let settled = settle(d, &mut pending, &links);
                    let had = d.swatches.len();
                    let (target, colors, took) = patternlib::import(d, src, pattern, &lib_names, &mut wrap, &mut warnings)?;
                    // Those colors are the ones the library's tints of them link to, unless the
                    // document already has one for them. A name the copy gave that the import
                    // into the document did not give is replaced, and the tints linked to it are
                    // linked again.
                    let mut found = colors_of(d, &colors, &took);
                    let mut changed = false;
                    for from in learned {
                        let real = found.remove(&from);
                        if real.as_ref() != links.get(&from) {
                            changed = true;
                            match real {
                                Some(to) => links.insert(from, to),
                                None => links.remove(&from),
                            };
                        }
                    }
                    for (from, to) in found {
                        links.entry(from).or_insert(to);
                    }
                    if changed {
                        relink_in(d, &settled, &links);
                        pending.extend(settled.into_iter().filter(|(_, w)| !all_linked(&w.paint, &links)));
                    }
                    for (from, to) in colors {
                        brought.push(from, to);
                    }
                    // An import adds its swatches after the ungrouped ones, under names not taken.
                    let mut came: HashMap<String, usize> = d.swatches.iter().enumerate().skip(had).map(|(i, x)| (x.name.clone(), i)).collect();
                    d.swatches.iter().skip(had).for_each(|x| pattern_swatches.push(0, x));
                    if let Some(name) = pattern_swatches.library_swatch(w, &target).filter(|n| !came.contains_key(*n)) {
                        reused.push((w.name.clone(), name.to_string()));
                        taken.extend(came.into_keys());
                        continue;
                    }
                    // The pattern's own swatch, which paints it as placed in its own space.
                    let own = pattern_paint(&target);
                    let made = pattern_swatches.first(&own).and_then(|n| came.remove_entry(n));
                    let made = made.map(|(name, i)| {
                        d.swatches.remove(i);
                        pattern_swatches.forget_first(&own);
                        name
                    });
                    taken.extend(came.into_keys());
                    let name = pattern_swatch_name(w, &target, made, &mut taken, &lib_by_name);
                    taken.insert(name.clone());
                    // The library swatch's placement of its pattern is kept.
                    let paint = match &w.paint {
                        Paint::Pattern { xf, .. } => Paint::Pattern { pattern: target, xf: *xf },
                        _ => pattern_paint(&target),
                    };
                    (name.clone(), Swatch { name, paint, global: false, spot: false })
                } else {
                    if brought.has(&w.name) {
                        places.read(d);
                    }
                    // A color a pattern added earlier in this call brought with its art is that
                    // swatch when it shows the library swatch's color: it moves to the library
                    // swatch's place, when its colors link where the library swatch's do: to the
                    // names `links` gives them, not elsewhere for a color this call has yet to add,
                    // and otherwise to a color of the library color's paint and process, global or spot kind,
                    // or under the same name when the library has no such swatch (Registration).
                    let fits = |x: &Paint| {
                        let (ours, theirs) = (linked_names(&w.paint), linked_names(x));
                        ours.len() == theirs.len()
                            && ours.iter().zip(&theirs).all(|(l, t)| match links.get(*l) {
                                Some(to) => to == t,
                                None => {
                                    !picked_names.contains(l)
                                        && match lib_by_name.get(*l) {
                                            Some(b) => places.get(d, t).is_some_and(|x| x.paint == b.paint && same_kind(x, b)),
                                            None => l == t,
                                        }
                                }
                            })
                    };
                    let same = |to: &str| {
                        places.get(d, to).is_some_and(|x| shows(&x.paint, &w.paint) && x.global == w.global && x.spot == w.spot && fits(&x.paint))
                    };
                    let moved = brought.take(&w.name, same).and_then(|n| places.take_out(d, &n));
                    match moved {
                        Some(sw) => (sw.name.clone(), sw),
                        None => {
                            // A numbered copy skips the names of the library's other swatches,
                            // which a later add looks up as theirs.
                            let name = free_copy_in(&mut taken, &w.name, |n| lib_by_name.contains_key(n));
                            // A tint or gradient links to its colors under the names they have in
                            // the document; a color that comes in later in this call is linked
                            // when it has come in.
                            let paint = relinked(&w.paint, &links);
                            if !all_linked(&w.paint, &links) {
                                pending.push((name.clone(), w));
                            }
                            (name.clone(), Swatch { name, paint, ..(*w).clone() })
                        }
                    }
                };
                if sw.global || sw.spot {
                    links.insert(w.name.clone(), name.clone());
                }
                match group {
                    Some(g) => {
                        let i = match placed.get(g).or_else(|| had_groups.get(g)).copied() {
                            Some(i) => i,
                            None => {
                                let name = free_in(&mut taken, g);
                                d.swatch_groups.push(SwatchGroup { name, swatches: vec![] });
                                d.swatch_groups.len() - 1
                            }
                        };
                        placed.insert(g, i);
                        places.added(&name, (i + 1, d.swatch_groups[i].swatches.len()));
                        pattern_swatches.push(i + 1, &sw);
                        d.swatch_groups[i].swatches.push(sw);
                    }
                    None => {
                        places.added(&name, (0, d.swatches.len()));
                        pattern_swatches.push(0, &sw);
                        d.swatches.push(sw);
                    }
                }
                out.push((w.name.clone(), name));
            }
            places.settle(d);
            // A library global or spot color that a tint or gradient added here links to, which the
            // document does not have and nothing in this call brought, comes in with it, as pasting
            // art painted with the tint brings its color. It is listed with the colors patterns
            // brought.
            let mut wanted: Vec<&str> = vec![];
            let mut seen: HashSet<&str> = HashSet::new();
            for (_, w) in &pending {
                for n in linked_names(&w.paint) {
                    if n != REGISTRATION && !links.contains_key(n) && seen.insert(n) {
                        wanted.push(n);
                    }
                }
            }
            for n in wanted {
                let Some(b) = lib_by_name.get(n).filter(|b| b.global || b.spot) else { continue };
                let name = free_copy_in(&mut taken, &b.name, |x| lib_by_name.contains_key(x));
                d.swatches.push(Swatch { name: name.clone(), ..(*b).clone() });
                links.insert(n.to_string(), name.clone());
                brought.push(n.to_string(), name);
            }
            relink_in(d, &pending, &links);
            Ok((out, reused, brought.list))
        })?;
        existing.extend(reused);
        brought_alone = brought;
        added
    };
    let names = |list: &[(String, String)]| list.iter().map(|(_, n)| n.clone()).collect::<Vec<_>>();
    let mut added_names = names(&added);
    added_names.extend(names(&brought_alone));
    let mut out = json!({"library": shown_library_id(s, &info.id), "added": added_names, "existing": names(&existing)});
    Imported::warn(s.swatch_libraries.notes(&info.id), &mut out);
    Imported::warn(&warnings, &mut out);
    if let (Some(cmd), Some((_, first))) = (apply, picked.first()) {
        let name = added.iter().chain(&existing).find(|(l, _)| *l == first.name).map_or(first.name.clone(), |(_, n)| n.clone());
        let only = super::paint::defaults_only(s, p, C, cmd == "paint.setStroke")?;
        super::paint::paint_selection(s, p, cmd, json!({"swatch": name, "focus": focus}), only)?;
        // Adding and applying undo together.
        squash(s, undo_before, "Add to Swatches");
        out["applied"] = json!(name);
    }
    Ok(out)
}

fn reset_defaults(s: &mut Session, p: &Value) -> Result<Value> {
    let replace = switch_or(p, "replace", false, "swatch.resetDefaults")?;
    let model = s.doc()?.doc.color_mode.model();
    let (defaults, groups) = default_swatches(model);
    // With replace, color links to swatches that are not global ones and gradient links to
    // swatches that are not gradients are dropped (the art keeps its color or gradient); filled
    // in by the edit.
    let mut live: Vec<String> = vec![];
    let mut live_ramps: Vec<String> = vec![];
    let colorized_ok = super::paint::check_colorized(&s.doc()?.doc).is_ok();
    let added = s.edit("Default Swatches", |d, _| {
        let mut added = vec![];
        if replace {
            let before: Vec<String> = d.swatches_iter().map(|w| w.name.clone()).collect();
            (d.swatches, d.swatch_groups) = (defaults.into(), groups.into());
            added.extend(d.swatches_iter().filter(|w| !before.contains(&w.name)).map(|w| w.name.clone()));
            live.extend(d.swatches_iter().filter(|w| w.global).map(|w| w.name.clone()));
            live_ramps.extend(d.swatches_iter().filter(|w| matches!(w.paint, Paint::Gradient(_))).map(|w| w.name.clone()));
            map_swatch_links(d, &mut |_, l, _| unlink_dead(&live, l));
            relink_ramps(d, &|n| live_ramps.iter().all(|l| l != n), None);
            super::paint::check_colorized_kept(colorized_ok, d).map_err(|e| bad("swatch.resetDefaults", e))?;
            return Ok(added);
        }
        for (i, w) in defaults.into_iter().enumerate() {
            if !d.swatch_name_taken(&w.name) {
                added.push(w.name.clone());
                // None leads, as in a new document; the others go after the existing swatches.
                let at = if i == 0 && w.paint.is_none() { 0 } else { d.swatches.len() };
                d.swatches.insert(at, w);
            }
        }
        for g in groups {
            let i = match d.swatch_groups.iter().position(|x| x.name == g.name) {
                Some(i) => i,
                None if d.swatch_name_taken(&g.name) => continue,
                None => {
                    d.swatch_groups.push(SwatchGroup { name: g.name.clone(), swatches: vec![] });
                    d.swatch_groups.len() - 1
                }
            };
            for w in g.swatches {
                if !d.swatch_name_taken(&w.name) {
                    added.push(w.name.clone());
                    d.swatch_groups[i].swatches.push(w);
                }
            }
        }
        Ok(added)
    })?;
    if replace {
        map_default_paints(s, &mut |_, l, _| unlink_dead(&live, l))?;
        map_default_paints_by(s, &mut |p| relink_ramp(p, &|n| live_ramps.iter().all(|l| l != n), None))?;
    }
    Ok(json!({ "added": added }))
}

/// Drop a link to a swatch not in `live`; true when it did.
fn unlink_dead(live: &[String], link: &mut Option<String>) -> bool {
    link.as_ref().is_some_and(|n| !live.contains(n)) && link.take().is_some()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn stop_limit_warning_names_up_to_twenty_swatches() {
        let names: Vec<String> = (1..=22).map(|i| format!("Swatch {i}")).collect();
        assert!(stop_limit_warning(&[]).is_none());
        let warning = stop_limit_warning(&names[..20]).unwrap();
        assert!(warning.ends_with(&names[..20].join(", ")), "{warning}");
        assert_eq!(stop_limit_warning(&names).unwrap(), format!("{warning} and 2 more"));
    }

    /// A classic Mac OS path and a path on a drive's current folder are shown by their last part on Windows, and so is
    /// one that starts with a drive on another system under a read root. A disk alone stays as it is, and elsewhere a
    /// colon is part of a file's name.
    #[test]
    fn a_colon_separated_path_is_shown_by_its_file_name() {
        for (path, shown) in [("Studio:Clients:menu.js", "menu.js"), ("Studio:Clients:", "Clients"), ("C:menu.js", "menu.js"), ("C:", "C:")] {
            assert_eq!(concealed_name(path, true), shown, "{path}");
        }
        assert_eq!(concealed_name("Notes: spring.ase", false), "Notes: spring.ase");
        let none = crate::file_access::AutomationRoots::none();
        crate::file_access::confine(Some(&none), || {
            assert_eq!(concealed_file_name("D:Work:menu.js"), "menu.js");
            assert_eq!(concealed_file_name("/jobs/Notes: spring.ase"), "Notes: spring.ase");
        });
    }

    fn brought(pairs: &[(&str, &str)]) -> Brought {
        let mut b = Brought::default();
        for (from, to) in pairs {
            b.push(from.to_string(), to.to_string());
        }
        b
    }

    /// A damaged file and one that can't be read are each skipped with their name and the reason, which
    /// don't give the folder away, and the other libraries load.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_skipped_user_library_is_named_with_the_reason() {
        use vectorcraft_doc::{StyleLibrary, style_libs};

        let dir = vectorcraft_testkit::TempDir::new("swatchlib-skipped");
        let path = |file: &str| dir.join(file).to_string_lossy().into_owned();
        let good = style_libs::write(&StyleLibrary { name: "Warm".into(), ..StyleLibrary::default() });
        std::fs::write(path("Good.vcstyles"), good).unwrap();
        std::fs::write(path("Damaged.vcstyles"), b"not a style library").unwrap();
        // A folder with a library's name can't be read as a file.
        std::fs::create_dir(path("Folder.vcstyles")).unwrap();
        let mut libraries = Libraries::<StyleLibrary> { user_dir: Some(path("")), ..Libraries::default() };
        let skipped = libraries.rescan_files();
        let [(damaged, why), (folder, unread)] = skipped.as_slice() else { panic!("two files are skipped: {skipped:?}") };
        assert_eq!((damaged.as_str(), folder.as_str()), ("Damaged.vcstyles", "Folder.vcstyles"));
        assert_eq!(why, DAMAGED_LIBRARY);
        assert_eq!(unread, "Folder.vcstyles: not a file");
        assert_eq!(libraries.infos().map(|info| info.name.as_str()).collect::<Vec<_>>(), ["Warm"]);
    }

    /// The first swatch of the name that fits comes out, and the last of the list takes its place
    /// and is still found there.
    #[test]
    fn a_brought_swatch_is_taken_once_by_its_library_name() {
        let mut b = brought(&[("Ink", "Ink"), ("Sky", "Sky"), ("Ink", "Ink 2"), ("Moss", "Moss")]);
        assert_eq!(b.take("Gold", |_| true), None);
        assert_eq!(b.take("Ink", |to| to == "Gold"), None);
        assert_eq!(b.take("Ink", |to| to == "Ink 2").as_deref(), Some("Ink 2"));
        let left: Vec<&str> = b.list.iter().map(|(_, to)| to.as_str()).collect();
        assert_eq!(left, ["Ink", "Sky", "Moss"]);
        assert_eq!(b.take("Moss", |_| true).as_deref(), Some("Moss"));
        assert_eq!(b.take("Ink", |_| true).as_deref(), Some("Ink"));
        assert_eq!(b.take("Ink", |_| true), None);
        assert_eq!(b.take("Sky", |_| true).as_deref(), Some("Sky"));
        assert!(b.list.is_empty());
    }

    /// A pattern's swatch is found by its pattern, placement and name, in the document's order: the
    /// ungrouped swatches first, then each color group's, whenever they were added.
    #[test]
    fn a_pattern_swatch_is_found_by_its_pattern_placement_and_name() {
        let moved = craft_geom::Affine::translate((5.0, 0.0));
        let paints = |pattern: &str, xf: craft_geom::Affine| Paint::Pattern { pattern: pattern.into(), xf };
        let swatch = |name: &str, paint: Paint| Swatch { name: name.into(), paint, global: false, spot: false };
        let own = |name: &str, pattern: &str| swatch(name, pattern_paint(pattern));
        let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
        d.swatches = vec![own("Tiles 2", "Squares"), swatch("Moved", paints("Squares", moved)), swatch("Ink", Paint::solid(Color::BLACK))].into();
        d.swatch_groups = vec![SwatchGroup { name: "Set".into(), swatches: vec![own("Tiles", "Squares"), own("Dots", "Dots")] }].into();
        let mut all = PatternSwatches::of(&d);
        assert_eq!(all.first(&pattern_paint("Squares")), Some("Tiles 2"));
        assert_eq!((all.first(&pattern_paint("Lines")), all.first(&Paint::solid(Color::BLACK))), (None, None));
        // Its name or a numbered copy of it, and any name for one named after its pattern.
        assert_eq!(all.library_swatch(&own("Tiles", "Squares"), "Squares"), Some("Tiles 2"));
        assert_eq!(all.library_swatch(&own("Tiles 2", "Squares"), "Squares"), Some("Tiles 2"));
        assert_eq!(all.library_swatch(&own("Til", "Squares"), "Squares"), None);
        assert_eq!(all.library_swatch(&own("Squares", "Squares"), "Squares"), Some("Tiles 2"));
        assert_eq!(all.library_swatch(&own("Tiles", "Dots 3"), "Dots"), None);
        assert_eq!(all.library_swatch(&swatch("Ink", Paint::solid(Color::BLACK)), "Squares"), None);
        // Placed otherwise, it is another swatch; a zero is a zero whatever its sign.
        assert_eq!(all.library_swatch(&swatch("Moved", paints("Squares", moved)), "Squares"), Some("Moved"));
        assert_eq!(all.library_swatch(&swatch("Tiles", paints("Squares", moved)), "Squares"), None);
        let zeros = craft_geom::Affine::new([1.0, -0.0, -0.0, 1.0, -0.0, -0.0]);
        assert_eq!(all.first(&paints("Squares", zeros)), Some("Tiles 2"));
        assert_eq!(all.first(&paints("Squares", craft_geom::Affine::new([f64::NAN; 6]))), None);
        // One added ungrouped comes before those in color groups, and one that left is not found.
        all.push(0, &own("Late", "Dots"));
        assert_eq!(all.first(&pattern_paint("Dots")), Some("Late"));
        all.forget_first(&pattern_paint("Dots"));
        assert_eq!(all.first(&pattern_paint("Dots")), Some("Dots"));
        all.forget_first(&pattern_paint("Squares"));
        assert_eq!(all.library_swatch(&own("Tiles", "Squares"), "Squares"), Some("Tiles"));
        assert_eq!(all.library_swatch(&own("Tiles 2", "Squares"), "Squares"), None);
        all.forget_first(&pattern_paint("Lines"));
    }

    /// Swatches taken out leave the others where they were until all of them are removed at once.
    #[test]
    fn swatches_taken_out_leave_the_document_together() {
        let ink = |name: &str, k: f32| Swatch { name: name.into(), paint: Paint::solid(Color::gray(k)), global: true, spot: false };
        let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
        d.swatches = vec![ink("A", 0.1), ink("B", 0.2), ink("C 2", 0.3), ink("D", 0.4)].into();
        d.swatch_groups = vec![SwatchGroup { name: "Inks".into(), swatches: vec![ink("E", 0.5)] }].into();
        let mut places = Places::default();
        assert_eq!(places.get(&d, "A"), None, "nothing is read yet");
        places.read(&d);
        assert_eq!(places.take_out(&d, "E"), None, "a grouped swatch stays");
        assert_eq!(places.take_out(&d, "B"), Some(ink("B", 0.2)));
        assert_eq!((places.get(&d, "B"), places.take_out(&d, "B")), (None, None), "it is out once");
        // B goes into the group, and a new swatch comes in ungrouped.
        d.swatch_groups[0].swatches.push(ink("B", 0.2));
        places.added("B", (1, 1));
        places.added("F", (0, d.swatches.len()));
        d.swatches.push(ink("F", 0.6));
        assert_eq!(places.take_out(&d, "C 2"), Some(ink("C 2", 0.3)));
        for (name, k) in [("A", 0.1), ("B", 0.2), ("D", 0.4), ("E", 0.5), ("F", 0.6)] {
            assert_eq!(places.get(&d, name), Some(&ink(name, k)), "{name}");
        }
        places.settle(&mut d);
        let left: Vec<&str> = d.swatches.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(left, ["A", "D", "F"]);
        // Read again, the places are those of the shorter list.
        places.read(&d);
        assert_eq!(places.take_out(&d, "D"), Some(ink("D", 0.4)));
        places.settle(&mut d);
        assert_eq!(d.swatches.len(), 2);
    }

    /// Only the swatches of the library name are looked at.
    #[test]
    fn taking_brought_swatches_looks_at_those_of_the_name_only() {
        const N: usize = 200;
        let names: Vec<String> = (0..N).map(|i| format!("Ink {i}")).collect();
        let mut b = brought(&names.iter().map(|n| (n.as_str(), n.as_str())).collect::<Vec<_>>());
        let looked = Cell::new(0);
        for n in names.iter().rev() {
            let fits = |to: &str| {
                looked.set(looked.get() + 1);
                to == n
            };
            assert_eq!(b.take(n, fits).as_ref(), Some(n));
        }
        assert_eq!(looked.get(), N);
    }
}
