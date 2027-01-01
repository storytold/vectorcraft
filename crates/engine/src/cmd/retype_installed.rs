//! Retype's installed fonts: the faces of installed fonts that nothing has loaded yet are
//! candidates too, as the fonts on the device are among the sources Retype suggests fonts from
//! (<https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html>).
//! Each font file is read for the search and let go; a face whose glyphs match a shape is loaded
//! as it was read, without the family's other files. Files are read smallest first, within a budget
//! of bytes read and glyphs drawn, and the search stops between files when it is canceled. The app
//! runs it off the UI thread ([`RetypeRun`]), with a Cancel. A face read is matched as a loaded one
//! is: with Retype's tolerance, near matches count, and a compound path of several glyphs counts
//! when every glyph it splits into matches, in one face or in several. Stroked outlines are compared
//! with the outsides of the glyphs too ([`outside`]), and so are the letters traced from placed images
//! with the glyphs ([`Letters`]).

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use kurbo::{BezPath, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_text::retype::{MAX_FACES, NearKey, RetypeIndex, Script, encoded_glyphs_in, is_plain, shape_key};
use vectorcraft_text::{FontDb, FontFace, InstalledFace};

use super::super::compositefonts::hides_family;
use super::super::{EngineError, Result, Session, bad};
use super::fonts::Hit;
use super::outside::{self, ByFace};

#[path = "retype_installed_letters.rs"]
mod letters;

use letters::KEPT_BYTES;
pub(super) use letters::{Letters, Sample, outline_limit};

/// How much one search reads.
#[derive(Clone, Copy)]
struct Limits {
    /// Font files (a suitcase font's resource fork) longer than this are not read.
    file: u64,
    /// The bytes of font files read, in all.
    read: u64,
    /// The glyphs of installed faces drawn, in all, to tell which can match a shape: a face compared
    /// with outlined shapes and with traced letters is drawn for each.
    glyphs: usize,
    /// The point comparisons traced letters take, in all ([`Letters`]).
    letters: u64,
    /// The faces found: the faces after the last one found are not compared.
    faces: usize,
    /// The script whose fonts are read ([`Script::reads`]) and whose characters are compared: every
    /// font and character without one.
    script: Option<Script>,
}

const LIMITS: Limits = Limits { file: 256 << 20, read: 2 << 30, glyphs: 500_000, letters: 8_000_000_000, faces: MAX_FACES, script: None };

/// The `installed` param: whether to look in the installed fonts (default true).
pub(super) fn wanted(cmd: &str, p: &Value) -> Result<bool> {
    match p.get("installed") {
        None | Some(Value::Null) => Ok(true),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(bad(cmd, "`installed` must be true, false or null")),
    }
}

/// What a search of the installed fonts found and read.
#[derive(Clone, Default)]
pub(super) struct Installed {
    /// The faces whose glyphs match a shape, loaded now: those of the outlined shapes in the order
    /// they were read (for a list, those with a stroked shape only as the outside of a glyph after the
    /// others), then those of the traced letters, the best first.
    pub(super) faces: Vec<Arc<FontFace>>,
    /// The tolerance used for the traced letter search and fits.
    pub(super) letter_tolerance: f64,
    /// The fitted glyphs per face and letter slot. Before completion, these are the verified
    /// samples of up to 32 faces in up to 8 slots. After completion, each installed face has
    /// an entry, even when it matches no letters.
    pub(super) letter_matches: Vec<LetterMatches>,
    /// Whether the installed letter fits are finalized, including any partial fits.
    pub(super) letters_complete: bool,
    /// Faces read and compared.
    pub(super) read: usize,
    /// Faces the search limits leave out or the shared letter-fitting allowance leaves incomplete.
    /// Faces read for the search also count here when limits leave sampled letters unchecked.
    pub(super) skipped: usize,
    /// The ids of the faces read that a limit kept from being compared with every stroked shape ([`ByFace::fits`]).
    /// Each counts once in `skipped`, however far its letters are compared.
    pub(super) outsides_left: HashSet<u32>,
    /// For a search made away from its command, the ids of the loaded faces it compared: the
    /// command does not compare them again.
    pub(super) scanned: Vec<u32>,
    /// Near matching ran out of comparisons in the faces compared.
    pub(super) spent: bool,
}

#[derive(Clone)]
pub(super) struct LetterMatches {
    pub(super) face: u32,
    /// Slots whose sample comparisons finish, including misses.
    pub(super) checked: Vec<usize>,
    /// Whether some sample comparisons did not finish, so that this face already counts as skipped.
    pub(super) incomplete: bool,
    pub(super) glyphs: Vec<(usize, super::GlyphMatch)>,
}

impl Installed {
    pub(super) fn has_letter_entry(&self, face: u32) -> bool {
        self.letter_matches.iter().any(|matches| matches.face == face)
    }

    pub(super) fn covers_letters(&self, face: u32, tolerance: f64) -> bool {
        self.letters_complete && self.letter_tolerance == tolerance && self.has_letter_entry(face)
    }

    /// Counts outside candidates that neither the outside search nor the letter search lists.
    fn count_unlisted_outsides(&mut self, ids: Vec<u32>) {
        self.skipped += ids.into_iter().filter(|&id| !self.faces.iter().any(|face| face.id() == id)).count();
    }

    /// As a command's result reports it.
    pub(super) fn json(&self) -> Value {
        json!({"read": self.read, "skipped": self.skipped})
    }
}

/// A shape to look for: its path, the contour groups it splits into when it may hold several
/// glyphs (none for a shape matched whole only), its fill rule when it has a visible fill
/// (`Some(nonzero)`) and whether it paints its overlaps once ([`super::paints_once`]), as
/// `type.retype` reads them, and whether it may be the outside of a glyph too, as a stroked outline may
/// ([`outside`]).
#[derive(Clone, Copy)]
pub(super) struct Sought<'a> {
    pub(super) path: &'a BezPath,
    pub(super) groups: &'a [BezPath],
    pub(super) fill: Option<bool>,
    pub(super) once: bool,
    pub(super) stroked: bool,
}

impl<'a> Sought<'a> {
    /// `path` split into `groups`, with no paint check and no stroke.
    pub(super) fn unpainted(path: &'a BezPath, groups: &'a [BezPath]) -> Self {
        Sought { path, groups, fill: None, once: true, stroked: false }
    }
}

/// `shapes`, each matched whole only.
#[cfg(test)]
fn whole<'a>(shapes: &[&'a BezPath]) -> Vec<Sought<'a>> {
    shapes.iter().map(|path| Sought::unpainted(path, &[])).collect()
}

/// The keys to look glyphs up by for `shapes`, at `tolerance` ([`super::lookup_keys`]).
fn keys_of(shapes: &[Sought], tolerance: f64) -> (BTreeSet<u64>, Vec<NearKey>) {
    super::lookup_keys(shapes.iter().map(|s| (s.path, s.groups)), tolerance)
}

/// Does a search look for `s`: is it not plain ([`is_plain`]: a rectangle, a triangle or a bar),
/// with a key to look glyphs up by? A shape without one matches no face.
fn starts(s: &Sought, tolerance: f64) -> bool {
    if is_plain(s.path) {
        return false;
    }
    let (keys, near) = keys_of(std::slice::from_ref(s), tolerance);
    !keys.is_empty() || !near.is_empty()
}

/// Is `s` found in `indexes` at `tolerance`: does its whole shape match a glyph there, or does
/// every glyph it splits into, painting the area `s` paints ([`super::shape_parts`])?
fn found_in(indexes: &[&RetypeIndex], s: &Sought, tolerance: f64) -> bool {
    !super::shape_parts(s.path, s.groups, s.fill, s.once, indexes, tolerance).is_empty()
}

/// [`search_for`] of `shapes` matched whole, exactly.
#[cfg(test)]
pub(super) fn search(db: &FontDb, shapes: &[&BezPath], every: bool) -> Result<Installed> {
    search_within(db, shapes, every, LIMITS, &|_| true)
}

/// [`search_beside`] with no loaded faces.
#[cfg(test)]
pub(super) fn search_for(db: &FontDb, shapes: &[Sought], tolerance: f64, every: bool) -> Result<Installed> {
    search_beside(db, shapes, &[], tolerance, every)
}

/// [`search_left`] of outlined shapes alone, with `every` as [`Search::every`].
#[cfg(test)]
pub(super) fn search_beside(db: &FontDb, shapes: &[Sought], loaded: &[&RetypeIndex], tolerance: f64, every: bool) -> Result<Installed> {
    let none = Letters::new(&[], 0.0, every);
    search_sought(db, shapes, none, &Search { beside: loaded, tolerance, every, limits: LIMITS, listed: &|_| true })
}

/// The installed faces nothing has loaded that `shapes` that are not plain ([`is_plain`]) are found
/// in at `tolerance` ([`found_in`]), each loaded into `db` as it was read. A
/// face is found when it matches such a shape, or completes the glyphs of a split one with the
/// loaded faces of `loaded` (the indexes of faces the command compares too) and the faces found or
/// read before it (a face read before whose glyphs it completes is found with it), and the search
/// stops once each such shape is found, within the limits ([`LIMITS`]). No file is read when every
/// shape is plain. The faces of `loaded` whose glyphs complete a split shape with a face found are
/// among the faces found too, so the command compares them with it. With traced `letters`, every
/// face within the limits is read, and those that match the letters best are found as well
/// ([`Letters::load`]). At most [`MAX_FACES`] faces are found; the faces not compared past that count
/// as skipped.
pub(super) fn search_left(db: &FontDb, shapes: &[Sought], letters: Letters, loaded: &[&RetypeIndex], tolerance: f64) -> Result<Installed> {
    search_sought(db, shapes, letters, &Search { beside: loaded, tolerance, every: false, limits: LIMITS, listed: &|_| true })
}

