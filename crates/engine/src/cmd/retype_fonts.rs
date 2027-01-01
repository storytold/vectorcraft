//! Retype's matching fonts (`type.retypeFonts`): the fonts whose glyphs match the selected outlined
//! text or lettering in selected placed images, ranked, for the Retype panel's list
//! (<https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html>,
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/apply-retype-suggested-fonts-to-live-text.html>).
//! The panel lists ten fonts and five more on request. Each selected glyph shape is compared with
//! the glyphs of up to 96 loaded fonts, those of the document's live type first, and of the
//! installed fonts not loaded yet (`retype_installed.rs`), by the same matching as `type.retype`
//! (exact matches for outlines, the existing image-letter tolerance for traced letters). An outline-only
//! selection can also match non-plain shapes without exact matches against loaded fonts within the image-letter
//! tolerance. The broad installed-font search matches whole outlines exactly, and traced letters at the
//! image-letter tolerance. Of two versions of one font, only the version its
//! family and style name gives is compared. A `script` limits the fonts and the characters compared
//! to Roman or to Japanese ones ([`Script`]). The order is VectorCraft's own: a font ranks by how many
//! of the shapes it matches, then by how closely, on average, and then by name. The query does not
//! change the document; the installed fonts that match are loaded.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use kurbo::{BezPath, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_text::retype::{GlyphMatch, MAX_FACES, RetypeIndex, Script, is_plain, shape_key};
use vectorcraft_text::{FontDb, FontFace};

use super::super::{CommandSpec, Result, Session, bad, cmd};
use super::installed::{Ask, Installed, Matches, Sought};
use super::{Piece, candidate_faces, inks};

pub(in crate::cmd) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        query "type.retypeFonts",
        "Find Matching Fonts",
        [],
        None,
        "{count?: 1..96 (default 10), installed?: bool, script?: all|roman|japanese (default all)} the fonts whose glyphs match the selected outlined text or lettering in selected readable placed images, as the Retype panel lists them: each selected shape (paths and compound paths, inside groups too) is compared with the glyphs of up to 96 loaded fonts, those of the document's live type first, by type.retype's matching (exact whole-shape matches for outlines; outline-only selections can fall back to near whole-shape matches of non-plain outlines against loaded fonts at the default image tolerance when no exact match exists for that shape; traced image letters use the default image tolerance, and those that touch are read apart in the loaded fonts as type.retype reads them and count one each, as do outlined letters united into one contour, at the default tolerance for them and whatever their paint; a stroked outline without an exact match is also compared with the outsides of the loaded fonts' glyphs whose contours overlap), a font whose glyphs match the shapes only as combining marks not listed, and, unless installed is false (true, omitted or null: compared), outlines are also compared exactly, and traced image letters at the default image tolerance, with the installed fonts not loaded yet, within type.retype's limits on reading them (every file within them is read, and the fonts that match are loaded while the list holds fewer than 96 fonts, loaded ones included; for traced letters at most 32, those that match the most of up to 8 of the letters); of two versions of a font, only the version its family and style name gives is compared, the one choosing the font sets, and a font with the family name of a composite font of the document is not compared; script limits the fonts and the characters compared, by VectorCraft's own rule: roman compares the Latin letters, digits, marks, signs and Western punctuation of the fonts with Latin letters, japanese the kana, kanji, Japanese punctuation, enclosed characters, symbols and full-width and half-width forms of the fonts with kana or made for Japanese (of the installed fonts not loaded yet, those of families that their names or tables mark as Japanese or that have a loaded font with kana; of the other families only names and tables are looked at, and they are not counted as skipped), and all (omitted or null too) sets no script limit; the fonts rank by how many shapes each matches, then by the mean distance left after fitting, then by family and style name; the document does not change → {fonts: [{family, style, matched (shapes it matches)}] (the first count), shapes (shapes compared), more (more fonts match than count), imagesNotRead (selected images not read: hidden, locked, distorted, clipped, masked or with effects), truncated (shapes past the limits were left out, or near matching ran out of comparisons), installed: {read, skipped} (as type.retype reports them)}; a count that is not a whole number from 1 to 96, an installed that is not true, false or null, or a script that is not all, roman, japanese or null, is an error",
        has_searchable_text,
        retype_fonts
    )]
}

/// The selection must contain an outline the matcher collects or a readable root image. Stop at the first eligible shape,
/// without constructing paths or running a font search as the menus and panel ask this each frame.
pub(super) fn has_searchable_text(s: &Session) -> std::result::Result<(), String> {
    let roots = super::selected_roots(s).map_err(|e| e.to_string())?;
    let doc = &s.doc().map_err(|e| e.to_string())?.doc;
    if roots
        .iter()
        .filter_map(|id| doc.node(*id))
        .any(|node| searchable_outline(node, 0) || matches!(node.kind, NodeKind::Image(_)) && super::image_readable(doc, node))
    {
        Ok(())
    } else {
        Err("Retype: select outlined text (paths or compound paths) or a readable placed image".into())
    }
}

