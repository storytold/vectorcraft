//! Inline graphics in text: `text.insertInline`, editing over them, undo, following their symbol.

use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::INLINE_CHAR;
use vectorcraft_doc::{Node, NodeId, NodeKind, TextObject};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

include!("../../../engine/src/tests/support/inline.rs");

fn inline_count(t: &TextObject) -> usize {
    t.runs.iter().filter(|r| r.inline.is_some()).count()
}

#[test]
fn insert_inline_places_a_symbol_as_one_character() {
    let mut s = session();
    circle_symbol(&mut s, "Tap", 10.0);
    let id = text(&mut s, "Tap: add");
    let before = obj(&s, id).bounds().unwrap();
    let r = s.execute("text.insertInline", &json!({"id": id.0, "at": 0, "symbol": "Tap", "scale": 1.5, "shift": 1})).unwrap();
    assert_eq!(r, json!({"id": id.0, "caret": INLINE_CHAR.len_utf8()}));
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), format!("{INLINE_CHAR}Tap: add"));
    let art = t.runs[0].inline.as_ref().unwrap();
    assert_eq!((art.symbol.as_str(), art.scale, art.baseline_shift), ("Tap", 1.5, 1.0));
    // Resolved from the symbol (a 10 pt circle), and the text grew by the art (30 pt wide).
    let b = art.bounds.unwrap();
    assert!((b.width() - 10.0).abs() < 0.5 && (b.height() - 10.0).abs() < 0.5, "{b:?}");
    let after = t.bounds().unwrap();
    assert!((after.width() - before.width() - 30.0).abs() < 1.0, "{before:?} → {after:?}");
    // It takes the style of the text it sits in.
    assert_eq!(t.runs[0].style.size, 20.0);
    // text.getRange reports it.
    let g = s.execute("text.getRange", &json!({"id": id.0, "start": 0, "end": 3})).unwrap();
    assert_eq!(g["runs"][0]["inline"], json!({"symbol": "Tap", "scale": 1.5, "baseline_shift": 1.0}));
    assert_eq!(g["text"], json!(INLINE_CHAR.to_string()));
    // One undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(inline_count(&obj(&s, id)), 0);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(inline_count(&obj(&s, id)), 1);
    // Deleting any part of its character deletes it whole.
    s.execute("text.editRange", &json!({"id": id.0, "start": 1, "end": 3})).unwrap();
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), "Tap: add");
    assert_eq!(inline_count(&t), 0);
}

#[test]
fn insert_inline_rejects_junk() {
    let mut s = session();
    circle_symbol(&mut s, "Dot", 8.0);
    let id = text(&mut s, "abc");
    let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    for p in [
        json!({"id": id.0, "symbol": "Nope"}),
        json!({"id": id.0, "symbol": 7}),
        json!({"id": id.0, "symbol": "Dot", "scale": 0}),
        json!({"id": id.0, "symbol": "Dot", "scale": -1}),
        json!({"id": id.0, "symbol": "Dot", "scale": 1e9}),
        json!({"id": id.0, "symbol": "Dot", "shift": "up"}),
        json!({"id": id.0, "symbol": "Dot", "at": -3}),
        json!({"id": "x", "symbol": "Dot"}),
        json!({"id": rect["id"], "symbol": "Dot"}),
        json!({"id": 999999, "symbol": "Dot"}),
        json!({"symbol": "Dot"}),
    ] {
        assert!(s.execute("text.insertInline", &p).is_err(), "{p}");
    }
    assert_eq!(inline_count(&obj(&s, id)), 0);
    // An offset past the end is refused, and a saved step puts the symbol at the end.
    let past = json!({"id": id.0, "at": 99, "symbol": "Dot"});
    let e = s.execute("text.insertInline", &past).unwrap_err().to_string();
    assert!(e.contains("`at` must be"), "{e}");
    assert_eq!(inline_count(&obj(&s, id)), 0);
    let r = s.replay("text.insertInline", &past).unwrap();
    // An offset inside a character lands on its boundary.
    assert_eq!(r["caret"], json!(3 + INLINE_CHAR.len_utf8()));
    s.execute("text.insertInline", &json!({"id": id.0, "at": 4, "symbol": "Dot"})).unwrap();
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), format!("abc{INLINE_CHAR}{INLINE_CHAR}"));
    assert_eq!(inline_count(&t), 2);
    // A document without symbols has nothing to insert.
    let mut s = session();
    let id = text(&mut s, "abc");
    assert!(s.execute("text.insertInline", &json!({"id": id.0})).is_err());
}

fn threaded_inline_story() -> (Session, NodeId, NodeId) {
    let mut s = session();
    s.prefs.real_time_drawing = false;
    circle_symbol(&mut s, "Dot", 8.0);
    let first =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc", "size": 12, "area": {"width": 150, "height": 20}})).unwrap();
    let first = NodeId(first["id"].as_u64().unwrap());
    let second = s.execute("text.thread.add", &json!({"from": first.0, "rect": [200, 10, 150, 200]})).unwrap();
    let second = NodeId(second["id"].as_u64().unwrap());
    assert_eq!(obj(&s, first).plain_text(), "Aaaa\n");
    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    (s, first, second)
}

