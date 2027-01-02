//! Installed system fonts: found by family name by every lookup, whatever ran before it (#130).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::test_fonts::GateAsk;
use crate::*;

const FAMILY: &str = "Sysfont Sans3";

/// Concurrent first use must not report a missing glyph just because another lookup loaded it.
#[test]
fn concurrent_fallback_lookups_all_find_the_installed_face() {
    const C: char = '\u{F0000}';
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-concurrent-fallback", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let base = named(&[(3, EN, 1, "Concurrent Sans"), (3, EN, 2, "Regular"), (3, EN, 6, "ConcurrentSans-Regular")]);
    let font = skrifa::FontRef::new(&base).unwrap();
    let mut builder = write_fonts::FontBuilder::new();
    builder.add_raw(write_fonts::types::Tag::new(b"cmap"), crate::embed::cmap(&[(C as u32, 1)]).unwrap());
    for r in font.table_directory.table_records() {
        let tag = write_fonts::types::Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag()).unwrap().as_bytes());
        }
    }
    std::fs::write(dir.join("Concurrent.ttf"), builder.build()).unwrap();
    for _ in 0..4 {
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        assert_eq!(db.load_system_fonts(), 1);
        let start = std::sync::Barrier::new(16);
        let faces = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..16)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        db.face_covering(C)
                    })
                })
                .collect();
            workers.into_iter().map(|worker| worker.join().unwrap()).collect::<Vec<_>>()
        });
        // test-lint: allow all-unguarded faces holds the answer of each of the 16 workers
        assert!(
            faces.iter().all(|face| face.as_ref().is_some_and(|face| face.family == "Concurrent Sans")),
            "{} of 16 lookups missed the installed face",
            faces.iter().filter(|face| face.is_none()).count()
        );
    }
    std::fs::remove_file(dir.join("Concurrent.ttf")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

/// Two [`test_fonts::steady_fonts`] guards on one thread hold font changes back until the last of
/// them is dropped, whichever was made first.
#[test]
fn steady_fonts_hold_back_font_changes_until_the_last_guard_is_dropped() {
    let db = FontDb::with_font_dirs(vec![]);
    let outer = crate::test_fonts::steady_fonts(&db);
    let inner = crate::test_fonts::steady_fonts(&db);
    drop(outer);
    assert!(crate::test_fonts::font_changes_held_back(), "the inner guard is still held");
    drop(inner);
    let first = crate::test_fonts::steady_fonts(&db);
    let second = crate::test_fonts::steady_fonts(&db);
    drop(second);
    assert!(crate::test_fonts::font_changes_held_back(), "the first guard is still held");
    drop(first);
}

/// While a thread holds [`test_fonts::steady_fonts`], a font added on another thread, which may
/// hold one too, changes the database's generation only once the guard is dropped. A thread that
/// holds the only guard adds a font itself while another thread's change waits, which then still
/// waits for the guard.
#[test]
fn steady_fonts_hold_back_other_threads_font_changes() {
    for guarded in [false, true] {
        let db = FontDb::with_font_dirs(vec![]);
        let font = crate::test_fonts::variable_font().unwrap();
        let steady = crate::test_fonts::steady_fonts(&db);
        let before = db.generation();
        std::thread::scope(|scope| {
            let adding = scope.spawn(|| {
                let _steady = guarded.then(|| crate::test_fonts::steady_fonts(&db));
                db.add_font(font)
            });
            let waits = first_decision(adding.thread().id(), GateAsk::Change, || adding.is_finished());
            assert_eq!(waits, Some(true), "guarded {guarded}: the other thread's change waits for the guard");
            assert_eq!(db.generation(), before, "guarded {guarded}: the other thread's change waits for the guard");
            let listed = db.families().iter().any(|f| f == crate::test_fonts::VARIABLE_FAMILY);
            assert!(!listed, "guarded {guarded}: the other thread publishes the font only once the guard is dropped");
            drop(steady);
            assert!(adding.join().unwrap() > 0, "guarded {guarded}: the font is new to this database");
        });
        assert_ne!(db.generation(), before, "guarded {guarded}: the change is made once the guard is dropped");
    }
    let db = FontDb::with_font_dirs(vec![]);
    let steady = crate::test_fonts::steady_fonts(&db);
    std::thread::scope(|scope| {
        let adding = scope.spawn(|| db.add_font(crate::test_fonts::two_axis_font().unwrap()));
        let waits = first_decision(adding.thread().id(), GateAsk::Change, || adding.is_finished());
        assert_eq!(waits, Some(true), "the other thread's change waits for the guard");
        let before = db.generation();
        assert!(db.add_font(crate::test_fonts::variable_font().unwrap()) > 0);
        let after = db.generation();
        assert_ne!(after, before, "the guard's own thread changes the fonts");
        assert!(!adding.is_finished(), "the waiting change still waits for the guard");
        assert_eq!(db.generation(), after, "the waiting change still waits for the guard");
        drop(steady);
        assert!(adding.join().unwrap() > 0);
    });
}

/// While a thread holds [`test_fonts::steady_fonts`], hyphenation exceptions set on another thread
/// change [`crate::layout_inputs`] only once the guard is dropped.
#[test]
fn steady_fonts_hold_back_other_threads_hyphenation_changes() {
    let steady = crate::test_fonts::steady_fonts(FontDb::global());
    let before = crate::layout_inputs();
    std::thread::scope(|scope| {
        let setting = scope.spawn(|| crate::set_hyphenation_exceptions(&crate::hyphenation_exceptions()));
        let waits = first_decision(setting.thread().id(), GateAsk::Change, || setting.is_finished());
        assert_eq!(waits, Some(true), "the other thread's change waits for the guard");
        assert_eq!(crate::layout_inputs(), before, "the other thread's change waits for the guard");
        drop(steady);
        setting.join().unwrap();
    });
    assert_ne!(crate::layout_inputs(), before, "the change is made once the guard is dropped");
}

/// Whether the first `ask` that the thread `id` made of the font gate waited, once the thread has
/// made it; `None` when `finished` says the thread ended without making it.
fn first_decision(id: std::thread::ThreadId, ask: GateAsk, finished: impl Fn() -> bool) -> Option<bool> {
    let mut waits = None;
    wait_until("the thread to ask the font gate", || {
        let done = finished();
        waits = crate::test_fonts::gate_decisions().iter().find(|(t, a, _)| *t == id && *a == ask).map(|(_, _, waits)| *waits);
        waits.is_some() || done
    });
    waits
}

/// Waits until `done` gives true, and fails when it is still false after two minutes.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    while !done() {
        if start.elapsed().as_secs() >= 120 {
            panic!("waited two minutes for {what}");
        }
        std::thread::yield_now();
    }
}

/// While a thread holds [`test_fonts::steady_fonts`] and a font change on another thread waits for
/// it, a third thread's first guard does not wait for that change, which cannot start before the
/// first guard is dropped.
#[test]
fn a_first_guard_does_not_wait_for_a_change_that_waits_for_other_guards() {
    let db = FontDb::with_font_dirs(vec![]);
    std::thread::scope(|scope| {
        let steady = crate::test_fonts::steady_fonts(&db);
        let adding = scope.spawn(|| db.add_font(crate::test_fonts::variable_font().unwrap()));
        assert_eq!(first_decision(adding.thread().id(), GateAsk::Change, || adding.is_finished()), Some(true), "the change waits for the guard");
        let guarding = scope.spawn(|| drop(crate::test_fonts::steady_fonts(&db)));
        let waits = first_decision(guarding.thread().id(), GateAsk::Guard, || guarding.is_finished());
        assert_eq!(waits, Some(false), "the new guard does not wait for the change that waits for this thread's guard");
        guarding.join().unwrap();
        drop(steady);
        assert!(adding.join().unwrap() > 0, "the font is new to this database");
    });
}

/// A version of a family looked up while a rescan of the font folders is under way, before the
/// rescan publishes what it found, does not hide a version of that family the rescan found.
#[test]
fn a_version_looked_up_during_a_rescan_is_found_after_it() {
    use crate::test_fonts::{TWIN_FAMILY, TWIN_VERSIONS, twin_font};
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-rescan-versions", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Older.ttf"), twin_font(false).unwrap()).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert_eq!(db.load_system_fonts(), 1);
    let face = db.face(TWIN_FAMILY, "Regular").expect("the installed face");
    assert_eq!(face.version, TWIN_VERSIONS[0]);
    std::fs::write(dir.join("Newer.ttf"), twin_font(true).unwrap()).unwrap();
    let versions = |db: &FontDb| db.versions(&face).iter().map(|f| f.version.clone()).collect::<Vec<_>>();
    std::thread::scope(|scope| {
        let steady = crate::test_fonts::steady_fonts(&db);
        let rescanning = scope.spawn(|| db.load_system_fonts());
        let waits = first_decision(rescanning.thread().id(), GateAsk::Change, || rescanning.is_finished());
        assert_eq!(waits, Some(true), "the rescan waits for the guard before it publishes");
        assert_eq!(versions(&db), [TWIN_VERSIONS[0]], "before the rescan publishes, only the older file is cataloged");
        drop(steady);
        assert_eq!(rescanning.join().unwrap(), 1, "the newer file is cataloged as a version of the face, not as a face of its own");
    });
    assert_eq!(versions(&db), TWIN_VERSIONS, "the version the rescan found is loaded");
    std::fs::remove_dir_all(dir).unwrap();
}