/// The shape eligibility of `super::collect`, without cloning its geometry or appearance.
fn searchable_outline(node: &Node, depth: usize) -> bool {
    if !node.visible || node.locked || depth > super::MAX_DEPTH {
        return false;
    }
    match &node.kind {
        NodeKind::Path { path, clipping: false, guide: false, .. } => path.is_closed(),
        NodeKind::Group { children, clip: false } => children.iter().any(|child| searchable_outline(child, depth + 1)),
        NodeKind::Compound { children, .. } => {
            !children.is_empty()
                && children
                    .iter()
                    .all(|child| child.visible && !child.locked && matches!(&child.kind, NodeKind::Path { path, .. } if path.is_closed()))
        }
        _ => false,
    }
}

/// The fonts listed when `count` is left out.
pub(super) const DEFAULT_COUNT: usize = 10;
/// The most fonts one query lists: every face the matching indexes.
pub(super) const MAX_COUNT: usize = vectorcraft_text::retype::MAX_FACES;

/// One font that matched some of the shapes.
pub(super) struct Ranked {
    face: Arc<vectorcraft_text::FontFace>,
    /// How many shapes it matched.
    matched: usize,
    /// The sum of those matches' leftover distances.
    residual: f64,
    /// Whether some shape matched a glyph of it that is not a combining mark.
    character: bool,
    /// Its match with each of those shapes.
    hits: Vec<Hit>,
}

/// One shape's match with a font.
pub(super) struct Hit {
    /// The shape: the address of its path, as [`Hit::address`] gives it.
    pub(super) shape: usize,
    /// The leftover distance of the closest glyph.
    pub(super) residual: f64,
    /// Whether it matches a glyph exactly.
    exact: bool,
    /// Whether it matches a glyph that is not a combining mark.
    pub(super) character: bool,
    /// Whether it matches a letter's or a digit's glyph.
    pub(super) letter: bool,
    /// The turns, radians, at which glyphs that are not combining marks fit it.
    pub(super) angles: Vec<f64>,
}

impl Hit {
    /// Which of the compared shapes `path` is: one path is one shape, so its address tells.
    pub(super) fn address(path: &BezPath) -> usize {
        std::ptr::from_ref(path).addr()
    }
}

impl Ranked {
    /// The font.
    pub(super) fn face(&self) -> &Arc<FontFace> {
        &self.face
    }

    /// Its match with each shape it matched.
    pub(super) fn hits(&self) -> &[Hit] {
        &self.hits
    }

    /// Whether some shape matched a glyph of it that is not a combining mark: a font that matches
    /// only as marks is not listed.
    pub(super) fn listed(&self) -> bool {
        self.character
    }

    /// Counts the shapes again from the matches it has.
    fn recount(&mut self) {
        self.matched = self.hits.len();
        self.residual = self.hits.iter().map(|hit| hit.residual).sum();
        self.character = self.hits.iter().any(|hit| hit.character);
    }

    fn mean(&self) -> f64 {
        self.residual / self.matched.max(1) as f64
    }
}

/// How two fonts rank, each with how many shapes it matches and the mean leftover distance: the one
/// that matches more shapes first, then the closest, then by family and style.
pub(super) fn ranking(a: (&FontFace, usize, f64), b: (&FontFace, usize, f64)) -> std::cmp::Ordering {
    b.1.cmp(&a.1)
        .then(a.2.total_cmp(&b.2))
        .then_with(|| a.0.family.to_lowercase().cmp(&b.0.family.to_lowercase()))
        .then_with(|| a.0.style.to_lowercase().cmp(&b.0.style.to_lowercase()))
        .then(a.0.id().cmp(&b.0.id()))
}

/// The `count` param: how many fonts to list.
pub(super) fn count_param(p: &Value) -> Result<usize> {
    match p.get("count") {
        None | Some(Value::Null) => Ok(DEFAULT_COUNT),
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=MAX_COUNT).contains(n))
            .ok_or_else(|| bad("type.retypeFonts", "`count` must be a whole number from 1 to 96")),
    }
}

/// The `script` param of `command`: the script whose fonts and characters are compared (none for
/// every one).
pub(super) fn script_param(command: &str, p: &Value) -> Result<Option<Script>> {
    match p.get("script") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_str() {
            Some("all") => Ok(None),
            Some("roman") => Ok(Some(Script::Roman)),
            Some("japanese") => Ok(Some(Script::Japanese)),
            _ => Err(bad(command, "`script` must be all, roman or japanese")),
        },
    }
}

