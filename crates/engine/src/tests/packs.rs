//! Language packs (`proof.packs`, `proof.installPack`, `proof.removePack`, #4936): an installed pack
//! spell-checks its language in the documents, an install needs downloads on, and a pack installed
//! in the background reaches the documents once it ends.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::json;

use crate::packs::{self, Backend, Cancel, Pack};
use crate::*;

include!("support/packs.rs");

/// Writes a small Swedish pack with patterns into `packs/sv`. Its words are made up: VectorCraft has
/// no break points of its own in Swedish, so any it uses come from the pack.
fn write_swedish_pack(packs: &Path) {
    let dir = packs.join("sv");
    std::fs::create_dir_all(dir.join("LICENCES")).unwrap();
    std::fs::write(dir.join("pack.toml"), "locale = \"sv\"\nname = \"Svenska (test)\"\nlicence = \"MIT\"\n").unwrap();
    std::fs::write(dir.join("LICENCES").join("COPYING"), "Test licence text.").unwrap();
    std::fs::write(dir.join("spelling.aff"), "SET UTF-8\n").unwrap();
    std::fs::write(dir.join("spelling.dic"), "1\nhuizenblok\n").unwrap();
    std::fs::write(dir.join("hyphenation.pat"), "hui1zen1blok\n").unwrap();
}

#[test]
fn a_pack_in_the_font_store_checks_its_language_until_it_is_removed() {
    let _turn = packs_lock();
    let root = folder("store");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    let without = unknown(&mut s);
    // A pack another Craft app installed into the shared store.
    let store = packs::font_store_in(root.clone());
    write_dutch_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    assert_eq!(unknown(&mut s), [("fietz".to_string(), "nl".to_string())], "checked in Dutch by the pack");
    assert_eq!(installed_locales(&mut s), ["nl"]);
    let listed = s.execute("proof.packs", &json!({})).unwrap();
    assert_eq!((listed["available"].clone(), listed["downloads"].clone()), (json!(true), json!(false)), "downloads stay off");
    let before = s.doc().unwrap().revision;
    assert_eq!(s.execute("proof.removePack", &json!({"locale": "NL"})).unwrap()["installed"], false);
    assert!(s.doc().unwrap().revision > before, "the document is laid out again");
    assert_eq!(unknown(&mut s), without, "checked as before the pack");
    assert!(installed_locales(&mut s).is_empty());
    assert!(s.execute("proof.removePack", &json!({"locale": "nl"})).is_err(), "no longer installed");
}

