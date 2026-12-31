//! Coverage of installed font files across fallback searches. A file is not read again to look for
//! a character it lacks while its coverage is kept. Coverage is kept only for files within the
//! limits, read whole, and with a modification time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use craft_font_cmap::CharacterMap;
use unicode_script::Script;

use super::face::FileStamp;
use super::gsub::lists_gsub_script;
use super::names::SHAPED_SCRIPTS;
use super::scan::MAX_FACES;

/// The most mappings read from the faces of one font file. A face maps at most all of Unicode (1.1
/// million characters). A file with more is read again for each character.
const MAX_FILE_CODES: usize = 1 << 22;

/// The most ranges (8 bytes each) kept for all files together. A file whose ranges no longer fit is
/// read again for each character.
const MAX_KEPT_RANGES: usize = 1 << 20;

/// The faces of the font file `data`, each once: a face's named instances share its tables.
fn faces(data: &[u8]) -> impl Iterator<Item = skrifa::FontRef<'_>> {
    skrifa::FontRef::fonts(data).take(MAX_FACES as usize).flatten()
}

fn script_tags(script: Script) -> &'static [&'static [u8; 4]] {
    SHAPED_SCRIPTS.iter().find(|(s, _)| *s == script).map_or(&[], |(_, tags)| *tags)
}

/// Does the file have a readable face?
pub(super) fn file_has_face(data: &[u8]) -> bool {
    faces(data).next().is_some()
}

/// Does one face have a glyph for `c` and list `script` in `GSUB` when given?
pub(super) fn file_covers(data: &[u8], c: char, script: Option<Script>) -> bool {
    let tags = script.map(script_tags);
    faces(data).any(|font| CharacterMap::new(&font).map(c).is_some() && tags.is_none_or(|tags| lists_gsub_script(&font, tags)))
}

/// Does a face in the font file `data` list `script` in its `GSUB` table?
pub(super) fn file_shapes(data: &[u8], script: Script) -> bool {
    let tags = script_tags(script);
    faces(data).any(|font| lists_gsub_script(&font, tags))
}

/// What the faces of one font file cover.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct FileCoverage {
    /// The code points with a glyph, as sorted, disjoint inclusive ranges.
    ranges: Vec<(u32, u32)>,
    /// The scripts of [`SHAPED_SCRIPTS`] that a face lists in its `GSUB` table.
    scripts: Vec<Script>,
}

impl FileCoverage {
    /// For the font files `fonts`, all read from one file; `None` when their faces have more than
    /// [`MAX_FILE_CODES`] mappings.
    pub(super) fn of(fonts: &[Vec<u8>]) -> Option<Self> {
        Self::of_with_limit(fonts, MAX_FILE_CODES)
    }

    fn of_with_limit(fonts: &[Vec<u8>], max_codes: usize) -> Option<Self> {
        let mut codes = 0usize;
        let mut ranges: Vec<(u32, u32)> = vec![];
        for font in fonts.iter().flat_map(|data| faces(data)) {
            let map = CharacterMap::new(&font);
            // A symbol font answers for low codes that its mappings do not list, and the mappings
            // leave out U+10FFFF.
            let unlisted = (0..=u32::from(u8::MAX)).chain([u32::from(char::MAX)]).filter(|&code| map.map(code).is_some());
            for code in unlisted.chain(map.mappings().map(|(code, _)| code)) {
                codes += 1;
                if codes > max_codes {
                    return None;
                }
                match ranges.last_mut() {
                    Some((low, high)) if (*low..=high.saturating_add(1)).contains(&code) => *high = code.max(*high),
                    _ => ranges.push((code, code)),
                }
            }
        }
        let scripts = SHAPED_SCRIPTS.iter().map(|(script, _)| *script).filter(|&script| fonts.iter().any(|data| file_shapes(data, script)));
        Some(Self { ranges: merged(ranges), scripts: scripts.collect() })
    }

