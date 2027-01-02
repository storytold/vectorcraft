use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use kurbo::{Affine, BezPath, Shape};
use serde_json::json;
use vectorcraft_doc::CompositeFont;
use vectorcraft_text::retype::{RetypeIndex, Script, shape_key};
use vectorcraft_text::{FontDb, FontFace};

use super::{Limits, search, search_within};
use crate::Session;

/// A database whose installed fonts are copies of the bundled Source Sans 3 Regular named
/// `families`, one file each, in a folder of their own: they are installed and not loaded.
/// Returns the database and the files.
fn installed(tag: &str, families: &[&str]) -> (FontDb, Vec<PathBuf>) {
    let dir = vectorcraft_testkit::temp_dir(&format!("retype-installed-{tag}"));
    let mut files = vec![];
    for family in families {
        let postscript = format!("{}-Regular", family.replace(' ', ""));
        let data = vectorcraft_text::test_fonts::named_copy(false, (family, "Regular", "Version 1.000", &postscript)).unwrap();
        let path = dir.join(format!("{postscript}.ttf"));
        std::fs::write(&path, data).unwrap();
        files.push(path);
    }
    (FontDb::with_font_dirs(vec![dir]), files)
}

/// The glyphs of `text` in the bundled Source Sans 3 Regular, as outlines at 30 pt.
fn glyphs(db: &FontDb, text: &str) -> Vec<BezPath> {
    let face = db.face("Source Sans 3", "Regular").unwrap();
    text.chars()
        .enumerate()
        .map(|(i, c)| Affine::translate((40.0 + 30.0 * i as f64, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&face, face.glyph_for(c)))
        .collect()
}

fn keys(shapes: &[BezPath]) -> BTreeSet<u64> {
    shapes.iter().filter_map(shape_key).collect()
}

/// `paths` as a search compares them, each matched whole.
fn whole(paths: Vec<BezPath>) -> Vec<super::Shape> {
    paths.into_iter().map(super::Shape::whole).collect()
}

fn unloaded(db: &FontDb, family: &str) -> bool {
    db.unloaded_installed_faces().iter().any(|f| f.family == family)
}

/// A face a search reads whose file is written again, and the folders scanned again, before the
/// search loads it is neither found nor loaded. The next search reads the file as it is now and
/// loads the new face.
#[test]
fn a_face_whose_file_is_written_again_before_it_loads_is_not_loaded() {
    use std::sync::Arc;
    use vectorcraft_text::test_fonts::named_copy;
    let names = ("Retype Rewritten", "Regular", "Version 1.000", "RetypeRewritten-Regular");
    let dir = vectorcraft_testkit::temp_dir("retype-installed-rewritten");
    let path = dir.join("RetypeRewritten-Regular.ttf");
    std::fs::write(&path, named_copy(false, names).unwrap()).unwrap();
    let db = Arc::new(FontDb::with_font_dirs(vec![dir]));
    assert_eq!(db.load_system_fonts(), 1);
    // Between the read and the load: Inter's glyphs are written over the file under the same
    // names, with a later modification time, and the folders are scanned again. Once.
    let (hook_db, hook_path) = (db.clone(), path.clone());
    let written = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hook_written = written.clone();
    super::BEFORE_LOAD.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |_: &Arc<vectorcraft_text::FontFace>| {
            if hook_written.swap(true, std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            let modified = std::fs::metadata(&hook_path).unwrap().modified().unwrap();
            std::fs::write(&hook_path, named_copy(true, names).unwrap()).unwrap();
            std::fs::File::options().write(true).open(&hook_path).unwrap().set_modified(modified + std::time::Duration::from_secs(2)).unwrap();
            assert_ne!(std::fs::metadata(&hook_path).unwrap().modified().unwrap(), modified, "the file's stamp changed");
            hook_db.load_system_fonts();
        }));
    });
    let source = glyphs(&db, "Rx");
    let refs: Vec<&BezPath> = source.iter().collect();
    let found = search(&db, &refs, false);
    super::BEFORE_LOAD.with(|hook| *hook.borrow_mut() = None);
    let found = found.unwrap();
    assert!(written.load(std::sync::atomic::Ordering::Relaxed), "the search read the face and went to load it");
    assert_eq!(found.read, 1);
    assert_eq!(found.faces.len(), 0, "the face read before the file was written again is not found");
    assert!(!db.loaded_faces().iter().any(|f| f.family == "Retype Rewritten"), "nor loaded");
    assert!(unloaded(&db, "Retype Rewritten"));

    // The next search reads Inter's glyphs from the file and loads them.
    let inter = db.face("Inter", "Regular").unwrap();
    let shapes: Vec<BezPath> = "Rx"
        .chars()
        .enumerate()
        .map(|(i, c)| Affine::translate((40.0 + 30.0 * i as f64, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&inter, inter.glyph_for(c)))
        .collect();
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let found = search(&db, &refs, false).unwrap();
    assert_eq!(found.faces.len(), 1);
    let face = &found.faces[0];
    assert_eq!((face.family.as_str(), face.path()), ("Retype Rewritten", Some(path.as_path())));
    assert_eq!(face.advance(face.glyph_for('R')), inter.advance(inter.glyph_for('R')), "the new bytes");
    assert_eq!(db.loaded_faces().iter().filter(|f| f.family == "Retype Rewritten").map(|f| f.id()).collect::<Vec<_>>(), [face.id()]);
}

/// A face that completes a split shape only with faces read before it, one of whose files is
/// written again before that face loads, is kept for the faces read after it, and so are the
/// other faces read before: a later face holding the missing glyph completes the shape with them.
#[test]
fn a_face_whose_companion_was_written_again_completes_a_split_shape_with_a_later_face() {
    use std::sync::Arc;
    use vectorcraft_text::test_fonts::named_copy;
    let (db, a, word, groups) = three_glyph_word("retype-installed-stale-companion", true);
    // Just before A loads with B, Source Sans 3's glyphs are written over A's file.
    let rewrote = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hook_rewrote = rewrote.clone();
    super::BEFORE_LOAD.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face: &Arc<vectorcraft_text::FontFace>| {
            if face.family != "Retype Stale A" || hook_rewrote.swap(true, std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            let modified = std::fs::metadata(&a).unwrap().modified().unwrap();
            std::fs::write(&a, named_copy(false, ("Retype Stale A", "Regular", "Version 1.000", "RetypeStaleA-Regular")).unwrap()).unwrap();
            std::fs::File::options().write(true).open(&a).unwrap().set_modified(modified + std::time::Duration::from_secs(2)).unwrap();
            assert_ne!(std::fs::metadata(&a).unwrap().modified().unwrap(), modified, "the file's stamp changed");
        }));
    });
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false);
    super::BEFORE_LOAD.with(|hook| *hook.borrow_mut() = None);
    let found = found.unwrap();
    assert!(rewrote.load(std::sync::atomic::Ordering::Relaxed), "A was read and went to load with B");
    assert_eq!(found.read, 4);
    let mut families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
    families.sort_unstable();
    assert_eq!(families, ["Retype Stale B", "Retype Stale C", "Retype Stale Serif"]);
    assert!(!db.loaded_faces().iter().any(|f| f.family == "Retype Stale A"), "A's old bytes are not loaded");
}

/// A database whose installed files are read in this order: Retype Stale A (Inter's glyphs),
/// Retype Stale Serif (Source Serif 4's), Retype Stale B (Source Sans 3's) and, with `c`, Retype
/// Stale C (Inter's again), in a folder `tag` of their own. With it, A's file, and a word of
/// Source Sans 3's W, Source Serif 4's R and Inter's k outlined as one compound path, split into its
/// three glyphs.
fn three_glyph_word(tag: &str, c: bool) -> (FontDb, PathBuf, BezPath, Vec<BezPath>) {
    use vectorcraft_text::test_fonts::named_copy;
    use write_fonts::{FontBuilder, types::Tag};
    let dir = vectorcraft_testkit::temp_dir(tag);
    let file = |family: &str, inter: bool, after: usize| {
        let postscript = format!("{}-Regular", family.replace(' ', ""));
        let data = named_copy(inter, (family, "Regular", "Version 1.000", &postscript)).unwrap();
        padded_font(dir.join(format!("{postscript}.ttf")), data, after)
    };
    let (a, a_len) = file("Retype Stale A", true, 0);
    let serif_bytes = include_bytes!("../../../../assets/fonts/SourceSerif4-Regular.ttf");
    let serif = skrifa::FontRef::new(serif_bytes).unwrap();
    let renamed = named_copy(false, ("Retype Stale Serif", "Regular", "Version 1.000", "RetypeStaleSerif-Regular")).unwrap();
    let names = skrifa::FontRef::new(&renamed).unwrap();
    let name = Tag::new(b"name");
    let mut builder = FontBuilder::new();
    builder.add_raw(name, names.table_data(skrifa::Tag::new(b"name")).unwrap().as_bytes());
    for record in serif.table_directory.table_records() {
        let tag = Tag::new(&record.tag().to_be_bytes());
        if tag != name {
            builder.add_raw(tag, serif.table_data(record.tag()).unwrap().as_bytes());
        }
    }
    let (_, serif_len) = padded_font(dir.join("RetypeStaleSerif-Regular.ttf"), builder.build(), a_len);
    let (_, b_len) = file("Retype Stale B", false, serif_len);
    if c {
        file("Retype Stale C", true, b_len);
    }
    let db = FontDb::with_font_dirs(vec![dir]);
    let mut word = glyphs(&db, "W").remove(0);
    let serif = db.face("Source Serif 4", "Regular").unwrap();
    let r = Affine::translate((70.0, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&serif, serif.glyph_for('R'));
    word.extend(r.iter());
    let inter = db.face("Inter", "Regular").unwrap();
    let k = Affine::translate((100.0, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&inter, inter.glyph_for('k'));
    word.extend(k.iter());
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    assert_eq!(groups.len(), 3);
    (db, a, word, groups)
}

/// When a face read before that a split shape needs is found written again as the face that
/// completes the shape loads, and no other face holds its glyph, no face read before is loaded
/// for the shape: Source Serif 4's copy, which holds the R, stays unloaded too.
#[test]
fn faces_read_before_are_not_loaded_for_a_match_a_changed_file_breaks() {
    use std::sync::Arc;
    use vectorcraft_text::test_fonts::named_copy;
    let (db, a, word, groups) = three_glyph_word("retype-installed-stale-unloaded", false);
    // As B loads, Source Sans 3's glyphs are written over A's file.
    super::BEFORE_LOAD.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face: &Arc<vectorcraft_text::FontFace>| {
            if face.family != "Retype Stale B" {
                return;
            }
            let modified = std::fs::metadata(&a).unwrap().modified().unwrap();
            std::fs::write(&a, named_copy(false, ("Retype Stale A", "Regular", "Version 1.000", "RetypeStaleA-Regular")).unwrap()).unwrap();
            std::fs::File::options().write(true).open(&a).unwrap().set_modified(modified + std::time::Duration::from_secs(2)).unwrap();
            assert_ne!(std::fs::metadata(&a).unwrap().modified().unwrap(), modified, "the file's stamp changed");
        }));
    });
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false);
    super::BEFORE_LOAD.with(|hook| *hook.borrow_mut() = None);
    let found = found.unwrap();
    assert_eq!((found.read, found.faces.len()), (3, 0));
    assert!(unloaded(&db, "Retype Stale A"));
    assert!(unloaded(&db, "Retype Stale Serif"), "the face read before is not loaded for the broken match");
}

/// When the file of a face read before that a split shape needs is written again just as it loads,
/// after the faces loaded with it were checked, neither the face that completes the shape nor any
/// face read before is loaded: the match does not hold, and the loaded fonts stay as they were.
#[test]
fn a_companion_written_again_as_it_loads_leaves_no_face_of_the_match_loaded() {
    use std::sync::Arc;
    use vectorcraft_text::test_fonts::named_copy;
    let (db, a, word, groups) = three_glyph_word("retype-installed-stale-at-load", false);
    let before: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    let rewrote = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hook_rewrote = rewrote.clone();
    super::BEFORE_LOAD.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face: &Arc<vectorcraft_text::FontFace>| {
            if face.family != "Retype Stale A" || hook_rewrote.swap(true, std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            let modified = std::fs::metadata(&a).unwrap().modified().unwrap();
            std::fs::write(&a, named_copy(false, ("Retype Stale A", "Regular", "Version 1.000", "RetypeStaleA-Regular")).unwrap()).unwrap();
            std::fs::File::options().write(true).open(&a).unwrap().set_modified(modified + std::time::Duration::from_secs(2)).unwrap();
            assert_ne!(std::fs::metadata(&a).unwrap().modified().unwrap(), modified, "the file's stamp changed");
        }));
    });
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false);
    super::BEFORE_LOAD.with(|hook| *hook.borrow_mut() = None);
    let found = found.unwrap();
    assert!(rewrote.load(std::sync::atomic::Ordering::Relaxed), "A went to load with B");
    assert_eq!((found.read, found.faces.len()), (3, 0));
    for family in ["Retype Stale A", "Retype Stale Serif", "Retype Stale B"] {
        assert!(unloaded(&db, family), "{family} is not loaded");
    }
    assert_eq!(db.loaded_faces().iter().map(|f| f.id()).collect::<Vec<_>>(), before, "the loaded fonts are unchanged");
}

/// When another face of the family, style and version of a face read before that a split shape
/// needs loads after the read, with other glyphs, the shape does not match, and neither the face
/// that would complete it nor the other face read before it is loaded.
#[test]
fn a_companion_loaded_in_place_with_other_glyphs_leaves_no_face_of_the_match_loaded() {
    use std::sync::Arc;
    use vectorcraft_text::test_fonts::named_copy;
    let (db, _, word, groups) = three_glyph_word("retype-installed-shadowed", false);
    let db = Arc::new(db);
    let before: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    // Once the search keeps A's face, Source Sans 3's glyphs load under its names (A has Inter's).
    let shadow = Arc::new(std::sync::Mutex::new(vec![]));
    let (hook_db, hook_shadow, hook_before) = (db.clone(), shadow.clone(), before.clone());
    super::ON_KEEP_PARTIAL.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face: &Arc<vectorcraft_text::FontFace>| {
            let mut ids = hook_shadow.lock().unwrap();
            if face.family == "Retype Stale A" && ids.is_empty() {
                hook_db.add_font(named_copy(false, ("Retype Stale A", "Regular", "Version 1.000", "RetypeStaleA-Regular")).unwrap());
                ids.extend(hook_db.loaded_faces().iter().map(|f| f.id()).filter(|id| !hook_before.contains(id)));
            }
        }));
    });
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false);
    super::ON_KEEP_PARTIAL.with(|hook| *hook.borrow_mut() = None);
    let found = found.unwrap();
    let shadow = shadow.lock().unwrap().clone();
    assert_eq!(shadow.len(), 1, "A's names loaded after A was read");
    assert_eq!(found.faces.len(), 0);
    for family in ["Retype Stale Serif", "Retype Stale B"] {
        assert!(unloaded(&db, family), "{family} is not loaded");
    }
    let after: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).filter(|id| !shadow.contains(id)).collect();
    assert_eq!(after, before, "no other face loaded");
}

/// When a loaded face stands in for the installed face that completes a split shape, the search
/// rejects the match if the original file changes before the batch loads. The companions stay unloaded.
#[test]
fn a_substituted_face_whose_original_file_changes_leaves_its_companions_unloaded() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use vectorcraft_text::test_fonts::named_copy;

    let names = ("Retype Stale B", "Regular", "Version 1.000", "RetypeStaleB-Regular");
    let (db, a, word, groups) = three_glyph_word("retype-installed-substitute-stale", false);
    let db = Arc::new(db);
    let b = a.with_file_name("RetypeStaleB-Regular.ttf");
    let before: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    let substitute = Rc::new(Cell::new(None));
    let (hook_db, hook_substitute) = (db.clone(), substitute.clone());
    super::ON_KEEP_PARTIAL.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face: &Arc<vectorcraft_text::FontFace>| {
            if face.family != "Retype Stale Serif" || hook_substitute.get().is_some() {
                return;
            }
            assert_eq!(hook_db.add_font(named_copy(false, names).unwrap()), 1);
            let added = hook_db.loaded_faces().into_iter().find(|f| f.family == names.0).unwrap();
            hook_substitute.set(Some(added.id()));
        }));
    });
    let rewrote = Rc::new(Cell::new(false));
    let (hook_rewrote, hook_substitute) = (rewrote.clone(), substitute.clone());
    super::BEFORE_LOAD.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face: &Arc<vectorcraft_text::FontFace>| {
            if face.family != names.0 || hook_rewrote.replace(true) {
                return;
            }
            assert_eq!(Some(face.id()), hook_substitute.get(), "the batch uses the loaded copy of B");
            let modified = std::fs::metadata(&b).unwrap().modified().unwrap();
            std::fs::write(&b, named_copy(false, names).unwrap()).unwrap();
            std::fs::File::options().write(true).open(&b).unwrap().set_modified(modified + std::time::Duration::from_secs(2)).unwrap();
            assert_ne!(std::fs::metadata(&b).unwrap().modified().unwrap(), modified, "the file's stamp changed");
        }));
    });
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false);
    super::ON_KEEP_PARTIAL.with(|hook| *hook.borrow_mut() = None);
    super::BEFORE_LOAD.with(|hook| *hook.borrow_mut() = None);
    let found = found.unwrap();
    let substitute = substitute.get().expect("B's copy loaded when the search kept Serif");
    assert!(rewrote.get(), "B's installed file was rewritten when the copy went to load");
    assert_eq!((found.read, found.faces.len()), (3, 0));
    for family in ["Retype Stale A", "Retype Stale Serif"] {
        assert!(unloaded(&db, family), "{family} is not loaded");
    }
    let after: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).filter(|&id| id != substitute).collect();
    assert_eq!(after, before, "no other face loaded");
}