/// An installed file is another version for a face that was added from bytes, and no other one for the face that was read
/// from it. [`FontDb::may_have_versions`] tells both without reading a file.
#[test]
fn an_installed_file_may_hold_another_version_of_an_added_face_only() {
    use crate::test_fonts::{TWIN_FAMILY, TWIN_VERSIONS, twin_font};
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-added-version", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Older.ttf"), twin_font(false).unwrap()).unwrap();
    for added in [false, true] {
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        assert_eq!(db.load_system_fonts(), 1);
        if added {
            assert_eq!(db.add_font(twin_font(true).unwrap()), 1);
        } else {
            db.face(TWIN_FAMILY, "Regular").expect("the installed face");
        }
        let loaded: Vec<_> = db.loaded_faces().into_iter().filter(|f| f.family == TWIN_FAMILY).collect();
        let [face] = loaded.as_slice() else { panic!("{} faces of the family are loaded", loaded.len()) };
        assert_eq!(db.may_have_versions(face), added);
        let versions: Vec<_> = db.versions(face).iter().map(|f| f.version.clone()).collect();
        assert_eq!(versions, if added { vec![TWIN_VERSIONS[1], TWIN_VERSIONS[0]] } else { vec![TWIN_VERSIONS[0]] });
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// The first scan of a database's installed fonts does not wait for [`test_fonts::steady_fonts`]
/// held for another database, so a thread holding one can catalog a database that another thread
/// is scanning.
#[test]
fn a_first_scan_does_not_wait_for_steady_fonts() {
    let (held, scanned) = (FontDb::with_font_dirs(vec![]), FontDb::with_font_dirs(vec![]));
    let steady = crate::test_fonts::steady_fonts(&held);
    std::thread::scope(|scope| {
        let scanning = scope.spawn(|| scanned.load_system_fonts());
        let id = scanning.thread().id();
        wait_until("the scan to end or to wait for the guard", || scanning.is_finished() || crate::test_fonts::font_changers().contains(&id));
        let finished = scanning.is_finished();
        drop(steady);
        assert!(finished, "the first scan waited for the guard");
        scanning.join().unwrap();
    });
}

/// A font that a hook adds while another add publishes its faces, on the same thread, is added
/// without that thread waiting for its own change.
#[test]
fn a_font_added_while_faces_are_published_is_added() {
    let db = Arc::new(FontDb::with_font_dirs(vec![]));
    let adder = db.clone();
    // Not scoped: a thread that waits for its own change never finishes, and the test still reports.
    let adding = std::thread::spawn(move || {
        let (hook_db, mut extra) = (adder.clone(), crate::test_fonts::two_axis_font());
        crate::fontdb::on_faces_published(Some(Box::new(move || {
            if let Some(font) = extra.take() {
                hook_db.add_font(font);
            }
        })));
        let added = adder.add_font(crate::test_fonts::variable_font().unwrap());
        crate::fontdb::on_faces_published(None);
        added
    });
    let id = adding.thread().id();
    let changes = || crate::test_fonts::font_changers().iter().filter(|t| **t == id).count();
    wait_until("the adds to end or to wait for each other", || adding.is_finished() || changes() >= 2);
    assert!(adding.is_finished(), "the hook's add waited for the change around it");
    assert!(adding.join().unwrap() > 0);
    let families = db.families();
    for family in [crate::test_fonts::VARIABLE_FAMILY, crate::test_fonts::TWO_AXIS_FAMILY] {
        assert!(families.iter().any(|f| f == family), "{family} is added");
    }
}

/// A bundled Source Sans 3 file renamed [`FAMILY`] (as long as the original name).
fn renamed(file: &str) -> Vec<u8> {
    renamed_to(file, FAMILY)
}

/// A bundled Source Sans 3 file renamed `family`, which is as long as the original name.
fn renamed_to(file: &str, family: &str) -> Vec<u8> {
    let data = std::fs::read(super::font_dir().join(file)).unwrap();
    rename(data, "Source Sans 3", family)
}

/// The font `data` with family name `from` renamed `to`, which is as long.
fn rename(mut data: Vec<u8>, from: &str, to: &str) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(utf16(from), utf16(to)), (from.as_bytes().to_vec(), to.as_bytes().to_vec())] {
        let mut i = 0;
        while let Some(at) = data[i..].windows(from.len()).position(|w| w == from) {
            data[i + at..i + at + to.len()].copy_from_slice(&to);
            i += at + to.len();
        }
    }
    data
}

/// The fonts in `faces` as one collection (TTC) file.
pub(crate) fn collection(faces: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"ttcf".to_vec();
    out.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    out.extend_from_slice(&(faces.len() as u32).to_be_bytes());
    let mut base = 12 + 4 * faces.len();
    for f in faces {
        out.extend_from_slice(&(base as u32).to_be_bytes());
        base += f.len();
    }
    for f in faces {
        // Table offsets count from the start of the collection.
        let start = out.len() as u32;
        let mut f = f.clone();
        let tables = u16::from_be_bytes([f[4], f[5]]) as usize;
        for r in 0..tables {
            let at = 12 + r * 16 + 8;
            let off = u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) + start;
            f[at..at + 4].copy_from_slice(&off.to_be_bytes());
        }
        out.extend_from_slice(&f);
    }
    out
}

/// The font `data` with `extra` font units added to every advance width in its `hmtx` table: a
/// new version of the font, spaced wider, of the same size and with the same names.
fn respaced(mut data: Vec<u8>, extra: u16) -> Vec<u8> {
    let (hmtx, metrics) = {
        let font = skrifa::FontRef::new(&data).unwrap();
        let hmtx = font.table_directory.table_records().iter().find(|r| r.tag() == skrifa::Tag::new(b"hmtx")).unwrap().offset() as usize;
        (hmtx, usize::from(skrifa::raw::TableProvider::hhea(&font).unwrap().number_of_h_metrics()))
    };
    for at in (0..metrics).map(|i| hmtx + 4 * i) {
        let width = u16::from_be_bytes([data[at], data[at + 1]]);
        data[at..at + 2].copy_from_slice(&(width + extra).to_be_bytes());
    }
    data
}

/// Writes `data` over the font file at `path` and moves its modification time on by two seconds:
/// a font exported again under the same name. The file system's clock may not tick between two
/// writes in a test.
fn write_again(path: &Path, data: &[u8]) {
    let before = std::fs::metadata(path).unwrap().modified().unwrap();
    std::fs::write(path, data).unwrap();
    std::fs::File::options().write(true).open(path).unwrap().set_modified(before + std::time::Duration::from_secs(2)).unwrap();
}

/// A font folder (with a subfolder, a damaged font and a file that isn't a font) holding
/// [`FAMILY`] Regular and Bold.
fn font_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Sub")).unwrap();
    std::fs::write(dir.join("Sysfont-Regular.ttf"), renamed("SourceSans3-Regular.ttf")).unwrap();
    std::fs::write(dir.join("Sub/Sysfont-Bold.TTF"), renamed("SourceSans3-Bold.ttf")).unwrap();
    std::fs::write(dir.join("damaged.ttf"), b"ttcf\0\x01\0\0\xff\xff\xff\xff").unwrap();
    std::fs::write(dir.join("readme.txt"), FAMILY).unwrap();
    dir
}

fn has(list: &[String], family: &str) -> bool {
    list.iter().any(|f| f == family)
}

#[test]
fn every_lookup_by_name_finds_installed_fonts_in_a_fresh_database() {
    let dir = font_dir("fresh");
    // Each lookup is the first thing a new database is asked. A folder listed twice is read once.
    let db = || FontDb::with_font_dirs(vec![dir.clone(), dir.join("Sub/..")]);
    let f = db().face("sysfont sans3", "Bold").unwrap();
    assert_eq!((f.family.as_str(), f.style.as_str()), (FAMILY, "Bold"));
    assert_eq!(f.path().map(std::fs::canonicalize).unwrap().unwrap(), std::fs::canonicalize(dir.join("Sub/Sysfont-Bold.TTF")).unwrap());
    assert!(db().has_family(FAMILY));
    assert!(has(&db().families(), FAMILY));
    assert_eq!(db().styles(FAMILY), ["Regular", "Bold"]);
    assert_eq!(db().load_system_fonts(), 2);
    assert_eq!(db().find_family("SysfontSans3").as_deref(), Some(FAMILY), "a PostScript-style name");
    // Missing fonts stay missing.
    let db = db();
    assert!(!db.has_family("No Such Font"));
    assert_eq!(db.face("No Such Font", "Regular").unwrap().family, FALLBACK_FAMILY);
}

#[test]
fn the_scan_reads_collections_and_loads_fonts_only_when_used() {
    let dir = font_dir("collection");
    std::fs::remove_file(dir.join("Sysfont-Regular.ttf")).unwrap();
    std::fs::remove_file(dir.join("Sub/Sysfont-Bold.TTF")).unwrap();
    std::fs::write(dir.join("Sysfont.ttc"), collection(&[renamed("SourceSans3-Regular.ttf"), renamed("SourceSans3-Bold.ttf")])).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert_eq!(db.styles(FAMILY), ["Regular", "Bold"]);
    // Cataloged, not loaded.
    assert!(!db.is_loaded(FAMILY));
    let bold = db.face(FAMILY, "Bold").unwrap();
    assert_eq!((bold.style.as_str(), bold.face_index()), ("Bold", 1));
    assert_eq!(db.find(FAMILY, "Regular").unwrap().face_index(), 0, "the collection's faces load together");
}

#[test]
fn an_unread_second_collection_face_keeps_an_alias_search_incomplete() {
    use crate::test_fonts::{VARIABLE_FAMILY, named_copy, variable_font, variable_font_named};

    let dir = font_dir("collection-alias");
    let path = dir.join("aliases.ttc");
    let version = "Version 1.000";
    let name = "VaritestSans---Normal";
    let unrelated = variable_font_named("Other Variable", "OtherVariable-Regular", version).unwrap();
    std::fs::write(&path, collection(&[unrelated, variable_font().unwrap()])).unwrap();
    let db = FontDb::with_font_dirs(vec![path]);
    assert_eq!(db.add_font(named_copy(true, ("Collection Alias A", "Regular", version, "VaritestSansNormal")).unwrap()), 1);
    assert_eq!(db.add_font(named_copy(false, ("Collection Alias B", "Regular", version, "VaritestSans--Normal")).unwrap()), 1);

    // The catalog lists the second face as Regular. Its default instance also answers to Normal.
    let candidates = db.postscript_candidates(name);
    assert_eq!(candidates.faces().len(), 2);
    assert!(!candidates.is_complete(&db));
    assert_eq!(db.face(VARIABLE_FAMILY, "Regular").unwrap().face_index(), 1);
    let loaded = db.postscript_candidates(name);
    assert_eq!(loaded.faces().len(), 3);
    assert_eq!(loaded.faces()[2].face_index(), 1);
    assert!(loaded.is_complete(&db));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fonts_without_outlines_the_engine_draws_are_left_out() {
    let dir = font_dir("outlines");
    // The Bold's TrueType outlines under another tag, as in fonts that keep their outlines in
    // Apple's `hvgl` table or hold bitmaps only. The tag keeps the table directory sorted.
    let bold = dir.join("Sub/Sysfont-Bold.TTF");
    let mut data = std::fs::read(&bold).unwrap();
    let tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    let rec = (0..tables).map(|i| 12 + 16 * i).find(|&r| &data[r..r + 4] == b"glyf").unwrap();
    data[rec..rec + 4].copy_from_slice(b"gxyz");
    std::fs::write(&bold, data).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    assert_eq!(db.styles(FAMILY), ["Regular"]);
    assert_eq!(db.load_system_fonts(), 1);
}

/// A character no font covered is looked for again once a rescan finds a font that has it (#992).
#[test]
fn rescanning_retries_characters_no_font_covered() {
    // A private-use character none of the bundled fonts has.
    const C: char = '\u{F0000}';
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-retry", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert!(db.face_covering(C).is_none());
    // Source Sans 3 Regular renamed, its character map replaced by one holding only `C`.
    let base = named(&[(3, EN, 1, "Retry Sans"), (3, EN, 2, "Regular"), (3, EN, 6, "RetrySans-Regular")]);
    let font = skrifa::FontRef::new(&base).unwrap();
    let mut builder = write_fonts::FontBuilder::new();
    builder.add_raw(write_fonts::types::Tag::new(b"cmap"), crate::embed::cmap(&[(C as u32, 1)]).unwrap());
    for r in font.table_directory.table_records() {
        let tag = write_fonts::types::Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag()).unwrap().as_bytes());
        }
    }
    std::fs::write(dir.join("Retry.ttf"), builder.build()).unwrap();
    assert!(db.face_covering(C).is_none(), "the miss is remembered until the fonts are scanned again");
    assert_eq!(db.load_system_fonts(), 1);
    assert_eq!(db.face_covering(C).unwrap().family, "Retry Sans");
}