/// Swedish area type on screen breaks a line at the pack's point once the pack is installed, and stops
/// once it is removed: a renderer that drew it before draws what a new one does, both times.
#[test]
fn hyphenated_type_is_laid_out_again_when_its_pack_changes() {
    let _turn = packs_lock();
    let root = folder("hyphenation");
    let _reset = Reset(root.clone());
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let made = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Het huizenblok", "size": 24, "area": {"width": 128, "height": 150}}));
    let id = made.unwrap()["id"].clone();
    s.execute("text.setFormat", &json!({"ids": [id], "language": "Swedish", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let region = craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0);
    let fresh = |s: &Session| vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, true).pixels;
    let store = packs::font_store_in(root.clone());
    packs::set_backend(Some(store.clone()));
    let mut kept = vectorcraft_render::Renderer::new();
    let mut drawn = |s: &Session| kept.render_region(&s.doc().unwrap().doc, region, 1.0, true).pixels;
    let without = drawn(&s);
    assert_eq!(without, fresh(&s));
    // A pack another Craft app installed.
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    let hyphenated = drawn(&s);
    assert_ne!(hyphenated, without, "the pack's break is on screen");
    assert_eq!(hyphenated, fresh(&s), "as a new renderer draws it");
    s.execute("proof.removePack", &json!({"locale": "sv"})).unwrap();
    assert_eq!(drawn(&s), without, "the word is whole again");
}

/// The first part of a word at the start of the second frame moves up into the free line at the end
/// of the first when a pack lets the word break, though no frame's own text wraps another way.
/// Without the pack the word is whole again. When laying the document out with the pack failed, the
/// word moves at the next change of the fonts.
#[test]
fn a_word_at_a_frame_boundary_moves_when_its_pack_changes() {
    let _turn = packs_lock();
    let root = folder("thread-boundary");
    let _reset = Reset(root.clone());
    let store = packs::font_store_in(root.clone());
    packs::set_backend(Some(store.clone()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    // One line of 24 pt type fits the first frame, and the whole word fits the second.
    let made = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Het huizenblok", "size": 24, "area": {"width": 128, "height": 40}}));
    let first = made.unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [first], "language": "Swedish", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 128, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het", "huizenblok"], "no pack");
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store.clone()));
    s.poll_language_packs();
    assert_eq!(frames(&s, [first, second]), ["Het huizen", "blok"]);
    s.execute("proof.removePack", &json!({"locale": "sv"})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het", "huizenblok"], "the pack removed");
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    let st = s.doc_mut().unwrap();
    st.measuring_failed(st.doc.clone(), crate::cmd::fonts::generation());
    crate::cmd::fonts::fonts_changed();
    let written = s.with_layout_now(|s| frames(s, [first, second]));
    assert_eq!(written, ["Het huizen", "blok"], "a copy laid out to be written after a layout that failed");
    assert_eq!(frames(&s, [first, second]), ["Het", "huizenblok"], "the open document stays as it was");
    s.poll_fonts();
    assert_eq!(frames(&s, [first, second]), ["Het huizen", "blok"], "after a layout that failed");
}

/// A Sanskrit word breaks between two linked frames with no pack. A pack that lists the word as one
/// that never breaks moves it whole into the second frame, until the pack is removed.
#[test]
fn a_sanskrit_word_moves_between_frames_when_a_pack_lists_it_as_an_exception() {
    use vectorcraft_doc::{CharStyle, TextObject};

    let _turn = packs_lock();
    let root = folder("thread-exception");
    let _reset = Reset(root.clone());
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let store = packs::font_store_in(root.clone());
    packs::set_backend(Some(store.clone()));
    let word = "किकिकिकि";
    let text = format!("Het {word}");
    // The first frame takes one line with half of the word and its hyphen, in whichever font has the letters.
    let width = |text: &str| {
        let style = CharStyle { size: 24.0, ..CharStyle::default() };
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &TextObject::point(craft_geom::Point::ZERO, text, style));
        laid.glyphs.iter().map(|g| g.advance).sum::<f64>()
    };
    let (half, whole) = (width("Het किकि"), width(&text));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    let area = json!({"width": (half + whole) / 2.0, "height": 40});
    let first = s.execute("text.create", &json!({"x": 10, "y": 10, "text": text, "size": 24, "area": area})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [first], "language": "Sanskrit", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": whole, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het किकि", "किकि"], "no pack");
    let dir = store.packs_dir().join("sa");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pack.toml"), "locale = \"sa\"\nname = \"Sanskrit (test)\"\nlicence = \"MIT\"\n").unwrap();
    std::fs::write(dir.join("hyphenation.pat"), format!("\\hyphenation{{{word}}}\nक1ख\n")).unwrap();
    packs::set_backend(Some(store));
    s.poll_language_packs();
    assert_eq!(frames(&s, [first, second]), ["Het", word], "the pack's exception");
    s.execute("proof.removePack", &json!({"locale": "sa"})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het किकि", "किकि"], "the pack removed");
}

/// A copy the fonts change under while it is laid out to be written is not marked as laid out in the
/// new ones, so it is laid out again.
#[test]
fn a_copy_the_fonts_change_under_is_not_marked_as_laid_out_in_them() {
    use crate::cmd::fonts::{fonts_changed, generation};
    let mut doc = Arc::new(Document::new(200.0, 200.0));
    Session::lay_out_copy(&mut doc, |doc| {
        Arc::make_mut(doc).title = "laid out".into();
        fonts_changed();
        Ok(None)
    });
    assert_eq!(doc.title, "laid out");
    assert_ne!(doc.type_measured.get(), 0, "it was laid out in the fonts before");
    assert_ne!(doc.type_measured.get(), generation());
}

