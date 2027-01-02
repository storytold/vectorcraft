//! The Libraries panel's libraries (#745): making, renaming and deleting them, adding graphics,
//! colours and text styles from the selection, using them in another document, and keeping them
//! in files across sessions.

use serde_json::{Value, json};

use crate::*;

include!("support/library.rs");

/// A refused native save leaves both the library's artwork and its save count unchanged.
#[test]
fn oversized_artwork_is_not_added_to_a_library() {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "object.pattern.make", json!({"ids": [id], "name": "Dots", "edit": false}));
    let saves = s.libraries.saves();
    let too_much_art = vectorcraft_format::FormatError::TooMuchArt.to_string();
    for params in [json!({"kind": "graphic", "ids": [id]}), json!({"kind": "fillPattern", "swatch": "Dots"})] {
        let result = vectorcraft_format::with_save_node_budget(0, || s.execute("library.add", &params));
        assert!(result.unwrap_err().to_string().contains(&too_much_art), "{params}");
        let library = s.libraries.get("Brand").unwrap();
        assert!(library.graphics.is_empty() && library.patterns.is_empty());
        assert_eq!(s.libraries.saves(), saves);
    }
}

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

/// A session whose library Zulu has a graphic placed linked and open for editing, beside an empty library
/// Alpha → (session, the graphic's id, its linked file).
#[cfg(not(target_arch = "wasm32"))]
fn linked_in_zulu(dir: &vectorcraft_testkit::TempDir) -> (Session, String, String) {
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    run(&mut s, "library.create", json!({"name": "Alpha"}));
    run(&mut s, "library.create", json!({"name": "Zulu"}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    let g = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id]}))["id"].as_str().unwrap().to_string();
    run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "place": "linked"}));
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let file = std::fs::read_dir(dir.join("Linked Graphics")).unwrap().next().unwrap().unwrap().path();
    (s, g, file.to_string_lossy().to_string())
}

/// The library that has the graphic of linked file `file` in a session that starts now, of the libraries that
/// both have the graphic.
#[cfg(not(target_arch = "wasm32"))]
fn owner_after_restart(dir: &vectorcraft_testkit::TempDir, file: &str) -> String {
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    assert_eq!(graphic(&s, "Alpha").data, graphic(&s, "Zulu").data);
    s.linked_graphic(file).unwrap().unwrap().library
}

/// Moves graphic `item` of `from` to `to` while no library file can be written after that of `to`: the graphic
/// is in both then.
#[cfg(not(target_arch = "wasm32"))]
fn move_refused_after(s: &mut Session, from: &str, item: &str, to: &str) {
    use crate::cmd::fileio::{Left, WRITES_LEAVE};
    let refused = Some(Left::Unchanged);
    WRITES_LEAVE.with(|w| w.borrow_mut().extend([None, refused, refused]));
    let moved = s.execute("library.moveItems", &json!({"library": from, "items": [{"kind": "graphic", "item": item}], "to": to}));
    let unused = WRITES_LEAVE.with(|w| std::mem::take(&mut *w.borrow_mut()));
    assert!(moved.is_err() && unused.is_empty(), "{moved:?}, {unused:?}");
}

/// A move whose files can't be written leaves the link with the library the graphic was in, also after a
/// restart, when the libraries are read in name order.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_failed_move_keeps_the_link_in_its_library_after_a_restart() {
    let dir = vectorcraft_testkit::TempDir::new("library-linked-move-restart");
    let (mut s, g, file) = linked_in_zulu(&dir);
    move_refused_after(&mut s, "Zulu", &g, "Alpha");
    assert_eq!(owner_after_restart(&dir, &file), "Zulu");
}

/// A move that stops before the graphic has left the first library's file leaves the link there; one that is
/// done gives it to the other library, which keeps it when moving the graphic back fails.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_interrupted_move_leaves_the_link_with_one_library() {
    let dir = vectorcraft_testkit::TempDir::new("library-linked-move-interrupted");
    let (mut s, g, file) = linked_in_zulu(&dir);
    let zulu = dir.join("Zulu.vclibrary");
    let before = std::fs::read(&zulu).unwrap();
    let moved = run(&mut s, "library.moveItems", json!({"library": "Zulu", "items": [{"kind": "graphic", "item": g}], "to": "Alpha"}));
    let g = moved["items"][0]["item"].as_str().unwrap().to_string();
    let after = std::fs::read(&zulu).unwrap();
    let mut window = session();
    window.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    assert_eq!(window.linked_graphic(&file).unwrap().unwrap().library, "Alpha");
    std::fs::write(&zulu, before).unwrap();
    assert_eq!(owner_after_restart(&dir, &file), "Zulu", "the files as they were between the two writes");
    assert_eq!(window.linked_graphic(&file).unwrap().unwrap().library, "Zulu", "a window that had the link in Alpha");

    std::fs::write(&zulu, after).unwrap();
    move_refused_after(&mut s, "Alpha", &g, "Zulu");
    assert_eq!(owner_after_restart(&dir, &file), "Alpha");
}

