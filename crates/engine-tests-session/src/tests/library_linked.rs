//! Library graphics placed linked (`library.use` with `place: "linked"`): the link follows its graphic,
//! and no other graphic takes it over.
#![cfg(not(target_arch = "wasm32"))]

use std::path::PathBuf;

use serde_json::{Value, json};
use vectorcraft_testkit::TempDir;

use crate::file_access::{AutomationRoots, confine};
use crate::*;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// A session with an empty document, over the libraries in `dir`.
fn session(dir: &TempDir) -> Session {
    let mut s = Session::new();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    s
}

/// A square of `size` added to the current library as `name` → the graphic's id.
fn add(s: &mut Session, name: &str, size: f64) -> String {
    let id = run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": size, "height": size}))["id"].clone();
    run(s, "select.set", json!({"ids": [id]}));
    let g = run(s, "library.add", json!({"kind": "graphic", "name": name}))["id"].as_str().unwrap().to_string();
    run(s, "edit.clear", json!({"ids": [id]}));
    g
}

/// A session whose library Brand holds the graphic Logo, placed linked in its document.
fn placed(dir: &TempDir) -> (Session, String) {
    let mut s = session(dir);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let g = add(&mut s, "Logo", 20.0);
    run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "place": "linked", "center": [100, 90]}));
    (s, g)
}

/// The files of linked graphics.
fn files(dir: &TempDir) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir.join("Linked Graphics")) else { return vec![] };
    entries.map(|e| e.unwrap().path()).collect()
}

/// The status of the one link of the active document.
fn status(s: &mut Session) -> String {
    let list = run(s, "links.list", json!({}));
    let links = list["links"].as_array().unwrap();
    assert_eq!(links.len(), 1, "{links:?}");
    links[0]["status"].as_str().unwrap().to_string()
}

/// The bounds of the one object of the active document.
fn bounds(s: &Session) -> craft_geom::Rect {
    let d = &s.doc().unwrap().doc;
    let objects = d.layers[0].children().unwrap();
    assert_eq!(objects.len(), 1);
    objects[0].geometric_bounds().unwrap()
}

/// The key of the file's content that the one object of the active document shows.
fn content(s: &Session) -> String {
    match &s.doc().unwrap().doc.layers[0].children().unwrap()[0].kind {
        vectorcraft_doc::NodeKind::PlacedDocument(p) => p.key.to_string(),
        other => panic!("not a placed document: {other:?}"),
    }
}

/// Graphic `item` of `library` made wider and saved, the document in front before in front again.
fn widen(s: &mut Session, library: &str, item: &str) -> Value {
    let front = s.active_index().unwrap();
    run(s, "library.editGraphic", json!({"library": library, "item": item}));
    run(s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    let saved = run(s, "document.save", json!({}));
    s.set_active(front);
    saved
}

#[test]
fn a_linked_graphic_shows_the_librarys_edits_after_an_update() {
    let dir = TempDir::new("library-linked-edit");
    let (mut s, g) = placed(&dir);
    let before = bounds(&s);
    let shown = content(&s);
    assert!((before.center() - craft_geom::Point::new(100.0, 90.0)).hypot() < 0.01, "{before:?}");
    assert_eq!(status(&mut s), "ok");
    let name = s.doc().unwrap().doc.layers[0].children().unwrap()[0].name.clone();
    assert_eq!(name.as_deref(), Some("Logo"));

    let saved = widen(&mut s, "Brand", &g);
    assert_eq!(saved["warnings"], json!([]));
    assert_eq!(status(&mut s), "modified");
    assert_eq!(content(&s), shown, "the art changes with an update only");
    run(&mut s, "links.update", json!({}));
    assert_eq!(status(&mut s), "ok");
    assert_ne!(content(&s), shown);
    assert_eq!(bounds(&s), before, "an updated link keeps its bounds");

    // A second placement shares the file.
    run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "place": "linked"}));
    assert_eq!(files(&dir).len(), 1);
}

/// Typing in progress is an undo step of its own before a graphic is placed linked.
#[test]
fn placing_linked_leaves_the_typing_its_own_step() {
    let dir = TempDir::new("library-linked-typing");
    let mut s = session(&dir);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let g = add(&mut s, "Logo", 20.0);
    let before = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Typing").unwrap();
    s.preview("artboard.rename", &json!({"index": 0, "name": "Typed"})).unwrap();
    run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "place": "linked"}));
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 2);
    run(&mut s, "edit.undo", json!({}));
    let d = s.doc().unwrap();
    assert!(d.doc.layers[0].children().unwrap().is_empty(), "the graphic is taken back");
    assert_eq!(d.doc.artboards[0].name, "Typed");
}

#[test]
fn placing_linked_is_one_undo_step() {
    let dir = TempDir::new("library-linked-undo");
    let (mut s, _) = placed(&dir);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.layers[0].children().unwrap().is_empty());
}

