//! The list behind File › Reopen Closed Document: which closes go on it, in what order, what a
//! reopened document has, and what is kept when memory runs short.

use craft_geom::shapes;
use serde_json::json;
use vectorcraft_doc::{Appearance, Node};

use crate::*;

/// Open one document for each of `names`, in that order; the last is current.
fn open(names: &[&str]) -> Session {
    let mut s = Session::new();
    for name in names {
        s.execute("file.new", &json!({"name": name, "created": null})).unwrap();
    }
    s
}

fn order(s: &Session) -> String {
    s.documents().iter().map(DocState::title).collect::<Vec<_>>().join("")
}

/// The titles on the list, the newest first.
fn listed(s: &Session) -> String {
    s.closed_documents().iter().map(ClosedDocument::title).collect::<Vec<_>>().join("")
}

fn index_of(s: &Session, title: &str) -> usize {
    s.documents().iter().position(|d| d.title() == title).unwrap_or_else(|| panic!("{title} is open"))
}

/// Close the document `title` as a person does.
fn close(s: &mut Session, title: &str) {
    let index = index_of(s, title);
    s.keep_closed(None, |s| s.execute("file.close", &json!({"index": index}))).unwrap();
}

/// Run Close All as a person does.
fn close_all(s: &mut Session) {
    let all = s.closing_all();
    s.keep_closed(Some(&all), |s| s.execute("file.closeAll", &json!({}))).unwrap();
}

/// Reopen the closed document at `position` from 0 → its tab.
fn reopen(s: &mut Session, position: usize) -> Option<usize> {
    let uid = s.closed_documents()[position].uid();
    s.reopen_closed(uid)
}

fn rect(s: &mut Session) {
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
}

