//! What indexing reads from the glyphs of loaded fonts, kept from one index to the next: one
//! command compares the same fonts several times, and drawing and measuring their glyphs again
//! takes most of the time of an index.

use std::collections::HashMap;
use std::sync::MutexGuard;

use kurbo::BezPath;

use super::{NearKey, Signature, near_key, outline_hash, signatures};
use crate::{FontDb, FontFace};

/// How many glyphs' near keys a database keeps.
const KEPT_NEAR_KEYS: usize = 1 << 18;
/// How many bytes of sampled glyphs a database keeps.
const KEPT_BYTES: usize = 16 << 20;

/// A glyph as an index compares it.
#[derive(Clone)]
pub(super) struct Sampled {
    /// The sampled points and measurements used to match the glyph.
    pub(super) sig: Signature,
    /// The original glyph outline used to verify a match.
    pub(super) outline: BezPath,
    /// [`outline_hash`] of `outline`.
    pub(super) drawn: u64,
}

impl Sampled {
    /// The glyph with `outline`; `None` for one with nothing to match.
    fn new(outline: BezPath) -> Option<Sampled> {
        #[cfg(test)]
        tests::SAMPLED.set(tests::SAMPLED.get() + 1);
        let sig = signatures(&outline, false).into_iter().next()?;
        Some(Sampled { sig, drawn: outline_hash(&outline), outline })
    }

    fn bytes(&self) -> usize {
        size_of::<Sampled>() + size_of_val(self.sig.pts.as_slice()) + size_of_val(self.sig.lens.as_slice()) + size_of_val(self.outline.elements())
    }
}

/// A [`FontDb`] keeps glyphs by face and glyph ID for the generation in which it read them.
/// It keeps existing entries when new ones do not fit and clears them at the first lookup
/// for the new generation after the fonts change.
#[derive(Default)]
pub(crate) struct KeptGlyphs {
    generation: u64,
    near: HashMap<(u32, u32), Option<NearKey>>,
    sampled: HashMap<(u32, u32), Sampled>,
    bytes: usize,
}

impl KeptGlyphs {
    fn keep_near(&mut self, at: (u32, u32), key: Option<NearKey>, most: usize) {
        if self.near.len() < most {
            self.near.insert(at, key);
        }
    }

    fn keep(&mut self, at: (u32, u32), glyph: &Sampled, most: usize) {
        let bytes = self.bytes + glyph.bytes();
        if bytes <= most && !self.sampled.contains_key(&at) {
            self.sampled.insert(at, glyph.clone());
            self.bytes = bytes;
        }
    }
}

/// The glyphs of one face, read past the outline cache.
pub(super) struct FaceGlyphs<'a> {
    db: &'a FontDb,
    face: &'a FontFace,
    /// The database generation the glyphs are kept for; `None` for a face read for one search, whose
    /// glyphs are not kept.
    generation: Option<u64>,
}

impl<'a> FaceGlyphs<'a> {
    /// Sets up glyph lookups for a face. An `unloaded` face is used for one search and its glyphs are not kept.
    pub(super) fn new(db: &'a FontDb, face: &'a FontFace, unloaded: bool) -> Self {
        FaceGlyphs { db, face, generation: (!unloaded).then(|| db.own_generation()) }
    }

    /// The [`near_key`] of glyph `gid`, whose outline is `drawn` when it was drawn already. An outline
    /// drawn for it is left in `drawn`.
    pub(super) fn near_key(&self, gid: u32, drawn: &mut Option<BezPath>) -> Option<NearKey> {
        let at = (self.face.id(), gid);
        if let Some(key) = self.kept().and_then(|k| k.near.get(&at).copied()) {
            return key;
        }
        let key = near_key(drawn.get_or_insert_with(|| self.db.outline_uncached(self.face, gid)));
        if let Some(mut k) = self.kept() {
            k.keep_near(at, key, KEPT_NEAR_KEYS);
        }
        key
    }

    /// Glyph `gid` as an index compares it, with its outline when that was `drawn` already; `None` for one
    /// with nothing to match.
    pub(super) fn sampled(&self, gid: u32, drawn: Option<BezPath>) -> Option<Sampled> {
        let at = (self.face.id(), gid);
        if let Some(glyph) = self.kept().and_then(|k| k.sampled.get(&at).cloned()) {
            return Some(glyph);
        }
        let glyph = Sampled::new(drawn.unwrap_or_else(|| self.db.outline_uncached(self.face, gid)))?;
        if let Some(mut k) = self.kept() {
            k.keep(at, &glyph, KEPT_BYTES);
        }
        Some(glyph)
    }