/// [`search_every`] of `shapes` without a stroke.
#[cfg(test)]
pub(super) fn search_listed(
    db: &FontDb,
    shapes: &[&BezPath],
    letters: &[&BezPath],
    faces: usize,
    script: Option<Script>,
    listed: &dyn Fn(&FontFace) -> bool,
) -> Result<Installed> {
    search_every(db, &whole(shapes), letters, faces, script, listed)
}

/// The installed faces nothing has loaded that match one of `shapes`, whole and exactly, or one of
/// the traced `letters` nearly, of every face within the limits, for a list of at most `faces`
/// faces: a face found that `listed` turns down is loaded and not listed, and takes no place of the
/// `faces`. A face with a stroked shape as the outside of a glyph is found only when no face listed has the
/// shape as a glyph, and after those faces ([`Outsides`]). With `script`, the fonts and characters of the script alone.
pub(super) fn search_every(
    db: &FontDb,
    shapes: &[Sought],
    letters: &[&BezPath],
    faces: usize,
    script: Option<Script>,
    listed: &dyn Fn(&FontFace) -> bool,
) -> Result<Installed> {
    let limits = Limits { faces: faces.min(MAX_FACES), script, ..LIMITS };
    search_sought(db, shapes, listed_letters(letters), &Search { beside: &[], tolerance: 0.0, every: true, limits, listed })
}

/// The traced `letters` as a list of fonts compares them.
fn listed_letters<'a>(letters: &[&'a BezPath]) -> Letters<'a> {
    Letters::new(letters, super::image::DEFAULT_TOLERANCE, true)
}

/// Whether type can be set in the font of `f`, an installed one, by its family name: no composite font has that
/// name. The composite fonts are those that the commands lend for the document.
pub(super) fn is_usable(db: &FontDb, f: &FontFace) -> bool {
    db.composite_font(&f.family).is_none()
}

/// The loaded faces that type can be set in ([`is_usable`]).
pub(super) fn usable_faces(db: &FontDb) -> Vec<Arc<FontFace>> {
    let mut faces = db.loaded_faces();
    faces.retain(|f| is_usable(db, f));
    faces
}

/// The families of the loaded faces that composite fonts hide and, with `installed`, those of the hidden installed
/// faces that are not loaded ([`is_usable`]). It loads no font.
pub(super) fn hidden_families(db: &FontDb, installed: bool) -> Result<BTreeSet<String>> {
    let mut hidden: BTreeSet<String> = db.loaded_faces().iter().filter(|f| !is_usable(db, f)).map(|f| f.family.clone()).collect();
    if installed {
        let unloaded = db.unloaded_installed_faces();
        // Canceled work gets no installed faces before their first scan ends: that list is not the answer.
        vectorcraft_doc::cancel::check()?;
        hidden.extend(unloaded.into_iter().map(|f| f.family).filter(|family| db.composite_font(family).is_some()));
    }
    Ok(hidden)
}

/// The installed faces not loaded yet ([`FontDb::unloaded_installed_faces`]) that a search reads: those
/// whose family name no composite font has ([`is_usable`]) and, with `script`, those of the families it
/// reads ([`Script::reads`]). A cancel stops it before the first family and between families.
pub(super) fn unloaded(db: &FontDb, script: Option<Script>) -> Result<Vec<InstalledFace>> {
    let mut faces = db.unloaded_installed_faces();
    // Canceled work gets no installed faces before their first scan ends: that list is not the answer.
    vectorcraft_doc::cancel::check()?;
    faces.retain(|f| db.composite_font(&f.family).is_none());
    if let Some(script) = script {
        let mut reads: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
        for f in &faces {
            if !reads.contains_key(&f.family) {
                vectorcraft_doc::cancel::check()?;
                reads.insert(f.family.clone(), script.reads(db, &f.family));
            }
        }
        faces.retain(|f| reads.get(&f.family).copied().unwrap_or(true));
    }
    Ok(faces)
}

/// Would [`search_every`] of `shapes` and traced `letters` read any installed file: is one of the
/// shapes not plain, with a glyph's key ([`shape_key`]), or is there a letter to compare?
pub(super) fn starts_search(shapes: &[&BezPath], letters: &[&BezPath]) -> bool {
    shapes.iter().any(|s| !is_plain(s) && shape_key(s).is_some()) || !listed_letters(letters).is_empty()
}

/// [`loaded_rest_for`] of `shapes` matched whole, exactly: the faces only.
#[cfg(test)]
pub(super) fn loaded_rest(db: &FontDb, shapes: &[&BezPath], compared: &[u32]) -> Result<Vec<Arc<FontFace>>> {
    Ok(loaded_rest_for(db, &whole(shapes), &[], 0.0, compared)?.0)
}

/// The [`usable_faces`] that are not among `compared` (those past the [`MAX_FACES`] a Retype compares
/// first) that one of `shapes` that is not plain ([`is_plain`]) is found in at `tolerance`
/// ([`found_in`]), indexed [`MAX_FACES`] at a time: the faces of the glyphs it matches. The glyphs of
/// a split shape may be spread over those groups and the faces of `beside` (the indexes of faces
/// among `compared`). With them, whether each shape was found, and the indexes of the latest
/// groups that hold glyphs of the shapes while a split shape is not found (at most
/// [`MAX_KEPT_GROUPS`]), for the search of the installed fonts, and whether near matching ran out of
/// comparisons. A cancel stops it between those groups.
pub(super) fn loaded_rest_for(db: &FontDb, shapes: &[Sought], beside: &[&RetypeIndex], tolerance: f64, compared: &[u32]) -> Result<LoadedRest> {
    let mut done = vec![false; shapes.len()];
    let looked: Vec<(usize, &Sought)> = shapes.iter().enumerate().filter(|(_, s)| !is_plain(s.path)).collect();
    let (keys, near) = super::lookup_keys(looked.iter().map(|(_, s)| (s.path, s.groups)), tolerance);
    let mut out: Vec<Arc<FontFace>> = vec![];
    if keys.is_empty() && near.is_empty() {
        return Ok((out, done, vec![], false));
    }
    let mut spent = false;
    let rest: Vec<Arc<FontFace>> = usable_faces(db).into_iter().filter(|f| !compared.contains(&f.id())).collect();
    // The earlier groups' indexes that hold glyphs of the shapes, while a split shape is not found
    // yet: the latest [`MAX_KEPT_GROUPS`].
    let mut kept: Vec<RetypeIndex> = vec![];
    for group in rest.chunks(MAX_FACES) {
        vectorcraft_doc::cancel::check()?;
        let index = RetypeIndex::build_near(db, group.iter().cloned(), &keys, &near);
        let with: Vec<&RetypeIndex> = beside.iter().copied().chain(&kept).chain(std::iter::once(&index)).collect();
        for (k, s) in &looked {
            // A split shape not found yet is matched with the faces before the group too (one pass,
            // as near matching spends an index's budget); any other shape with the group alone.
            let combined = !s.groups.is_empty() && !done.get(*k).copied().unwrap_or(true);
            let indexes: &[&RetypeIndex] = if combined { &with } else { &[&index] };
            let parts = super::shape_parts(s.path, s.groups, s.fill, s.once, indexes, tolerance);
            if parts.is_empty() {
                continue;
            }
            if let Some(d) = done.get_mut(*k) {
                *d = true;
            }
            for m in parts.into_iter().flatten() {
                if !compared.contains(&m.face.id()) && !out.iter().any(|f| f.id() == m.face.id()) {
                    out.push(m.face);
                }
            }
        }
        spent |= tolerance > 0.0 && with.iter().any(|ix| super::is_spent(ix));
        let open = looked.iter().any(|(k, s)| !s.groups.is_empty() && !done.get(*k).copied().unwrap_or(true));
        if open && !index.is_empty() {
            // The latest groups are kept: the oldest goes when the cap is reached.
            if kept.len() >= MAX_KEPT_GROUPS {
                kept.remove(0);
            }
            kept.push(index);
        }
    }
    if !looked.iter().any(|(k, s)| !s.groups.is_empty() && !done.get(*k).copied().unwrap_or(true)) {
        kept.clear();
    }
    Ok((out, done, kept, spent))
}

/// What [`loaded_rest_for`] finds: the faces, whether each shape was found, the indexes kept for the
/// search of the installed fonts, and whether near matching ran out of comparisons.
type LoadedRest = (Vec<Arc<FontFace>>, Vec<bool>, Vec<RetypeIndex>, bool);

/// Earlier groups of [`MAX_FACES`] loaded faces past the ones compared first that a group's faces
/// complete a split shape's glyphs with, at most: the latest ones.
const MAX_KEPT_GROUPS: usize = 4;

/// An installed font file: its path, its length and the faces wanted from it.
type File = (std::path::PathBuf, u64, Vec<InstalledFace>);

/// How [`search_sought`] compares the faces it reads.
#[derive(Clone, Copy)]
struct Search<'a> {
    /// The indexes of loaded faces that may complete the glyphs of a split shape.
    beside: &'a [&'a RetypeIndex],
    /// The outlined shapes' tolerance ([`Letters`] have their own).
    tolerance: f64,
    /// Whether every face that matches a shape on its own is found, or only those that match one not
    /// found yet.
    every: bool,
    limits: Limits,
    /// The faces found are those it accepts.
    listed: &'a dyn Fn(&FontFace) -> bool,
}