#[test]
fn inline_offset_can_reach_text_that_reflows_into_the_editing_frame() {
    let (mut s, first, _) = threaded_inline_story();
    let steps = s.doc().unwrap().history.undo.len();
    s.set_tool_option("textSelection", &json!({"editing": first.0, "anchor": 4, "caret": 5}));
    s.tool_text("x", ViewInfo::default()).unwrap();
    assert!(s.typing_in_progress());
    // The typing takes the next line into the frame at once.
    assert_eq!(obj(&s, first).plain_text(), "AaaaxBbbb\n");
    let placed = s.execute("text.insertInline", &json!({"id": first.0, "at": 7, "symbol": "Dot"})).unwrap();
    assert_eq!(placed["caret"], json!(7 + INLINE_CHAR.len_utf8()));
    assert_eq!(obj(&s, first).plain_text(), format!("AaaaxBb{INLINE_CHAR}bb\n"));
    let undo = &s.doc().unwrap().history.undo;
    assert_eq!(undo.len(), steps + 2);
    assert_eq!(undo[steps].label, "Typing");
    assert_eq!(undo[steps + 1].label, "Insert Inline Symbol");
}

#[test]
fn inline_offset_past_the_reflowed_frame_is_refused_after_typing() {
    let (mut s, first, second) = threaded_inline_story();
    let steps = s.doc().unwrap().history.undo.len();
    s.set_tool_option("textSelection", &json!({"editing": first.0, "anchor": 1, "caret": 1}));
    s.tool_key(ToolKey::Enter, Mods::default(), ViewInfo::default()).unwrap();
    assert!(s.typing_in_progress());
    assert_eq!(obj(&s, first).plain_text(), "A\n");
    let error = s.execute("text.insertInline", &json!({"id": first.0, "at": 4, "symbol": "Dot"})).unwrap_err().to_string();
    assert!(error.contains("`at` must be from 0 to 2, not 4"), "{error}");
    assert_eq!(obj(&s, first).plain_text(), "A\n");
    assert_eq!(obj(&s, second).plain_text(), "aaa\nBbbb\nCccc");
    let undo = &s.doc().unwrap().history.undo;
    assert_eq!(undo.len(), steps + 1);
    assert_eq!(undo[steps].label, "Typing");
}

#[test]
fn inline_offset_can_reach_text_that_reflows_into_the_next_frame() {
    let (mut s, first, second) = threaded_inline_story();
    let at = obj(&s, second).plain_text().len() + 1;
    s.set_tool_option("textSelection", &json!({"editing": first.0, "anchor": 1, "caret": 1}));
    s.tool_key(ToolKey::Enter, Mods::default(), ViewInfo::default()).unwrap();
    assert!(s.typing_in_progress());
    assert_eq!(obj(&s, second).plain_text(), "aaa\nBbbb\nCccc");
    let placed = s.execute("text.insertInline", &json!({"id": second.0, "at": at, "symbol": "Dot"})).unwrap();
    assert_eq!(placed["caret"], json!(at + INLINE_CHAR.len_utf8()));
    assert_eq!(obj(&s, first).plain_text(), "A\n");
    assert_eq!(obj(&s, second).plain_text(), format!("aaa\nBbbb\nC{INLINE_CHAR}ccc"));
}

#[test]
fn inline_offset_can_fall_past_the_next_frame_after_reflow() {
    let (mut s, first, second) = threaded_inline_story();
    let at = obj(&s, second).plain_text().len();
    let steps = s.doc().unwrap().history.undo.len();
    s.set_tool_option("textSelection", &json!({"editing": first.0, "anchor": 4, "caret": 5}));
    s.tool_text("x", ViewInfo::default()).unwrap();
    assert!(s.typing_in_progress());
    assert_eq!(obj(&s, second).plain_text(), "Cccc");
    let error = s.execute("text.insertInline", &json!({"id": second.0, "at": at, "symbol": "Dot"})).unwrap_err().to_string();
    assert!(error.contains("`at` must be from 0 to 4, not 9"), "{error}");
    assert_eq!(obj(&s, first).plain_text(), "AaaaxBbbb\n");
    assert_eq!(obj(&s, second).plain_text(), "Cccc");
    let undo = &s.doc().unwrap().history.undo;
    assert_eq!(undo.len(), steps + 1);
    assert_eq!(undo[steps].label, "Typing");
}

#[test]
fn type_tool_inserts_at_its_caret_and_deletes_the_graphic_whole() {
    let mut s = session();
    circle_symbol(&mut s, "Mana", 10.0);
    s.execute("symbol.setCurrent", &json!({"name": "Mana"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 50.0, 300.0), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    s.tool_text("Pay ", v).unwrap();
    // The menu item: no params, inside a typing session.
    let r = s.execute("text.insertInline", &json!({})).unwrap();
    assert_eq!(r["id"], json!(id.0));
    assert_eq!(s.tool_options()["caret"], json!(4 + INLINE_CHAR.len_utf8()));
    s.tool_text(" now", v).unwrap();
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), format!("Pay {INLINE_CHAR} now"));
    assert_eq!(inline_count(&t), 1);
    assert_eq!(t.runs.iter().find(|r| r.inline.is_some()).unwrap().inline.as_ref().unwrap().symbol, "Mana");
    // Back over " now", then the graphic: one Backspace removes it whole.
    for _ in 0..5 {
        s.tool_key(ToolKey::Backspace, Mods::default(), v).unwrap();
    }
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), "Pay ");
    assert_eq!(inline_count(&t), 0);
    // Undo brings it back.
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(inline_count(&obj(&s, id)), 1);
}

