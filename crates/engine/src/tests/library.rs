//! The Libraries panel's libraries (#745): making, renaming and deleting them, adding graphics,
//! colours and text styles from the selection, using them in another document, and keeping them
//! in files across sessions.

use serde_json::{Value, json};

use crate::*;

include!("support/library.rs");

/// Saving while a dialog previews a change writes the drawing without the preview, and writes nothing
/// when that drawing has no unsaved changes.
#[test]
fn a_dialog_preview_is_no_change_to_a_library_graphic() {
    let (mut s, g, ..) = brand();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let preview = |s: &mut Session| {
        let id = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        s.begin_interaction("Transform").unwrap();
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        (it.dialog, it.dialog_preview) = (false, true);
        s.preview("object.move", &json!({"ids": [id.0], "dx": 500, "dy": 0})).unwrap();
    };
    let (before, saves) = (graphic(&s, "Brand"), s.libraries.saves());
    preview(&mut s);
    run(&mut s, "document.save", json!({}));
    assert_eq!((s.libraries.saves(), graphic(&s, "Brand")), (saves, before), "the previewed drawing has no unsaved changes");
    assert!(s.in_interaction() && s.doc().unwrap().is_dirty(), "the preview goes on, unsaved");
    s.cancel_interaction().unwrap();
    assert!(!s.doc().unwrap().is_dirty());

    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    preview(&mut s);
    run(&mut s, "document.save", json!({}));
    let after = graphic(&s, "Brand");
    assert_eq!(s.libraries.saves(), saves + 1);
    assert!(after.width > 100.0 && after.width < 200.0, "{}: the graphic has the rectangle, not the preview", after.width);
    run(&mut s, "document.save", json!({}));
    assert_eq!(s.libraries.saves(), saves + 1, "the drawing is saved");
    s.cancel_interaction().unwrap();
    assert!(!s.doc().unwrap().is_dirty());

    // A change that is no edit, made during the interaction, goes with it when it is canceled.
    s.begin_interaction("Transform").unwrap();
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(1));
    s.cancel_interaction().unwrap();
    run(&mut s, "document.save", json!({}));
    assert!(!s.doc().unwrap().is_dirty(), "the document counts as saved");
    assert_eq!(s.libraries.saves(), saves + 1, "with nothing to write");
}

/// A library file that was replaced before its save failed (only its folder could not be flushed)
/// is saved: the session and the file agree. A move goes on only from a flushed file, and a file
/// the save damaged leaves the moved items in the other library's file.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_move_or_copy_keeps_the_items_in_a_file_however_a_save_fails() {
    use crate::cmd::fileio::{Left, WRITES_LEAVE};
    let item = |name: &str| json!({"kind": "charStyle", "item": name});
    // Each command, what its writes leave, whether it succeeds, and the items of both libraries
    // after it: in the session, and in the files (none: a file that can't be read).
    let (unflushed, damaged, refused) = (Some(Left::Written), Some(Left::Damaged), Some(Left::Unchanged));
    let (both, moved): (&[&str], &[&str]) = (&["A", "B"], &["B"]);
    type Case<'a> = (&'a str, &'a [Option<Left>], bool, [&'a [&'a str]; 2], [Option<&'a [&'a str]>; 2]);
    let cases: [Case<'_>; _] = [
        ("library.copyItems", &[unflushed], true, [both, &["C", "A"]], [Some(both), Some(&["C", "A"])]),
        ("library.copyItems", &[damaged], false, [both, &["C"]], [Some(both), None]),
        ("library.moveItems", &[None, unflushed], true, [moved, &["C", "A"]], [Some(moved), Some(&["C", "A"])]),
        ("library.moveItems", &[unflushed], false, [both, &["C"]], [Some(both), Some(&["C"])]),
        ("library.moveItems", &[unflushed, unflushed], false, [both, &["C"]], [Some(both), Some(&["C"])]),
        ("library.moveItems", &[unflushed, refused], false, [both, &["C", "A"]], [Some(both), Some(&["C", "A"])]),
        ("library.moveItems", &[None, refused], false, [both, &["C"]], [Some(both), Some(&["C"])]),
        ("library.moveItems", &[None, refused, refused], false, [both, &["C", "A"]], [Some(both), Some(&["C", "A"])]),
        ("library.moveItems", &[None, damaged], false, [both, &["C", "A"]], [None, Some(&["C", "A"])]),
        ("library.moveItems", &[None, refused, damaged], false, [both, &["C", "A"]], [Some(both), None]),
    ];
    for (command, writes, succeeds, in_session, in_files) in cases {
        let case = format!("{command} {writes:?}");
        let dir = vectorcraft_testkit::TempDir::new("library-save-fails");
        let folder = dir.to_string_lossy().to_string();
        let mut s = session();
        s.libraries.set_dir(Some(folder.clone()));
        let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0), ("B", 2.0)])}));
        let to = import(&mut s, "To", json!({"charStyles": styles(&[("C", 3.0)])}));
        WRITES_LEAVE.with(|w| w.borrow_mut().extend(writes));
        let r = s.execute(command, &json!({"library": from, "items": [item("A")], "to": to}));
        let unused = WRITES_LEAVE.with(|w| std::mem::take(&mut *w.borrow_mut()));
        assert!(unused.is_empty(), "{case}: {unused:?} were not made");
        assert_eq!(r.is_ok(), succeeds, "{case}: {r:?}");
        if let Err(e) = r {
            for left in writes.iter().flatten().filter(|left| **left == Left::Damaged) {
                assert!(e.to_string().contains(&format!("the write left {left:?}")), "{case}: {e}");
            }
            // The flush error alone says that the file was written.
            if writes.first() == Some(&unflushed) {
                assert!(e.to_string().contains("the items were not moved"), "{case}: {e}");
            }
        }
        let mut t = session();
        t.libraries.set_dir(Some(folder));
        for ((id, session_has), file_has) in [&from, &to].into_iter().zip(in_session).zip(in_files) {
            assert_eq!(names_in(&mut s, id, "charStyles"), session_has, "{case}: {id} in the session");
            assert_eq!(t.libraries.get(id).is_some(), file_has.is_some(), "{case}: the file of {id}");
            if let Some(names) = file_has {
                assert_eq!(names_in(&mut t, id, "charStyles"), names, "{case}: the file of {id}");
            }
        }
    }
}