/// When a loaded face stands in for the face that completes a split shape and a companion's file
/// is written again as the batch loads, the loaded face is not kept for a later face to complete
/// the shape with, and no face of the match is loaded.
#[test]
fn a_substitute_is_discarded_when_a_stale_companion_breaks_its_match() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use vectorcraft_text::test_fonts::named_copy;

    let names = ("Retype Stale B", "Regular", "Version 1.000", "RetypeStaleB-Regular");
    let (db, a, word, groups) = three_glyph_word("retype-installed-substitute-stale-companion", true);
    let db = Arc::new(db);
    let substitute = Rc::new(Cell::new(None));
    let kept_b = Rc::new(Cell::new(false));
    let (hook_db, hook_substitute, hook_kept_b) = (db.clone(), substitute.clone(), kept_b.clone());
    super::KEPT_PARTIAL.with(|n| n.set(0));
    super::ON_KEEP_PARTIAL.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face: &Arc<vectorcraft_text::FontFace>| {
            if face.family == names.0 {
                hook_kept_b.set(true);
            }
            if face.family == "Retype Stale Serif" && hook_substitute.get().is_none() {
                assert_eq!(hook_db.add_font(named_copy(false, names).unwrap()), 1);
                let added = hook_db.loaded_faces().into_iter().find(|f| f.family == names.0).unwrap();
                hook_substitute.set(Some(added.id()));
            }
        }));
    });
    let rewrote = Rc::new(Cell::new(false));
    let (hook_rewrote, hook_substitute) = (rewrote.clone(), substitute.clone());
    super::BEFORE_LOAD.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face: &Arc<vectorcraft_text::FontFace>| {
            if face.family != names.0 || hook_rewrote.replace(true) {
                return;
            }
            assert_eq!(Some(face.id()), hook_substitute.get(), "the batch uses the loaded copy of B");
            let modified = std::fs::metadata(&a).unwrap().modified().unwrap();
            std::fs::write(&a, named_copy(false, ("Retype Stale A", "Regular", "Version 1.000", "RetypeStaleA-Regular")).unwrap()).unwrap();
            std::fs::File::options().write(true).open(&a).unwrap().set_modified(modified + std::time::Duration::from_secs(2)).unwrap();
            assert_ne!(std::fs::metadata(&a).unwrap().modified().unwrap(), modified, "the file's stamp changed");
        }));
    });
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false);
    super::ON_KEEP_PARTIAL.with(|hook| *hook.borrow_mut() = None);
    super::BEFORE_LOAD.with(|hook| *hook.borrow_mut() = None);
    let found = found.unwrap();
    assert!(rewrote.get(), "A's file changed when the copy of B went to load");
    assert!(!kept_b.get(), "the search must discard the copy of B after the batch fails");
    assert_eq!(super::KEPT_PARTIAL.with(Cell::get), 3, "the search keeps A, Serif, and C as partial matches");
    assert_eq!((found.read, found.faces.len()), (4, 0));
    for family in ["Retype Stale A", "Retype Stale Serif", "Retype Stale C"] {
        assert!(unloaded(&db, family), "{family} is not loaded");
    }
}

/// Writes the font `data` to `path`, with zeros after it to make the file longer than `after`
/// bytes, so the search reads it after a file of that length. Returns the path and the length.
fn padded_font(path: PathBuf, mut data: Vec<u8>, after: usize) -> (PathBuf, usize) {
    data.resize(data.len().max(after + 1), 0);
    std::fs::write(&path, &data).unwrap();
    (path, data.len())
}

/// When two faces read before both hold the glyph a split shape needs and the file of the one
/// chosen is written again before it loads, the other completes the shape in the same pass.
#[test]
fn a_split_shape_uses_another_earlier_companion_when_the_first_goes_stale() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use vectorcraft_text::test_fonts::named_copy;

    let dir = vectorcraft_testkit::temp_dir("retype-installed-retry-companion");
    let mut after = 0;
    for (family, inter) in [("Retry Inter A", true), ("Retry Inter B", true), ("Retry Source", false)] {
        let postscript = family.replace(' ', "");
        let data = named_copy(inter, (family, "Regular", "Version 1.000", &postscript)).unwrap();
        (_, after) = padded_font(dir.join(format!("{postscript}.ttf")), data, after);
    }
    let db = FontDb::with_font_dirs(vec![dir]);
    let mut word = glyphs(&db, "W").remove(0);
    let inter = db.face("Inter", "Regular").unwrap();
    let k = Affine::translate((70.0, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&inter, inter.glyph_for('k'));
    word.extend(k.iter());
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    assert_eq!(groups.len(), 2);

    let stale = Rc::new(RefCell::new(None));
    let hook_stale = stale.clone();
    super::BEFORE_LOAD.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face| {
            if face.family.starts_with("Retry Inter") && hook_stale.borrow().is_none() {
                let file = std::fs::File::options().write(true).open(face.path().unwrap()).unwrap();
                file.set_len(file.metadata().unwrap().len() + 1).unwrap();
                *hook_stale.borrow_mut() = Some(face.family.clone());
            }
        }));
    });
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false);
    super::BEFORE_LOAD.with(|hook| *hook.borrow_mut() = None);
    let found = found.unwrap();
    let stale = stale.borrow();
    let stale = stale.as_deref().unwrap();
    let other = if stale == "Retry Inter A" { "Retry Inter B" } else { "Retry Inter A" };
    assert_eq!(found.read, 3);
    assert_eq!(found.faces.iter().map(|f| f.family.as_str()).collect::<Vec<_>>(), [other, "Retry Source"]);
    assert!(!db.loaded_faces().iter().any(|f| f.family == stale));
}