/// Is `f` the version of its font that its family and style name gives? A font is chosen by its
/// family and style, which set that version: of two versions of one font, only that one is
/// compared, and the other versions do not take the places of fonts loaded after them. The name of a
/// composite font gives no version of an installed font ([`super::installed::is_usable`]).
fn by_name(db: &FontDb, f: &FontFace) -> bool {
    super::installed::is_usable(db, f) && db.face(&f.family, &f.style).is_some_and(|g| g.id() == f.id())
}

/// The loaded faces the list compares: those of the document's live type first, then the other
/// loaded faces, each the version its name gives, at most [`MAX_COUNT`]. With `script`, the faces a
/// search limited to it compares ([`Script::compares`]) alone, so no other takes one of the places.
pub(super) fn listed_faces(db: &FontDb, d: &Document, script: Option<Script>) -> Vec<Arc<FontFace>> {
    let compared = |f: &FontFace| script.is_none_or(|s| s.compares(f)) && by_name(db, f);
    let mut faces: Vec<_> = candidate_faces(db, d, &[], script).into_iter().filter(|f| by_name(db, f)).collect();
    for f in db.loaded_faces() {
        if faces.len() >= MAX_COUNT {
            break;
        }
        if compared(&f) && !faces.iter().any(|k| k.id() == f.id()) {
            faces.push(f);
        }
    }
    faces
}

/// What [`rank_listed`] compares.
pub(super) struct Listed<'a> {
    /// The outlined shapes.
    pub(super) shapes: &'a [&'a BezPath],
    /// The letters traced from images.
    pub(super) letters: &'a [&'a BezPath],
    /// Those of `shapes` with a stroke ([`super::outside::is_stroked`]), by [`Hit::address`].
    pub(super) stroked: &'a HashSet<usize>,
}

/// [`rank_listed`] of `shapes` without a stroke and `letters`: the fonts and what the search read.
#[cfg(test)]
pub(super) fn rank_fonts(
    db: &FontDb,
    faces: Vec<Arc<FontFace>>,
    shapes: &[&BezPath],
    letters: &[&BezPath],
    script: Option<Script>,
    search_installed: bool,
    handed: Option<Installed>,
) -> Result<(Vec<Ranked>, Installed)> {
    let listed = Listed { shapes, letters, stroked: &HashSet::new() };
    let (ranked, installed, ..) = rank_listed(db, faces, &listed, script, search_installed, handed)?;
    Ok((ranked, installed))
}