/// [`search`] within `limits`, keeping in its faces only those `listed` accepts.
#[cfg(test)]
fn search_within(db: &FontDb, shapes: &[&BezPath], every: bool, limits: Limits, listed: &dyn Fn(&FontFace) -> bool) -> Result<Installed> {
    let none = Letters::new(&[], 0.0, every);
    search_sought(db, &whole(shapes), none, &Search { beside: &[], tolerance: 0.0, every, limits, listed })
}

/// The installed faces nothing has loaded that `shapes` or the traced `letters` are found in, as
/// `how` compares them, loaded into `db`. No file is read when none of them is to be looked for.
fn search_sought(db: &FontDb, shapes: &[Sought], mut letters: Letters, how: &Search) -> Result<Installed> {
    // A shape without a glyph's key matches no face: the search does not wait for it.
    let shapes: Vec<Sought> = shapes.iter().copied().filter(|s| starts(s, how.tolerance)).collect();
    if shapes.is_empty() && letters.is_empty() {
        return Ok(Installed::default());
    }
    letters.allow(how.limits.letters);
    let mut outsides = Outsides::new(db, &shapes, *how);
    let mut out = search_files(db, &shapes, &mut letters, how, &mut outsides)?;
    let unlisted = outsides.load(&mut out)?;
    letters.load(db, &mut out, how.limits.faces, how.listed)?;
    out.count_unlisted_outsides(unlisted);
    Ok(out)
}

/// The faces wanted from each installed file a search limited to `script` reads, the smallest file
/// first ([`unloaded`]).
fn files_to_read(db: &FontDb, script: Option<Script>) -> Result<Vec<File>> {
    let mut files: Vec<File> = vec![];
    let mut at: std::collections::HashMap<std::path::PathBuf, usize> = std::collections::HashMap::new();
    for f in unloaded(db, script)? {
        match at.get(&f.path).and_then(|i| files.get_mut(*i)) {
            Some(file) => file.2.push(f),
            None => {
                at.insert(f.path.clone(), files.len());
                files.push((f.path.clone(), f.len, vec![f]));
            }
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    Ok(files)
}

/// Read the files of [`search_sought`] one at a time and load faces that match `shapes`.
/// Compare faces with `letters` within the search limits and keep those that match, and in `outsides` those of a list
/// that match a stroked shape by the outside of a glyph.
fn search_files(db: &FontDb, shapes: &[Sought], letters: &mut Letters, how: &Search, outsides: &mut Outsides) -> Result<Installed> {
    let Search { beside, tolerance, every, limits, listed } = *how;
    let mut out = Installed::default();
    let (keys, near) = keys_of(shapes, tolerance);
    let (keys, near) = (&keys, near.as_slice());
    // The indexes of the faces found, which the glyphs of a split shape may be spread over.
    let mut found: Vec<RetypeIndex> = vec![];
    // The faces read, not loaded, that hold glyphs of the shapes without completing one, with their
    // indexes: a later face may complete a split shape with them. The latest [`MAX_FACES`].
    let mut partial: Vec<(Arc<FontFace>, RetypeIndex)> = vec![];
    let files = files_to_read(db, limits.script)?;
    // The shapes found: with `every`, by a glyph of a face listed alone, and else by the outside of one too.
    let mut matched = vec![false; shapes.len()];
    // Is there no shape left to compare a face with, the traced letters aside?
    let done = |matched: &[bool]| matched.is_empty() || (!every && matched.iter().all(|m| *m));
    // Is a split shape not found yet: only then are faces kept in `partial`.
    let open = |matched: &[bool]| shapes.iter().zip(matched).any(|(s, m)| !*m && !s.groups.is_empty());
    let (mut bytes_left, mut glyphs_left) = (limits.read, limits.glyphs);
    let total = files.len() as u64;
    for (i, (_, len, styles)) in files.iter().enumerate() {
        vectorcraft_doc::cancel::check()?;
        vectorcraft_doc::cancel::progress(i as u64, total, "Retype: reading installed fonts");
        // A file too long for what is left, or read when no glyph is left to draw or only letters
        // that have no comparison left are to be found, is not read.
        if *len > limits.file || *len > bytes_left || glyphs_left == 0 || (done(&matched) && letters.spent()) {
            out.skipped += styles.len();
            continue;
        }
        // A file that grew since the scan is read only within what is left.
        let file = db.read_unloaded_faces(styles, limits.file.min(bytes_left));
        // The bytes read, those of a file that grew past the limits too.
        bytes_left = bytes_left.saturating_sub(file.bytes);
        if file.too_long {
            out.skipped += styles.len();
            continue;
        }
        let wanted = |f: &FontFace| styles.iter().any(|s| f.family.eq_ignore_ascii_case(&s.family) && f.style.eq_ignore_ascii_case(&s.style));
        let mut faces: Vec<Arc<FontFace>> = file.faces.into_iter().filter(|f| wanted(f)).collect();
        // The file's faces of other scripts are neither compared nor counted.
        let of_file = faces.len();
        faces.retain(|f| limits.script.is_none_or(|s| s.compares(f)));
        let rest = styles.len().saturating_sub(of_file - faces.len());
        'face: for (j, face) in faces.iter().enumerate() {
            if out.faces.len() >= limits.faces {
                // The faces not compared past the cap: the rest of this file's and the later files'.
                out.skipped += rest.saturating_sub(j) + files.iter().skip(i + 1).map(|f| f.2.len()).sum::<usize>();
                return Ok(out);
            }
            let n = encoded_glyphs_in(face, limits.script);
            let with_shapes = !done(&matched);
            if n > glyphs_left || (!with_shapes && letters.spent()) {
                out.skipped += 1;
                continue;
            }
            glyphs_left -= n;
            out.read += 1;
            // Its glyphs are drawn once more to compare with the letters, after the shapes: when the
            // glyphs or comparisons left are too few, the shapes alone are compared.
            let again = if with_shapes { n } else { 0 };
            let mut complete = letters.is_empty();
            if again <= glyphs_left && !letters.spent() {
                glyphs_left -= again;
                complete = letters.compare(db, face, file.bytes, limits.script);
            }
            if !with_shapes {
                out.skipped += usize::from(!complete);
                continue;
            }
            // The stroked shapes that no glyph matches yet may be the outside of one of its glyphs.
            outsides.compare(face, file.bytes, complete, &mut matched, &mut out)?;
            if done(&matched) && letters.is_empty() {
                return Ok(out);
            }
            let index = RetypeIndex::build_unloaded_near(db, face.clone(), keys, near, limits.script).with_near_work(super::near_work());
            if index.is_empty() {
                continue;
            }
            // With `every`, a face fits a shape it matches on its own; otherwise a shape not found
            // yet that it completes with the loaded faces of `beside`, the faces found before it and
            // the faces read before it that hold some of its glyphs (`partial`).
            let parts: Vec<&RetypeIndex> = partial.iter().map(|(_, ix)| ix).collect();
            let parts_with = |extra: &[&RetypeIndex], ix: &RetypeIndex, k: usize| -> Vec<Vec<super::GlyphMatch>> {
                let Some(s) = shapes.get(k) else { return vec![] };
                if every {
                    return super::shape_parts(s.path, s.groups, s.fill, s.once, &[ix], tolerance);
                }
                if matched.get(k).copied().unwrap_or(true) {
                    return vec![];
                }
                // A shape matched whole only takes one glyph: the faces read before it do not hold it.
                let extra = if s.groups.is_empty() { &[] } else { extra };
                let with: Vec<&RetypeIndex> = beside.iter().copied().chain(&found).chain(extra.iter().copied()).chain(std::iter::once(ix)).collect();
                super::shape_parts(s.path, s.groups, s.fill, s.once, &with, tolerance)
            };
            let fit_with = |extra: &[&RetypeIndex], ix: &RetypeIndex, k: usize| !parts_with(extra, ix, k).is_empty();
            let fit = |ix: &RetypeIndex, k: usize| fit_with(&parts, ix, k);
            let spent = |extra: &[&RetypeIndex], ix: &RetypeIndex| {
                !near.is_empty() && beside.iter().chain(extra).copied().chain(&found).chain(std::iter::once(ix)).any(super::is_spent)
            };
            // Each shape it fits, with the glyphs it matches: one pass, as near matching spends an
            // index's budget.
            let first: Vec<(usize, Vec<Vec<super::GlyphMatch>>)> =
                (0..shapes.len()).map(|k| (k, parts_with(&parts, &index, k))).filter(|(_, p)| !p.is_empty()).collect();
            out.spent |= spent(&parts, &index);
            let fits: Vec<usize> = first.iter().map(|(k, _)| *k).collect();
            if fits.is_empty() {
                // The face holds glyphs of a shape without completing one: a later face may, while
                // a split shape is not found. The latest are kept: the oldest goes when the cap is
                // reached.
                if !every && open(&matched) {
                    keep_partial(&mut partial, face.clone(), index);
                }
                continue;
            }
            // A face whose file was written again since the read is not found: the next search reads the file anew.
            // It loads with the faces it completes shapes with, once they are known.
            let Some(loaded) = db.read_face_as_loaded(face) else { continue };
            let same = loaded.id() == face.id();
            let (mut fits, index) = still_fit(db, face, &loaded, index, keys, near, limits.script, fits, &fit);
            out.spent |= spent(&parts, &index);
            if fits.is_empty() {
                continue;
            }
            // The faces read before whose glyphs the shapes it fits use, loaded with it: those
            // that leave room under the cap, or else only the shapes it fits without them. A face
            // loaded in place of the one read is matched again for them.
            let mut matches = if same { first } else { fits.iter().map(|&k| (k, parts_with(&parts, &index, k))).collect() };
            out.spent |= spent(&parts, &index);
            let held: Vec<&Arc<FontFace>> = index.faces().iter().chain(found.iter().flat_map(|ix| ix.faces())).chain(&out.faces).collect();
            let (loaded_companions, with_loaded) = loop {
                let (mut used, mut with_loaded) = companions(matches.iter().flat_map(|(_, parts)| parts).map(Vec::as_slice), &held, beside, &partial);
                if out.faces.len() + used.len() + with_loaded.len() >= limits.faces {
                    let alone: Vec<&RetypeIndex> = found.iter().chain(std::iter::once(&index)).collect();
                    fits.retain(|k| shapes.get(*k).is_some_and(|s| found_in(&alone, s, tolerance)));
                    if fits.is_empty() {
                        continue 'face;
                    }
                    (used, with_loaded) = (vec![], vec![]);
                }
                let stale_ids = match load_companions(db, &loaded, face, &used, &mut partial) {
                    Ok(loaded_companions) => break (loaded_companions, with_loaded),
                    // The face itself was written again, or another of its names loaded meanwhile: it
                    // is not found.
                    Err(Stale::Face) => continue 'face,
                    Err(Stale::Companions(stale_ids)) => stale_ids,
                };
                let remaining: Vec<&RetypeIndex> = partial.iter().map(|(_, ix)| ix).collect();
                drop_stale(&mut matches, &stale_ids, &|k| parts_with(&remaining, &index, k));
                out.spent |= spent(&remaining, &index);
                if matches.is_empty() {
                    // A later face can complete a split shape with the current face, kept as a face
                    // that completes no shape is kept above. A loaded face that stood in for the face
                    // read is not kept: a later batch would not check the file the search read.
                    if same && !every && open(&matched) {
                        keep_partial(&mut partial, loaded, index);
                    }
                    continue 'face;
                }
                fits.clear();
                fits.extend(matches.iter().map(|(k, _)| *k));
            };
            let mut promoted: Vec<Arc<FontFace>> = vec![];
            for (at, loaded) in loaded_companions {
                let (_, ix) = partial.remove(at);
                promoted.insert(0, loaded);
                found.push(ix);
            }
            // The faces it completes shapes with, once the match holds.
            out.faces.extend(with_loaded);
            let id = loaded.id();
            for loaded in promoted.into_iter().chain([loaded]) {
                keep_found(db, &mut out.faces, loaded, listed);
            }
            found.push(index);
            outsides.found(&fits, id, &mut matched, &out.faces);
            // The traced letters take the best of all the faces, so with them the others are read.
            if done(&matched) && letters.is_empty() {
                return Ok(out);
            }
            // With every split shape found, the faces kept for them are dropped.
            if !open(&matched) {
                partial.clear();
            }
        }
        // The cap reached with the file's last face: the later files are not compared.
        if out.faces.len() >= limits.faces {
            out.skipped += files.iter().skip(i + 1).map(|f| f.2.len()).sum::<usize>();
            return Ok(out);
        }
    }
    Ok(out)
}

/// `face` and its index kept in `partial` for a later face to complete a split shape with: the
/// latest [`MAX_FACES`] are kept, and the oldest goes when the cap is reached.
fn keep_partial(partial: &mut Vec<(Arc<FontFace>, RetypeIndex)>, face: Arc<FontFace>, index: RetypeIndex) {
    #[cfg(test)]
    KEPT_PARTIAL.with(|n| n.set(n.get() + 1));
    #[cfg(test)]
    ON_KEEP_PARTIAL.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook(&face);
        }
    });
    if partial.len() >= MAX_FACES {
        partial.remove(0);
    }
    partial.push((face, index));
}

