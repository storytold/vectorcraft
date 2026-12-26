//! Artwork Cleanup's text tools: pieces stay where their glyphs were drawn and keep their styles,
//! each command is one undo step and refuses cleanly when there is nothing to do.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use crate::{EngineError, Session};

include!("../../../../tests/support/cmd/addons/cleanup/text/tests.rs");

fn thread_scans() -> usize {
    super::THREAD_SCANS.with(|c| c.get())
}

/// Threaded frames in the selection stay as they are and are reported as skipped; the other type
/// is broken. The document's threads are gone through once for the whole selection, not once
/// per object.
#[test]
fn break_text_skips_threaded_frames_and_reads_the_threads_once() {
    let mut s = session();
    let (a, b) = threaded(&mut s, "Threaded story text");
    let mut plain = vec![];
    for i in 0..6 {
        plain.push(text(&mut s, json!({"x": 20, "y": 30 + 30 * i, "text": "Two words", "size": 14})));
    }
    let was = glyphs(&s, &plain);
    let frames = (obj(&s, a), obj(&s, b));
    let before = doc_json(&s);
    let steps = undo_steps(&s);
    let mut all = vec![a, b];
    all.extend(&plain);
    select(&mut s, &all);
    let scans = thread_scans();
    let r = s.execute("addon.cleanup.breakText", &json!({"by": "words"})).unwrap();
    assert_eq!(thread_scans() - scans, 1, "the threads are gone through once");
    assert_eq!(ids(&json!({"ids": r["skipped"]})), [a, b]);
    assert_eq!((obj(&s, a), obj(&s, b)), frames, "the threaded frames stay as they are");
    let pieces = ids(&r);
    assert_eq!(pieces.len(), 12);
    assert_eq!(s.doc().unwrap().selection.objects.len(), 12, "the pieces are selected");
    assert_same_places(&was, &glyphs(&s, &pieces));
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc_json(&s), before);
}

/// Remove Breaks reads a threaded story whose frames are all selected as one text and each other
/// object on its own, going through the document's threads once for the whole selection.
#[test]
fn remove_breaks_reads_the_threads_once() {
    let mut s = session();
    let (a, b) = threaded(&mut s, "one\ntwo");
    let mut plain = vec![];
    for i in 0..6 {
        plain.push(text(&mut s, json!({"x": 20, "y": 30 + 30 * i, "text": "a\nb", "size": 12})));
    }
    let mut all = vec![a, b];
    all.extend(&plain);
    select(&mut s, &all);
    let scans = thread_scans();
    let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph"})).unwrap();
    assert_eq!(thread_scans() - scans, 1, "the threads are gone through once");
    assert_eq!(r["removed"], 7);
    assert_eq!(obj(&s, a).plain_text(), "one two");
    for id in plain {
        assert_eq!(obj(&s, id).plain_text(), "a b");
    }
}

/// Remove Breaks reads each named frame of a story that is not all named on its own, in the order
/// named and each once, as one undo step, and goes through that story's frames once for all of them.
#[test]
fn remove_breaks_goes_through_a_partly_named_story_once() {
    for (kind, brk) in [("line", '\u{2028}'), ("paragraph", '\n')] {
        let mut s = session();
        let a = text(&mut s, json!({"x": 10, "y": 20, "text": "a\u{2028}b\n".repeat(40), "size": 12, "area": {"width": 150, "height": 60}}));
        let mut roots = vec![a];
        for i in 0..4 {
            let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 100 + 70 * i, "width": 150, "height": 60})).unwrap();
            roots.push(NodeId(r["id"].as_u64().unwrap()));
        }
        select(&mut s, &roots);
        s.execute("text.thread.create", &json!({})).unwrap();
        let f = s.doc().unwrap().doc.text_threads[0].clone();
        assert_eq!(f.len(), 5);
        let named = [f[4], f[1], f[3]];
        let breaks: Vec<usize> = named.iter().map(|id| obj(&s, *id).plain_text().matches(brk).count()).collect();
        assert_eq!(breaks.len(), 3, "{kind}");
        assert!(breaks.iter().all(|n| *n > 0), "{kind}: each named frame holds breaks: {breaks:?}");
        let before = doc_json(&s);
        let steps = undo_steps(&s);
        let builds = crate::cmd::threads::story_builds();
        let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": kind, "ids": [f[4].0, f[1].0, f[4].0, f[3].0]})).unwrap();
        assert_eq!(crate::cmd::threads::story_builds() - builds, 1, "{kind}: the story's frames are gone through once");
        assert_eq!(r["removed"].as_u64(), Some(breaks.iter().sum::<usize>() as u64), "{kind}");
        assert_eq!(ids(&r), named, "{kind}");
        assert_eq!(undo_steps(&s), steps + 1, "{kind}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(doc_json(&s), before, "{kind}");
    }
}