/// The fonts of `faces` whose glyphs match the outlined shapes and traced letters of `listed`, unranked. With
/// `search_installed` those of the installed fonts not loaded yet that match the outlines exactly or
/// the letters nearly, for the places left of [`MAX_COUNT`] (loading the ones that match), with what
/// that search read. That search also finds the fonts with a glyph whose outside a stroked shape without an exact
/// match is; [`rank_pieces`] ranks them. With `handed` (what a search for `script` made off the UI thread found,
/// [`super::installed::RetypeFound`]) the ranking uses its faces and completed letter fits for the
/// same trace. With `script`, only its characters are matched, in `faces` (already those of the
/// script, [`listed_faces`]) and in the fonts of the script among the others. Also gives what is left of the
/// near matching of one command, and whether near matching ran out of comparisons.
pub(super) fn rank_listed(
    db: &FontDb,
    faces: Vec<Arc<FontFace>>,
    listed: &Listed,
    script: Option<Script>,
    search_installed: bool,
    handed: Option<Installed>,
) -> Result<(Vec<Ranked>, Installed, inks::Near, bool)> {
    let Listed { shapes, letters, stroked } = *listed;
    // Whole outlined shapes keep exact matching. Traced letters use the same bounded near keys
    // and tolerance as Retype's image conversion.
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let wanted: BTreeSet<u64> = shapes.iter().chain(letters).filter_map(|s| shape_key(s)).collect();
    let (_, near) = super::lookup_keys(letters.iter().map(|p| (*p, &[][..])), tolerance);
    // Handed results keep matching faces that may have moved out of the current loaded list.
    let mut loaded = if let Some(handed) = &handed {
        let mut seen = BTreeSet::new();
        handed.faces.iter().chain(&faces).filter(|face| seen.insert(face.id())).cloned().collect()
    } else {
        faces.clone()
    };
    let ordinary = |f: &Arc<FontFace>| !handed.as_ref().is_some_and(|found| found.covers_letters(f.id(), tolerance));
    // No shape has a key: no font is read.
    let index = if wanted.is_empty() && near.is_empty() {
        RetypeIndex::default()
    } else {
        RetypeIndex::build_near_in(db, faces.into_iter().filter(ordinary), &wanted, &near, script).with_near_work(super::near_work())
    };
    let mut ranked: Vec<Ranked> = vec![];
    let mut exact = rank(shapes, &mut ranked, |shape| index.all_matches(shape));
    let _ = rank(letters, &mut ranked, |shape| super::traced_candidates(&[&index], shape, tolerance));
    let left = inks::Near::left(&near, std::slice::from_ref(&index));
    let mut spent = !near.is_empty() && super::is_spent(&index);
    // The installed fonts not loaded yet: those whose glyphs match a shape, of the version their
    // family and style name gives, up to 96 fonts listed in all. A font that matches only as
    // combining marks is not listed, so it takes no place.
    let room = MAX_COUNT.saturating_sub(ranked.iter().filter(|r| r.character).count());
    let reused = handed.is_some();
    let mut found = if let Some(handed) = handed {
        handed
    } else if !search_installed {
        Installed::default()
    } else if room == 0 {
        // The list is full: the installed faces a search would compare count as skipped, none
        // when no shape would start one.
        let skipped = if super::installed::starts_search(shapes, letters) { super::installed::unloaded(db, script)?.len() } else { 0 };
        Installed { skipped, ..Default::default() }
    } else {
        // An exact match with a glyph comes before the outside of one.
        let open = |(path, exact): (&&BezPath, &bool)| !exact && stroked.contains(&Hit::address(path));
        let sought: Vec<Sought> = shapes.iter().zip(&exact).map(|pair| Sought { stroked: open(pair), ..Sought::unpainted(pair.0, &[]) }).collect();
        super::installed::search_every(db, &sought, letters, room, script, &|f| by_name(db, f))?
    };
    if !reused {
        super::complete_installed_letters(db, letters, &mut found, tolerance, script, &[], super::LETTER_REFIT_WORK)?;
    }
    spent |= found.spent;
    // A face found earlier (handed in) may be loaded and ranked already: it counts once.
    let more: Vec<_> = found.faces.iter().filter(|f| !ranked.iter().any(|r| r.face.id() == f.id())).cloned().collect();
    if !more.is_empty() {
        // The background result can carry a matching loaded face that no longer fits in the current list.
        for face in &more {
            if !loaded.iter().any(|f| f.id() == face.id()) {
                loaded.push(face.clone());
            }
        }
        if !shapes.is_empty() {
            let index = RetypeIndex::build_near_in(db, more.iter().cloned(), &wanted, &[], script);
            let matched = rank(shapes, &mut ranked, |shape| index.all_matches(shape));
            for (was_exact, is_exact) in exact.iter_mut().zip(matched) {
                *was_exact |= is_exact;
            }
        }
        if reused && !letters.is_empty() {
            let indexed: BTreeSet<u32> = index.faces().iter().map(|f| f.id()).collect();
            let ordinary = more.iter().filter(|f| !found.covers_letters(f.id(), tolerance) && !indexed.contains(&f.id()));
            let index = RetypeIndex::build_near_in(db, ordinary.cloned(), &wanted, &near, script).with_near_work(super::near_work());
            let _ = rank(letters, &mut ranked, |shape| super::traced_candidates(&[&index], shape, tolerance));
            spent |= super::is_spent(&index);
        }
    }
    if !letters.is_empty() {
        let mut pending: Vec<_> = letters.iter().map(|&path| (path, Vec::new())).collect();
        super::add_verified_letters(&mut pending, &found, tolerance);
        let mut candidates = pending.into_iter();
        let _ = rank(letters, &mut ranked, |_| candidates.next().map_or_else(Vec::new, |(_, ms)| ms));
    }
    if letters.is_empty() {
        let unmatched: Vec<_> = shapes.iter().zip(exact).filter_map(|(shape, matched)| (!matched && !is_plain(shape)).then_some(*shape)).collect();
        spent |= rank_near_outlines(db, &loaded, &unmatched, script, &mut ranked)?;
    }
    Ok((ranked, found, left, spent))
}

/// Exact outline matches have priority. Only outline-only selections need another index,
/// so raster lettering keeps its existing near-match work allowance. The faces, each given once, are
/// indexed [`MAX_FACES`] at a time, each index with a work allowance of its own. Returns whether the
/// comparisons of one ran out. A cancel stops it between the indexes.
fn rank_near_outlines(db: &FontDb, faces: &[Arc<FontFace>], shapes: &[&BezPath], script: Option<Script>, ranked: &mut Vec<Ranked>) -> Result<bool> {
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let (_, near) = super::lookup_keys(shapes.iter().map(|p| (*p, &[][..])), tolerance);
    if near.is_empty() {
        return Ok(false);
    }
    let mut spent = false;
    for group in faces.chunks(MAX_FACES) {
        vectorcraft_doc::cancel::check()?;
        let index = RetypeIndex::build_near_in(db, group.iter().cloned(), &BTreeSet::new(), &near, script).with_near_work(super::near_work());
        let _ = rank(shapes, ranked, |shape| index.near_matches(shape, tolerance));
        spent |= super::is_spent(&index);
    }
    Ok(spent)
}