/// A new session finds the graphic's file again after a rename and a move, and a deletion leaves the link
/// missing: a new graphic that takes the name and the id gets a file of its own.
#[test]
fn a_link_follows_its_graphic_until_the_graphic_is_deleted() {
    let dir = TempDir::new("library-linked-follow");
    let (mut s, g) = placed(&dir);
    let drawing = dir.join("drawing.vectorcraft").to_string_lossy().to_string();
    run(&mut s, "document.save", json!({"path": drawing}));

    let mut s = session(&dir);
    run(&mut s, "library.create", json!({"name": "Client"}));
    run(&mut s, "library.renameItem", json!({"library": "Brand", "kind": "graphic", "item": g, "name": "Mark"}));
    let moved = run(&mut s, "library.moveItems", json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": "Client"}));
    let g = moved["items"][0]["item"].as_str().unwrap().to_string();
    run(&mut s, "document.open", json!({"path": drawing}));
    assert_eq!(status(&mut s), "ok");
    widen(&mut s, "Client", &g);
    assert_eq!(status(&mut s), "modified");

    run(&mut s, "library.removeItem", json!({"library": "Client", "kind": "graphic", "item": g}));
    assert_eq!((status(&mut s).as_str(), files(&dir).len()), ("missing", 0));
    run(&mut s, "library.setCurrent", json!({"library": "Client"}));
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let again = add(&mut s, "Mark", 30.0);
    assert_eq!(again, g, "a free id is used again");
    run(&mut s, "library.use", json!({"kind": "graphic", "item": again, "place": "linked"}));
    assert_eq!(status(&mut s), "ok");
    run(&mut s, "document.open", json!({"path": drawing}));
    assert_eq!(status(&mut s), "missing", "the old link does not show the new graphic");
    run(&mut s, "library.delete", json!({"library": "Client"}));
    assert!(files(&dir).is_empty());
}

/// Merge two linked graphics with the same art into one graphic in Client.
fn merged_links(dir: &TempDir) -> (Session, String, [usize; 2]) {
    let (mut s, g) = placed(dir);
    run(&mut s, "library.create", json!({"name": "Client"}));
    let items = json!([{"kind": "graphic", "item": g}]);
    let copy = run(&mut s, "library.copyItems", json!({"library": "Brand", "items": items, "to": "Client"}));
    let there = copy["items"][0]["item"].as_str().unwrap().to_string();
    let moved = run(&mut s, "library.moveItems", json!({"library": "Brand", "items": items, "to": "Client"}));
    assert_eq!(moved["items"][0]["existing"], true);
    assert_eq!(status(&mut s), "ok");
    // Another linked graphic with the same art brings its own file.
    let copy = run(&mut s, "library.copyItems", json!({"library": "Client", "items": [{"kind": "graphic", "item": there}], "to": "Brand"}));
    let g = copy["items"][0]["item"].as_str().unwrap().to_string();
    let front = s.active_index().unwrap();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "library.use", json!({"library": "Brand", "kind": "graphic", "item": g, "place": "linked"}));
    assert_eq!(files(dir).len(), 2);
    let second = s.active_index().unwrap();
    run(&mut s, "library.moveItems", json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": "Client"}));
    (s, there, [front, second])
}

/// A move to a library that has the same art already leaves the links on the graphic there.
#[test]
fn a_move_onto_the_same_graphic_keeps_the_link() {
    let dir = TempDir::new("library-linked-merge");
    let (mut s, there, documents) = merged_links(&dir);
    widen(&mut s, "Client", &there);
    for document in documents {
        s.set_active(document);
        assert_eq!(status(&mut s), "modified");
    }
}

/// A save updates writable linked files and reports a warning for each failed write.
#[test]
fn a_save_updates_writable_linked_files_and_warns_for_each_failure() {
    let dir = TempDir::new("library-linked-one-write-fails");
    let (mut s, there, _) = merged_links(&dir);
    let library = library_file(&dir, "Client");
    let linked = library["graphics"][0]["linkedFiles"].as_array().unwrap();
    assert_eq!(linked.len(), 2);
    let path = |at: usize| dir.join("Linked Graphics").join(linked[at].as_str().unwrap());
    let (refused, writable) = (path(0), path(1));
    let old_art = std::fs::read(&writable).unwrap();
    std::fs::remove_file(&refused).unwrap();
    std::fs::create_dir(&refused).unwrap();

    let saved = widen(&mut s, "Client", &there);
    let warnings = saved["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{saved}");
    assert!(warnings[0].as_str().unwrap().contains(linked[0].as_str().unwrap()), "{saved}");
    let library = library_file(&dir, "Client");
    let art = vectorcraft_format::base64_decode(library["graphics"][0]["data"].as_str().unwrap()).unwrap();
    assert_ne!(art, old_art);
    assert_eq!(std::fs::read(&writable).unwrap(), art);

    std::fs::remove_file(&writable).unwrap();
    std::fs::create_dir(&writable).unwrap();
    // A second call adds another rectangle even though the graphic's bounds stay the same.
    let saved = widen(&mut s, "Client", &there);
    let warnings = saved["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2, "{saved}");
    for file in linked {
        assert!(warnings.iter().any(|warning| warning.as_str().unwrap().contains(file.as_str().unwrap())), "{saved}");
    }
    let updated_library = library_file(&dir, "Client");
    assert_ne!(updated_library["graphics"][0]["data"], library["graphics"][0]["data"]);
}

/// A save that can't write the linked file says so, and the next save writes it although nothing changed.
#[test]
fn a_linked_file_that_could_not_be_written_is_written_by_the_next_save() {
    let dir = TempDir::new("library-linked-retry");
    let (mut s, g) = placed(&dir);
    let file = files(&dir).remove(0);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    let saved = run(&mut s, "document.save", json!({}));
    assert_eq!(saved["warnings"].as_array().unwrap().len(), 1, "{saved}");
    std::fs::remove_dir(&file).unwrap();
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([]));
    let art = std::fs::read(&file).unwrap();

    // Also after a restart, when the file still has the old art.
    std::fs::write(&file, b"old").unwrap();
    let mut s = session(&dir);
    run(&mut s, "library.editGraphic", json!({"item": g}));
    run(&mut s, "document.save", json!({}));
    assert_eq!(std::fs::read(&file).unwrap(), art);
}

/// Two windows that read the library before the graphic was linked place the same file.
#[test]
fn two_sessions_place_one_linked_file() {
    let dir = TempDir::new("library-linked-two");
    let mut s = session(&dir);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let g = add(&mut s, "Logo", 20.0);
    let place = json!({"kind": "graphic", "item": g, "place": "linked"});
    let mut other = session(&dir);
    let mut third = session(&dir);
    run(&mut other, "library.use", place.clone());
    let file = files(&dir).remove(0).to_string_lossy().to_string();
    let original = third.linked_graphic(&file).unwrap().unwrap();
    assert_eq!((original.library.as_str(), original.item.as_str()), ("Brand", g.as_str()), "Edit Original finds the graphic");
    run(&mut s, "library.use", place.clone());
    assert_eq!(files(&dir).len(), 1);
    widen(&mut s, "Brand", &g);
    for s in [&mut s, &mut other] {
        assert_eq!(status(s), "modified");
    }

    // The other window has the old art: it reads the library again before it places the graphic.
    let art = std::fs::read(&files(&dir)[0]).unwrap();
    run(&mut other, "library.use", place.clone());
    assert_eq!(std::fs::read(&files(&dir)[0]).unwrap(), art);

    // With the graphic open for editing there, it says that the document has another drawing now.
    run(&mut other, "library.editGraphic", json!({"item": g}));
    widen(&mut s, "Brand", &g);
    let art = std::fs::read(&files(&dir)[0]).unwrap();
    let e = other.execute("library.use", &place).unwrap_err().to_string();
    assert!(e.contains("place the graphic again"), "{e}");
    run(&mut other, "library.use", place);
    assert_eq!(std::fs::read(&files(&dir)[0]).unwrap(), art);
}

/// A window that read the library before another one linked, edited, moved or deleted a graphic does not undo
/// that with its own changes.
#[test]
fn an_older_copy_of_the_library_leaves_the_links_alone() {
    let dir = TempDir::new("library-linked-stale");
    let mut s = session(&dir);
    run(&mut s, "library.create", json!({"name": "Client"}));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let g = add(&mut s, "Logo", 20.0);
    add(&mut s, "Other", 30.0);
    let mut stale = session(&dir);
    run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "place": "linked"}));
    run(&mut stale, "library.renameItem", json!({"library": "Brand", "kind": "graphic", "item": "Other", "name": "Another"}));
    let mut fresh = session(&dir);
    widen(&mut fresh, "Brand", &g);
    assert_eq!(status(&mut s), "modified", "a change of another item keeps the link");

    // A save without changes does not write the art from before.
    let art = std::fs::read(&files(&dir)[0]).unwrap();
    run(&mut stale, "library.editGraphic", json!({"library": "Brand", "item": g}));
    run(&mut stale, "document.save", json!({}));
    assert_eq!(std::fs::read(&files(&dir)[0]).unwrap(), art);

    // The graphic is in Client by now: the file is that one's, also once the window that showed it in Brand deletes that.
    let mut stale = session(&dir);
    run(&mut fresh, "library.moveItems", json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": "Client"}));
    let e = stale.execute("library.removeItem", &json!({"library": "Brand", "kind": "graphic", "item": g})).unwrap_err().to_string();
    assert!(e.contains("`Logo` was changed or deleted"), "{e}");
    assert_eq!(files(&dir).len(), 1);
    run(&mut stale, "library.delete", json!({"library": "Brand"}));
    assert_eq!(files(&dir).len(), 1);
    let mut fresh = session(&dir);
    widen(&mut fresh, "Client", "Logo");
    assert_ne!(std::fs::read(&files(&dir)[0]).unwrap(), art);

    // With a new name and new art it is still the graphic that has the file.
    let mut stale = session(&dir);
    run(&mut fresh, "library.renameItem", json!({"library": "Client", "kind": "graphic", "item": "Logo", "name": "Mark"}));
    widen(&mut fresh, "Client", "Mark");
    let saved = library_file(&dir, "Client");
    assert!(saved["graphics"][0]["linkedFiles"].is_array(), "{saved}");
    run(&mut stale, "library.createGroup", json!({"library": "Client", "name": "New"}));
    assert_eq!(library_file(&dir, "Client")["graphics"], saved["graphics"]);

    // A window where the graphic is open for editing says so before it changes the library.
    run(&mut s, "library.create", json!({"name": "Late"}));
    let g = add(&mut s, "Logo", 40.0);
    let mut stale = session(&dir);
    run(&mut stale, "library.editGraphic", json!({"library": "Late", "item": g}));
    run(&mut s, "library.use", json!({"library": "Late", "kind": "graphic", "item": g, "place": "linked"}));
    run(&mut s, "library.renameItem", json!({"library": "Late", "kind": "graphic", "item": g, "name": "Mark"}));
    widen(&mut s, "Late", &g);
    let saved = library_file(&dir, "Late");
    let change = json!({"library": "Late", "name": "New"});
    let e = stale.execute("library.createGroup", &change).unwrap_err().to_string();
    assert!(e.contains("try again") && e.contains("save their documents"), "{e}");
    assert_eq!(library_file(&dir, "Late"), saved);
    run(&mut stale, "library.createGroup", change);
    assert_eq!(library_file(&dir, "Late")["graphics"], saved["graphics"]);
}