/// A window that has a moved link reads the library it came from again only when that library's file changes, also
/// one with a file name that the app would not give it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_window_reads_the_library_a_link_came_from_once_until_its_file_changes() {
    use crate::cmd::{fileio::FILES_READ, links::test_clock};
    let dir = vectorcraft_testkit::TempDir::new("library-linked-move-source");
    let (_, g, file) = linked_in_zulu(&dir);
    let brand = dir.join("Brand.v2.vclibrary");
    let before = std::fs::read_to_string(dir.join("Zulu.vclibrary")).unwrap().replace("\"Zulu\"", "\"Brand.v2\"");
    std::fs::remove_file(dir.join("Zulu.vclibrary")).unwrap();
    std::fs::write(&brand, &before).unwrap();
    let open = || {
        let mut s = session();
        s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
        s
    };
    let owner = |s: &mut Session| s.linked_graphic(&file).unwrap().unwrap().library;
    run(&mut open(), "library.moveItems", json!({"library": "Brand.v2", "items": [{"kind": "graphic", "item": g}], "to": "Alpha"}));

    let mut window = open();
    let brand_path = brand.to_string_lossy().to_string();
    let mut looks = || {
        FILES_READ.with(|r| r.borrow_mut().clear());
        let library = owner(&mut window);
        (library, FILES_READ.with(|r| r.take()).contains(&brand_path))
    };
    let written = std::fs::metadata(&brand).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let _just_written = test_clock::at(written);
    assert_eq!(looks(), ("Alpha".to_string(), true));
    // From here on, the file's time tells whether it has changed.
    let _later = test_clock::at(written + 60_000);
    assert_eq!(looks(), ("Alpha".to_string(), true), "it was read when it was too new to tell");
    assert_eq!(looks(), ("Alpha".to_string(), false), "it has not changed");
    std::fs::write(&brand, "{").unwrap();
    assert_eq!(looks(), ("Alpha".to_string(), true), "it can't be read");
    assert_eq!(looks(), ("Alpha".to_string(), true), "it is tried again");
    std::fs::write(&brand, &before).unwrap();
    assert_eq!(looks(), ("Brand.v2".to_string(), true));
    assert_eq!(owner(&mut open()), "Brand.v2", "after a restart");

    // Alpha's file still has the link, and a library that comes after both is not read again to compare them.
    run(&mut open(), "library.create", json!({"name": "Zebra"}));
    let zebra = dir.join("Zebra.vclibrary");
    let made = std::fs::metadata(&zebra).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let _later = test_clock::at(made + 60_000);
    let zebra = zebra.to_string_lossy().to_string();
    let mut window = open();
    let looks = [(); 2].map(|()| {
        FILES_READ.with(|r| r.borrow_mut().clear());
        (owner(&mut window), FILES_READ.with(|r| r.take()).contains(&zebra))
    });
    assert_eq!(looks, [("Brand.v2".to_string(), true), ("Brand.v2".to_string(), false)]);
}

/// A window that had a link in a library gives it up when an older copy of that library's file is put back after later
/// moves, whether the link went back to the library it was made in or to another one.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_window_gives_a_link_to_the_newest_claim_when_an_older_library_file_is_put_back() {
    for last in ["Zulu", "Delta"] {
        let dir = vectorcraft_testkit::TempDir::new("library-linked-older-file");
        let (mut s, mut g, file) = linked_in_zulu(&dir);
        for name in ["Client", "Delta"] {
            run(&mut s, "library.create", json!({"name": name}));
        }
        let mut move_on = |from: &str, to: &str| {
            let moved = run(&mut s, "library.moveItems", json!({"library": from, "items": [{"kind": "graphic", "item": g}], "to": to}));
            g = moved["items"][0]["item"].as_str().unwrap().to_string();
        };
        let open = || {
            let mut s = session();
            s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
            s
        };
        let owner = |s: &mut Session| s.linked_graphic(&file).unwrap().unwrap().library;
        move_on("Zulu", "Alpha");
        let alpha = dir.join("Alpha.vclibrary");
        let older = std::fs::read(&alpha).unwrap();
        let mut window = open();
        assert_eq!(owner(&mut window), "Alpha", "{last}");

        move_on("Alpha", "Client");
        move_on("Client", last);
        std::fs::write(&alpha, older).unwrap();
        assert_eq!(owner(&mut window), last, "the window that had it in Alpha");
        assert_eq!(owner(&mut open()), last, "after a restart");
    }
}

/// A later move wins over the claim left by a failed move without rewriting that library.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_later_move_wins_over_the_link_claim_left_by_a_failed_move() {
    let dir = vectorcraft_testkit::TempDir::new("library-linked-move-stale");
    let mut early = session();
    early.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let (mut s, g, file) = linked_in_zulu(&dir);
    move_refused_after(&mut s, "Zulu", &g, "Alpha");
    let alpha = dir.join("Alpha.vclibrary");
    let stale = std::fs::read(&alpha).unwrap();
    run(&mut s, "library.create", json!({"name": "Client"}));
    let moved = run(&mut s, "library.moveItems", json!({"library": "Zulu", "items": [{"kind": "graphic", "item": g}], "to": "Client"}));
    let g = moved["items"][0]["item"].as_str().unwrap();
    assert_eq!(early.linked_graphic(&file).unwrap().unwrap().library, "Client");
    run(&mut s, "library.moveItems", json!({"library": "Client", "items": [{"kind": "graphic", "item": g}], "to": "Zulu"}));
    assert_eq!(owner_after_restart(&dir, &file), "Zulu");
    assert_eq!(std::fs::read(&alpha).unwrap(), stale);
}

/// A window with a cached link sees a move away even when a failed move back leaves the link in both files.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_cached_link_follows_a_move_when_the_move_back_fails() {
    let dir = vectorcraft_testkit::TempDir::new("library-linked-move-cached");
    let (mut s, g, file) = linked_in_zulu(&dir);
    let moved = run(&mut s, "library.moveItems", json!({"library": "Zulu", "items": [{"kind": "graphic", "item": g}], "to": "Alpha"}));
    let g = moved["items"][0]["item"].as_str().unwrap();
    let mut window = session();
    window.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    assert!(!graphic(&window, "Alpha").linked_files.is_empty());

    let moved = run(&mut s, "library.moveItems", json!({"library": "Alpha", "items": [{"kind": "graphic", "item": g}], "to": "Zulu"}));
    let g = moved["items"][0]["item"].as_str().unwrap();
    move_refused_after(&mut s, "Zulu", g, "Alpha");
    assert_eq!(window.linked_graphic(&file).unwrap().unwrap().library, "Zulu");
}