/// Adds matching fonts to `ranked` and reports whether each shape matched.
fn rank<'a>(shapes: &[&'a BezPath], ranked: &mut Vec<Ranked>, mut matches: impl FnMut(&'a BezPath) -> Vec<GlyphMatch>) -> Vec<bool> {
    let mut matched = Vec::with_capacity(shapes.len());
    for &shape in shapes {
        // A shape can fit several glyphs or poses of one font: it counts once for the font, at its
        // closest fit.
        let mut best: Vec<(Arc<FontFace>, Hit)> = vec![];
        for m in matches(shape) {
            let character = super::starts_line(&m);
            let at = match best.iter().position(|(f, _)| f.id() == m.face.id()) {
                Some(at) => at,
                None => {
                    let hit = Hit { shape: Hit::address(shape), residual: m.residual, exact: false, character, letter: false, angles: vec![] };
                    best.push((m.face.clone(), hit));
                    best.len() - 1
                }
            };
            if let Some((_, hit)) = best.get_mut(at) {
                hit.residual = hit.residual.min(m.residual);
                hit.exact |= m.exact;
                hit.character |= character;
                hit.letter |= character && m.ch.is_alphanumeric();
                if character {
                    hit.angles.push(m.angle);
                    hit.angles.extend(m.alts.iter().map(|p| p.angle));
                }
            }
        }
        matched.push(!best.is_empty());
        for (face, hit) in best {
            match ranked.iter_mut().find(|r| r.face.id() == face.id()) {
                Some(r) => {
                    r.matched += 1;
                    r.residual += hit.residual;
                    r.character |= hit.character;
                    r.hits.push(hit);
                }
                None => ranked.push(Ranked { face, matched: 1, residual: hit.residual, character: hit.character, hits: vec![hit] }),
            }
        }
    }
    matched
}

/// Removes near hits for shapes with exact matches, then drops fonts with no hits left.
fn remove_near_hits(ranked: &mut Vec<Ranked>, exact: &HashSet<usize>) {
    ranked.retain_mut(|font| {
        font.hits.retain(|hit| hit.exact || !exact.contains(&hit.shape));
        font.recount();
        font.matched > 0
    });
}

/// Partition the collected pieces for the two matches. Outlines whose paint prevents conversion
/// still count for ranking because a shape's paint doesn't change its glyph. The letters in an image's
/// other ink are left out: [`inks::read`] matches them.
pub(super) fn rank_paths(pieces: &[Piece]) -> (Vec<&BezPath>, Vec<&BezPath>) {
    rank_paths_in(pieces, None)
}

/// [`rank_paths`] of the pieces centered in `area`, when one is given.
pub(super) fn rank_paths_in(pieces: &[Piece], area: Option<Rect>) -> (Vec<&BezPath>, Vec<&BezPath>) {
    let (mut shapes, mut letters) = (Vec::new(), Vec::new());
    for pc in pieces.iter().filter(|pc| pc.other.is_none() && inks::is_centered_in(pc, area)) {
        let target = if pc.image.is_some() { &mut letters } else { &mut shapes };
        target.push(&pc.path);
    }
    (shapes, letters)
}