/// A graphic inserted while typing keeps the typing first, as a step of its own, and goes in at the
/// caret after it, with Performance › Real-time Drawing and Editing off too.
#[test]
fn inserting_while_typing_keeps_the_typing() {
    let mut s = session();
    s.prefs.real_time_drawing = false;
    // The new type starts empty.
    s.prefs.placeholder_text = false;
    circle_symbol(&mut s, "Mana", 10.0);
    s.execute("symbol.setCurrent", &json!({"name": "Mana"})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 50.0, 300.0), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    s.tool_text("Pay ", v).unwrap();
    // A refused offset leaves the typing in progress; the offset can lie in the typed text.
    let undo = s.doc().unwrap().history.undo.len();
    let e = s.execute("text.insertInline", &json!({"at": 5})).unwrap_err().to_string();
    assert!(e.contains("`at` must be from 0 to 4, not 5"), "{e}");
    assert!(s.typing_in_progress());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    s.execute("text.insertInline", &json!({"at": 4})).unwrap();
    assert_eq!(obj(&s, id).plain_text(), format!("Pay {INLINE_CHAR}"));
    let labels: Vec<String> = s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
    assert_eq!(labels[labels.len() - 2..], ["Typing", "Insert Inline Symbol"], "{labels:?}");
}

/// Copied type that holds an inline graphic, pasted over itself, is not an edit. Pasted at a caret
/// it makes one undo step with what is typed after it. The type is as drawn or scaled.
#[test]
fn pasting_type_with_an_inline_graphic_over_itself_is_no_edit() {
    let v = ViewInfo::default();
    let graphic = (1, 1 + INLINE_CHAR.len_utf8());
    for scale in [None, Some((200, 200)), Some((300, 100))] {
        let mut s = session();
        circle_symbol(&mut s, "Dot", 10.0);
        let id = text(&mut s, "ab");
        s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Dot", "scale": 1.5, "shift": 1})).unwrap();
        if let Some((sx, sy)) = scale {
            s.execute("object.scale", &json!({"ids": [id.0], "sx": sx, "sy": sy})).unwrap();
        }
        let original = obj(&s, id);
        assert!(original.runs[1].inline.as_ref().unwrap().bounds.is_some());
        let len = original.plain_text().len();
        let undo = s.doc().unwrap().history.undo.len();
        s.select_tool("type", v).unwrap();
        // Copies `from` and pastes it over `to`, passing the copy as the Paste command does.
        let paste = |s: &mut Session, from: (usize, usize), to: (usize, usize)| {
            let clip = cmd::clipboard::Clipboard::of_type(s.doc().unwrap(), id, Some(from.0..from.1)).unwrap();
            let copied = clip.type_range.unwrap();
            s.set_tool_option("textSelection", &json!({"id": id.0, "start": to.0, "end": to.1}));
            s.set_tool_option("copy", &json!(*copied));
            s.tool_text(&copied.text(), v).unwrap();
            s.set_tool_option("copy", &json!([]));
        };
        for range in [(0, len), graphic] {
            paste(&mut s, range, range);
            assert_eq!(s.tool_options()["typing"], json!(false), "{scale:?} {range:?}");
            assert_eq!(obj(&s, id), original, "{scale:?} {range:?}");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{scale:?} {range:?}");
        }
        paste(&mut s, graphic, (len, len));
        s.tool_text("!", v).unwrap();
        s.keep_typing().unwrap();
        let t = obj(&s, id);
        assert_eq!(t.plain_text(), format!("a{INLINE_CHAR}b{INLINE_CHAR}!"));
        assert_eq!(t.runs[3], original.runs[1], "{scale:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{scale:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(obj(&s, id), original, "{scale:?}");
    }
}

#[test]
fn inline_graphics_follow_their_symbol() {
    let mut s = session();
    circle_symbol(&mut s, "Dot", 10.0);
    let id = text(&mut s, "ab");
    s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Dot", "scale": 1})).unwrap();
    let w0 = obj(&s, id).bounds().unwrap().width();
    // Redefine the symbol as a 2:1 ellipse: the graphic (20 pt tall) widens to 40 pt.
    let e = s.execute("shape.ellipse", &json!({"x": 300, "y": 300, "width": 40, "height": 20})).unwrap();
    s.execute("select.set", &json!({"ids": [e["id"]]})).unwrap();
    s.execute("symbol.update", &json!({"name": "Dot"})).unwrap();
    let t = obj(&s, id);
    let b = t.runs[1].inline.as_ref().unwrap().bounds.unwrap();
    assert!((b.width() / b.height() - 2.0).abs() < 0.1, "{b:?}");
    let w1 = t.bounds().unwrap().width();
    assert!((w1 - w0 - 20.0).abs() < 1.5, "{w0} → {w1}");
    // Deleting the symbol leaves an empty slot (nothing drawn), and doesn't crash rendering.
    s.execute("symbol.delete", &json!({"name": "Dot"})).unwrap();
    let t = obj(&s, id);
    assert!(t.runs[1].inline.as_ref().unwrap().bounds.is_none());
    let _ = s.execute("document.serialize", &json!({"format": "png"})).unwrap();
    let _ = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    let _ = s.execute("document.serialize", &json!({"format": "pdf"})).unwrap();
}

/// The first text in tree `n`, its opacity mask art included.
fn first_text(n: &Node) -> Option<TextObject> {
    if let NodeKind::Text(t) = &n.kind {
        return Some((**t).clone());
    }
    if let Some(t) = n.extras().mask.as_deref().and_then(|m| first_text(&m.art)) {
        return Some(t);
    }
    n.children().into_iter().flatten().find_map(|c| first_text(c))
}

/// The first text in the art of symbol `name`.
fn art_text(s: &Session, name: &str) -> TextObject {
    let d = &s.doc().unwrap().doc;
    first_text(&d.symbols.iter().find(|x| x.name == name).unwrap().art).unwrap()
}

/// A symbol made from type with an inline graphic: when the symbol the graphic shows changes, the
/// type in the symbol's art is laid out again, the symbol's art takes its new size, and an inline
/// graphic of that symbol follows. Undo, redo and opening a saved copy keep it so.
#[test]
fn inline_graphics_in_symbol_art_follow_their_symbol() {
    let mut s = session();
    circle_symbol(&mut s, "Dot", 10.0);
    let id = text(&mut s, "ab");
    s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Dot", "scale": 1})).unwrap();
    s.execute("symbol.new", &json!({"name": "Holder", "ids": [id.0]})).unwrap();
    let line = text(&mut s, "x");
    s.execute("text.insertInline", &json!({"id": line.0, "at": 0, "symbol": "Holder", "scale": 1})).unwrap();
    let held = art_text(&s, "Holder");
    let w0 = held.cached_bounds.unwrap().width();
    let holder0 = s.doc().unwrap().doc.symbol_art_bounds("Holder").unwrap();
    redefine_as_wide_ellipse(&mut s, "Dot");
    let d = &s.doc().unwrap().doc;
    let held = art_text(&s, "Holder");
    let b = inline_bounds(&held).unwrap();
    assert!((b.width() / b.height() - 2.0).abs() < 0.1, "{b:?}");
    assert_eq!(Some(b), d.symbol_art_bounds("Dot"));
    let w1 = held.cached_bounds.unwrap().width();
    assert!((w1 - w0 - 20.0).abs() < 1.5, "{w0} → {w1}");
    assert!(held.cached_ink.is_some() && !held.cached_baselines.is_empty());
    let holder1 = d.symbol_art_bounds("Holder").unwrap();
    assert!(holder1.width() > holder0.width() + 1.0, "{holder0:?} → {holder1:?}");
    assert_eq!(inline_bounds(&obj(&s, line)), Some(holder1), "an inline graphic of the holder follows it");
    // Undo and redo.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!((art_text(&s, "Holder").cached_bounds.unwrap().width() - w0).abs() < 1e-6);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!((art_text(&s, "Holder").cached_bounds.unwrap().width() - w1).abs() < 1e-6);
    // Opening a saved copy measures it the same way.
    let doc = (*s.doc().unwrap().doc).clone();
    let mut back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    back.title = "copy".into();
    let mut s2 = Session::new();
    s2.add_document(back, None);
    let held2 = art_text(&s2, "Holder");
    assert_eq!(inline_bounds(&held2), s2.doc().unwrap().doc.symbol_art_bounds("Dot"));
    assert!((held2.cached_bounds.unwrap().width() - w1).abs() < 1e-6);
    assert_eq!(inline_bounds(&obj(&s2, line)), s2.doc().unwrap().doc.symbol_art_bounds("Holder"));
}

/// Paste centers type by the size its inline graphic has in the document now, and Libraries centers
/// an instance by the symbols that come with it, one of which shows another one inline.
#[test]
fn type_is_centered_with_its_inline_graphics_at_the_documents_size() {
    let mut s = session();
    circle_symbol(&mut s, "Dot", 10.0);
    let id = text(&mut s, "ab");
    s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Dot", "scale": 1})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let copied = obj(&s, id).cached_bounds.unwrap();
    redefine_as_wide_ellipse(&mut s, "Dot");
    let centered = |s: &Session, r: serde_json::Value| {
        let b = s.doc().unwrap().doc.bounds_of(&[NodeId(r["ids"][0].as_u64().unwrap())], true).unwrap();
        assert!((b.center() - craft_geom::Point::new(300.0, 200.0)).hypot() < 1e-6, "{b:?}");
        b
    };
    let r = s.execute("edit.paste", &json!({"center": [300, 200]})).unwrap();
    let b = centered(&s, r);
    assert!(b.width() > copied.width() + 1.0, "CONTROL: the graphic is wider now: {b:?} from {copied:?}");

    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Holder"})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [instance]})).unwrap();
    let item = s.execute("library.add", &json!({"kind": "graphic"})).unwrap()["id"].clone();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let r = s.execute("library.use", &json!({"kind": "graphic", "item": item, "center": [300, 200]})).unwrap();
    let b = centered(&s, r);
    assert!(b.width() > copied.width() + 1.0, "the graphic is as wide in the instance: {b:?} from {copied:?}");
}

/// Type with an inline graphic in an opacity mask and in a pattern tile follows its symbol.
#[test]
fn inline_graphics_in_masks_and_pattern_tiles_follow_their_symbol() {
    let mut s = session();
    circle_symbol(&mut s, "Dot", 10.0);
    let masked = text(&mut s, "ab");
    s.execute("text.insertInline", &json!({"id": masked.0, "at": 1, "symbol": "Dot"})).unwrap();
    let owner = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 20, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap());
    s.edit("Mask", |d, _| {
        let art = d.remove(masked)?;
        d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
        Ok(())
    })
    .unwrap();
    let tiled = text(&mut s, "cd");
    s.execute("text.insertInline", &json!({"id": tiled.0, "at": 1, "symbol": "Dot"})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [tiled.0], "name": "Tile", "edit": false})).unwrap();
    redefine_as_wide_ellipse(&mut s, "Dot");
    let d = &s.doc().unwrap().doc;
    let want = d.symbol_art_bounds("Dot");
    let mask = first_text(&d.node(owner).unwrap().extras().mask.as_deref().unwrap().art).unwrap();
    assert_eq!(inline_bounds(&mask), want);
    let tile = d.patterns.iter().find(|p| p.name == "Tile").unwrap().art.iter().find_map(|n| first_text(n)).unwrap();
    assert_eq!(inline_bounds(&tile), want);
}