/// Why [`load_companions`] loaded nothing.
enum Stale {
    /// The face that completes the shapes was written again since it was read, or another face of
    /// its family, style and version loaded in the meantime.
    Face,
    /// These companions (ids of faces read) were, and they are removed from `partial`.
    Companions(Vec<u32>),
}

/// Load `face` and the companions at the indices in `used` together. `read` is the original
/// installed face that [`FontDb::read_face_as_loaded`] resolved to `face`. The batch checks the
/// files of `face`, `read`, and the companions for changes. If a file changed or a different face
/// with the same family, style and version was loaded in the meantime, the batch loads nothing.
/// If the batch succeeds, return the companions and their indices in `partial`, highest first.
/// If it fails, remove any stale companions from `partial` and report the stale completing face
/// or the IDs of the stale companions.
fn load_companions(
    db: &FontDb,
    face: &Arc<FontFace>,
    read: &Arc<FontFace>,
    used: &[usize],
    partial: &mut Vec<(Arc<FontFace>, RetypeIndex)>,
) -> std::result::Result<Vec<(usize, Arc<FontFace>)>, Stale> {
    // The places, the last first, so each removal from `partial` leaves the places before it.
    let places: Vec<usize> = used.iter().rev().copied().filter(|&at| at < partial.len()).collect();
    let as_read: Vec<Option<Arc<FontFace>>> =
        places.iter().map(|&at| partial.get(at).and_then(|(read, _)| db.read_face_as_loaded(read).filter(|f| Arc::ptr_eq(f, read)))).collect();
    let mut stale: Vec<usize> = as_read.iter().enumerate().filter(|(_, f)| f.is_none()).map(|(i, _)| i + 1).collect();
    let companions: Vec<(usize, Arc<FontFace>)> = places.iter().copied().zip(as_read).filter_map(|(at, f)| Some((at, f?))).collect();
    if stale.is_empty() {
        let faces: Vec<Arc<FontFace>> = std::iter::once(face.clone()).chain(companions.iter().map(|(_, f)| f.clone())).collect();
        let read: Vec<Arc<FontFace>> = std::iter::once(read.clone()).chain(faces.iter().skip(1).cloned()).collect();
        match load(db, &faces, &read) {
            Ok(()) => return Ok(companions),
            Err(places) => stale = places,
        }
    }
    let changed: Vec<usize> = places.iter().enumerate().filter(|(i, _)| stale.contains(&(i + 1))).map(|(_, &at)| at).collect();
    let ids: Vec<u32> = changed.into_iter().map(|at| partial.remove(at).0.id()).collect();
    if stale.contains(&0) || ids.is_empty() { Err(Stale::Face) } else { Err(Stale::Companions(ids)) }
}

/// `matches` (each shape's place and the candidates of its parts) without the candidates in the
/// faces of `stale`: a shape that has a part left with none is matched again with `rematch`, and
/// leaves `matches` when that matches nothing.
fn drop_stale(matches: &mut Vec<(usize, Vec<Vec<super::GlyphMatch>>)>, stale: &[u32], rematch: &dyn Fn(usize) -> Vec<Vec<super::GlyphMatch>>) {
    matches.retain_mut(|(k, parts)| {
        for part in parts.iter_mut() {
            part.retain(|m| !stale.contains(&m.face.id()));
        }
        if parts.iter().any(Vec::is_empty) {
            *parts = rematch(*k);
        }
        !parts.is_empty()
    });
}

#[cfg(test)]
thread_local! {
    /// How many times a search on this thread kept a face it read in `partial`.
    static KEPT_PARTIAL: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Called by a search on this thread with each face it read, just before loading it.
    static BEFORE_LOAD: std::cell::RefCell<Option<BeforeLoad>> = const { std::cell::RefCell::new(None) };
    /// Called by a search on this thread with each face it read that it keeps in `partial`.
    static ON_KEEP_PARTIAL: std::cell::RefCell<Option<BeforeLoad>> = const { std::cell::RefCell::new(None) };
}

/// [`BEFORE_LOAD`]'s and [`ON_KEEP_PARTIAL`]'s hook.
#[cfg(test)]
type BeforeLoad = Box<dyn Fn(&Arc<FontFace>)>;

/// For each of `parts` (each part's candidates) that none of the faces of `held` has a glyph of,
/// one face that does: a loaded face of `beside` (the command compares it with the face found),
/// or else a face of `partial`, read before. The places in `partial` of those, in order, and the
/// loaded faces.
fn companions<'a>(
    parts: impl IntoIterator<Item = &'a [super::GlyphMatch]>,
    held: &[&Arc<FontFace>],
    beside: &[&RetypeIndex],
    partial: &[(Arc<FontFace>, RetypeIndex)],
) -> (Vec<usize>, Vec<Arc<FontFace>>) {
    let (mut used, mut loaded) = (BTreeSet::new(), Vec::<Arc<FontFace>>::new());
    for part in parts {
        let has = |f: &Arc<FontFace>| part.iter().any(|m| m.face.id() == f.id());
        let chosen = used.iter().filter_map(|at: &usize| partial.get(*at).map(|(f, _)| f));
        if held.iter().copied().chain(&loaded).chain(chosen).any(has) {
            continue;
        }
        let of_beside = part.iter().find(|m| beside.iter().any(|ix| ix.faces().iter().any(|f| f.id() == m.face.id())));
        if let Some(m) = of_beside {
            loaded.push(m.face.clone());
        } else if let Some(at) = part.iter().find_map(|m| partial.iter().position(|(f, _)| Arc::ptr_eq(f, &m.face))) {
            used.insert(at);
        }
    }
    (used.into_iter().collect(), loaded)
}

/// The faces searches loaded from installed files, by database ([`FontDb::id`]) and face id, the
/// latest first: at most [`MAX_FACES`].
static FOUND: std::sync::Mutex<Vec<(u64, u32)>> = std::sync::Mutex::new(Vec::new());

/// Keep `face`, which a search loaded into `db`, among [`found`]'s faces.
fn remember(db: &FontDb, face: &FontFace) {
    let mut kept = FOUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let at = (db.id(), face.id());
    kept.retain(|k| *k != at);
    kept.insert(0, at);
    kept.truncate(MAX_FACES);
}