/// Reads the pieces from number `inside` on, which lie across the edge of the area, as touching or united
/// letters in the fonts `faces`, and whether a limit left some unread. `fitted` has the fonts that the pieces
/// before them fit whole, and takes those of the others: one that is a letter by itself is not cut. The
/// comparisons and the cuts have limits of their own, so they take nothing from the pieces in the area.
fn read_across(
    db: &FontDb,
    d: &Document,
    pieces: &[Piece],
    inside: usize,
    faces: &[Arc<FontFace>],
    script: Option<Script>,
    fitted: &mut [super::touching::Fitted],
) -> Result<(Vec<super::touching::Touching>, bool)> {
    use super::touching;
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let across = pieces.get(inside..).unwrap_or_default();
    let (false, Some(first)) = (across.is_empty(), faces.first()) else { return Ok((vec![], false)) };
    let wanted: BTreeSet<u64> = across.iter().filter_map(|pc| shape_key(&pc.path)).collect();
    let (_, near) = super::lookup_keys(across.iter().filter(|pc| pc.image.is_some()).map(|pc| (&pc.path, &[][..])), tolerance);
    let mut limited = false;
    for set in faces.chunks(MAX_FACES) {
        let index = RetypeIndex::build_near_in(db, set.iter().cloned(), &wanted, &near, script).with_near_work(super::near_work());
        for (pc, fit) in across.iter().zip(fitted.iter_mut().skip(inside)) {
            vectorcraft_doc::cancel::check()?;
            let matches = if pc.image.is_some() { super::traced_candidates(&[&index], &pc.path, tolerance) } else { index.all_matches(&pc.path) };
            fit.extend(touching::fitted(&[matches]));
        }
        limited |= !near.is_empty() && super::is_spent(&index);
    }
    // The pieces in the area are read apart from these. A fit that is no letter keeps them whole here and
    // gives no font.
    let mut held = fitted.to_vec();
    for fit in held.iter_mut().take(inside).filter(|fit| fit.is_empty()) {
        fit.push(touching::FaceFit { face: first.clone(), residual: 0.0, character: false });
    }
    let search = touching::Search { db, d, pieces, fitted: &held, script, tolerance };
    let mut room = touching::Room::new(0);
    let (mut read, left) = touching::read(&search, &mut room, || faces.to_vec())?;
    limited |= left;
    let united = touching::Search { tolerance: super::united::TOLERANCE, ..search };
    let (united, left) = super::united::read(&united, &mut room, true, || faces.to_vec())?;
    read.extend(united.into_iter().filter_map(super::united::United::into_touching));
    Ok((read, limited || left))
}

/// The pieces compared and the fonts that match them.
pub(super) struct RankedPieces {
    pub(super) pieces: Vec<Piece>,
    /// Which of the pieces given, from 0 in paint order, each one is, or, for letters that touch in an
    /// image or are united in an outline, is a letter of.
    pub(super) from: Vec<usize>,
    /// Which of the pieces given that are centered in the area are read as letters that all lie outside it:
    /// none of `pieces` is from them. Those in an image's other ink are not listed.
    pub(super) outside: Vec<usize>,
    /// The fonts, unranked.
    pub(super) ranked: Vec<Ranked>,
    pub(super) installed: Installed,
    /// Whether a limit left shapes out, or letters that may touch or be united unread.
    pub(super) limited: bool,
}

