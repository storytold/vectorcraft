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

/// The front document closed as a person closes it → its uid.
fn closed_by_a_person(s: &mut Session) -> u64 {
    let uid = s.doc().unwrap().uid;
    s.keep_closed(None, |s| s.execute("file.close", &json!({}))).unwrap();
    assert_eq!(s.closed_documents()[0].uid(), uid);
    uid
}

/// Document `uid` reopened, which no longer saves to its item: Save changes no library and gives the
/// bytes of a new file.
fn reopened_without_its_item(s: &mut Session, uid: u64) {
    assert!(s.closed_item_lost(uid));
    s.reopen_closed(uid).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.uid, uid);
    assert!(s.libraries.edited_in(st).is_none(), "it saves to no item");
    assert!(st.is_dirty(), "it counts as not saved");
    let (items, saves) = (kept(s), s.libraries.saves());
    let saved = run(s, "document.save", json!({}));
    assert!(saved.get("item").is_none() && saved["dataBase64"].is_string(), "the drawing for a new file");
    assert_eq!((kept(s), s.libraries.saves()), (items, saves));
}

/// A document closed and reopened after its text item was opened again leaves the item to the document
/// that has it open, whether or not it had changes. That one still saves to it.
#[test]
fn a_reopened_document_leaves_its_text_item_to_the_one_that_has_it_open() {
    for changed in [true, false] {
        let (mut s, _) = sale();
        let id = opened(&mut s, "Sale now");
        if changed {
            retype(&mut s, id, 0, 4, "Deal");
        }
        let first = closed_by_a_person(&mut s);
        let again = opened(&mut s, "Sale now");
        let second = s.doc().unwrap().uid;
        reopened_without_its_item(&mut s, first);
        assert_eq!(obj(&s, id).plain_text(), if changed { "Deal now" } else { "Sale now" });
        let at = s.docs.iter().position(|d| d.uid == second).unwrap();
        s.set_active(at);
        retype(&mut s, again, 0, 4, "Gala");
        assert_eq!(run(&mut s, "document.save", json!({}))["item"], "Sale now");
        assert_eq!(s.libraries.saves(), 1);
    }
}

/// A save from another document that is closed again counts too: the reopened one holds older text.
#[test]
fn a_reopened_document_does_not_save_over_a_later_save_of_its_text_item() {
    let (mut s, _) = sale();
    opened(&mut s, "Sale now");
    let first = closed_by_a_person(&mut s);
    let id = opened(&mut s, "Sale now");
    retype(&mut s, id, 0, 4, "Gala");
    run(&mut s, "document.save", json!({}));
    let second = closed_by_a_person(&mut s);
    reopened_without_its_item(&mut s, first);
    // The one that saved last still has the item's text.
    assert!(!s.closed_item_lost(second));
    s.reopen_closed(second).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(run(&mut s, "document.save", json!({}))["item"], "Sale now");
}

/// A reopened document whose item no other document opened saves to it as before.
#[test]
fn a_reopened_document_saves_to_its_text_item_when_no_other_took_it() {
    let (mut s, _) = sale();
    let id = opened(&mut s, "Sale now");
    retype(&mut s, id, 0, 4, "Deal");
    run(&mut s, "document.save", json!({}));
    let uid = closed_by_a_person(&mut s);
    assert!(!s.closed_item_lost(uid), "its own save does not count");
    s.reopen_closed(uid).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
    retype(&mut s, id, 0, 4, "Gala");
    assert_eq!(run(&mut s, "document.save", json!({}))["item"], "Sale now");
    assert_eq!(s.libraries.saves(), 2);
}