/// Even an unfinished move in an unloaded library can exhaust the count. The next move writes nothing.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_exhausted_link_move_count_leaves_both_libraries_unchanged() {
    let dir = vectorcraft_testkit::TempDir::new("library-linked-move-overflow");
    let (mut s, g, file) = linked_in_zulu(&dir);
    let paths = [dir.join("Zulu.vclibrary"), dir.join("Alpha.vclibrary")];
    let before = paths.each_ref().map(|path| std::fs::read(path).unwrap());
    let mut stale: Value = serde_json::from_slice(&before[0]).unwrap();
    let name = std::path::Path::new(&file).file_name().unwrap().to_str().unwrap();
    stale["linksOwner"] = json!("Unloaded");
    stale["linksMoved"] = json!({(name): {"from": "Zulu", "count": u32::MAX}});
    let bytes = serde_json::to_vec(&stale).unwrap();
    let unloaded = dir.join("Unloaded.vclibrary");
    std::fs::write(&unloaded, &bytes).unwrap();

    let moved = s.execute("library.moveItems", &json!({"library": "Zulu", "items": [{"kind": "graphic", "item": g}], "to": "Alpha"}));
    let error = moved.unwrap_err().to_string();
    assert!(error.contains("move count limit"), "{error}");
    assert_eq!(paths.map(|path| std::fs::read(path).unwrap()), before);
    assert_eq!(std::fs::read(&unloaded).unwrap(), bytes);
}

/// A library file that can't be read can hold a higher count. A linked graphic stays until the file can be read or
/// is gone, and nothing is written; other items move.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_linked_graphic_does_not_move_while_a_library_file_cannot_be_read() {
    let dir = vectorcraft_testkit::TempDir::new("library-linked-move-unread");
    let (mut s, g, file) = linked_in_zulu(&dir);
    let id = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 0, "width": 10, "height": 30}))["id"].clone();
    let plain = run(&mut s, "library.add", json!({"library": "Zulu", "kind": "graphic", "ids": [id]}))["id"].clone();
    let paths = [dir.join("Zulu.vclibrary"), dir.join("Alpha.vclibrary")];
    let before = paths.each_ref().map(|path| std::fs::read(path).unwrap());
    let unread = dir.join("Unread.vclibrary");
    std::fs::write(&unread, b"not a library").unwrap();
    // A folder is no library, whatever its name.
    std::fs::create_dir(dir.join("Backup.vclibrary")).unwrap();

    let moving = |item: &Value| json!({"library": "Zulu", "items": [{"kind": "graphic", "item": item}], "to": "Alpha"});
    let error = s.execute("library.moveItems", &moving(&json!(g))).unwrap_err().to_string();
    assert!(error.contains("Unread.vclibrary` can't be read"), "{error}");
    assert_eq!(paths.map(|path| std::fs::read(path).unwrap()), before);
    run(&mut s, "library.moveItems", moving(&plain));

    std::fs::remove_file(&unread).unwrap();
    run(&mut s, "library.moveItems", moving(&json!(g)));
    assert_eq!(s.linked_graphic(&file).unwrap().unwrap().library, "Alpha");
}

/// While the library folder is away, a linked graphic stays with its library and the folder is not made
/// again: a library file in it can hold a higher count.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_linked_graphic_does_not_move_while_the_library_folder_is_missing() {
    let parent = vectorcraft_testkit::TempDir::new("library-linked-move-missing");
    let dir = vectorcraft_testkit::TempDir::new("library-linked-move-missing-folder");
    let (mut s, g, file) = linked_in_zulu(&dir);
    let away = parent.join("away");
    std::fs::rename(&*dir, &away).unwrap();

    run(&mut s, "document.save", json!({}));
    let placing = json!({"library": "Zulu", "kind": "graphic", "item": g, "place": "linked"});
    let error = s.execute("library.use", &placing).unwrap_err().to_string();
    assert!(error.contains("the library's file is gone"), "{error}");
    let moving = json!({"library": "Zulu", "items": [{"kind": "graphic", "item": g}], "to": "Alpha"});
    let error = s.execute("library.moveItems", &moving).unwrap_err().to_string();
    assert!(error.contains(&format!("while `{}` can't be read", dir.to_string_lossy())), "{error}");
    assert!(!dir.exists());

    std::fs::rename(&away, &*dir).unwrap();
    assert_eq!(s.linked_graphic(&file).unwrap().unwrap().library, "Zulu");
    run(&mut s, "library.moveItems", moving);
    assert_eq!(s.linked_graphic(&file).unwrap().unwrap().library, "Alpha");
}

/// A save whose linked file is overwritten only in part warns that the file is damaged, and a save without
/// changes writes it whole.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_linked_file_damaged_by_a_save_is_written_by_the_next_one() {
    use crate::cmd::fileio::{Left, WRITES_LEAVE};
    let dir = vectorcraft_testkit::TempDir::new("library-linked-damaged");
    let (mut s, _, file) = linked_in_zulu(&dir);
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    // The library's file is written first.
    WRITES_LEAVE.with(|w| w.borrow_mut().extend([None, Some(Left::Damaged)]));
    let saved = run(&mut s, "document.save", json!({}));
    let unused = WRITES_LEAVE.with(|w| std::mem::take(&mut *w.borrow_mut()));
    assert!(unused.is_empty(), "{unused:?}");
    let warnings = saved["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{saved}");
    assert!(warnings[0].as_str().unwrap().contains("is damaged"), "{saved}");
    let art = vectorcraft_format::base64_decode(&graphic(&s, "Zulu").data).unwrap();
    assert_ne!(std::fs::read(&file).unwrap(), art);
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([]));
    assert_eq!(std::fs::read(&file).unwrap(), art);
}

