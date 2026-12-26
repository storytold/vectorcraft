//! The letters traced from placed images in a search of the installed fonts: what a face read for
//! the search is compared with, and which of the faces that match load. A traced letter is hardly
//! ever exactly a glyph, so its matches are near ones, and look-alike fonts match some of the
//! letters too. So every file within the limits is read, and the faces that match the most letters,
//! the closest first, load once they are all read. A few letters are enough to tell the fonts apart:
//! the search retains bounded glyph alternatives per letter for each face it loads.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use kurbo::BezPath;
use vectorcraft_doc::NodeId;
use vectorcraft_text::retype::{GlyphMatch, NearKey, RetypeIndex, Script, is_plain, near_key, shape_key};
use vectorcraft_text::{FontDb, FontFace};

use super::super::{closest_character, keep_letter_fits, starts_line, traced_painted};
use super::{Installed, LetterMatches, load, remember};
use crate::Result;

/// The letters each face is compared with, at most.
const COMPARED: usize = 8;
/// The outlines of a face that a letter of one contour is fitted to, at most: those closest to it
/// in proportion. A letter of more contours, which its proportions tell better and which takes more
/// comparisons, is fitted to that many divided by its contours.
const OUTLINES: usize = 24;

/// The outlines of a face that a letter of `key` is fitted to, at most ([`OUTLINES`]).
pub(in crate::cmd::retype) fn outline_limit(key: NearKey) -> usize {
    (OUTLINES / key.contours.max(1)).max(1)
}

/// The matching faces kept while the files are read, at most: the best ones.
const KEPT: usize = 32;
/// The bytes of the files of the faces kept, at most: a face holds its file's bytes until it loads or
/// is dropped. The best face is kept whatever its file holds.
const KEPT_BYTES: u64 = 256 << 20;
/// Fewer point comparisons than this left do not fit one more outline.
const LEAST_WORK: u64 = 1 << 16;
/// Two letters whose [`near_key`]s are this close in their area-to-squared-length ratio, relative to
/// the larger, are taken for the same letter.
const SAME: f64 = 0.03;

/// The traced letters a search compares, and the faces read that match them.
pub(in crate::cmd::retype) struct Letters<'a> {
    /// The letters compared, each with its near key: at most [`COMPARED`].
    chosen: Vec<(Sample<'a>, NearKey)>,
    keys: BTreeSet<u64>,
    tolerance: f64,
    /// For a list of fonts: every face that matches a letter is found, rather than those that match
    /// a letter no better face matches.
    every: bool,
    /// The point comparisons left.
    work: u64,
    /// The best [`KEPT`] faces so far, the best first.
    kept: Vec<Kept>,
}

/// The position of a traced letter and the image it comes from.
#[derive(Clone, Copy)]
pub(in crate::cmd::retype) struct Sample<'a> {
    pub(in crate::cmd::retype) slot: usize,
    pub(in crate::cmd::retype) path: &'a BezPath,
    pub(in crate::cmd::retype) image: NodeId,
    pub(in crate::cmd::retype) only: bool,
}

/// A face read that matches some of the letters, not loaded.
struct Kept {
    face: Arc<FontFace>,
    /// The bytes of its file.
    bytes: u64,
    /// For each letter compared, the verified glyphs in match order.
    hits: Vec<Vec<GlyphMatch>>,
    checked: Vec<usize>,
    qualifying: Vec<bool>,
}

impl Kept {
    /// How many letters it matches, and their mean leftover distance.
    fn rank(&self) -> (usize, f64) {
        let hits = self.hits.iter().zip(&self.qualifying).filter(|(_, qualifies)| **qualifies).filter_map(|(hit, _)| closest_character(hit));
        let matched = hits.clone().count();
        (matched, hits.map(|m| m.residual).sum::<f64>() / matched.max(1) as f64)
    }
}