#[test]
fn an_installed_face_whose_glyphs_match_is_found_and_loaded() {
    let (db, files) = installed("found", &["Retype Copy A"]);
    assert!(unloaded(&db, "Retype Copy A"));
    let shapes = glyphs(&db, "Rx");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let found = search(&db, &refs, false).unwrap();
    assert_eq!((found.read, found.skipped), (1, 0));
    let face = found.faces.first().expect("the installed copy matches");
    assert_eq!((face.family.as_str(), face.style.as_str()), ("Retype Copy A", "Regular"));
    assert_eq!(face.path(), Some(files[0].as_path()));
    // Loaded now, as it was read.
    assert!(db.loaded_faces().iter().any(|f| f.id() == face.id()));
    assert!(!unloaded(&db, "Retype Copy A"));
    assert_eq!(found.json(), json!({"read": 1, "skipped": 0}));
    // A later Retype compares it ahead of the other loaded faces, however many are loaded.
    assert_eq!(super::found(&db).first().map(|f| f.id()), Some(face.id()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let candidates = super::super::candidate_faces(&db, &s.doc().unwrap().doc, &[], None);
    assert_eq!(candidates.first().map(|f| f.id()), Some(face.id()));
    // Only this database's faces.
    assert!(super::found(&FontDb::with_font_dirs(vec![])).is_empty());
}

#[test]
fn a_matching_face_loads_without_the_family_s_other_files() {
    let dir = vectorcraft_testkit::temp_dir("retype-installed-family");
    for style in ["Regular", "Bold"] {
        let data =
            vectorcraft_text::test_fonts::named_copy(false, ("Retype Copy N", style, "Version 1.000", &format!("RetypeCopyN-{style}"))).unwrap();
        std::fs::write(dir.join(format!("RetypeCopyN-{style}.ttf")), data).unwrap();
    }
    let db = FontDb::with_font_dirs(vec![dir]);
    let shapes = glyphs(&db, "Rx");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let found = search(&db, &refs, false).unwrap();
    assert_eq!((found.read, found.faces.len()), (1, 1));
    let style = found.faces[0].style.clone();
    let loaded: Vec<String> = db.loaded_faces().iter().filter(|f| f.family == "Retype Copy N").map(|f| f.style.clone()).collect();
    assert_eq!(loaded, std::slice::from_ref(&style), "only the face that matched is loaded");
    let left: Vec<String> = db.unloaded_installed_faces().into_iter().filter(|f| f.family == "Retype Copy N").map(|f| f.style).collect();
    assert_eq!(left.len(), 1);
    assert_ne!(left[0], style);
}

#[test]
fn a_loaded_face_of_the_same_names_counts_only_for_the_shapes_it_matches() {
    use vectorcraft_text::test_fonts::named_copy;
    let names = ("Retype Twin", "Regular", "Version 1.000", "RetypeTwin-Regular");
    let db = FontDb::with_font_dirs(vec![]);
    // Inter's glyphs, loaded under the names a file of Source Sans 3's glyphs has too.
    db.add_font(named_copy(true, names).unwrap());
    let dir = vectorcraft_testkit::temp_dir("retype-installed-twin");
    let path = dir.join("RetypeTwin-Regular.ttf");
    std::fs::write(&path, named_copy(false, names).unwrap()).unwrap();
    let read = db.read_unloaded_file(&path, u64::MAX).faces.into_iter().next().unwrap();
    let shapes = glyphs(&db, "Rx");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let keys = keys(&shapes);
    let loaded = db.read_face_as_loaded(&read).expect("the file is unchanged since the read");
    assert_ne!(loaded.id(), read.id(), "the face loaded first is kept");
    let fit = |ix: &super::super::RetypeIndex, k: usize| !ix.matches(refs[k]).is_empty();
    let index = || super::super::RetypeIndex::build_unloaded(&db, read.clone(), &keys);
    let (fits, _) = super::still_fit(&db, &read, &loaded, index(), &keys, &[], None, vec![0, 1], &fit);
    assert!(fits.is_empty(), "Inter's R and x are not these");
    let (fits, _) = super::still_fit(&db, &read, &read, index(), &keys, &[], None, vec![0, 1], &fit);
    assert_eq!(fits, [0, 1]);
}

/// The loaded face that stands in for the one read may be of another script. It is not found, even
/// for a shape that both scripts have: § here, which Source Sans 3 draws.
#[test]
fn a_loaded_face_of_another_script_does_not_stand_in_for_the_face_read() {
    use vectorcraft_text::test_fonts::{TWO_SCRIPT_FAMILY, two_script_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(two_script_font().unwrap());
    let read = db.face(TWO_SCRIPT_FAMILY, "Regular").unwrap();
    let loaded = db.face("Source Sans 3", "Regular").unwrap();
    assert!(Script::Japanese.compares(&read) && !Script::Japanese.compares(&loaded));
    let shapes = glyphs(&db, "§");
    let keys = keys(&shapes);
    let fit = |ix: &super::super::RetypeIndex, k: usize| !ix.matches(&shapes[k]).is_empty();
    let fits = |script: Script| {
        let index = super::super::RetypeIndex::build_unloaded(&db, read.clone(), &keys);
        super::still_fit(&db, &read, &loaded, index, &keys, &[], Some(script), vec![0], &fit).0
    };
    assert_eq!(fits(Script::Roman), [0]);
    assert!(fits(Script::Japanese).is_empty(), "a Japanese search does not compare Source Sans 3");
}

#[test]
fn an_installed_face_no_shape_matches_is_read_and_not_loaded() {
    let (db, _) = installed("none", &["Retype Copy B"]);
    let shapes = [kurbo::Circle::new((40.0, 40.0), 20.0).to_path(0.1)];
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let found = search(&db, &refs, false).unwrap();
    assert_eq!((found.read, found.faces.len()), (1, 0));
    assert!(unloaded(&db, "Retype Copy B"), "a face that matches nothing stays unloaded");
    // No shape: no file is read.
    let none = search(&db, &[], false).unwrap();
    assert_eq!((none.read, none.skipped), (0, 0));
}

#[test]
fn plain_shapes_alone_read_no_installed_font() {
    // A hyphen is a bar: many fonts have a glyph of its shape, so it tells no font apart.
    let (db, _) = installed("plain", &["Retype Copy L"]);
    let mut shapes = glyphs(&db, "-");
    shapes.push(kurbo::Rect::new(0.0, 0.0, 80.0, 40.0).to_path(0.1));
    assert!(shapes.iter().all(vectorcraft_text::retype::is_plain));
    let refs: Vec<&BezPath> = shapes.iter().collect();
    for every in [false, true] {
        let found = search(&db, &refs, every).unwrap();
        assert_eq!((found.read, found.skipped, found.faces.len()), (0, 0, 0));
    }
    assert!(unloaded(&db, "Retype Copy L"));
    // Beside a shape that is not plain, the search reads the file for that shape.
    shapes.extend(glyphs(&db, "q"));
    let refs: Vec<&BezPath> = shapes.iter().collect();
    assert_eq!(search(&db, &refs, false).unwrap().faces.len(), 1);
}

#[test]
fn a_shape_without_a_glyph_s_key_does_not_keep_the_search_going() {
    let (db, _) = installed("keyless", &["Retype Copy Keyless A", "Retype Copy Keyless B"]);
    let mut shapes = glyphs(&db, "k");
    // More contours than any glyph's key counts: no face can match it.
    let mut dots = BezPath::new();
    for i in 0..49 {
        dots.extend(kurbo::Circle::new((10.0 * f64::from(i), 300.0), 3.0).path_elements(0.1));
    }
    assert!(shape_key(&dots).is_none() && !vectorcraft_text::retype::is_plain(&dots));
    shapes.push(dots);
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let found = search(&db, &refs, false).unwrap();
    assert_eq!((found.read, found.faces.len()), (1, 1), "the second file is not read");
}

#[test]
fn the_search_stops_once_every_shape_matches_unless_every_face_is_wanted() {
    let (db, _) = installed("every", &["Retype Copy C", "Retype Copy D"]);
    let shapes = glyphs(&db, "ab");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let first = search(&db, &refs, false).unwrap();
    assert_eq!((first.read, first.faces.len()), (1, 1), "the second file is not read");
    let (db, _) = installed("every-all", &["Retype Copy E", "Retype Copy F"]);
    let all = search(&db, &refs, true).unwrap();
    assert_eq!((all.read, all.faces.len()), (2, 2));
    let mut families: Vec<&str> = all.faces.iter().map(|f| f.family.as_str()).collect();
    families.sort_unstable();
    assert_eq!(families, ["Retype Copy E", "Retype Copy F"]);
}

#[test]
fn faces_read_are_kept_for_split_shapes_only() {
    let (db, _) = installed("kept-whole", &["Retype Kept Whole A", "Retype Kept Whole B", "Retype Kept Whole C"]);
    // The k matches in the first file and the circle in none, so every file is read; the later
    // files hold the k's glyph without completing a shape. With every shape whole, none is kept.
    let mut shapes = glyphs(&db, "k");
    shapes.push(kurbo::Circle::new((300.0, 100.0), 7.3).to_path(0.1));
    assert!(shape_key(&shapes[1]).is_some(), "the circle has a key to look glyphs up by");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    super::KEPT_PARTIAL.with(|n| n.set(0));
    let found = search(&db, &refs, false).unwrap();
    assert_eq!((found.read, found.faces.len()), (3, 1));
    assert_eq!(super::KEPT_PARTIAL.with(std::cell::Cell::get), 0, "no face read is kept");
}

#[test]
fn faces_past_the_limits_are_skipped_and_counted() {
    let (db, files) = installed("limits", &["Retype Copy G", "Retype Copy H"]);
    let shapes = glyphs(&db, "k");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let len = files.iter().map(|f| std::fs::metadata(f).unwrap().len()).max().unwrap();
    // Files longer than the limit for one file.
    let open = Limits { file: u64::MAX, read: u64::MAX, glyphs: usize::MAX, letters: 0, faces: usize::MAX, script: None };
    let all = |_: &vectorcraft_text::FontFace| true;
    let small = search_within(&db, &refs, true, Limits { file: len / 2, ..open }, &all).unwrap();
    assert_eq!((small.read, small.skipped, small.faces.len()), (0, 2, 0));
    // Bytes for one file only.
    let one = search_within(&db, &refs, true, Limits { read: len + len / 2, ..open }, &all).unwrap();
    assert_eq!((one.read, one.skipped, one.faces.len()), (1, 1, 1));
    // Glyphs for no face.
    let (db, _) = installed("limits-glyphs", &["Retype Copy I"]);
    let few = search_within(&db, &refs, true, Limits { glyphs: 10, ..open }, &all).unwrap();
    assert_eq!((few.read, few.skipped, few.faces.len()), (0, 1, 0));
    assert!(unloaded(&db, "Retype Copy I"));
    // Faces found up to the cap: the faces after it are not compared, and count as skipped.
    let (db, _) = installed("limits-faces", &["Retype Copy O", "Retype Copy P", "Retype Copy Q"]);
    let capped = search_within(&db, &refs, true, Limits { faces: 1, ..open }, &all).unwrap();
    assert_eq!((capped.read, capped.skipped, capped.faces.len()), (1, 2, 1));
}

#[test]
fn a_file_that_grows_past_the_limits_after_the_listing_is_skipped_and_its_bytes_count() {
    let (db, mut files) = installed("grown", &["Retype Copy Y", "Retype Copy Z"]);
    let shapes = glyphs(&db, "k");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    // The order the search reads them in: smallest first.
    let len = |p: &PathBuf| std::fs::metadata(p).unwrap().len();
    files.sort_by(|a, b| len(a).cmp(&len(b)).then_with(|| a.cmp(b)));
    let (first, second) = (len(&files[0]), len(&files[1]));
    let grown = files[0].clone();
    // The first file grows past the limit for one file as its reading starts, after the listing.
    let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |done, _, _| {
        if done == 0 {
            let mut data = std::fs::read(&grown).unwrap();
            data.resize(data.len() + second as usize + 1, 0);
            std::fs::write(&grown, data).unwrap();
        }
    });
    // Bytes for both files as listed: the grown file's reading takes one more than the limit for
    // one file, which leaves too little for the second.
    let limits = Limits { file: second, read: first + second, glyphs: usize::MAX, letters: 0, faces: usize::MAX, script: None };
    let token = vectorcraft_doc::cancel::CancelToken::new();
    let all = |_: &vectorcraft_text::FontFace| true;
    let found = vectorcraft_doc::cancel::scope(&token, Some(sink), || search_within(&db, &refs, true, limits, &all)).unwrap();
    assert_eq!((found.read, found.skipped, found.faces.len()), (0, 2, 0));
}

#[test]
fn the_glyph_budget_counts_the_glyphs_drawn() {
    let (db, files) = installed("glyph-budget", &["Retype Copy Budget"]);
    let shapes = glyphs(&db, "k");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let face = db.read_unloaded_file(&files[0], u64::MAX).faces.into_iter().next().unwrap();
    let mapped = face.mapped_chars().len();
    let drawn = vectorcraft_text::retype::encoded_glyphs(&face);
    assert!(drawn < mapped, "{drawn} of {mapped}");
    // A budget below the face's characters and at the glyphs drawn: the face is compared.
    let open = Limits { file: u64::MAX, read: u64::MAX, glyphs: drawn, letters: 0, faces: usize::MAX, script: None };
    let found = search_within(&db, &refs, true, open, &|_| true).unwrap();
    assert_eq!((found.read, found.skipped, found.faces.len()), (1, 0, 1));
}

#[test]
fn a_run_away_from_the_list_hands_in_the_loaded_faces_that_match_with_the_installed_ones() {
    let (db, _) = installed("list-run", &["Retype Copy List"]);
    db.add_font(
        vectorcraft_text::test_fonts::named_copy(false, ("Retype Loaded List", "Regular", "Version 1.000", "RetypeLoadedList-Regular")).unwrap(),
    );
    let loaded: Vec<_> = db.loaded_faces().into_iter().filter(|f| f.family == "Retype Loaded List").collect();
    let search = super::RetypeSearch {
        work: None,
        command: "type.retypeFonts",
        doc: 1,
        shapes: whole(glyphs(&db, "Rx")),
        faces: super::Faces::Given(loaded.clone()),
        tolerance: 0.0,
        script: None,
    };
    let found = search.run_in(&db).unwrap();
    let families: Vec<&str> = found.installed.faces.iter().map(|f| f.family.as_str()).collect();
    // The loaded face first, then the installed one, each once.
    assert_eq!(families, ["Retype Loaded List", "Retype Copy List"]);
    assert_eq!((found.installed.read, found.installed.skipped), (1, 0));
}

/// A search reads no file of an installed font whose family name a composite font has, and finds the next font
/// with the same glyphs.
#[test]
fn an_installed_font_that_a_composite_font_hides_is_not_read() {
    let (db, _) = installed("hidden", &["Retype Copy H1", "Retype Copy H2"]);
    let shapes = glyphs(&db, "k");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let _fonts = db.lend_document_composite_fonts(&[CompositeFont::new("retype copy h1", "Inter", "Regular")]);
    let found = search(&db, &refs, false).unwrap();
    let families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
    assert_eq!(families, ["Retype Copy H2"]);
    assert_eq!((found.read, found.skipped), (1, 0));
    assert!(unloaded(&db, "Retype Copy H1"));
}

/// An installed font that is not loaded is named as hidden only when the installed fonts are searched, and it stays
/// unloaded. A loaded one is named in both cases.
#[test]
fn a_hidden_installed_family_is_named_without_loading_its_font() {
    const UNLOADED: &str = "Retype Copy H3";
    const LOADED: &str = "Source Sans 3";
    let (db, _) = installed("hidden-families", &[UNLOADED]);
    let _fonts = db.lend_document_composite_fonts(&[UNLOADED, LOADED].map(|name| CompositeFont::new(name, "Inter", "Regular")));
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let hidden = vectorcraft_doc::cancel::scope(&token, None, || super::hidden_families(&db, true));
    assert!(matches!(hidden, Err(crate::EngineError::Cancelled)));
    assert!(unloaded(&db, UNLOADED));
    for (search_installed, families) in [(false, vec![LOADED]), (true, vec![UNLOADED, LOADED])] {
        let hidden = super::hidden_families(&db, search_installed).unwrap();
        assert_eq!(hidden.iter().map(String::as_str).collect::<Vec<_>>(), families, "installed: {search_installed}");
    }
    assert!(unloaded(&db, UNLOADED));
}

/// A run away from the command leaves out the loaded and the installed fonts that the composite fonts of its own
/// document hide. The composite fonts that the database holds, those of the documents in front, hide none.
#[test]
fn a_run_away_from_the_command_uses_the_composite_fonts_of_its_document() {
    let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
    *d.composite_fonts = ["Source Sans 3", "Retype Copy D1"].map(|name| CompositeFont::new(name, "Inter", "Regular")).to_vec();
    let doc = Arc::new(d);
    for (tag, command, fonts) in [("hidden-run", "type.retype", Some(vec![])), ("hidden-list-run", "type.retypeFonts", None)] {
        let (db, _) = installed(tag, &["Retype Copy D1", "Retype Copy D2"]);
        // The bundled Source Sans 3 is loaded, and has the same glyphs as the copies.
        let shapes = whole(glyphs(&db, "Rx"));
        assert!(db.set_composite_font(&CompositeFont::new("Retype Copy D2", "Inter", "Regular")));
        let faces = super::Faces::Of { doc: doc.clone(), fonts };
        let search = super::RetypeSearch { work: None, command, doc: 1, shapes, faces, tolerance: 0.0, script: None };
        let found = search.run_in(&db).unwrap();
        let families: Vec<&str> = found.installed.faces.iter().map(|f| f.family.as_str()).collect();
        assert_eq!(families, ["Retype Copy D2"], "{command}");
    }
}

#[test]
fn faces_a_list_turns_down_are_loaded_and_take_no_place() {
    let (db, _) = installed("listed", &["Retype Copy R", "Retype Copy S", "Retype Copy T"]);
    let shapes = glyphs(&db, "k");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    // Two places, and the first face found is turned down: the next two are listed.
    let found = super::search_listed(&db, &refs, &[], 2, None, &|f| f.family != "Retype Copy R").unwrap();
    let mut families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
    families.sort_unstable();
    assert_eq!(families, ["Retype Copy S", "Retype Copy T"]);
    assert_eq!((found.read, found.skipped), (3, 0));
    assert!(!unloaded(&db, "Retype Copy R"), "the face turned down was loaded");
    // Only the faces listed are compared ahead of the other loaded faces later.
    let ahead: Vec<String> = super::found(&db).iter().map(|f| f.family.clone()).collect();
    assert!(ahead.iter().any(|f| f == "Retype Copy S") && !ahead.iter().any(|f| f == "Retype Copy R"), "{ahead:?}");
}

#[test]
fn a_script_limits_the_installed_fonts_read_and_the_characters_compared() {
    use vectorcraft_text::test_fonts::{TWO_SCRIPT_FAMILY, two_script_font};
    // Each case reads fonts of its own: a Latin one, and one made for Japanese with a Latin A drawn
    // as one and 日 drawn as a V.
    let run = |tag: &str, script: Option<Script>, text: &str| {
        let latin = format!("Retype Script {tag}");
        let (_, files) = installed(&format!("script-{tag}"), &[&latin]);
        let dir = files[0].parent().unwrap().to_path_buf();
        std::fs::write(dir.join("two-script.ttf"), two_script_font().unwrap()).unwrap();
        let db = FontDb::with_font_dirs(vec![dir]);
        let shapes = glyphs(&db, text);
        let refs: Vec<&BezPath> = shapes.iter().collect();
        let found = super::search_listed(&db, &refs, &[], 96, script, &|_| true).unwrap();
        let mut families: Vec<String> = found.faces.iter().map(|f| f.family.clone()).collect();
        families.sort_unstable();
        (families, found.read, found.skipped, latin)
    };
    let (families, read, skipped, latin) = run("all", None, "V");
    assert_eq!((families, read, skipped), (vec![latin, TWO_SCRIPT_FAMILY.to_string()], 2, 0));
    // The Latin font is not read for Japanese, and is not counted as skipped.
    let (families, read, skipped, _) = run("japanese", Some(Script::Japanese), "V");
    assert_eq!((families, read, skipped), (vec![TWO_SCRIPT_FAMILY.to_string()], 1, 0));
    let (families, read, skipped, _) = run("japanese-a", Some(Script::Japanese), "A");
    assert_eq!((families, read, skipped), (vec![], 1, 0), "its A is a Latin letter");
    // Both have Latin letters; the V of the Japanese one is not one of them.
    let (families, read, skipped, latin) = run("roman", Some(Script::Roman), "V");
    assert_eq!((families, read, skipped), (vec![latin], 2, 0));
    let (families, read, skipped, latin) = run("roman-a", Some(Script::Roman), "A");
    assert_eq!((families, read, skipped), (vec![latin, TWO_SCRIPT_FAMILY.to_string()], 2, 0));
}

/// A family whose installed Regular has a Japanese name, and whose Bold, a Latin face without one,
/// is loaded: a Japanese search still reads the Regular.
#[test]
fn a_loaded_latin_face_does_not_keep_a_japanese_one_of_its_family_out() {
    use vectorcraft_text::test_fonts::{localized_font, named_copy};
    const FAMILY: &str = "Retype Half Loaded";
    let dir = vectorcraft_testkit::temp_dir("retype-installed-half-loaded");
    let regular = localized_font(FAMILY, "半分ゴシック", "Regular", "RetypeHalfLoaded-Regular").unwrap();
    std::fs::write(dir.join("RetypeHalfLoaded-Regular.ttf"), regular).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    let bold = named_copy(false, (FAMILY, "Bold", "Version 1.000", "RetypeHalfLoaded-Bold")).unwrap();
    assert!(db.add_font(bold) > 0);
    assert!(!db.loaded_faces().iter().any(|f| f.family == FAMILY && Script::Japanese.compares(f)));
    // Both scripts have §.
    let shapes = glyphs(&db, "§");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let found = super::search_listed(&db, &refs, &[], 96, Some(Script::Japanese), &|_| true).unwrap();
    let faces: Vec<(&str, &str)> = found.faces.iter().map(|f| (f.family.as_str(), f.style.as_str())).collect();
    assert_eq!((faces, found.read, found.skipped), (vec![(FAMILY, "Regular")], 1, 0));
}

#[test]
fn a_cancel_stops_the_search_between_files() {
    let (db, _) = installed("cancel-between", &["Retype Copy U", "Retype Copy V", "Retype Copy W"]);
    let shapes = glyphs(&db, "k");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let token = vectorcraft_doc::cancel::CancelToken::new();
    let stop = token.clone();
    // The cancel comes as the second file starts: it is read, the third is not.
    let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |done, _, _| {
        if done == 1 {
            stop.cancel();
        }
    });
    let r = vectorcraft_doc::cancel::scope(&token, Some(sink), || search(&db, &refs, true));
    assert!(matches!(r, Err(crate::EngineError::Cancelled)));
    let left = ["Retype Copy U", "Retype Copy V", "Retype Copy W"].iter().filter(|f| unloaded(&db, f)).count();
    assert_eq!(left, 1, "two files were read and loaded, the third was not");
}

#[test]
fn a_run_away_from_the_command_loads_the_faces_it_finds() {
    let (db, _) = installed("run", &["Retype Copy X"]);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let ids: Vec<u64> =
        glyphs(&db, "Wk").iter().map(|p| s.execute("path.create", &json!({"d": p.to_svg()})).unwrap()["id"].as_u64().unwrap()).collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    // Off: a run too, which reads no installed file.
    for cmd in ["type.retype", "type.retypeFonts"] {
        let run = super::RetypeRun::prepare(&s, cmd, &json!({"installed": false})).unwrap().expect("a run for shapes that are not plain");
        assert!(!run.searches_installed(), "{cmd}");
        assert_eq!(run.run_in(&db).unwrap().json(), json!({"read": 0, "skipped": 0}), "{cmd}");
        assert!(unloaded(&db, "Retype Copy X"), "{cmd}");
    }
    // The command's params are checked as it checks them.
    assert!(super::RetypeRun::prepare(&s, "type.retypeFonts", &json!({"count": 0})).is_err());
    assert!(super::RetypeRun::prepare(&s, "type.retype", &json!({"fonts": 1})).is_err());
    assert!(super::RetypeRun::prepare(&s, "type.text", &json!({})).is_err());
    // An unknown key fails before any search, as the command fails on it.
    for cmd in ["type.retype", "type.retypeFonts"] {
        let e = super::RetypeRun::prepare(&s, cmd, &json!({"typo": true})).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(e.contains("typo"), "{cmd}: {e}");
        assert!(s.execute(cmd, &json!({"typo": true})).is_err());
    }
    // Retype: the loaded Source Sans 3 matches both shapes, so no installed file is read.
    let run = super::RetypeRun::prepare(&s, "type.retype", &json!({})).unwrap().unwrap();
    assert_eq!(run.command(), "type.retype");
    assert_eq!(run.params(), &json!({}));
    assert_eq!(run.run_in(&db).unwrap().json(), json!({"read": 0, "skipped": 0}));
    assert!(unloaded(&db, "Retype Copy X"));
    // The list compares every installed face: the copy is read and loaded.
    let run = super::RetypeRun::prepare(&s, "type.retypeFonts", &json!({"count": 5})).unwrap().unwrap();
    assert_eq!(run.params(), &json!({"count": 5}));
    assert!(run.current(&s));
    let found = run.run_in(&db).unwrap();
    assert_eq!(found.json(), json!({"read": 1, "skipped": 0}));
    // The loaded faces that match are handed in with it, ahead of it.
    let families: Vec<&str> = found.installed.faces.iter().map(|f| f.family.as_str()).collect();
    assert_eq!(families.last(), Some(&"Retype Copy X"), "{families:?}");
    assert_eq!(families.iter().filter(|f| **f == "Retype Copy X").count(), 1, "{families:?}");
    assert!(families.contains(&"Source Sans 3"), "{families:?}");
    assert!(!unloaded(&db, "Retype Copy X"));
    // A change of selection or content: it no longer applies.
    s.execute("select.set", &json!({"ids": [ids[0]]})).unwrap();
    assert!(!run.current(&s));
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    assert!(run.current(&s));
    s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    assert!(!run.current(&s));
}

#[test]
fn united_letters_read_after_a_run_away_from_the_command() {
    let db = FontDb::with_font_dirs(vec![]);
    let ink = super::super::touching::tests::touching("do", 36.0);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = s.execute("path.create", &json!({"d": ink.to_svg()})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    for (cmd, key) in [("type.retypeFonts", "shapes"), ("type.retype", "texts")] {
        let run = super::RetypeRun::prepare(&s, cmd, &json!({})).unwrap().expect("the shape matches no glyph, so the installed fonts are searched");
        run.run_in(&db).unwrap().hand_in(&mut s);
        let r = s.execute(cmd, run.params()).unwrap();
        assert_eq!(r[key], if key == "shapes" { json!(2) } else { json!(["d", "o"]) }, "{cmd}: {r}");
        assert_eq!(r["installed"], json!({"read": 0, "skipped": 0}), "{cmd} takes what the run found: {r}");
    }
}

/// A document with one selected object that shows "do" with its letters overlapping: an outline of one
/// contour, or with `image` that outline as a placed image.
fn joined_letters(image: bool) -> Session {
    let ink = super::super::touching::tests::touching("do", 36.0);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = s.execute("path.create", &json!({"d": ink.to_svg()})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    if image {
        s.execute("object.rasterize", &json!({"ppi": 288, "background": "white", "padding": 4})).unwrap();
    }
    s
}

/// The commands that read letters apart.
const READERS: [&str; 3] = ["type.retype", "type.retypeFonts", "type.retypeScan"];

/// The run of `cmd` with `params` away from the command, without a search of the installed fonts, whose
/// files differ from one computer to the next.
fn run_in_loaded_fonts(s: &Session, cmd: &str, params: &serde_json::Value) -> super::RetypeRun {
    let mut run = super::RetypeRun::prepare(s, cmd, params).unwrap().unwrap();
    std::sync::Arc::get_mut(&mut run.search).unwrap().work.as_mut().unwrap().installed = false;
    run
}

/// What `run` gives, and how many times it reads letters that touch, are united or are in another ink on
/// this thread.
fn readings<R>(run: impl FnOnce() -> R) -> (R, usize) {
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = count.clone();
    super::super::ON_READ.with(|hook| *hook.borrow_mut() = Some(Box::new(move || seen.set(seen.get() + 1))));
    let r = run();
    super::super::ON_READ.with(|hook| *hook.borrow_mut() = None);
    (r, count.get())
}

#[test]
fn letters_read_by_a_run_are_not_read_again_by_the_command() {
    // Other threads change no fonts between a run and its command.
    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    for image in [false, true] {
        for cmd in READERS {
            let (mut here, mut away) = (joined_letters(image), joined_letters(image));
            let at_once = json!({"installed": false});
            let (expected, read) = readings(|| here.execute(cmd, &at_once).unwrap());
            assert!(read > 0, "{cmd}, image {image}: without a run the command reads the letters");
            let run = run_in_loaded_fonts(&away, cmd, &at_once);
            let (found, read) = readings(|| run.search().run().unwrap());
            assert!(read > 0, "{cmd}, image {image}: the run reads the letters");
            assert!(found.fonts_current(), "{cmd}, image {image}");
            assert!(run.current(&away), "{cmd}, image {image}: the run changes no document");
            found.hand_in(&mut away);
            let (result, read) = readings(|| away.execute(cmd, run.params()).unwrap());
            assert_eq!(read, 0, "{cmd}, image {image}: the command takes the letters read");
            assert_eq!(result, expected, "{cmd}, image {image}");
            assert!(away.retype_hand_off.is_none(), "{cmd}, image {image}: used once");
            if cmd == "type.retype" {
                let texts: String = result["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
                assert_eq!(texts, "do", "image {image}: {result}");
            } else {
                assert_eq!(result["shapes"], json!(2), "{cmd}, image {image}: {result}");
            }
        }
    }
}

/// The command reuses letters when separate, unselected type reflows. It reads them again
/// when the type is selected or shares a group with the selected letters.
#[test]
fn a_run_applies_after_type_beside_its_letters_was_laid_out_again() {
    use vectorcraft_doc::{NodeId, NodeKind};

    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    for (selected, grouped) in [(false, false), (true, false), (false, true)] {
        let mut s = joined_letters(false);
        let mut ids: Vec<u64> = s.doc().unwrap().selection.objects.iter().map(|id| id.0).collect();
        let text = s.execute("text.create", &json!({"x": 20, "y": 300, "text": "Type"})).unwrap()["id"].as_u64().unwrap();
        if grouped {
            s.execute("select.set", &json!({"ids": [ids[0], text]})).unwrap();
            s.execute("object.group", &json!({})).unwrap();
        }
        if selected {
            ids.push(text);
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        // The type has the bounds of a font that stands in for its own.
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Some(NodeKind::Text(text)) = doc.node_mut(NodeId(text)).map(|node| &mut node.kind) else { panic!("the document has no type") };
        let own = text.cached_bounds.unwrap();
        text.cached_bounds = Some(craft_geom::Rect::new(own.x0, own.y0, own.center().x, own.y1));

        let run = run_in_loaded_fonts(&s, "type.retype", &json!({"installed": false}));
        let found = run.search().run().unwrap();
        let before = s.doc().unwrap().doc.clone();
        before.type_measured.set(u64::MAX);
        s.poll_fonts();
        let st = s.doc().unwrap();
        assert!(st.same_content(&before) && !Arc::ptr_eq(&st.doc, &before), "the type was not measured again");
        if grouped {
            let letter = NodeId(ids[0]);
            assert_eq!(st.selection.objects, [letter]);
            assert!(std::ptr::eq(st.doc.node(letter).unwrap(), before.node(letter).unwrap()));
        }
        let reread = selected || grouped;
        assert_eq!(run.current(&s), !reread, "type selected: {selected}, grouped: {grouped}");
        found.hand_in(&mut s);
        let (result, read) = readings(|| s.execute("type.retype", run.params()).unwrap());
        assert_eq!(read > 0, reread, "read letters {read} times with type selected: {selected}, grouped: {grouped}");
        let texts: String = result["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        assert_eq!(texts, "do", "{result}");
    }
}

/// The letters read from an image are numbered past the document's objects. Once the document gave out ids, as it does when
/// a graph is drawn again in new fonts, the command reads the letters again.
#[test]
fn a_run_does_not_apply_once_the_document_gave_out_an_id() {
    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    let mut s = joined_letters(true);
    let run = run_in_loaded_fonts(&s, "type.retype", &json!({"installed": false}));
    let found = run.search().run().unwrap();
    assert!(run.current(&s));
    s.doc_mut().unwrap().change_unsaved(|doc| {
        Arc::make_mut(doc).alloc_id();
    });
    assert!(s.doc().unwrap().same_objects(&run.content, &run.selection), "the image counts as changed");
    assert!(!run.current(&s));
    found.hand_in(&mut s);
    let (_, read) = readings(|| s.execute("type.retype", run.params()).unwrap());
    assert!(read > 0, "the command takes letters whose numbers are those of objects now");
}

#[test]
fn lines_past_the_standard_canvas_limit_join_in_the_worker() {
    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    let text = "First line\nSecond one";
    // Two lines of outlined type, each letter an outline of its own, past the limit of a standard canvas.
    let far_lines = || {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400, "canvas": "infinite"})).unwrap();
        let type_params = json!({"x": 40, "y": 100, "text": text, "size": 24, "font": "Source Sans 3", "style": "Regular"});
        let id = s.execute("text.create", &type_params).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let group = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [group]})).unwrap();
        s.execute("object.move", &json!({"dx": crate::MAX_COORD, "dy": 0})).unwrap();
        s
    };
    let (mut here, mut away) = (far_lines(), far_lines());
    let params = json!({"installed": false});
    let (expected, read) = readings(|| here.execute("type.retype", &params).unwrap());
    assert!(read > 0, "without a run the command looks for letters to read");
    assert_eq!(expected["texts"], json!([text]), "{expected}");
    let run = run_in_loaded_fonts(&away, "type.retype", &params);
    // The limit decides whether these lines join: the standard one keeps them apart.
    let work = run.search.work.as_ref().unwrap();
    let texts_within = |limit: f64| -> Vec<String> {
        let _limit = vectorcraft_doc::canvas::CoordLimit::set(limit);
        let matches = work.matches(FontDb::global(), work.pieces().unwrap(), None, super::Installed::default()).unwrap();
        let super::Matches::Type(retyped) = matches else { panic!("type.retype sets type") };
        retyped.lines.iter().map(|l| l.text.clone()).collect()
    };
    assert_eq!(texts_within(crate::MAX_COORD), ["First line", "Second one"]);
    assert_eq!(texts_within(work.content.coord_limit()), [text]);
    // The run takes the document's limit, and leaves this thread's as it was.
    assert_eq!(crate::coord_limit(), crate::MAX_COORD);
    let found = run.search().run().unwrap();
    assert_eq!(crate::coord_limit(), crate::MAX_COORD);
    assert!(found.fonts_current());
    found.hand_in(&mut away);
    let (result, read) = readings(|| away.execute("type.retype", run.params()).unwrap());
    assert_eq!(read, 0, "the command uses the handed-in matches");
    assert_eq!(result, expected);
}