/// What the file of library `id` has.
fn library_file(dir: &TempDir, id: &str) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.vclibrary"))).unwrap()).unwrap()
}

/// The first linked placement of a graphic saves its library: what another window changed in it stays.
#[test]
fn a_first_linked_placement_keeps_what_another_session_changed() {
    let dir = TempDir::new("library-linked-first");
    let mut s = session(&dir);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let edited = add(&mut s, "Edited", 20.0);
    let placed = add(&mut s, "Placed", 30.0);
    let mut other = session(&dir);
    widen(&mut s, "Brand", &edited);
    add(&mut s, "Added", 40.0);
    let before = library_file(&dir, "Brand");

    run(&mut other, "library.use", json!({"kind": "graphic", "item": placed, "place": "linked"}));
    let mut after = library_file(&dir, "Brand");
    let graphics = after["graphics"].as_array_mut().unwrap();
    assert_eq!(graphics.iter_mut().filter_map(|g| g.as_object_mut().unwrap().remove("linkedFiles")).count(), 1);
    assert_eq!(after.as_object_mut().unwrap().remove("linksOwner"), Some(json!("Brand")));
    assert_eq!(after, before);

    // An item open for editing there that changed here is not written over either.
    run(&mut other, "library.editGraphic", json!({"library": "Brand", "item": edited}));
    widen(&mut s, "Brand", &edited);
    let e = other.execute("library.use", &json!({"kind": "graphic", "item": "Added", "place": "linked"})).unwrap_err().to_string();
    assert!(e.contains("place the graphic again"), "{e}");
}