/// Another window with the libraries in `dir` does `change` between the next save of a graphic on this thread and the
/// look at its linked files.
#[cfg(not(target_arch = "wasm32"))]
fn before_the_linked_files(dir: &vectorcraft_testkit::TempDir, change: impl FnOnce(&mut Session) + 'static) {
    let folder = dir.to_string_lossy().to_string();
    during_the_next_save(move || {
        during_the_next_save(move || {
            let mut t = session();
            t.libraries.set_dir(Some(folder));
            change(&mut t);
        });
    });
}

/// A linked file keeps the newer art that another window saves between this window's save of the graphic and its look at
/// the linked files.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_linked_file_keeps_the_art_saved_by_the_next_window() {
    use std::{cell::Cell, rc::Rc};

    let dir = vectorcraft_testkit::TempDir::new("library-linked-next-window");
    let (mut s, g, file) = linked_in_zulu(&dir);
    let before = std::fs::read(&file).unwrap();
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));

    let linked = file.clone();
    let newer = Rc::new(Cell::new(Vec::new()));
    let noted = Rc::clone(&newer);
    before_the_linked_files(&dir, move |t| {
        run(t, "library.editGraphic", json!({"library": "Zulu", "item": g}));
        run(t, "shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20}));
        assert_eq!(run(t, "document.save", json!({}))["warnings"], json!([]));
        let bytes = std::fs::read(linked).unwrap();
        assert_eq!(bytes, vectorcraft_format::base64_decode(&graphic(t, "Zulu").data).unwrap());
        noted.set(bytes);
    });
    run(&mut s, "document.save", json!({}));
    let newer = newer.take();
    assert_ne!(newer, before);
    assert_eq!(std::fs::read(&file).unwrap(), newer);
}

/// A linked file gets the new art of its graphic, also when another window gave the graphic another name between the
/// save and the look at the linked files.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_graphic_renamed_by_the_next_window_has_its_new_art_in_the_linked_file() {
    let dir = vectorcraft_testkit::TempDir::new("library-linked-renamed");
    let (mut s, g, file) = linked_in_zulu(&dir);
    let before = std::fs::read(&file).unwrap();
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    before_the_linked_files(&dir, move |t| {
        run(t, "library.renameItem", json!({"library": "Zulu", "kind": "graphic", "item": g, "name": "Mark"}));
    });
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([]));

    let mut t = session();
    t.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let saved = graphic(&t, "Zulu");
    assert_eq!(saved.name, "Mark");
    let art = vectorcraft_format::base64_decode(&saved.data).unwrap();
    assert_ne!(art, before);
    assert_eq!(std::fs::read(&file).unwrap(), art);
}

/// While another window has its turn, a linked file without the art of its graphic stays as it is: saving the graphic
/// has a warning, and placing it linked is an error. A linked file that has the art is placed.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_linked_file_is_written_only_in_a_turn() {
    use crate::script::files::{WHILE_GRANTS_LOCKED, lock_store};
    let dir = vectorcraft_testkit::TempDir::new("library-linked-turn");
    let (mut s, g, file) = linked_in_zulu(&dir);
    let art = std::fs::read(&file).unwrap();
    let placing = json!({"library": "Zulu", "kind": "graphic", "item": g, "place": "linked"});
    let mut t = session();
    t.libraries.set_dir(Some(dir.to_string_lossy().to_string()));

    let turn = lock_store(&dir.join("libraries")).unwrap();
    WHILE_GRANTS_LOCKED.set(Some(Box::new(|| {})));
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([]));
    run(&mut t, "library.use", placing.clone());
    std::fs::write(&file, "other art").unwrap();
    let saved = run(&mut s, "document.save", json!({}));
    let warnings = saved["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{saved}");
    assert!(warnings[0].as_str().unwrap().contains("another window is saving"), "{saved}");
    let e = t.execute("library.use", &placing).unwrap_err().to_string();
    assert!(e.contains("another window is saving"), "{e}");
    assert_eq!(std::fs::read(&file).unwrap(), b"other art");

    drop(turn);
    WHILE_GRANTS_LOCKED.set(None);
    run(&mut t, "library.use", placing);
    assert_eq!(std::fs::read(&file).unwrap(), art);
    std::fs::write(&file, "other art").unwrap();
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([]));
    assert_eq!(std::fs::read(&file).unwrap(), art);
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

/// Another window does `change` the next time that a save on this thread asks whether it may replace a library file, or
/// write the linked files of a graphic.
#[cfg(not(target_arch = "wasm32"))]
fn during_the_next_save(change: impl FnOnce() + 'static) {
    crate::cmd::library::BEFORE_FILE_CHECK.set(Some(Box::new(change)));
}

