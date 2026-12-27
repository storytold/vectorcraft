//! Retype's installed fonts: the faces of installed fonts that nothing has loaded yet are
//! candidates too, as the fonts on the device are among the sources Retype suggests fonts from
//! (<https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html>).
//! Each font file is read for the search and let go; a face whose glyphs match a shape is loaded
//! as it was read, without the family's other files. Files are read smallest first, within a budget
//! of bytes read and glyphs drawn, and the search stops between files when it is canceled. The app
//! runs it off the UI thread ([`RetypeRun`]), with a Cancel. A face read is matched as a loaded one
//! is: with Retype's tolerance, near matches count, and a compound path of several glyphs counts
//! when every glyph it splits into matches, in one face or in several. The letters traced from
//! placed images are compared with the faces read too ([`Letters`]).

use std::collections::BTreeSet;
use std::sync::Arc;

use kurbo::{BezPath, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_text::retype::{MAX_FACES, NearKey, RetypeIndex, Script, encoded_glyphs_in, is_plain, shape_key};
use vectorcraft_text::{FontDb, FontFace, InstalledFace};

use super::super::{EngineError, Result, Session, bad};

#[path = "retype_installed_letters.rs"]
mod letters;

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
#[derive(Default)]
pub(super) struct Installed {
    /// The faces whose glyphs match a shape, loaded now: those of the outlined shapes in the order
    /// they were read, then those of the traced letters, the best first.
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
    /// For a search made away from its command, the ids of the loaded faces it compared: the
    /// command does not compare them again.
    pub(super) scanned: Vec<u32>,
}

pub(super) struct LetterMatches {
    pub(super) face: u32,
    /// Slots whose sample comparisons finish, including misses.
    pub(super) checked: Vec<usize>,
    /// Whether this face already counts as skipped.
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

    /// As a command's result reports it.
    pub(super) fn json(&self) -> Value {
        json!({"read": self.read, "skipped": self.skipped})
    }
}

/// A shape to look for: its path, the contour groups it splits into when it may hold several
/// glyphs (none for a shape matched whole only), its fill rule when it has a visible fill
/// (`Some(nonzero)`) and whether it paints its overlaps once ([`super::paints_once`]), as
/// `type.retype` reads them.
#[derive(Clone, Copy)]
pub(super) struct Sought<'a> {
    pub(super) path: &'a BezPath,
    pub(super) groups: &'a [BezPath],
    pub(super) fill: Option<bool>,
    pub(super) once: bool,
}

impl<'a> Sought<'a> {
    /// `path` split into `groups`, with no paint check.
    pub(super) fn unpainted(path: &'a BezPath, groups: &'a [BezPath]) -> Self {
        Sought { path, groups, fill: None, once: true }
    }
}

/// `shapes`, each matched whole only.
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

/// The installed faces nothing has loaded that match one of `shapes`, whole and exactly, or one of
/// the traced `letters` nearly, of every face within the limits, for a list of at most `faces`
/// faces: a face found that `listed` turns down is loaded and not listed, and takes no place of the
/// `faces`. With `script`, the fonts and characters of the script alone.
pub(super) fn search_listed(
    db: &FontDb,
    shapes: &[&BezPath],
    letters: &[&BezPath],
    faces: usize,
    script: Option<Script>,
    listed: &dyn Fn(&FontFace) -> bool,
) -> Result<Installed> {
    let limits = Limits { faces: faces.min(MAX_FACES), script, ..LIMITS };
    search_sought(db, &whole(shapes), listed_letters(letters), &Search { beside: &[], tolerance: 0.0, every: true, limits, listed })
}

/// The traced `letters` as a list of fonts compares them.
fn listed_letters<'a>(letters: &[&'a BezPath]) -> Letters<'a> {
    Letters::new(letters, super::image::DEFAULT_TOLERANCE, true)
}