/// Deleting a library deletes the linked files that another window made for its graphics. A graphic that window
/// added is shown before the library is deleted with it.
#[test]
fn a_deleted_library_takes_the_files_another_session_linked() {
    let delete = json!({"library": "Brand"});
    for added in [false, true] {
        let dir = TempDir::new("library-linked-delete-stale");
        let mut s = session(&dir);
        run(&mut s, "library.create", json!({"name": "Brand"}));
        let logo = add(&mut s, "Logo", 20.0);
        let mut stale = session(&dir);
        run(&mut s, "library.use", json!({"kind": "graphic", "item": logo, "place": "linked"}));
        if added {
            let added = add(&mut s, "Added", 40.0);
            run(&mut s, "library.use", json!({"kind": "graphic", "item": added, "place": "linked"}));
            let e = stale.execute("library.delete", &delete).unwrap_err().to_string();
            assert!(e.contains("delete it again"), "{e}");
            assert!(dir.join("Brand.vclibrary").exists());
        }
        let count = 1 + usize::from(added);
        assert_eq!((stale.libraries.get("Brand").unwrap().graphics.len(), files(&dir).len()), (count, count));
        assert_eq!(run(&mut stale, "library.delete", delete.clone()), Value::Null);
        assert!(files(&dir).is_empty());
    }
}