/// A lookup on another thread while an installed family loads finds the whole family or none of
/// it: never only the face of its first file, which falling back takes for text in the others' style
/// (Arial Bold Italic for upright Regular Arabic, the same text laid out again moments later in
/// Arial Regular).
#[test]
fn a_family_loading_on_another_thread_is_not_found_in_part() {
    // A private-use character none of the bundled fonts has.
    const C: char = '\u{F0000}';
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-whole-family", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // [`FAMILY`] Bold and Regular, their character maps replaced by one holding only `C`. The Bold's
    // file sorts first, so it is read first.
    for (file, source) in [("Sysfont-Bold.ttf", "SourceSans3-Bold.ttf"), ("Sysfont-Regular.ttf", "SourceSans3-Regular.ttf")] {
        let base = renamed(source);
        let font = skrifa::FontRef::new(&base).unwrap();
        let mut builder = write_fonts::FontBuilder::new();
        builder.add_raw(write_fonts::types::Tag::new(b"cmap"), crate::embed::cmap(&[(C as u32, 1)]).unwrap());
        for r in font.table_directory.table_records() {
            let tag = write_fonts::types::Tag::new(&r.tag().to_be_bytes());
            if !builder.contains(tag) {
                builder.add_raw(tag, font.table_data(r.tag()).unwrap().as_bytes());
            }
        }
        std::fs::write(dir.join(file), builder.build()).unwrap();
    }
    let db = std::sync::Arc::new(FontDb::with_font_dirs(vec![dir.clone()]));
    // Each time this thread publishes faces, another thread falls back for `C` right then.
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (hook_db, hook_seen) = (db.clone(), seen.clone());
    crate::fontdb::on_faces_published(Some(Box::new(move || {
        let db = hook_db.clone();
        let style = std::thread::spawn(move || db.fallback_for(C, 0).map(|f| f.style.clone())).join().unwrap();
        hook_seen.lock().unwrap().push(style);
    })));
    let face = db.face(FAMILY, "Regular").map(|f| f.style.clone());
    crate::fontdb::on_faces_published(None);
    assert_eq!(face.as_deref(), Some("Regular"));
    let seen = seen.lock().unwrap().clone();
    assert!(!seen.is_empty());
    assert!(seen.iter().all(|s| s.as_deref() == Some("Regular")), "the lookups took the family's {seen:?} faces");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rescanning_finds_fonts_installed_since() {
    let dir = font_dir("rescan");
    let later = dir.join("Later");
    let db = FontDb::with_font_dirs(vec![later.clone()]);
    assert!(!db.has_family(FAMILY));
    let (generation, families) = (db.generation(), db.family_list());
    std::fs::create_dir_all(&later).unwrap();
    std::fs::copy(dir.join("Sysfont-Regular.ttf"), later.join("Sysfont-Regular.ttf")).unwrap();
    assert!(!db.has_family(FAMILY), "the folders are scanned once, not on every miss");
    assert_eq!(db.load_system_fonts(), 1);
    assert!(db.has_family(FAMILY) && has(&db.family_list(), FAMILY) && !has(&families, FAMILY));
    assert_ne!(db.generation(), generation);
}

#[cfg(target_os = "linux")]
#[test]
fn a_missing_family_uses_its_metric_substitute_and_yields_to_the_original() {
    let dir = font_dir("metric-substitute");
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let (face, matched) = db.resolve("Arial", "Bold").unwrap();
    assert_eq!((face.family.as_str(), matched), (FALLBACK_FAMILY, FontMatch::Missing));

    for (style, postscript) in [("Regular", "LiberationSans-Regular"), ("Bold", "LiberationSans-Bold")] {
        let substitute = named(&[(3, EN, 1, "Liberation Sans"), (3, EN, 2, style), (3, EN, 6, postscript)]);
        std::fs::write(dir.join(format!("{postscript}.ttf")), substitute).unwrap();
    }
    db.load_system_fonts();
    let (face, matched) = db.resolve("Arial", "Bold").unwrap();
    assert_eq!((face.family.as_str(), face.style.as_str(), matched), ("Liberation Sans", "Bold", FontMatch::Missing));
    let (face, matched) = db.resolve("No Such Family", "Regular").unwrap();
    assert_eq!((face.family.as_str(), matched), (FALLBACK_FAMILY, FontMatch::Missing));

    let original = named(&[(3, EN, 1, "Arial"), (3, EN, 2, "Regular"), (3, EN, 6, "Arial-Regular")]);
    std::fs::write(dir.join("Arial-Regular.ttf"), original).unwrap();
    db.load_system_fonts();
    let (face, matched) = db.resolve("Arial", "Bold").unwrap();
    assert_eq!((face.family.as_str(), face.style.as_str(), matched), ("Arial", "Regular", FontMatch::Style));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A font removed since the last scan leaves the database at the next one even when type had
/// loaded it: the family leaves the lists, its cached outlines are dropped, and its name resolves
/// to the fallback font until the font is installed again. Fonts added as bytes stay.
#[test]
fn rescanning_drops_loaded_fonts_removed_since() {
    let dir = font_dir("removed");
    let (regular, bold) = (dir.join("Sysfont-Regular.ttf"), dir.join("Sub/Sysfont-Bold.TTF"));
    let saved = std::fs::read(&regular).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert_eq!(db.add_font(renamed_to("SourceSans3-Regular.ttf", "Other Sans 33")), 1);
    let (face, m) = db.resolve(FAMILY, "Regular").unwrap();
    assert_eq!((face.family.as_str(), m), (FAMILY, FontMatch::Exact));
    assert_eq!(db.face(FAMILY, "Bold").unwrap().style, "Bold");
    let glyph = face.glyph_for('A');
    let outline = db.outline(&face, glyph);
    assert!(!outline.elements().is_empty());

    // One style removed: the family keeps the other.
    std::fs::remove_file(&bold).unwrap();
    assert_eq!(db.load_system_fonts(), 1);
    assert_eq!(db.styles(FAMILY), ["Regular"]);
    assert_eq!(db.face(FAMILY, "Bold").unwrap().style, "Regular", "the closest style left");

    // The whole family removed.
    let generation = db.generation();
    std::fs::remove_file(&regular).unwrap();
    assert_eq!(db.load_system_fonts(), 0);
    assert!(!db.has_family(FAMILY) && !has(&db.families(), FAMILY) && !has(&db.menu_family_list(), FAMILY));
    assert!(db.styles(FAMILY).is_empty() && db.find_family(FAMILY).is_none());
    assert!(db.face_by_id(face.id()).is_none());
    assert!(!Arc::ptr_eq(&db.outline(&face, glyph), &outline), "its cached outlines are dropped");
    assert_ne!(db.generation(), generation, "lists built from the fonts are built again");
    let (fallback, m) = db.resolve(FAMILY, "Regular").unwrap();
    assert_eq!((fallback.family.as_str(), m), (FALLBACK_FAMILY, FontMatch::Missing));
    assert!(db.has_family("Other Sans 33"), "a font added as bytes has no file to remove");

    // Installed again: it loads again.
    std::fs::write(&regular, saved).unwrap();
    assert_eq!(db.load_system_fonts(), 1);
    let (again, m) = db.resolve(FAMILY, "Regular").unwrap();
    assert_eq!((again.family.as_str(), m), (FAMILY, FontMatch::Exact));
    assert_ne!(again.id(), face.id());
    assert_eq!(db.outline(&again, glyph).elements(), db.outline(&face, glyph).elements());
}

/// A font file written again under the same name, at the same size (a font editor exporting a new
/// version into the font folder), replaces the faces loaded from it at the next rescan: type takes
/// the new version's spacing, and the old version's cached outlines are dropped. So does a file
/// written again at another size with the same modification time. Faces of files that did not
/// change stay loaded as they were.
#[test]
fn rescanning_reloads_fonts_written_again_under_the_same_name() {
    let dir = font_dir("written-again");
    let regular = dir.join("Sysfont-Regular.ttf");
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let old = db.face(FAMILY, "Regular").unwrap();
    let bold = db.face(FAMILY, "Bold").unwrap();
    let glyph = old.glyph_for('A');
    let (width, outline) = (old.advance(glyph), db.outline(&old, glyph));
    let generation = db.generation();

    write_again(&regular, &respaced(std::fs::read(&regular).unwrap(), 100));
    assert!(db.installed_fonts_changed());
    assert_eq!(db.load_system_fonts(), 2);
    let new = db.face(FAMILY, "Regular").unwrap();
    assert_ne!(new.id(), old.id(), "the face is loaded again from the file");
    assert_eq!(new.advance(glyph), width + 100.0, "the new version's spacing");
    assert!(db.face_by_id(old.id()).is_none());
    assert!(!Arc::ptr_eq(&db.outline(&old, glyph), &outline), "its cached outlines are dropped");
    assert_ne!(db.generation(), generation, "type set in it is laid out again");
    assert_eq!(db.face(FAMILY, "Bold").unwrap().id(), bold.id(), "a file that did not change keeps its face");

    // Scanned again with nothing changed: the face loaded from the new version stays.
    assert_eq!(db.load_system_fonts(), 2);
    assert_eq!(db.face(FAMILY, "Regular").unwrap().id(), new.id());

    // Another size, the same modification time: loaded again too.
    let time = std::fs::metadata(&regular).unwrap().modified().unwrap();
    let mut longer = respaced(std::fs::read(&regular).unwrap(), 100);
    longer.extend_from_slice(&[0; 4]);
    std::fs::write(&regular, &longer).unwrap();
    std::fs::File::options().write(true).open(&regular).unwrap().set_modified(time).unwrap();
    assert_eq!(db.load_system_fonts(), 2);
    let last = db.face(FAMILY, "Regular").unwrap();
    assert_ne!(last.id(), new.id());
    assert_eq!(last.advance(glyph), width + 200.0);
}

/// A variable font's faces instanced at other axis settings ([`FontDb::instance`]), and the faces
/// instanced from those in turn, leave with the face they were made from when its file is written
/// again. A rescan that finds the file unchanged keeps them all.
#[test]
fn rescanning_drops_instances_of_fonts_written_again() {
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-written-again-variable", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Variable.ttf");
    let first = crate::test_fonts::variable_font().expect("the variable test font builds");
    std::fs::write(&file, &first).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let face = db.face(crate::test_fonts::VARIABLE_FAMILY, "Regular").unwrap();
    let axes = std::collections::BTreeMap::from([("wght".to_string(), 600.0)]);
    let instance = db.instance(&face, &axes);
    assert_ne!(instance.id(), face.id(), "an instance of its own");
    assert!(db.face_by_id(instance.id()).is_some());
    let heavier = std::collections::BTreeMap::from([("wght".to_string(), 700.0)]);
    let nested = db.instance(&instance, &heavier);
    assert_ne!(nested.id(), instance.id(), "an instance of the instance");
    assert!(db.face_by_id(nested.id()).is_some());

    // Scanned with the file unchanged: every instance stays.
    db.load_system_fonts();
    assert_eq!(db.face_by_id(instance.id()).map(|f| f.id()), Some(instance.id()));
    assert_eq!(db.face_by_id(nested.id()).map(|f| f.id()), Some(nested.id()));

    write_again(&file, &respaced(first, 100));
    db.load_system_fonts();
    assert!(db.face_by_id(face.id()).is_none());
    assert!(db.face_by_id(instance.id()).is_none(), "the instance of the old version is dropped");
    assert!(db.face_by_id(nested.id()).is_none(), "the instance of that instance is dropped too");
    let again = db.face(crate::test_fonts::VARIABLE_FAMILY, "Regular").unwrap();
    assert_ne!(db.instance(&again, &axes).id(), instance.id());
    std::fs::remove_dir_all(dir).unwrap();
}

/// A face loaded as the fallback for a character no other font has, and a face loaded from a file
/// read for a search ([`FontDb::read_unloaded_file`], [`FontDb::load_read_face`]), are loaded
/// again once their file is written again, as a face loaded by its family name is.
#[test]
fn rescanning_reloads_fallback_and_searched_faces_written_again() {
    const C: char = '\u{F0001}';
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-written-again-fallback", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = renamed("SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(&base).unwrap();
    let mut builder = write_fonts::FontBuilder::new();
    builder.add_raw(write_fonts::types::Tag::new(b"cmap"), crate::embed::cmap(&[(C as u32, 1)]).unwrap());
    for r in font.table_directory.table_records() {
        let tag = write_fonts::types::Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag()).unwrap().as_bytes());
        }
    }
    let file = dir.join("Covering.ttf");
    let first = builder.build();
    std::fs::write(&file, &first).unwrap();

    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert_eq!(db.load_system_fonts(), 1);
    let old = db.face_covering(C).unwrap();
    assert_eq!(old.path().map(std::fs::canonicalize).unwrap().unwrap(), std::fs::canonicalize(&file).unwrap());
    let width = old.advance(1);
    write_again(&file, &respaced(first.clone(), 100));
    db.load_system_fonts();
    assert!(db.face_by_id(old.id()).is_none(), "the fallback face of the old version is dropped");
    let new = db.face_covering(C).unwrap();
    assert_eq!(new.advance(1), width + 100.0);

    // Read for a search and loaded from what was read.
    let searched = FontDb::with_font_dirs(vec![dir.clone()]);
    assert_eq!(searched.load_system_fonts(), 1);
    let read = searched.read_unloaded_file(&file, u64::MAX).faces.into_iter().next().unwrap();
    let read = searched.load_read_face(read).expect("the file is unchanged since the read");
    write_again(&file, &first);
    searched.load_system_fonts();
    assert!(searched.face_by_id(read.id()).is_none(), "the searched face of the old version is dropped");
    assert_eq!(searched.face(FAMILY, "Regular").unwrap().advance(1), width);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The scan dates each installed family by its font files' creation times: a family installed