/// Add `n` rectangles to the current document in one step, select them and move them `moves` times.
fn moved_rects(s: &mut Session, n: usize, moves: usize) {
    s.edit("Add", |d, _| {
        let layer = d.layers[0].id;
        for i in 0..n {
            let id = d.alloc_id();
            let r = shapes::rectangle(kurbo::Rect::new(i as f64, 0.0, i as f64 + 10.0, 10.0));
            d.insert(Some(layer), usize::MAX, Node::path(id, r, Appearance::default_art()))?;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.all", &json!({})).unwrap();
    for _ in 0..moves {
        s.execute("object.move", &json!({"dx": 1, "dy": 0})).unwrap();
    }
}

#[test]
fn a_reopened_document_has_its_edits_undo_steps_and_tab_place() {
    let mut s = open(&["A", "B", "C", "D"]);
    assert!(s.set_active(1));
    rect(&mut s);
    let (uid, nodes) = (s.active().unwrap().uid, s.active().unwrap().doc.node_count());
    close(&mut s, "B");
    assert_eq!((order(&s), listed(&s)), ("ACD".into(), "B".into()));
    assert!(s.closed_documents()[0].is_dirty());

    assert_eq!(reopen(&mut s, 0), Some(1));
    assert_eq!((order(&s), listed(&s)), ("ABCD".into(), String::new()));
    let st = s.active().unwrap();
    assert_eq!((st.uid, st.doc.node_count(), st.is_dirty()), (uid, nodes, true));
    s.execute("edit.undo", &json!({})).unwrap();
    let st = s.active().unwrap();
    assert!(st.doc.node_count() < nodes && !st.is_dirty(), "Undo takes the edit back");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.active().unwrap().doc.node_count(), nodes);
}

#[test]
fn an_unchanged_document_reopens_unmodified() {
    let mut s = open(&["A"]);
    close(&mut s, "A");
    assert!(s.documents().is_empty() && !s.closed_documents()[0].is_dirty());
    assert_eq!(reopen(&mut s, 0), Some(0));
    assert!(!s.active().unwrap().is_dirty());
}

#[test]
fn a_sixth_close_drops_the_oldest() {
    let mut s = open(&["A", "B", "C", "D", "E", "F"]);
    let oldest = s.documents()[0].uid;
    for name in ["A", "B", "C", "D", "E", "F"] {
        close(&mut s, name);
    }
    assert_eq!(listed(&s), "FEDCB");
    assert_eq!(s.reopen_closed(oldest), None, "A is no longer kept");
    assert!(s.documents().is_empty());
}

#[test]
fn reopening_one_leaves_the_others_and_their_order() {
    let mut s = open(&["A", "B", "C", "D"]);
    for name in ["A", "B", "C"] {
        close(&mut s, name);
    }
    assert_eq!(listed(&s), "CBA");
    assert_eq!(reopen(&mut s, 2), Some(0));
    assert_eq!((order(&s), listed(&s)), ("AD".into(), "CB".into()));
    close(&mut s, "D");
    assert_eq!(listed(&s), "DCB", "a close after it is the newest");
}

/// B closed first and C after it, without B beside it: C still goes back after B.
#[test]
fn documents_go_back_to_their_places_in_any_order() {
    for first in [0, 1] {
        let mut s = open(&["A", "B", "C", "D"]);
        close(&mut s, "B");
        close(&mut s, "C");
        reopen(&mut s, first).unwrap();
        reopen(&mut s, 0).unwrap();
        assert_eq!(order(&s), "ABCD", "position {first} first");
    }
    // The documents before it are gone: it goes before the nearest one after it.
    let mut s = open(&["A", "B", "C"]);
    close(&mut s, "B");
    s.execute("file.close", &json!({"index": 0})).unwrap();
    assert_eq!(reopen(&mut s, 0), Some(0));
    assert_eq!(order(&s), "BC");
}

#[test]
fn close_all_lists_the_front_document_first() {
    let mut s = open(&["A", "B", "C"]);
    assert!(s.set_active(0));
    assert!(s.set_active(1));
    close_all(&mut s);
    assert_eq!(listed(&s), "BAC", "from the one in front to the one in front longest ago");
    for _ in 0..3 {
        reopen(&mut s, 0).unwrap();
    }
    assert_eq!(order(&s), "ABC");
}

#[test]
fn close_all_of_more_than_five_keeps_the_five_in_front() {
    let mut s = open(&["A", "B", "C", "D", "E", "F", "G"]);
    close(&mut s, "D");
    close_all(&mut s);
    assert_eq!(listed(&s), "GFECB", "the six closed by Close All come before the one closed alone");
}

#[test]
fn closes_no_person_asked_for_are_not_listed() {
    let mut s = open(&["A", "B", "C"]);
    s.execute("file.close", &json!({"index": 0})).unwrap();
    assert!(s.closed_documents().is_empty(), "a plain command");
    let steps = json!({"commands": [{"command": "file.close", "params": {"index": 0}}]});
    s.keep_closed(None, |s| s.execute("command.batch", &steps)).unwrap();
    assert_eq!((order(&s), listed(&s)), ("C".into(), String::new()), "a batch's step");
    close(&mut s, "C");
    assert_eq!(listed(&s), "C", "a person's close after them");
}

#[test]
fn the_list_can_be_cleared() {
    let mut s = open(&["A"]);
    close(&mut s, "A");
    s.clear_closed(&[]);
    assert!(s.closed_documents().is_empty());
}

/// The document whose file is being read when the list is cleared still goes back to its tab place, unless the read ends
/// without it.
#[test]
fn a_document_being_read_keeps_its_place_when_the_list_is_cleared() {
    for read_ends in [false, true] {
        let mut s = open(&["A", "B", "C"]);
        let b = s.documents()[1].uid;
        close(&mut s, "B");
        s.clear_closed(&[b]);
        assert!(s.closed_documents().is_empty() && s.has_closed_place(b));
        assert_eq!(s.reopen_closed(b), None, "its content is gone");
        if read_ends {
            s.closed_reads_left(&[]);
        }
        let index = s.add_document(vectorcraft_doc::Document::new(10.0, 10.0), None);
        assert_eq!((index, s.place_reopened(b, index)), (2, if read_ends { 2 } else { 1 }));
        assert!(!s.has_closed_place(b));
    }
}

/// Only the images of closed documents and their undo steps are listed. One that an open document, an undo step of an open
/// document or the clipboard holds is not.
#[test]
fn images_only_closed_documents_hold_are_told_apart() {
    let image = |name: &str| vectorcraft_doc::ImageBlob::new("image/png", name.as_bytes().to_vec());
    let [own, undone, shared, open_undo, copied] = ["own", "undone", "shared", "open undo", "copied"].map(image);
    let mut s = open(&["A", "B"]);
    let set = |s: &mut Session, title: &str, blobs: &[&vectorcraft_doc::ImageBlob]| {
        assert!(s.set_active(index_of(s, title)));
        s.edit("Images", |d, _| {
            d.images = blobs.iter().map(|b| (b.content_key(), (*b).clone())).collect();
            Ok(())
        })
        .unwrap();
    };
    set(&mut s, "A", &[&undone, &shared, &open_undo, &copied]);
    set(&mut s, "A", &[&own, &shared]);
    set(&mut s, "B", &[&shared, &open_undo]);
    set(&mut s, "B", &[&shared]);
    s.clipboard.images.insert(copied.content_key(), copied.clone());
    let held = |s: &Session| {
        let files = s.images_only_closed();
        [&own, &undone, &shared, &open_undo, &copied].map(|b| files.iter().any(|f| std::sync::Arc::ptr_eq(f, &b.bytes)))
    };
    assert_eq!(held(&s), [false; 5], "both documents are open");

    close(&mut s, "A");
    assert_eq!(held(&s), [true, true, false, false, false]);
    s.begin_undo_group();
    let mut before = vectorcraft_doc::Document::new(10.0, 10.0);
    before.images.insert(own.content_key(), own.clone());
    s.doc_mut().unwrap().undo_group.as_mut().unwrap().symbol_edit_return.before = Some(std::sync::Arc::new(before));
    assert_eq!(held(&s), [false, true, false, false, false], "the open group's symbol edit return holds the image");
    s.end_undo_group(false);
    s.clipboard = Clipboard::default();
    close(&mut s, "B");
    assert_eq!(held(&s), [true; 5]);
    reopen(&mut s, 1).unwrap();
    assert_eq!(held(&s), [false; 5], "A shows them again");

    close(&mut s, "A");
    s.execute("file.new", &json!({"name": "C"})).unwrap();
    set(&mut s, "C", &[&image("own")]);
    assert_eq!(held(&s), [false, true, true, true, true], "C holds a copy of the file");
}

/// Image files with matching samples are compared byte for byte.
#[test]
fn a_matching_sample_does_not_hide_a_different_closed_image() {
    let mut s = open(&["A", "B"]);
    // A 32-byte file is sampled at odd offsets, so byte zero can differ without changing the sample.
    let images = [0, 1].map(|first| {
        let mut bytes = vec![0; 32];
        bytes[0] = first;
        vectorcraft_doc::ImageBlob::new("image/png", bytes)
    });
    for (index, image) in images.iter().enumerate() {
        assert!(s.set_active(index));
        s.edit("Images", |d, _| {
            d.images.insert(image.content_key(), image.clone());
            Ok(())
        })
        .unwrap();
    }
    close(&mut s, "A");
    let files = s.images_only_closed();
    assert!(files.iter().any(|file| std::sync::Arc::ptr_eq(file, &images[0].bytes)));
    assert!(!files.iter().any(|file| std::sync::Arc::ptr_eq(file, &images[1].bytes)));
}

/// A font put in the document's Fonts folder while it was closed is used once it is open again, when documents that
/// open use the fonts of their folders.
#[test]
fn a_font_that_arrived_while_the_document_was_closed_is_used() {
    if !crate::tests::in_own_process("tests::closed_documents::a_font_that_arrived_while_the_document_was_closed_is_used") {
        return;
    }
    let folder = vectorcraft_testkit::TempDir::new("closed-fonts");
    let path = folder.join("type.vectorcraft").to_string_lossy().into_owned();
    let family = "Beside Closed Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type", "font": family})).unwrap();
    s.execute("document.save", &json!({"path": path})).unwrap();
    s.keep_closed(None, |s| s.execute("file.close", &json!({}))).unwrap();
    let fonts = folder.join("Fonts");
    std::fs::create_dir(&fonts).unwrap();
    let bytes = vectorcraft_text::test_fonts::named_copy(false, (family, "Regular", "Version 1.000", "BesideClosed-Regular")).unwrap();
    std::fs::write(fonts.join("Closed.ttf"), bytes).unwrap();
    let mut used = |on: bool| {
        s.prefs.load_document_fonts = on;
        reopen(&mut s, 0).unwrap();
        let fonts = s.execute("text.documentFonts", &json!({})).unwrap()["fonts"].clone();
        s.keep_closed(None, |s| s.execute("file.close", &json!({}))).unwrap();
        fonts
    };
    assert_eq!(used(false), json!([]), "the preference is off");
    assert_eq!(used(true)[0]["family"], family);
}