/// After a move that failed, one of the two libraries that then have a linked graphic has its file: the
/// one it was moved to when the other library's file was damaged, else the one it was in.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_failed_move_leaves_a_linked_graphics_file_with_one_library() {
    use crate::cmd::fileio::{Left, WRITES_LEAVE};
    let (damaged, refused) = (Some(Left::Damaged), Some(Left::Unchanged));
    for (writes, owner) in [(vec![None, damaged], "Client"), (vec![None, refused], "Brand"), (vec![None, refused, refused], "Brand")] {
        let dir = vectorcraft_testkit::TempDir::new("library-linked-move-fails");
        let mut s = session();
        s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
        let r = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
        run(&mut s, "library.create", json!({"name": "Client"}));
        run(&mut s, "library.create", json!({"name": "Brand"}));
        run(&mut s, "select.set", json!({"ids": [r]}));
        let g = run(&mut s, "library.add", json!({"kind": "graphic", "name": "Logo"}))["id"].clone();
        run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "place": "linked"}));
        WRITES_LEAVE.with(|w| w.borrow_mut().extend(&writes));
        let moved = s.execute("library.moveItems", &json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": "Client"}));
        let unused = WRITES_LEAVE.with(|w| std::mem::take(&mut *w.borrow_mut()));
        assert!(moved.is_err() && unused.is_empty(), "{writes:?}: {moved:?}, {unused:?}");
        // The next change of each library writes it.
        for library in ["Client", "Brand"] {
            run(&mut s, "library.createGroup", json!({"library": library, "name": "New"}));
            let text = std::fs::read_to_string(dir.join(format!("{library}.vclibrary"))).unwrap();
            assert_eq!(text.contains("linkedFiles"), library == owner, "{writes:?}: {library}");
        }
    }
}

/// A move that added nothing to the other library, and whose items can't leave theirs, does not write
/// the other file a second time.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_failed_move_that_added_nothing_takes_nothing_back() {
    use crate::cmd::fileio::{Left, WRITES_LEAVE};
    let dir = vectorcraft_testkit::TempDir::new("library-nothing-back");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("A", 1.0)])}));
    WRITES_LEAVE.with(|w| w.borrow_mut().extend([None, Some(Left::Unchanged), Some(Left::Damaged)]));
    let r = s.execute("library.moveItems", &json!({"library": from, "items": [{"kind": "charStyle", "item": "A"}], "to": to}));
    let unused = WRITES_LEAVE.with(|w| std::mem::take(&mut *w.borrow_mut()));
    assert!(r.is_err());
    assert_eq!(unused, [Some(Left::Damaged)], "the third write is not made");
    assert_eq!((names_in(&mut s, &from, "charStyles"), names_in(&mut s, &to, "charStyles")), (vec!["A".into()], vec!["A".into()]));
}