/// A library file that another window writes while this one saves the library stays, and so does the library here.
/// The next try has the changes of both.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_file_written_during_a_save_stays() {
    let dir = vectorcraft_testkit::TempDir::new("library-written-meanwhile");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let id = import(&mut s, "Brand", json!({"charStyles": styles(&[("A", 1.0)])}));
    let file = dir.join(format!("{id}.vclibrary"));
    let theirs = json!({"name": "Brand", "charStyles": styles(&[("A", 1.0), ("B", 2.0)])}).to_string();
    let written = (file.clone(), theirs.clone());
    during_the_next_save(move || std::fs::write(written.0, written.1).unwrap());
    let group = json!({"library": id, "name": "New"});
    let e = s.execute("library.createGroup", &group).unwrap_err().to_string();
    assert!(e.contains("try again"), "{e}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), theirs);
    assert!(s.libraries.get(&id).unwrap().groups.is_empty());

    run(&mut s, "library.createGroup", group);
    let mut t = session();
    t.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    assert_eq!(names_in(&mut t, &id, "charStyles"), ["A", "B"]);
    assert_eq!(t.libraries.get(&id).unwrap().groups.len(), 1);
}

/// Where the folder refuses the rename, the library is copied into its file in the same turn. The file is compared again
/// right before that.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_file_overwritten_in_place_is_compared_again() {
    let dir = vectorcraft_testkit::TempDir::new("library-in-place");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let id = import(&mut s, "Brand", json!({"charStyles": styles(&[("A", 1.0)])}));
    let file = dir.join(format!("{id}.vclibrary"));
    vectorcraft_format::refuse_next_rename();
    run(&mut s, "library.createGroup", json!({"library": id, "name": "First"}));
    let mut library: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(library["groups"][0]["name"], "First");

    library["name"] = json!("Client");
    let theirs = serde_json::to_vec(&library).unwrap();
    let written = (file.clone(), theirs.clone());
    vectorcraft_format::refuse_next_rename();
    during_the_next_save(move || during_the_next_save(move || std::fs::write(written.0, written.1).unwrap()));
    let e = s.execute("library.createGroup", &json!({"library": id, "name": "Second"})).unwrap_err().to_string();
    assert!(e.contains("while it was saved"), "{e}");
    assert_eq!(std::fs::read(&file).unwrap(), theirs);
}

/// Where no lock file can be taken, a library is not saved: without the turn, a file that another window writes
/// meanwhile could be overwritten. The save is refused with what to do, and the file stays as that window wrote it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_is_not_saved_without_a_lock_file() {
    let dir = vectorcraft_testkit::TempDir::new("library-no-lock-file");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    run(&mut s, "library.createGroup", json!({"library": "Brand", "name": "First"}));
    let file = dir.join("Brand.vclibrary");
    let mut library: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(library["groups"][0]["name"], "First");
    let _ = std::fs::remove_file(dir.join("libraries.lock"));
    std::fs::create_dir(dir.join("libraries.lock")).unwrap();

    library["name"] = json!("Client");
    let theirs = serde_json::to_vec(&library).unwrap();
    let written = (file.clone(), theirs.clone());
    during_the_next_save(move || std::fs::write(written.0, written.1).unwrap());
    let group = json!({"library": "Brand", "name": "Second"});
    let e = s.execute("library.createGroup", &group).unwrap_err().to_string();
    assert!(e.contains("can't be locked") && e.contains("try again"), "{e}");
    assert_eq!(std::fs::read(&file).unwrap(), theirs);
}

/// Where no lock file can be taken, a library is not deleted either, and its file stays as it is.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_is_not_deleted_without_a_lock_file() {
    let dir = vectorcraft_testkit::TempDir::new("library-no-lock-delete");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let file = dir.join("Brand.vclibrary");
    let before = std::fs::read(&file).unwrap();
    let _ = std::fs::remove_file(dir.join("libraries.lock"));
    std::fs::create_dir(dir.join("libraries.lock")).unwrap();
    let e = s.execute("library.delete", &json!({"library": "Brand"})).unwrap_err().to_string();
    assert!(e.contains("can't be locked"), "{e}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert!(s.libraries.get("Brand").is_some());
}

/// Where the folder of a library is gone, the library is not deleted: this window can't take its turn, and another
/// window could make its file meanwhile, which a delete would then remove unseen. Nothing is made or removed.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_is_not_deleted_while_its_folder_is_missing() {
    let dir = vectorcraft_testkit::TempDir::new("library-no-folder-delete");
    let folder = dir.join("libraries");
    std::fs::create_dir(&folder).unwrap();
    let mut s = session();
    s.libraries.set_dir(Some(folder.to_string_lossy().into_owned()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    std::fs::remove_dir_all(&folder).unwrap();
    let e = s.execute("library.delete", &json!({"library": "Brand"})).unwrap_err().to_string();
    assert!(e.contains("folder is missing") && e.contains("nothing was changed"), "{e}");
    assert!(!folder.exists());
    assert!(s.libraries.get("Brand").is_some());
}

/// A library file that is there but can't be read is not deleted: it may hold a library that is still valid. A
/// file that is read and is not a library is deleted when asked, as it always was.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_file_that_cannot_be_read_is_not_deleted() {
    let dir = vectorcraft_testkit::TempDir::new("library-unreadable-delete");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let file = dir.join("Brand.vclibrary");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let e = s.execute("library.delete", &json!({"library": "Brand"})).unwrap_err().to_string();
    assert!(e.contains("can't be read") && e.contains("its file stays"), "{e}");
    assert!(file.is_dir());
    assert!(s.libraries.get("Brand").is_some());
}

/// A file that is read and is not a library is deleted when asked.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_file_that_is_not_a_library_is_deleted_when_asked() {
    let dir = vectorcraft_testkit::TempDir::new("library-malformed-delete");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let file = dir.join("Brand.vclibrary");
    std::fs::write(&file, b"{").unwrap();
    run(&mut s, "library.delete", json!({"library": "Brand"}));
    assert!(!file.exists());
}