#[test]
fn a_cancel_while_letters_are_read_hands_nothing_over() {
    for image in [false, true] {
        for cmd in READERS {
            let s = joined_letters(image);
            let (before, undos) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
            let run = run_in_loaded_fonts(&s, cmd, &json!({}));
            let token = vectorcraft_doc::cancel::CancelToken::new();
            let stop = token.clone();
            super::super::ON_READ.with(|hook| *hook.borrow_mut() = Some(Box::new(move || stop.cancel())));
            let r = vectorcraft_doc::cancel::scope(&token, None, || run.search().run());
            super::super::ON_READ.with(|hook| *hook.borrow_mut() = None);
            assert!(token.is_cancelled(), "{cmd}, image {image}: the run reads the letters");
            assert!(matches!(r, Err(crate::EngineError::Cancelled)), "{cmd}, image {image}");
            assert_eq!(s.doc().unwrap().doc, before, "{cmd}, image {image}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undos, "{cmd}, image {image}: no undo step");
        }
    }
}

/// Letters united into one outline take as long to read without the installed fonts, so a run reads
/// them, its cancel leaves the document as it was, and the command takes what the run read.
#[test]
fn united_letters_are_read_by_a_run_with_the_installed_fonts_left_out() {
    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    for cmd in READERS {
        let mut s = joined_letters(false);
        let (before, undos) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let prepared = super::RetypeRun::prepare(&s, cmd, &json!({"installed": false})).unwrap();
        let run = prepared.unwrap_or_else(|| panic!("{cmd}: a run"));
        assert!(!run.searches_installed() && !run.traces_images(), "{cmd}");
        let token = vectorcraft_doc::cancel::CancelToken::new();
        let stop = token.clone();
        super::super::ON_READ.with(|hook| *hook.borrow_mut() = Some(Box::new(move || stop.cancel())));
        let r = vectorcraft_doc::cancel::scope(&token, None, || run.search().run());
        super::super::ON_READ.with(|hook| *hook.borrow_mut() = None);
        assert!(token.is_cancelled(), "{cmd}: the run reads the letters");
        assert!(matches!(r, Err(crate::EngineError::Cancelled)), "{cmd}");
        assert_eq!(s.doc().unwrap().doc, before, "{cmd}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undos, "{cmd}: no undo step");
        let (found, read) = readings(|| run.search().run().unwrap());
        assert!(read > 0, "{cmd}");
        found.hand_in(&mut s);
        let (result, read) = readings(|| s.execute(cmd, run.params()).unwrap());
        assert_eq!(read, 0, "{cmd}: the command takes the letters read");
        let letters = if cmd == "type.retype" { &result["texts"] } else { &result["shapes"] };
        assert_eq!(*letters, if cmd == "type.retype" { json!(["d", "o"]) } else { json!(2) }, "{cmd}: {result}");
    }
}

#[test]
fn letters_read_for_other_content_or_params_are_read_again() {
    // Other threads change no fonts between the two results compared.
    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    let cases = [
        ("content", "type.retype", json!({"installed": false})),
        ("tolerance", "type.retype", json!({"installed": false, "tolerance": 0.02})),
        ("fonts", "type.retype", json!({"installed": false, "fonts": ["Source Sans 3"]})),
        ("content", "type.retypeFonts", json!({"installed": false})),
        ("script", "type.retypeFonts", json!({"installed": false, "script": "roman"})),
        ("area", "type.retypeScan", json!({"installed": false, "area": [-50, -50, 150, 50]})),
    ];
    for (change, cmd, params) in cases {
        let (mut fresh, mut handed) = (joined_letters(false), joined_letters(false));
        let run = run_in_loaded_fonts(&handed, cmd, &json!({}));
        run.search().run().unwrap().hand_in(&mut handed);
        if change == "content" {
            for s in [&mut fresh, &mut handed] {
                s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            }
            assert!(!run.current(&handed), "{cmd}: the app does not run the command");
        }
        let (result, read) = readings(|| handed.execute(cmd, &params).unwrap());
        assert!(read > 0, "{cmd}, another {change}");
        assert_eq!(result, fresh.execute(cmd, &params).unwrap(), "{cmd}, another {change}");
        assert!(handed.retype_hand_off.is_none(), "{cmd}, another {change}: taken");
    }
}

#[test]
fn a_run_is_not_current_once_a_font_is_added() {
    let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());
    for cmd in READERS {
        let s = joined_letters(false);
        let run = run_in_loaded_fonts(&s, cmd, &json!({}));
        let found = run.search().run().unwrap();
        assert!(found.fonts_current(), "{cmd}");
        let family = format!("Retype Added {}", cmd.replace('.', " "));
        let postscript = family.replace(' ', "");
        let font = vectorcraft_text::test_fonts::named_copy(true, (&family, "Regular", "Version 1.000", &postscript)).unwrap();
        assert_eq!(FontDb::global().add_font(font), 1, "{family}");
        assert!(!found.fonts_current(), "{cmd}");
    }
}

/// The matching after a scan has its fonts, but the search of the installed fonts before it does not.
#[test]
fn a_run_is_not_current_once_the_installed_fonts_are_scanned_during_it() {
    for cmd in READERS {
        for scan in [false, true] {
            let s = joined_letters(false);
            let db = std::sync::Arc::new(FontDb::with_font_dirs(vec![]));
            // The first scan is done, so the one during the run is another.
            db.catalog().rescan();
            let run = super::RetypeRun::prepare(&s, cmd, &json!({})).unwrap().unwrap();
            // Once, so the shapes matched again have the same fonts as the result.
            let (scanned, fonts) = (std::rc::Rc::new(std::cell::Cell::new(false)), db.clone());
            let seen = scanned.clone();
            super::super::ON_READ.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    if !seen.replace(true) && scan {
                        fonts.catalog().rescan();
                    }
                }));
            });
            let found = run.search().run_in(&db);
            super::super::ON_READ.with(|hook| *hook.borrow_mut() = None);
            assert!(scanned.get(), "{cmd}: the run reads the letters");
            assert_eq!(found.unwrap().fonts_current_in(&db), !scan, "{cmd}, scanned: {scan}");
        }
    }
}

/// A contour with more elements than a glyph may have has no glyph's key, and can be letters united
/// into one contour.
#[test]
fn an_outline_too_long_to_be_a_glyph_is_read_away_from_the_command() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let mut comb = BezPath::new();
    comb.move_to((0.0, 50.0));
    for k in 0..=vectorcraft_text::retype::MAX_ELEMENTS {
        comb.line_to((k as f64 * 0.5, if k % 2 == 0 { 0.0 } else { 20.0 }));
    }
    comb.close_path();
    assert_eq!(shape_key(&comb), None, "no glyph has as many elements");
    let id = s.execute("path.create", &json!({"d": comb.to_svg()})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    for cmd in READERS {
        assert!(super::RetypeRun::prepare(&s, cmd, &json!({})).unwrap().is_some(), "{cmd}");
    }
}

#[test]
fn what_a_search_found_is_handed_to_the_next_command_in_its_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let uid = s.doc().unwrap().uid;
    let handed_for = |command, doc| {
        let installed = super::Installed { read: 7, skipped: 3, ..Default::default() };
        super::RetypeFound { read: None, command, doc, script: None, installed }
    };
    let handed = |doc| handed_for("type.retypeFonts", doc);
    // Taken instead of a search of the installed fonts, also with installed false.
    handed(uid).hand_in(&mut s);
    let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!(r["installed"], json!({"read": 7, "skipped": 3}), "{r}");
    // Used once.
    let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!(r["installed"], json!({"read": 0, "skipped": 0}), "{r}");
    // Another document's is dropped.
    handed(uid + 1).hand_in(&mut s);
    let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!(r["installed"], json!({"read": 0, "skipped": 0}), "{r}");
    assert!(s.retype_hand_off.is_none(), "taken");
    // Another command's is dropped: Retype searches only for the letters that no loaded font matches.
    handed_for("type.retype", uid).hand_in(&mut s);
    let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!(r["installed"], json!({"read": 0, "skipped": 0}), "{r}");
    assert!(s.retype_hand_off.is_none(), "taken");
    // Retype takes its own too, whether or not a loaded font matches the rectangle.
    handed_for("type.retype", uid).hand_in(&mut s);
    let _ = s.execute("type.retype", &json!({"installed": false}));
    assert!(s.retype_hand_off.is_none());
}

/// What a search found is not used once the document has a composite font that hides one of the fonts found.
#[test]
fn what_a_search_found_is_not_used_once_the_document_hides_a_font_of_it() {
    let (db, _) = installed("handed-hidden", &["Retype Copy Q"]);
    let face = db.face("Retype Copy Q", "Regular").unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let doc = s.doc().unwrap().uid;
    for hidden in [false, true] {
        if hidden {
            s.edit("Add a composite font", |d, _| {
                d.composite_fonts.push(CompositeFont::new("Retype Copy Q", "Inter", "Regular"));
                Ok(())
            })
            .unwrap();
        }
        let installed = super::Installed { faces: vec![face.clone()], ..Default::default() };
        super::RetypeFound { read: None, command: "type.retypeFonts", doc, script: None, installed }.hand_in(&mut s);
        let used = super::handed(&mut s, "type.retypeFonts", None);
        assert_eq!(used.map(|found| found.faces.len()), (!hidden).then_some(1), "hidden: {hidden}");
    }
}

/// The installed fonts a search for one script reads are not those another one reads, so a command
/// for another script takes the result handed in and does not use it.
#[test]
fn what_a_search_for_another_script_found_is_not_used() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let doc = s.doc().unwrap().uid;
    let scripts = [(None, "all"), (Some(Script::Roman), "roman"), (Some(Script::Japanese), "japanese")];
    for (searched, _) in scripts {
        let hand_in = |s: &mut Session, command| {
            let installed = super::Installed { read: 7, skipped: 3, ..Default::default() };
            super::RetypeFound { read: None, command, doc, script: searched, installed }.hand_in(s);
        };
        for (wanted, name) in scripts {
            hand_in(&mut s, "type.retypeFonts");
            let r = s.execute("type.retypeFonts", &json!({"installed": false, "script": name})).unwrap();
            let expected = if searched == wanted { json!({"read": 7, "skipped": 3}) } else { json!({"read": 0, "skipped": 0}) };
            assert_eq!(r["installed"], expected, "{searched:?} handed to {name}");
            assert!(s.retype_hand_off.is_none(), "{searched:?} handed to {name}: taken");
        }
        // type.retype compares every script.
        hand_in(&mut s, "type.retype");
        assert_eq!(super::handed(&mut s, "type.retype", None).is_some(), searched.is_none(), "{searched:?}");
    }
}

#[test]
fn a_canceled_search_stops_before_reading_a_file() {
    let (db, _) = installed("cancel", &["Retype Copy J"]);
    let shapes = glyphs(&db, "z");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let r = vectorcraft_doc::cancel::scope(&token, None, || search(&db, &refs, false));
    assert!(matches!(r, Err(crate::EngineError::Cancelled)));
    assert!(unloaded(&db, "Retype Copy J"), "nothing was loaded");
}

/// Before the first font scan ends, canceled work is given no installed fonts. A search ends as
/// canceled then, and not as one that found nothing.
#[test]
fn a_search_canceled_before_the_font_scan_ends_is_canceled() {
    let shapes = glyphs(&FontDb::with_font_dirs(vec![]), "z");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let (db, _held) = vectorcraft_text::test_fonts::held_scan(vec![vectorcraft_testkit::temp_dir("retype-installed-held")]);
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    vectorcraft_doc::cancel::scope(&token, None, || {
        assert!(matches!(search(&db, &refs, false), Err(crate::EngineError::Cancelled)));
        // The count of the fonts a full list leaves out.
        assert!(matches!(super::unloaded(&db, None), Err(crate::EngineError::Cancelled)));
    });
    assert!(!db.installed_fonts_ready());
}