/// [`rank_listed`] of the [`listed_faces`] for `pieces`, a part of an image that matches nothing read as
/// letters that touch ([`super::touching`]) and an outline that matches nothing as united letters
/// ([`super::united`]) where it can be. An exact match to a glyph's outside replaces all near hits for
/// that shape. `pieces` are what [`listed_pieces`] gives. With an `area`, only shapes and split letters
/// centered in it are ranked; the shapes across its edge are compared to find such letters. Only the
/// composite fonts of `d` hide installed fonts. A cancel stops it between the parts it reads.
pub(super) fn rank_pieces(
    db: &FontDb,
    d: &Document,
    (pieces, truncated): (Vec<Piece>, bool),
    script: Option<Script>,
    search_installed: bool,
    handed: Option<Installed>,
    area: Option<Rect>,
) -> Result<RankedPieces> {
    let _fonts = db.lend_document_composite_fonts(&d.composite_fonts);
    let faces = listed_faces(db, d, script);
    // The numbers the pieces have in paint order, in the order they are compared: those in the other ink last.
    let mut numbers: Vec<usize> = (0..pieces.len()).collect();
    numbers.sort_by_key(|i| pieces.get(*i).is_some_and(|pc| pc.other.is_some()));
    let (pieces, others) = inks::split(pieces);
    let count = pieces.len();
    // Those that lie across the edge of the area come after those centered in it.
    let inside = pieces.iter().filter(|pc| inks::is_centered_in(pc, area)).count();
    let (shapes, letters) = rank_paths_in(&pieces, area);
    let stroked = pieces.iter().filter(|pc| super::outside::is_stroked(pc)).map(|pc| Hit::address(&pc.path)).collect();
    let listed = Listed { shapes: &shapes, letters: &letters, stroked: &stroked };
    let (mut ranked, installed, near, spent) = rank_listed(db, faces.clone(), &listed, script, search_installed, handed)?;
    vectorcraft_doc::cancel::check()?;
    // The fonts found for the outlined shapes, which are compared with an image's letters too.
    let found: Vec<Arc<FontFace>> = installed.faces.iter().filter(|f| !faces.iter().any(|k| k.id() == f.id())).cloned().collect();
    // Stroked letters may be the outside of a glyph of the loaded fonts and of those found.
    let exact: HashSet<usize> = ranked.iter().flat_map(|font| &font.hits).filter(|hit| hit.exact).map(|hit| hit.shape).collect();
    let open = |i: usize| pieces.get(i).is_some_and(|pc| !exact.contains(&Hit::address(&pc.path)));
    let mut outsides = super::outside::read(db, &pieces, open, &faces, script)?;
    outsides.extend(super::outside::read(db, &pieces, open, &found, script)?);
    if !outsides.found.is_empty() {
        let exact = outsides.found.iter().filter_map(|(i, _)| pieces.get(*i)).map(|pc| Hit::address(&pc.path)).collect();
        remove_near_hits(&mut ranked, &exact);
    }
    for (i, glyphs) in &outsides.found {
        let Some(pc) = pieces.get(*i) else { continue };
        let _ = rank(&[&pc.path], &mut ranked, |_| glyphs.clone());
    }
    let mut fitted: Vec<super::touching::Fitted> = vec![vec![]; pieces.len()];
    let at: HashMap<usize, usize> = pieces.iter().enumerate().map(|(i, pc)| (Hit::address(&pc.path), i)).collect();
    for font in &ranked {
        for hit in &font.hits {
            if let Some(fit) = at.get(&hit.shape).and_then(|i| fitted.get_mut(*i)) {
                fit.push(super::touching::FaceFit { face: font.face.clone(), residual: hit.residual, character: hit.character });
            }
        }
    }
    let compared = || -> Vec<Arc<FontFace>> { faces.iter().chain(&found).cloned().collect() };
    let (across, across_limited) = read_across(db, d, &pieces, inside, &compared(), script, &mut fitted)?;
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let search = super::touching::Search { db, d, pieces: &pieces[..inside], fitted: &fitted[..inside], script, tolerance };
    let mut room = super::touching::Room::new(inside);
    let (mut read, left) = super::touching::read(&search, &mut room, compared)?;
    let mut limited = truncated || spent || across_limited || left;
    // Outlined letters united into one contour are read in the fonts compared, whatever their paint.
    let (united, left) = super::united::read(&super::touching::Search { tolerance: super::united::TOLERANCE, ..search }, &mut room, true, compared)?;
    // An outline across the edge of the area that was read as letters is no glyph's outside either.
    let read_as_letters = united.iter().map(|u| u.piece).chain(across.iter().map(super::touching::Touching::piece));
    limited |= left | outsides.limited_beside(&read_as_letters.collect());
    read.extend(united.into_iter().filter_map(super::united::United::into_touching));
    let other_count = others.len();
    read.extend(across.into_iter().filter(|part| {
        let fits = room.take_beside(part.centered_letters(area), other_count);
        limited |= !fits;
        fits
    }));
    let super::touching::Separated { pieces, from, matches, mut outside, .. } = super::touching::separated(pieces, read, area);
    outside.retain(|i| *i < inside);
    let other = {
        let fits = |(from, ms): (&usize, &Option<Vec<GlyphMatch>>)| match ms {
            Some(ms) => !ms.is_empty(),
            None => fitted.get(*from).is_some_and(|fit| !fit.is_empty()),
        };
        let read: Vec<bool> = from.iter().zip(&matches).map(fits).collect();
        let search = inks::Search { db, d, first: &pieces, read: &read, script, tolerance: super::image::DEFAULT_TOLERANCE, area };
        inks::read_for_list(&search, others, near, room, compared)?
    };
    limited |= other.limited;
    // A shape across the edge of the area counts only through the letters read from it.
    let across = pieces.iter().enumerate().filter(|(_, pc)| !inks::is_centered_in(pc, area)).map(|(i, _)| i);
    let left_out: HashSet<usize> = other.hidden.iter().copied().chain(across).collect();
    let gone: HashSet<usize> = left_out.iter().filter_map(|i| from.get(*i)).copied().collect();
    if !gone.is_empty() {
        for font in &mut ranked {
            font.hits.retain(|hit| at.get(&hit.shape).is_none_or(|i| !gone.contains(i)));
            font.recount();
        }
        ranked.retain(|font| font.matched > 0);
    }
    // The inside of a letter in the other ink is part of that letter, which comes after the others.
    let first = pieces.into_iter().zip(from).zip(matches).enumerate().filter(|(i, _)| !left_out.contains(i)).map(|(_, kept)| kept);
    let after = other.pieces.into_iter().zip(other.from.into_iter().map(|i| count + i)).zip(other.matches);
    let mut kept = (vec![], vec![], vec![]);
    for ((pc, from), ms) in first.chain(after) {
        kept.0.push(pc);
        kept.1.push(from);
        kept.2.push(ms);
    }
    let (pieces, from, matches) = kept;
    // The pieces lie elsewhere now. A letter read from a part matches the fonts its part is read in.
    let whole = from.iter().zip(&pieces).zip(&matches).filter(|(_, ms)| ms.is_none());
    let moved: HashMap<usize, usize> = whole.map(|((from, pc), _)| (*from, Hit::address(&pc.path))).collect();
    for hit in ranked.iter_mut().flat_map(|font| &mut font.hits) {
        if let Some(address) = at.get(&hit.shape).and_then(|i| moved.get(i)) {
            hit.shape = *address;
        }
    }
    let apart: Vec<(&BezPath, &Vec<GlyphMatch>)> = pieces.iter().zip(&matches).filter_map(|(pc, ms)| Some((&pc.path, ms.as_ref()?))).collect();
    let of: HashMap<usize, &Vec<GlyphMatch>> = apart.iter().map(|(path, ms)| (Hit::address(path), *ms)).collect();
    let letters: Vec<&BezPath> = apart.iter().map(|(path, _)| *path).collect();
    let _ = rank(&letters, &mut ranked, |path| of.get(&Hit::address(path)).map(|ms| ms.to_vec()).unwrap_or_default());
    let numbered = |of: Vec<usize>| -> Vec<usize> { of.into_iter().map(|i| numbers.get(i).copied().unwrap_or(i)).collect() };
    let (from, outside) = (numbered(from), numbered(outside));
    Ok(RankedPieces { pieces, from, outside, ranked, installed, limited })
}

