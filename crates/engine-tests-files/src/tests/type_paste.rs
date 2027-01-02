//! Characters copied from type and pasted into type of another document bring the resources they
//! use: `text.paste`, and `app.paste()` while a script has text selected.

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{CharStyle, CompositeFont, Document, NodeKind, TextObject};

use crate::cmd::clipboard::Clipboard;
use crate::*;

/// A document with nothing in it, which becomes the active one.
fn new_doc(s: &mut Session) {
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn text(s: &mut Session, text: &str) -> NodeId {
    NodeId(s.execute("text.create", &json!({"x": 20, "y": 100, "text": text})).unwrap()["id"].as_u64().unwrap())
}

fn text_of(s: &Session, id: NodeId) -> TextObject {
    let NodeKind::Text(t) = &doc(s).node(id).unwrap().kind else { panic!("not type") };
    (**t).clone()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

/// Copies the whole text of `id`, as Copy in the Type tool does.
fn copy_type(s: &mut Session, id: NodeId) {
    s.clipboard = Clipboard::of_type(s.doc().unwrap(), id, Some(0..usize::MAX)).unwrap();
}

/// `text.paste` over the whole text of `id`.
fn paste_over(s: &mut Session, id: NodeId) -> Value {
    let end = text_of(s, id).plain_text().len();
    s.execute("text.paste", &json!({"id": id.0, "start": 0, "end": end})).unwrap()
}

fn script(s: &mut Session, source: &str) -> Value {
    s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap_or_else(|e| panic!("{source}: {e}"))
}

fn run(s: &mut Session, command: &str, params: Value) {
    s.execute(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"));
}

/// A square of `size` pt filled with `color`.
fn square(s: &mut Session, size: f64, color: &str) -> u64 {
    let id = s.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": size, "height": size})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": color})).unwrap();
    id
}

/// A pattern "Dots" made from a square.
fn dots(s: &mut Session, size: f64, color: &str) {
    let id = square(s, size, color);
    s.execute("object.pattern.make", &json!({"name": "Dots", "edit": false, "ids": [id]})).unwrap();
}

/// A symbol "Mark" of a square, filled with the pattern "Dots" when `patterned`.
fn mark(s: &mut Session, patterned: bool) {
    let id = square(s, 10.0, "#00aa00");
    if patterned {
        s.execute("paint.setFill", &json!({"ids": [id], "swatch": "Dots"})).unwrap();
    }
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [id]})).unwrap();
}