/// Symbol C shows B inline and B shows A: with the symbols listed C, B, A, a change to A reaches C
/// through B's new size.
#[test]
fn symbols_are_resolved_after_the_symbols_they_show_inline() {
    let mut s = session();
    circle_symbol(&mut s, "A", 10.0);
    for (name, shows) in [("B", "A"), ("C", "B")] {
        let t = text(&mut s, "z");
        s.execute("text.insertInline", &json!({"id": t.0, "at": 0, "symbol": shows})).unwrap();
        s.execute("symbol.new", &json!({"name": name, "ids": [t.0]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
    }
    s.edit("Reverse the symbols", |d, _| {
        d.symbols.reverse();
        Ok(())
    })
    .unwrap();
    let b0 = s.doc().unwrap().doc.symbol_art_bounds("B");
    redefine_as_wide_ellipse(&mut s, "A");
    let d = &s.doc().unwrap().doc;
    assert_eq!(inline_bounds(&art_text(&s, "B")), d.symbol_art_bounds("A"));
    assert_ne!(d.symbol_art_bounds("B"), b0);
    assert_eq!(inline_bounds(&art_text(&s, "C")), d.symbol_art_bounds("B"));
}

/// A symbol whose art shows the symbol itself inline, directly or through another symbol, is an
/// empty slot, and stays one through later edits.
#[test]
fn a_symbol_that_shows_itself_inline_is_an_empty_slot() {
    let mut s = session();
    for name in ["Loop", "P", "Q"] {
        circle_symbol(&mut s, name, 10.0);
    }
    for (name, shows) in [("Loop", "Loop"), ("P", "Q"), ("Q", "P")] {
        let t = text(&mut s, "ab");
        s.execute("text.insertInline", &json!({"id": t.0, "at": 1, "symbol": shows})).unwrap();
        s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
        s.execute("symbol.update", &json!({"name": name})).unwrap();
    }
    let line = text(&mut s, "x");
    s.execute("text.insertInline", &json!({"id": line.0, "at": 0, "symbol": "P"})).unwrap();
    for _ in 0..2 {
        for name in ["Loop", "P", "Q"] {
            assert_eq!(inline_bounds(&art_text(&s, name)), None, "{name}");
            assert_eq!(s.doc().unwrap().doc.inline_art_bounds(name), None, "{name}");
        }
        assert_eq!(inline_bounds(&obj(&s, line)), None);
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    }
    let _ = s.execute("document.serialize", &json!({"format": "png"})).unwrap();
    // Redefined without the inline graphic, Q is on no cycle, and neither is P.
    redefine_as_wide_ellipse(&mut s, "Q");
    let d = &s.doc().unwrap().doc;
    assert!(d.inline_art_bounds("P").is_some());
    assert_eq!(inline_bounds(&obj(&s, line)), d.symbol_art_bounds("P"));
    assert_eq!(inline_bounds(&art_text(&s, "P")), d.symbol_art_bounds("Q"));
    assert_eq!(d.inline_art_bounds("Loop"), None);
}

/// A rectangle `r` filled black, without a stroke.
fn filled_rect(d: &mut vectorcraft_doc::Document, r: Rect) -> Arc<Node> {
    let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    Arc::new(Node::path(d.alloc_id(), craft_geom::shapes::rectangle(r), look))
}

/// An instance of symbol `name` placed by `xf`.
fn symbol_instance(d: &mut vectorcraft_doc::Document, name: &str, xf: Affine) -> Arc<Node> {
    Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf }))
}