impl<'a> Letters<'a> {
    /// [`Self::sample`] of `paths`, taken as letters of one image.
    pub(in crate::cmd::retype) fn new(paths: &[&'a BezPath], tolerance: f64, every: bool) -> Self {
        Self::sample(paths.iter().enumerate().map(|(slot, path)| Sample { slot, path, image: NodeId(0), only: false }), tolerance, every)
    }

    /// Compare non-plain letters with near keys, preferring fewer contours and distinct shapes.
    /// For conversion, reserve two slots when first sampling a multi-letter image. Skip that
    /// image when it has only one keyed letter or only one slot remains.
    pub(in crate::cmd::retype) fn sample(samples: impl Iterator<Item = Sample<'a>>, tolerance: f64, every: bool) -> Self {
        let mut chosen = vec![];
        let mut again = vec![];
        if tolerance > 0.0 {
            let mut keyed: Vec<_> = samples.filter(|s| !is_plain(s.path)).filter_map(|s| near_key(s.path).map(|key| (s, key))).collect();
            keyed.sort_by_key(|(_, key)| key.contours);
            let mut distinct: Vec<NearKey> = vec![];
            for (sample, key) in keyed {
                let same = |k: &NearKey| k.contours == key.contours && (k.compact - key.compact).abs() <= SAME * k.compact.max(key.compact);
                if distinct.iter().any(same) {
                    again.push((sample, key));
                } else {
                    if distinct.len() < COMPARED {
                        distinct.push(key);
                    }
                    chosen.push((sample, key));
                }
            }
        }
        chosen.append(&mut again);
        let chosen = if every { chosen.into_iter().take(COMPARED).collect() } else { paired(chosen) };
        let keys = chosen.iter().filter_map(|(sample, _)| shape_key(sample.path)).collect();
        Letters { chosen, keys, tolerance, every, work: 0, kept: vec![] }
    }

    /// Whether there is no letter to compare.
    pub(in crate::cmd::retype) fn is_empty(&self) -> bool {
        self.chosen.is_empty()
    }

    /// Start with `work` point comparisons to make in all.
    pub(super) fn allow(&mut self, work: u64) {
        self.work = work;
    }

    /// Whether no more face can be compared: there is no letter, or the comparisons are used up.
    pub(super) fn spent(&self) -> bool {
        self.is_empty() || self.work < LEAST_WORK
    }

    /// Compare `face`, read for the search from a file of `bytes` bytes and not loaded, with the
    /// letters: the characters of `script` alone when one is given. The face is kept when it matches
    /// enough of them and is among the best [`KEPT`], within [`KEPT_BYTES`]. Returns whether the
    /// face has no candidate outlines or every sampled comparison finishes within the allowance.
    pub(super) fn compare(&mut self, db: &FontDb, face: &Arc<FontFace>, bytes: u64, script: Option<Script>) -> bool {
        let near: Vec<NearKey> = self.chosen.iter().map(|(_, key)| *key).collect();
        let index = RetypeIndex::build_unloaded_near(db, face.clone(), &self.keys, &near, script);
        if index.is_empty() {
            return true;
        }
        let mut hits = vec![];
        let mut checked = vec![];
        for (sample, key) in &self.chosen {
            if self.work < LEAST_WORK {
                break;
            }
            let (found, complete) = index.near_matches_closest(sample.path, self.tolerance, outline_limit(*key), &mut self.work);
            if complete {
                checked.push(sample.slot);
            }
            let mut glyphs = traced_painted(&index, found, sample.path, self.tolerance);
            keep_letter_fits(&mut glyphs);
            hits.push(glyphs);
        }
        let complete = checked.len() == self.chosen.len();
        let qualifying = self.qualifying(&hits);
        if !qualifying.contains(&true) {
            return complete;
        }
        self.kept.push(Kept { face: face.clone(), bytes, hits, checked, qualifying });
        // The faces read first stay first among those that match as well.
        self.kept.sort_by(|a, b| {
            let ((matched_a, mean_a), (matched_b, mean_b)) = (a.rank(), b.rank());
            matched_b.cmp(&matched_a).then(mean_a.total_cmp(&mean_b))
        });
        self.kept.truncate(KEPT);
        // The faces of one file share its bytes.
        let (mut held, mut files) = (0u64, HashSet::new());
        self.kept.retain(|k| {
            let path = k.face.path().map(Path::to_path_buf);
            let more = if path.is_some() && files.contains(&path) { 0 } else { k.bytes };
            let fits = held == 0 || held.saturating_add(more) <= KEPT_BYTES;
            if fits {
                held = held.saturating_add(more);
                files.insert(path);
            }
            fits
        });
        complete
    }

    /// Only hits in qualifying images count toward rank or cover a letter when loading.
    fn qualifying(&self, hits: &[Vec<GlyphMatch>]) -> Vec<bool> {
        let character = |hit: &[GlyphMatch]| hit.iter().any(starts_line);
        let mut counts = HashMap::new();
        for ((sample, _), hit) in self.chosen.iter().zip(hits) {
            if character(hit) {
                *counts.entry(sample.image).or_insert(0usize) += 1;
            }
        }
        self.chosen
            .iter()
            .zip(hits)
            .map(|((sample, _), hit)| character(hit) && (self.every || sample.only || counts.get(&sample.image).is_some_and(|n| *n >= 2)))
            .collect()
    }

    /// Load the faces kept, the best first, and add those `listed` accepts to `out`, up to `faces`
    /// faces in all: for a list every one, and otherwise those that match a letter no face loaded
    /// before matches. A face whose file was written again since it was read, or whose names another
    /// loaded face has, is not found. A cancel loads none.
    pub(super) fn load(self, db: &FontDb, out: &mut Installed, faces: usize, listed: &dyn Fn(&FontFace) -> bool) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        vectorcraft_doc::cancel::check()?;
        out.letter_tolerance = self.tolerance;
        let mut covered = vec![false; self.chosen.len()];
        for Kept { face, hits, checked, qualifying, .. } in self.kept {
            if out.faces.len() >= faces {
                break;
            }
            if !self.every && !qualifying.iter().zip(&covered).any(|(qualifies, covered)| *qualifies && !covered) {
                continue;
            }
            let as_read = db.read_face_as_loaded(&face).is_some_and(|loaded| loaded.id() == face.id());
            if !as_read || load(db, std::slice::from_ref(&face), std::slice::from_ref(&face)).is_err() {
                continue;
            }
            for (covered, qualifies) in covered.iter_mut().zip(qualifying) {
                *covered |= qualifies;
            }
            // A face `listed` turns down (another version shadows it) is not compared ahead of others.
            if listed(&face) {
                remember(db, &face);
                let glyphs = self
                    .chosen
                    .iter()
                    .zip(hits)
                    .flat_map(|((sample, _), hit)| hit.into_iter().map(move |glyph| (sample.slot, glyph)))
                    .collect();
                let incomplete = checked.len() < self.chosen.len();
                out.letter_matches.push(LetterMatches { face: face.id(), checked, incomplete, glyphs });
                if !out.faces.iter().any(|f| f.id() == face.id()) {
                    out.faces.push(face);
                }
            }
        }
        Ok(())
    }
}

/// Fill the sample in priority order, admitting a new multi-letter image as a pair.
fn paired(ranked: Vec<(Sample<'_>, NearKey)>) -> Vec<(Sample<'_>, NearKey)> {
    let mut pending: VecDeque<_> = ranked.into();
    let mut chosen = Vec::new();
    let mut images = HashSet::new();
    while chosen.len() < COMPARED {
        let Some(entry) = pending.pop_front() else { break };
        let sample = entry.0;
        if sample.only || images.contains(&sample.image) {
            chosen.push(entry);
        } else if chosen.len() + 1 < COMPARED
            && let Some(second) = pending.iter().position(|(s, _)| s.image == sample.image).and_then(|i| pending.remove(i))
        {
            images.insert(sample.image);
            chosen.extend([entry, second]);
        }
    }
    chosen
}