/// The faces of `db` that searches of the installed fonts found and loaded, the latest first. A
/// later Retype compares them ahead of the other loaded faces.
pub(super) fn found(db: &FontDb) -> Vec<Arc<FontFace>> {
    let kept = FOUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    kept.into_iter().filter(|(d, _)| *d == db.id()).filter_map(|(_, id)| db.face_by_id(id)).collect()
}

/// Of `fits` (the shapes `index`, the index of `read`, fits as `fit` tells), those that `loaded`,
/// the face loading `read` gave, fits too, with the index they fit in: all of them and `index`
/// when it is `read` itself. Another face of the same family, style and version, loaded from
/// another file, may have other glyphs; it is indexed by `keys` and `near`, in `script`, and fits
/// none when a search limited to `script` does not compare it ([`Script::compares`]).
#[allow(clippy::too_many_arguments)]
fn still_fit(
    db: &FontDb,
    read: &FontFace,
    loaded: &Arc<FontFace>,
    index: RetypeIndex,
    keys: &BTreeSet<u64>,
    near: &[NearKey],
    script: Option<Script>,
    fits: Vec<usize>,
    fit: &dyn Fn(&RetypeIndex, usize) -> bool,
) -> (Vec<usize>, RetypeIndex) {
    if loaded.id() == read.id() {
        return (fits, index);
    }
    if script.is_some_and(|s| !s.compares(loaded)) {
        return (vec![], index);
    }
    let index = RetypeIndex::build_near_in(db, [loaded.clone()], keys, near, script);
    let fits = fits.into_iter().filter(|k| fit(&index, *k)).collect();
    (fits, index)
}

/// The stroked shapes of a search compared with the outsides of the glyphs of the faces it reads. For a list
/// ([`Search::every`]) the faces that fit are held within a byte budget until the files are read. A face takes a
/// place in the list for an outside only when no face the list takes has the shape itself as a glyph.
struct Outsides<'a> {
    db: &'a FontDb,
    shapes: &'a [Sought<'a>],
    how: Search<'a>,
    by_face: ByFace,
    held: Vec<Held>,
    max_bytes: u64,
}

/// A face read that has some of the shapes as the outsides of its glyphs.
struct Held {
    id: u32,
    /// None when the byte budget or the [`MAX_FACES`] held for each of these shapes leaves no room. The face
    /// counts as skipped if any of its shapes stays open and the list leaves it out.
    face: Option<Arc<FontFace>>,
    /// The bytes of its file.
    bytes: u64,
    /// The numbers of those shapes, in order.
    fits: Vec<usize>,
    /// Whether it counts in [`Installed::skipped`] already.
    skipped: bool,
}

/// Marks the shapes `fits`, by number, as matched.
fn mark(matched: &mut [bool], fits: &[usize]) {
    for k in fits {
        if let Some(m) = matched.get_mut(*k) {
            *m = true;
        }
    }
}

impl<'a> Outsides<'a> {
    fn new(db: &'a FontDb, shapes: &'a [Sought<'a>], how: Search<'a>) -> Self {
        Self { db, shapes, how, by_face: ByFace::new(shapes), held: vec![], max_bytes: KEPT_BYTES }
    }

    /// Checks for space for `face` among the faces held for at least one of its shapes. Faces from one file
    /// share its bytes. The first face with data fits regardless of its size.
    fn has_room(&self, face: &FontFace, bytes: u64, fits: &[usize]) -> bool {
        let holds = |held: &Held, k: &usize| held.face.is_some() && held.fits.binary_search(k).is_ok();
        if !fits.iter().any(|k| self.held.iter().filter(|held| holds(held, k)).count() < MAX_FACES) {
            return false;
        }
        let mut with_data = self.held.iter().filter_map(|held| Some((held.face.as_ref()?.path(), held.bytes))).peekable();
        if with_data.peek().is_none() {
            return true;
        }
        let mut paths = HashSet::new();
        let held_bytes =
            with_data.filter(|(path, _)| path.is_none_or(|path| paths.insert(path))).fold(0u64, |total, (_, bytes)| total.saturating_add(bytes));
        let more = if face.path().is_some_and(|path| paths.contains(path)) { 0 } else { bytes };
        held_bytes.saturating_add(more) <= self.max_bytes
    }

    /// Compares the shapes that are not `matched` with `face`, from a file of `bytes` bytes. The face counts
    /// as skipped unless every glyph and, as `letters_compared` tells, every letter is compared. For a list,
    /// a matching face is held with its data when there is room. For conversion, it is loaded and added to
    /// the faces of `out`, and the shapes it fits are matched.
    fn compare(&mut self, face: &Arc<FontFace>, bytes: u64, letters_compared: bool, matched: &mut [bool], out: &mut Installed) -> Result<()> {
        let is_open = |k: usize| !matched.get(k).copied().unwrap_or(true);
        let (fits, complete) = self.by_face.fits(self.db, face, self.shapes, self.how.limits.script, is_open)?;
        out.outsides_left.extend((!complete).then(|| face.id()));
        let skipped = !(letters_compared && complete);
        out.skipped += usize::from(skipped);
        if fits.is_empty() {
            return Ok(());
        }
        if self.how.every {
            let room = self.has_room(face, bytes, &fits);
            self.held.push(Held { id: face.id(), face: room.then(|| face.clone()), bytes, fits, skipped });
        } else if let Some(loaded) = load_alone(self.db, face) {
            keep_found(self.db, &mut out.faces, loaded, self.how.listed);
            mark(matched, &fits);
        }
        Ok(())
    }

    /// Marks the shapes `fits` as matched by the glyphs of the face `id`. In a list they are then no outsides, unless
    /// the list turns the face down. The listed face and held faces with no remaining shapes release their data.
    fn found(&mut self, fits: &[usize], id: u32, matched: &mut [bool], faces: &[Arc<FontFace>]) {
        if self.how.every && !faces.iter().any(|f| f.id() == id) {
            return;
        }
        mark(matched, fits);
        self.held.retain_mut(|held| {
            held.fits.retain(|k| !matched.get(*k).copied().unwrap_or(true));
            held.id != id && !held.fits.is_empty()
        });
    }

    /// Loads the faces held while the limit leaves room. Returns the IDs left out by a limit that do not yet
    /// count as skipped.
    fn load(self, out: &mut Installed) -> Result<Vec<u32>> {
        vectorcraft_doc::cancel::check()?;
        let mut unlisted = vec![];
        for held in self.held {
            if out.faces.iter().any(|f| f.id() == held.id) {
                continue;
            }
            match held.face.filter(|_| out.faces.len() < self.how.limits.faces) {
                Some(face) => {
                    if let Some(loaded) = load_alone(self.db, &face) {
                        keep_found(self.db, &mut out.faces, loaded, self.how.listed);
                    }
                }
                None if !held.skipped => unlisted.push(held.id),
                None => {}
            }
        }
        Ok(unlisted)
    }
}

/// Searches for list matches with a custom limit on the bytes held for outside matches.
#[cfg(test)]
pub(super) fn search_outsides_within(db: &FontDb, shapes: &[Sought], letters: &[&BezPath], max_bytes: u64) -> Result<Installed> {
    let how = Search { beside: &[], tolerance: 0.0, every: true, limits: LIMITS, listed: &|_| true };
    let mut outsides = Outsides::new(db, shapes, how);
    outsides.max_bytes = max_bytes;
    let mut letters = listed_letters(letters);
    letters.allow(how.limits.letters);
    let mut out = search_files(db, shapes, &mut letters, &how, &mut outsides)?;
    let unlisted = outsides.load(&mut out)?;
    letters.load(db, &mut out, how.limits.faces, how.listed)?;
    out.count_unlisted_outsides(unlisted);
    Ok(out)
}

/// Adds `loaded`, a face a search found, to its `faces` once. One that `listed` turns down (another version
/// shadows it) is not compared ahead of others.
fn keep_found(db: &FontDb, faces: &mut Vec<Arc<FontFace>>, loaded: Arc<FontFace>, listed: &dyn Fn(&FontFace) -> bool) {
    if listed(&loaded) {
        remember(db, &loaded);
        if !faces.iter().any(|f| f.id() == loaded.id()) {
            faces.push(loaded);
        }
    }
}

/// Loads `face` as a search read it. None when its file was written again since, or when another face of its
/// family, style and version loaded in the meantime, which may have other glyphs.
fn load_alone(db: &FontDb, face: &Arc<FontFace>) -> Option<Arc<FontFace>> {
    let loaded = db.read_face_as_loaded(face).filter(|loaded| loaded.id() == face.id())?;
    let alone = std::slice::from_ref(face);
    load(db, alone, alone).is_ok().then_some(loaded)
}

/// Load `faces` together using `read` for the original file checks in [`FontDb::load_faces_as_read`].
fn load(db: &FontDb, faces: &[Arc<FontFace>], read: &[Arc<FontFace>]) -> std::result::Result<(), Vec<usize>> {
    #[cfg(test)]
    BEFORE_LOAD.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            for face in faces {
                hook(face);
            }
        }
    });
    db.load_faces_as_read(faces, read)
}

/// A command's tracing, font search and letter reading made away from it, so the app can run them off
/// the UI thread with a Cancel. [`RetypeRun::prepare`] takes the selected shapes and the document from
/// the session, checking the params as the command checks them; [`RetypeSearch::run`] picks the loaded
/// faces to compare, compares them and searches the installed fonts on any thread, loading the
/// faces that match, then matches the shapes and reads the letters that touch or are united as the
/// command does; and [`RetypeFound::hand_in`] gives what it found to the command, which then runs with
/// [`RetypeRun::params`] and uses those matches.
pub struct RetypeRun {
    params: Value,
    /// The document ([`crate::DocState::uid`]), its content and the selection the search is for.
    doc: u64,
    content: Arc<Document>,
    selection: Vec<NodeId>,
    search: Arc<RetypeSearch>,
}