/// The type "Hi" set in a new character style "Accent" with `kerning`.
fn accented(s: &mut Session, kerning: u32) -> NodeId {
    let t = text(s, "Hi");
    s.execute("charStyle.new", &json!({"name": "Accent", "attrs": {"kerning": kerning}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Accent", "id": t.0})).unwrap();
    t
}

fn pattern_of(p: &Paint) -> Option<&str> {
    if let Paint::Pattern { pattern, .. } = p { Some(pattern) } else { None }
}

fn first(t: &TextObject) -> &CharStyle {
    &t.runs[0].style
}

/// A resource that type uses.
struct Case {
    kind: &'static str,
    /// Type "Hi" that uses the resource, in a document that gets it.
    source: fn(&mut Session) -> NodeId,
    /// Does the document have the resource?
    held: fn(&Document) -> bool,
    /// Is the type linked to it?
    used: fn(&TextObject) -> bool,
    /// Takes the resource out of the active document.
    delete: fn(&mut Session),
}

const CASES: [Case; 7] = [
    Case {
        kind: "symbol",
        source: |s| {
            mark(s, false);
            let t = text(s, "Hi");
            s.execute("text.insertInline", &json!({"id": t.0, "at": 1, "symbol": "Mark"})).unwrap();
            t
        },
        held: |d| d.symbols.iter().any(|x| x.name == "Mark"),
        used: |t| t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|a| a.symbol == "Mark" && a.bounds.is_some()),
        delete: |s| run(s, "symbol.delete", json!({"name": "Mark"})),
    },
    Case {
        kind: "pattern",
        source: |s| {
            dots(s, 10.0, "#ff0000");
            let t = text(s, "Hi");
            s.execute("paint.setFill", &json!({"ids": [t.0], "swatch": "Dots"})).unwrap();
            t
        },
        held: |d| d.pattern("Dots").is_some(),
        used: |t| pattern_of(&first(t).fill) == Some("Dots"),
        delete: |s| run(s, "pattern.delete", json!({"name": "Dots"})),
    },
    Case {
        kind: "global swatch",
        source: |s| {
            s.execute("swatch.new", &json!({"name": "Brand", "color": "#3080ff", "global": true})).unwrap();
            let t = text(s, "Hi");
            s.execute("paint.setFill", &json!({"ids": [t.0], "swatch": "Brand"})).unwrap();
            t
        },
        held: |d| d.swatch("Brand").is_some(),
        used: |t| matches!(&first(t).fill, Paint::Solid { swatch: Some(name), .. } if name == "Brand"),
        delete: |s| run(s, "swatch.delete", json!({"name": "Brand"})),
    },
    Case {
        kind: "character style",
        source: |s| accented(s, 40),
        held: |d| d.char_styles.iter().any(|x| x.name == "Accent"),
        used: |t| first(t).style_name.as_deref() == Some("Accent"),
        delete: |s| run(s, "charStyle.delete", json!({"name": "Accent"})),
    },
    Case {
        kind: "paragraph style",
        source: |s| {
            let t = text(s, "Hi");
            s.execute("paraStyle.new", &json!({"name": "Head", "attrs": {"space_after": 8.0}})).unwrap();
            s.execute("paraStyle.apply", &json!({"name": "Head", "id": t.0, "start": 0, "end": 2})).unwrap();
            t
        },
        held: |d| d.para_styles.iter().any(|x| x.name == "Head"),
        used: |t| t.para_at(0).style_name.as_deref() == Some("Head"),
        delete: |s| run(s, "paraStyle.delete", json!({"name": "Head"})),
    },
    Case {
        kind: "composite font",
        source: |s| {
            let parts = json!({"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Source Sans 3", "size": 150}});
            s.execute("type.compositeFonts.set", &json!({"fonts": [{"name": "CF Type Paste", "parts": parts}]})).unwrap();
            let t = text(s, "Hi");
            s.execute("text.setStyle", &json!({"ids": [t.0], "font": "CF Type Paste"})).unwrap();
            t
        },
        held: |d| CompositeFont::named(&d.composite_fonts, "CF Type Paste").is_some(),
        used: |t| first(t).font_family == "CF Type Paste",
        delete: |s| run(s, "type.compositeFonts.set", json!({"fonts": []})),
    },
    Case {
        kind: "Kinsoku set",
        source: |s| {
            run(s, "type.kinsokuSets.set", json!({"sets": [{"name": "Tight", "cannotStart": "あ"}]}));
            let t = text(s, "Hi");
            run(s, "text.setFormat", json!({"ids": [t.0], "kinsoku": "Tight"}));
            t
        },
        held: |d| d.kinsoku_sets.iter().any(|x| x.name == "Tight"),
        used: |t| t.para_at(0).kinsoku_set.as_ref().is_some_and(|x| x.name == "Tight"),
        delete: |s| run(s, "type.kinsokuSets.set", json!({"sets": []})),
    },
];

/// Each kind of resource comes in with the characters that use it, also when the document they were
/// copied from is closed before the paste. Undo takes the text and the resource back in one step,
/// and Redo brings both back.
#[test]
fn characters_from_another_document_bring_each_kind_of_resource() {
    for Case { kind, source, held, used, .. } in CASES {
        for scripted in [false, true] {
            let at = format!("{kind}, from a script: {scripted}");
            let mut s = Session::new();
            new_doc(&mut s);
            let from = source(&mut s);
            assert!(held(doc(&s)) && used(&text_of(&s, from)), "{at}: the source uses it");
            let copied = text_of(&s, from).plain_text();
            if scripted {
                s.execute("select.none", &json!({})).unwrap();
                script(&mut s, "app.activeDocument.textFrames[0].textRange.select(); app.copy();");
            } else {
                copy_type(&mut s, from);
            }
            new_doc(&mut s);
            let into = text(&mut s, "ab");
            s.execute("select.none", &json!({})).unwrap();
            s.execute("file.close", &json!({"index": 0})).unwrap();
            assert_eq!(s.documents().len(), 1, "{at}");
            assert!(!held(doc(&s)), "{at}: the document starts without it");
            let steps = undo_steps(&s);
            if scripted {
                script(&mut s, "app.activeDocument.textFrames[0].textRange.select(); app.paste();");
            } else {
                let v = paste_over(&mut s, into);
                assert_eq!((&v["added"], &v["renamed"], &v["caret"]), (&json!(1), &json!([]), &json!(copied.len())), "{at}: {v}");
            }
            let pasted = text_of(&s, into);
            assert_eq!(pasted.plain_text(), copied, "{at}");
            assert!(held(doc(&s)), "{at}: the document gets it");
            assert!(used(&pasted), "{at}: the text is linked to it");
            assert_eq!(undo_steps(&s), steps + 1, "{at}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(text_of(&s, into).plain_text(), "ab", "{at}");
            assert!(!held(doc(&s)), "{at}: Undo takes it back");
            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(text_of(&s, into), pasted, "{at}");
            assert!(held(doc(&s)), "{at}: Redo brings it back");
        }
    }
}

/// A character style of the same name that differs comes in renamed, the document's own stays as it
/// is, and a second paste uses the copy the first one added.
#[test]
fn a_style_whose_name_is_taken_comes_in_renamed_once() {
    let mut s = Session::new();
    new_doc(&mut s);
    let from = accented(&mut s, 40);
    copy_type(&mut s, from);
    new_doc(&mut s);
    let own = accented(&mut s, 10);
    let styles = doc(&s).char_styles.clone();
    let into = text(&mut s, "ab");
    let v = paste_over(&mut s, into);
    assert_eq!(v["renamed"], json!([{"kind": "charStyle", "from": "Accent", "to": "Accent 2"}]), "{v}");
    assert_eq!(first(&text_of(&s, into)).style_name.as_deref(), Some("Accent 2"));
    assert_eq!(first(&text_of(&s, own)).style_name.as_deref(), Some("Accent"));
    assert_eq!(doc(&s).char_styles.len(), styles.len() + 1);
    assert_eq!(doc(&s).char_styles[..styles.len()], styles[..]);
    let again = text(&mut s, "cd");
    let v = paste_over(&mut s, again);
    assert_eq!(v["added"], json!(0), "{v}");
    assert_eq!(first(&text_of(&s, again)).style_name.as_deref(), Some("Accent 2"));
    assert_eq!(doc(&s).char_styles.len(), styles.len() + 1);
}

/// A global color whose name the document gives another color takes the document's, unless
/// `swatchConflict` adds it under a new name.
#[test]
fn a_global_color_whose_name_is_taken_takes_the_documents_unless_it_is_added() {
    let brand = |s: &mut Session, color: &str| {
        s.execute("swatch.new", &json!({"name": "Brand", "color": color, "global": true})).unwrap();
    };
    let mut s = Session::new();
    new_doc(&mut s);
    brand(&mut s, "#3080ff");
    let from = text(&mut s, "Hi");
    s.execute("paint.setFill", &json!({"ids": [from.0], "swatch": "Brand"})).unwrap();
    copy_type(&mut s, from);
    new_doc(&mut s);
    brand(&mut s, "#ff0000");
    let own = doc(&s).swatch("Brand").unwrap().paint.clone();
    let named = |s: &Session, id| match &first(&text_of(s, id)).fill {
        Paint::Solid { swatch, .. } => swatch.clone(),
        p => panic!("{p:?}"),
    };
    let merged = text(&mut s, "ab");
    paste_over(&mut s, merged);
    assert_eq!(named(&s, merged).as_deref(), Some("Brand"));
    assert!(doc(&s).swatch("Brand 2").is_none());
    let added = text(&mut s, "cd");
    s.execute("text.paste", &json!({"id": added.0, "start": 0, "end": 2, "swatchConflict": "add"})).unwrap();
    assert_eq!(named(&s, added).as_deref(), Some("Brand 2"));
    assert!(doc(&s).swatch("Brand 2").is_some());
    assert_eq!(doc(&s).swatch("Brand").unwrap().paint, own);
    let e = s.execute("text.paste", &json!({"id": added.0, "start": 0, "end": 2, "swatchConflict": "ask"})).unwrap_err().to_string();
    assert!(e.contains("swatchConflict must be"), "{e}");
}

/// `into` of the paste queries lists what the copied characters bring where they are pasted: not the swatches that only
/// the rest of the type they were copied from uses, but those of their character style too.
#[test]
fn the_paste_queries_list_what_the_characters_bring() {
    let mut s = Session::new();
    new_doc(&mut s);
    for (name, color) in [("Brand", "#3080ff"), ("Ink", "#101010")] {
        s.execute("swatch.new", &json!({"name": name, "color": color, "global": true})).unwrap();
    }
    let from = text(&mut s, "Hi\nyou");
    s.execute("paint.setFill", &json!({"ids": [from.0], "swatch": "Brand"})).unwrap();
    let ink = serde_json::to_value(doc(&s).tint_paint("Ink", 1.0).unwrap()).unwrap();
    s.execute("charStyle.new", &json!({"name": "Inked", "attrs": {"fill": ink}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Inked", "id": from.0, "start": 3, "end": 6})).unwrap();
    s.execute("text.setStyle", &json!({"id": from.0, "start": 3, "end": 6, "fill": "#123456"})).unwrap();
    let copy = |s: &mut Session, range| s.clipboard = Clipboard::of_type(s.doc().unwrap(), from, Some(range)).unwrap();
    let copies = [0..2, 0..6, 3..6].map(|range| {
        copy(&mut s, range);
        s.clipboard.clone()
    });
    new_doc(&mut s);
    for name in ["Brand", "Ink"] {
        s.execute("swatch.new", &json!({"name": name, "color": "#ff0000", "global": true})).unwrap();
    }
    let into = text(&mut s, "ab");
    let conflicts = |s: &mut Session, start: usize, end: usize| -> Vec<String> {
        let at = json!({"id": into.0, "start": start, "end": end, "clear": []});
        let found = s.execute("clipboard.conflicts", &json!({"into": at})).unwrap();
        found["swatches"].as_array().unwrap().iter().map(|w| w["name"].as_str().unwrap().to_owned()).collect()
    };
    let [word, both, second] = copies;
    s.clipboard = word;
    assert_eq!(conflicts(&mut s, 1, 1), ["Brand"]);
    s.clipboard = second;
    assert_eq!(conflicts(&mut s, 0, 2), ["Ink"], "its character style comes with it");
    s.clipboard = both;
    let mut names = conflicts(&mut s, 2, 2);
    names.sort_unstable();
    assert_eq!(names, ["Brand", "Ink"]);

    let refused = |s: &mut Session, command: &str, params: Value| s.execute(command, &params).unwrap_err().to_string();
    for command in ["clipboard.conflicts", "clipboard.profileMismatch"] {
        let e = refused(&mut s, command, json!({"into": into.0}));
        assert!(e.contains("`into` must be {id, start, end, clear?}"), "{command}: {e}");
        let e = refused(&mut s, command, json!({"into": {"id": into.0, "start": 0, "end": 0, "from": 1}}));
        assert!(e.contains("into.from"), "{command}: {e}");
        let e = refused(&mut s, command, json!({"into": {"id": into.0, "start": -1, "end": 0}}));
        assert!(e.contains(command) && e.contains("start"), "{command}: {e}");
    }
    let e = refused(&mut s, "clipboard.profileMismatch", json!({"into": {"id": into.0, "start": 0, "end": 0}, "ids": [into.0]}));
    assert!(e.contains("not both"), "{e}");
    s.execute("select.set", &json!({"ids": [into.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let e = refused(&mut s, "clipboard.conflicts", json!({"into": {"id": into.0, "start": 0, "end": 0}}));
    assert!(e.contains("no characters copied from type"), "{e}");
}

/// A symbol brings the pattern its art uses, and shows it when the pattern comes in renamed.
#[test]
fn a_pasted_symbol_brings_the_pattern_it_uses() {
    let mut s = Session::new();
    new_doc(&mut s);
    dots(&mut s, 10.0, "#ff0000");
    mark(&mut s, true);
    let from = text(&mut s, "Hi");
    s.execute("text.insertInline", &json!({"id": from.0, "at": 1, "symbol": "Mark"})).unwrap();
    copy_type(&mut s, from);
    new_doc(&mut s);
    dots(&mut s, 30.0, "#0000ff");
    let into = text(&mut s, "ab");
    let v = paste_over(&mut s, into);
    assert_eq!(v["renamed"], json!([{"kind": "pattern", "from": "Dots", "to": "Dots 2"}]), "{v}");
    let d = doc(&s);
    let art = &d.symbols.iter().find(|x| x.name == "Mark").unwrap().art;
    let mut patterns = vec![];
    art.walk(&mut |n| patterns.extend(pattern_of(&n.appearance.fill_paint()).map(str::to_string)));
    patterns.dedup();
    assert_eq!(patterns, ["Dots 2"]);
    assert!(d.pattern("Dots").is_some() && d.pattern("Dots 2").is_some());
}

/// In the document the characters were copied from, a paste adds nothing, and pasting them over
/// themselves makes no undo step. A style deleted since the copy comes back with them.
#[test]
fn the_document_the_characters_come_from_gets_only_what_it_lost() {
    let mut s = Session::new();
    new_doc(&mut s);
    let from = accented(&mut s, 40);
    copy_type(&mut s, from);
    assert!(!s.clipboard.type_brings_resources(s.doc().unwrap()));
    let steps = undo_steps(&s);
    let styles = doc(&s).char_styles.clone();
    let v = paste_over(&mut s, from);
    assert_eq!((&v["added"], &v["caret"]), (&json!(0), &json!(2)), "{v}");
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(doc(&s).char_styles, styles);
    s.execute("charStyle.delete", &json!({"name": "Accent"})).unwrap();
    assert!(s.clipboard.type_brings_resources(s.doc().unwrap()));
    let into = text(&mut s, "ab");
    paste_over(&mut s, into);
    assert!(doc(&s).char_styles.iter().any(|x| x.name == "Accent"));
    assert_eq!(first(&text_of(&s, into)).style_name.as_deref(), Some("Accent"));
}

/// Each kind of resource taken out of the document since the copy comes back with the characters
/// that use it, in one undo step.
#[test]
fn each_resource_the_document_lost_since_the_copy_comes_back() {
    for Case { kind, source, held, used, delete } in CASES {
        let mut s = Session::new();
        new_doc(&mut s);
        let into = text(&mut s, "ab");
        let from = source(&mut s);
        let copied = text_of(&s, from).plain_text();
        copy_type(&mut s, from);
        assert!(!s.clipboard.type_brings_resources(s.doc().unwrap()), "{kind}: the document has it");
        // Without the type it was copied from, no type in the document names the resource.
        run(&mut s, "select.set", json!({"ids": [from.0]}));
        run(&mut s, "edit.clear", json!({}));
        delete(&mut s);
        assert!(!held(doc(&s)) && !used(&text_of(&s, into)), "{kind}: the document starts without it");
        run(&mut s, "select.none", json!({}));
        let steps = undo_steps(&s);
        script(&mut s, "app.activeDocument.textFrames[0].textRange.select(); app.paste();");
        let pasted = text_of(&s, into);
        assert_eq!(pasted.plain_text(), copied, "{kind}");
        assert!(held(doc(&s)), "{kind}: the document gets it back");
        assert!(used(&pasted), "{kind}: the text is linked to it");
        assert_eq!(undo_steps(&s), steps + 1, "{kind}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(text_of(&s, into).plain_text(), "ab", "{kind}");
        assert!(!held(doc(&s)), "{kind}: Undo takes it back");
    }
}

/// Characters pasted into their own document take the color a global swatch has now, and the
/// characters a Kinsoku set has now, not those of the time of the copy, and add nothing.
#[test]
fn a_resource_changed_since_the_copy_stays_as_it_is_now() {
    // Does the type have the resource as the document has it?
    type Current = fn(&Document, &TextObject) -> bool;
    let cases: [(&str, &str, Value, Current); 2] = [
        ("global swatch", "swatch.edit", json!({"name": "Brand", "color": "#ff0000"}), |d, t| {
            let Paint::Solid { color, .. } = &first(t).fill else { return false };
            d.global_color("Brand") == Some(*color)
        }),
        ("Kinsoku set", "type.kinsokuSets.set", json!({"sets": [{"name": "Tight", "cannotStart": "い"}]}), |d, t| {
            let own = t.para_at(0).kinsoku_set.clone();
            own.is_some_and(|x| d.kinsoku_sets.contains(&x))
        }),
    ];
    for (kind, command, params, current) in cases {
        let Case { source, used, .. } = CASES.into_iter().find(|c| c.kind == kind).unwrap();
        let mut s = Session::new();
        new_doc(&mut s);
        let into = text(&mut s, "ab");
        let from = source(&mut s);
        let copied = text_of(&s, from);
        copy_type(&mut s, from);
        assert!(!s.clipboard.type_brings_resources(s.doc().unwrap()), "{kind}: the document has it");
        run(&mut s, "select.set", json!({"ids": [from.0]}));
        run(&mut s, "edit.clear", json!({}));
        run(&mut s, command, params);
        assert!(!current(doc(&s), &copied), "{kind}: the copy has it as it was");
        let had = (doc(&s).swatches.clone(), doc(&s).kinsoku_sets.clone());
        run(&mut s, "select.none", json!({}));
        script(&mut s, "app.activeDocument.textFrames[0].textRange.select(); app.paste();");
        let pasted = text_of(&s, into);
        assert_eq!(pasted.plain_text(), copied.plain_text(), "{kind}");
        assert!(used(&pasted) && current(doc(&s), &pasted), "{kind}: the text takes it as it is now");
        assert_eq!((doc(&s).swatches.clone(), doc(&s).kinsoku_sets.clone()), had, "{kind}: nothing is added");
    }
}

/// A paragraph that joins text of the paragraph it is pasted into takes that paragraph's
/// attributes, so its own paragraph style is not added.
#[test]
fn the_style_of_a_paragraph_that_joins_another_is_not_added() {
    let mut s = Session::new();
    new_doc(&mut s);
    let from = text(&mut s, "one\ntwo");
    for (name, start) in [("Head", 0), ("Body", 4)] {
        s.execute("paraStyle.new", &json!({"name": name, "attrs": {"space_after": 8.0 + f64::from(start)}})).unwrap();
        s.execute("paraStyle.apply", &json!({"name": name, "id": from.0, "start": start, "end": start + 3})).unwrap();
    }
    copy_type(&mut s, from);
    new_doc(&mut s);
    let into = text(&mut s, "ab");
    s.execute("text.paste", &json!({"id": into.0, "start": 2, "end": 2})).unwrap();
    let t = text_of(&s, into);
    assert_eq!(t.plain_text(), "abone\ntwo");
    let styles: Vec<Option<String>> = (0..2).map(|i| t.para_at(i).style_name.clone()).collect();
    assert_eq!(styles[1].as_deref(), Some("Body"));
    assert_ne!(styles[0].as_deref(), Some("Head"));
    let names: Vec<&str> = doc(&s).para_styles.iter().map(|x| x.name.as_str()).collect();
    assert!(names.contains(&"Body") && !names.contains(&"Head"), "{names:?}");
}

/// After a paste over the end of a paragraph, the characters that move into it follow the character
/// attributes of that paragraph's style. The pasted ones keep their own.
#[test]
fn a_paste_leaves_the_rest_in_the_paragraph_style_it_joins() {
    let mut s = Session::new();
    new_doc(&mut s);
    let from = text(&mut s, "X");
    run(&mut s, "text.setRangeStyle", json!({"id": from.0, "start": 0, "end": 1, "size": 20}));
    copy_type(&mut s, from);
    new_doc(&mut s);
    let into = text(&mut s, "One\nTwo");
    run(&mut s, "text.setRangeStyle", json!({"id": into.0, "start": 0, "end": 7, "size": 12}));
    run(&mut s, "paraStyle.new", json!({"name": "Body", "attrs": {}, "charAttrs": {"size": 36.0}}));
    run(&mut s, "paraStyle.apply", json!({"name": "Body", "id": into.0, "start": 0, "end": 3}));
    let sizes = |s: &Session| text_of(s, into).runs.iter().map(|r| (r.text.clone(), r.style.size)).collect::<Vec<_>>();
    let set = |text: &str, size: f64| (text.to_string(), size);
    assert_eq!(sizes(&s), [set("One\n", 36.0), set("Two", 12.0)]);
    run(&mut s, "text.paste", json!({"id": into.0, "start": 1, "end": 5}));
    assert_eq!(sizes(&s), [set("O", 36.0), set("X", 20.0), set("wo", 36.0)]);
}

/// Two threaded frames, the first one line high, with the story `story`.
fn threaded_with(s: &mut Session, story: &str) -> (NodeId, NodeId) {
    let mut area = |x: f64, width: f64, height: f64, text: &str| {
        let params = json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": width, "height": height}});
        NodeId(s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap())
    };
    let a = area(10.0, 90.0, 18.0, story);
    let b = area(150.0, 200.0, 200.0, "");
    run(s, "select.set", json!({"ids": [a.0, b.0]}));
    run(s, "text.thread.create", json!({}));
    run(s, "select.none", json!({}));
    (a, b)
}

/// [`threaded_with`] a story of one paragraph that is in both frames.
fn threaded(s: &mut Session) -> (NodeId, NodeId) {
    // One of these words fits in the first frame.
    let (a, b) = threaded_with(s, "understanding understanding understanding");
    assert_eq!(text_of(s, a).plain_text().trim_end(), "understanding");
    assert!(text_of(s, b).first_para_continues && !text_of(s, b).plain_text().is_empty());
    (a, b)
}

/// A pasted paragraph joins the paragraph that is in the frame before or after it only while that
/// frame keeps its text: `clear` of other type leaves the join, and `clear` of the frame ends it.
#[test]
fn a_paragraph_joins_the_next_frames_only_while_they_keep_their_text() {
    // Whether the paste is into the second frame, what `clear` lists, and whether the paragraph
    // keeps its own style.
    for (second, clears, own) in
        [(false, "none", false), (false, "label", false), (false, "frame", true), (true, "none", false), (true, "frame", true)]
    {
        let mut s = Session::new();
        new_doc(&mut s);
        let from = text(&mut s, "Hi");
        run(&mut s, "paraStyle.new", json!({"name": "Head", "attrs": {"space_after": 8.0}}));
        run(&mut s, "paraStyle.apply", json!({"name": "Head", "id": from.0, "start": 0, "end": 2}));
        copy_type(&mut s, from);
        new_doc(&mut s);
        let label = text(&mut s, "label");
        let (a, b) = threaded(&mut s);
        let (into, other) = if second { (b, a) } else { (a, b) };
        let clear = match clears {
            "label" => json!([label.0]),
            "frame" => json!([other.0]),
            _ => json!([]),
        };
        let end = text_of(&s, into).plain_text().len();
        run(&mut s, "text.paste", json!({"id": into.0, "start": 0, "end": end, "clear": clear}));
        let case = format!("second frame: {second}, clear: {clears}");
        assert_eq!(doc(&s).para_styles.iter().any(|x| x.name == "Head"), own, "{case}");
        if own {
            assert_eq!(text_of(&s, a).plain_text(), "Hi", "{case}: the text starts in the first frame");
            assert_eq!(text_of(&s, a).para_at(0).style_name.as_deref(), Some("Head"), "{case}");
        }
    }
}

/// Characters pasted over all the text of a frame, its last paragraph break included, join the
/// paragraph the next frame starts with, and join none when the frames after it hold no text. The
/// Type tool's paste, `text.paste` and a script's `app.paste()` do the same.
#[test]
fn a_paste_over_a_frame_joins_the_text_that_comes_after_it() {
    for (story, first, after, own) in [("one\ntwo", "one\n", "Hitwo", false), ("word", "word", "Hi", true)] {
        for route in ["Type tool", "text.paste", "app.paste()"] {
            let case = format!("{story:?}, {route}");
            let mut s = Session::new();
            new_doc(&mut s);
            let (a, b) = threaded_with(&mut s, story);
            assert_eq!(text_of(&s, a).plain_text(), first, "{case}");
            assert_eq!(text_of(&s, b).first_para_continues, own, "{case}: a frame without text is marked as one that goes on");
            let from = text(&mut s, "Hi");
            run(&mut s, "paraStyle.new", json!({"name": "Head", "attrs": {"space_after": 8.0}}));
            run(&mut s, "paraStyle.apply", json!({"name": "Head", "id": from.0, "start": 0, "end": 2}));
            copy_type(&mut s, from);
            run(&mut s, "select.set", json!({"ids": [a.0]}));
            match route {
                "Type tool" => {
                    s.select_tool("type", ViewInfo::default()).unwrap();
                    s.set_tool_option("textSelection", &json!({"editing": a.0, "anchor": 0, "caret": first.len()}));
                    let mut copy = json!(**s.clipboard.type_range.as_ref().unwrap());
                    copy["clipboard"] = json!(true);
                    s.set_tool_option("copy", &copy);
                    s.tool_text("Hi", ViewInfo::default()).unwrap();
                    s.keep_typing().unwrap();
                }
                "text.paste" => run(&mut s, "text.paste", json!({"id": a.0, "start": 0, "end": first.len()})),
                _ => {
                    assert!(!s.clipboard.type_brings_resources(s.doc().unwrap()), "{case}: the document has what the text uses");
                    script(&mut s, "app.activeDocument.selection[0].textRange.select(); app.paste();");
                }
            }
            let t = text_of(&s, a);
            assert_eq!(t.plain_text() + &text_of(&s, b).plain_text(), after, "{case}");
            assert_eq!(t.para_at(0).style_name.as_deref() == Some("Head"), own, "{case}");
        }
    }
}

/// When a paste in the Type tool ends in the next frame of a threaded story, the tool edits that
/// frame with the caret after the pasted text, so typing goes on there. The paste stays one undo
/// step.
#[test]
fn the_caret_follows_a_paste_that_flows_into_the_next_frame() {
    let mut s = Session::new();
    new_doc(&mut s);
    let from = s.execute("text.create", &json!({"x": 20, "y": 100, "text": "understanding ", "size": 12})).unwrap()["id"].as_u64().unwrap();
    run(&mut s, "charStyle.new", json!({"name": "Accent", "attrs": {"size": 12}}));
    run(&mut s, "charStyle.apply", json!({"name": "Accent", "id": from}));
    copy_type(&mut s, NodeId(from));
    new_doc(&mut s);
    let (a, b) = threaded(&mut s);
    let story = |s: &Session| text_of(s, a).plain_text() + &text_of(s, b).plain_text();
    let (was, first) = (story(&s), text_of(&s, a).plain_text().len());
    let steps = undo_steps(&s);
    run(&mut s, "select.set", json!({"ids": [a.0]}));
    s.select_tool("type", ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": a.0, "anchor": first, "caret": first}));
    let mut copy = json!(**s.clipboard.type_range.as_ref().unwrap());
    copy["clipboard"] = json!(true);
    s.set_tool_option("copy", &copy);
    s.tool_text("understanding ", ViewInfo::default()).unwrap();

    let pasted = [&was[..first], "understanding ", &was[first..]].concat();
    assert_eq!(story(&s), pasted);
    assert_eq!(text_of(&s, a).plain_text().len(), first, "the pasted word is in the second frame");
    let tool = s.tool_options();
    assert_eq!((&tool["editing"], &tool["anchor"], &tool["caret"]), (&json!(b.0), &json!(14), &json!(14)));
    assert_eq!(s.active().unwrap().selection.objects, [b]);
    let (command, params) = s.journal.last().unwrap();
    assert_eq!((command.as_str(), &params["ids"]), ("select.set", &json!([b.0])), "a replay selects that frame too");
    s.tool_text("!", ViewInfo::default()).unwrap();
    s.keep_typing().unwrap();
    assert_eq!(story(&s), [&was[..first], "understanding !", &was[first..]].concat());
    assert_eq!(undo_steps(&s), steps + 2);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(story(&s), pasted);
    // Undo of the paste puts the edit back where it was, and Redo moves it on again.
    let edit = |s: &Session| {
        let o = s.tool_options();
        (o["editing"].clone(), o["caret"].clone(), s.active().unwrap().selection.objects.clone())
    };
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(story(&s), was);
    assert!(!doc(&s).char_styles.iter().any(|x| x.name == "Accent"));
    assert_eq!(edit(&s), (json!(a.0), json!(first), vec![a]));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(story(&s), pasted);
    assert_eq!(edit(&s), (json!(b.0), json!(14), vec![b]));
    // Undo of a second paste, which stays in its frame, leaves the edit there, and the next Undo
    // moves it back.
    s.tool_text("understanding ", ViewInfo::default()).unwrap();
    assert_eq!(edit(&s), (json!(b.0), json!(28), vec![b]));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(edit(&s), (json!(b.0), json!(14), vec![b]));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(edit(&s), (json!(a.0), json!(first), vec![a]));

    // With both frames selected, the selection stays, and Undo and Redo move only the edit.
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    s.set_tool_option("textSelection", &json!({"editing": a.0, "anchor": first, "caret": first}));
    s.tool_text("understanding ", ViewInfo::default()).unwrap();
    assert_eq!(edit(&s), (json!(b.0), json!(14), vec![a, b]));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(edit(&s), (json!(a.0), json!(first), vec![a, b]));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(edit(&s), (json!(b.0), json!(14), vec![a, b]));
    // Once the pasted word is deleted, the story is as it was before the paste, and Undo of what is typed
    // next stays in the frame.
    for _ in "understanding ".chars() {
        s.tool_key(vectorcraft_tools::ToolKey::Backspace, vectorcraft_tools::Mods::default(), ViewInfo::default()).unwrap();
    }
    s.keep_typing().unwrap();
    assert_eq!(story(&s), was);
    s.tool_text("z", ViewInfo::default()).unwrap();
    s.keep_typing().unwrap();
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(story(&s), was);
    assert_eq!(edit(&s), (json!(b.0), json!(0), vec![a, b]));
}

/// Undo of a paste of the same characters with other formatting over a whole story puts the edit back
/// in the frame it was in. Undo of a color given to the pasted text leaves it where the paste ended.
#[test]
fn undo_of_a_paste_that_changes_only_formatting_moves_the_edit_back() {
    let mut s = Session::new();
    new_doc(&mut s);
    let (a, b) = threaded(&mut s);
    let story = text_of(&s, a).plain_text() + &text_of(&s, b).plain_text();
    let first_len = text_of(&s, a).plain_text().len();
    let from = text(&mut s, &story);
    run(&mut s, "charStyle.new", json!({"name": "Accent", "attrs": {"size": 12}}));
    run(&mut s, "charStyle.apply", json!({"name": "Accent", "id": from.0}));
    copy_type(&mut s, from);
    s.select_tool("type", ViewInfo::default()).unwrap();
    let edit = |s: &Session| (s.tool_options()["editing"].clone(), s.active().unwrap().selection.objects.clone());
    let accent = |s: &Session| first(&text_of(s, a)).style_name.is_some();
    for both in [false, true] {
        let (before, after) = if both { (vec![a, b], vec![a, b]) } else { (vec![a], vec![b]) };
        run(&mut s, "select.set", json!({"ids": before.iter().map(|id| id.0).collect::<Vec<_>>()}));
        s.set_tool_option("textSelection", &json!({"editing": a.0, "anchor": 0, "caret": 0}));
        s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": a.0}));
        let mut copy = json!(**s.clipboard.type_range.as_ref().unwrap());
        copy["clipboard"] = json!(true);
        s.set_tool_option("copy", &copy);
        s.tool_text(&story, ViewInfo::default()).unwrap();
        assert_eq!(text_of(&s, a).plain_text() + &text_of(&s, b).plain_text(), story);
        assert_eq!((accent(&s), edit(&s)), (true, (json!(b.0), after.clone())));

        run(&mut s, "paint.setFill", json!({"ids": [b.0], "color": "#ff0000"}));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((accent(&s), edit(&s)), (true, (json!(b.0), after.clone())), "the color's undo");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((accent(&s), edit(&s)), (false, (json!(a.0), before.clone())), "the paste's undo");
        assert_eq!(s.tool_options()["caret"], json!(first_len));
        run(&mut s, "edit.redo", json!({}));
        assert_eq!((accent(&s), edit(&s)), (true, (json!(b.0), after)));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(edit(&s), (json!(a.0), before));
    }
    // The story looks as it did before the pastes, and Undo and Redo of a color leave the edit where it is.
    for frame in [a, b] {
        s.set_tool_option("textSelection", &json!({"editing": frame.0, "anchor": 0, "caret": 0}));
        run(&mut s, "paint.setFill", json!({"ids": [a.0, b.0], "color": "#ff0000"}));
        for step in ["edit.undo", "edit.redo", "edit.undo"] {
            run(&mut s, step, json!({}));
            assert_eq!(edit(&s), (json!(frame.0), vec![a, b]), "{step}");
        }
    }
}

/// With Real-time Drawing off, what is typed right before a paste goes into the document with it. Undo of
/// the paste still puts the edit back in its frame, with the typed text there.
#[test]
fn undo_of_a_paste_after_queued_typing_moves_the_edit_back() {
    let mut s = Session::new();
    new_doc(&mut s);
    let (a, b) = threaded(&mut s);
    let whole = |s: &Session| text_of(s, a).plain_text() + &text_of(s, b).plain_text();
    let typed = format!("i{}", whole(&s));
    let from = text(&mut s, &typed);
    run(&mut s, "charStyle.new", json!({"name": "Accent", "attrs": {"size": 12}}));
    run(&mut s, "charStyle.apply", json!({"name": "Accent", "id": from.0}));
    copy_type(&mut s, from);
    run(&mut s, "prefs.set", json!({"key": "realTimeDrawing", "value": false}));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    s.select_tool("type", ViewInfo::default()).unwrap();
    let mut copy = json!(**s.clipboard.type_range.as_ref().unwrap());
    copy["clipboard"] = json!(true);
    s.set_tool_option("copy", &copy);
    s.set_tool_option("textSelection", &json!({"editing": a.0, "anchor": 0, "caret": 0}));
    s.tool_text("i", ViewInfo::default()).unwrap();
    s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": a.0}));
    s.tool_text(&typed, ViewInfo::default()).unwrap();
    assert_eq!((whole(&s), &s.tool_options()["editing"]), (typed.clone(), &json!(b.0)));
    assert!(first(&text_of(&s, a)).style_name.is_some());
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((whole(&s), &s.tool_options()["editing"]), (typed, &json!(a.0)));
    assert!(first(&text_of(&s, a)).style_name.is_none());
}

/// A paste over a whole story that leaves its text and formatting as they were makes no undo step, and
/// neither does one that clears type without text. One that empties other type does.
#[test]
fn a_paste_that_changes_nothing_makes_no_step_with_clear() {
    let mut s = Session::new();
    new_doc(&mut s);
    let (a, b) = threaded(&mut s);
    let story = text_of(&s, a).plain_text() + &text_of(&s, b).plain_text();
    let from = text(&mut s, &story);
    run(&mut s, "text.setStyle", json!({"ids": [from.0], "size": 12}));
    let (empty, other) = (text(&mut s, "x"), text(&mut s, "cd"));
    run(&mut s, "text.editRange", json!({"id": empty.0, "start": 0, "end": 1, "insert": ""}));
    copy_type(&mut s, from);
    let mut paste = |clear: &[NodeId]| {
        let steps = undo_steps(&s);
        let end = text_of(&s, a).plain_text().len();
        run(&mut s, "text.paste", json!({"id": a.0, "start": 0, "end": end, "clear": clear.iter().map(|id| id.0).collect::<Vec<_>>()}));
        assert_eq!(text_of(&s, a).plain_text() + &text_of(&s, b).plain_text(), story);
        undo_steps(&s) - steps
    };
    // The first paste may give the story the copied type's formatting.
    paste(&[b]);
    assert_eq!(paste(&[b]), 0, "the same text flows into the same frames");
    assert_eq!(paste(&[b, empty]), 0, "the cleared type has no text");
    assert_eq!(paste(&[b, other]), 1, "the cleared type had text");
    assert_eq!(paste(&[b, other]), 0);
}

/// With the `pasteTextFormatting` preference `plain`, a script's paste brings no resource.
#[test]
fn a_plain_paste_brings_nothing() {
    let mut s = Session::new();
    new_doc(&mut s);
    accented(&mut s, 40);
    s.execute("select.none", &json!({})).unwrap();
    script(&mut s, "app.activeDocument.textFrames[0].textRange.select(); app.copy();");
    s.execute("prefs.set", &json!({"key": "pasteTextFormatting", "value": "plain"})).unwrap();
    new_doc(&mut s);
    let into = text(&mut s, "ab");
    s.execute("select.none", &json!({})).unwrap();
    script(&mut s, "app.activeDocument.textFrames[0].textRange.select(); app.paste();");
    assert_eq!(text_of(&s, into).plain_text(), "Hi");
    assert_eq!(first(&text_of(&s, into)).style_name.as_deref(), None);
    assert!(!doc(&s).char_styles.iter().any(|x| x.name == "Accent"));
}

/// `clear` takes the text out of other type in the same undo step, and a clipboard without
/// characters copied from type is refused with nothing changed.
#[test]
fn text_paste_clears_other_type_and_refuses_other_clipboards() {
    let mut s = Session::new();
    new_doc(&mut s);
    let from = accented(&mut s, 40);
    copy_type(&mut s, from);
    new_doc(&mut s);
    let (into, other) = (text(&mut s, "ab"), text(&mut s, "cd"));
    let steps = undo_steps(&s);
    s.execute("text.paste", &json!({"id": into.0, "start": 1, "end": 2, "clear": [other.0]})).unwrap();
    assert_eq!((text_of(&s, into).plain_text(), text_of(&s, other).plain_text()), ("aHi".to_string(), String::new()));
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("select.set", &json!({"ids": [into.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let before = text_of(&s, into);
    let e = s.execute("text.paste", &json!({"id": into.0, "start": 0, "end": 0})).unwrap_err().to_string();
    assert!(e.contains("no characters copied from type"), "{e}");
    assert_eq!(text_of(&s, into), before);
    assert_eq!(undo_steps(&s), steps + 1);
}