/// The export warning about missing fonts for the type `s`'s document writes.
fn substitution_warning(s: &Session) -> Option<String> {
    let d = &s.doc().unwrap().doc;
    crate::cmd::fonts::substitution_warning(d, &d.layers, None, crate::cmd::fileio::HiddenArtwork::Omitted)
}

#[test]
fn replace_missing_fonts_reaches_the_type_in_symbols() {
    let mut s = session();
    let gone = text(&mut s, json!({"x": 40, "y": 60, "text": "Lost", "size": 20, "font": "No Such Font Family"}));
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [gone.0]})).unwrap();
    let family = |s: &Session| crate::cmd::fonts::symbol_texts(&s.doc().unwrap().doc, None)[0].0.runs[0].style.font_family.clone();
    assert_eq!(family(&s), "No Such Font Family");
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!((r["runs"].as_u64(), r["font"].as_str()), (Some(1), Some("Source Sans 3")), "{r}");
    assert_eq!(family(&s), "Source Sans 3");
    assert_eq!(substitution_warning(&s), None);
    assert_eq!(other(s.execute("addon.cleanup.replaceFonts", &json!({}))), "No fonts are missing");
    // A symbol being edited: its type on the editing layer is replaced once.
    let gone = text(&mut s, json!({"x": 40, "y": 60, "text": "Lost", "size": 20, "font": "No Such Font Family"}));
    s.execute("symbol.new", &json!({"name": "Mark 2", "ids": [gone.0]})).unwrap();
    s.execute("symbol.edit", &json!({"name": "Mark 2"})).unwrap();
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"].as_u64(), Some(1), "{r}");
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    assert_eq!(substitution_warning(&s), None);
}

/// Replace Missing Fonts reaches the type in opacity masks (of a hidden object, disabled, in a
/// symbol's art) and in a pattern swatch nothing paints with, and the missing fonts list and Find
/// Font name that type's font until it is replaced, as does the export warning, through the mask
/// in the symbol's art that an instance shows.
#[test]
fn replace_missing_fonts_reaches_the_type_in_masks_and_patterns() {
    let mut s = session();
    let mask = |s: &mut Session, owner: NodeId, art: NodeId| {
        s.edit("Mask", |d, _| {
            let art = d.remove(art)?;
            d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*art).clone(), true)));
            Ok(())
        })
        .unwrap();
    };
    let lost = |s: &mut Session| text(s, json!({"x": 40, "y": 60, "text": "Lost", "size": 20, "font": "No Such Font Family"}));
    let rect =
        |s: &mut Session| NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let (hidden, disabled, in_symbol) = (rect(&mut s), rect(&mut s), rect(&mut s));
    for owner in [hidden, disabled, in_symbol] {
        let t = lost(&mut s);
        mask(&mut s, owner, t);
    }
    s.execute("select.set", &json!({"ids": [hidden.0]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [disabled.0]})).unwrap();
    s.execute("transparency.disableOpacityMask", &json!({})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [in_symbol.0]})).unwrap();
    let t = lost(&mut s);
    s.execute("object.pattern.make", &json!({"ids": [t.0], "name": "Unused", "edit": false})).unwrap();
    select(&mut s, &[t]);
    s.execute("edit.clear", &json!({})).unwrap();
    let mut on_layers = 0;
    s.doc().unwrap().doc.walk(|n| on_layers += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(on_layers, 0, "the type is only in masks, a symbol and a pattern");
    let missing = |s: &Session| crate::cmd::fontfiles::missing_fonts(&s.doc().unwrap().doc).into_iter().map(|f| f.family).collect::<Vec<_>>();
    assert_eq!(missing(&s), ["No Such Font Family"]);
    assert!(substitution_warning(&s).is_some_and(|w| w.contains("No Such Font Family")));
    let listed = s.execute("text.fonts", &json!({})).unwrap();
    assert_eq!((listed[0]["family"].as_str(), listed[0]["objects"].as_u64()), (Some("No Such Font Family"), Some(4)), "{listed}");
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = steps(&s);
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!(r["runs"].as_u64(), Some(4), "{r}");
    assert_eq!(steps(&s), before + 1);
    assert!(missing(&s).is_empty());
    assert_eq!(substitution_warning(&s), None);
    assert_eq!(other(s.execute("addon.cleanup.replaceFonts", &json!({}))), "No fonts are missing");
    assert_eq!(steps(&s), before + 1);
}