/// Edits in a document reopened while an undo group is open are part of the group, as in one opened then.
#[test]
fn a_reopened_document_joins_the_open_undo_group() {
    let mut s = open(&["A", "B"]);
    close(&mut s, "B");
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    reopen(&mut s, 0).unwrap();
    let nodes = s.active().unwrap().doc.node_count();
    rect(&mut s);
    rect(&mut s);
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(s.active().unwrap().doc.node_count(), nodes, "canceling the group takes both back");
}

/// A document whose file is no longer the version that closed is not left to be read again.
#[test]
fn a_document_whose_file_changed_keeps_its_content_past_the_limit() {
    let folder = vectorcraft_testkit::TempDir::new("closed-changed");
    let mut s = open(&["Changed before", "Changed", "Same", "Open"]);
    let paths = [0, 1, 2].map(|index| {
        let path = folder.join(format!("{index}.vectorcraft")).to_string_lossy().into_owned();
        s.set_active(index);
        s.execute("document.save", &json!({"path": path})).unwrap();
        path
    });
    let changed_before = s.documents()[0].uid;
    s.closing_over_changed_files(vec![changed_before]);
    for _ in 0..3 {
        s.keep_closed(None, |s| s.execute("file.close", &json!({"index": 0}))).unwrap();
    }
    std::fs::write(&paths[1], b"another version").unwrap();
    // Room for two of the three contents.
    s.history_budget = s.closed.content_bytes() - 1;
    s.trim_histories();
    let left: Vec<_> = s.closed_documents().iter().map(|c| (c.title(), c.is_kept())).collect();
    assert_eq!(left, [("2.vectorcraft", false), ("1.vectorcraft", true), ("0.vectorcraft", true)]);
}