/// The text of an item deleted while its document was closed may be only in that document. Closed and
/// reopened once more, the document has lost nothing further.
#[test]
fn a_reopened_document_of_a_deleted_text_item_counts_as_not_saved() {
    let (mut s, _) = sale();
    opened(&mut s, "Sale now");
    let uid = closed_by_a_person(&mut s);
    run(&mut s, "library.removeItem", json!({"kind": "text", "item": "Sale now"}));
    reopened_without_its_item(&mut s, uid);
    closed_by_a_person(&mut s);
    assert!(!s.closed_item_lost(uid));
    s.reopen_closed(uid).unwrap();
    assert_eq!(s.doc().unwrap().uid, uid);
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
    assert!(e.contains("the library's file could not be read again"), "{e}");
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
        let id = run(&mut s, "text.create", json!({"x": 0, "y": 0, "text": "word ".repeat(300), "size": 12, "area": {"width": 400, "height": 400}}))
            ["id"]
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

/// Text threaded through a frame at the left and a taller one at its right, with a wrap object as wide
/// as the first frame at height `y`: the session, the frames and the characters the first frame held
/// before the wrap.
fn wrapped_thread(y: f64) -> (Session, NodeId, NodeId, usize) {
    let mut s = session();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(3);
    let a = run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}}))["id"].clone();
    let b = run(&mut s, "shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 200}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    run(&mut s, "text.thread.create", json!({}));
    let (a, b) = (NodeId(a.as_u64().unwrap()), NodeId(b.as_u64().unwrap()));
    let held = obj(&s, a).plain_text().len();
    let art = run(&mut s, "shape.rectangle", json!({"x": 0, "y": y, "width": 170, "height": 30}))["id"].clone();
    run(&mut s, "object.textWrap.make", json!({"ids": [art]}));
    run(&mut s, "library.create", json!({"name": "Wrap"}));
    (s, a, b, held)
}

/// A text item names flow lost around a wrap object that only pushes words of threaded text into the
/// next frame, where each frame's own lines stay in their places.
#[test]
fn a_text_item_names_flow_that_pushes_words_into_the_next_frame() {
    for (y, moved) in [(50.0, true), (300.0, false)] {
        let (mut s, a, b, held) = wrapped_thread(y);
        assert_eq!(obj(&s, a).plain_text().len() < held, moved, "{y}: words of the first frame moved on");
        for id in [a, b] {
            let mut t = obj(&s, id);
            assert!(!t.wrap.is_empty(), "{y}: each frame has the wrap shape");
            let lines = |t: &TextObject| {
                let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
                layout.lines.iter().map(|l| (l.start, l.end, l.baseline, l.x0)).collect::<Vec<_>>()
            };
            let wrapped = lines(&t);
            t.wrap.clear();
            let plain = lines(&t);
            assert_eq!(wrapped, plain, "{y}: the lines a frame holds stay in their places");
        }
        let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [a.0, b.0]}));
        let warning = r["warning"].as_str().unwrap_or_default();
        assert_eq!(warning.contains("flow around wrap objects"), moved, "{y}: {r}");
        assert_eq!(warning.contains("Add all frames of the text together with the wrap objects as a graphic"), moved, "{y}: {r}");
        let one = run(&mut s, "library.add", json!({"kind": "text", "ids": [a.0]}));
        assert!(one.get("warning").is_none(), "{y}: the item holds the words of its one frame in the same lines: {one}");
    }
}

/// The last word of frame `from` put at the start of the next frame `to` without the text flowing
/// again, as a file can split it.
fn split_a_word_earlier(s: &mut Session, from: NodeId, to: NodeId) {
    let text = obj(s, from).plain_text();
    let at = text.trim_end().rfind(' ').unwrap() + 1;
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(from).unwrap().kind else { panic!("the frame is type") };
    assert_eq!(t.runs.len(), 1);
    t.runs[0].text.truncate(at);
    let NodeKind::Text(t) = &mut doc.node_mut(to).unwrap().kind else { panic!("the next frame is type") };
    t.runs[0].text.insert_str(0, &text[at..]);
}

/// Threaded text that a file splits earlier than its frames need is not named as flow around a wrap
/// object that splits nothing.
#[test]
fn a_text_item_does_not_name_a_files_own_split_as_flow() {
    let (mut s, a, b, _) = wrapped_thread(300.0);
    split_a_word_earlier(&mut s, a, b);
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [a.0, b.0]}));
    assert!(r.get("warning").is_none(), "{r}");
}

/// A split of the file's own between two later frames does not hide the words that a wrap object
/// pushes out of the first one.
#[test]
fn a_text_item_names_flow_beside_a_files_own_split() {
    let (mut s, a, b, held) = wrapped_thread(50.0);
    let c = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 220, "width": 150, "height": 100}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b.0, c]}));
    run(&mut s, "text.thread.create", json!({}));
    let c = NodeId(c.as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.story_of(a), [a, b, c], "one text in three frames");
    assert!(obj(&s, a).plain_text().len() < held, "words of the first frame moved on");
    split_a_word_earlier(&mut s, b, c);
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [a.0, b.0, c.0]}));
    assert!(r["warning"].as_str().unwrap_or_default().contains("flow around wrap objects"), "{r}");
}