/// The shapes of `text` set in Source Sans 3 and outlined, as `type.retype` collects them.
fn pieces(text: &str) -> Vec<super::super::Piece> {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id =
        s.execute("text.create", &json!({"x": 40, "y": 100, "text": text, "size": 30, "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let group = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let d = &s.doc().unwrap().doc;
    let node = d.node(vectorcraft_doc::NodeId(group)).unwrap();
    let (mut barrier, mut truncated, mut pieces) = (true, false, vec![]);
    super::super::collect(node, None, 0, &mut barrier, &mut truncated, &mut pieces);
    pieces
}

#[test]
fn retype_fills_the_shapes_no_loaded_font_matches_from_the_installed_fonts() {
    let (db, _) = installed("retype", &["Retype Copy K"]);
    let pieces = pieces("Wk-");
    assert_eq!(pieces.len(), 3);
    let groups = vec![vec![]; pieces.len()];
    // The first shape is taken as matched already: the others are looked for.
    let keep = super::super::RetypeIndex::build(&db, db.face("Source Sans 3", "Regular"), &keys(&[pieces[0].path.clone()]));
    let (found, _) = super::super::match_pieces(&pieces, &groups, &[&keep], 0.0, 0.0, None, false);
    assert!(!found[0].is_empty() && found[1].is_empty() && found[2].is_empty());
    let left = super::super::left_shapes(&pieces, &groups, &found);
    assert_eq!(left.len(), 2);
    let installed = super::search_for(&db, &left, 0.0, false).unwrap();
    assert_eq!(installed.read, 1);
    // The faces found join the index, and every shape is matched again.
    let all_keys = keys(&pieces.iter().map(|pc| pc.path.clone()).collect::<Vec<_>>());
    let extra = super::super::RetypeIndex::build(&db, installed.faces.iter().cloned(), &all_keys);
    let (found, _) = super::super::match_pieces(&pieces, &groups, &[&keep, &extra], 0.0, 0.0, None, false);
    let whole = |k: usize| found[k].first().expect("one part").clone();
    assert_eq!(whole(0).first().map(|m| m.face.family.as_str()), Some("Source Sans 3"), "a matched shape keeps its match");
    // and gets the face found too, so its line can be set in the face the others match.
    assert!(whole(0).iter().any(|m| m.face.family == "Retype Copy K" && m.ch == 'W'), "the W also matches the face found");
    let k = whole(1);
    let m = k.first().expect("the installed copy matches the k");
    assert_eq!((m.face.family.as_str(), m.ch), ("Retype Copy K", 'k'));
    assert!(db.loaded_faces().iter().any(|f| f.id() == m.face.id()), "the match is in a loaded face");
    // The hyphen, a plain shape, matches the font the k found.
    let hyphen = whole(2);
    let m = hyphen.first().expect("the installed copy matches the hyphen");
    assert_eq!((m.face.family.as_str(), m.ch), ("Retype Copy K", '-'));
}

/// `path` flattened into lines `tol` from its curves, each contour started at its second point
/// and run backwards: an outline built nothing like the font's.
fn simplified(path: &BezPath, tol: f64) -> BezPath {
    let mut contours: Vec<Vec<kurbo::Point>> = vec![];
    kurbo::flatten(path.iter(), tol, |el| match el {
        kurbo::PathEl::MoveTo(q) => contours.push(vec![q]),
        kurbo::PathEl::LineTo(q) => contours.last_mut().unwrap().push(q),
        _ => {}
    });
    let mut out = BezPath::new();
    for mut c in contours {
        if c.len() > 1 && c.first() == c.last() {
            c.pop();
        }
        c.rotate_left(1);
        c.reverse();
        out.move_to(c[0]);
        for q in &c[1..] {
            out.line_to(*q);
        }
        out.close_path();
    }
    out
}

#[test]
fn an_installed_face_is_found_through_the_glyphs_of_a_split_shape_and_through_near_matches() {
    // A word outlined as one compound path: the whole shape is no glyph, and its glyphs are.
    let (db, _) = installed("split", &["Retype Copy Split"]);
    let mut word = BezPath::new();
    for g in glyphs(&db, "Wk") {
        word.extend(g.iter());
    }
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    assert_eq!(groups.len(), 2);
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false).unwrap();
    assert_eq!(found.read, 1);
    let families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
    assert_eq!(families, ["Retype Copy Split"], "the face the split's glyphs match is found");
    assert!(!unloaded(&db, "Retype Copy Split"));
    // A simplified outline: no installed glyph matches it exactly, and one does within a tolerance.
    let (db, _) = installed("near", &["Retype Copy Near"]);
    let r = simplified(&glyphs(&db, "R")[0], 0.05);
    let shape = [super::Sought::unpainted(&r, &[])];
    let exact = super::search_for(&db, &shape, 0.0, false).unwrap();
    assert_eq!((exact.read, exact.faces.len()), (1, 0));
    assert!(unloaded(&db, "Retype Copy Near"));
    let near = super::search_for(&db, &shape, 0.02, false).unwrap();
    let families: Vec<&str> = near.faces.iter().map(|f| f.family.as_str()).collect();
    assert_eq!(families, ["Retype Copy Near"], "the face the outline nearly matches is found");
    assert!(!unloaded(&db, "Retype Copy Near"));
}

#[test]
fn a_split_shape_whose_glyphs_are_in_different_installed_faces_finds_them_all() {
    // A W of Source Sans 3 and a k of Inter, outlined as one compound path, with a copy of each
    // font installed: neither face holds both glyphs.
    let dir = vectorcraft_testkit::temp_dir("retype-installed-split-two");
    for (inter, family) in [(false, "Retype Mix S"), (true, "Retype Mix I")] {
        let postscript = format!("{}-Regular", family.replace(' ', ""));
        let data = vectorcraft_text::test_fonts::named_copy(inter, (family, "Regular", "Version 1.000", &postscript)).unwrap();
        std::fs::write(dir.join(format!("{postscript}.ttf")), data).unwrap();
    }
    let db = FontDb::with_font_dirs(vec![dir]);
    let mut word = BezPath::new();
    word.extend(glyphs(&db, "W")[0].iter());
    let inter = db.face("Inter", "Regular").unwrap();
    let k = Affine::translate((70.0, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&inter, inter.glyph_for('k'));
    word.extend(k.iter());
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    assert_eq!(groups.len(), 2);
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false).unwrap();
    assert_eq!(found.read, 2);
    let mut families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
    families.sort_unstable();
    assert_eq!(families, ["Retype Mix I", "Retype Mix S"], "the faces of both glyphs are found");
    assert!(!unloaded(&db, "Retype Mix S") && !unloaded(&db, "Retype Mix I"));
}

#[test]
fn a_split_shape_completes_with_the_loaded_faces_it_is_searched_beside() {
    // A W of Source Sans 3 and a k of Inter, outlined as one compound path. Source Sans 3 is the
    // loaded face compared first; the only other face is an installed copy of Inter.
    let dir = vectorcraft_testkit::temp_dir("retype-installed-beside");
    let data = vectorcraft_text::test_fonts::named_copy(true, ("Retype Beside I", "Regular", "Version 1.000", "RetypeBesideI-Regular")).unwrap();
    std::fs::write(dir.join("RetypeBesideI-Regular.ttf"), data).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    let mut word = BezPath::new();
    word.extend(glyphs(&db, "W")[0].iter());
    let inter = db.face("Inter", "Regular").unwrap();
    let k = Affine::translate((70.0, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&inter, inter.glyph_for('k'));
    word.extend(k.iter());
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    assert_eq!(groups.len(), 2);
    let shapes = [super::Sought::unpainted(&word, &groups)];
    let (keys, near) = super::keys_of(&shapes, 0.0);
    let first = super::super::RetypeIndex::build_near(&db, db.face("Source Sans 3", "Regular"), &keys, &near);
    let found = super::search_beside(&db, &shapes, &[&first], 0.0, false).unwrap();
    let families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
    assert_eq!(families, ["Source Sans 3", "Retype Beside I"], "the installed face completes the loaded face's glyphs");
}

#[test]
fn one_loaded_face_per_glyph_completes_a_split_shape_however_many_hold_it() {
    // A W of Source Sans 3 and a k of Inter in one compound path. More loaded copies of Source
    // Sans 3 than a search finds faces hold the W; an installed copy of Inter holds the k.
    let n = vectorcraft_text::retype::MAX_FACES + 4;
    let dir = vectorcraft_testkit::temp_dir("retype-installed-many");
    let data = vectorcraft_text::test_fonts::named_copy(true, ("Retype Many I", "Regular", "Version 1.000", "RetypeManyI-Regular")).unwrap();
    std::fs::write(dir.join("RetypeManyI-Regular.ttf"), data).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    for i in 0..n {
        let family = format!("Retype Many {i}");
        db.add_font(
            vectorcraft_text::test_fonts::named_copy(false, (&family, "Regular", "Version 1.000", &format!("RetypeMany{i}-Regular"))).unwrap(),
        );
    }
    let mut word = BezPath::new();
    word.extend(glyphs(&db, "W")[0].iter());
    let inter = db.face("Inter", "Regular").unwrap();
    let k = Affine::translate((70.0, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&inter, inter.glyph_for('k'));
    word.extend(k.iter());
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    let shapes = [super::Sought::unpainted(&word, &groups)];
    let (keys, near) = super::keys_of(&shapes, 0.0);
    let copies: Vec<_> = db.loaded_faces().into_iter().filter(|f| f.family.starts_with("Retype Many ")).collect();
    assert_eq!(copies.len(), n);
    let indexes: Vec<super::super::RetypeIndex> = copies
        .chunks(vectorcraft_text::retype::MAX_FACES)
        .map(|g| super::super::RetypeIndex::build_near(&db, g.iter().cloned(), &keys, &near))
        .collect();
    let beside: Vec<&super::super::RetypeIndex> = indexes.iter().collect();
    let found = super::search_beside(&db, &shapes, &beside, 0.0, false).unwrap();
    let families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
    assert_eq!(families.len(), 2, "{families:?}");
    assert_eq!(families.last(), Some(&"Retype Many I"));
}

#[test]
fn a_split_shape_completes_with_loaded_faces_past_the_first_and_installed_ones() {
    // A W of Source Sans 3 and a k of Inter in one compound path. Past the faces compared first
    // (the bundled ones), a loaded copy of Inter holds the k and an installed copy of Source Sans 3
    // the W.
    let dir = vectorcraft_testkit::temp_dir("retype-installed-kept");
    let data = vectorcraft_text::test_fonts::named_copy(false, ("Retype Kept S", "Regular", "Version 1.000", "RetypeKeptS-Regular")).unwrap();
    std::fs::write(dir.join("RetypeKeptS-Regular.ttf"), data).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    let compared: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    db.add_font(vectorcraft_text::test_fonts::named_copy(true, ("Retype Kept I", "Regular", "Version 1.000", "RetypeKeptI-Regular")).unwrap());
    let mut word = BezPath::new();
    word.extend(glyphs(&db, "W")[0].iter());
    let inter = db.face("Inter", "Regular").unwrap();
    let k = Affine::translate((70.0, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&inter, inter.glyph_for('k'));
    word.extend(k.iter());
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    assert_eq!(groups.len(), 2);
    let shapes = [super::Sought::unpainted(&word, &groups)];
    let (rest, done, kept, _) = super::loaded_rest_for(&db, &shapes, &[], 0.0, &compared).unwrap();
    assert!(rest.is_empty() && done == [false]);
    assert_eq!(kept.len(), 1, "the group with the k is kept for the installed fonts");
    let beside: Vec<&super::super::RetypeIndex> = kept.iter().collect();
    let found = super::search_beside(&db, &shapes, &beside, 0.0, false).unwrap();
    let families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
    assert_eq!(families, ["Retype Kept I", "Retype Kept S"], "the loaded copy's k and the installed copy's W");
}

#[test]
fn an_installed_face_whose_glyphs_paint_otherwise_than_the_shape_is_not_found() {
    // Two o's moved onto each other in one compound path filled by the even-odd rule: the overlap
    // is unpainted, and two glyphs set side by side would paint it.
    let paths = |db: &FontDb| {
        let face = db.face("Source Sans 3", "Regular").unwrap();
        let o = Affine::scale(0.03) * db.outline_uncached(&face, face.glyph_for('o'));
        let mut word = BezPath::new();
        for x in [40.0, 49.0] {
            word.extend((Affine::translate((x, 100.0)) * o.clone()).iter());
        }
        word
    };
    let (db, _) = installed("paint", &["Retype Copy Paint"]);
    let word = paths(&db);
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    assert_eq!(groups.len(), 2);
    let even_odd = super::Sought { path: &word, groups: &groups, fill: Some(false), once: true, stroked: false };
    let found = super::search_for(&db, &[even_odd], 0.0, false).unwrap();
    assert_eq!((found.read, found.faces.len()), (1, 0), "the o's paint the overlap");
    assert!(unloaded(&db, "Retype Copy Paint"));
    // Without a fill to compare, the same glyphs are found.
    let (db, _) = installed("paint-none", &["Retype Copy Unpainted"]);
    let word = paths(&db);
    let found = super::search_for(&db, &[super::Sought::unpainted(&word, &groups)], 0.0, false).unwrap();
    assert_eq!(found.faces.len(), 1);
}

#[test]
fn retype_reads_no_installed_font_for_plain_shapes_alone() {
    let (db, _) = installed("retype-plain", &["Retype Copy M"]);
    let pieces = pieces("W-");
    let groups = vec![vec![]; pieces.len()];
    let keep = super::super::RetypeIndex::build(&db, db.face("Source Sans 3", "Regular"), &keys(&[pieces[0].path.clone()]));
    let (found, _) = super::super::match_pieces(&pieces, &groups, &[&keep], 0.0, 0.0, None, false);
    let left = super::super::left_shapes(&pieces, &groups, &found);
    assert_eq!(left.len(), 1, "the hyphen is left");
    let installed = super::search_for(&db, &left, 0.0, false).unwrap();
    assert_eq!((installed.read, installed.faces.len()), (0, 0));
    assert!(unloaded(&db, "Retype Copy M"));
}

/// A database with no installed fonts and `n` copies of the bundled Source Sans 3 Regular loaded,
/// named `{tag} 0` to `{tag} n-1`, after `inter` copies of Inter named `{tag} Inter 0` and on.
fn loaded_copies(tag: &str, inter: usize, n: usize) -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    let copies = (0..inter).map(|i| (true, format!("{tag} Inter {i}"))).chain((0..n).map(|i| (false, format!("{tag} {i}"))));
    for (inter, family) in copies {
        let postscript = format!("{}-Regular", family.replace(' ', ""));
        db.add_font(vectorcraft_text::test_fonts::named_copy(inter, (&family, "Regular", "Version 1.000", &postscript)).unwrap());
    }
    db
}

#[test]
fn loaded_faces_past_the_ones_compared_first_are_compared_too() {
    let n = vectorcraft_text::retype::MAX_FACES + 4;
    let db = loaded_copies("Retype Rest", 0, n);
    let shapes = glyphs(&db, "Rx");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    // Every loaded face that matches, more than one index takes.
    let rest = super::loaded_rest(&db, &refs, &[]).unwrap();
    for i in 0..n {
        assert!(rest.iter().any(|f| f.family == format!("Retype Rest {i}")), "copy {i} of {}", rest.len());
    }
    // The faces compared already are left out.
    let last = format!("Retype Rest {}", n - 1);
    let compared: Vec<u32> = db.loaded_faces().iter().filter(|f| f.family != last).map(|f| f.id()).collect();
    let rest = super::loaded_rest(&db, &refs, &compared).unwrap();
    assert_eq!(rest.iter().map(|f| f.family.as_str()).collect::<Vec<_>>(), [last.as_str()]);
    // A plain shape alone compares none.
    let bar = [kurbo::Rect::new(0.0, 0.0, 80.0, 10.0).to_path(0.1)];
    assert!(super::loaded_rest(&db, &[&bar[0]], &[]).unwrap().is_empty());
}

#[test]
fn a_split_shape_completes_with_loaded_faces_past_the_ones_compared_first() {
    // A W of Source Sans 3 and a k of Inter in one compound path. Source Sans 3 and Inter are
    // compared first; past them, a loaded copy of Inter holds the k.
    let db = loaded_copies("Retype Rest Split", 1, 0);
    let mut word = BezPath::new();
    word.extend(glyphs(&db, "W")[0].iter());
    let inter = db.face("Inter", "Regular").unwrap();
    let k = Affine::translate((70.0, 100.0)) * Affine::scale(0.03) * db.outline_uncached(&inter, inter.glyph_for('k'));
    word.extend(k.iter());
    let mut budget = super::super::MAX_SPLIT_TOTAL_CONTOURS;
    let groups = super::super::split_groups(&word, &mut budget);
    assert_eq!(groups.len(), 2);
    let shapes = [super::Sought::unpainted(&word, &groups)];
    let (keys, near) = super::keys_of(&shapes, 0.0);
    let source = db.face("Source Sans 3", "Regular").unwrap();
    let compared = [source.id(), inter.id()];
    let first = super::super::RetypeIndex::build_near(&db, [source], &keys, &near);
    let (rest, done, kept, _) = super::loaded_rest_for(&db, &shapes, &[&first], 0.0, &compared).unwrap();
    assert!(kept.is_empty(), "no split shape is left");
    let families: Vec<&str> = rest.iter().map(|f| f.family.as_str()).collect();
    assert_eq!(families, ["Retype Rest Split Inter 0"], "the copy completes the glyphs of the face compared first");
    assert_eq!(done, [true]);
}

#[test]
fn files_past_the_glyph_budget_are_skipped_without_being_read() {
    let (db, mut files) = installed("budget-spent", &["Retype Copy E1", "Retype Copy E2"]);
    let shapes = glyphs(&db, "k");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    // The order the search reads them in: smallest first.
    let len = |p: &PathBuf| std::fs::metadata(p).unwrap().len();
    files.sort_by(|a, b| len(a).cmp(&len(b)).then_with(|| a.cmp(b)));
    assert_eq!(db.unloaded_installed_faces().len(), 2);
    let face = db.read_unloaded_file(&files[0], u64::MAX).faces.into_iter().next().unwrap();
    let drawn = vectorcraft_text::retype::encoded_glyphs(&face);
    // The second file holds no font after the listing: had it been read, it would give no face
    // to skip.
    std::fs::write(&files[1], vec![0u8; len(&files[1]) as usize]).unwrap();
    let limits = Limits { file: u64::MAX, read: u64::MAX, glyphs: drawn, letters: 0, faces: usize::MAX, script: None };
    let found = search_within(&db, &refs, true, limits, &|_| true).unwrap();
    assert_eq!((found.read, found.skipped, found.faces.len()), (1, 1, 1));
}

#[test]
fn a_run_away_from_the_command_hands_in_the_loaded_faces_past_the_ones_compared_first() {
    let db = loaded_copies("Retype Run Rest", vectorcraft_text::retype::MAX_FACES, 1);
    let shapes = glyphs(&db, "Rx");
    // The Inter copies are compared first: none matches, and the copy loaded after them does.
    let faces: Vec<_> = db.loaded_faces().into_iter().filter(|f| f.family.starts_with("Retype Run Rest Inter")).collect();
    assert_eq!(faces.len(), vectorcraft_text::retype::MAX_FACES);
    let search = super::RetypeSearch {
        work: None,
        command: "type.retype",
        doc: 1,
        shapes: whole(shapes.clone()),
        faces: super::Faces::Given(faces),
        tolerance: 0.0,
        script: None,
    };
    let found = search.run_in(&db).unwrap();
    assert!(found.installed.faces.iter().any(|f| f.family == "Retype Run Rest 0"), "the loaded copy is handed in");
    assert_eq!((found.installed.read, found.installed.skipped), (0, 0), "no installed file is read for it");
    // Every loaded face was compared: the command does not compare them again.
    assert!(db.loaded_faces().iter().all(|f| found.installed.scanned.contains(&f.id())));
    // A face compared first that matches is handed in too, as loading others may move it past
    // the faces the command compares first.
    let copy: Vec<_> = db.loaded_faces().into_iter().filter(|f| f.family == "Retype Run Rest 0").collect();
    let search = super::RetypeSearch {
        work: None,
        command: "type.retype",
        doc: 1,
        shapes: whole(shapes),
        faces: super::Faces::Given(copy),
        tolerance: 0.0,
        script: None,
    };
    let found = search.run_in(&db).unwrap();
    assert_eq!(found.installed.faces.first().map(|f| f.family.as_str()), Some("Retype Run Rest 0"));
}

#[test]
fn a_full_list_counts_skipped_installed_faces_only_when_a_shape_would_start_a_search() {
    let (db, _) = installed("full-list", &["Retype Copy Full"]);
    for i in 0..super::super::fonts::MAX_COUNT {
        let family = format!("Retype Full {i}");
        let postscript = format!("RetypeFull{i}-Regular");
        db.add_font(vectorcraft_text::test_fonts::named_copy(false, (&family, "Regular", "Version 1.000", &postscript)).unwrap());
    }
    let faces: Vec<_> = db.loaded_faces().into_iter().filter(|f| f.family.starts_with("Retype Full ")).collect();
    // A hyphen is plain: it fills the list and would start no search, so nothing is skipped.
    let hyphen = glyphs(&db, "-");
    let refs: Vec<&BezPath> = hyphen.iter().collect();
    let (ranked, found) = super::super::fonts::rank_fonts(&db, faces.clone(), &refs, &[], None, true, None).unwrap();
    assert_eq!(ranked.len(), super::super::fonts::MAX_COUNT);
    assert_eq!((found.read, found.skipped), (0, 0));
    // A shape that is not plain would: the installed face counts as skipped.
    let shapes = glyphs(&db, "-q");
    let refs: Vec<&BezPath> = shapes.iter().collect();
    let (_, found) = super::super::fonts::rank_fonts(&db, faces, &refs, &[], None, true, None).unwrap();
    assert_eq!((found.read, found.skipped), (0, 1));
    // The installed font is not made for Japanese, so a search of that script skips none.
    assert_eq!(super::unloaded(&db, Some(Script::Roman)).unwrap().len(), 1);
    assert_eq!(super::unloaded(&db, Some(Script::Japanese)).unwrap().len(), 0);
    assert!(unloaded(&db, "Retype Copy Full"));
}

#[test]
fn what_is_handed_in_and_not_taken_can_be_dropped() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let doc = s.doc().unwrap().uid;
    super::RetypeFound { read: None, command: "type.retype", doc, script: None, installed: super::Installed::default() }.hand_in(&mut s);
    assert!(s.retype_hand_off.is_some());
    super::RetypeFound::drop_handed(&mut s);
    assert!(s.retype_hand_off.is_none());
}

/// The fixture fills the command's shared piece budget to exercise image/outline paint order.
#[test]
fn image_tracing_limits_the_outlines_searched_in_installed_fonts() {
    use std::sync::Arc;
    use vectorcraft_doc::Node;
    // A sheared R starts a search but matches no loaded face exactly.
    let path = Affine::skew(0.37, 0.0) * glyphs(FontDb::global(), "R").remove(0);
    for keep_last in [false, true] {
        let (db, _) = installed(if keep_last { "surviving-outline" } else { "omitted-outline" }, &["Retype Surviving Outline"]);
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let image =
            s.execute("text.create", &json!({"x": 40, "y": 100, "text": "R", "size": 36, "font": "Source Sans 3"})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [image]})).unwrap();
        s.execute("object.rasterize", &json!({"ppi": 216, "background": "white", "padding": 4})).unwrap();
        s.edit("test", |d, _| {
            let parent = d.layers[0].id;
            // Plain rectangles never start the broad font search. Only the final R can do so.
            let count = super::super::MAX_PIECES - if keep_last { 2 } else { 1 };
            for _ in 0..count {
                let id = d.alloc_id();
                d.insert(
                    Some(parent),
                    usize::MAX,
                    Node::path(id, craft_geom::shapes::rectangle(kurbo::Rect::new(0.0, 0.0, 10.0, 20.0)), Default::default()),
                )
                .unwrap();
            }
            let id = d.alloc_id();
            d.insert(Some(parent), usize::MAX, Node::path(id, craft_geom::PathData::from_bezpath(&path), Default::default())).unwrap();
            Ok(())
        })
        .unwrap();
        s.execute("select.all", &json!({})).unwrap();
        let mut run = super::RetypeRun::prepare(&s, "type.retype", &json!({})).unwrap().unwrap();
        assert!(run.search.shapes.is_empty(), "outline splitting belongs to the tracing worker");
        // Only the disposable installed family is available for outline comparisons.
        Arc::get_mut(&mut run.search).unwrap().faces = super::Faces::Given(vec![]);
        let found = run.run_in(&db).unwrap();
        assert_eq!(found.installed.read > 0, keep_last, "{}", found.json());
        assert!(unloaded(&db, "Retype Surviving Outline"), "an unmatched installed face stays unloaded");
        let Some(super::Matches::Type(retyped)) = found.read.map(|read| read.matches) else { panic!("the run matches the shapes") };
        assert!(retyped.letters_unmatched > 0 || retyped.lines.iter().any(|l| l.image.is_some()), "the image consumed a slot");
    }
}

/// How far the letters of the images below lean back: no bundled font has such glyphs.
const SLANT: f64 = 0.6;

/// A font whose glyphs are those of `text` in the bundled Source Sans 3 Regular, leaning back by
/// `slant`.
fn slanted_font(family: &str, text: &str, slant: f64) -> Vec<u8> {
    let db = FontDb::with_font_dirs(vec![]);
    let face = db.face("Source Sans 3", "Regular").unwrap();
    // The outlines are drawn y down, and the font takes them y up.
    let lean = Affine::FLIP_Y * Affine::skew(slant, 0.0);
    let glyphs: Vec<vectorcraft_text::FileGlyph> = text
        .chars()
        .map(|ch| vectorcraft_text::FileGlyph { ch, outline: lean * db.outline_uncached(&face, face.glyph_for(ch)), advance: 700.0 })
        .collect();
    let info = vectorcraft_text::FileFontInfo {
        family: family.into(),
        style: "Regular".into(),
        postscript: format!("{}-Regular", family.replace(' ', "")),
        ascent: 900.0,
        descent: -200.0,
        fs_type: None,
    };
    vectorcraft_text::build_file_font(&info, &glyphs).unwrap()
}

/// A folder `tag` of installed fonts ([`slanted_font`]), read in the order of `fonts`, with their
/// files.
fn slanted_dir(tag: &str, fonts: &[(&str, &str, f64)]) -> (PathBuf, Vec<PathBuf>) {
    let dir = vectorcraft_testkit::temp_dir(&format!("retype-installed-{tag}"));
    let (mut after, mut files) = (0, vec![]);
    for (family, text, slant) in fonts {
        let path = dir.join(format!("{}.ttf", family.replace(' ', "")));
        let (path, len) = padded_font(path, slanted_font(family, text, *slant), after);
        after = len;
        files.push(path);
    }
    (dir, files)
}

/// A session whose selection is an image that shows `text` in Source Sans 3 Regular, leaning back
/// by [`SLANT`], its letters apart.
fn slanted_image(text: &str) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 900, "height": 600})).unwrap();
    let p = json!({"x": 40, "y": 200, "text": text, "size": 72, "font": "Source Sans 3", "style": "Regular"});
    let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": text.len(), "tracking": 200})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let group = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    s.execute("object.transform", &json!({"matrix": [1, 0, SLANT, 1, 0, 0]})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 216, "background": "white", "padding": 4})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s
}

