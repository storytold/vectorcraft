//! Text items of the Libraries panel: type kept with its styles and placed in another document with
//! them, without them, or into the type being edited.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use crate::*;

include!("support/library_text.rs");

/// A document opened to edit a text item and saved or closed without a change leaves the library as
/// it is. Opened again meanwhile, the item brings that document to the front.
#[test]
fn a_text_item_closed_without_a_change_is_not_written() {
    let (mut s, _) = sale();
    let (before, changes) = (kept(&s), s.libraries.changes());
    opened(&mut s, "Sale now");
    s.set_active(0);
    assert_eq!(run(&mut s, "library.editText", json!({"item": "Sale now"}))["index"], 1);
    assert_eq!((s.documents().len(), s.active_index()), (2, Some(1)), "one document edits the item");
    assert_eq!(run(&mut s, "document.save", json!({}))["kind"], "text");
    run(&mut s, "file.close", json!({}));
    assert_eq!(s.documents().len(), 1);
    assert_eq!((s.libraries.saves(), s.libraries.changes()), (0, changes), "the library's file is not written");
    assert_eq!(kept(&s), before);
}

/// A moved text item that the other library has already joins the one there. A document open for that
/// one stays the only one that saves to it.
#[test]
fn a_text_item_moved_onto_one_open_elsewhere_leaves_its_document_without_a_file() {
    let (mut s, _) = sale();
    let from = s.libraries.current().unwrap().to_string();
    let to = run(&mut s, "library.create", json!({"name": "Other"}))["id"].as_str().unwrap().to_string();
    let items = json!([{"kind": "text", "item": "Sale now"}]);
    run(&mut s, "library.copyItems", json!({"library": from, "items": items, "to": to}));
    let open = |s: &mut Session, library: &str| -> (u64, NodeId) {
        run(s, "library.editText", json!({"library": library, "item": "Sale now"}));
        (s.doc().unwrap().uid, type_object(s))
    };
    let (there, id) = open(&mut s, &to);
    let (moved, _) = open(&mut s, &from);
    let r = run(&mut s, "library.moveItems", json!({"library": from, "items": items, "to": to}));
    assert_eq!(r["items"][0]["existing"], true);
    let doc = |s: &Session, uid: u64| s.docs.iter().position(|d| d.uid == uid).unwrap();
    let st = &s.docs[doc(&s, moved)];
    assert!(st.is_dirty(), "no item is saved from it");
    assert!(s.libraries.edited_in(st).is_none(), "it saves to no item");
    let at = doc(&s, there);
    s.set_active(at);
    assert!(!s.doc().unwrap().is_dirty());
    retype(&mut s, id, 0, 4, "Deals");
    let r = run(&mut s, "document.save", json!({}));
    assert_eq!((r["library"].as_str(), &r["item"]), (Some(to.as_str()), &json!("Sale now")));
}

/// A library file that can't be written keeps the old item, and the document stays open with its
/// change. Once it can be written, Save puts the text there.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_text_item_that_cannot_be_written_keeps_its_old_text() {
    let dir = vectorcraft_testkit::TempDir::new("library-edit-text-failed");
    let (mut s, file) = sale_on_disk(&dir);
    let before = kept(&s);
    let id = opened(&mut s, "Sale now");
    retype(&mut s, id, 0, 4, "Deal");
    // A folder where the file goes.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let e = refused(&mut s);
    assert!(e.contains("the library's file can't be read"), "{e}");
    assert_eq!(kept(&s), before);
    assert!(s.doc().unwrap().is_dirty());
    assert_eq!(obj(&s, id).plain_text(), "Deal now");

    // No file is there, and the library is too large for one: the write fails.
    std::fs::remove_dir(&file).unwrap();
    let max = &cmd::library::MAX_FILE_IN_TEST;
    let usual = max.replace(1);
    let e = refused(&mut s);
    max.set(usual);
    assert!(e.contains("the library's file would be larger than"), "{e}");
    assert_eq!(kept(&s), before);
    assert!(s.doc().unwrap().is_dirty());

    assert_eq!(run(&mut s, "document.save", json!({}))["kind"], "text");
    assert!(!s.doc().unwrap().is_dirty());
    assert_ne!(kept(&s), before);
}

/// Save does not write over a library file that is there but can't be read: one larger than a library
/// may be, or a damaged one. The library, the document and its link to the item stay as they are, and
/// once the file can be read, Save finds the other program's change to the item in it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_file_that_cannot_be_read_is_not_overwritten() {
    for (how, kind) in [("too large", "text"), ("damaged", "text"), ("too large", "graphic"), ("damaged", "graphic")] {
        let dir = vectorcraft_testkit::TempDir::new("library-edit-unreadable");
        let (mut s, file) = sale_on_disk(&dir);
        let logo = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
        run(&mut s, "library.add", json!({"kind": "graphic", "ids": [logo], "name": "Logo"}));
        let before = s.libraries.all().to_vec();
        let mut other = session();
        other.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
        for (session, insert, x) in [(&mut s, "Deal", 80), (&mut other, "Look", 180)] {
            if kind == "text" {
                let id = opened(session, "Sale now");
                retype(session, id, 0, 4, insert);
            } else {
                run(session, "library.editGraphic", json!({"item": "Logo"}));
                run(session, "shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20}));
            }
        }
        assert_eq!(run(&mut other, "document.save", json!({}))["kind"], kind);
        let theirs = std::fs::read(&file).unwrap();

        let max = &cmd::library::MAX_FILE_IN_TEST;
        let usual = max.get();
        let unreadable = if how == "too large" {
            // White space after the library makes the file one byte too large, and leaves room for ours.
            let mut padded = theirs.clone();
            padded.resize(theirs.len() + (1 << 20), b' ');
            max.set(padded.len() as u64 - 1);
            padded
        } else {
            theirs[..theirs.len() / 2].to_vec()
        };
        std::fs::write(&file, &unreadable).unwrap();
        let e = refused(&mut s);
        max.set(usual);
        assert!(e.contains("the library's file can't be read"), "{how} {kind}: {e}");
        assert!(std::fs::read(&file).unwrap() == unreadable, "{how} {kind}: the file is not written");
        assert_eq!(s.libraries.all(), before, "{how} {kind}");
        assert!(s.doc().unwrap().is_dirty(), "{how} {kind}");

        std::fs::write(&file, &theirs).unwrap();
        let e = refused(&mut s);
        assert!(e.contains("changed or deleted in the library's file"), "{how} {kind}: {e}");
        assert_eq!(s.libraries.all(), other.libraries.all(), "{how} {kind}");
    }
}