/// A library file whose first read fails for a moment is not deleted while it may hold a library, though the next read
/// finds one: the deletion can't tell what the first read would have found. A file that is read and is not a library
/// is deleted when asked, as it always was.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_whose_first_read_fails_is_kept_unless_its_file_is_not_a_library() {
    use crate::cmd::library::FAILING_READS;

    let dir = vectorcraft_testkit::TempDir::new("library-transient-delete");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let file = dir.join("Brand.vclibrary");
    let library = std::fs::read(&file).unwrap();
    FAILING_READS.with(|n| n.set(1));
    let e = s.execute("library.delete", &json!({"library": "Brand"})).unwrap_err().to_string();
    FAILING_READS.with(|n| n.set(0));
    assert!(e.contains("can't be read") && e.contains("its file stays"), "{e}");
    assert_eq!(std::fs::read(&file).unwrap(), library);
    assert!(s.libraries.get("Brand").is_some());
    std::fs::write(&file, b"{").unwrap();
    FAILING_READS.with(|n| n.set(1));
    let deleted = s.execute("library.delete", &json!({"library": "Brand"}));
    FAILING_READS.with(|n| n.set(0));
    deleted.unwrap();
    assert!(!file.exists());
    assert!(s.libraries.get("Brand").is_none());
}

/// A library file that is read, but whose library can't be built here for want of memory, is not deleted: it may hold
/// a library that is still valid. A byte more than this window wrote makes the file one it doesn't know.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_library_file_too_large_to_build_for_want_of_memory_is_not_deleted() {
    use crate::cmd::library::MAX_FILE_IN_TEST;
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

    let dir = vectorcraft_testkit::TempDir::new("library-unbuildable-delete");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let file = dir.join("Brand.vclibrary");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.push(b'\n');
    std::fs::write(&file, &bytes).unwrap();
    let len = bytes.len() as u64;
    let usual = MAX_FILE_IN_TEST.replace(1);
    // Room to read the file, and not to build the library its values make.
    let deleted = with_free(Some(SPARE_MEMORY + 2 * len), None, || s.execute("library.delete", &json!({"library": "Brand"})));
    MAX_FILE_IN_TEST.set(usual);
    let e = deleted.unwrap_err().to_string();
    assert!(e.contains("its file stays"), "{e}");
    assert!(file.exists());
    assert!(s.libraries.get("Brand").is_some());
}

/// One deletion whose memory allowance passes and then refuses, as free memory goes away between two checks of
/// one classification, keeps a valid library: the refusal is never taken for bytes that hold no library, and the
/// bytes stay exactly as they were. Bytes that hold no library are covered by
/// `a_library_whose_first_read_fails_is_kept_unless_its_file_is_not_a_library`.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_memory_check_that_passes_then_refuses_in_one_delete_keeps_a_valid_library() {
    use crate::cmd::library::{FAILING_READS, MAX_FILE_IN_TEST, PARSES_PASSES};
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

    let dir = vectorcraft_testkit::TempDir::new("library-pass-then-refuse-delete");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let file = dir.join("Brand.vclibrary");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.push(b'\n');
    std::fs::write(&file, &bytes).unwrap();
    let len = bytes.len() as u64;
    let usual = MAX_FILE_IN_TEST.replace(1);
    // The first read fails for a moment, so the deletion checks the file again: that check's allowance passes
    // once and would refuse a second time, which a classification that checks twice would take for no library.
    FAILING_READS.with(|n| n.set(1));
    PARSES_PASSES.with(|n| n.set(Some(1)));
    let deleted = with_free(Some(SPARE_MEMORY + 100 * len), None, || s.execute("library.delete", &json!({"library": "Brand"})));
    PARSES_PASSES.with(|n| n.set(None));
    FAILING_READS.with(|n| n.set(0));
    MAX_FILE_IN_TEST.set(usual);
    assert!(deleted.unwrap_err().to_string().contains("its file stays"));
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    assert!(s.libraries.get("Brand").is_some());
}

/// A new library does not replace the file that another window makes under its name meanwhile.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_new_library_leaves_a_file_made_during_its_save() {
    let dir = vectorcraft_testkit::TempDir::new("library-made-meanwhile");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let file = dir.join("Brand.vclibrary");
    let made = file.clone();
    during_the_next_save(move || std::fs::write(made, b"{}").unwrap());
    let brand = json!({"name": "Brand"});
    assert!(s.execute("library.create", &brand).unwrap_err().to_string().contains("try again"));
    assert_eq!(std::fs::read(&file).unwrap(), b"{}");
    assert!(s.libraries.all().is_empty());
    assert_eq!(run(&mut s, "library.create", brand)["id"], "Brand 2");
}

/// Items whose library another window saves during the move stay there, and leave the library they were moved to.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_move_out_of_a_library_written_meanwhile_is_taken_back() {
    let dir = vectorcraft_testkit::TempDir::new("library-moved-meanwhile");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("C", 3.0)])}));
    let file = dir.join(format!("{from}.vclibrary"));
    let theirs = json!({"name": "From", "charStyles": styles(&[("A", 1.0), ("B", 2.0)])}).to_string();
    // The library the items go to is saved first.
    during_the_next_save(move || during_the_next_save(move || std::fs::write(file, theirs).unwrap()));
    let params = json!({"library": from, "items": [{"kind": "charStyle", "item": "A"}], "to": to});
    let in_files = || {
        let mut t = session();
        t.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
        [&from, &to].map(|id| names_in(&mut t, id, "charStyles").join(" "))
    };
    assert!(s.execute("library.moveItems", &params).unwrap_err().to_string().contains("try again"));
    assert_eq!(in_files(), ["A B", "C"]);
    run(&mut s, "library.moveItems", params);
    assert_eq!(in_files(), ["B", "C A"]);
}