/// just now is recently added for 30 days, and leaves the list when its files are removed and the
/// folders scanned again. Where the file system keeps no creation time, nothing is listed.
#[test]
fn installed_fonts_are_recently_added_by_their_files_creation_time() {
    let dir = font_dir("recently-added");
    let regular = dir.join("Sysfont-Regular.ttf");
    let created = std::fs::metadata(&regular).and_then(|m| m.created()).ok();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let now = std::time::SystemTime::now();
    let list = db.recently_added(now);
    let Some(created) = created else {
        assert_eq!(list, RecentlyAdded::default(), "no creation times: nothing is dated");
        return;
    };
    assert_eq!(list.families, [FAMILY]);
    assert!(list.recheck_at.is_some_and(|t| t >= created + RECENTLY_ADDED_WITHIN), "{list:?}");
    assert!(db.recently_added(now + RECENTLY_ADDED_WITHIN + std::time::Duration::from_secs(60)).families.is_empty(), "31 days on");
    std::fs::remove_file(&regular).unwrap();
    std::fs::remove_file(dir.join("Sub/Sysfont-Bold.TTF")).unwrap();
    assert_eq!(db.load_system_fonts(), 0);
    assert_eq!(db.recently_added(now), RecentlyAdded::default(), "removed fonts leave the list");
}

#[test]
fn a_background_scan_serves_the_first_lookup() {
    let dir = font_dir("background");
    let db: &'static FontDb = Box::leak(Box::new(FontDb::with_font_dirs(vec![dir])));
    db.scan_in_background();
    // Waits for the scan when it is still running.
    assert!(has(&db.families(), FAMILY));
    assert_eq!(db.load_system_fonts(), 2, "a rescan catalogs the two faces again");
}

/// The menu bar's Type › Font is built in the window's first frame, so its family list doesn't wait
/// for the scan of the installed fonts: a large library would hold the first frame past the
/// first-frame watchdog, and the app would never show its window (#5483). Once the scan ends, the
/// list has the installed fonts.
#[test]
fn the_menu_family_list_now_does_not_wait_for_the_scan() {
    let dir = font_dir("held-scan");
    // The scan calls this lister before it reads the folder, and the lister waits there until the
    // test drops `release`, once the calls below have returned. A list that waited for the scan
    // would then hold the installed fonts. The lister gives up after 10 s, so such a list fails
    // the test instead of hanging it. Later scans find `release` dropped and don't wait.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    let hold: craft::font_catalog::Lister = Arc::new(move || {
        let _ = held.lock().unwrap().recv_timeout(std::time::Duration::from_secs(10));
        Vec::new()
    });
    let db: &'static FontDb = Box::leak(Box::new(FontDb::with_font_dirs_and_lister(vec![dir], hold)));
    let generation = db.generation();
    db.scan_in_background();
    let ready = db.installed_fonts_ready();
    let listed = db.menu_family_list_now();
    drop(release);
    assert!(!ready && !has(&listed, FAMILY), "before the scan ends, only the fonts already loaded");
    // Waits for the scan.
    assert!(has(&db.menu_family_list(), FAMILY));
    assert!(db.installed_fonts_ready());
    assert_ne!(db.generation(), generation, "a menu built from the short list is built again");
    assert!(has(&db.menu_family_list_now(), FAMILY));
}

#[test]
fn the_family_list_is_shared_until_fonts_change() {
    let db = FontDb::with_font_dirs(vec![]);
    let a = db.family_list();
    assert!(Arc::ptr_eq(&a, &db.family_list()));
    assert!(db.add_font(renamed("SourceSans3-Regular.ttf")) > 0);
    let b = db.family_list();
    assert!(!Arc::ptr_eq(&a, &b) && has(&b, FAMILY) && !has(&a, FAMILY));
}

#[test]
fn font_lists_leave_out_hidden_system_families_which_still_resolve() {
    // macOS names the faces it keeps for its own interface with a leading "." (".SF NS").
    const HIDDEN: &str = ".Sysfont Sans";
    const DOTTED: &str = "Sysfont.Sans3";
    let dir = font_dir("hidden");
    std::fs::write(dir.join("Hidden.ttf"), renamed_to("SourceSans3-Regular.ttf", HIDDEN)).unwrap();
    std::fs::write(dir.join("Dotted.ttf"), renamed_to("SourceSans3-Regular.ttf", DOTTED)).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    let listed = db.menu_family_list();
    assert!(has(&listed, FAMILY) && has(&listed, FALLBACK_FAMILY));
    assert!(!has(&listed, HIDDEN), "a leading dot hides a family: {listed:?}");
    assert!(has(&listed, DOTTED), "a dot elsewhere doesn't");
    assert_eq!(listed.len() + 1, db.family_list().len(), "only the hidden family is left out");
    assert!(Arc::ptr_eq(&listed, &db.menu_family_list()), "shared until the fonts change");
    // Documents and fallbacks that name it still find it.
    assert!(has(&db.families(), HIDDEN) && db.has_family(HIDDEN));
    assert_eq!(db.find_family(HIDDEN).as_deref(), Some(HIDDEN));
    assert_eq!(db.face(HIDDEN, "Regular").unwrap().family, HIDDEN);
    // Loading it changed the fonts: the list is built again, still without it.
    let again = db.menu_family_list();
    assert!(!Arc::ptr_eq(&listed, &again) && *listed == *again);
}