/// What a command matches in its selection, by its params. `type.retypeFonts` and `type.retypeScan`
/// match the same.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Ask {
    Type(super::Asked),
    Fonts {
        /// The only part of the document compared, for `type.retypeScan`'s `area`.
        area: Option<Rect>,
    },
}

impl Ask {
    /// The tolerance the letters traced from images are matched at.
    fn letter_tolerance(&self) -> f64 {
        match self {
            Ask::Type(asked) => asked.tolerances().1,
            Ask::Fonts { .. } => super::image::DEFAULT_TOLERANCE,
        }
    }

    /// The only part of the document whose shapes count, when one is given.
    fn area(&self) -> Option<Rect> {
        match self {
            Ask::Type(_) => None,
            Ask::Fonts { area } => *area,
        }
    }

    /// Whether `other` traces the same letters in the same selection and matches them at the same tolerance.
    fn same_letters(&self, other: &Ask) -> bool {
        let same_trace = match (self, other) {
            (Ask::Type(a), Ask::Type(b)) => a.threshold == b.threshold,
            (Ask::Fonts { area: a }, Ask::Fonts { area: b }) => a == b,
            _ => false,
        };
        same_trace && self.letter_tolerance() == other.letter_tolerance()
    }
}

/// The snapshot a search traces, matches and reads.
#[derive(Clone)]
struct Work {
    content: Arc<Document>,
    roots: Vec<NodeId>,
    ask: Ask,
    /// Selected images are traced.
    images: bool,
    /// The installed fonts are searched.
    installed: bool,
}

/// The shapes and traced letters, whether a limit left some out, and the images that are not read.
type Pieces = (Vec<super::Piece>, bool, Vec<NodeId>);

impl Work {
    /// The shapes and traced letters the command matches.
    fn pieces(&self) -> Result<Pieces> {
        match &self.ask {
            Ask::Type(asked) => super::retype_pieces(&self.content, &self.roots, Some(asked.threshold)),
            Ask::Fonts { area } => {
                let (pieces, truncated) = super::fonts::listed_pieces(&self.content, &self.roots, *area)?;
                Ok((pieces, truncated, vec![]))
            }
        }
    }

    /// Matches and reads `pieces` as the command does with the fonts `found`.
    fn matches(&self, db: &FontDb, pieces: Pieces, script: Option<Script>, found: Installed) -> Result<Matches> {
        let (d, found) = (&self.content, Some(found));
        Ok(match &self.ask {
            Ask::Type(asked) => Matches::Type(Box::new(super::retyped(db, d, pieces, asked, found, self.installed)?)),
            Ask::Fonts { area } => {
                let (pieces, truncated, _) = pieces;
                Matches::Fonts(Box::new(super::fonts::rank_pieces(db, d, (pieces, truncated), script, self.installed, found, *area)?))
            }
        })
    }

    /// [`Self::matches`] with the snapshot and the fonts they belong to. `scans`: [`installed_scans`]
    /// before the search that gave `found`.
    fn read(self, db: &FontDb, pieces: Pieces, script: Option<Script>, (found, scans): (Installed, Option<u64>)) -> Result<Read> {
        // The search's own progress is over, and how many parts there are to read is not known.
        vectorcraft_doc::cancel::progress(0, 0, "Retype: matching shapes");
        let mut fonts = available(db);
        let mut matches = self.matches(db, pieces.clone(), script, found.clone())?;
        // Matching can load more fonts of the families it compares. The shapes are then matched once
        // more, with those fonts too.
        let now = available(db);
        if now != fonts {
            fonts = now;
            matches = self.matches(db, pieces, script, found)?;
        }
        Ok(Read { fonts, scans, matches, work: self })
    }
}

/// What a [`RetypeRun`] traces, compares, searches and reads, without the session: it can be sent
/// to another thread ([`RetypeRun::search`]).
pub struct RetypeSearch {
    /// What the command matches; tests that search for given shapes have none.
    work: Option<Work>,
    command: &'static str,
    /// The document it is for ([`crate::DocState::uid`]).
    doc: u64,
    /// The shapes for font lists without traced images and for tests without work.
    shapes: Vec<Shape>,
    /// The loaded faces compared first.
    faces: Faces,
    /// `type.retype`'s tolerance for outlined shapes (0 for `type.retypeFonts`).
    tolerance: f64,
    /// `type.retypeFonts`'s and `type.retypeScan`'s script (none for `type.retype`).
    script: Option<Script>,
}

/// The loaded faces a [`RetypeSearch`] compares first.
enum Faces {
    /// These faces.
    #[cfg(test)]
    Given(Vec<Arc<FontFace>>),
    /// Those the command picks in `doc`: with `fonts` (`type.retype`'s `fonts` param), the faces of
    /// those families and of the document's live type ([`super::candidate_faces`]), and without, the
    /// faces `type.retypeFonts` lists ([`super::fonts::listed_faces`]). They are picked on the
    /// search's thread, since a family not loaded yet is read from its files.
    Of { doc: Arc<Document>, fonts: Option<Vec<String>> },
}

impl Faces {
    /// The faces, for `type.retypeFonts` those of `script` alone when one is given.
    fn get(&self, db: &FontDb, script: Option<Script>) -> Vec<Arc<FontFace>> {
        match self {
            #[cfg(test)]
            Faces::Given(faces) => faces.clone(),
            Faces::Of { doc, fonts: Some(fonts) } => super::candidate_faces(db, doc, fonts, script),
            Faces::Of { doc, fonts: None } => super::fonts::listed_faces(db, doc, script),
        }
    }

    /// The composite fonts of the document the faces are picked in, which hide installed fonts.
    fn composite_fonts(&self) -> &[vectorcraft_doc::CompositeFont] {
        match self {
            #[cfg(test)]
            Faces::Given(_) => &[],
            Faces::Of { doc, .. } => &doc.composite_fonts,
        }
    }
}

/// A shape a [`RetypeSearch`] compares, as `type.retype` matches it ([`super::shape_parts`]): its
/// path, its contour groups when it may hold several glyphs, its fill rule when it has a visible
/// fill (`Some(nonzero)`), whether it paints its overlaps once ([`super::paints_once`]), and whether it
/// has a stroke ([`outside::is_stroked`]).
struct Shape {
    path: BezPath,
    groups: Vec<BezPath>,
    fill: Option<bool>,
    once: bool,
    stroked: bool,
}

impl Shape {
    /// `path`, matched whole, with no paint check and no stroke.
    fn whole(path: BezPath) -> Self {
        Shape { path, groups: vec![], fill: None, once: true, stroked: false }
    }

    fn sought(&self) -> Sought<'_> {
        Sought { path: &self.path, groups: &self.groups, fill: self.fill, once: self.once, stroked: self.stroked }
    }
}

/// What a command matched and read in its selection.
pub(super) enum Matches {
    /// For `type.retype`.
    Type(Box<super::Retyped>),
    /// For `type.retypeFonts` and `type.retypeScan`.
    Fonts(Box<super::fonts::RankedPieces>),
}

/// The matches a search made, the snapshot they belong to, and the fonts they were matched with
/// ([`available`]).
struct Read {
    work: Work,
    fonts: (u64, u64),
    /// [`installed_scans`] before the installed fonts were searched, none when they were not.
    scans: Option<u64>,
    matches: Matches,
}

/// The matches and letters read, the matching fonts, and the installed-font search counts for one command.
pub struct RetypeFound {
    read: Option<Read>,
    /// The command the search was made for ([`RetypeSearch`]'s).
    command: &'static str,
    doc: u64,
    /// The script the search was limited to ([`RetypeSearch`]'s).
    script: Option<Script>,
    installed: Installed,
}

impl RetypeFound {
    /// Hands the result to the next `type.retype`, `type.retypeFonts` or `type.retypeScan`.
    /// The caller checks [`Self::fonts_current`] first. When the content, selection and params match
    /// the search, the command uses its matches and letters directly. With other inputs in the same
    /// document and script, the command compares the faces from the search, unless the search traced images
    /// and the command traces or matches their letters another way. A command in another
    /// document, for another script or with another `installed` discards the result and runs its own search,
    /// and so do `type.retype` with what a search for the other two found, and those with what a search
    /// for `type.retype` found.
    pub fn hand_in(self, s: &mut Session) {
        s.retype_hand_off = Some(self);
    }

    /// Drop what was handed in and no command took, as when the command failed before it took
    /// it: a later command searches for itself.
    pub fn drop_handed(s: &mut Session) {
        s.retype_hand_off = None;
    }

    /// Checks whether the available fonts still match those the search uses, and whether the installed
    /// fonts were not cataloged again since it began. The caller checks this before [`Self::hand_in`]
    /// and runs the search again if the fonts change.
    pub fn fonts_current(&self) -> bool {
        self.fonts_current_in(FontDb::global())
    }

    /// [`Self::fonts_current`] with the fonts of `db`.
    fn fonts_current_in(&self, db: &FontDb) -> bool {
        self.read.as_ref().is_none_or(|read| read.fonts == available(db) && read.scans.is_none_or(|scans| scans == installed_scans(db)))
    }

    /// What it read, as the commands report it.
    pub fn json(&self) -> Value {
        self.installed.json()
    }
}

/// Which fonts are available in `db`: its [`FontDb::id`] and [`FontDb::generation`].
fn available(db: &FontDb) -> (u64, u64) {
    (db.id(), db.generation())
}

/// How many times the installed fonts of `db` have been cataloged. The first time counts from the start,
/// since a search that reads the installed fonts waits for it. Loading a font does not change the count.
fn installed_scans(db: &FontDb) -> u64 {
    db.catalog().completed_scans().max(1)
}