/// The letters of [`slanted_image`], as Retype traces them.
fn slanted_letters(text: &str) -> Vec<super::super::Piece> {
    let s = slanted_image(text);
    let roots = super::super::selected_roots(&s).unwrap();
    let pieces = super::super::retype_pieces(&s.doc().unwrap().doc, &roots, Some(128)).unwrap().0;
    assert_eq!(pieces.len(), text.chars().count());
    assert_eq!(pieces.iter().filter(|pc| pc.image.is_some()).count(), pieces.len());
    pieces
}

fn paths(pieces: &[super::super::Piece]) -> Vec<&BezPath> {
    pieces.iter().map(|pc| &pc.path).collect()
}

/// The families [`super::search_left`] finds for the traced `letters`, and the faces it read and
/// left out.
fn found_for(db: &FontDb, letters: &[&BezPath]) -> (Vec<String>, usize, usize) {
    let letters = super::Letters::new(letters, super::super::image::DEFAULT_TOLERANCE, false);
    let found = super::search_left(db, &[], letters, &[], 0.0).unwrap();
    (found.faces.iter().map(|f| f.family.clone()).collect(), found.read, found.skipped)
}

#[test]
fn an_image_s_letters_find_the_installed_font_that_matches_the_most_of_them() {
    let pieces = slanted_letters("Type");
    let letters = paths(&pieces);
    // The font read first holds two of the letters, the next one holds one, and the last one all.
    let fonts = [("Retype Slant Ty", "Ty", SLANT), ("Retype Slant T", "T", SLANT), ("Retype Slant Type", "Type", SLANT)];
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-most", &fonts).0]);
    assert_eq!(found_for(&db, &letters), (vec!["Retype Slant Type".to_string()], 3, 0), "every file is read, and one font is loaded");
    assert!(unloaded(&db, "Retype Slant Ty") && unloaded(&db, "Retype Slant T"));
    // Two fonts that share the letters out are both found, and one letter does not find a font.
    let fonts = [("Retype Slant Ty", "Ty", SLANT), ("Retype Slant T", "T", SLANT), ("Retype Slant pe", "pe", SLANT)];
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-shared", &fonts).0]);
    let (mut families, read, skipped) = found_for(&db, &letters);
    families.sort_unstable();
    assert_eq!((families, read, skipped), (vec!["Retype Slant Ty".to_string(), "Retype Slant pe".to_string()], 3, 0));
    assert!(unloaded(&db, "Retype Slant T"));
    // The only letter of an image does.
    let pieces = slanted_letters("T");
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-only", &[("Retype Slant T", "T", SLANT)]).0]);
    let left: Vec<_> = pieces.iter().collect();
    let letters = super::super::letters_to_search(&pieces, &left, super::super::image::DEFAULT_TOLERANCE);
    let found = super::search_left(&db, &[], letters, &[], 0.0).unwrap();
    assert_eq!((found.read, found.skipped, found.faces.len()), (1, 0, 1));
    assert_eq!(found.faces[0].family, "Retype Slant T");
}

#[test]
fn one_keyed_letter_of_a_multi_letter_image_does_not_find_a_font_for_conversion() {
    use vectorcraft_text::retype::{is_plain, near_key};

    let mut pieces = slanted_letters("Ty");
    let mut cluster = BezPath::new();
    for x in 0..9 {
        let left = f64::from(x) * 2.0;
        cluster.extend(kurbo::Rect::new(left, 0.0, left + 1.0, 3.0).to_path(0.0));
    }
    assert!(!is_plain(&cluster) && near_key(&cluster).is_none());
    pieces[1].path = cluster;
    let dir = slanted_dir("letters-one-key", &[("Retype Slant T", "T", SLANT)]).0;
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let left = [&pieces[0], &pieces[1]];
    let letters = super::super::letters_to_search(&pieces, &left, tolerance);
    assert!(letters.is_empty());
    let found = super::search_left(&db, &[], letters, &[], 0.0).unwrap();
    assert_eq!((found.read, found.faces.len()), (0, 0));

    let db = FontDb::with_font_dirs(vec![dir]);
    let letters = paths(&pieces);
    let (ranked, _) = super::super::fonts::rank_fonts(&db, vec![], &[], &letters, None, true, None).unwrap();
    assert_eq!(ranked.len(), 1, "a font list accepts one match");
    assert_eq!(ranked[0].face().family, "Retype Slant T");
}

/// The letters of one contour are compared first: a font with none of them that holds the others is
/// found all the same.
#[test]
fn a_font_with_none_of_an_image_s_first_letters_is_found_for_the_others() {
    let pieces = slanted_letters("Tyfkep");
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-last", &[("Retype Slant ep", "ep", SLANT)]).0]);
    assert_eq!(found_for(&db, &paths(&pieces)), (vec!["Retype Slant ep".to_string()], 1, 0));
}

/// The matching faces wait to load with the bytes of their files: past 256 MiB in all, the ones
/// that match less well are dropped.
#[test]
fn the_files_of_the_fonts_kept_for_an_image_s_letters_are_bounded() {
    let pieces = slanted_letters("Type");
    let fonts = [("Retype Slant Ty", "Ty", SLANT), ("Retype Slant Type", "Type", SLANT), ("Retype Slant p", "p", SLANT)];
    let (dir, files) = slanted_dir("letters-bytes", &fonts);
    let found = |bytes: [u64; 3]| {
        // A search reads only fonts that are not loaded, and each one here loads what it finds.
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let mut letters = super::Letters::new(&paths(&pieces), super::super::image::DEFAULT_TOLERANCE, true);
        letters.allow(u64::MAX);
        for (path, bytes) in files.iter().zip(bytes) {
            let face = db.read_unloaded_file(path, u64::MAX).faces.into_iter().next().unwrap();
            assert!(letters.compare(&db, &face, bytes, None));
        }
        let mut out = super::Installed::default();
        letters.load(&db, &mut out, 96, &|_| true).unwrap();
        out.faces.iter().map(|f| f.family.clone()).collect::<Vec<_>>()
    };
    // The best font takes most of the room, which leaves some for the last one alone.
    assert_eq!(found([100 << 20, 200 << 20, 10 << 20]), ["Retype Slant Type", "Retype Slant p"]);
    // The best font is kept whatever its file holds.
    assert_eq!(found([1, 300 << 20, 1]), ["Retype Slant Type"]);
}

/// A font compared with outlined shapes and with an image's letters has its glyphs drawn for each.
#[test]
fn the_glyph_budget_counts_a_font_compared_with_shapes_and_letters_twice() {
    let pieces = slanted_letters("Type");
    let source = FontDb::with_font_dirs(vec![]);
    // An outline the font holds, and no letter of the image: both comparisons are made.
    let shapes = whole(vec![Affine::skew(SLANT, 0.0) * glyphs(&source, "k").remove(0)]);
    let sought: Vec<super::Sought> = shapes.iter().map(super::Shape::sought).collect();
    let run = |tag: &str, text: &str, glyphs: usize| {
        let db = FontDb::with_font_dirs(vec![slanted_dir(tag, &[("Retype Slant Twice", text, SLANT)]).0]);
        let letters = super::Letters::new(&paths(&pieces), super::super::image::DEFAULT_TOLERANCE, true);
        let limits = Limits { file: u64::MAX, read: u64::MAX, glyphs, letters: u64::MAX, faces: usize::MAX, script: None };
        let how = super::Search { beside: &[], tolerance: 0.0, every: true, limits, listed: &|_| true };
        let found = super::search_sought(&db, &sought, letters, &how).unwrap();
        (found.read, found.skipped, found.faces.len())
    };
    // Four glyphs, those of the letters: found for the letters when there is room to draw them twice.
    assert_eq!(run("letters-glyphs-twice", "Type", 8), (1, 0, 1));
    assert_eq!(run("letters-glyphs-once", "Type", 7), (1, 1, 0), "compared with the outline alone");
    assert_eq!(run("letters-glyphs-none", "Type", 3), (0, 1, 0));
    // With the outline's glyph too, drawing them once finds the font.
    assert_eq!(run("letters-glyphs-outline", "kType", 9), (1, 1, 1));
}

/// Two copies of the same image: each letter's image counts by itself.
#[test]
fn the_only_letter_of_an_image_is_searched_for_beside_another_image() {
    use vectorcraft_doc::NodeId;
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let of = |text: &str, image: u64| {
        let mut pieces = slanted_letters(text);
        pieces.iter_mut().for_each(|pc| pc.image = Some(NodeId(image)));
        pieces
    };
    let mut pieces = of("Type", 1);
    pieces.extend(of("T", 2));
    // Everything in the first image matched a loaded font.
    let left = [&pieces[4]];
    let letters = super::super::letters_to_search(&pieces, &left, tolerance);
    assert!(!letters.is_empty());
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-two-images", &[("Retype Slant T", "T", SLANT)]).0]);
    assert_eq!(super::search_left(&db, &[], letters, &[], 0.0).unwrap().faces.len(), 1);
    // The y and the p of the first are left as well: the T of the second still finds its font alone.
    let left = [&pieces[1], &pieces[2], &pieces[4]];
    let letters = super::super::letters_to_search(&pieces, &left, tolerance);
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-two-left", &[("Retype Slant T", "T", SLANT)]).0]);
    assert_eq!(super::search_left(&db, &[], letters, &[], 0.0).unwrap().faces.len(), 1);
}

#[test]
fn installed_letter_hits_qualify_and_cover_letters_in_their_own_image() {
    use vectorcraft_doc::NodeId;

    let mut pieces = slanted_letters("Ty");
    let second_image = || {
        let mut second = slanted_letters("Te");
        second.iter_mut().for_each(|pc| pc.image = Some(NodeId(2)));
        second
    };
    pieces.iter_mut().for_each(|pc| pc.image = Some(NodeId(1)));
    pieces.extend(second_image());
    let left: Vec<_> = pieces.iter().collect();
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let search = |tag: &str, fonts: &[(&str, &str, f64)]| {
        let db = FontDb::with_font_dirs(vec![slanted_dir(tag, fonts).0]);
        let letters = super::super::letters_to_search(&pieces, &left, tolerance);
        super::search_left(&db, &[], letters, &[], 0.0).unwrap()
    };
    let stray = search("letters-stray", &[("Retype Slant T", "T", SLANT)]);
    assert!(stray.faces.is_empty(), "one T in each image cannot qualify the face");

    let mut pieces = slanted_letters("yp");
    pieces.iter_mut().for_each(|pc| pc.image = Some(NodeId(1)));
    pieces.extend(second_image());
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-cover", &[("Retype Slant yp", "yp", SLANT), ("Retype Slant ypT", "ypT", SLANT)]).0]);
    let left: Vec<_> = pieces.iter().collect();
    let letters = super::super::letters_to_search(&pieces, &left, tolerance);
    let found = super::search_left(&db, &[], letters, &[], 0.0).unwrap();
    assert_eq!(found.faces.len(), 1);
    assert_eq!(found.faces[0].family, "Retype Slant yp", "a stray hit adds no coverage");

    let mut pieces = slanted_letters("TTTTTTTT");
    pieces.iter_mut().for_each(|pc| pc.image = Some(NodeId(1)));
    pieces.extend(second_image());
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-paired", &[("Retype Slant Te", "Te", SLANT)]).0]);
    let left: Vec<_> = pieces.iter().collect();
    let letters = super::super::letters_to_search(&pieces, &left, tolerance);
    let found = super::search_left(&db, &[], letters, &[], 0.0).unwrap();
    assert_eq!(found.faces.len(), 1);
    assert_eq!(found.letter_matches[0].glyphs.iter().filter(|(slot, _)| *slot >= 8).count(), 2);
}

/// A loaded font that holds a letter's shape as a combining mark alone sets no type with it: the
/// letter is looked for in the installed fonts.
#[test]
fn a_letter_a_loaded_font_has_as_a_mark_alone_is_searched_for() {
    let pieces = slanted_letters("T");
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let source = FontDb::with_font_dirs(vec![]);
    let face = source.face("Source Sans 3", "Regular").unwrap();
    let outline = Affine::FLIP_Y * Affine::skew(SLANT, 0.0) * source.outline_uncached(&face, face.glyph_for('T'));
    for (ch, searched) in [('\u{301}', true), ('T', false)] {
        let info = vectorcraft_text::FileFontInfo {
            family: "Retype Slant Mark".into(),
            style: "Regular".into(),
            postscript: "RetypeSlantMark-Regular".into(),
            ascent: 900.0,
            descent: -200.0,
            fs_type: None,
        };
        let glyphs = [vectorcraft_text::FileGlyph { ch, outline: outline.clone(), advance: 700.0 }];
        let db = FontDb::with_font_dirs(vec![]);
        db.add_font(vectorcraft_text::build_file_font(&info, &glyphs).unwrap());
        let loaded: Vec<_> = db.loaded_faces().into_iter().filter(|f| f.family == "Retype Slant Mark").collect();
        assert_eq!(loaded.len(), 1);
        // Compared first, or with the other loaded faces.
        for first in [loaded, vec![]] {
            let compared: Vec<u32> = first.iter().map(|f| f.id()).collect();
            let (faces, letters, _) = super::super::letters_in_loaded(&db, &pieces, &first, tolerance, &compared).unwrap();
            assert_eq!((faces.len(), !letters.is_empty()), (1, searched), "{ch:?}");
        }
    }
}

/// A look-alike font read first does not take the place of the one the letters are closest to.
#[test]
fn an_image_s_letters_find_the_closest_of_the_installed_fonts_that_match() {
    let pieces = slanted_letters("Type");
    let fonts = [("Retype Slant Near", "Type", SLANT + 0.03), ("Retype Slant Exact", "Type", SLANT)];
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-closest", &fonts).0]);
    assert_eq!(found_for(&db, &paths(&pieces)), (vec!["Retype Slant Exact".to_string()], 2, 0));
}

#[test]
fn a_list_of_fonts_ranks_the_installed_fonts_an_image_s_letters_match() {
    use vectorcraft_text::test_fonts::named_copy;
    let pieces = slanted_letters("Type");
    let letters = paths(&pieces);
    let fonts = [("Retype Slant T", "T", SLANT), ("Retype Slant Type", "Type", SLANT)];
    let (dir, _) = slanted_dir("letters-listed", &fonts);
    let upright = named_copy(false, ("Retype Upright", "Regular", "Version 1.000", "RetypeUpright-Regular")).unwrap();
    std::fs::write(dir.join("upright.ttf"), upright).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    // Left out, no file is read.
    let (ranked, found) = super::super::fonts::rank_fonts(&db, vec![], &[], &letters, None, false, None).unwrap();
    assert_eq!((ranked.len(), found.read, found.skipped), (0, 0, 0));
    let (ranked, found) = super::super::fonts::rank_fonts(&db, vec![], &[], &letters, None, true, None).unwrap();
    let ranked: Vec<(&str, usize)> = ranked.iter().map(|r| (r.face().family.as_str(), r.hits().len())).collect();
    assert_eq!(ranked, [("Retype Slant Type", 4), ("Retype Slant T", 1)]);
    assert_eq!((found.read, found.skipped), (3, 0));
    assert!(unloaded(&db, "Retype Upright"), "a font without the letters is read and not loaded");
}

#[test]
fn installed_letter_alternatives_keep_upright_order_and_the_closest_character() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let letter = BezPath::from_svg("M0 0 H48 V8 H28 V80 H20 V8 H0 Z").unwrap();
    let upright = Affine::FLIP_Y * Affine::scale_non_uniform(100.25, 100.0) * letter.clone();
    let turned = Affine::FLIP_Y * Affine::scale(-100.0) * letter.clone();
    let mut glyphs: Vec<_> = ('A'..='H').map(|ch| FileGlyph { ch, outline: upright.clone(), advance: 700.0 }).collect();
    glyphs.push(FileGlyph { ch: 'Z', outline: turned, advance: 700.0 });
    let info = FileFontInfo {
        family: "Retype Upright Alternatives".into(),
        style: "Regular".into(),
        postscript: "RetypeUprightAlternatives-Regular".into(),
        ascent: 900.0,
        descent: -200.0,
        fs_type: None,
    };
    let dir = vectorcraft_testkit::temp_dir("retype-installed-upright-alternatives");
    std::fs::write(dir.join("alternatives.ttf"), build_file_font(&info, &glyphs).unwrap()).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    let paths = [&letter; 9];
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let mut found = super::search_listed(&db, &[], &paths, 1, None, &|_| true).unwrap();
    let (keys, near) = super::super::lookup_keys(paths.iter().map(|&path| (path, &[][..])), tolerance);
    let index = RetypeIndex::build_near(&db, found.faces.iter().cloned(), &keys, &near);
    let loaded = super::super::traced_candidates(&[&index], &letter, tolerance);
    assert_eq!(loaded.iter().map(|m| m.ch).collect::<String>(), "ABCDEFGHZ");
    assert!(loaded.last().unwrap().residual < loaded[0].residual);

    super::super::complete_installed_letters(&db, &paths, &mut found, tolerance, None, &[], super::super::LETTER_REFIT_WORK).unwrap();
    let mut candidates: Vec<_> = paths.iter().map(|&path| (path, vec![])).collect();
    super::super::add_verified_letters(&mut candidates, &found, tolerance);
    for (_, fits) in candidates {
        assert_eq!(fits.iter().map(|m| m.ch).collect::<String>(), "ABCDEFGZ");
    }
}