/// A folder that does not answer in time is not known to be flushed: a move leaves the items where
/// they are, and a copy, which takes nothing away, is made.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_move_waits_for_a_folder_known_to_be_flushed() {
    use crate::cmd::fileio::FOLDERS_SILENT;
    for (command, silent, from_has, to_has) in [
        ("library.moveItems", true, vec!["A", "B"], vec!["C"]),
        ("library.moveItems", false, vec!["B"], vec!["C", "A"]),
        ("library.copyItems", true, vec!["A", "B"], vec!["C", "A"]),
    ] {
        let case = format!("{command}, silent: {silent}");
        let dir = vectorcraft_testkit::TempDir::new("library-folder-silent");
        let folder = dir.to_string_lossy().to_string();
        let mut s = session();
        s.libraries.set_dir(Some(folder.clone()));
        let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0), ("B", 2.0)])}));
        let to = import(&mut s, "To", json!({"charStyles": styles(&[("C", 3.0)])}));
        FOLDERS_SILENT.set(silent);
        let r = s.execute(command, &json!({"library": from, "items": [{"kind": "charStyle", "item": "A"}], "to": to}));
        FOLDERS_SILENT.set(false);
        if let Err(e) = &r {
            assert!(e.to_string().contains("the items were not moved"), "{case}: {e}");
        }
        assert_eq!(r.is_err(), silent && command == "library.moveItems", "{case}: {r:?}");
        let mut t = session();
        t.libraries.set_dir(Some(folder));
        for s in [&mut s, &mut t] {
            assert_eq!(names_in(s, &from, "charStyles"), from_has, "{case}");
            assert_eq!(names_in(s, &to, "charStyles"), to_has, "{case}");
        }
    }
}

/// A new library whose file was written, though its folder could not be flushed, is made.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_whose_folder_cannot_be_flushed_is_made() {
    use crate::cmd::fileio::{Left, WRITES_LEAVE};
    let dir = vectorcraft_testkit::TempDir::new("library-create-unflushed");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    WRITES_LEAVE.with(|w| w.borrow_mut().push_back(Some(Left::Written)));
    let made = s.execute("library.create", &json!({"name": "Brand"}));
    WRITES_LEAVE.with(|w| w.borrow_mut().clear());
    let id = made.unwrap()["id"].as_str().unwrap().to_string();
    assert!(s.libraries.get(&id).is_some());
    assert!(dir.join(format!("{id}.vclibrary")).is_file());
}

/// A library whose file could not be read again is not written: the change that makes it too large
/// is undone, and the export is refused.
#[test]
fn a_library_too_large_to_read_again_is_not_written() {
    let dir = std::env::temp_dir().join(format!("vc-libraries-size-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    run(&mut s, "library.create", json!({"name": "Full"}));
    run(&mut s, "library.add", json!({"kind": "fillColor", "color": "#ff0000", "name": "Red"}));
    let file = dir.join("Full.vclibrary");
    let before = std::fs::read(&file).unwrap();
    let max = &crate::cmd::library::MAX_FILE_IN_TEST;
    let usual = max.replace(before.len() as u64);
    let refused = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap_err().to_string();
    let e = refused(&mut s, "library.add", json!({"kind": "fillColor", "color": "#00ff00", "name": "Green"}));
    assert!(e.contains("larger than 512 MB"), "{e}");
    assert_eq!(run(&mut s, "library.get", json!({}))["colors"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    run(&mut s, "library.export", json!({}));
    // Without a folder the library stays small enough to export, too.
    let mut t = session();
    run(&mut t, "library.create", json!({"name": "Full"}));
    run(&mut t, "library.add", json!({"kind": "fillColor", "color": "#ff0000", "name": "Red"}));
    let e = refused(&mut t, "library.add", json!({"kind": "fillColor", "color": "#00ff00", "name": "Green"}));
    assert!(e.contains("larger than 512 MB"), "{e}");
    max.set(before.len() as u64 - 1);
    let e = refused(&mut s, "library.export", json!({}));
    assert!(e.contains("larger than 512 MB"), "{e}");
    max.set(usual);
    let _ = std::fs::remove_dir_all(&dir);
}