/// What a search limited to `script` (none for every one) found for the active document of `s`,
/// handed in for `command` ([`RetypeFound`]). A search for another script read other fonts, and
/// `type.retype` searches only for the letters no loaded font matches, at its own tolerance, while the
/// commands that list fonts search for all of them: such a result is not used. Nor is one with a font that a
/// composite font of the document hides, which the document did not have at the search. It is taken whatever
/// it was made for, so it is used once.
pub(super) fn handed(s: &mut Session, command: &str, script: Option<Script>) -> Option<Installed> {
    let found = s.retype_hand_off.take()?;
    let st = s.doc().ok()?;
    let converts = |command: &str| command == "type.retype";
    let fits = converts(found.command) == converts(command) && found.doc == st.uid && found.script == script;
    let hidden = |f: &Arc<FontFace>| hides_family(&st.doc, &f.family);
    (fits && !found.installed.faces.iter().any(hidden)).then_some(found.installed)
}

/// Whether a search can reuse the shapes of `ids`. Their enclosing layer objects are unchanged
/// ([`crate::DocState::same_objects`]), and ids for traced letters still start after the document's objects.
fn shapes_unchanged(st: &crate::DocState, content: &Arc<Document>, ids: &[NodeId]) -> bool {
    st.same_objects(content, ids) && st.doc.peek_next_id() == content.peek_next_id()
}

/// Takes the search's matches for the same document, content, selected `roots`, `ask`, `script` and
/// font database. The caller checks [`RetypeFound::fonts_current`] before handing in the result.
/// If an input differs, the command matches and reads for itself with the fonts from [`handed`]. The fits
/// for traced letters belong to one trace and tolerance, so a command with another content, selection,
/// trace or image tolerance than a search of the installed fonts that traced images discards the fonts too.
/// With another `installed` (whether to search the installed fonts), it doesn't take those fonts either.
pub(super) fn read(s: &mut Session, db: &FontDb, roots: &[NodeId], script: Option<Script>, ask: &Ask, installed: bool) -> Option<Matches> {
    let handed = s.retype_hand_off.as_mut()?;
    let (doc, searched) = (handed.doc, handed.script);
    let read = handed.read.take()?;
    if read.work.installed != installed {
        s.retype_hand_off = None;
        return None;
    }
    let st = s.doc().ok()?;
    let same_shapes = st.uid == doc && roots == read.work.roots && shapes_unchanged(st, &read.work.content, roots);
    let fits = same_shapes && script == searched && *ask == read.work.ask && read.fonts.0 == db.id();
    if !fits {
        // Without the installed fonts, a search has no fits that depend on its trace.
        if installed && read.work.images && !(same_shapes && ask.same_letters(&read.work.ask)) {
            s.retype_hand_off = None;
        }
        return None;
    }
    s.retype_hand_off = None;
    Some(read.matches)
}

/// The surviving outline pieces and their numbers.
fn outlines(pieces: &[super::Piece]) -> impl Iterator<Item = (usize, &super::Piece)> {
    pieces.iter().enumerate().filter(|(_, pc)| !pc.keeps_outline && pc.image.is_none())
}

/// The surviving outline pieces, split with the same shared budget as the command.
fn outline_shapes(pieces: &[super::Piece]) -> Vec<Shape> {
    let mut budget = super::MAX_SPLIT_TOTAL_CONTOURS;
    outlines(pieces)
        .map(|(_, pc)| Shape {
            groups: super::split_groups(&pc.path, &mut budget),
            fill: pc.filled.then_some(pc.nonzero),
            once: super::paints_once(pc.opacity, pc.blend, &pc.appearance),
            stroked: outside::is_stroked(pc),
            path: pc.path.clone(),
        })
        .collect()
}

/// Those of `faces` with a glyph, of `script` when one is given, whose outside is one of the `stroked` shapes.
fn faces_with_outsides<'a>(
    db: &FontDb,
    faces: &[Arc<FontFace>],
    stroked: impl Iterator<Item = &'a BezPath>,
    script: Option<Script>,
) -> Result<Vec<Arc<FontFace>>> {
    let shapes: Vec<Sought> = stroked.map(|path| Sought { stroked: true, ..Sought::unpainted(path, &[]) }).collect();
    let mut outsides = ByFace::among(&shapes, faces.len());
    let mut out = vec![];
    for face in faces {
        let (fits, _) = outsides.fits(db, face, &shapes, script, |_| true)?;
        if !fits.is_empty() {
            out.push(face.clone());
        }
    }
    Ok(out)
}

/// Which of the [`outlines`] of `pieces` are still to be found: those without a match in `parts` that are not the
/// outside of a glyph of `faces` either. With them, the glyphs whose outsides the others are.
fn still_open(
    db: &FontDb,
    pieces: &[super::Piece],
    parts: &[Vec<Vec<super::GlyphMatch>>],
    faces: &[Arc<FontFace>],
) -> Result<(Vec<bool>, Vec<super::GlyphMatch>)> {
    let mut open: Vec<bool> = parts.iter().map(Vec::is_empty).collect();
    let shape_of: std::collections::HashMap<usize, usize> = outlines(pieces).enumerate().map(|(k, (i, _))| (i, k)).collect();
    let is_open = |i: usize| shape_of.get(&i).and_then(|k| open.get(*k)).copied().unwrap_or(false);
    let read = outside::read(db, pieces, is_open, faces, None)?;
    let mut glyphs = vec![];
    for (i, found) in read.found {
        if let Some(open) = shape_of.get(&i).and_then(|k| open.get_mut(*k)) {
            *open = false;
        }
        glyphs.extend(found);
    }
    Ok((open, glyphs))
}

impl RetypeRun {
    /// The search `command` (`type.retype`, `type.retypeFonts` or `type.retypeScan`) with params `p` makes in the
    /// active document. None when no selected image needs tracing and every shape is plain
    /// ([`is_plain`]): the command then runs at once. With `installed` false the run matches the shapes
    /// and reads their letters in the loaded fonts alone. An error where the command fails on its params
    /// or on the selection. The faces to compare are picked when the search runs.
    pub fn prepare(s: &Session, command: &str, p: &Value) -> Result<Option<RetypeRun>> {
        let (command, ask, script) = match command {
            "type.retype" => ("type.retype", Ask::Type(super::Asked::new(p)?), None),
            "type.retypeFonts" => {
                super::fonts::count_param(p)?;
                ("type.retypeFonts", Ask::Fonts { area: None }, super::fonts::script_param(command, p)?)
            }
            "type.retypeScan" => {
                super::scan::count_param(p)?;
                let script = super::fonts::script_param(command, p)?;
                ("type.retypeScan", Ask::Fonts { area: super::scan::area_param(p)? }, script)
            }
            other => return Err(EngineError::Other(format!("`{other}` doesn't search the installed fonts"))),
        };
        // The keys the command refuses (an unknown one) fail here too, before any search.
        s.check_params(command, p)?;
        let installed = wanted(command, p)?;
        let st = s.doc()?;
        let roots = super::selected_roots(s)?;
        let images = roots.iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))));
        // Images are traced on the search thread, including when installed-font search is off.
        // With no images, a run is needed only if a shape can start a search or hold united letters.
        let shapes = if images {
            // A readable image establishes a valid selection without copying any outlines.
            // Otherwise preserve the command's selection error before starting the worker.
            if !roots.iter().any(|id| {
                st.doc.node(*id).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) && super::image_readable(&st.doc, n))
            }) {
                super::retype_pieces(&st.doc, &roots, None)?;
            }
            vec![]
        } else {
            match &ask {
                Ask::Type(_) => {
                    let (pieces, ..) = super::retype_pieces(&st.doc, &roots, None)?;
                    if pieces.iter().filter(|pc| !pc.keeps_outline && pc.image.is_none()).all(|pc| is_plain(&pc.path)) {
                        return Ok(None);
                    }
                    vec![]
                }
                Ask::Fonts { area } => {
                    let (pieces, _) = super::fonts::listed_pieces(&st.doc, &roots, *area)?;
                    if pieces.iter().all(|pc| is_plain(&pc.path)) {
                        return Ok(None);
                    }
                    // The shapes across the edge of the area take no part in the search for fonts.
                    pieces
                        .into_iter()
                        .filter(|pc| super::inks::is_centered_in(pc, *area))
                        .map(|pc| Shape { stroked: outside::is_stroked(&pc), ..Shape::whole(pc.path) })
                        .collect()
                }
            }
        };
        let (fonts, tolerance) = match &ask {
            Ask::Type(asked) => (Some(asked.fonts.clone()), asked.tolerances().0),
            Ask::Fonts { .. } => (None, 0.0),
        };
        let faces = Faces::Of { doc: st.doc.clone(), fonts };
        let work = Some(Work { content: st.doc.clone(), roots, ask, images, installed });
        Ok(Some(RetypeRun {
            params: p.clone(),
            doc: st.uid,
            content: st.doc.clone(),
            selection: st.selection.objects.clone(),
            search: Arc::new(RetypeSearch { work, command, doc: st.uid, shapes, faces, tolerance, script }),
        }))
    }

    /// Whether this run traces selected images before comparing fonts.
    pub fn traces_images(&self) -> bool {
        self.search.work.as_ref().is_some_and(|work| work.images)
    }

    /// Whether this run searches the installed fonts too.
    pub fn searches_installed(&self) -> bool {
        self.search.work.as_ref().is_some_and(|work| work.installed)
    }

    /// `type.retype`, `type.retypeFonts` or `type.retypeScan`.
    pub fn command(&self) -> &'static str {
        self.search.command
    }

    /// What it compares and searches, for another thread.
    pub fn search(&self) -> Arc<RetypeSearch> {
        self.search.clone()
    }

    /// The command's params: those it was prepared with.
    pub fn params(&self) -> &Value {
        &self.params
    }

    /// Does it still apply: is the document it was prepared in active, with the same content
    /// ([`crate::DocState::same_content`]) and the same objects selected, as they were? Type laid out
    /// again beside them is no change.
    pub fn current(&self, s: &Session) -> bool {
        s.doc().is_ok_and(|st| st.uid == self.doc && st.selection.objects == self.selection && shapes_unchanged(st, &self.content, &self.selection))
    }

    /// [`RetypeSearch::run`] with the fonts of `db`.
    #[cfg(test)]
    fn run_in(&self, db: &FontDb) -> Result<RetypeFound> {
        self.search.run_in(db)
    }
}