#[test]
fn the_font_list_counts_both_a_character_and_a_mark_for_an_installed_face() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let letter = BezPath::from_svg("M0 0 H44 V8 H11 V20 H29 V29 H11 V53 H0 Z").unwrap();
    let mark = BezPath::from_svg("M0 0 H40 V50 H0 Z M8 10 V38 H30 V10 Z").unwrap();
    let glyph = |ch, path: &BezPath| FileGlyph { ch, outline: Affine::FLIP_Y * Affine::scale(10.0) * path.clone(), advance: 700.0 };
    let info = FileFontInfo {
        family: "Retype Character and Mark".into(),
        style: "Regular".into(),
        postscript: "RetypeCharacterAndMark-Regular".into(),
        ascent: 900.0,
        descent: -200.0,
        fs_type: None,
    };
    let dir = vectorcraft_testkit::temp_dir("retype-installed-letter-and-mark");
    let wider = Affine::scale_non_uniform(1.02, 1.0) * letter.clone();
    let glyphs = [glyph('F', &wider), glyph('\u{300}', &letter), glyph('\u{301}', &mark)];
    std::fs::write(dir.join("mark.ttf"), build_file_font(&info, &glyphs).unwrap()).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    let paths = [&letter, &mark];
    let rank = |faces, search, handed| super::super::fonts::rank_fonts(&db, faces, &[], &paths, None, search, handed).unwrap();
    let (installed, found) = rank(vec![], true, None);
    let (loaded, _) = rank(found.faces.clone(), false, None);
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let (keys, near) = super::super::lookup_keys(paths.iter().map(|&path| (path, &[][..])), tolerance);
    let index = RetypeIndex::build_near(&db, found.faces.iter().cloned(), &keys, &near);
    let fits = super::super::traced_candidates(&[&index], &letter, tolerance);
    assert_eq!(fits.iter().map(|m| m.ch).collect::<String>(), "\u{300}F", "the mark is closer than the letter");
    let (handed, _) = rank(found.faces.clone(), true, Some(found));
    for ranked in [installed, loaded, handed] {
        assert_eq!(ranked.len(), 1);
        assert!(ranked[0].listed());
        assert_eq!(ranked[0].hits().iter().map(|hit| hit.character).collect::<Vec<_>>(), [true, false]);
        assert_eq!(ranked[0].hits()[0].residual, fits[0].residual);
    }
}

#[test]
fn dense_installed_fonts_do_not_crowd_out_a_verified_letter_match() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let mut pieces = slanted_letters("T");
    let mut letter = BezPath::new();
    letter.move_to((0.0, 0.0));
    for point in [(40.0, 0.0), (40.0, 9.0), (24.0, 9.0), (24.0, 48.0), (14.0, 48.0), (14.0, 9.0), (0.0, 9.0)] {
        letter.line_to(point);
    }
    letter.close_path();
    pieces[0].path = letter;
    let letters = paths(&pieces);
    let dir = vectorcraft_testkit::temp_dir("retype-installed-letters-crowded");
    let write = |family: &str, glyphs: &[FileGlyph]| {
        let postscript = format!("{}-Regular", family.replace(' ', ""));
        let info = FileFontInfo { family: family.into(), style: "Regular".into(), postscript, ascent: 900.0, descent: -200.0, fs_type: None };
        std::fs::write(dir.join(format!("{family}.ttf")), build_file_font(&info, glyphs).unwrap()).unwrap();
    };
    // Uniformly scaled outlines are distinct in the font and stay closer in proportion than the slightly wider T.
    let dense: Vec<_> = (1..=257)
        .map(|scale| FileGlyph {
            ch: char::from_u32(0x4000 + scale).unwrap(),
            outline: Affine::FLIP_Y * Affine::scale(f64::from(scale)) * letters[0].clone(),
            advance: 700.0,
        })
        .collect();
    let close = FileGlyph { ch: 'T', outline: Affine::FLIP_Y * Affine::scale_non_uniform(10.2, 10.0) * letters[0].clone(), advance: 700.0 };
    write("Retype Dense", &dense);
    write("Retype Close", &[close]);
    let db = FontDb::with_font_dirs(vec![dir]);

    let (ranked, installed) = super::super::fonts::rank_fonts(&db, vec![], &[], &letters, None, true, None).unwrap();
    let close = |f: &vectorcraft_text::FontFace| f.family == "Retype Close";
    assert!(installed.faces.iter().any(|f| close(f)));
    assert!(ranked.iter().any(|r| close(r.face()) && r.hits().len() == 1));

    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let (keys, near) = super::super::lookup_keys(letters.iter().map(|p| (*p, &[][..])), tolerance);
    let shared = RetypeIndex::build_near(&db, installed.faces.iter().cloned(), &keys, &near);
    let (mut candidates, _) = super::super::match_pieces(&pieces, &[vec![]], &[&shared], 0.0, tolerance, None, false);
    assert!(!candidates.iter().flatten().flatten().any(|m| close(&m.face)));
    super::super::match_installed_letters(&pieces, &mut candidates, &installed, tolerance);
    assert!(candidates.iter().flatten().flatten().any(|m| close(&m.face)));

    let faces = installed.faces.clone();
    let (ranked, _) = super::super::fonts::rank_fonts(&db, faces, &[], &letters, None, true, Some(installed)).unwrap();
    assert!(ranked.iter().any(|r| close(r.face()) && r.hits().len() == 1));
}

#[test]
fn installed_search_supplies_verified_glyphs_before_any_refit() {
    let pieces = slanted_letters("Type");
    let left: Vec<_> = pieces.iter().collect();
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-verified", &[("Retype Slant Type", "Type", SLANT)]).0]);
    let letters = super::super::letters_to_search(&pieces, &left, tolerance);
    let installed = super::search_left(&db, &[], letters, &[], 0.0).unwrap();

    let mut candidates: Vec<_> = pieces.iter().map(|pc| (&pc.path, vec![])).collect();
    super::super::add_verified_letters(&mut candidates, &installed, tolerance);
    let text: String = candidates.iter().filter_map(|(_, glyphs)| glyphs.first().map(|m| m.ch)).collect();
    assert_eq!(text, "Type", "the command can use the verified fits with no point comparisons left");
}

#[test]
fn installed_letter_fits_keep_distinct_glyph_alternatives() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let pieces = slanted_letters("TTTTTTTTT");
    let paths = paths(&pieces);
    let source = FontDb::with_font_dirs(vec![]);
    let face = source.face("Source Sans 3", "Regular").unwrap();
    let outline = Affine::FLIP_Y * Affine::skew(SLANT, 0.0) * source.outline_uncached(&face, face.glyph_for('T'));
    let info = FileFontInfo {
        family: "Retype Letter Alternatives".into(),
        style: "Regular".into(),
        postscript: "RetypeLetterAlternatives-Regular".into(),
        ascent: 900.0,
        descent: -200.0,
        fs_type: None,
    };
    let glyphs: Vec<_> = ('A'..='J').map(|ch| FileGlyph { ch, outline: outline.clone(), advance: 700.0 }).collect();
    let dir = vectorcraft_testkit::temp_dir("retype-installed-letter-alternatives");
    std::fs::write(dir.join("alternatives.ttf"), build_file_font(&info, &glyphs).unwrap()).unwrap();
    let db = FontDb::with_font_dirs(vec![dir]);
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let mut found = super::search_listed(&db, &[], &paths, 1, None, &|_| true).unwrap();

    let check = |found: &super::Installed, slots: usize| {
        assert_eq!(found.letter_matches.len(), 1);
        let mut candidates = vec![vec![]; pieces.len()];
        super::super::match_installed_letters(&pieces, &mut candidates, found, tolerance);
        let fitted: Vec<_> = candidates.iter().filter(|parts| !parts.is_empty()).collect();
        assert_eq!(fitted.len(), slots);
        for parts in fitted {
            let gids: std::collections::BTreeSet<_> = parts.iter().flatten().map(|m| m.gid).collect();
            assert_eq!(gids.len(), 8);
            assert_eq!(parts.iter().flatten().count(), gids.len());
        }
    };
    check(&found, 8);
    super::super::complete_installed_letters(&db, &paths, &mut found, tolerance, None, &[], super::super::LETTER_REFIT_WORK).unwrap();
    check(&found, pieces.len());
}

#[test]
fn a_different_trace_area_searches_installed_fonts_again() {
    use std::sync::Arc;

    let mut s = slanted_image("Te");
    let roots = super::super::selected_roots(&s).unwrap();
    let (pieces, ..) = super::super::retype_pieces(&s.doc().unwrap().doc, &roots, Some(128)).unwrap();
    let mut bounds: Vec<_> = pieces.iter().map(|pc| pc.path.bounding_box().inflate(2.0, 2.0)).collect();
    bounds.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let [first, last] = bounds.as_slice() else { panic!("expected two traced letters") };
    let params = json!({"area": [first.x0, first.y0, first.x1, first.y1]});
    let mut run = super::RetypeRun::prepare(&s, "type.retypeScan", &params).unwrap().unwrap();
    Arc::get_mut(&mut run.search).unwrap().faces = super::Faces::Given(vec![]);
    let empty = FontDb::with_font_dirs(vec![]);
    let original = run.run_in(&empty).unwrap();
    let Some(super::Matches::Fonts(ranked)) = original.read.as_ref().map(|read| &read.matches) else { panic!("the run ranks the fonts") };
    assert_eq!(ranked.pieces.len(), 1);
    original.hand_in(&mut s);

    assert!(super::read(&mut s, &empty, &roots, None, &super::Ask::Fonts { area: Some(*last) }, true).is_none());
    let handed = super::handed(&mut s, "type.retypeScan", None);
    assert!(handed.is_none(), "a different trace area discards the font search too");
    let (pieces, ..) = super::super::retype_pieces_in(&s.doc().unwrap().doc, &roots, Some(128), Some(*last)).unwrap();
    let (shapes, letters) = super::super::fonts::rank_paths_in(&pieces, Some(*last));
    assert_eq!(letters.len(), 1);
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-new-area", &[("Retype Slant e", "e", SLANT)]).0]);
    let (_, found) = super::super::fonts::rank_fonts(&db, vec![], &shapes, &letters, None, true, handed).unwrap();
    assert_eq!(found.read, 1);
    assert_eq!(found.faces[0].family, "Retype Slant e");
}

#[test]
fn the_letter_refit_allowance_counts_each_incomplete_face_once() {
    let pieces = slanted_letters("TTTTTTTTTT");
    let paths = paths(&pieces);
    let fonts = [("Retype Refit A", "T", SLANT), ("Retype Refit B", "T", SLANT)];
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-refit-allowance", &fonts).0]);
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let mut found = super::search_listed(&db, &[], &paths, fonts.len(), None, &|_| true).unwrap();
    assert_eq!((found.faces.len(), found.skipped), (2, 0));
    let fits = |found: &super::Installed| found.letter_matches.iter().map(|m| m.glyphs.len()).collect::<Vec<_>>();
    assert_eq!(fits(&found), [8, 8]);

    // One face counts already, for its glyphs' outsides.
    let mut counted = found.clone();
    counted.skipped = 1;
    counted.outsides_left.insert(counted.faces[0].id());
    super::super::complete_installed_letters(&db, &paths, &mut counted, tolerance, None, &[], 2).unwrap();
    assert_eq!(counted.skipped, 2, "no face counts twice");

    super::super::complete_installed_letters(&db, &paths, &mut found, tolerance, None, &[], 2).unwrap();
    assert_eq!((found.faces.len(), found.skipped), (2, 2), "each face has two unchecked letters");
    assert_eq!(fits(&found), [8, 8], "verified fits remain available");
}

#[test]
fn sampled_misses_leave_the_refit_allowance_for_unsampled_letters() {
    use vectorcraft_text::retype::NEAR_SHAPE_WORK;

    let (dir, files) = slanted_dir("letters-sampled-miss", &[("Retype Sampled F", "F", SLANT)]);
    let db = FontDb::with_font_dirs(vec![dir]);
    let face = db.read_unloaded_file(&files[0], u64::MAX).faces.remove(0);
    let letter = db.outline_uncached(&face, face.glyph_for('F'));
    let miss = Affine::scale_non_uniform(-1.0, 1.0) * letter.clone();
    let paths = [&miss, &letter, &letter];
    let tolerance = 0.01;
    let letters = super::Letters::new(&paths[..2], tolerance, true);
    let limits = Limits { faces: 1, ..super::LIMITS };
    let how = super::Search { beside: &[], tolerance: 0.0, every: true, limits, listed: &|_| true };
    let mut found = super::search_sought(&db, &[], letters, &how).unwrap();
    assert_eq!(found.letter_matches[0].glyphs.iter().map(|(slot, _)| *slot).collect::<Vec<_>>(), [1]);

    super::super::complete_installed_letters(&db, &paths, &mut found, tolerance, None, &[], NEAR_SHAPE_WORK).unwrap();
    assert_eq!(found.letter_matches[0].glyphs.iter().map(|(slot, _)| *slot).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(found.skipped, 0);
}

#[test]
fn a_partial_sample_counts_once_until_the_refit_finishes() {
    let pieces = slanted_letters("TT");
    let paths = [&pieces[0].path; 2];
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let limits = Limits { file: u64::MAX, read: u64::MAX, glyphs: usize::MAX, letters: 1 << 16, faces: 1, script: None };
    let how = super::Search { beside: &[], tolerance: 0.0, every: true, limits, listed: &|_| true };
    let all = super::super::LETTER_REFIT_WORK;
    // `outsides`: a limit left out some of the outsides of the face's glyphs too, so it stays counted.
    for (tag, work, outsides, skipped, fits) in [("partial", 0, false, 1, 1), ("complete", all, false, 0, 2), ("outsides", all, true, 1, 2)] {
        let db = FontDb::with_font_dirs(vec![slanted_dir(tag, &[("Retype Partial Sample T", "T", SLANT)]).0]);
        let letters = super::Letters::new(&paths, tolerance, true);
        let mut found = super::search_sought(&db, &[], letters, &how).unwrap();
        assert_eq!((found.read, found.skipped, found.faces.len()), (1, 1, 1));
        assert_eq!(found.letter_matches[0].glyphs.len(), 1);
        found.outsides_left.extend(outsides.then(|| found.faces[0].id()));

        super::super::complete_installed_letters(&db, &paths, &mut found, tolerance, None, &[], work).unwrap();
        assert_eq!(found.skipped, skipped, "{tag}");
        assert_eq!(found.letter_matches[0].glyphs.len(), fits, "{tag}");
    }
}

#[test]
fn an_image_line_can_continue_in_a_face_with_cached_fits() {
    use super::super::{lookup_keys, near_in_face};

    if !crate::tests::in_own_process("cmd::retype::installed::tests::an_image_line_can_continue_in_a_face_with_cached_fits") {
        return;
    }
    let s = slanted_image("TT");
    let params = json!({"installed": false});
    let db = FontDb::global();
    let families = ["Retype Cached Line T", "Retype Cached Other T"];
    let faces = families.map(|family| {
        assert_eq!(db.add_font(slanted_font(family, "T", SLANT)), 1);
        db.face(family, "Regular").unwrap()
    });
    let asked = super::super::Asked::new(&params).unwrap();
    let (_, tolerance, _) = asked.tolerances();
    let roots = super::super::selected_roots(&s).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let mut traced = super::super::retype_pieces(&doc, &roots, Some(asked.threshold)).unwrap();
    let pieces = &mut traced.0;
    assert_eq!(pieces.len(), 2);
    let face = &faces[0];
    let gid = face.glyph_for('T');
    let scale = 72.0 / face.units_per_em();
    let advance = face.advance(gid) * scale;
    let outline = Affine::scale(scale) * db.outline_uncached(face, gid);
    for (piece, x) in pieces.iter_mut().zip([100.0, 100.0 + advance]) {
        piece.path = Affine::translate((x, 200.0)) * outline.clone();
    }
    let (keys, near) = lookup_keys(pieces.iter().map(|piece| (&piece.path, &[][..])), tolerance);
    let index = RetypeIndex::build_near(db, faces.iter().cloned(), &keys, &near);
    let all = db.loaded_faces();
    let mut entries: Vec<_> =
        all.iter().map(|face| super::LetterMatches { face: face.id(), checked: vec![], incomplete: false, glyphs: vec![] }).collect();
    // Each slot has a cached match, in a different face. Only the line retry can supply the second T in the line's face.
    for (slot, (piece, face)) in pieces.iter().zip(&faces).enumerate() {
        let glyphs = near_in_face(piece, std::slice::from_ref(&index), tolerance, face.id());
        assert!(glyphs.iter().any(|glyph| glyph.ch == 'T'));
        let entry = entries.iter_mut().find(|entry| entry.face == face.id()).unwrap();
        entry.glyphs.extend(glyphs.into_iter().map(|glyph| (slot, glyph)));
    }
    let installed =
        super::Installed { faces: all, letter_matches: entries, letter_tolerance: tolerance, letters_complete: true, ..Default::default() };

    let converted = super::super::retyped(db, &doc, traced, &asked, Some(installed), false).unwrap();
    let texts: Vec<&str> = converted.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["TT"]);
    assert_eq!(converted.lines[0].face.family, families[0]);
}

#[test]
fn a_letter_missed_by_an_installed_face_can_still_match_on_retry() {
    use super::super::{complete_installed_letters, match_installed_letters, matched_in_shared_faces};

    let pieces = slanted_letters("TT");
    let paths = paths(&pieces);
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-retry", &[("Retype Retry T", "T", SLANT)]).0]);
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let mut installed = super::search_listed(&db, &[], &paths[..1], 1, None, &|_| true).unwrap();
    complete_installed_letters(&db, &paths, &mut installed, tolerance, None, &[], 0).unwrap();
    let face = &installed.faces[0];
    assert!(installed.covers_letters(face.id(), tolerance));
    let mut found = vec![vec![]; pieces.len()];
    match_installed_letters(&pieces, &mut found, &installed, tolerance);
    assert!(!found[0].is_empty());
    assert!(found[1].is_empty());

    let build = |faces, near: &[_]| RetypeIndex::build_near(&db, faces, &BTreeSet::new(), near);
    let rescued = matched_in_shared_faces(&pieces, &mut found, build, 0.0, tolerance);
    assert!(rescued.contains(&1));
    assert!(found[1].iter().flatten().any(|m| m.face.id() == face.id() && m.ch == 'T'));
}