    /// Does a face of the file have a glyph for `c`?
    pub(super) fn covers(&self, c: char) -> bool {
        let c = u32::from(c);
        let at = self.ranges.partition_point(|&(_, high)| high < c);
        self.ranges.get(at).is_some_and(|&(low, _)| low <= c)
    }

    /// Does a face of the file list `script`, one of [`SHAPED_SCRIPTS`], in its `GSUB` table?
    pub(super) fn shapes(&self, script: Script) -> bool {
        self.scripts.contains(&script)
    }
}

/// The inclusive `ranges` (any order, overlaps allowed) sorted, with those that touch joined.
fn merged(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.sort_unstable();
    let mut out: Vec<(u32, u32)> = vec![];
    for (low, high) in ranges {
        match out.last_mut() {
            Some((_, last)) if low <= last.saturating_add(1) => *last = high.max(*last),
            _ => out.push((low, high)),
        }
    }
    out
}

/// The [`FileCoverage`] of the installed font files searched so far, at most [`MAX_KEPT_RANGES`]
/// ranges in all.
#[derive(Default)]
pub(super) struct KeptCoverage {
    /// By file, with the file's stamp from just before it was read.
    files: HashMap<PathBuf, (FileStamp, Arc<FileCoverage>)>,
    /// The ranges held in `files`, and one more for each file.
    held: usize,
    /// The files past a limit, with their stamps: their coverage is not made again until a rescan.
    declined: HashMap<PathBuf, FileStamp>,
    /// The font files read by the searches.
    #[cfg(test)]
    pub(super) reads: usize,
}

impl KeptCoverage {
    /// The coverage kept for the file at `path` when it had `stamp`.
    pub(super) fn get(&self, path: &Path, stamp: Option<FileStamp>) -> Option<Arc<FileCoverage>> {
        self.files.get(path).filter(|(kept, _)| Some(*kept) == stamp).map(|(_, coverage)| coverage.clone())
    }

    /// Would coverage read from the file at `path` with `stamp` be new here? Not when it is kept or
    /// was past a limit, or for a file without a modification time, whose replacement by a file of
    /// the same size would not show.
    pub(super) fn wants(&self, path: &Path, stamp: Option<FileStamp>) -> bool {
        stamp.is_some_and(|(_, modified)| modified.is_some()) && self.get(path, stamp).is_none() && self.declined.get(path).copied() != stamp
    }

    /// Keeps `coverage`, read from the file at `path` when it had `stamp`, in place of what was kept
    /// for it, when it is wanted ([`Self::wants`]). A file past the total, or past
    /// [`MAX_FILE_CODES`] (`None`), is remembered as such.
    pub(super) fn keep(&mut self, path: PathBuf, stamp: Option<FileStamp>, coverage: Option<FileCoverage>) {
        self.keep_within(path, stamp, coverage, MAX_KEPT_RANGES);
    }

    fn keep_within(&mut self, path: PathBuf, stamp: Option<FileStamp>, coverage: Option<FileCoverage>, most: usize) {
        let Some(stamp) = stamp.filter(|_| self.wants(&path, stamp)) else { return };
        if let Some((_, old)) = self.files.remove(&path) {
            self.held = self.held.saturating_sub(old.ranges.len() + 1);
        }
        self.declined.remove(&path);
        match coverage.map(|coverage| (self.held + coverage.ranges.len() + 1, coverage)).filter(|(held, _)| *held <= most) {
            Some((held, coverage)) => {
                self.held = held;
                self.files.insert(path, (stamp, Arc::new(coverage)));
            }
            None => {
                self.declined.insert(path, stamp);
            }
        }
    }