    /// The glyphs the database keeps; `None` when this face keeps none, or when the fonts have changed
    /// since it was read.
    fn kept(&self) -> Option<MutexGuard<'a, KeptGlyphs>> {
        let generation = self.generation?;
        let mut k = self.db.kept_glyphs.lock().unwrap_or_else(|e| e.into_inner());
        if generation != self.db.own_generation() {
            return None;
        }
        if k.generation != generation {
            *k = KeptGlyphs { generation, ..Default::default() };
        }
        Some(k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// How many glyphs were sampled on this thread.
        pub(super) static SAMPLED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn the_glyphs_of_a_loaded_face_are_read_once() {
        let db = FontDb::with_font_dirs(vec![]);
        let _steady = crate::test_fonts::steady_fonts(&db);
        let face = db.face("Source Sans 3", "Regular").unwrap();
        let gid = face.glyph_for('g');
        let outline = db.outline_uncached(&face, gid);
        let samples = |unloaded: bool| {
            SAMPLED.set(0);
            for _ in 0..2 {
                let glyphs = FaceGlyphs::new(&db, &face, unloaded);
                let glyph = glyphs.sampled(gid, None).unwrap();
                assert_eq!(glyph.outline, outline);
                assert_eq!(glyph.drawn, outline_hash(&outline));
                assert_eq!(glyphs.near_key(gid, &mut None), near_key(&outline));
            }
            SAMPLED.get()
        };
        assert_eq!(samples(false), 1, "a loaded face");
        assert_eq!(samples(true), 2, "a face read for one search");
        // A kept near key needs no outline.
        let mut drawn = None;
        FaceGlyphs::new(&db, &face, false).near_key(gid, &mut drawn);
        assert_eq!(drawn, None);
    }

    #[test]
    fn a_font_change_lets_the_kept_glyphs_go() {
        let db = FontDb::with_font_dirs(vec![]);
        let _steady = crate::test_fonts::steady_fonts(&db);
        let face = db.face("Source Sans 3", "Regular").unwrap();
        let gid = face.glyph_for('g');
        let now = FaceGlyphs::new(&db, &face, false);
        now.sampled(gid, None).unwrap();
        // Glyphs read before a font change are neither found nor kept after it.
        let before = FaceGlyphs { generation: now.generation.map(|g| g.wrapping_sub(1)), ..FaceGlyphs::new(&db, &face, false) };
        SAMPLED.set(0);
        before.sampled(gid, None).unwrap();
        assert_eq!(SAMPLED.get(), 1);
        db.kept_glyphs.lock().unwrap().generation = before.generation.unwrap();
        now.sampled(gid, None).unwrap();
        assert_eq!(SAMPLED.get(), 2);
    }

    #[test]
    fn near_keys_stay_kept_when_new_ones_do_not_fit() {
        let db = FontDb::with_font_dirs(vec![]);
        let _steady = crate::test_fonts::steady_fonts(&db);
        let face = db.face("Source Sans 3", "Regular").unwrap();
        let glyphs = FaceGlyphs::new(&db, &face, false);
        let at = |ch| (face.id(), face.glyph_for(ch));
        let key = near_key(&db.outline_uncached(&face, at('g').1)).unwrap();
        {
            let mut kept = glyphs.kept().unwrap();
            kept.keep_near(at('g'), Some(key), 2);
            kept.keep_near(at(' '), None, 2);
            kept.keep_near(at('a'), Some(key), 2);
            assert!(!kept.near.contains_key(&at('a')));
        }
        for (ch, expected) in [('g', Some(key)), (' ', None)] {
            let mut drawn = None;
            assert_eq!(glyphs.near_key(at(ch).1, &mut drawn), expected);
            assert_eq!(drawn, None, "the outline for {ch:?} was drawn");
        }
    }

    #[test]
    fn the_bytes_of_the_kept_glyphs_are_bounded() {
        let square = Sampled::new(kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, 10.0, 10.0), 0.1)).unwrap();
        let mut kept = KeptGlyphs::default();
        let most = 2 * square.bytes();
        for gid in [0, 0, 1, 2] {
            kept.keep((7, gid), &square, most);
        }
        assert_eq!(kept.bytes, most);
        let mut glyphs: Vec<u32> = kept.sampled.keys().map(|k| k.1).collect();
        glyphs.sort_unstable();
        assert_eq!(glyphs, [0, 1]);
    }
}