#[test]
fn a_worker_hands_in_fits_for_letters_beyond_the_search_sample() {
    use std::sync::Arc;

    let s = slanted_image("TTTTTTTTT");
    let roots = super::super::selected_roots(&s).unwrap();
    let (pieces, ..) = super::super::retype_pieces(&s.doc().unwrap().doc, &roots, Some(super::super::image::DEFAULT_THRESHOLD)).unwrap();
    let (pieces, _) = super::super::inks::split(pieces);
    let (_, files) = slanted_dir("letters-run-unsampled", &[("Retype Slant T", "T", SLANT)]);
    for command in ["type.retypeFonts", "type.retypeScan", "type.retype"] {
        let db = FontDb::with_font_dirs(vec![files[0].parent().unwrap().to_path_buf()]);
        let mut run = super::RetypeRun::prepare(&s, command, &json!({})).unwrap().unwrap();
        Arc::get_mut(&mut run.search).unwrap().faces = super::Faces::Given(vec![]);
        let found = run.run_in(&db).unwrap();
        let (_, letters) = super::super::fonts::rank_paths(&pieces);
        assert_eq!(letters.len(), 9, "{command}");
        assert!(found.installed.letters_complete, "{command}");
        let mut candidates = vec![vec![]; pieces.len()];
        super::super::match_installed_letters(&pieces, &mut candidates, &found.installed, super::super::image::DEFAULT_TOLERANCE);
        let text: Vec<Vec<char>> = candidates.iter().map(|parts| parts.iter().flatten().map(|m| m.ch).collect()).collect();
        assert_eq!(text, vec![vec!['T']; 9], "{command}");
    }
}

fn image_with_matching_face_past_first_batch() -> (Session, Arc<FontFace>) {
    use vectorcraft_text::retype::MAX_FACES;

    let s = slanted_image("Te");
    let db = FontDb::global();
    for i in db.loaded_faces().len()..=MAX_FACES {
        let family = format!("Retype Scanned Miss {i}");
        assert_eq!(db.add_font(slanted_font(&family, "i", 0.0)), 1);
    }
    let family = "Retype Scanned T";
    assert_eq!(db.add_font(slanted_font(family, "T", SLANT)), 1);
    let face = db.face(family, "Regular").unwrap();
    let cands = super::super::candidate_faces(db, &s.doc().unwrap().doc, &[], None);
    assert_eq!(cands.len(), MAX_FACES);
    assert!(!cands.iter().any(|f| f.id() == face.id()));
    (s, face)
}

#[test]
fn conversion_reuses_the_worker_scan_for_image_letters() {
    use vectorcraft_doc::cancel::{CancelToken, scope};

    if !crate::tests::in_own_process("cmd::retype::installed::tests::conversion_reuses_the_worker_scan_for_image_letters") {
        return;
    }
    let (mut s, face) = image_with_matching_face_past_first_batch();
    let db = FontDb::global();
    let cands = super::super::candidate_faces(db, &s.doc().unwrap().doc, &[], None);
    let params = json!({});
    let run = super::RetypeRun::prepare(&s, "type.retype", &params).unwrap().unwrap();
    let found = run.run_in(db).unwrap();
    assert!(found.installed.scanned.contains(&face.id()));
    assert!(found.installed.faces.iter().any(|f| f.id() == face.id()));
    let known: BTreeSet<u32> = cands.iter().chain(&found.installed.faces).map(|f| f.id()).collect();
    assert!(found.installed.scanned.iter().any(|id| !known.contains(id)));
    found.hand_in(&mut s);

    // Each additional loaded-font batch checks cancellation before it compares glyphs.
    let token = CancelToken::new();
    token.cancel();
    let converted = scope(&token, None, || super::super::retype(&mut s, &params)).unwrap();
    assert_eq!(converted["texts"], json!(["T"]), "{converted}");
    assert_eq!(converted["fonts"][0]["family"], face.family);
    assert_eq!(converted["imageLettersUnmatched"], 1);
}

#[test]
fn conversion_searches_installed_fonts_again_at_a_different_image_tolerance() {
    if !crate::tests::in_own_process("cmd::retype::installed::tests::conversion_searches_installed_fonts_again_at_a_different_image_tolerance") {
        return;
    }
    let (mut s, face) = image_with_matching_face_past_first_batch();
    let run = super::RetypeRun::prepare(&s, "type.retype", &json!({"tolerance": 0})).unwrap().unwrap();
    let mut found = run.run_in(FontDb::global()).unwrap();
    assert_eq!(found.installed.letter_tolerance, 0.0);
    assert!(found.installed.scanned.contains(&face.id()));
    assert!(!found.installed.faces.iter().any(|f| f.id() == face.id()));
    // A nonzero read count identifies the old result. The new search has only one letter left in the image, so it reads no files.
    found.installed.read = 7;
    found.hand_in(&mut s);

    let converted = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(converted["texts"], json!(["T"]), "{converted}");
    assert_eq!(converted["fonts"][0]["family"], face.family);
    assert_eq!(converted["installed"], json!({"read": 0, "skipped": 0}));
}

#[test]
fn conversion_error_reports_skipped_installed_fonts() {
    for skipped in [0, 3] {
        let mut s = slanted_image("e");
        let params = json!({"installed": false});
        let run = super::RetypeRun::prepare(&s, "type.retype", &params).unwrap().unwrap();
        let mut found = run.run_in(FontDb::global()).unwrap();
        // The command matches the letters itself with these fonts.
        found.read = None;
        found.installed.skipped = skipped;
        found.installed.letter_tolerance = super::super::image::DEFAULT_TOLERANCE;
        found.hand_in(&mut s);

        let error = s.execute("type.retype", &params).unwrap_err().to_string();
        assert!(error.contains("no selected shape matches"), "{error}");
        assert_eq!(error.contains("installed fonts not fully compared: 3"), skipped == 3, "{error}");
    }
}

#[test]
fn an_outline_discovery_uses_the_normal_letter_shortlist() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let letter = BezPath::from_svg("M0 0 H44 V8 H11 V20 H29 V29 H11 V53 H0 Z").unwrap();
    let outline = BezPath::from_svg("M0 0 H40 V50 H0 Z M8 10 V38 H30 V10 Z").unwrap();
    let glyph = |ch: char, path: &BezPath, transform: Affine| FileGlyph { ch, outline: Affine::FLIP_Y * transform * path.clone(), advance: 700.0 };
    // Reflections keep the letter's proportions, but their arms point the wrong way.
    let mut glyphs: Vec<_> = (2..=33)
        .map(|scale| {
            let ch = char::from_u32(0x4000 + scale).unwrap();
            glyph(ch, &letter, Affine::scale_non_uniform(-f64::from(scale), f64::from(scale)))
        })
        .collect();
    glyphs.push(glyph('F', &letter, Affine::scale_non_uniform(10.2, 10.0)));
    glyphs.push(glyph('O', &outline, Affine::scale(10.0)));
    let info = FileFontInfo {
        family: "Retype Outline Letter".into(),
        style: "Regular".into(),
        postscript: "RetypeOutlineLetter-Regular".into(),
        ascent: 900.0,
        descent: -200.0,
        fs_type: None,
    };
    let dir = vectorcraft_testkit::temp_dir("retype-installed-outline-letter");
    std::fs::write(dir.join("outline-letter.ttf"), build_file_font(&info, &glyphs).unwrap()).unwrap();
    let (shapes, letters) = ([&outline], [&letter]);
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let sampled = super::search_listed(&db, &shapes, &letters, 1, None, &|_| true).unwrap();
    assert_eq!(sampled.faces.len(), 1);
    assert!(sampled.letter_matches.is_empty(), "the outline alone finds the face");

    let db = FontDb::with_font_dirs(vec![dir]);
    let (ranked, found) = super::super::fonts::rank_fonts(&db, vec![], &shapes, &letters, None, true, None).unwrap();
    assert_eq!(ranked[0].hits().len(), 2);
    let (ranked, _) = super::super::fonts::rank_fonts(&db, found.faces.clone(), &shapes, &letters, None, true, Some(found)).unwrap();
    assert_eq!(ranked[0].hits().len(), 2);
}

/// The search the app makes on a thread of its own traces the image and looks for its letters, at
/// the image tolerance of each command.
#[test]
fn a_run_away_from_the_command_finds_the_installed_font_of_an_image_s_letters() {
    use std::sync::Arc;
    let s = slanted_image("Type");
    let cases = [
        ("type.retype", json!({}), true),
        ("type.retype", json!({"tolerance": 0}), false),
        ("type.retype", json!({"installed": false}), false),
        ("type.retypeFonts", json!({}), true),
        ("type.retypeScan", json!({}), true),
    ];
    for (i, (command, params, finds)) in cases.into_iter().enumerate() {
        let (dir, _) = slanted_dir(&format!("letters-run-{i}"), &[("Retype Slant Type", "Type", SLANT)]);
        let db = FontDb::with_font_dirs(vec![dir]);
        let mut run = super::RetypeRun::prepare(&s, command, &params).unwrap().unwrap();
        Arc::get_mut(&mut run.search).unwrap().faces = super::Faces::Given(vec![]);
        let found = run.run_in(&db).unwrap().installed;
        let families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
        assert_eq!(families, if finds { vec!["Retype Slant Type"] } else { vec![] }, "{command} {params}");
        assert_eq!((found.read, found.skipped), (usize::from(finds), 0), "{command} {params}");
        assert_eq!(unloaded(&db, "Retype Slant Type"), !finds, "{command} {params}");
    }
}

/// The loaded faces that match an image's letters are handed in, and the installed fonts are
/// searched for the letters left.
#[test]
fn letters_a_loaded_font_matches_are_not_searched_for() {
    let pieces = slanted_letters("Type");
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(slanted_font("Retype Slant Ty", "Ty", SLANT));
    let loaded: Vec<_> = db.loaded_faces().into_iter().filter(|f| f.family == "Retype Slant Ty").collect();
    assert_eq!(loaded.len(), 1);
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    // Compared first, or with the other loaded faces.
    for first in [loaded, vec![]] {
        let compared: Vec<u32> = first.iter().map(|f| f.id()).collect();
        let (faces, letters, _) = super::super::letters_in_loaded(&db, &pieces, &first, tolerance, &compared).unwrap();
        assert_eq!(faces.iter().map(|f| f.family.as_str()).collect::<Vec<_>>(), ["Retype Slant Ty"]);
        assert!(!letters.is_empty(), "the p and the e are searched for");
    }
    db.add_font(slanted_font("Retype Slant pe", "pe", SLANT));
    let (faces, letters, _) = super::super::letters_in_loaded(&db, &pieces, &[], tolerance, &[]).unwrap();
    assert_eq!((faces.len(), letters.is_empty()), (2, true), "no letter is left");
}

#[test]
fn one_letter_left_among_others_and_plain_letters_start_no_search() {
    let tolerance = super::super::image::DEFAULT_TOLERANCE;
    let pieces = slanted_letters("Ty");
    let letters: Vec<&super::super::Piece> = pieces.iter().collect();
    let searched =
        |pieces: &[super::super::Piece], left: &[&super::super::Piece]| !super::super::letters_to_search(pieces, left, tolerance).is_empty();
    assert!(searched(&pieces, &letters));
    assert!(!searched(&pieces, &letters[..1]), "one of two letters");
    assert!(!searched(&pieces, &[]));
    assert!(searched(&pieces[..1], &letters[..1]), "the only letter");
    // A list compares every letter that is not plain.
    let db = FontDb::with_font_dirs(vec![]);
    let bar = glyphs(&db, "-");
    assert!(super::starts_search(&[], &[&pieces[0].path]));
    assert!(!super::starts_search(&[], &[&bar[0]]));
    assert!(!super::starts_search(&[], &[]));
}

#[test]
fn a_search_for_an_image_s_letters_keeps_to_the_limits() {
    let pieces = slanted_letters("Type");
    let letters = paths(&pieces);
    let fonts = [("Retype Slant A", "Type", SLANT), ("Retype Slant B", "Type", SLANT)];
    let open = Limits { file: u64::MAX, read: u64::MAX, glyphs: usize::MAX, letters: u64::MAX, faces: usize::MAX, script: None };
    let run = |tag: &str, sought: &[super::Sought], limits: &dyn Fn(u64, u64) -> Limits| {
        let (dir, files) = slanted_dir(&format!("letters-limits-{tag}"), &fonts);
        let len = |i: usize| std::fs::metadata(&files[i]).unwrap().len();
        let limits = limits(len(0), len(1));
        let db = FontDb::with_font_dirs(vec![dir]);
        let letters = super::Letters::new(&letters, super::super::image::DEFAULT_TOLERANCE, true);
        let how = super::Search { beside: &[], tolerance: 0.0, every: true, limits, listed: &|_| true };
        let found = super::search_sought(&db, sought, letters, &how).unwrap();
        (found.read, found.skipped, found.faces.len())
    };
    assert_eq!(run("open", &[], &|_, _| open), (2, 0, 2));
    assert_eq!(run("file", &[], &|first, _| Limits { file: first, ..open }), (1, 1, 1), "the longer file is left out");
    assert_eq!(run("read", &[], &|first, _| Limits { read: first, ..open }), (1, 1, 1), "bytes for the first file");
    assert_eq!(run("glyphs", &[], &|_, _| Limits { glyphs: 4, ..open }), (1, 1, 1), "glyphs for the first font");
    assert_eq!(run("faces", &[], &|_, _| Limits { faces: 1, ..open }), (2, 0, 1), "a place for one font");
    // An empty allowance reads no file. A small allowance leaves letters unchecked in the first
    // face and skips the second face entirely.
    assert_eq!(run("none", &[], &|_, _| Limits { letters: 0, ..open }), (0, 2, 0));
    let (read, skipped, _) = run("few", &[], &|_, _| Limits { letters: 1 << 16, ..open });
    assert_eq!((read, skipped), (1, 2));

    let source = FontDb::with_font_dirs(vec![]);
    let shapes = whole(vec![Affine::skew(SLANT, 0.0) * glyphs(&source, "k").remove(0)]);
    let sought = [shapes[0].sought()];
    assert_eq!(run("outlines", &sought, &|_, _| Limits { letters: 0, ..open }), (2, 2, 0), "both faces count for both fields");
}

#[test]
fn a_damaged_font_file_does_not_stop_the_search_for_an_image_s_letters() {
    let pieces = slanted_letters("Type");
    let fonts = [("Retype Slant Damaged", "Type", SLANT), ("Retype Slant Whole", "Type", SLANT)];
    let (dir, files) = slanted_dir("letters-damaged", &fonts);
    let db = FontDb::with_font_dirs(vec![dir]);
    assert_eq!(db.unloaded_installed_faces().len(), 2);
    // The file read first is cut after its table directory, once it is listed.
    let data = std::fs::read(&files[0]).unwrap();
    std::fs::write(&files[0], &data[..200]).unwrap();
    assert_eq!(found_for(&db, &paths(&pieces)).0, ["Retype Slant Whole"]);
}

/// The fonts that match an image's letters load once every file is read: one whose file is written
/// again in between is not found.
#[test]
fn a_font_written_again_before_it_loads_is_not_found_for_an_image_s_letters() {
    let pieces = slanted_letters("Type");
    let fonts = [("Retype Slant Kept", "Type", SLANT + 0.03), ("Retype Slant Rewritten", "Type", SLANT)];
    let (dir, files) = slanted_dir("letters-rewritten", &fonts);
    let db = FontDb::with_font_dirs(vec![dir]);
    let hook_file = files[1].clone();
    super::BEFORE_LOAD.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |face| {
            if face.family == "Retype Slant Rewritten" {
                let file = std::fs::File::options().write(true).open(&hook_file).unwrap();
                file.set_len(file.metadata().unwrap().len() + 1).unwrap();
            }
        }));
    });
    let letters = super::Letters::new(&paths(&pieces), super::super::image::DEFAULT_TOLERANCE, false);
    let found = super::search_left(&db, &[], letters, &[], 0.0);
    super::BEFORE_LOAD.with(|hook| *hook.borrow_mut() = None);
    let families: Vec<String> = found.unwrap().faces.iter().map(|f| f.family.clone()).collect();
    assert_eq!(families, ["Retype Slant Kept"], "the next best font takes its place");
    assert!(!db.loaded_faces().iter().any(|f| f.family == "Retype Slant Rewritten"));
}

/// The installed fonts are searched for the shape without a stroke alone: the stroked one is the outside of a glyph of
/// a font compared first.
#[test]
fn a_stroked_shape_that_a_loaded_font_has_is_not_searched_for() {
    let (db, face, pieces) = super::super::outside::tests::loaded_with_outlines();
    let unmatched = [vec![], vec![]];
    let (open, glyphs) = super::still_open(&db, &pieces, &unmatched, std::slice::from_ref(&face)).unwrap();
    assert_eq!(open, [false, true]);
    assert_eq!(glyphs.iter().map(|m| (m.face.id(), m.ch)).collect::<Vec<_>>(), [(face.id(), 'H')]);
    let (open, _) = super::still_open(&db, &pieces, &unmatched, &[]).unwrap();
    assert_eq!(open, [true, true], "no font holds either");
}

/// Loading the fonts found can move a loaded font out of those the panel compares, so it is handed in with them.
#[test]
fn a_loaded_font_with_a_stroked_shape_as_the_outside_of_a_glyph_is_handed_in() {
    let (db, face, [stroked, _]) = super::super::outside::tests::loaded_with_outlines();
    let other = db.face("Inter", "Regular").unwrap();
    assert_ne!(other.id(), face.id());
    let faces = super::faces_with_outsides(&db, &[other, face.clone()], std::iter::once(&stroked.path), None).unwrap();
    assert_eq!(faces.iter().map(|f| f.id()).collect::<Vec<_>>(), [face.id()]);

    // Of a few fonts more glyphs are compared than a search draws of each.
    let (db, face, stroked) = super::super::outside::tests::loaded_with_late_outline();
    let faces = super::faces_with_outsides(&db, std::slice::from_ref(&face), std::iter::once(&stroked.path), None).unwrap();
    assert_eq!(faces.iter().map(|f| f.id()).collect::<Vec<_>>(), [face.id()], "a late glyph");
}

#[test]
fn a_cancel_after_the_files_are_read_loads_no_font_for_an_image_s_letters() {
    let pieces = slanted_letters("Type");
    let db = FontDb::with_font_dirs(vec![slanted_dir("letters-cancel", &[("Retype Slant Type", "Type", SLANT)]).0]);
    let token = vectorcraft_doc::cancel::CancelToken::new();
    let canceled = token.clone();
    // The cancel comes as the reading of the only file starts.
    let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |_, _, _| canceled.cancel());
    let letters = super::Letters::new(&paths(&pieces), super::super::image::DEFAULT_TOLERANCE, false);
    let found = vectorcraft_doc::cancel::scope(&token, Some(sink), || super::search_left(&db, &[], letters, &[], 0.0));
    assert!(matches!(found, Err(crate::EngineError::Cancelled)));
    assert!(unloaded(&db, "Retype Slant Type"));
}