/// With a lister that names every font the platform lists as available (CoreText's on macOS), the
/// fonts in the font folders that it leaves out (kept for documents only, or turned off by the
/// user) are left out of the font menus, also once a document loads them, and still resolve. A
/// font turned back on is listed after the next rescan. A font added from bytes, of a family the
/// catalog does not hold, is listed. A lister that is not complete hides nothing.
#[test]
fn font_lists_leave_out_the_system_fonts_a_complete_lister_leaves_out() {
    use craft::font_catalog::{FontEnv, Os};
    const LISTED: &str = "Listed Sans 3";
    const DOC_ONLY: &str = "DocOnly Sans3";
    const TURNED_OFF: &str = "TurnedOffSans";
    const ADDED: &str = "Added Sans 33";
    let root = std::env::temp_dir().join(format!("vc-sysfonts-{}-complete-lister", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fonts = root.join("System/Library/Fonts");
    let user = root.join("home/Library/Fonts");
    std::fs::create_dir_all(fonts.join("Supplemental")).unwrap();
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(fonts.join("Listed.ttf"), renamed_to("SourceSans3-Regular.ttf", LISTED)).unwrap();
    std::fs::write(fonts.join("Supplemental/DocOnly.ttf"), renamed_to("SourceSans3-Regular.ttf", DOC_ONLY)).unwrap();
    std::fs::write(user.join("TurnedOff.ttf"), renamed_to("SourceSans3-Regular.ttf", TURNED_OFF)).unwrap();
    let env = FontEnv { os: Os::MacOs, root: root.clone(), home: Some(root.join("home")), ..Default::default() };
    let named = Arc::new(std::sync::Mutex::new(vec![fonts.join("Listed.ttf")]));
    let listed_now = Arc::clone(&named);
    let lister = move || listed_now.lock().unwrap().clone();

    let db = FontDb::for_platform_lister_test(env.clone(), Arc::new(lister.clone()), true);
    let menu = db.menu_family_list();
    assert!(has(&menu, LISTED) && has(&menu, FALLBACK_FAMILY), "{menu:?}");
    assert!(!has(&menu, DOC_ONLY) && !has(&menu, TURNED_OFF), "{menu:?}");
    assert!(has(&db.families(), DOC_ONLY) && has(&db.families(), TURNED_OFF));
    // A document that names one still finds it, and loading it leaves it out of the menus.
    assert_eq!(db.face(DOC_ONLY, "Regular").unwrap().family, DOC_ONLY);
    let loaded = db.menu_family_list();
    assert!(!Arc::ptr_eq(&menu, &loaded) && !has(&loaded, DOC_ONLY), "{loaded:?}");
    assert_eq!(db.add_font(renamed_to("SourceSans3-Regular.ttf", ADDED)), 1);
    assert!(has(&db.menu_family_list(), ADDED));
    // Turning a font back on changes no file; the next rescan lists it.
    let before = db.menu_family_list();
    named.lock().unwrap().push(user.join("TurnedOff.ttf"));
    db.load_system_fonts();
    let after = db.menu_family_list();
    assert!(!has(&before, TURNED_OFF) && has(&after, TURNED_OFF) && !has(&after, DOC_ONLY), "{after:?}");

    let not_complete = FontDb::for_platform_lister_test(env, Arc::new(lister), false);
    let menu = not_complete.menu_family_list();
    assert!(has(&menu, LISTED) && has(&menu, DOC_ONLY) && has(&menu, TURNED_OFF), "{menu:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn truncated_platform_lists_keep_folder_fonts_available_until_a_complete_rescan() {
    use craft::font_catalog::{FontEnv, Os};
    const LISTED: &str = "Listed Sans 3";
    const RECOVERED: &str = "Again Sans 33";
    const HIDDEN: &str = "Other Sans 33";
    const EXTERNAL: &str = "Outer Sans 33";
    let root = std::env::temp_dir().join(format!("vc-sysfonts-{}-truncated-lister", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fonts = root.join("System/Library/Fonts");
    std::fs::create_dir_all(&fonts).unwrap();
    for (name, family) in [("Listed.ttf", LISTED), ("Again.ttf", RECOVERED), ("Other.ttf", HIDDEN)] {
        std::fs::write(fonts.join(name), renamed_to("SourceSans3-Regular.ttf", family)).unwrap();
    }
    let listed = fonts.join("Listed.ttf");
    let external = root.join("000-external.ttf");
    std::fs::write(&external, renamed_to("SourceSans3-Regular.ttf", EXTERNAL)).unwrap();
    let mut duplicates = vec![listed.clone(); 65_536];
    duplicates.push(fonts.join("Again.ttf"));
    let named = Arc::new(std::sync::Mutex::new(duplicates));
    let current = named.clone();
    let env = FontEnv { os: Os::MacOs, root: root.clone(), home: Some(root.join("home")), ..Default::default() };
    let db = FontDb::for_platform_lister_test(env, Arc::new(move || current.lock().unwrap().clone()), true);
    let menu = db.menu_family_list();
    assert!(has(&menu, LISTED) && has(&menu, RECOVERED), "a later path after duplicates stays available: {menu:?}");
    assert!(!has(&menu, HIDDEN), "the deduplicated list is complete: {menu:?}");
    let incomplete: Vec<_> = std::iter::once(listed.clone())
        .chain(std::iter::once(external))
        .chain((0..65_536).map(|n| root.join(format!("absent-{n}.ttf"))))
        .chain(std::iter::once(fonts.join("Again.ttf")))
        .collect();
    for _ in 0..2 {
        *named.lock().unwrap() = incomplete.clone();
        db.load_system_fonts();
        let menu = db.menu_family_list();
        assert!(has(&menu, LISTED) && has(&menu, RECOVERED) && has(&menu, HIDDEN), "an incomplete scan hides no folder font: {menu:?}");
        assert!(has(&menu, EXTERNAL), "an incomplete scan still reads bounded files outside font folders: {menu:?}");
        assert_eq!(db.face(RECOVERED, "Regular").unwrap().family, RECOVERED);
        assert!(has(&db.menu_family_list(), RECOVERED));
        *named.lock().unwrap() = vec![listed.clone()];
        db.load_system_fonts();
        let menu = db.menu_family_list();
        assert!(has(&menu, LISTED) && !has(&menu, RECOVERED) && !has(&menu, HIDDEN), "a complete rescan filters again: {menu:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn installed_styles_of_a_loaded_family_load_when_asked_for() {
    let dir = font_dir("styles");
    let db = FontDb::with_font_dirs(vec![dir]);
    // The family is loaded with only its Regular face (as when a bundled family is also installed).
    assert_eq!(db.add_font(renamed("SourceSans3-Regular.ttf")), 1);
    assert_eq!(db.face(FAMILY, "Bold").unwrap().style, "Bold");
    // A style nobody has still gets the closest one.
    assert_eq!(db.face(FAMILY, "Black").unwrap().style, "Bold");
}

/// Documents name fonts by PostScript name, and families can hold hyphens: the installed face of
/// that exact name gives the family and style, however the name splits.
#[test]
fn installed_faces_are_found_by_postscript_name() {
    let dir = font_dir("postscript");
    let db = FontDb::with_font_dirs(vec![dir]);
    // The renamed Source Sans 3 files keep their PostScript names.
    assert_eq!(db.by_postscript_name("SourceSans3-Bold"), Some((FAMILY.to_string(), "Bold".to_string())));
    assert_eq!(db.by_postscript_name("sourcesans3-regular"), Some((FAMILY.to_string(), "Regular".to_string())), "any case");
    assert_eq!(db.by_postscript_name("Rounded-X-Mplus-1c-black"), None);
}

/// Windows lists fonts installed as shortcuts, or by programs into their own folders, by their
/// files' full paths, and font services keep fonts in files without an extension: a file named by
/// itself is scanned whatever it is called, one found in a folder only with a font's extension (#443).
#[test]
fn a_font_file_named_by_itself_is_scanned() {
    let dir = font_dir("file");
    let bare = dir.join("Elsewhere/SysfontBold");
    std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
    std::fs::copy(dir.join("Sub/Sysfont-Bold.TTF"), &bare).unwrap();
    let db = FontDb::with_font_dirs(vec![bare.clone(), dir.join("No Such Font.ttf")]);
    assert_eq!(db.styles(FAMILY), ["Bold"]);
    assert_eq!(db.load_system_fonts(), 1);
    let folder = FontDb::with_font_dirs(vec![bare.parent().unwrap().to_path_buf()]);
    assert!(!folder.has_family(FAMILY), "in a folder, a file without a font's extension is not read");
}

/// Font menus' Font Technology › Variable: a family installed as static files beside a variable
/// one is variable, whether the scan reads a static file first or a static face is loaded.
#[test]
fn a_family_with_a_variable_file_beside_static_ones_is_variable() {
    use crate::test_fonts::{VARIABLE_FAMILY, variable_font};
    let dir = font_dir("variable");
    assert!(!FontDb::with_font_dirs(vec![dir.clone()]).family_traits(FAMILY).variable, "static files only");
    let var_dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-variable-file", std::process::id()));
    let _ = std::fs::remove_dir_all(&var_dir);
    std::fs::create_dir_all(&var_dir).unwrap();
    std::fs::write(var_dir.join("Sysfont-Variable.ttf"), rename(variable_font().unwrap(), VARIABLE_FAMILY, FAMILY)).unwrap();
    // The folders are read last to first: the static files are found first.
    let db = FontDb::with_font_dirs(vec![var_dir.clone(), dir]);
    assert!(db.family_traits(FAMILY).variable);
    assert!(!db.is_loaded(FAMILY), "the scan's traits, nothing loaded");
    // A static face of the family loaded, its variable file only scanned.
    let db = FontDb::with_font_dirs(vec![var_dir]);
    assert!(db.has_family(FAMILY));
    db.add_font(renamed("SourceSans3-Regular.ttf"));
    assert!(db.is_loaded(FAMILY) && !db.face(FAMILY, "Regular").unwrap().traits.variable);
    assert!(db.family_traits(FAMILY).variable);
}

/// Show Similar Fonts: an installed family's numbers and kind are its Regular face's, whichever file
/// is found first, read from that face's file as loading the face reads them, without loading it.
#[test]
fn the_scan_reads_a_familys_likeness_without_loading_it() {
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-likeness", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Sysfont-Italic.ttf"), renamed("SourceSans3-It.ttf")).unwrap();
    std::fs::write(dir.join("Sysfont-Regular.ttf"), renamed("SourceSans3-Regular.ttf")).unwrap();
    let scanned = FontDb::with_font_dirs(vec![dir.clone()]);
    let traits = scanned.family_traits(FAMILY);
    let likeness = traits.likeness;
    assert!(!scanned.is_loaded(FAMILY), "the scan's numbers, nothing loaded");
    assert!(scanned.loaded_faces().iter().all(|f| f.family != FAMILY));
    let loaded = FontDb::with_font_dirs(vec![]);
    assert_eq!(loaded.add_font(renamed("SourceSans3-Regular.ttf")), 1);
    let regular = loaded.face(FAMILY, "Regular").unwrap().traits;
    assert_eq!(likeness, regular.likeness);
    assert_eq!(traits.class, regular.class, "the kind of the Regular face");
    assert!(likeness.avg_width > 0 && likeness.x_height > 0 && likeness.italic_angle == Some(0), "{likeness:?}");
    // With only the italic loaded, the scanned Regular face still gives the family's numbers.
    assert_eq!(scanned.add_font(renamed("SourceSans3-It.ttf")), 1);
    assert!(scanned.is_loaded(FAMILY));
    assert_eq!(scanned.family_traits(FAMILY).likeness, likeness);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Font menus' Thai filter and Show Similar Fonts: the scan tells whether a family sets Thai as
/// loading it does. A face whose OS/2 table names neither the Thai range nor the Thai code page does
/// not set Thai, loaded or scanned, whatever its character map holds.
#[test]
fn the_scan_tells_whether_a_family_sets_thai_without_loading_it() {
    use crate::test_fonts::{THAI_FAMILY, THAI_OTHER_FAMILY, thai_font};
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-thai", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for claimed in [true, false] {
        std::fs::write(dir.join("Thaitest-Regular.ttf"), thai_font(THAI_FAMILY, claimed).unwrap()).unwrap();
        let scanned = FontDb::with_font_dirs(vec![dir.clone()]);
        let thai = scanned.family_traits(THAI_FAMILY).thai;
        assert!(!scanned.is_loaded(THAI_FAMILY), "the scan's traits, nothing loaded");
        let loaded = FontDb::with_font_dirs(vec![]);
        assert_eq!(loaded.add_font(thai_font(THAI_FAMILY, claimed).unwrap()), 1);
        assert_eq!(thai, loaded.family_traits(THAI_FAMILY).thai, "claimed: {claimed}");
        assert_eq!(thai, claimed);
    }
    // A loaded Thai family lists a scanned Thai family before a Latin family that looks the same,
    // and the order stays when the scanned family is loaded.
    std::fs::write(dir.join("Thaitest-Regular.ttf"), thai_font(THAI_FAMILY, true).unwrap()).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert_eq!(db.add_font(thai_font(THAI_OTHER_FAMILY, true).unwrap()), 1);
    let families: Vec<String> = ["Source Sans 3", THAI_FAMILY, THAI_OTHER_FAMILY].map(String::from).to_vec();
    let expected: Vec<String> = [THAI_OTHER_FAMILY, THAI_FAMILY, "Source Sans 3"].map(String::from).to_vec();
    assert_eq!(db.similar_families(THAI_OTHER_FAMILY, &families), expected);
    assert!(!db.is_loaded(THAI_FAMILY));
    assert_eq!(db.add_font(thai_font(THAI_FAMILY, true).unwrap()), 1);
    assert_eq!(db.similar_families(THAI_OTHER_FAMILY, &families), expected);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Fonts installed while the app runs are found when it comes back to the front, without
/// scanning every time (#443).
#[test]
fn the_database_tells_when_fonts_were_installed_or_removed_since_its_scan() {
    let dir = font_dir("changed");
    let db = FontDb::with_font_dirs(vec![dir.clone(), dir.join("Later")]);
    assert!(!db.installed_fonts_changed(), "nothing to compare with before the first scan");
    assert!(!db.has_family("Other Sans 33"));
    assert!(!db.installed_fonts_changed());
    changed_past_the_clock_tick(&dir.join("Sub"), || {
        std::fs::write(dir.join("Sub/Other.ttf"), renamed_to("SourceSans3-Regular.ttf", "Other Sans 33")).unwrap();
    });
    assert!(db.installed_fonts_changed(), "a font installed into a subfolder");
    assert_eq!(db.load_system_fonts(), 3);
    assert!(db.has_family("Other Sans 33") && !db.installed_fonts_changed());
    std::fs::create_dir_all(dir.join("Later")).unwrap();
    assert!(db.installed_fonts_changed(), "a font folder that didn't exist");
    db.load_system_fonts();
    changed_past_the_clock_tick(&dir, || std::fs::remove_file(dir.join("Sysfont-Regular.ttf")).unwrap());
    assert!(db.installed_fonts_changed(), "a font removed");
    assert_eq!(db.load_system_fonts(), 2);
    assert_eq!(db.styles(FAMILY), ["Bold"]);
}

/// Runs `change` on the folder `dir`, then sets the folder's modification time a minute past the
/// time it had before, so that it differs from the time a scan read even on a file system whose
/// clock ticks too coarsely to show the change.
fn changed_past_the_clock_tick(dir: &std::path::Path, change: impl FnOnce()) {
    let before = std::fs::metadata(dir).unwrap().modified().unwrap();
    change();
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    // A folder opens on Windows with FILE_FLAG_BACKUP_SEMANTICS, and setting its times needs
    // FILE_WRITE_ATTRIBUTES.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(std::os::windows::fs::OpenOptionsExt::access_mode(&mut open, 0x0100), 0x0200_0000);
    open.open(dir).unwrap().set_modified(before + std::time::Duration::from_secs(60)).unwrap();
}

/// A font a font service loads from a file without an extension, outside the font folders.
fn service_font() -> PathBuf {
    std::env::temp_dir().join(format!("vc-sysfonts-{}-service", std::process::id())).join(".29457")
}

/// The fonts a font service loads in place are cataloged: named by the platform's lister, read
/// whatever their file is called (#579), each once however often it is listed, and one it activates
/// after a scan is picked up by the next check (#2576). One test: the lister is set once per
/// process, so two tests changing what it lists would race.
#[test]
fn fonts_the_platform_lists_outside_the_font_folders_are_cataloged() {
    use std::sync::Mutex;
    static FILES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let list = |files: Vec<String>| *FILES.lock().unwrap_or_else(|e| e.into_inner()) = files;
    assert!(crate::fontdb::uses_font_service(), "without a complete lister the scan asks the font service");
    set_platform_font_files_complete(|| FILES.lock().unwrap_or_else(|e| e.into_inner()).clone());
    assert!(!crate::fontdb::uses_font_service(), "with a complete lister the scan does not also ask the font service");
    let file = service_font();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let _ = std::fs::remove_file(&file);
    // A collection lists its file once per face. The service names the file before it activates
    // the font in it.
    list(vec![file.to_string_lossy().into_owned(); 2]);
    let db = FontDb::for_system_scan_test();
    assert!(!db.installed_fonts_changed(), "nothing to compare with before the first scan");
    db.load_system_fonts();
    assert!(!db.has_family("Service Sans3"));
    changed_past_the_clock_tick(file.parent().unwrap(), || {
        std::fs::write(&file, renamed_to("SourceSans3-Regular.ttf", "Service Sans3")).unwrap();
    });
    // PLAN: the catalog's check doesn't ask the listers (font-catalog catalog.rs:447-448): a font a service activates in a folder no scan has seen is found by the next rescan only, where the app's own check found it too (#2576); a framework fix for type-w2.
    assert!(db.installed_fonts_changed(), "a font a font service activated since the scan");
    db.load_system_fonts();
    assert_eq!(db.styles("Service Sans3"), ["Regular"], "listed twice, cataloged once");
    // The lister's files outside the font folders are scanned with them, each once.
    let dirs = system_font_dirs();
    assert_eq!(dirs.iter().filter(|d| **d == file).count(), 1, "{dirs:?}");
}

#[test]
fn a_resource_fork_gives_up_its_font_files() {
    let (regular, bold) = (renamed("SourceSans3-Regular.ttf"), renamed("SourceSans3-Bold.ttf"));
    let fork = crate::suitcase::fork_of(&[regular.clone(), bold.clone()]);
    assert_eq!(crate::suitcase::sfnt_resources(&fork), [regular.as_slice(), bold.as_slice()]);
    // Damage keeps what was read before it, and never panics.
    for cut in [0, 3, 16, 300, fork.len() - 1] {
        let _ = crate::suitcase::sfnt_resources(&fork[..cut]);
    }
    assert!(crate::suitcase::sfnt_resources(&[0xFF; 600]).is_empty());
    // A fork can't make the scan read more than so many fonts.
    assert_eq!(crate::suitcase::sfnt_resources(&crate::suitcase::fork_of(&vec![b"font".to_vec(); 300])).len(), 256);
}

/// Office's fonts: a file with nothing in it but a resource fork holding the fonts, named
/// without an extension. Only macOS keeps a resource fork in a file.
#[cfg(target_os = "macos")]
// test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
#[test]
fn the_scan_reads_suitcase_fonts() {
    let dir = font_dir("suitcase");
    std::fs::remove_file(dir.join("Sysfont-Regular.ttf")).unwrap();
    std::fs::remove_file(dir.join("Sub/Sysfont-Bold.TTF")).unwrap();
    let suitcase = dir.join("Sysfont Sans3");
    std::fs::write(&suitcase, b"").unwrap();
    std::fs::write(
        suitcase.join("..namedfork/rsrc"),
        crate::suitcase::fork_of(&[renamed("SourceSans3-Regular.ttf"), renamed("SourceSans3-Bold.ttf")]),
    )
    .unwrap();
    // A file with nothing in either fork is no font.
    std::fs::write(dir.join("empty"), b"").unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert_eq!(db.styles(FAMILY), ["Regular", "Bold"]);
    let bold = db.face(FAMILY, "Bold").unwrap();
    assert_eq!((bold.family.as_str(), bold.style.as_str()), (FAMILY, "Bold"));
    assert_eq!(bold.path(), Some(suitcase.as_path()));
    assert_eq!(db.find_family("SysfontSans3").as_deref(), Some(FAMILY), "by a PostScript-style name, as an EPS names it");
}

/// The bundled Source Sans 3 Regular with a `name` table of `records` (platform, language, name id,
/// text): Windows Unicode (UTF-16) or Mac Roman (ASCII here).
fn named(records: &[(u16, u16, u16, &str)]) -> Vec<u8> {
    let mut records = records.to_vec();
    records.sort_by_key(|r| (r.0, r.1, r.2));
    let (mut name, mut strings) = (vec![], vec![]);
    let n = records.len() as u16;
    for v in [0, n, 6 + 12 * n] {
        name.extend_from_slice(&v.to_be_bytes());
    }
    for &(platform, lang, id, s) in &records {
        let bytes: Vec<u8> = if platform == 3 { s.encode_utf16().flat_map(u16::to_be_bytes).collect() } else { s.as_bytes().to_vec() };
        let encoding = if platform == 3 { 1 } else { 0 };
        for v in [platform, encoding, lang, id, bytes.len() as u16, strings.len() as u16] {
            name.extend_from_slice(&v.to_be_bytes());
        }
        strings.extend(bytes);
    }
    name.extend(strings);
    let base = std::fs::read(super::font_dir().join("SourceSans3-Regular.ttf")).unwrap();
    let font = skrifa::FontRef::new(&base).unwrap();
    let mut builder = write_fonts::FontBuilder::new();
    builder.add_raw(write_fonts::types::Tag::new(b"name"), name);
    for r in font.table_directory.table_records() {
        let tag = write_fonts::types::Tag::new(&r.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(r.tag()).unwrap().as_bytes());
        }
    }
    builder.build()
}

const EN: u16 = 0x0409;
const JA: u16 = 0x0411;

/// Copying a file a search offers into a folder the scan reads makes the font resolve exactly from
/// that file, and a file it doesn't offer doesn't: the search matches fonts as `resolve` finds
/// them. Each case resolves the font, copies the file into a scanned folder, rescans and resolves
/// again, as the app does.
#[test]
fn wanted_fonts_match_as_resolve_finds_them() {
    let one = named(&[(3, EN, 1, "Parity One"), (3, EN, 2, "Regular"), (3, EN, 6, "ParityOne-Regular")]);
    let two = named(&[
        (3, EN, 1, "Parity Two"),
        (3, EN, 2, "Regular"),
        (3, EN, 6, "ParityTwo-Regular"),
        (3, EN, 16, "Parity Two"),
        (3, JA, 16, "パリティ二"),
        (3, EN, 17, "Regular"),
    ]);
    // Laid out like Hiragino Sans W3: a legacy family per weight, paired with its legacy style, and
    // a PostScript name that reads as the legacy family.
    let three = |postscript: &str| {
        named(&[
            (1, 0, 1, "Parity Three"),
            (1, 0, 2, "W3"),
            (3, EN, 1, "Parity Three W3"),
            (3, EN, 2, "Regular"),
            (3, EN, 6, postscript),
            (3, EN, 16, "Parity Three"),
            (3, EN, 17, "W3"),
            (3, JA, 1, "パリティ三 W3"),
            (3, JA, 2, "Regular"),
            (3, JA, 16, "パリティ三"),
            (3, JA, 17, "W3"),
        ])
    };
    let (three, three_ps) = (three("ParityThree-W3"), three("PThree-W3"));
    // A PostScript name that is the family's name.
    let findme = named(&[(3, EN, 1, "Findme"), (3, EN, 2, "Regular"), (3, EN, 6, "Findme")]);
    let psdiff = named(&[(3, EN, 1, "Psdiff Sans"), (3, EN, 2, "Regular"), (3, EN, 6, "PsdiffSans-Regular")]);
    let variable = crate::test_fonts::variable_font().unwrap();
    let four = |style: &str, ja_style: &str| {
        named(&[
            (3, EN, 1, "Parity Four"),
            (3, EN, 2, style),
            (3, EN, 6, &format!("ParityFour-{style}")),
            (3, EN, 16, "Parity Four"),
            (3, EN, 17, style),
            (3, JA, 16, "パリティ四"),
            (3, JA, 17, ja_style),
        ])
    };
    let (four_regular, four_bold) = (four("Regular", "標準"), four("Bold", "太字"));
    let five = named(&[(3, EN, 1, "Parity Five"), (3, EN, 2, "Bold"), (3, EN, 6, "ParityFive-Bold"), (3, EN, 17, "Bold"), (3, JA, 17, "太字")]);
    // A family whose regular face is named Book (as DejaVu Sans names it), and its condensed face.
    use crate::tests::regular_style::face;
    let six_book = face(&[(1, "Parity Six"), (2, "Book"), (4, "Parity Six"), (6, "ParitySix")], 400, 5);
    let six_condensed = face(
        &[(1, "Parity Six Condensed"), (2, "Book"), (4, "Parity Six Condensed"), (6, "ParitySix-Condensed"), (16, "Parity Six"), (17, "Condensed")],
        400,
        3,
    );
    let four_installed = Some(four_regular.as_slice());
    // (family, style, the face installed, candidate file, provides it)
    type Case<'a> = (&'a str, &'a str, Option<&'a [u8]>, &'a [u8], bool);
    let cases: Vec<Case> = vec![
        ("Parity One", "Regular", None, &one, true),
        ("parity one", "REGULAR", None, &one, true),
        ("Parity One", "Bold", None, &one, false),
        ("Parity One", "Regular", None, &four_bold, false),
        ("パリティ二", "Regular", None, &two, true),
        ("パリティ二", "Bold", None, &two, false),
        ("Parity Three W3", "Regular", None, &three_ps, true),
        ("Parity Three W3", "Bold", None, &three_ps, false),
        ("PThree-W3", "Bold", None, &three_ps, true),
        // The legacy family reads as the PostScript name, which names the W3 face.
        ("Parity Three W3", "Bold", None, &three, true),
        ("パリティ三", "W3", None, &three, true),
        ("パリティ三", "Bold", None, &three, false),
        ("Findme", "Bold", None, &findme, false),
        ("Find-me", "Regular", None, &findme, true),
        // A family's name goes before a PostScript name that reads the same.
        ("Find-me", "Bold", None, &findme, false),
        ("PsdiffSans-Regular", "Bold", None, &psdiff, true),
        ("Varitest Sans", "SemiBold", None, &variable, true),
        ("Varitest Sans", "Normal", None, &variable, true),
        ("VaritestSans-Bold", "Regular", None, &variable, true),
        ("Varitest Sans", "Black", None, &variable, false),
        ("Parity Five", "太字", None, &five, true),
        ("Parity Four", "Bold", four_installed, &four_bold, true),
        ("パリティ四", "Bold", four_installed, &four_bold, true),
        ("Parity Four", "太字", four_installed, &four_bold, false),
        ("Parity Four", "Bold", four_installed, &one, false),
        ("Parity Six", "Regular", None, &six_book, true),
        ("Parity Six", "", None, &six_book, true),
        ("Parity Six", "Regular", Some(six_condensed.as_slice()), &six_book, true),
    ];
    for (i, (family, style, installed, candidate, provides)) in cases.into_iter().enumerate() {
        let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-wanted-{i}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (base, new) = (dir.join("base"), dir.join("new"));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        if let Some(installed) = installed {
            std::fs::write(base.join("Installed.ttf"), installed).unwrap();
        }
        let db = FontDb::with_font_dirs(vec![base, new.clone()]);
        let (face, m) = db.resolve(family, style).unwrap();
        assert_eq!(m, if installed.is_some() { FontMatch::Style } else { FontMatch::Missing }, "case {i}: {family} {style}");
        let wanted = WantedFont { family: family.into(), style: style.into(), installed: (m == FontMatch::Style).then(|| face.family.clone()) };
        let file = new.join("Candidate.ttf");
        std::fs::write(&file, candidate).unwrap();
        db.load_system_fonts();
        let (face, m) = db.resolve(family, style).unwrap();
        let exact = m == FontMatch::Exact && face.path().map(|p| std::fs::canonicalize(p).unwrap()) == Some(std::fs::canonicalize(&file).unwrap());
        assert_eq!(exact, provides, "case {i}: resolve gave {face:?} {m:?} for {family} {style}");
        assert_eq!(WantedFonts::new(&[wanted]).provided_by(&file) == [0], provides, "case {i}: the search, for {family} {style}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A search reads only so much of a file: of a collection whose header gives 300 faces it reads
/// the first 64, and a cap on the bytes read ends it early.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_search_reads_at_most_its_share_of_a_font_file() {
    use crate::fontdb::file_face_names_within;
    let face = renamed("SourceSans3-Regular.ttf");
    let tables = u16::from_be_bytes([face[4], face[5]]) as usize;
    let len = |tag: &[u8]| {
        let r = (0..tables).map(|i| 12 + 16 * i).find(|&r| &face[r..r + 4] == tag).unwrap();
        u64::from(u32::from_be_bytes(face[r + 12..r + 16].try_into().unwrap()))
    };
    // What one face costs: its table directory, its name, OS/2 and head tables and the post table's header.
    let per_face = 12 + 16 * tables as u64 + len(b"name") + len(b"OS/2") + len(b"head") + 32;
    let n = 300;
    let base = 12 + 4 * n;
    let mut ttc = b"ttcf".to_vec();
    ttc.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    ttc.extend_from_slice(&(n as u32).to_be_bytes());
    for _ in 0..n {
        ttc.extend_from_slice(&(base as u32).to_be_bytes());
    }
    // Every face is the one font, whose table offsets count from the start of the collection.
    let mut f = face.clone();
    for r in 0..tables {
        let at = 12 + r * 16 + 8;
        let off = u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) + base as u32;
        f[at..at + 4].copy_from_slice(&off.to_be_bytes());
    }
    ttc.extend(f);
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-many", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Many.ttc");
    std::fs::write(&file, ttc).unwrap();
    assert_eq!(file_face_names_within(&file, 256, u64::MAX).len(), 256);
    assert_eq!(file_face_names_within(&file, 64, u64::MAX).len(), 64);
    // The header, 64 offsets and three faces.
    assert_eq!(file_face_names_within(&file, 64, 12 + 4 * 64 + 3 * per_face).len(), 3);
    let wanted = WantedFonts::new(&[WantedFont { family: FAMILY.into(), style: "Regular".into(), installed: None }]);
    // The 64 faces a search reads of it.
    let bytes = 12 + 4 * 64 + 64 * per_face;
    assert_eq!(wanted.look_at(&file), LookedAt { fonts: vec![0], readable: true, too_long: false, bytes });
    assert_eq!(wanted.look_at(&dir.join("No Such.ttf")), LookedAt::default());
}

/// A search reads a suitcase font only when its whole resource fork fits in the 8 MB a search reads
/// of one file.
#[cfg(target_os = "macos")]
// test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
#[test]
fn a_search_reads_a_suitcase_font_only_within_its_share() {
    use crate::fontdb::file_face_names_within;
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-big-suitcase", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let suitcase = dir.join("Sysfont Sans3");
    std::fs::write(&suitcase, b"").unwrap();
    let fork = crate::suitcase::fork_of(&[renamed("SourceSans3-Regular.ttf")]);
    let len = fork.len() as u64;
    std::fs::write(suitcase.join("..namedfork/rsrc"), &fork).unwrap();
    assert_eq!(file_face_names_within(&suitcase, 64, len).len(), 1);
    assert!(file_face_names_within(&suitcase, 64, len - 1).is_empty());
    let wanted = WantedFonts::new(&[WantedFont { family: FAMILY.into(), style: "Regular".into(), installed: None }]);
    assert_eq!(wanted.look_at(&suitcase), LookedAt { fonts: vec![0], readable: true, too_long: false, bytes: len });
    // Past the 8 MB a search reads of one file.
    let mut big = fork;
    big.resize(WantedFonts::SEARCH_READ as usize + 1, 0);
    std::fs::write(suitcase.join("..namedfork/rsrc"), big).unwrap();
    assert_eq!(wanted.look_at(&suitcase), LookedAt { too_long: true, ..LookedAt::default() });
    let _ = std::fs::remove_dir_all(&dir);
}

/// A suitcase font read for one search (Retype) is read no further than one byte past the limit,
/// and the bytes read are counted.
#[cfg(target_os = "macos")]
// test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
#[test]
fn a_suitcase_font_read_for_a_search_counts_the_bytes_of_its_fork() {
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-unloaded-suitcase", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let suitcase = dir.join("Sysfont Sans3");
    std::fs::write(&suitcase, b"").unwrap();
    let fork = crate::suitcase::fork_of(&[renamed("SourceSans3-Regular.ttf")]);
    let len = fork.len() as u64;
    std::fs::write(suitcase.join("..namedfork/rsrc"), &fork).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    let file = db.read_unloaded_file(&suitcase, len);
    assert_eq!((file.faces.len(), file.bytes, file.too_long), (1, len, false));
    let long = db.read_unloaded_file(&suitcase, len - 1);
    assert_eq!((long.faces.len(), long.bytes, long.too_long), (0, len, true));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn font_files_are_told_by_their_extension() {
    for name in ["a/B.TTF", "c.otf", "d.Ttc", "e.otc"] {
        assert!(is_font_file(Path::new(name)), "{name}");
    }
    for name in ["f.ttf.txt", "ttf", ".29457", "g.woff2", "h.fon"] {
        assert!(!is_font_file(Path::new(name)), "{name}");
    }
}

/// VectorCraft's own Fonts folder joins the scan once set, even before it exists; only the first
/// folder set counts.
#[test]
fn the_app_font_folder_is_read_by_the_scan() {
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-app-fonts", std::process::id()));
    set_app_font_dir(dir.clone());
    set_app_font_dir(dir.join("Other"));
    assert_eq!(app_font_dir(), Some(dir.as_path()));
    let dirs = system_font_dirs();
    assert_eq!(dirs.iter().filter(|d| **d == dir).count(), 1, "{dirs:?}");
    assert!(!dirs.contains(&dir.join("Other")));
}

/// #394 Preferences › Type › Show Font Names in English: off, menus label the family in its
/// native language; on (default), the English name. Documents still resolve by either name.
#[test]
fn family_display_name_follows_show_font_names_in_english() {
    let bytes = named(&[
        (3, EN, 1, "Hiragino Sans"),
        (3, EN, 2, "Regular"),
        (3, EN, 6, "HiraginoSans-Regular"),
        (3, EN, 16, "Hiragino Sans"),
        (3, JA, 16, "ヒラギノ角ゴシック"),
        (3, EN, 17, "Regular"),
    ]);
    let db = FontDb::with_font_dirs(vec![]);
    assert!(db.add_font(bytes) > 0);
    assert_eq!(db.family_display_name("Hiragino Sans", None), "Hiragino Sans");
    assert_eq!(db.family_display_name("Hiragino Sans", Some("en")), "ヒラギノ角ゴシック");
    assert_eq!(db.family_display_name("ヒラギノ角ゴシック", Some("en")), "ヒラギノ角ゴシック");
    assert_eq!(db.family_display_name("Source Sans 3", Some("en")), "Source Sans 3");
    let face = db.face("ヒラギノ角ゴシック", "Regular").unwrap();
    assert_eq!(face.family, "Hiragino Sans");
}

/// A family named in several languages is labeled in the interface language, for a loaded font and
/// for an installed one before a face of it is loaded.
#[test]
fn family_display_name_chooses_the_interface_language() {
    const ZH_TW: u16 = 0x0404;
    const ZH_CN: u16 = 0x0804;
    let bytes = named(&[
        (3, EN, 1, "Many Tongues"),
        (3, EN, 2, "Regular"),
        (3, EN, 6, "ManyTongues-Regular"),
        (3, JA, 1, "多言語書体"),
        (3, ZH_CN, 1, "多语字体"),
        (3, ZH_TW, 1, "多語字體"),
    ]);
    let loaded = FontDb::with_font_dirs(vec![]);
    assert!(loaded.add_font(bytes.clone()) > 0);
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-many-tongues", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tongues.ttf"), bytes).unwrap();
    let catalog = FontDb::with_font_dirs(vec![dir.clone()]);
    for (source, db) in [("loaded", loaded), ("catalog", catalog)] {
        for (language, expected) in [("ja", "多言語書体"), ("zh-hans", "多语字体"), ("zh-hant", "多語字體")] {
            assert_eq!(db.family_display_name("Many Tongues", Some(language)), expected, "{source}, {language}");
        }
        assert_eq!(db.family_display_name("Many Tongues", None), "Many Tongues", "{source}: English requested");
        assert_eq!(db.is_loaded("Many Tongues"), source == "loaded", "{source}: catalog names need no face loading");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// #2208: English-only typographic names must not hide a localized legacy family name.
/// Cover both fonts added as bytes and the system-font catalog before a face is loaded.
#[test]
fn family_display_name_falls_back_to_localized_legacy_names() {
    const ZH: u16 = 0x0804;
    for (case, (typographic, legacy, expected)) in
        [(None, Some("宋体"), "宋体"), (Some("排印宋体"), Some("宋体"), "排印宋体"), (None, None, "SimSun")].into_iter().enumerate()
    {
        let mut records = vec![(3, EN, 1, "SimSun"), (3, EN, 2, "Regular"), (3, EN, 6, "SimSun-Regular"), (3, EN, 16, "SimSun")];
        if let Some(label) = typographic {
            records.push((3, ZH, 16, label));
        }
        if let Some(label) = legacy {
            records.push((3, ZH, 1, label));
        }
        let bytes = named(&records);
        let loaded = FontDb::with_font_dirs(vec![]);
        assert!(loaded.add_font(bytes.clone()) > 0);
        let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-localized-family-{case}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("localized.ttf"), bytes).unwrap();
        let catalog = FontDb::with_font_dirs(vec![dir.clone()]);
        for (source, db) in [("loaded", loaded), ("catalog", catalog)] {
            assert_eq!(db.family_display_name("SimSun", None), "SimSun", "{source}, case {case}: English requested");
            assert_eq!(db.family_display_name("SimSun", Some("en")), expected, "{source}, case {case}: native requested");
            assert_eq!(db.family_display_name("SimSun", None), "SimSun", "{source}, case {case}: switch back to English");
            assert_eq!(db.is_loaded("SimSun"), source == "loaded", "{source}, case {case}: catalog names need no face loading");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Thai typed in a font without Thai takes an installed font made for Thai (Leelawadee UI,
/// Thonburi, Noto Sans Thai…), whatever other face covering Thai loaded first; Latin beside it keeps
/// the font chosen. Skipped where none of those families is installed.
#[test]
fn thai_falls_back_to_a_font_made_for_thai() {
    let db = FontDb::global();
    let Some(thai) = crate::fontdb::THAI_FAMILIES.iter().find(|f| db.has_family(f)) else {
        eprintln!("skipped: no Thai font installed");
        return;
    };
    let st = vectorcraft_doc::CharStyle { size: 20.0, ..Default::default() };
    let l = layout(db, &TextObject::point(kurbo::Point::ZERO, "Thai ภาษาไทย", st));
    let family = |g: &PositionedGlyph| db.face_by_id(g.font_id).map(|f| f.family.clone()).unwrap_or_default();
    let (latin, thai_glyphs) = l.glyphs.split_at(5);
    assert_eq!(thai_glyphs.len(), "ภาษาไทย".chars().count(), "a glyph for each Thai letter");
    assert!(latin.iter().all(|g| family(g) == FALLBACK_FAMILY), "{:?}", latin.iter().map(family).collect::<Vec<_>>());
    let first = crate::fontdb::THAI_FAMILIES.iter().find(|f| thai_glyphs.iter().all(|g| family(g).eq_ignore_ascii_case(f)));
    assert!(first.is_some(), "Thai drawn in {:?}; {thai} is installed", thai_glyphs.iter().map(family).collect::<Vec<_>>());
    assert!(thai_glyphs.iter().all(|g| g.gid != 0), "no .notdef");
}

/// #1258: full names can differ from the PostScript name, and name one particular face.
#[test]
fn full_names_resolve_faces_and_missing_font_searches() {
    let data = named(&[
        (3, EN, 1, "Alias Script"),
        (3, EN, 2, "Italic"),
        (3, EN, 4, "Alias Script Italic"),
        (3, JA, 4, "例の書体 斜体"),
        (3, EN, 6, "AliasScriptI"),
    ]);
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-full-name", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Alias.ttf");
    std::fs::write(&file, &data).unwrap();
    for loaded in [false, true] {
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        if loaded {
            assert!(db.add_font(data.clone()) > 0);
        }
        for name in ["Alias Script Italic", "Alias-Script-Italic", "ALIAS SCRIPT ITALIC", "例の書体 斜体", "AliasScriptI"] {
            for requested_style in ["Regular", "Bold"] {
                let (face, matched) = db.resolve(name, requested_style).unwrap();
                assert_eq!((face.family.as_str(), face.style.as_str(), matched), ("Alias Script", "Italic", FontMatch::Exact));
                let wanted = WantedFonts::new(&[WantedFont { family: name.into(), style: requested_style.into(), installed: None }]);
                assert_eq!(wanted.provided_by(&file), [0], "search for {name} {requested_style}");
            }
        }
        // Full names are face aliases; the API for actual PostScript names stays precise.
        assert!(db.find_postscript("Alias Script Italic").is_none());
        assert!(db.by_postscript_name("Alias Script Italic").is_none());
        assert_eq!(db.find_postscript("AliasScriptI").unwrap().style, "Italic");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A real family's name keeps the requested style even if another face uses it as a full name.
#[test]
fn a_full_name_does_not_override_an_installed_family() {
    let db = FontDb::with_font_dirs(vec![]);
    assert!(
        db.add_font(named(&[(3, EN, 1, "Alias Script"), (3, EN, 2, "Italic"), (3, EN, 4, "Alias Script Italic"), (3, EN, 6, "AliasScriptI")])) > 0
    );
    assert!(db.add_font(named(&[(3, EN, 1, "Alias Script Italic"), (3, EN, 2, "Regular"), (3, EN, 6, "OtherAlias-Regular")])) > 0);
    let (face, matched) = db.resolve("Alias Script Italic", "Regular").unwrap();
    assert_eq!((face.family.as_str(), face.style.as_str(), matched), ("Alias Script Italic", "Regular", FontMatch::Exact));
}

/// When type is set in a font that isn't installed, layout searches the loaded faces' names for the
/// font's name once until fonts are added.
#[test]
fn a_missing_fonts_name_is_looked_up_once_until_fonts_are_added() {
    use crate::fontdb::alias_lists;
    let db = FontDb::with_font_dirs(vec![]);
    // One lookup lists the names of every loaded face.
    let before = alias_lists();
    assert_eq!(db.canonical("Gone Sans", "Bold"), ("Gone Sans".to_string(), "Bold".to_string()));
    let one_lookup = alias_lists() - before;
    let style = vectorcraft_doc::CharStyle { font_family: "Gone Sans".into(), ..Default::default() };
    let t = TextObject::point(kurbo::Point::ZERO, &vec!["Set in a font that is not installed."; 20].join("\n"), style);
    let before = alias_lists();
    for _ in 0..2 {
        assert_eq!(layout(&db, &t).lines.len(), 20);
    }
    assert_eq!(alias_lists() - before, one_lookup, "two layouts of 20 paragraphs list the faces' names once");
    // A font added since has the name as its full name.
    assert_eq!(db.add_font(named(&[(3, EN, 1, "Found Sans"), (3, EN, 2, "Bold"), (3, EN, 4, "Gone Sans"), (3, EN, 6, "FoundSans-Bold")])), 1);
    let l = layout(&db, &t);
    assert!(!l.glyphs.is_empty() && l.glyphs.iter().all(|g| db.face_by_id(g.font_id).is_some_and(|f| f.family == "Found Sans")));
}

/// Until an installed font has a name, `canonical` returns the name and the style asked for each
/// time; once a rescan finds the font, the name gives the font's family.
#[test]
fn a_name_asked_for_before_its_font_is_installed_finds_it_after_a_rescan() {
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-asked-before", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let answer = |family: &str, style: &str| (family.to_string(), style.to_string());
    for _ in 0..2 {
        for style in ["Regular", "Bold"] {
            assert_eq!(db.canonical("Later Three W3", style), answer("Later Three W3", style));
            assert_eq!(db.canonical("後の三", style), answer("後の三", style));
        }
    }
    // The name table is laid out like Hiragino Sans W3's, with a legacy family paired with its
    // legacy style.
    let three = named(&[
        (1, 0, 1, "Later Three"),
        (1, 0, 2, "W3"),
        (3, EN, 1, "Later Three W3"),
        (3, EN, 2, "Regular"),
        (3, EN, 6, "LThree-W3"),
        (3, EN, 16, "Later Three"),
        (3, EN, 17, "W3"),
        (3, JA, 16, "後の三"),
        (3, JA, 17, "W3"),
    ]);
    std::fs::write(dir.join("LaterThree.ttf"), three).unwrap();
    assert_eq!(db.load_system_fonts(), 1);
    for _ in 0..2 {
        assert_eq!(db.canonical("Later Three W3", "Regular"), answer("Later Three", "W3"));
        assert_eq!(db.canonical("Later Three W3", "Bold"), answer("Later Three", "Bold"));
        assert_eq!(db.canonical("後の三", "Bold"), answer("Later Three", "Bold"));
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A document names `Gilroy-Black` as the family Gilroy in the style Black. A file whose own family is
/// `Gilroy-Black`, with no style, is that face, once cataloged and in a search of a folder.
#[test]
fn a_search_finds_the_file_of_a_postscript_name_split_into_family_and_style() {
    let data = named(&[(3, EN, 1, "Gilroy-Black"), (3, EN, 4, "Gilroy-Black"), (3, EN, 6, "Gilroy-Black")]);
    let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-split-ps", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Gilroy-Black.ttf");
    std::fs::write(&file, &data).unwrap();
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let (face, matched) = db.resolve("Gilroy", "Black").unwrap();
    assert_eq!(matched, FontMatch::Exact, "{face:?}");
    let wanted = |style: &str| WantedFonts::new(&[WantedFont { family: "Gilroy".into(), style: style.into(), installed: None }]);
    assert_eq!(wanted("Black").provided_by(&file), [0]);
    assert!(wanted("Bold").provided_by(&file).is_empty(), "another style of the family is another file");
    assert!(wanted("").provided_by(&file).is_empty(), "without a style, the family alone is not the PostScript name");
    let _ = std::fs::remove_dir_all(dir);
    // The search offers a file only when installing it resolves the name exactly: not when the
    // joined name is only a full name, and not when a legacy family of the same name resolves it
    // first, to another style.
    let cases = [
        ("full-name", vec![(3, EN, 1, "Gilroy Black"), (3, EN, 4, "Gilroy Black"), (3, EN, 6, "GilroyBlk")]),
        (
            "legacy",
            vec![(3, EN, 1, "Gilroy"), (3, EN, 2, "Regular"), (3, EN, 16, "Gilroy Display"), (3, EN, 17, "Regular"), (3, EN, 6, "Gilroy-Black")],
        ),
    ];
    for (name, records) in cases {
        let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-split-ps-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("{name}.ttf"));
        std::fs::write(&file, named(&records)).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let exact = db.resolve("Gilroy", "Black").is_some_and(|(_, matched)| matched == FontMatch::Exact);
        assert!(!exact, "{name}: installing the file doesn't resolve Gilroy Black exactly");
        assert!(wanted("Black").provided_by(&file).is_empty(), "{name}: so the search doesn't offer it");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// In a collection whose faces share a legacy family but not a typographic one, the search looks
/// for the style asked for in each face's family, in either order.
#[test]
fn a_search_finds_a_style_among_the_faces_of_a_shared_legacy_family() {
    let regular = named(&[(3, EN, 1, "Gilroy"), (3, EN, 2, "Regular"), (3, EN, 16, "Gilroy Text"), (3, EN, 17, "Regular")]);
    let black =
        named(&[(3, EN, 1, "Gilroy"), (3, EN, 2, "Regular"), (3, EN, 16, "Gilroy Display"), (3, EN, 17, "Black"), (3, EN, 6, "Gilroy-Black")]);
    for (order, faces) in [("regular-first", [regular.clone(), black.clone()]), ("black-first", [black.clone(), regular.clone()])] {
        let dir = std::env::temp_dir().join(format!("vc-sysfonts-{}-shared-legacy-{order}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("shared.ttc");
        std::fs::write(&file, collection(&faces)).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let (face, matched) = db.resolve("Gilroy", "Black").unwrap();
        assert_eq!(matched, FontMatch::Exact, "{order}: {face:?}");
        let wanted = WantedFonts::new(&[WantedFont { family: "Gilroy".into(), style: "Black".into(), installed: None }]);
        assert_eq!(wanted.provided_by(&file), [0], "{order}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