/// The installed faces not loaded yet ([`FontDb::unloaded_installed_faces`]) that a search reads:
/// with `script`, those of the families it reads ([`Script::reads`]). A cancel stops it between
/// families.
pub(super) fn unloaded(db: &FontDb, script: Option<Script>) -> Result<Vec<InstalledFace>> {
    let mut faces = db.unloaded_installed_faces();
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

/// Would [`search_listed`] of `shapes` and traced `letters` read any installed file: is one of the
/// shapes not plain, with a glyph's key ([`shape_key`]), or is there a letter to compare?
pub(super) fn starts_search(shapes: &[&BezPath], letters: &[&BezPath]) -> bool {
    shapes.iter().any(|s| !is_plain(s) && shape_key(s).is_some()) || !listed_letters(letters).is_empty()
}

/// [`loaded_rest_for`] of `shapes` matched whole, exactly: the faces only.
#[cfg(test)]
pub(super) fn loaded_rest(db: &FontDb, shapes: &[&BezPath], compared: &[u32]) -> Result<Vec<Arc<FontFace>>> {
    Ok(loaded_rest_for(db, &whole(shapes), &[], 0.0, compared)?.0)
}

/// The loaded faces that are not among `compared` (those past the [`MAX_FACES`] a Retype compares
/// first) that one of `shapes` that is not plain ([`is_plain`]) is found in at `tolerance`
/// ([`found_in`]), indexed [`MAX_FACES`] at a time: the faces of the glyphs it matches. The glyphs of
/// a split shape may be spread over those groups and the faces of `beside` (the indexes of faces
/// among `compared`). With them, whether each shape was found, and the indexes of the latest
/// groups that hold glyphs of the shapes while a split shape is not found (at most
/// [`MAX_KEPT_GROUPS`]), for the search of the installed fonts. A cancel stops it between those
/// groups.
pub(super) fn loaded_rest_for(db: &FontDb, shapes: &[Sought], beside: &[&RetypeIndex], tolerance: f64, compared: &[u32]) -> Result<LoadedRest> {
    let mut done = vec![false; shapes.len()];
    let looked: Vec<(usize, &Sought)> = shapes.iter().enumerate().filter(|(_, s)| !is_plain(s.path)).collect();
    let (keys, near) = super::lookup_keys(looked.iter().map(|(_, s)| (s.path, s.groups)), tolerance);
    let mut out: Vec<Arc<FontFace>> = vec![];
    if keys.is_empty() && near.is_empty() {
        return Ok((out, done, vec![]));
    }
    let rest: Vec<Arc<FontFace>> = db.loaded_faces().into_iter().filter(|f| !compared.contains(&f.id())).collect();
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
    Ok((out, done, kept))
}

/// What [`loaded_rest_for`] finds: the faces, whether each shape was found, and the indexes kept
/// for the search of the installed fonts.
type LoadedRest = (Vec<Arc<FontFace>>, Vec<bool>, Vec<RetypeIndex>);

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
    let mut out = search_files(db, &shapes, &mut letters, how)?;
    letters.load(db, &mut out, how.limits.faces, how.listed)?;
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
/// Compare faces with `letters` within the search limits and keep those that match.
fn search_files(db: &FontDb, shapes: &[Sought], letters: &mut Letters, how: &Search) -> Result<Installed> {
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
            if again <= glyphs_left && !letters.spent() {
                glyphs_left -= again;
                out.skipped += usize::from(!letters.compare(db, face, file.bytes, limits.script));
            } else if !letters.is_empty() {
                out.skipped += 1;
            }
            if !with_shapes {
                continue;
            }
            let index = RetypeIndex::build_unloaded_near(db, face.clone(), keys, near, limits.script);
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
            // Each shape it fits, with the glyphs it matches: one pass, as near matching spends an
            // index's budget.
            let first: Vec<(usize, Vec<Vec<super::GlyphMatch>>)> =
                (0..shapes.len()).map(|k| (k, parts_with(&parts, &index, k))).filter(|(_, p)| !p.is_empty()).collect();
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
            if fits.is_empty() {
                continue;
            }
            // The faces read before whose glyphs the shapes it fits use, loaded with it: those
            // that leave room under the cap, or else only the shapes it fits without them. A face
            // loaded in place of the one read is matched again for them.
            let mut matches = if same { first } else { fits.iter().map(|&k| (k, parts_with(&parts, &index, k))).collect() };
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
            // A face `listed` turns down (another version shadows it) is not compared ahead of others.
            for loaded in promoted.into_iter().chain([loaded]) {
                if listed(&loaded) {
                    remember(db, &loaded);
                    if !out.faces.iter().any(|f| f.id() == loaded.id()) {
                        out.faces.push(loaded);
                    }
                }
            }
            found.push(index);
            for k in fits {
                if let Some(m) = matched.get_mut(k) {
                    *m = true;
                }
            }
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

/// A search of the installed fonts made away from its command, so the app can run it off the UI
/// thread with a Cancel. [`RetypeRun::prepare`] takes the selected shapes and the document from the
/// session, checking the params as the command checks them; [`RetypeSearch::run`] picks the loaded
/// faces to compare, compares them and searches the installed fonts on any thread, loading the
/// faces that match; and
/// [`RetypeFound::hand_in`] gives what it found to the command, which then runs with
/// [`RetypeRun::params`] and compares those faces as its own search would, without reading the
/// installed fonts again.
pub struct RetypeRun {
    params: Value,
    /// The document ([`crate::DocState::uid`]), its content and the selection the search is for.
    doc: u64,
    content: Arc<Document>,
    selection: Vec<NodeId>,
    search: Arc<RetypeSearch>,
}

/// A snapshot for tracing selected images on the search thread.
#[derive(Clone)]
struct ImageWork {
    content: Arc<Document>,
    roots: Vec<NodeId>,
    threshold: u8,
    /// The tolerance the traced letters are matched at.
    tolerance: f64,
    /// The only part of the document compared, for `type.retypeScan`'s `area`.
    area: Option<Rect>,
    installed: bool,
}

type TracedPieces = (Vec<super::Piece>, bool, Vec<NodeId>);

/// What a [`RetypeRun`] traces, compares and searches, without the session: it can be sent
/// to another thread ([`RetypeRun::search`]).
pub struct RetypeSearch {
    images: Option<ImageWork>,
    command: &'static str,
    /// The document it is for ([`crate::DocState::uid`]).
    doc: u64,
    /// The shapes to match, and the loaded faces they are compared with first.
    shapes: Vec<Shape>,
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
}

/// A shape a [`RetypeSearch`] compares, as `type.retype` matches it ([`super::shape_parts`]): its
/// path, its contour groups when it may hold several glyphs, its fill rule when it has a visible
/// fill (`Some(nonzero)`), and whether it paints its overlaps once ([`super::paints_once`]).
struct Shape {
    path: BezPath,
    groups: Vec<BezPath>,
    fill: Option<bool>,
    once: bool,
}

impl Shape {
    /// `path`, matched whole, with no paint check.
    fn whole(path: BezPath) -> Self {
        Shape { path, groups: vec![], fill: None, once: true }
    }

    fn sought(&self) -> Sought<'_> {
        Sought { path: &self.path, groups: &self.groups, fill: self.fill, once: self.once }
    }
}

/// The traced shapes and the snapshot they belong to.
struct Traced {
    work: ImageWork,
    pieces: TracedPieces,
}

/// Traced image letters, matching fonts, and installed-font search counts for one command.
pub struct RetypeFound {
    traced: Option<Traced>,
    /// The command the search was made for ([`RetypeSearch`]'s).
    command: &'static str,
    doc: u64,
    /// The script the search was limited to ([`RetypeSearch`]'s).
    script: Option<Script>,
    installed: Installed,
}

impl RetypeFound {
    /// Hand its traced pieces and fonts to the next `type.retype`, `type.retypeFonts` or `type.retypeScan`, which compares
    /// the faces found as its own search of the installed fonts would, in the document and for the script the
    /// search was made for. Any such command takes it. One in another document or for another script drops the
    /// fonts and searches as if nothing was handed in, and so do `type.retype` with what a search for the other
    /// two found, and those with what a search for `type.retype` found.
    pub fn hand_in(self, s: &mut Session) {
        s.retype_hand_off = Some(self);
    }

    /// Drop what was handed in and no command took, as when the command failed before it took
    /// it: a later command searches for itself.
    pub fn drop_handed(s: &mut Session) {
        s.retype_hand_off = None;
    }

    /// What it read, as the commands report it.
    pub fn json(&self) -> Value {
        self.installed.json()
    }
}

/// What a search limited to `script` (none for every one) found for the active document of `s`,
/// handed in for `command` ([`RetypeFound`]). A search for another script read other fonts, and
/// `type.retype` searches only for the letters no loaded font matches, at its own tolerance, while the
/// commands that list fonts search for all of them: such a result is not used. It is taken whatever it was
/// made for, so it is used once.
pub(super) fn handed(s: &mut Session, command: &str, script: Option<Script>) -> Option<Installed> {
    let found = s.retype_hand_off.take()?;
    let doc = s.doc().ok()?.uid;
    let converts = |command: &str| command == "type.retype";
    (converts(found.command) == converts(command) && found.doc == doc && found.script == script).then_some(found.installed)
}

/// Take traced shapes only for the same content, selection and threshold. A later command
/// with different params must trace for itself.
pub(super) fn traced(s: &mut Session, roots: &[NodeId], threshold: u8) -> Option<TracedPieces> {
    traced_in(s, roots, threshold, None)
}

/// Take the trace for these inputs, including the optional area. A mismatch discards both the
/// trace and the installed-font result.
pub(super) fn traced_in(s: &mut Session, roots: &[NodeId], threshold: u8, area: Option<Rect>) -> Option<TracedPieces> {
    let st = s.doc().ok()?;
    let (uid, content) = (st.uid, st.doc.clone());
    let handed = s.retype_hand_off.as_mut()?;
    let doc = handed.doc;
    let found = handed.traced.take()?;
    let same = uid == doc
        && Arc::ptr_eq(&content, &found.work.content)
        && roots == found.work.roots
        && threshold == found.work.threshold
        && area == found.work.area;
    if !same {
        s.retype_hand_off = None;
    }
    same.then_some(found.pieces)
}

/// The surviving outline pieces, split with the same shared budget as the command.
fn outline_shapes(pieces: &[super::Piece]) -> Vec<Shape> {
    let mut budget = super::MAX_SPLIT_TOTAL_CONTOURS;
    pieces
        .iter()
        .filter(|pc| !pc.keeps_outline && pc.image.is_none())
        .map(|pc| Shape {
            groups: super::split_groups(&pc.path, &mut budget),
            fill: pc.filled.then_some(pc.nonzero),
            once: super::paints_once(pc.opacity, pc.blend, &pc.appearance),
            path: pc.path.clone(),
        })
        .collect()
}

impl RetypeRun {
    /// The search `command` (`type.retype`, `type.retypeFonts` or `type.retypeScan`) with params `p` makes in the
    /// active document. None when no selected image needs tracing and no installed-font search
    /// is needed (`installed` is false, or no shape starts a search: [`starts`]). An error where the command fails on its params or on the selection.
    /// The faces to compare are picked when the search runs.
    pub fn prepare(s: &Session, command: &str, p: &Value) -> Result<Option<RetypeRun>> {
        let (command, fonts, tolerance, script) = match command {
            "type.retype" => ("type.retype", Some(super::fonts_param(p)?), super::tolerance_param(p)?, None),
            "type.retypeFonts" => {
                super::fonts::count_param(p)?;
                ("type.retypeFonts", None, 0.0, super::fonts::script_param(command, p)?)
            }
            "type.retypeScan" => {
                super::scan::count_param(p)?;
                ("type.retypeScan", None, 0.0, super::fonts::script_param(command, p)?)
            }
            other => return Err(EngineError::Other(format!("`{other}` doesn't search the installed fonts"))),
        };
        // The keys the command refuses (an unknown one) fail here too, before any search.
        s.check_params(command, p)?;
        let threshold = if fonts.is_some() { super::image::threshold_param(command, p)? } else { 128 };
        let installed = wanted(command, p)?;
        let letters_at = if fonts.is_some() { super::image_tolerance_param(p)? } else { super::image::DEFAULT_TOLERANCE };
        let area = if command == "type.retypeScan" { super::scan::area_param(p)? } else { None };
        let st = s.doc()?;
        let roots = super::selected_roots(s)?;
        let images = roots
            .iter()
            .any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))))
            .then(|| ImageWork { content: st.doc.clone(), roots: roots.clone(), threshold, tolerance: letters_at, area, installed });
        if !installed && images.is_none() {
            return Ok(None);
        }
        // Images are traced on the search thread, including when installed-font search is off.
        let shapes = if images.is_some() {
            // A readable image establishes a valid selection without copying any outlines.
            // Otherwise preserve the command's selection error before starting the worker.
            if !roots.iter().any(|id| {
                st.doc.node(*id).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) && super::image_readable(&st.doc, n))
            }) {
                super::retype_pieces(&st.doc, &roots, None)?;
            }
            vec![]
        } else if fonts.is_some() {
            outline_shapes(&super::retype_pieces(&st.doc, &roots, None)?.0)
        } else if area.is_some() {
            super::retype_pieces_in(&st.doc, &roots, None, area)?.0.into_iter().map(|pc| Shape::whole(pc.path)).collect()
        } else {
            super::selected_pieces(s)?.0.into_iter().map(|pc| Shape::whole(pc.path)).collect()
        };
        if images.is_none() && !shapes.iter().any(|s| starts(&s.sought(), tolerance)) {
            return Ok(None);
        }
        let faces = Faces::Of { doc: st.doc.clone(), fonts };
        Ok(Some(RetypeRun {
            params: p.clone(),
            doc: st.uid,
            content: st.doc.clone(),
            selection: st.selection.objects.clone(),
            search: Arc::new(RetypeSearch { images, command, doc: st.uid, shapes, faces, tolerance, script }),
        }))
    }

    /// Whether this run traces selected images before comparing fonts.
    pub fn traces_images(&self) -> bool {
        self.search.images.is_some()
    }

    /// Whether the worker only traces, leaving font comparisons to the command.
    pub fn traces_only(&self) -> bool {
        self.search.images.as_ref().is_some_and(|work| !work.installed)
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

    /// Does it still apply: is the document it was prepared in active, with the same content and
    /// the same objects selected?
    pub fn current(&self, s: &Session) -> bool {
        s.doc().is_ok_and(|st| st.uid == self.doc && Arc::ptr_eq(&st.doc, &self.content) && st.selection.objects == self.selection)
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
        let traced = self
            .images
            .as_ref()
            .map(|work| -> Result<Traced> {
                let pieces = super::retype_pieces_in(&work.content, &work.roots, Some(work.threshold), work.area)?;
                vectorcraft_doc::cancel::check()?;
                Ok(Traced { work: work.clone(), pieces })
            })
            .transpose()?;
        if self.images.as_ref().is_some_and(|work| !work.installed) {
            return Ok(RetypeFound { traced, command: self.command, doc: self.doc, script: self.script, installed: Installed::default() });
        }
        let picked = self.faces.get(db, self.script);
        let installed = if self.command != "type.retype" {
            let (shapes, letters) = match &traced {
                Some(t) => super::fonts::rank_paths(&t.pieces.0),
                None => (self.shapes.iter().map(|s| &s.path).collect(), vec![]),
            };
            let (ranked, mut found) = super::fonts::rank_fonts(db, picked, &shapes, &letters, self.script, true, None)?;
            // The loaded faces that match are handed in too, ahead of the installed ones found:
            // loading those can move a loaded face past the 96 the command lists.
            let mut faces: Vec<Arc<FontFace>> = ranked.iter().map(|r| r.face().clone()).collect();
            for f in std::mem::take(&mut found.faces) {
                if !faces.iter().any(|k| k.id() == f.id()) {
                    faces.push(f);
                }
            }
            found.faces = faces;
            found
        } else {
            // Image letters consume the same piece slots as outlines. Search only surviving
            // shapes, so omitted ones never cause installed fonts to be read or loaded.
            let surviving = traced.as_ref().map(|t| outline_shapes(&t.pieces.0));
            let shapes = surviving.as_deref().unwrap_or(&self.shapes);
            // The shapes are matched as the command matches them first.
            let tolerance = self.tolerance;
            let sought: Vec<Sought> = shapes.iter().map(Shape::sought).collect();
            let (keys, near) = keys_of(&sought, tolerance);
            let index = RetypeIndex::build_near(db, picked.iter().cloned(), &keys, &near);
            let parts: Vec<Vec<Vec<super::GlyphMatch>>> =
                shapes.iter().map(|s| super::shape_parts(&s.path, &s.groups, s.fill, s.once, &[&index], tolerance)).collect();
            let left: Vec<Sought> = sought.iter().zip(&parts).filter(|(_, p)| p.is_empty()).map(|(s, _)| *s).collect();
            // The first faces that match are handed in too: loading the faces found can move one
            // past the first 96 the command compares.
            let mut first: Vec<Arc<FontFace>> = vec![];
            for m in parts.into_iter().flatten().flatten() {
                if !first.iter().any(|f| f.id() == m.face.id()) {
                    first.push(m.face);
                }
            }
            // The loaded faces past the ones compared first, then the installed fonts for what
            // none of them matches; the command takes both from what is handed in.
            let compared: Vec<u32> = picked.iter().map(|f| f.id()).collect();
            // Every face loaded now is compared, among the first ones or with the rest.
            let scanned: Vec<u32> = compared.iter().copied().chain(db.loaded_faces().iter().map(|f| f.id())).collect();
            // A split shape's glyphs may be spread over the faces compared first and the others.
            // Near matching spends an index's comparison budget, so with a tolerance the faces
            // compared first are indexed again for each search that has a split shape to look for.
            let again = |needed: bool| (needed && tolerance > 0.0).then(|| RetypeIndex::build_near(db, picked.iter().cloned(), &keys, &near));
            let fresh = again(left.iter().any(|s| !s.groups.is_empty()));
            let (rest, done, kept) = loaded_rest_for(db, &left, &[fresh.as_ref().unwrap_or(&index)], tolerance, &compared)?;
            let left: Vec<Sought> = left.into_iter().zip(done).filter(|(_, done)| !done).map(|(s, _)| s).collect();
            let fresh = again(left.iter().any(|s| !s.groups.is_empty()));
            let kept: Vec<RetypeIndex> = if tolerance > 0.0 {
                kept.iter().map(|ix| RetypeIndex::build_near(db, ix.faces().iter().cloned(), &keys, &near)).collect()
            } else {
                kept
            };
            let beside: Vec<&RetypeIndex> = std::iter::once(fresh.as_ref().unwrap_or(&index)).chain(&kept).collect();
            // The traced letters too: the loaded faces that match one, and the letters to search for.
            let (letter_faces, letters) = match &traced {
                Some(t) => super::letters_in_loaded(db, &t.pieces.0, &picked, t.work.tolerance, &compared)?,
                None => (vec![], Letters::new(&[], 0.0, false)),
            };
            let mut found = search_left(db, &left, letters, &beside, tolerance)?;
            if let Some(t) = &traced {
                let (_, paths) = super::fonts::rank_paths(&t.pieces.0);
                super::complete_installed_letters(db, &paths, &mut found, t.work.tolerance, None, &beside, super::LETTER_REFIT_WORK)?;
                found.letter_tolerance = t.work.tolerance;
            }
            let mut before: Vec<Arc<FontFace>> = vec![];
            for f in first.into_iter().chain(rest).chain(letter_faces) {
                if !before.iter().any(|k| k.id() == f.id()) {
                    before.push(f);
                }
            }
            found.faces.splice(0..0, before);
            found.scanned = scanned;
            found
        };
        Ok(RetypeFound { traced, command: self.command, doc: self.doc, script: self.script, installed })
    }
}

#[cfg(test)]
#[path = "retype_installed_tests.rs"]
mod tests;