/// The text of each of the frames `ids`, without the space at its end.
fn frames(s: &Session, ids: [u64; 2]) -> [String; 2] {
    ids.map(|id| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text().trim().to_string(),
        _ => panic!("not text"),
    })
}

/// A story in two linked frames flows between them again when its pack changes: the pack's break
/// makes room for two more words in the first frame. It is not an edit.
#[test]
fn a_story_in_linked_frames_flows_again_when_its_pack_changes() {
    let _turn = packs_lock();
    let root = folder("threads");
    let _reset = Reset(root.clone());
    let store = packs::font_store_in(root.clone());
    packs::set_backend(Some(store.clone()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    // Two lines of 24 pt type fit the first frame.
    let made =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Het huizenblok en de fiets", "size": 24, "area": {"width": 128, "height": 68}}));
    let first = made.unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [first], "language": "Swedish", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 128, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok", "en de fiets"], "no pack");
    s.doc_mut().unwrap().mark_saved();
    let steps = s.doc().unwrap().history.undo.len();
    // A pack another Craft app installed.
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    s.poll_language_packs();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok en de", "fiets"], "Het huizen-, blok en de");
    s.execute("proof.removePack", &json!({"locale": "sv"})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok", "en de fiets"], "the pack removed");
    let st = s.doc().unwrap();
    assert!(!st.is_dirty(), "a saved document stays saved");
    assert_eq!(st.history.undo.len(), steps, "no undo step");
}

/// Removing a pack while the Type tool types keeps the typing as its own undo step, and the caret
/// follows its text into the second frame: what is typed next goes right after it.
#[test]
fn typing_goes_on_after_the_same_letter_when_a_pack_change_moves_it_to_another_frame() {
    let _turn = packs_lock();
    let root = folder("typing");
    let _reset = Reset(root.clone());
    let store = packs::font_store_in(root.clone());
    write_swedish_pack(&store.packs_dir());
    packs::set_backend(Some(store));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    let made =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Het huizenblok en de fiets", "size": 24, "area": {"width": 128, "height": 68}}));
    let first = made.unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [first], "language": "Swedish", "hyphenate": true, "composer": "singleLine"})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 128, "height": 150})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first, second]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok en de", "fiets"], "Het huizen-, blok en de");
    s.execute("select.set", &json!({"ids": [first]})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    let caret = "Het huizenblok en".len();
    s.set_tool_option("textSelection", &json!({"editing": first, "anchor": caret, "caret": caret}));
    let steps = s.doc().unwrap().history.undo.len();
    s.tool_text("i", ViewInfo::default()).unwrap();
    assert!(s.typing_in_progress());
    s.execute("proof.removePack", &json!({"locale": "sv"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "the typing is its own undo step");
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok", "eni de fiets"], "the pack removed");
    assert_eq!(s.tool_options()["editing"], second, "the Type tool edits the frame that holds the caret's text");
    s.tool_text("l", ViewInfo::default()).unwrap();
    s.keep_typing().unwrap();
    assert_eq!(frames(&s, [first, second]), ["Het huizenblok", "enil de fiets"], "typed after the same letter");
}

/// Downloading is turned on in the shared store only by the app for the person's click
/// (`packs::enable_downloads`); a backend that can't (a stand-in) refuses.
#[test]
fn the_persons_click_turns_downloading_on_in_the_shared_store() {
    let _turn = packs_lock();
    let root = folder("consent");
    let _reset = Reset(root.clone());
    let mut s = dutch_session();
    assert!(packs::enable_downloads().is_err(), "no store");
    packs::set_backend(Some(Arc::new(Listing { dir: root.clone(), packs: vec![] })));
    assert!(packs::enable_downloads().is_err(), "a backend that can't turn it on");
    packs::set_backend(Some(packs::font_store_in(root.clone())));
    assert_eq!(s.execute("proof.packs", &json!({})).unwrap()["downloads"], false);
    packs::enable_downloads().unwrap();
    assert_eq!(s.execute("proof.packs", &json!({})).unwrap()["downloads"], true, "the store the agent opened sees it on");
}