/// An image replaced since the last save is kept with the version saved, and counts beside the one that replaced it.
/// A file that both versions hold counts once.
#[test]
fn a_replaced_image_that_the_saved_version_holds_counts_toward_the_limit() {
    const SIZE: usize = 100_000;
    let bytes = |replaces: bool| {
        let mut s = open(&["A"]);
        let blob = |b: u8| vectorcraft_doc::ImageBlob::new("image/png", vec![b; SIZE]);
        s.edit("Place", |d, _| {
            d.images.insert("old".into(), blob(1));
            Ok(())
        })
        .unwrap();
        let st = s.doc_mut().unwrap();
        st.saved_doc = st.doc.clone();
        if replaces {
            s.edit("Update", |d, _| {
                d.images.clear();
                d.images.insert("new".into(), blob(2));
                Ok(())
            })
            .unwrap();
        }
        close(&mut s, "A");
        s.closed.content_bytes()
    };
    let (one, two) = (bytes(false), bytes(true));
    assert!((SIZE..2 * SIZE).contains(&one), "{one}");
    assert!((2 * SIZE..3 * SIZE).contains(&two), "{two}");
}

/// The closed document's steps go before any of the open document's.
#[test]
fn closed_histories_give_way_to_open_ones() {
    let mut s = open(&["A", "B"]);
    moved_rects(&mut s, 50, 12);
    assert!(s.set_active(0));
    moved_rects(&mut s, 50, 12);
    let steps = s.documents()[0].history.undo.len();
    s.history_budget = s.documents()[0].history.bytes();
    close(&mut s, "B");
    assert_eq!(s.documents()[0].history.undo.len(), steps);
    assert!(s.closed_documents()[0].is_kept(), "the newest one's content stays");
    reopen(&mut s, 0).unwrap();
    let st = s.active().unwrap();
    assert_eq!(st.title(), "B");
    assert!(st.history.undo.is_empty() && st.is_dirty(), "its edits are kept without their steps");
}

/// Past the memory limit an unchanged native file is left to be read again, the oldest document
/// with unsaved changes leaves the list, and the newest one stays.
#[test]
fn past_the_limit_files_are_read_again_and_the_newest_edits_stay() {
    let folder = vectorcraft_testkit::TempDir::new("closed-documents");
    let path = folder.join("saved.vectorcraft").to_string_lossy().into_owned();
    let mut s = open(&["Saved", "Old", "New", "Open"]);
    s.set_active(0);
    s.execute("document.save", &json!({"path": path})).unwrap();
    let saved = s.active().unwrap().uid;
    for index in [1, 2] {
        s.set_active(index);
        rect(&mut s);
    }
    s.set_active(3);
    for _ in 0..3 {
        s.keep_closed(None, |s| s.execute("file.close", &json!({"index": 0}))).unwrap();
    }
    assert_eq!(s.closed_documents().len(), 3, "the default limit holds all three");
    assert!(s.closed_documents().iter().all(ClosedDocument::is_kept));

    s.history_budget = 0;
    s.trim_histories();
    let left: Vec<_> = s.closed_documents().iter().map(|c| (c.title(), c.is_kept())).collect();
    assert_eq!(left, [("New", true), ("saved.vectorcraft", false)]);
    assert_eq!(s.reopen_closed(saved), None, "only its file is left");
    assert_eq!(s.closed_documents().len(), 2, "it stays on the list");

    // Read again, it takes the closed one's place.
    let index = s.add_document(vectorcraft_doc::Document::new(10.0, 10.0), Some(path));
    assert_eq!((index, s.place_reopened(saved, index)), (1, 0));
    assert_eq!(order(&s), "saved.vectorcraftOpen");
    // New closed after it and goes back between the two.
    assert_eq!(reopen(&mut s, 0), Some(1));
}