/// When another window saves both libraries of a move meanwhile, the item stays in both, with that window's changes.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_failed_move_keeps_items_in_both_libraries_written_meanwhile() {
    let dir = vectorcraft_testkit::TempDir::new("library-move-both-written");
    let folder = dir.to_string_lossy().into_owned();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("C", 3.0)])}));
    let source = dir.join(format!("{from}.vclibrary"));
    let destination = dir.join(format!("{to}.vclibrary"));
    let theirs = json!({"name": "From", "charStyles": styles(&[("A", 1.0), ("B", 2.0)])}).to_string();
    let written = (source.clone(), theirs.clone());
    during_the_next_save(move || {
        during_the_next_save(move || {
            std::fs::write(written.0, written.1).unwrap();
            during_the_next_save(move || {
                let mut library: Value = serde_json::from_slice(&std::fs::read(&destination).unwrap()).unwrap();
                library["name"] = json!("Client");
                std::fs::write(destination, serde_json::to_vec(&library).unwrap()).unwrap();
            });
        });
    });
    let params = json!({"library": from, "items": [{"kind": "charStyle", "item": "A"}], "to": to});
    let e = s.execute("library.moveItems", &params).unwrap_err().to_string();
    assert!(e.contains("while it was saved"), "{e}");
    assert_eq!(std::fs::read_to_string(source).unwrap(), theirs);

    let mut t = session();
    t.libraries.set_dir(Some(folder));
    assert_eq!(t.libraries.get(&to).unwrap().name, "Client");
    assert_eq!(names_in(&mut t, &from, "charStyles"), ["A", "B"]);
    assert_eq!(names_in(&mut t, &to, "charStyles"), ["C", "A"]);
}

/// A window that saves or deletes a library waits for the turn of another one to end, and then sees what that one
/// saved, also when the library's file was gone. While the turn goes on, nothing is written or deleted.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn windows_take_turns_to_save_and_delete_a_library() {
    use crate::script::files::{WHILE_GRANTS_LOCKED, lock_store};
    let theirs = json!({"name": "Brand", "charStyles": styles(&[("A", 1.0), ("B", 2.0)])}).to_string();
    let (save, delete) = (("library.createGroup", "while it was saved"), ("library.delete", "delete it again"));
    for ((command, error), gone) in [(save, false), (save, true), (delete, false), (delete, true)] {
        let dir = vectorcraft_testkit::TempDir::new("library-turns");
        let mut s = session();
        s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
        let id = import(&mut s, "Brand", json!({"charStyles": styles(&[("A", 1.0)])}));
        let (file, library) = (dir.join(format!("{id}.vclibrary")), json!({"library": id}));
        if gone {
            std::fs::remove_file(&file).unwrap();
        }
        let before = std::fs::read(&file).ok();
        let mut turn = Some(lock_store(&dir.join("libraries")).unwrap());
        WHILE_GRANTS_LOCKED.set(Some(Box::new(|| {})));
        let e = s.execute(command, &library).unwrap_err().to_string();
        assert!(e.contains("another window is saving"), "{command}: {e}");
        assert_eq!(std::fs::read(&file).ok(), before, "{command}");

        let written = (file.clone(), theirs.clone());
        WHILE_GRANTS_LOCKED.set(Some(Box::new(move || {
            std::fs::write(&written.0, &written.1).unwrap();
            drop(turn.take());
        })));
        let e = s.execute(command, &library).unwrap_err().to_string();
        WHILE_GRANTS_LOCKED.set(None);
        assert!(e.contains(error), "{command}: {e}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), theirs, "{command}");
        run(&mut s, command, library);
        assert_eq!(file.exists(), command != "library.delete");
    }
}

/// Saving through a symbolic link takes a turn in the target file's folder.
#[cfg(unix)]
#[test]
fn a_library_link_uses_the_turn_of_its_target_folder() {
    use crate::script::files::{WHILE_GRANTS_LOCKED, lock_store};
    let dir = vectorcraft_testkit::TempDir::new("library-link-turn");
    let elsewhere = vectorcraft_testkit::TempDir::new("library-link-target");
    let file = elsewhere.join("Shared.vclibrary");
    let before = br#"{"name":"Brand"}"#;
    std::fs::write(&file, before).unwrap();
    std::os::unix::fs::symlink(&file, dir.join("Brand.vclibrary")).unwrap();

    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let turn = lock_store(&elsewhere.join("libraries")).unwrap();
    let group = json!({"library": "Brand", "name": "New"});
    WHILE_GRANTS_LOCKED.set(Some(Box::new(|| {})));
    let result = s.execute("library.createGroup", &group);
    WHILE_GRANTS_LOCKED.set(None);
    let e = result.unwrap_err().to_string();
    assert!(e.contains("another window is saving"), "{e}");
    assert_eq!(std::fs::read(&file).unwrap(), before);

    drop(turn);
    run(&mut s, "library.createGroup", group);
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["groups"][0]["name"], "New");
    assert!(!dir.join("libraries.lock").exists());
}

/// A library file that a save here left damaged is written again by the next one, that of an edited graphic too.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_file_damaged_by_a_save_is_written_by_the_next_one() {
    use crate::cmd::fileio::{Left, WRITES_LEAVE};
    let dir = vectorcraft_testkit::TempDir::new("library-damaged-here");
    let (mut s, ..) = linked_in_zulu(&dir);
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    WRITES_LEAVE.with(|w| w.borrow_mut().push_back(Some(Left::Damaged)));
    let e = s.execute("document.save", &json!({})).unwrap_err().to_string();
    assert!(e.contains("the write left Damaged"), "{e}");
    let mut t = session();
    t.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    assert!(t.libraries.get("Zulu").is_none(), "the file can't be read");
    run(&mut s, "document.save", json!({}));
    t.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    assert_eq!(graphic(&t, "Zulu"), graphic(&s, "Zulu"));
}