    /// Forgets all coverage and limit decisions after a rescan.
    pub(super) fn clear(&mut self) {
        self.files.clear();
        self.held = 0;
        self.declined.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fonts::{
        MATRA_FAMILY, MacTables, VARIABLE_FAMILY, limited_font, mac_family, mac_font, matra_font, name_table, remapped_source_sans, variable_font,
        with_tables,
    };
    use crate::{FALLBACK_FAMILY, FontDb};

    /// A folder of its own, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str, files: &[(&str, Vec<u8>)]) -> Self {
            let dir = std::env::temp_dir().join(format!("vc-file-coverage-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            for (name, bytes) in files {
                std::fs::write(dir.join(name), bytes).unwrap();
            }
            Self(dir)
        }

        /// A database with this folder's fonts as the installed ones and no others, cataloged.
        fn db(&self) -> FontDb {
            let db = FontDb::with_font_dirs(vec![self.0.clone()]);
            let _ = db.bundled.set(());
            db.ensure_catalog();
            db.load_system_fonts();
            db
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The font files the searches of `db` have read.
    fn reads(db: &FontDb) -> usize {
        db.sys.lock().unwrap().coverage.reads
    }

    /// A font that maps only `characters`, to the letter a.
    fn only(family: &str, characters: &str) -> Vec<u8> {
        let mapping: Vec<(char, char)> = characters.chars().map(|c| (c, 'a')).collect();
        remapped_source_sans(family, &format!("{}-Regular", family.replace(' ', "")), &mapping).expect("the test font builds")
    }

    #[test]
    fn ranges_join_where_they_touch() {
        assert_eq!(merged(vec![(9, 9), (1, 2), (2, 3), (5, 5), (4, 4), (12, 20), (13, 14)]), [(1, 5), (9, 9), (12, 20)]);
        let coverage = FileCoverage { ranges: vec![(0x41, 0x43), (0x45, 0x45)], scripts: vec![] };
        let covered: String = ('@'..='F').filter(|&c| coverage.covers(c)).collect();
        assert_eq!(covered, "ABCE");
    }

    /// The kept coverage answers as the font's own character map does, the last code point and the
    /// low codes of a font included.
    #[test]
    fn coverage_agrees_with_the_character_map() {
        let font = only("Coverage Ends", "AZ\u{10FFFF}");
        let coverage = FileCoverage::of(std::slice::from_ref(&font)).expect("few characters");
        for c in ['A', 'B', 'Z', '\u{E000}', '\u{10FFFE}', '\u{10FFFF}'] {
            assert_eq!(coverage.covers(c), file_covers(&font, c, None), "{c:?}");
        }
        assert!(coverage.covers('\u{10FFFF}'));
        assert!(coverage.scripts.is_empty(), "{:?}", coverage.scripts);

        // A Windows symbol cmap with one format 4 subtable mapping U+F041 to glyph 1.
        let cmap = [0u16, 1, 3, 0, 0, 12, 4, 32, 0, 4, 4, 1, 0, 0xF041, 0xFFFF, 0, 0xF041, 0xFFFF, 0x0FC0, 1, 0, 0]
            .into_iter()
            .flat_map(u16::to_be_bytes)
            .collect();
        let symbol = with_tables(&font, &[(b"cmap", Some(cmap))]).unwrap();
        let coverage = FileCoverage::of(std::slice::from_ref(&symbol)).expect("few characters");
        for (c, covered) in [('A', true), ('\u{F041}', true), ('B', false)] {
            assert_eq!(file_covers(&symbol, c, None), covered, "{c:?}");
            assert_eq!(coverage.covers(c), covered, "{c:?}");
        }

        let matra = FileCoverage::of(&[matra_font().unwrap()]).expect("few characters");
        assert_eq!(matra.scripts, [Script::Devanagari]);
    }

    #[test]
    fn coverage_is_built_up_to_the_mapping_limit() {
        let fonts = [only("Coverage Limit", "\u{E123}\u{E125}")];
        assert_eq!(FileCoverage::of_with_limit(&fonts, 1), None);
        assert_eq!(FileCoverage::of_with_limit(&fonts, 2), Some(FileCoverage { ranges: vec![(0xE123, 0xE123), (0xE125, 0xE125)], scripts: vec![] }));
    }

    /// The named instances of a variable font share one character map, which is read once.
    #[test]
    fn a_font_with_named_instances_is_read_as_one_face() {
        let font = variable_font().unwrap();
        let instances = super::super::scan::enumerate_faces(&font).len();
        assert!(instances > 1, "{instances} instances");
        assert_eq!(faces(&font).count(), 1);
        let dir = TempDir::new("instances", &[("Variable.ttf", font)]);
        let db = dir.db();
        assert!(!db.system_fallback('\u{E200}'));
        assert_eq!(reads(&db), 1);
        assert!(db.system_fallback('A'), "a character of the variable font is found after one it lacks");
        assert_eq!(db.fallback_for('A', 0).unwrap().family, VARIABLE_FAMILY);
    }

    #[test]
    fn a_file_is_not_read_again_for_a_character_it_lacks() {
        let dir = TempDir::new("reads", &[("One.ttf", only("Coverage One", "\u{E123}")), ("Two.ttf", only("Coverage Two", "\u{E124}"))]);
        let db = dir.db();
        assert!(!db.system_fallback('\u{E200}'));
        assert_eq!(reads(&db), 2);
        assert!(!db.system_fallback('\u{E201}'));
        assert_eq!(reads(&db), 2, "what the files cover was kept");
        assert!(db.system_fallback('\u{E124}'));
        assert_eq!(reads(&db), 3, "only the file with the character is read");
        // Replace the font with one that has the same stamp.
        let path = dir.0.join("One.ttf");
        let stamp = super::super::face::file_stamp(&path).unwrap();
        std::fs::write(&path, only("Coverage One", "\u{E200}")).unwrap();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_times(std::fs::FileTimes::new().set_modified(stamp.1.unwrap())).unwrap();
        assert_eq!(super::super::face::file_stamp(&path), Some(stamp));
        std::fs::remove_file(dir.0.join("Two.ttf")).unwrap();
        db.load_system_fonts();
        assert!(db.sys.lock().unwrap().coverage.files.is_empty());
        assert_eq!(reads(&db), 3);
        assert!(db.system_fallback('\u{E200}'));
        assert_eq!(reads(&db), 4);
        assert_eq!(db.fallback_for('\u{E200}', 0).unwrap().family, "Coverage One");
    }

    /// A Mac Roman table's characters are kept by their Unicode code points.
    #[test]
    fn a_mac_roman_font_is_found_after_a_search_for_a_character_it_lacks() {
        let dir = TempDir::new("mac-roman", &[("Mac.ttf", mac_font(MacTables::RomanFormat6).unwrap())]);
        let db = dir.db();
        assert!(!db.system_fallback('\u{416}'));
        assert!(db.system_fallback('é'));
        assert_eq!(db.fallback_for('é', 0).unwrap().family, mac_family(MacTables::RomanFormat6));
    }

    /// A folder takes the cataloged font's place, so the file has metadata but cannot be read. It
    /// is not kept as a font that covers nothing.
    #[test]
    fn a_file_that_could_not_be_read_is_found_after_a_rescan() {
        let font = only("Coverage Later", "\u{E123}");
        let dir = TempDir::new("unreadable", &[("Later.ttf", font.clone())]);
        let db = dir.db();
        let path = dir.0.join("Later.ttf");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(!db.system_fallback('\u{E123}'));
        assert!(db.sys.lock().unwrap().coverage.files.is_empty());
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, font).unwrap();
        db.load_system_fonts();
        assert!(db.system_fallback('\u{E123}'));
    }

    #[test]
    fn coverage_is_kept_up_to_a_total() {
        let modified = Some(std::time::SystemTime::UNIX_EPOCH);
        let (first, changed) = (Some((1, modified)), Some((2, modified)));
        let of = |count: u32| Some(FileCoverage { ranges: (0..count).map(|i| (3 * i, 3 * i)).collect(), scripts: vec![] });
        let (a, b) = (Path::new("a"), Path::new("b"));
        let mut kept = KeptCoverage::default();
        kept.keep_within(a.into(), first, of(4), 10);
        kept.keep_within(b.into(), first, of(5), 10);
        assert!(kept.get(a, first).is_some());
        assert!(kept.get(b, first).is_none(), "past the total");
        assert!(!kept.wants(b, first), "it is not made again");
        assert!(kept.get(a, changed).is_none() && kept.wants(a, changed), "the file changed");
        kept.keep_within(a.into(), changed, of(1), 10);
        kept.keep_within(b.into(), changed, of(5), 10);
        assert_eq!(kept.held, 8, "the smaller coverage of a replaces the first");
        kept.keep_within(a.into(), first, None, 10);
        assert!(!kept.wants(a, first), "a file with too many characters");
        kept.clear();
        assert!(kept.files.is_empty());
        assert_eq!(kept.held, 0);
        assert!(kept.wants(b, changed));
        assert!(kept.wants(a, first), "a rescan looks again");
        assert!(!kept.wants(a, Some((1, None))), "a file without a modification time");
    }

    /// The installed font that shapes Devanagari is found though a loaded one has the letter, and
    /// when the searches that only look for a better font are used up, a character that no loaded
    /// font has is still found.
    #[test]
    fn an_installed_font_that_shapes_the_script_is_found() {
        let dir = TempDir::new("shaping", &[("Matra.ttf", matra_font().unwrap()), ("Rare.ttf", only("Coverage Rare", "\u{E123}"))]);
        let db = dir.db();
        assert_eq!(db.add_font(only("Unshaped Loaded", "क")), 1);
        db.sys.lock().unwrap().shaping_searches = super::super::names::MAX_FILE_SEARCHES;
        assert_eq!(db.fallback_for('क', 0).unwrap().family, "Unshaped Loaded");
        assert_eq!(db.fallback_for('\u{E123}', 0).unwrap().family, "Coverage Rare");
        db.sys.lock().unwrap().shaping_searches = 0;
        assert_eq!(db.fallback_for('क', 0).unwrap().family, MATRA_FAMILY);
    }

    /// When no installed font shapes the script, that is looked for once and not for each letter,
    /// and again after a rescan.
    #[test]
    fn a_script_no_installed_font_shapes_is_searched_for_once() {
        let dir = TempDir::new("unshaped", &[("Plain.ttf", only("Unshaped Installed", "कखग"))]);
        let db = dir.db();
        assert_eq!(db.add_font(only("Unshaped Loaded", "कखग")), 1);
        for c in ['क', 'ख', 'ग'] {
            assert_eq!(db.fallback_for(c, 0).unwrap().family, "Unshaped Loaded");
            assert_eq!((reads(&db), db.sys.lock().unwrap().shaping_searches), (1, 1), "{c}");
        }
        assert!(!db.is_loaded("Unshaped Installed"), "a font that would not be used is not loaded");
        std::fs::write(dir.0.join("Matra.ttf"), matra_font().unwrap()).unwrap();
        db.load_system_fonts();
        assert_eq!(db.fallback_for('क', 0).unwrap().family, MATRA_FAMILY);
    }

    /// An installed font that shapes the script but lacks one letter is still found for another.
    #[test]
    fn a_letter_the_shaping_font_lacks_does_not_end_the_search_for_the_script() {
        let dir = TempDir::new("partial", &[("Matra.ttf", matra_font().unwrap())]);
        let db = dir.db();
        assert_eq!(db.add_font(only("Unshaped Loaded", "कख")), 1);
        assert_eq!(db.fallback_for('ख', 0).unwrap().family, "Unshaped Loaded");
        assert_eq!(db.fallback_for('क', 0).unwrap().family, MATRA_FAMILY);
    }

    #[test]
    fn an_installed_face_must_cover_the_letter_and_shape_its_script() {
        let collection = crate::tests::sysfonts::collection(&[matra_font().unwrap(), only("Unshaped Collection", "ख")]);
        let dir = TempDir::new("split-coverage", &[("Split.ttc", collection)]);
        let db = dir.db();
        assert_eq!(db.add_font(only("Unshaped Loaded", "ख")), 1);
        assert_eq!(db.fallback_for('ख', 0).unwrap().family, "Unshaped Loaded");
        assert!(!db.is_loaded("Unshaped Collection"));
    }

    #[test]
    fn a_shaping_face_takes_precedence_over_the_unshaped_fallback_family() {
        let db = FontDb::empty();
        assert_eq!(db.add_font(only(FALLBACK_FAMILY, "क")), 1);
        assert_eq!(db.add_font(only("Unshaped Loaded", "क")), 1);
        assert_eq!(db.add_font(matra_font().unwrap()), 1);
        let shaped = db.fallback_for('क', 0).unwrap();
        assert_eq!(shaped.family, MATRA_FAMILY);
        assert_eq!(db.fallback_for('क', shaped.id()).unwrap().family, FALLBACK_FAMILY);
    }

    #[test]
    fn a_font_that_could_not_be_read_does_not_end_the_search_for_the_script() {
        let font = matra_font().unwrap();
        for state in ["folder", "removed", "invalid"] {
            let dir = TempDir::new(state, &[("Matra.ttf", font.clone())]);
            let db = dir.db();
            assert_eq!(db.add_font(only("Unshaped Loaded", "कख")), 1);
            let path = dir.0.join("Matra.ttf");
            std::fs::remove_file(&path).unwrap();
            if state == "folder" {
                std::fs::create_dir(&path).unwrap();
            } else if state == "invalid" {
                std::fs::write(&path, b"not a font").unwrap();
            }
            assert_eq!(db.fallback_for('ख', 0).unwrap().family, "Unshaped Loaded", "{state}");
            assert!(db.sys.lock().unwrap().coverage.files.is_empty(), "{state}");
            if state == "folder" {
                std::fs::remove_dir(&path).unwrap();
            }
            std::fs::write(&path, &font).unwrap();
            assert_eq!(db.fallback_for('क', 0).unwrap().family, MATRA_FAMILY, "{state}");
        }
    }

    /// The Bold's file is searched first, and Regular type still takes the family's Regular.
    #[test]
    fn a_shaping_font_is_loaded_with_its_other_styles() {
        let bold = [(1, MATRA_FAMILY), (2, "Bold"), (4, "Matratest Sans Bold"), (5, "Version 1.000"), (6, "MatratestSans-Bold")];
        let regular = matra_font().unwrap();
        let tag = skrifa::Tag::new(b"OS/2");
        let mut os2 = skrifa::FontRef::new(&regular).unwrap().table_data(tag).unwrap().as_bytes().to_vec();
        // The weight class.
        os2[4..6].copy_from_slice(&700u16.to_be_bytes());
        let bold = with_tables(&regular, &[(b"name", name_table(&bold)), (b"OS/2", Some(os2))]).unwrap();
        let dir = TempDir::new("styles", &[("A-Bold.ttf", bold), ("B-Regular.ttf", regular)]);
        for with_unshaped in [false, true] {
            let db = dir.db();
            if with_unshaped {
                assert_eq!(db.add_font(only("Unshaped Loaded", "क")), 1);
            }
            let styles = [400.0, 700.0].map(|weight| db.fallback_for_style('क', 0, weight, false).unwrap().style.clone());
            assert_eq!(styles, ["Regular", "Bold"], "with unshaped face: {with_unshaped}");
        }
    }

    #[test]
    fn only_the_first_covering_font_loads_when_none_shapes_the_script() {
        let dir =
            TempDir::new("plain-coverage", &[("A.ttf", only("Arial", "क")), ("B.ttf", only("Segoe UI", "क")), ("C.ttf", only("Noto Sans", "क"))]);
        let db = dir.db();
        assert_eq!(db.fallback_for('क', 0).unwrap().family, "Arial");
        assert!(!db.is_loaded("Segoe UI"));
        assert!(!db.is_loaded("Noto Sans"));
    }

    #[test]
    fn a_rejected_shaping_face_does_not_prioritize_its_family() {
        let db = FontDb::empty();
        let regular = matra_font().unwrap();
        let bold_names = [(1, "First Family"), (2, "Bold"), (6, "FirstFamily-Bold")];
        let bold = with_tables(&regular, &[(b"name", name_table(&bold_names))]).unwrap();
        assert_eq!(db.add_font(only("First Family", "क")), 1);
        assert_eq!(db.add_font(bold), 1);
        assert_eq!(db.add_font(regular), 1);

        let tried = std::cell::RefCell::new(Vec::new());
        let accepts = |face: &super::super::face::FontFace| {
            let mut tried = tried.borrow_mut();
            assert!(!tried.contains(&face.id()));
            tried.push(face.id());
            face.style != "Bold"
        };
        let bold = db.face("First Family", "Bold").unwrap();
        let regular = db.face(MATRA_FAMILY, "Regular").unwrap();
        assert_eq!(db.loaded_fallback_matching('क', 0, 400.0, false, &accepts).unwrap().id(), regular.id());
        assert_eq!(*tried.borrow(), [bold.id(), regular.id()]);

        tried.borrow_mut().clear();
        let first = db.face("First Family", "Regular").unwrap();
        assert_eq!(db.loaded_fallback_matching('क', regular.id(), 400.0, false, &accepts).unwrap().id(), first.id());
        assert_eq!(*tried.borrow(), [bold.id(), first.id()]);
    }

    /// Two loaded fonts each have half of a syllable, and a third has all of it.
    #[test]
    fn a_font_with_a_whole_syllable_is_used_before_two_with_a_part() {
        use vectorcraft_doc::{CharStyle, TextObject};
        let db = FontDb::empty();
        let shaped = |family: &str, characters: &str| {
            let table = |font: &[u8]| skrifa::FontRef::new(font).unwrap().table_data(skrifa::Tag::new(b"GSUB")).unwrap().as_bytes().to_vec();
            let gsub = table(&matra_font().unwrap());
            with_tables(&only(family, characters), &[(b"GSUB", Some(gsub))]).unwrap()
        };
        assert_eq!(db.add_font(limited_font("Latin Only", "LatinOnly-Regular", "a").unwrap()), 1);
        assert_eq!(db.add_font(shaped("Letter Only", "क")), 1);
        assert_eq!(db.add_font(shaped("Sign Only", "\u{093F}")), 1);
        assert_eq!(db.add_font(only("Whole Syllable", "क\u{093F}")), 1);
        let style = CharStyle { font_family: "Latin Only".into(), font_style: "Regular".into(), size: 20.0, ..CharStyle::default() };
        let laid = crate::layout(&db, &TextObject::point(kurbo::Point::ZERO, "क\u{093F}", style));
        let whole = db.face("Whole Syllable", "Regular").unwrap();
        let fonts: Vec<u32> = laid.glyphs.iter().map(|g| g.font_id).collect();
        assert_eq!(fonts, [whole.id(), whole.id()]);
    }

    /// The font that has all of a cluster is found by the parts of its letter when it has neither
    /// the letter as typed nor the one composed with every mark.
    #[test]
    fn a_font_with_a_letter_taken_apart_is_used_before_those_with_a_part() {
        use vectorcraft_doc::{CharStyle, TextObject};
        let db = FontDb::empty();
        for (family, characters) in [("Latin Only", "x"), ("Typed Letter", "ê"), ("Plain Letter", "e"), ("Dot Only", "\u{323}")] {
            assert_eq!(db.add_font(only(family, characters)), 1, "{family}");
        }
        assert_eq!(db.add_font(only("Circumflex Only", "\u{302}")), 1);
        assert_eq!(db.add_font(only("All Parts", "e\u{302}\u{323}")), 1);
        let style = CharStyle { font_family: "Latin Only".into(), font_style: "Regular".into(), size: 20.0, ..CharStyle::default() };
        let laid = crate::layout(&db, &TextObject::point(kurbo::Point::ZERO, "ê\u{323}", style));
        let parts = db.face("All Parts", "Regular").unwrap();
        let mut fonts: Vec<u32> = laid.glyphs.iter().map(|g| g.font_id).collect();
        fonts.dedup();
        assert_eq!(fonts, [parts.id()]);
    }
}