/// A placement that fails leaves no linked file that it made, and keeps one that was there.
#[test]
fn a_failed_linked_placement_leaves_no_new_file() {
    let dir = TempDir::new("library-linked-failed");
    let mut s = session(&dir);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let g = add(&mut s, "Logo", 20.0);
    let before = library_file(&dir, "Brand");
    let outside = json!({"kind": "graphic", "item": g, "place": "linked", "center": [1e9, 1e9]});
    assert!(s.execute("library.use", &outside).is_err());
    assert_eq!((objects(&s), files(&dir).len()), (0, 0));
    assert_eq!(library_file(&dir, "Brand"), before);

    run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "place": "linked"}));
    assert!(s.execute("library.use", &outside).is_err());
    assert_eq!((status(&mut s).as_str(), files(&dir).len()), ("ok", 1));
}

/// What Edit Original does with the linked file `file` → the warning, with the graphic's document in front.
fn edit_original(s: &mut Session, file: &str) -> Option<String> {
    let original = s.linked_graphic(file).unwrap().unwrap();
    run(s, "library.editGraphic", json!({"library": original.library, "item": original.item}));
    original.warning
}

/// The number of objects of the active document.
fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers.iter().map(|l| l.children().unwrap().len()).sum()
}

/// Edit Original opens the art that another window saved, and a save of it reaches the library.
#[test]
fn edit_original_opens_the_art_another_session_saved() {
    let dir = TempDir::new("library-linked-original-saved");
    let (mut s, g) = placed(&dir);
    add(&mut s, "Other", 30.0);
    let file = files(&dir).remove(0).to_string_lossy().to_string();
    let mut other = session(&dir);
    run(&mut other, "library.editGraphic", json!({"library": "Brand", "item": "Other"}));
    let open = other.documents().len();
    run(&mut s, "library.editGraphic", json!({"library": "Brand", "item": g}));
    let before = objects(&s);
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    run(&mut s, "document.save", json!({}));

    assert_eq!(edit_original(&mut other, &file), None);
    assert_eq!((other.documents().len(), objects(&other)), (open + 1, before + 1));
    run(&mut other, "shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20}));
    let saved = run(&mut other, "document.save", json!({}));
    assert_eq!((saved["library"].as_str(), &saved["warnings"]), (Some("Brand"), &json!([])));

    // Its document, open already, comes to the front with its changes, also after another save there.
    let mut s = session(&dir);
    widen(&mut s, "Brand", &g);
    let editor = other.active_index().unwrap();
    run(&mut other, "shape.rectangle", json!({"x": 300, "y": 0, "width": 20, "height": 20}));
    let edited = objects(&other);
    other.set_active(0);
    assert_eq!(edit_original(&mut other, &file), None);
    assert_eq!((other.active_index(), other.documents().len(), objects(&other)), (Some(editor), open + 1, edited));

    // Another item open here that changed there saves to the library no more.
    let mut third = session(&dir);
    run(&mut third, "library.editGraphic", json!({"library": "Brand", "item": "Other"}));
    widen(&mut s, "Brand", "Other");
    widen(&mut s, "Brand", &g);
    assert!(edit_original(&mut third, &file).unwrap().contains("save their documents"));
}

/// Edit Original opens the graphic in the library that another window moved it to.
#[test]
fn edit_original_follows_a_move_in_another_session() {
    let dir = TempDir::new("library-linked-original-moved");
    let (mut s, g) = placed(&dir);
    run(&mut s, "library.create", json!({"name": "Client"}));
    let file = files(&dir).remove(0).to_string_lossy().to_string();
    let mut other = session(&dir);
    run(&mut s, "library.moveItems", json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": "Client"}));
    let art = std::fs::read(&file).unwrap();

    assert_eq!(edit_original(&mut other, &file), None);
    run(&mut other, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    assert_eq!(run(&mut other, "document.save", json!({}))["library"], "Client");
    assert_ne!(std::fs::read(&file).unwrap(), art);
    assert!(std::fs::read_to_string(dir.join("Client.vclibrary")).unwrap().contains("linkedFiles"));
}

/// While the library's file can't be read, Edit Original opens the graphic as this window has it, with a
/// warning, and saving a change to it is an error that leaves the file alone.
#[test]
fn edit_original_warns_when_the_library_file_cannot_be_read() {
    let dir = TempDir::new("library-linked-original-unread");
    let (mut s, _) = placed(&dir);
    let file = files(&dir).remove(0).to_string_lossy().to_string();
    let library = dir.join("Brand.vclibrary");
    std::fs::write(&library, b"not a library").unwrap();
    let warning = edit_original(&mut s, &file).unwrap();
    assert!(warning.contains("can't be read"), "{warning}");
    assert_eq!(objects(&s), 1);
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    let open = s.documents().len();
    assert_eq!(edit_original(&mut s, &file), Some(warning));
    assert_eq!((s.documents().len(), objects(&s)), (open, 2));
    assert!(s.execute("document.save", &json!({})).is_err());
    assert_eq!(std::fs::read(&library).unwrap(), b"not a library");
}

/// Edit Original brings the open graphic forward without a warning when its library file is gone.
#[test]
fn edit_original_reuses_the_open_graphic_when_its_library_file_is_gone() {
    let dir = TempDir::new("library-linked-original-gone");
    let (mut s, g) = placed(&dir);
    let file = files(&dir).remove(0).to_string_lossy().to_string();
    let drawing = s.active_index().unwrap();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let edited = s.active_index().unwrap();
    let open = s.documents().len();
    std::fs::remove_file(dir.join("Brand.vclibrary")).unwrap();
    s.set_active(drawing);

    assert_eq!(edit_original(&mut s, &file), None);
    assert_eq!((s.documents().len(), s.active_index()), (open, Some(edited)));
}

/// Edit Original finds the graphic in a library made since this window read the libraries. A linked file that no
/// library names is an error, and any other file is not a linked graphic.
#[test]
fn edit_original_finds_a_library_made_in_another_session() {
    let dir = TempDir::new("library-linked-original-new");
    let (mut s, g) = placed(&dir);
    let file = files(&dir).remove(0).to_string_lossy().to_string();
    let mut other = session(&dir);
    run(&mut s, "library.create", json!({"name": "Client"}));
    run(&mut s, "library.moveItems", json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": "Client"}));
    let art = std::fs::read(&file).unwrap();
    // A copy of that library's file, listed before it, is not the one.
    std::fs::copy(dir.join("Client.vclibrary"), dir.join("Able.vclibrary")).unwrap();

    assert_eq!(edit_original(&mut other, &file), None);
    run(&mut other, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20}));
    assert_eq!(run(&mut other, "document.save", json!({}))["library"], "Client");
    assert_ne!(std::fs::read(&file).unwrap(), art);

    let unnamed = dir.join("Linked Graphics").join("Unnamed.vectorcraft");
    std::fs::write(&unnamed, &art).unwrap();
    let e = other.linked_graphic(&unnamed.to_string_lossy()).err().unwrap().to_string();
    assert!(e.contains("no library has the graphic"), "{e}");
    let elsewhere = dir.join("Unnamed.vectorcraft");
    std::fs::write(&elsewhere, &art).unwrap();
    assert!(other.linked_graphic(&elsewhere.to_string_lossy()).unwrap().is_none());
}

/// Placing a graphic linked whose library another window deleted is an error that writes nothing.
#[test]
fn a_library_deleted_in_another_session_is_not_placed_linked() {
    let dir = TempDir::new("library-linked-deleted");
    let (mut s, g) = placed(&dir);
    let mut other = session(&dir);
    run(&mut s, "library.delete", json!({"library": "Brand"}));
    let e = other.execute("library.use", &json!({"kind": "graphic", "item": g, "place": "linked"})).unwrap_err().to_string();
    assert!(e.contains("the library's file is gone"), "{e}");
    assert!(files(&dir).is_empty() && !dir.join("Brand.vclibrary").exists());
    assert_eq!(objects(&other), 0);
}

/// A deletion that leaves the linked file says why.
#[test]
fn a_deletion_that_keeps_the_linked_file_warns() {
    let item = json!({"library": "Brand", "kind": "graphic", "item": "Logo"});
    for (command, params) in [("library.removeItem", item), ("library.delete", json!({"library": "Brand"}))] {
        for (unreadable, why) in [(true, "can't be read"), (false, "can't be deleted")] {
            let dir = TempDir::new("library-linked-kept");
            let (mut s, _) = placed(&dir);
            let file = files(&dir).remove(0);
            if unreadable {
                std::fs::write(dir.join("Damaged.vclibrary"), b"{").unwrap();
            } else {
                std::fs::remove_file(&file).unwrap();
                std::fs::create_dir(&file).unwrap();
            }
            let reply = run(&mut s, command, params.clone());
            let warnings = reply["warnings"].as_array().unwrap();
            assert!(warnings.len() == 1 && warnings[0].as_str().unwrap().contains(why), "{command}: {reply}");
            assert!(file.exists());
        }
        let dir = TempDir::new("library-linked-not-kept");
        let (mut s, _) = placed(&dir);
        assert_eq!(run(&mut s, command, params), Value::Null);
    }
}

/// Removing a graphic asks the write guard about its linked file. A refused one stays, with a warning, and
/// the graphic is gone.
#[test]
fn a_write_guard_keeps_the_linked_file_of_a_removed_graphic() {
    let dir = TempDir::new("library-linked-guarded");
    let (mut s, g) = placed(&dir);
    let file = files(&dir).remove(0);
    let art = std::fs::read(&file).unwrap();
    let guarded = file.file_name().unwrap().to_owned();
    let guard = std::rc::Rc::new(
        move |path: &std::path::Path| {
            if path.file_name() == Some(guarded.as_os_str()) { Err("this file stays".to_owned()) } else { Ok(()) }
        },
    );
    let params = json!({"library": "Brand", "kind": "graphic", "item": g});
    let reply = vectorcraft_engine_base::file_access::with_write_guard(guard, || run(&mut s, "library.removeItem", params));
    let warnings = reply["warnings"].as_array().unwrap();
    assert!(warnings.len() == 1 && warnings[0].as_str().unwrap().contains("this file stays"), "{reply}");
    assert_eq!(std::fs::read(&file).unwrap(), art);
    let left: Vec<usize> = s.libraries.all().iter().map(|(_, library)| library.graphics.len()).collect();
    assert_eq!(left, [0]);
}

/// A save keeps the linked file that another window gave the graphic since this one read the library.
#[test]
fn a_save_keeps_the_link_another_session_made() {
    let dir = TempDir::new("library-linked-sessions");
    let mut s = session(&dir);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let g = add(&mut s, "Logo", 20.0);
    let mut other = session(&dir);
    run(&mut other, "library.use", json!({"kind": "graphic", "item": g, "place": "linked"}));
    widen(&mut s, "Brand", &g);
    assert_eq!(status(&mut other), "modified");
}

/// A copy, an export and an import of the graphic are other graphics: neither their edits nor their
/// deletion reach the link.
#[test]
fn copies_of_a_linked_graphic_leave_its_link_alone() {
    let dir = TempDir::new("library-linked-copy");
    let (mut s, g) = placed(&dir);
    run(&mut s, "library.create", json!({"name": "Client"}));
    run(&mut s, "library.copyItems", json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": "Client"}));
    let exported = run(&mut s, "library.export", json!({"library": "Brand"}))["data"].as_str().unwrap().to_string();
    assert!(!exported.contains("linkedFile"));
    // A copy of the library's own file names the linked file.
    let own = std::fs::read_to_string(dir.join("Brand.vclibrary")).unwrap();
    assert!(own.contains("linkedFile"));
    let imported = run(&mut s, "library.import", json!({"data": own}))["id"].as_str().unwrap().to_string();
    for library in ["Client", &imported] {
        widen(&mut s, library, "Logo");
        assert_eq!(status(&mut s), "ok", "{library}");
        run(&mut s, "library.delete", json!({"library": library}));
        assert_eq!(status(&mut s), "ok", "{library}");
    }
}

/// A library file from elsewhere can name any file: only one in the linked graphics' folder is written
/// or deleted.
#[test]
fn a_library_file_cannot_name_a_file_outside_the_folder() {
    let dir = TempDir::new("library-linked-names");
    drop(placed(&dir));
    let own = files(&dir)[0].file_name().unwrap().to_string_lossy().to_string();
    let library = std::fs::read_to_string(dir.join("Brand.vclibrary")).unwrap();
    let victim = dir.join("kept.vectorcraft");
    std::fs::write(&victim, b"kept").unwrap();
    std::fs::write(dir.join("Brand.vclibrary"), library.replace(&own, "../kept.vectorcraft")).unwrap();
    let mut s = session(&dir);
    widen(&mut s, "Brand", "Logo");
    run(&mut s, "library.delete", json!({"library": "Brand"}));
    assert_eq!(std::fs::read(&victim).unwrap(), b"kept");
}

/// What can't be placed linked is an error that places and writes nothing.
#[test]
fn linked_placing_is_refused_where_the_file_cannot_be_kept_or_read() {
    let dir = TempDir::new("library-linked-refused");
    let mut s = session(&dir);
    let g = add(&mut s, "Logo", 20.0);
    run(&mut s, "library.add", json!({"kind": "fillColor", "color": "#336699", "name": "Blue"}));
    let linked = json!({"kind": "graphic", "item": g, "place": "linked"});
    assert!(s.execute("library.use", &json!({"kind": "fillColor", "item": "Blue", "place": "linked"})).is_err());
    for place in [json!("Linked"), json!("inline"), json!(""), json!(1), json!(true)] {
        let e = s.execute("library.use", &json!({"kind": "graphic", "item": g, "place": place})).unwrap_err().to_string();
        assert!(e.contains("`place` must be"), "{place}: {e}");
    }
    let other = TempDir::new("library-linked-root");
    let roots = AutomationRoots::new(&[&*other], &[&*other]).unwrap();
    assert!(confine(roots.as_ref(), || s.execute("library.use", &linked)).is_err());
    s.libraries.set_dir(None);
    run(&mut s, "library.create", json!({"name": "Session"}));
    add(&mut s, "Logo", 20.0);
    let e = s.execute("library.use", &json!({"kind": "graphic", "item": "Logo", "place": "linked"})).unwrap_err().to_string();
    assert!(e.contains("folder"), "{e}");
    assert!(s.doc().unwrap().doc.layers[0].children().unwrap().is_empty());
    assert!(files(&dir).is_empty());
}

/// A second window with an older copy of the library changes something else: the art saved since stays.
#[test]
fn an_unrelated_change_in_another_session_keeps_the_new_art() {
    let dir = TempDir::new("library-linked-old-art");
    let (mut s, g) = placed(&dir);
    let mut other = session(&dir);
    let old = std::fs::read(&files(&dir)[0]).unwrap();
    widen(&mut s, "Brand", &g);
    let (saved, art) = (library_file(&dir, "Brand"), std::fs::read(&files(&dir)[0]).unwrap());
    assert_ne!(art, old);

    run(&mut other, "library.createGroup", json!({"library": "Brand", "name": "New"}));
    assert_eq!(library_file(&dir, "Brand")["graphics"], saved["graphics"]);
    run(&mut other, "library.use", json!({"kind": "graphic", "item": g, "place": "linked"}));
    assert_eq!(library_file(&dir, "Brand")["graphics"], saved["graphics"]);
    assert_eq!(std::fs::read(&files(&dir)[0]).unwrap(), art);
}

/// A library file copied in the folder leaves the links to the graphics of the one it was copied from,
/// also after a restart, whether its file name sorts after or before that one's.
#[test]
fn a_copied_library_file_leaves_the_links_with_the_original() {
    for copy in ["Brand copy", "Backup of Brand"] {
        let dir = TempDir::new("library-linked-file-copy");
        let mut early = session(&dir);
        let (mut s, g) = placed(&dir);
        std::fs::copy(dir.join("Brand.vclibrary"), dir.join(format!("{copy}.vclibrary"))).unwrap();
        let file = files(&dir).remove(0).to_string_lossy().to_string();
        // A window that read the folder before either file was there finds the original.
        assert_eq!(early.linked_graphic(&file).unwrap().unwrap().library, "Brand", "{copy}");

        let mut next = session(&dir);
        let art = std::fs::read(&file).unwrap();
        widen(&mut next, copy, &g);
        assert_eq!(std::fs::read(&file).unwrap(), art, "{copy}: an edit of the copy");
        let saved = library_file(&dir, copy);
        assert!(saved["linksOwner"].is_null() && saved["graphics"][0]["linkedFiles"].is_null(), "{copy}");
        widen(&mut next, "Brand", &g);
        assert_eq!(status(&mut s), "modified", "{copy}");

        let mut last = session(&dir);
        let at = last.linked_graphic(&file).unwrap().unwrap();
        assert_eq!((at.library.as_str(), at.item), ("Brand", g), "{copy}");
    }
}

/// A library file with another name keeps its links, and the next save says that they are its own.
#[test]
fn a_renamed_library_file_keeps_its_links() {
    let dir = TempDir::new("library-linked-file-renamed");
    let (mut s, g) = placed(&dir);
    std::fs::rename(dir.join("Brand.vclibrary"), dir.join("Client.vclibrary")).unwrap();
    let mut next = session(&dir);
    widen(&mut next, "Client", &g);
    assert_eq!(status(&mut s), "modified");
    assert_eq!(library_file(&dir, "Client")["linksOwner"], "Client");
}

/// Another window deleted the graphic and added a different one, which got its id: placing the first one
/// linked places nothing, and the new one is placed once it is picked.
#[test]
fn a_graphic_replaced_in_another_session_is_not_placed_linked() {
    let dir = TempDir::new("library-linked-replaced");
    let mut s = session(&dir);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let g = add(&mut s, "Logo", 20.0);
    let mut other = session(&dir);
    run(&mut s, "library.removeItem", json!({"library": "Brand", "kind": "graphic", "item": g}));
    assert_eq!(add(&mut s, "Badge", 30.0), g, "a free id is used again");
    let before = library_file(&dir, "Brand");

    let place = json!({"kind": "graphic", "item": g, "place": "linked"});
    let e = other.execute("library.use", &place).unwrap_err().to_string();
    assert!(e.contains("pick the graphic again"), "{e}");
    assert_eq!((objects(&other), files(&dir).len()), (0, 0));
    assert_eq!(library_file(&dir, "Brand"), before);

    // The library here has the new graphic by now.
    run(&mut other, "library.use", place);
    assert_eq!(other.doc().unwrap().doc.layers[0].children().unwrap()[0].name.as_deref(), Some("Badge"));
}