/// A new linked file that was written, though its folder could not be flushed, is placed. One that was not
/// written whole does not stay.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_new_linked_file_is_placed_or_removed_after_a_failed_write() {
    use crate::cmd::fileio::{Left, WRITES_LEAVE};
    for left in [Left::Written, Left::Damaged, Left::Unchanged] {
        let dir = vectorcraft_testkit::TempDir::new("library-linked-unflushed");
        let mut s = session();
        s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
        run(&mut s, "library.create", json!({"name": "Brand"}));
        let id = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
        let g = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id]}))["id"].clone();
        WRITES_LEAVE.with(|w| w.borrow_mut().push_back(Some(left)));
        let placed = s.execute("library.use", &json!({"kind": "graphic", "item": g, "place": "linked"}));
        WRITES_LEAVE.with(|w| w.borrow_mut().clear());
        let written = left == Left::Written;
        assert_eq!(placed.is_ok(), written, "{left:?}: {placed:?}");
        let files = std::fs::read_dir(dir.join("Linked Graphics")).unwrap().count();
        let named = s.libraries.get("Brand").unwrap().graphics[0].linked_files.len();
        assert_eq!((files, named), (usize::from(written), usize::from(written)), "{left:?}");
    }
}

/// A library whose file could not be read again is not written: the change that makes it too large
/// for the free memory is undone, and the export is refused. With the memory for it, a library longer
/// than one chunk is saved, exported, imported and read again.
#[test]
fn a_library_too_large_to_read_again_is_not_written() {
    use crate::cmd::library::FILE_TEXT_BUILDS;
    use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};
    let no_memory = SourceError::Memory.to_string();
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
    let refused = |s: &mut Session, id: &str, p: Value| with_free(Some(SPARE_MEMORY), None, || s.execute(id, &p)).unwrap_err().to_string();
    let e = refused(&mut s, "library.add", json!({"kind": "fillColor", "color": "#00ff00", "name": "Green"}));
    assert!(e.contains(&no_memory), "{e}");
    assert_eq!(run(&mut s, "library.get", json!({}))["colors"].as_array().unwrap().len(), 1);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    run(&mut s, "library.export", json!({}));
    // Without a folder the library stays small enough to export, too.
    let mut t = session();
    run(&mut t, "library.create", json!({"name": "Full"}));
    run(&mut t, "library.add", json!({"kind": "fillColor", "color": "#ff0000", "name": "Red"}));
    let e = refused(&mut t, "library.add", json!({"kind": "fillColor", "color": "#00ff00", "name": "Green"}));
    assert!(e.contains(&no_memory), "{e}");
    max.set(before.len() as u64 - 1);
    let builds = FILE_TEXT_BUILDS.get();
    let e = refused(&mut s, "library.export", json!({}));
    assert!(e.contains(&no_memory), "{e}");
    assert_eq!(FILE_TEXT_BUILDS.get(), builds);
    let e = refused(&mut t, "library.import", json!({"path": file}));
    assert!(e.contains(&no_memory), "{e}");
    with_free(Some(SPARE_MEMORY + (1 << 20)), None, || {
        for session in [&mut s, &mut t] {
            run(session, "library.add", json!({"kind": "fillColor", "color": "#00ff00", "name": "Green"}));
        }
        run(&mut s, "library.export", json!({}));
        assert_eq!(run(&mut t, "library.import", json!({"path": file}))["colors"], 2);
        let mut again = session();
        again.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
        assert_eq!(run(&mut again, "library.get", json!({}))["colors"].as_array().unwrap().len(), 2);
        // A list of 10,000 numbers takes more memory than there is, though its text is 20 KB. The same
        // text in a string does not.
        let list = vec!["0"; 10_000].join(",");
        let mut import = |more: String| t.execute("library.import", &json!({"data": format!(r#"{{"name": "\"Many", "more": {more}}}"#)}));
        let e = import(format!("[{list}]")).unwrap_err().to_string();
        assert!(e.contains(&no_memory), "{e}");
        assert_eq!(import(format!(r#""{list}""#)).unwrap()["name"], "\"Many");
    });
    max.set(usual);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[cfg(not(target_family = "wasm"))]
fn base64_library_import_needs_room_for_decoding() {
    use crate::cmd::library::MAX_FILE_IN_TEST;
    use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};

    let mut s = session();
    let text = json!({"name": "Brand", "padding": "x".repeat(32 << 10)}).to_string();
    let len = text.len() as u64;
    let b64 = json!({"dataBase64": vectorcraft_format::base64_encode(text.as_bytes())});
    let plain = json!({"data": text});
    let usual = MAX_FILE_IN_TEST.replace(1024);
    // This leaves room to parse the borrowed text but falls one byte short of the allowance
    // for decoding the base64 and reading the library.
    let enough = SPARE_MEMORY + 2 * len;
    let refused = with_free(Some(enough - 1), None, || s.execute("library.import", &b64));
    let borrowed = with_free(Some(enough - 1), None, || s.execute("library.import", &plain));
    let decoded = with_free(Some(enough), None, || s.execute("library.import", &b64));
    MAX_FILE_IN_TEST.set(usual);

    assert!(refused.unwrap_err().to_string().contains(&SourceError::Memory.to_string()));
    assert_eq!(borrowed.unwrap()["name"], "Brand");
    assert_eq!(decoded.unwrap()["name"], "Brand (2)");
}