/// Gives symbol `name` the art `art` in a group, adding the symbol when there is none of that name.
fn set_symbol_art(d: &mut vectorcraft_doc::Document, name: &str, art: Vec<Arc<Node>>) {
    let art = Arc::new(Node::group(d.alloc_id(), art));
    match d.symbols.iter_mut().find(|x| x.name == name) {
        Some(x) => x.art = art,
        None => d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art }),
    }
}

/// An inline graphic of a symbol whose art holds an instance of another symbol is sized by that
/// symbol's art, and follows it when it changes, through undo, redo and a saved copy.
#[test]
fn an_inline_graphic_follows_the_art_of_a_symbol_nested_in_its_symbol() {
    let mut s = session();
    s.edit("Symbols", |d, _| {
        let far = filled_rect(d, Rect::new(100.0, 0.0, 160.0, 20.0));
        set_symbol_art(d, "Far", vec![far]);
        let inner = symbol_instance(d, "Far", Affine::IDENTITY);
        set_symbol_art(d, "Holder", vec![inner]);
        Ok(())
    })
    .unwrap();
    let id = text(&mut s, "ab");
    let w0 = obj(&s, id).bounds().unwrap().width();
    s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Holder", "scale": 1})).unwrap();
    let wide = Some(Rect::new(100.0, 0.0, 160.0, 20.0));
    let t = obj(&s, id);
    assert_eq!(inline_bounds(&t), wide);
    // 20 pt tall at 20 pt type and 3 times as wide: the text grows by 60 pt.
    let w1 = t.bounds().unwrap().width();
    assert!((w1 - w0 - 60.0).abs() < 1.5, "{w0} → {w1}");
    // Far redefined as a 10 × 40 rectangle: the graphic is 20 pt tall and 5 pt wide.
    s.edit("Redefine Far", |d, _| {
        let tall = filled_rect(d, Rect::new(0.0, 0.0, 10.0, 40.0));
        set_symbol_art(d, "Far", vec![tall]);
        Ok(())
    })
    .unwrap();
    let tall = Some(Rect::new(0.0, 0.0, 10.0, 40.0));
    let t = obj(&s, id);
    assert_eq!(inline_bounds(&t), tall);
    assert_eq!(s.doc().unwrap().doc.symbol_art_bounds("Holder"), tall);
    let w2 = t.bounds().unwrap().width();
    assert!((w2 - w0 - 5.0).abs() < 1.5, "{w0} → {w2}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(inline_bounds(&obj(&s, id)), wide);
    assert!((obj(&s, id).bounds().unwrap().width() - w1).abs() < 1e-6);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(inline_bounds(&obj(&s, id)), tall);
    // Opening a saved copy measures it the same way.
    let doc = (*s.doc().unwrap().doc).clone();
    let mut back = vectorcraft_format::load(&vectorcraft_format::save(&doc, false)).unwrap();
    back.title = "copy".into();
    let mut s2 = Session::new();
    s2.add_document(back, None);
    assert_eq!(inline_bounds(&obj(&s2, id)), tall);
    assert!((obj(&s2, id).bounds().unwrap().width() - w2).abs() < 1e-6);
}

/// Symbol C shows Holder inline, Holder holds an instance of B, and B shows A inline: with the
/// symbols listed C, Holder, B, A, a change to A reaches C through B's and Holder's new sizes.
#[test]
fn symbols_are_resolved_after_the_symbols_their_instances_show() {
    let mut s = session();
    circle_symbol(&mut s, "A", 10.0);
    let t = text(&mut s, "z");
    s.execute("text.insertInline", &json!({"id": t.0, "at": 0, "symbol": "A"})).unwrap();
    s.execute("symbol.new", &json!({"name": "B", "ids": [t.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.edit("Holder", |d, _| {
        let inner = symbol_instance(d, "B", Affine::IDENTITY);
        set_symbol_art(d, "Holder", vec![inner]);
        Ok(())
    })
    .unwrap();
    let t = text(&mut s, "z");
    s.execute("text.insertInline", &json!({"id": t.0, "at": 0, "symbol": "Holder"})).unwrap();
    s.execute("symbol.new", &json!({"name": "C", "ids": [t.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.edit("Reverse the symbols", |d, _| {
        d.symbols.reverse();
        Ok(())
    })
    .unwrap();
    let h0 = s.doc().unwrap().doc.symbol_art_bounds("Holder");
    redefine_as_wide_ellipse(&mut s, "A");
    let d = &s.doc().unwrap().doc;
    assert_ne!(d.symbol_art_bounds("Holder"), h0);
    assert_eq!(inline_bounds(&art_text(&s, "C")), d.symbol_art_bounds("Holder"));
}

/// Symbol A holds an instance of B, and B's type shows A inline: the size of each would depend on
/// itself, so both are empty slots, and stay so through later edits.
#[test]
fn a_symbol_that_shows_itself_through_an_instance_is_an_empty_slot() {
    let mut s = session();
    circle_symbol(&mut s, "A", 10.0);
    let t = text(&mut s, "ab");
    s.execute("text.insertInline", &json!({"id": t.0, "at": 1, "symbol": "A"})).unwrap();
    s.execute("symbol.new", &json!({"name": "B", "ids": [t.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.edit("A holds B", |d, _| {
        let inner = symbol_instance(d, "B", Affine::IDENTITY);
        set_symbol_art(d, "A", vec![inner]);
        Ok(())
    })
    .unwrap();
    let line = text(&mut s, "x");
    s.execute("text.insertInline", &json!({"id": line.0, "at": 0, "symbol": "A"})).unwrap();
    for _ in 0..2 {
        for name in ["A", "B"] {
            assert_eq!(s.doc().unwrap().doc.inline_art_bounds(name), None, "{name}");
        }
        assert_eq!(inline_bounds(&art_text(&s, "B")), None);
        assert_eq!(inline_bounds(&obj(&s, line)), None);
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    }
    let _ = s.execute("document.serialize", &json!({"format": "png"})).unwrap();
    // Redefined without the instance, A is on no cycle.
    redefine_as_wide_ellipse(&mut s, "A");
    let d = &s.doc().unwrap().doc;
    assert!(d.inline_art_bounds("A").is_some());
    assert_eq!(inline_bounds(&art_text(&s, "B")), d.symbol_art_bounds("A"));
    assert_eq!(inline_bounds(&obj(&s, line)), d.symbol_art_bounds("A"));
}

/// A list paragraph that starts with an inline graphic draws its bullet before the graphic, and
/// live SVG text writes the bullet.
#[test]
fn a_list_paragraph_starting_with_an_inline_graphic_keeps_its_bullet() {
    let mut s = session();
    circle_symbol(&mut s, "Dot", 10.0);
    let id = text(&mut s, "ab");
    s.execute("text.insertInline", &json!({"id": id.0, "at": 0, "symbol": "Dot", "scale": 1})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [id.0], "list": "bullet"})).unwrap();
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
    assert_eq!(lay.markers.len(), 1);
    let bullet = &lay.glyphs[lay.markers[0].glyphs.start];
    assert!(bullet.origin.x < lay.inlines[0].bounds.x0, "the bullet comes before the graphic");
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().to_string();
    assert!(svg.contains('\u{2022}'), "{svg}");
}

#[test]
fn saved_documents_keep_inline_graphics() {
    let mut s = session();
    circle_symbol(&mut s, "Dot", 10.0);
    let id = text(&mut s, "ab");
    s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Dot", "scale": 2})).unwrap();
    let doc = (*s.doc().unwrap().doc).clone();
    let bytes = vectorcraft_format::save(&doc, false);
    assert!(String::from_utf8_lossy(&bytes).contains("\"inline\""));
    let mut back = vectorcraft_format::load(&bytes).unwrap();
    // Bounds aren't saved: opening resolves them.
    let mut s2 = Session::new();
    back.title = "copy".into();
    s2.add_document(back, None);
    let t = obj(&s2, id);
    let art = t.runs[1].inline.as_ref().unwrap();
    assert_eq!((art.symbol.as_str(), art.scale), ("Dot", 2.0));
    assert!(art.bounds.is_some());
    assert_eq!(t.cached_bounds, obj(&s, id).cached_bounds);
}

/// Inserting a graphic with an image into type with a 3D effect, editing the effect, exporting the solid and
/// expanding it each warn that the graphic is left out, and so does applying an effect to type that has the graphic.
/// A graphic that is built gives no warning.
#[test]
fn commands_warn_when_a_solid_leaves_out_an_inline_graphic() {
    const LEFT_OUT: &str = "An inline graphic is left out of the solid.";
    for (symbol, left_out) in [("Dot", false), ("Photo", true)] {
        let mut s = session();
        circle_symbol(&mut s, "Dot", 10.0);
        let image = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
        let instance = s.execute("symbol.new", &json!({"name": "Photo", "ids": [image.0]})).unwrap()["id"].clone();
        s.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
        let id = text(&mut s, "H");
        let extrude = json!({"ids": [id.0], "effect": "threeD.extrude", "item": null, "params": {"depth": 20}});
        let applied = s.execute("effect.apply", &extrude).unwrap();
        assert!(!applied.to_string().contains(LEFT_OUT), "type without graphics: {applied}");
        for (command, params) in [
            ("text.insertInline", json!({"id": id.0, "at": 1, "symbol": symbol})),
            ("effect.setParams", json!({"ids": [id.0], "index": 0, "item": null, "params": {"depth": 10}})),
            ("assets.add3D", json!({"ids": [id.0]})),
            ("assets.export3D", json!({})),
            ("effect.expandAppearance", json!({"ids": [id.0]})),
        ] {
            let reply = s.execute(command, &params).unwrap_or_else(|e| panic!("{command}, {symbol}: {e}"));
            let warned = [&reply["warning"], &reply["warnings"]].iter().any(|text| text.to_string().contains(LEFT_OUT));
            assert_eq!(warned, left_out && command != "assets.add3D", "{command}, {symbol}: {}, {}", reply["warning"], reply["warnings"]);
        }
        let id = text(&mut s, "H");
        s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": symbol})).unwrap();
        let applied = s.execute("effect.apply", &json!({"ids": [id.0], "effect": "threeD.extrude", "item": null, "params": {"depth": 20}})).unwrap();
        assert_eq!(applied["warning"].to_string().contains(LEFT_OUT), left_out, "effect.apply, {symbol}: {applied}");
    }
}

/// Expanding a blurred instance makes an image of its symbol's art, in which a solid leaves out a graphic, so the
/// command warns. An instance that stays an instance beside an object that expands gives no warning, and neither does
/// hidden type in the art, which the instance does not draw.
#[test]
fn expanding_an_instance_warns_of_a_graphic_left_out_in_its_symbol() {
    const LEFT_OUT: &str = "An inline graphic is left out of the solid.";
    for (symbol, blurred, hidden, warned) in
        [("Photo", true, false, true), ("Photo", false, false, false), ("Dot", true, false, false), ("Photo", true, true, false)]
    {
        let what = format!("{symbol}, blurred: {blurred}, hidden: {hidden}");
        let mut s = session();
        circle_symbol(&mut s, "Dot", 10.0);
        let image = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
        let instance = s.execute("symbol.new", &json!({"name": "Photo", "ids": [image.0]})).unwrap()["id"].clone();
        s.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
        let id = text(&mut s, "H");
        s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": symbol})).unwrap();
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "threeD.extrude", "item": null, "params": {"depth": 20}})).unwrap();
        let solid = s.execute("symbol.new", &json!({"name": "Solid", "ids": [id.0]})).unwrap()["id"].as_u64().unwrap();
        if hidden {
            s.edit("Hide the type beside a dot", |d, _| {
                let mut art = Node::clone(&d.symbol("Solid").unwrap().art);
                art.visible = false;
                let dot = symbol_instance(d, "Dot", Affine::IDENTITY);
                set_symbol_art(d, "Solid", vec![dot, Arc::new(art)]);
                Ok(())
            })
            .unwrap();
        }
        let other = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("effect.apply", &json!({"ids": [other], "effect": "path.offsetPath", "params": {"offset": 5}, "item": null})).unwrap();
        if blurred {
            s.execute("effect.apply", &json!({"ids": [solid], "effect": "blur.gaussian", "params": {"radius": 3}, "item": null})).unwrap();
        }
        let reply = s.execute("effect.expandAppearance", &json!({"ids": [solid, other]})).unwrap();
        let stays = s.doc().unwrap().doc.node(NodeId(solid)).is_some_and(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }));
        assert_eq!(stays, !blurred, "{what}");
        assert_eq!(reply["warning"].to_string().contains(LEFT_OUT), warned, "{what}: {reply}");
    }
}

/// The warning of an insertion is about the inserted graphic alone, in the frame that shows it: the first frame of a
/// story has a 3D effect on its fill and a graphic already, and the second frame has one on the type itself.
#[test]
fn an_insertion_warns_of_the_inserted_graphic_in_its_own_frame() {
    const LEFT_OUT: &str = "An inline graphic is left out of the solid.";
    const LETTERS_ALONE: &str = "leaves out the inline graphics";
    // The symbol, whether it goes in the first frame, where, the graphics in each frame afterward, and the warning.
    for (symbol, in_first, at, counts, warning) in [
        ("Dot", false, 1, [1, 1], None),
        ("Photo", false, 1, [1, 1], Some(LEFT_OUT)),
        ("Dot", true, 1, [2, 0], Some(LETTERS_ALONE)),
        ("Dot", true, 8, [1, 1], None),
        ("Photo", true, 8, [1, 1], Some(LEFT_OUT)),
    ] {
        let what = format!("{symbol} at {at}, in the first frame: {in_first}");
        let (mut s, first, second) = threaded_inline_story();
        let image = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 8, 8);
        let instance = s.execute("symbol.new", &json!({"name": "Photo", "ids": [image.0]})).unwrap()["id"].clone();
        s.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
        s.execute("text.insertInline", &json!({"id": first.0, "at": 0, "symbol": "Dot"})).unwrap();
        assert_eq!(obj(&s, first).plain_text(), format!("{INLINE_CHAR}Aaaa\n"), "{what}");
        s.edit("Add effects", |d, _| {
            let effect = || vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: json!({"depth": 20}), visible: true };
            let mut filled = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            filled.fill_mut().unwrap().effects.push(effect());
            d.node_mut(first).unwrap().appearance = filled.into();
            d.node_mut(second).unwrap().appearance.effects.push(effect());
            Ok(())
        })
        .unwrap();
        let id = if in_first { first } else { second };
        let reply = s.execute("text.insertInline", &json!({"id": id.0, "at": at, "symbol": symbol})).unwrap();
        assert_eq!([first, second].map(|frame| inline_count(&obj(&s, frame))), counts, "{what}");
        let told = reply["warning"].as_str();
        assert_eq!(told.is_some(), warning.is_some(), "{what}: {told:?}");
        assert!(warning.is_none_or(|warning| told.is_some_and(|told| told.contains(warning))), "{what}: {told:?}");
    }
}

#[test]
fn create_outlines_turns_inline_graphics_into_symbol_instances() {
    let mut s = session();
    circle_symbol(&mut s, "Dot", 10.0);
    let id = text(&mut s, "a b");
    s.execute("text.insertInline", &json!({"id": id.0, "at": 2, "symbol": "Dot"})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let r = s.execute("type.createOutlines", &json!({})).unwrap();
    let g = NodeId(r["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let kids = d.node(g).unwrap().children().unwrap();
    let inst = kids.iter().filter(|c| matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Dot")).count();
    assert_eq!(inst, 1);
    // Between the outlines of `a` and `b`.
    let pos = kids.iter().position(|c| matches!(c.kind, NodeKind::SymbolInstance { .. })).unwrap();
    assert!(pos > 0 && pos + 1 < kids.len(), "{pos} of {}", kids.len());
}
