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

/// A text item names flow lost around another object only when that object moves its lines.
#[test]
fn a_text_item_names_flow_around_wrap_objects_only_when_lines_move() {
    for (x, moved) in [(150, true), (600, false)] {
        let mut s = session();
        let id = run(
            &mut s,
            "text.create",
            json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}}),
        )["id"]
            .as_u64()
            .unwrap();
        let art = run(&mut s, "shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100}))["id"].clone();
        run(&mut s, "object.textWrap.make", json!({"ids": [art]}));
        let t = obj(&s, NodeId(id));
        assert!(!t.wrap.is_empty(), "both objects have resolved wrap shapes");
        assert!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().extras().wrap.is_none());
        let layout = |t: &TextObject| {
            vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t)
                .lines
                .iter()
                .map(|l| (l.start, l.end, l.baseline, l.x0))
                .collect::<Vec<_>>()
        };
        let before = layout(&t);
        let mut plain = t;
        plain.wrap.clear();
        assert_eq!(before != layout(&plain), moved);
        run(&mut s, "library.create", json!({"name": "Wrap"}));
        let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id]}));
        let warning = r["warning"].as_str().unwrap_or_default();
        assert_eq!(warning.contains("flow around wrap objects"), moved, "{r}");
        assert_eq!(warning.contains("together with the wrap objects as a graphic"), moved, "{r}");
    }
}