impl RetypeSearch {
    /// Trace selected images, compare outlined shapes and traced letters with the loaded faces, then search installed
    /// fonts as the command would, loading the faces that match → what it found ([`EngineError::Cancelled`] when a
    /// cancel stopped it). It changes no document, so it can run on any thread.
    pub fn run(&self) -> Result<RetypeFound> {
        self.run_in(FontDb::global())
    }

    /// [`RetypeSearch::run`] with the fonts of `db`.
    fn run_in(&self, db: &FontDb) -> Result<RetypeFound> {
        vectorcraft_doc::cancel::check()?;
        let Some(work) = &self.work else {
            let installed = self.search_fonts(db, None)?;
            return Ok(RetypeFound { read: None, command: self.command, doc: self.doc, script: self.script, installed });
        };
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(work.content.coord_limit());
        let pieces = work.pieces()?;
        vectorcraft_doc::cancel::check()?;
        // Fonts installed while the search runs are not in it: a scan that ends after this makes it stale.
        let scans = work.installed.then(|| installed_scans(db));
        let search_pieces = (self.command == "type.retype" || work.images).then(|| (pieces.0.as_slice(), work.ask.letter_tolerance()));
        let installed = if work.installed { self.search_fonts(db, search_pieces)? } else { Installed::default() };
        let read = work.clone().read(db, pieces, self.script, (installed.clone(), scans))?;
        // A cancel in the last part read leaves nothing to hand over.
        vectorcraft_doc::cancel::check()?;
        Ok(RetypeFound { read: Some(read), command: self.command, doc: self.doc, script: self.script, installed })
    }

    /// The loaded and installed faces that match the worker's `pieces`, with the tolerance the letters
    /// traced from images are matched at, or else the search's own shapes.
    fn search_fonts(&self, db: &FontDb, pieces: Option<(&[super::Piece], f64)>) -> Result<Installed> {
        let _fonts = db.lend_document_composite_fonts(self.faces.composite_fonts());
        let picked = self.faces.get(db, self.script);
        if self.command != "type.retype" {
            let (shapes, letters) = match pieces {
                Some((pieces, _)) => super::fonts::rank_paths_in(pieces, self.work.as_ref().and_then(|work| work.ask.area())),
                None => (self.shapes.iter().map(|s| &s.path).collect(), vec![]),
            };
            let stroked = match pieces {
                Some((pieces, _)) => pieces.iter().filter(|pc| outside::is_stroked(pc)).map(|pc| Hit::address(&pc.path)).collect(),
                None => self.shapes.iter().filter(|s| s.stroked).map(|s| Hit::address(&s.path)).collect(),
            };
            let listed = super::fonts::Listed { shapes: &shapes, letters: &letters, stroked: &stroked };
            let (ranked, mut found, ..) = super::fonts::rank_listed(db, picked.clone(), &listed, self.script, true, None)?;
            // The loaded faces that match are handed in too, ahead of the installed ones found:
            // loading those can move a loaded face past the 96 the command lists.
            let mut faces: Vec<Arc<FontFace>> = ranked.iter().map(|r| r.face().clone()).collect();
            let mut others = vec![];
            if !found.faces.is_empty() {
                let outlines = shapes.iter().copied().filter(|path| stroked.contains(&Hit::address(path)));
                others = faces_with_outsides(db, &picked, outlines, self.script)?;
            }
            let mut ids: HashSet<u32> = faces.iter().map(|f| f.id()).collect();
            for f in others.into_iter().chain(std::mem::take(&mut found.faces)) {
                if ids.insert(f.id()) {
                    faces.push(f);
                }
            }
            found.faces = faces;
            return Ok(found);
        }
        // Image letters consume the same piece slots as outlines. Search only surviving
        // shapes, so omitted ones never cause installed fonts to be read or loaded.
        let surviving = pieces.map(|(pieces, _)| outline_shapes(pieces));
        let shapes = surviving.as_deref().unwrap_or(&self.shapes);
        // The shapes are matched as the command matches them first.
        let tolerance = self.tolerance;
        let sought: Vec<Sought> = shapes.iter().map(Shape::sought).collect();
        let build = |keys: &BTreeSet<u64>, near: &[NearKey]| {
            RetypeIndex::build_near(db, picked.iter().cloned(), keys, near).with_near_work(super::near_work())
        };
        let (keys, near, index, parts) = match (pieces, &self.work) {
            // Near matches of the outlines share the index's comparisons with the letters traced.
            (Some((pieces, at)), Some(Work { images: true, .. })) if tolerance > 0.0 => {
                let (pieces, others) = super::inks::split(Vec::from(pieces));
                let super::Lookup { groups, wanted, near, .. } = super::Lookup::new(&pieces, tolerance, at);
                let index = build(&wanted, &near);
                let (mut found, ran_out) = super::match_pieces(&pieces, &groups, &[&index], tolerance, at, None, !others.is_empty());
                // The command compares the outlines cut short again: only those that then match nothing are searched for.
                super::match_cut_again(&pieces, &groups, &mut found, &ran_out.cut, &index, tolerance)?;
                let outlines = pieces.iter().zip(found).filter(|(pc, _)| !pc.keeps_outline && pc.image.is_none());
                (wanted, near, index, outlines.map(|(_, parts)| parts).collect::<Vec<_>>())
            }
            _ => {
                let (keys, near) = keys_of(&sought, tolerance);
                let index = build(&keys, &near);
                let parts = shapes.iter().map(|s| super::shape_parts(&s.path, &s.groups, s.fill, s.once, &[&index], tolerance)).collect();
                (keys, near, index, parts)
            }
        };
        // A stroked shape that is the outside of a glyph of these faces is not searched for either.
        let (open, outside) = still_open(db, pieces.map_or(&[][..], |(pieces, _)| pieces), &parts, &picked)?;
        let left: Vec<Sought> = sought.iter().zip(open).filter(|(_, open)| *open).map(|(s, _)| *s).collect();
        // The first faces that match are handed in too: loading the faces found can move one
        // past the first 96 the command compares.
        let mut first: Vec<Arc<FontFace>> = vec![];
        let mut first_ids = HashSet::new();
        for m in parts.into_iter().flatten().flatten().chain(outside) {
            if first_ids.insert(m.face.id()) {
                first.push(m.face);
            }
        }
        // The loaded faces past the ones compared first, then the installed fonts for what
        // none of them matches; the command takes both from what is handed in.
        let compared: Vec<u32> = picked.iter().map(|f| f.id()).collect();
        // Every usable face loaded now is compared, among the first ones or with the rest.
        let scanned: Vec<u32> = compared.iter().copied().chain(usable_faces(db).iter().map(|f| f.id())).collect();
        // A split shape's glyphs may be spread over the faces compared first and the others.
        // Near matching spends an index's comparison budget, so with a tolerance the faces
        // compared first are indexed again for each search that has a split shape to look for.
        let again = |needed: bool| (needed && tolerance > 0.0).then(|| build(&keys, &near));
        let fresh = again(left.iter().any(|s| !s.groups.is_empty()));
        let (rest, done, kept, spent) = loaded_rest_for(db, &left, &[fresh.as_ref().unwrap_or(&index)], tolerance, &compared)?;
        let left: Vec<Sought> = left.into_iter().zip(done).filter(|(_, done)| !done).map(|(s, _)| s).collect();
        let fresh = again(left.iter().any(|s| !s.groups.is_empty()));
        let kept: Vec<RetypeIndex> = if tolerance > 0.0 {
            kept.iter().map(|ix| RetypeIndex::build_near(db, ix.faces().iter().cloned(), &keys, &near)).collect()
        } else {
            kept
        };
        let beside: Vec<&RetypeIndex> = std::iter::once(fresh.as_ref().unwrap_or(&index)).chain(&kept).collect();
        // The traced letters too: the loaded faces that match one, and the letters to search for.
        let (letter_faces, letters, letters_spent) = match pieces {
            Some((pieces, at)) => super::letters_in_loaded(db, pieces, &picked, at, &compared)?,
            None => (vec![], Letters::new(&[], 0.0, false), false),
        };
        let mut found = search_left(db, &left, letters, &beside, tolerance)?;
        if let Some((pieces, at)) = pieces {
            let (_, paths) = super::fonts::rank_paths(pieces);
            super::complete_installed_letters(db, &paths, &mut found, at, None, &beside, super::LETTER_REFIT_WORK)?;
            found.letter_tolerance = at;
        }
        let mut before: Vec<Arc<FontFace>> = vec![];
        for f in first.into_iter().chain(rest).chain(letter_faces) {
            if !before.iter().any(|k| k.id() == f.id()) {
                before.push(f);
            }
        }
        found.faces.splice(0..0, before);
        found.scanned = scanned;
        found.spent |= spent || letters_spent;
        Ok(found)
    }
}

#[cfg(test)]
#[path = "retype_installed_tests.rs"]
mod tests;