/// The shapes `type.retypeFonts` and `type.retypeScan` compare for the selected `roots` of `d`, those in
/// `area` and across its edge when one is given, and whether shapes past the limits were left out.
pub(super) fn listed_pieces(d: &Document, roots: &[NodeId], area: Option<Rect>) -> Result<(Vec<Piece>, bool)> {
    let has_image = roots.iter().any(|id| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Image(_))));
    if !has_image && area.is_none() {
        return super::outline_pieces(d, roots);
    }
    let (pieces, truncated, _) = super::retype_pieces_in(d, roots, Some(super::image::DEFAULT_THRESHOLD), area)?;
    Ok((pieces, truncated))
}

/// [`rank_pieces`] of the selection, as a search made off the UI thread handed it in, or else ranked here.
pub(super) fn ranked_selection(
    s: &mut Session,
    db: &FontDb,
    script: Option<Script>,
    search_installed: bool,
    area: Option<Rect>,
) -> Result<RankedPieces> {
    let roots = super::selected_roots(s)?;
    if let Some(Matches::Fonts(ranked)) = super::installed::read(s, db, &roots, script, &Ask::Fonts { area }, search_installed) {
        return Ok(*ranked);
    }
    // Those of both commands that list fonts are alike.
    let handed = super::installed::handed(s, "type.retypeFonts", script);
    let d = &s.doc()?.doc;
    rank_pieces(db, d, listed_pieces(d, &roots, area)?, script, search_installed, handed, area)
}

/// The ids of the selected placed images that a list of fonts leaves out ([`super::images_not_read`]), as the
/// commands report them.
pub(super) fn selected_images_not_read(s: &Session, area: Option<Rect>) -> Result<Vec<u64>> {
    let roots = super::selected_roots(s)?;
    Ok(super::images_not_read(&s.doc()?.doc, &roots, area).iter().map(|id| id.0).collect())
}

pub(super) fn retype_fonts(s: &mut Session, p: &Value) -> Result<Value> {
    retype_fonts_in(s, p, FontDb::global())
}

/// [`retype_fonts`] with the fonts of `db`.
fn retype_fonts_in(s: &mut Session, p: &Value, db: &FontDb) -> Result<Value> {
    const C: &str = "type.retypeFonts";
    let count = count_param(p)?;
    let script = script_param("type.retypeFonts", p)?;
    let search_installed = super::installed::wanted(C, p)?;
    let RankedPieces { pieces, mut ranked, installed: found, limited, .. } = ranked_selection(s, db, script, search_installed, None)?;
    // A font whose glyphs match the shapes only as combining marks would retype none of them, as
    // type.retype starts no line with a mark: it is not listed.
    ranked.retain(|r| r.character);
    ranked.sort_by(|a, b| ranking((&a.face, a.matched, a.mean()), (&b.face, b.matched, b.mean())));
    let more = ranked.len() > count;
    ranked.truncate(count);
    Ok(json!({
        "fonts": ranked.iter().map(|r| json!({"family": r.face.family, "style": r.face.style, "matched": r.matched})).collect::<Vec<_>>(),
        "shapes": pieces.len(),
        "more": more,
        "imagesNotRead": selected_images_not_read(s, None)?,
        "truncated": limited,
        "installed": found.json(),
    }))
}

#[cfg(test)]
#[path = "retype_fonts_tests.rs"]
mod tests;
