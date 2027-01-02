//! Text items of the Libraries panel: type kept with its styles and placed in another document with
//! them, without them, or into the type being edited.

use serde_json::{Value, json};
use vectorcraft_doc::{CharStyle, NodeId, NodeKind, ParaStyle, TextKind, TextObject};
use vectorcraft_engine_test_support::calls::undo_len;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

include!("../../../engine/src/tests/support/library_text.rs");

/// The one object `r`, the answer to `library.use`, names.
fn placed(r: &Value) -> NodeId {
    assert_eq!((&r["kind"], r["ids"].as_array().map(Vec::len)), (&json!("text"), Some(1)), "{r}");
    NodeId(r["ids"][0].as_u64().unwrap())
}

/// The params the journal has for the last `library.use`.
fn last_use(s: &Session) -> Value {
    s.journal.since(0).iter().rev().find(|(id, _)| id == "library.use").map(|(_, p)| p.clone()).unwrap()
}

/// The names of the current library's text items.
fn names(s: &mut Session) -> Vec<String> {
    let got = run(s, "library.get", json!({}));
    got["texts"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

/// The Type tool with bytes `start`..`end` of `id` selected.
fn edit(s: &mut Session, id: NodeId, start: usize, end: usize) {
    run(s, "select.set", json!({"ids": [id.0]}));
    s.select_tool("type", ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": start, "caret": end}));
    assert_eq!(s.tool_options()["editing"], json!(id.0));
}

/// The text of each stretch of one size and character style, with them.
fn look(t: &TextObject) -> Vec<(String, f64, Option<&str>)> {
    let mut found: Vec<(String, f64, Option<&str>)> = vec![];
    for r in &t.runs {
        let style = (r.style.size, r.style.style_name.as_deref());
        match found.last_mut() {
            Some(last) if (last.1, last.2) == style => last.0.push_str(&r.text),
            _ => found.push((r.text.clone(), style.0, style.1)),
        }
    }
    found
}

/// A text item is listed with a thumbnail and placed in another document with its formatting and
/// its styles, centered on the point given, in one undo step.
#[test]
fn a_text_item_is_placed_with_its_styles_in_another_document() {
    let (mut s, id) = sale();
    let list = run(&mut s, "library.list", json!({}));
    assert_eq!(list["libraries"][0]["texts"], 1);
    assert!(run(&mut s, "library.get", json!({}))["texts"][0]["thumbnail"].as_str().is_some_and(|t| !t.is_empty()));
    let source = obj(&s, id);

    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let before = undo_len(&s);
    let r = run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "center": [150, 120]}));
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    let new = placed(&r);
    let t = obj(&s, new);
    assert_eq!(look(&t), [("Sale ".into(), 20.0, None), ("now".into(), 30.0, Some("Loud"))]);
    assert_eq!(t.para, source.para);
    assert_eq!(t.para.style_name.as_deref(), Some("Head"));
    let center = s.doc().unwrap().doc.node(new).unwrap().visual_bounds().unwrap().center();
    assert!((center.x - 150.0).abs() < 0.01 && (center.y - 120.0).abs() < 0.01, "{center:?}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.char_styles.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Loud"]);
    assert_eq!(doc.para_styles.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Head"]);
    assert_eq!(s.doc().unwrap().selection.objects, [new], "the copy is selected");
}

/// Placed without styles, the text has the default attributes, and the document gets no styles.
#[test]
fn a_text_item_is_placed_without_its_styles() {
    let (mut s, _) = sale();
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let r = run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "place": "withoutStyles", "center": [150, 120]}));
    let new = placed(&r);
    let t = obj(&s, new);
    assert_eq!(t.runs.iter().map(|r| (r.text.as_str(), &r.style)).collect::<Vec<_>>(), [("Sale now", &CharStyle::default())]);
    assert_eq!((&t.para, t.paras.len()), (&ParaStyle::default(), 0));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.char_styles.is_empty() && doc.para_styles.is_empty(), "no styles come with it");
    let center = doc.node(new).unwrap().visual_bounds().unwrap().center();
    assert!((center.x - 150.0).abs() < 0.01 && (center.y - 120.0).abs() < 0.01, "{center:?}");
}

/// Placed without styles, the text takes the Normal styles and the black of the document it is placed
/// in, and is centered at its size there.
#[test]
fn a_text_item_without_its_styles_takes_the_documents_normal_styles() {
    let (mut s, _) = sale();
    run(&mut s, "file.new", json!({"width": 300, "height": 300, "colorMode": "cmyk"}));
    run(&mut s, "charStyle.setAttrs", json!({"name": "[Normal Character Style]", "attrs": {"size": 18.0}}));
    run(&mut s, "paraStyle.setAttrs", json!({"name": "[Normal Paragraph Style]", "attrs": {"space_after": 6.0}}));
    let r = run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "place": "withoutStyles", "center": [150, 120]}));
    let new = placed(&r);
    let t = obj(&s, new);
    assert_eq!(look(&t), [("Sale now".into(), 18.0, None)]);
    assert_eq!(t.runs[0].style.fill, vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    assert_eq!(t.para.space_after, 6.0);
    assert_eq!(center(&s, new), (150.0, 120.0));
}

/// The center of what object `id` draws.
fn center(s: &Session, id: NodeId) -> (f64, f64) {
    let c = s.doc().unwrap().doc.node(id).unwrap().visual_bounds().unwrap().center();
    ((c.x * 10.0).round() / 10.0, (c.y * 10.0).round() / 10.0)
}

/// An inline graphic stays in the text when its formatting goes, still bound to its symbol. The type
/// is centered with the size of its graphic, wider than a character, with or without formatting,
/// also in a library graphic.
#[test]
fn text_placed_without_styles_keeps_its_inline_graphic() {
    let mut s = session();
    let e = run(&mut s, "shape.ellipse", json!({"x": 100, "y": 300, "width": 200, "height": 20}));
    run(&mut s, "select.set", json!({"ids": [e["id"]]}));
    run(&mut s, "symbol.new", json!({"name": "Dot"}));
    let id = text(&mut s, "ab");
    run(&mut s, "text.insertInline", json!({"id": id.0, "at": 1, "symbol": "Dot"}));
    // Without the graphic's character in the name.
    assert_eq!(run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}))["name"], "ab");
    run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id.0], "name": "Art"}));
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "ab", "place": "withoutStyles", "center": [150, 120]})));
    let t = obj(&s, new);
    assert_eq!(t.runs.iter().map(|r| r.inline.is_some()).collect::<Vec<_>>(), [false, true, false]);
    assert_eq!(s.doc().unwrap().doc.symbols.iter().map(|y| y.name.as_str()).collect::<Vec<_>>(), ["Dot"]);
    assert_eq!(center(&s, new), (150.0, 120.0));
    let copy = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "ab", "center": [140, 90]})));
    assert_eq!(center(&s, copy), (140.0, 90.0));
    let art = run(&mut s, "library.use", json!({"kind": "graphic", "item": "Art", "center": [130, 60]}))["ids"][0].as_u64().unwrap();
    assert_eq!(center(&s, NodeId(art)), (130.0, 60.0));
}

/// Type in a composite font is measured in it when it is placed in a document without that font, as
/// a text item and in a graphic.
#[test]
fn placed_type_is_measured_in_its_composite_font() {
    let mut s = session();
    let parts = json!({"kanji": {"font": "Source Sans 3"}, "roman": {"font": "JetBrains Mono", "size": 50}});
    run(&mut s, "type.compositeFonts.set", json!({"fonts": [{"name": "CF Library", "parts": parts}]}));
    let id = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Sale now", "size": 40, "font": "CF Library"}))["id"].clone();
    let source = obj(&s, NodeId(id.as_u64().unwrap())).cached_bounds.unwrap();
    run(&mut s, "library.create", json!({"name": "Copy"}));
    for kind in ["text", "graphic"] {
        run(&mut s, "library.add", json!({"kind": kind, "ids": [id], "name": "Sale"}));
    }
    for kind in ["text", "graphic"] {
        run(&mut s, "file.new", json!({"width": 300, "height": 300}));
        let r = run(&mut s, "library.use", json!({"kind": kind, "item": "Sale", "center": [150, 120]}));
        let new = NodeId(r["ids"][0].as_u64().unwrap());
        let bounds = obj(&s, new).cached_bounds.unwrap();
        assert!((bounds.width() - source.width()).abs() < 0.01, "{kind}: {bounds:?} {source:?}");
        assert_eq!(center(&s, new), (150.0, 120.0), "{kind}");
    }
}

/// Scaled type placed without styles shows at the default size, not at a multiple of it.
#[test]
fn scaled_text_placed_without_styles_shows_at_the_default_size() {
    let mut s = session();
    let id = text(&mut s, "Sale");
    s.edit("Scale", |d, _| {
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
        t.xf = craft_geom::Affine::scale(3.0) * t.xf;
        Ok(())
    })
    .unwrap();
    run(&mut s, "library.create", json!({"name": "Copy"}));
    run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Sale", "place": "withoutStyles"})));
    let t = obj(&s, new);
    let shown = t.runs[0].style.size * t.xf.as_coeffs()[0];
    assert!((shown - CharStyle::default().size).abs() < 1e-6, "{shown}");
}

/// The pattern that new type of the document is filled with shows at its own size in scaled type placed
/// without styles.
#[test]
fn scaled_text_placed_without_styles_shows_the_normal_pattern_at_its_size() {
    let mut s = session();
    let id = text(&mut s, "Sale");
    let shape = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "object.pattern.make", json!({"ids": [shape], "name": "Dots", "edit": false}));
    let dots = vectorcraft_doc::pattern::pattern_paint("Dots");
    run(&mut s, "charStyle.setAttrs", json!({"name": "[Normal Character Style]", "attrs": {"fill": dots}}));
    s.edit("Scale", |d, _| {
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
        t.xf = craft_geom::Affine::scale(3.0) * t.xf;
        Ok(())
    })
    .unwrap();
    run(&mut s, "library.create", json!({"name": "Copy"}));
    run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Sale", "place": "withoutStyles"})));
    let t = obj(&s, new);
    let vectorcraft_color::Paint::Pattern { pattern, xf } = &t.runs[0].style.fill else { panic!("{:?}", t.runs[0].style.fill) };
    let [a, b, c, d, ..] = xf.as_coeffs();
    let scale = t.xf.as_coeffs()[0];
    assert!((scale - 3.0).abs() < 1e-6, "{scale}");
    assert_eq!((pattern.as_str(), b, c), ("Dots", 0.0, 0.0));
    assert!((a * scale - 1.0).abs() < 1e-6 && (d * scale - 1.0).abs() < 1e-6, "{xf:?}");
}

/// Dynamic Text goes with the formatting, so the characters keep the default size.
#[test]
fn text_placed_without_styles_is_not_sized_by_dynamic_text() {
    let mut s = session();
    let r = run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Sale", "size": 20, "area": {"width": 200, "height": 100}}));
    s.edit("Block", |d, _| {
        let Some(NodeKind::Text(t)) = d.node_mut(NodeId(r["id"].as_u64().unwrap())).map(|n| &mut n.kind) else { panic!("not text") };
        t.dynamic_text = true;
        Ok(())
    })
    .unwrap();
    run(&mut s, "library.create", json!({"name": "Copy"}));
    run(&mut s, "library.add", json!({"kind": "text", "ids": [r["id"]]}));
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Sale", "place": "withoutStyles"})));
    let t = obj(&s, new);
    assert!(!t.dynamic_text);
    assert_eq!(look(&t), [("Sale".into(), CharStyle::default().size, None)]);
}

/// Put inline, the text replaces what the Type tool has selected, with its formatting, and the
/// caret goes after it; the replay of the step needs neither the tool nor the library.
#[test]
fn a_text_item_goes_into_the_type_being_edited() {
    let (mut s, _) = sale();
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let id = text(&mut s, "Buy it today");
    edit(&mut s, id, 4, 6);
    let before = undo_len(&s);
    let r = run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "place": "inline"}));
    assert_eq!(r, json!({"kind": "text", "id": id.0, "caret": 12}));
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), "Buy Sale now today");
    assert_eq!(look(&t), [("Buy Sale ".into(), 20.0, None), ("now".into(), 30.0, Some("Loud")), (" today".into(), 20.0, None)]);
    let o = s.tool_options();
    assert_eq!((&o["editing"], &o["start"], &o["end"]), (&json!(id.0), &json!(12), &json!(12)));
    assert_eq!(undo_len(&s), before + 1, "one undo step");
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Place Inline");

    let mut step = last_use(&s);
    assert_eq!(step["selectedText"], json!({"id": id.0, "start": 4, "end": 6}));
    let mut replay = session();
    let same = text(&mut replay, "Buy it today");
    run(&mut replay, "select.none", json!({}));
    step["selectedText"]["id"] = json!(same.0);
    run(&mut replay, "library.use", step);
    assert_eq!(look(&obj(&replay, same)), look(&t));
    assert_eq!(replay.doc().unwrap().selection.objects, [same], "as the caret selects it");

    // An action puts the text where the caret is when it plays.
    let action = s.journal_for_action(0).into_iter().rev().find(|(id, _)| id == "library.use").map(|(_, p)| p).unwrap();
    assert!(action.get("id").is_none() && action.get("selectedText").is_none(), "{action}");
    let other = text(&mut replay, "Now: ");
    edit(&mut replay, other, 5, 5);
    run(&mut replay, "library.use", action);
    assert_eq!(obj(&replay, other).plain_text(), "Now: Sale now");

    run(&mut s, "edit.undo", json!({}));
    assert_eq!(obj(&s, id).plain_text(), "Buy it today");
}

/// Named by its id, type takes the text at its end, at a caret or over a range. The offsets past
/// its text are its end.
#[test]
fn a_text_item_goes_into_the_type_object_named() {
    for (at, want) in [
        (json!({}), "ab Sale now"),
        (json!({"start": 1}), "aSale nowb "),
        (json!({"end": 1}), "aSale nowb "),
        (json!({"start": 0, "end": 2}), "Sale now "),
        (json!({"start": 900}), "ab Sale now"),
    ] {
        let (mut s, _) = sale();
        let id = text(&mut s, "ab ");
        let mut p = json!({"kind": "text", "item": "Sale now", "place": "inline", "id": id.0});
        for (k, v) in at.as_object().unwrap() {
            p[k] = v.clone();
        }
        run(&mut s, "library.use", p);
        assert_eq!(obj(&s, id).plain_text(), want, "{at}");
    }
}

/// Text put inline over the end of a paragraph joins the next one to it: the characters that move
/// take the size of the paragraph style they are then in, and the item's keep their own.
#[test]
fn text_placed_inline_leaves_the_rest_in_the_paragraph_style_it_joins() {
    let (mut s, _) = sale();
    let id = NodeId(run(&mut s, "text.create", json!({"x": 100, "y": 200, "text": "One\nTwo", "size": 12}))["id"].as_u64().unwrap());
    run(&mut s, "paraStyle.new", json!({"name": "Body", "attrs": {}, "charAttrs": {"size": 36.0}}));
    run(&mut s, "paraStyle.apply", json!({"name": "Body", "id": id.0, "start": 0, "end": 3}));
    let set = |text: &str, size: f64| (text.to_string(), size, None);
    assert_eq!(look(&obj(&s, id)), [set("One\n", 36.0), set("Two", 12.0)]);
    run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "place": "inline", "id": id.0, "start": 1, "end": 5}));
    let now = ("now".to_string(), 30.0, Some("Loud"));
    assert_eq!(look(&obj(&s, id)), [set("O", 36.0), set("Sale ", 20.0), now, set("wo", 36.0)]);
}

/// Text put inline while typing goes in after what was typed, which stays a step of its own.
#[test]
fn text_placed_inline_while_typing_keeps_the_typing() {
    let (mut s, _) = sale();
    s.prefs.placeholder_text = false;
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, 50.0, 300.0), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    s.tool_text("Big ", v).unwrap();
    run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "place": "inline"}));
    assert_eq!(obj(&s, id).plain_text(), "Big Sale now");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(obj(&s, id).plain_text(), "Big ");
}

/// The characters selected with the Type tool become an item of their own; at a caret, and with all
/// the characters selected, it is the whole type object.
#[test]
fn the_selected_characters_are_added() {
    let (mut s, id) = sale();
    edit(&mut s, id, 5, 8);
    assert_eq!(run(&mut s, "library.add", json!({"kind": "text"}))["name"], "now");
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "now"})));
    assert_eq!(look(&obj(&s, new)), [("now".into(), 30.0, Some("Loud"))]);
    for (start, end) in [(2, 2), (0, 8)] {
        edit(&mut s, id, start, end);
        let r = run(&mut s, "library.add", json!({"kind": "text"}));
        assert_eq!((&r["name"], &r["existing"]), (&json!("Sale now"), &json!(true)), "{start}..{end}");
    }
    assert_eq!(names(&mut s), ["Sale now", "now"]);
}

/// Some of the characters of area type become point type; all of them are the object, which keeps its
/// frame.
#[test]
fn area_type_keeps_its_frame_when_all_its_characters_are_selected() {
    let mut s = session();
    let id =
        run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Sale now", "size": 12, "area": {"width": 150, "height": 60}}))["id"].clone();
    let id = NodeId(id.as_u64().unwrap());
    run(&mut s, "library.create", json!({"name": "Copy"}));
    for (start, name) in [(0, "Whole"), (5, "Part")] {
        edit(&mut s, id, start, 8);
        run(&mut s, "library.add", json!({"kind": "text", "name": name}));
    }
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let whole = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Whole"})));
    assert_eq!(frame_size(&obj(&s, whole)), (150, 60));
    let part = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Part"})));
    assert!(matches!(obj(&s, part).kind, TextKind::Point));
}

/// A text that a full library holds is reported as there already; another one is refused.
#[test]
fn a_full_library_still_finds_the_text_it_holds() {
    let (mut s, id) = sale();
    let other = text(&mut s, "Other");
    let file: Value = serde_json::from_str(run(&mut s, "library.export", json!({}))["data"].as_str().unwrap()).unwrap();
    let texts: Vec<Value> =
        std::iter::once(file["texts"][0].clone()).chain((1..10_000).map(|i| json!({"name": format!("T{i}"), "data": "AAAA"}))).collect();
    run(&mut s, "library.import", json!({"data": json!({"name": "Full", "texts": texts}).to_string()}));
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
    assert_eq!((&r["name"], &r["existing"]), (&json!("Sale now"), &json!(true)));
    let e = s.execute("library.add", &json!({"kind": "text", "ids": [other.0]})).unwrap_err().to_string();
    assert!(e.contains("10000 items"), "{e}");
}

/// Two threaded area type frames holding `story`.
fn threaded(s: &mut Session, story: &str) -> (NodeId, NodeId) {
    let a = run(s, "text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}}))["id"].clone();
    let b = run(s, "shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 200}))["id"].clone();
    run(s, "select.set", json!({"ids": [a, b]}));
    run(s, "text.thread.create", json!({}));
    let (a, b) = (NodeId(a.as_u64().unwrap()), NodeId(b.as_u64().unwrap()));
    assert!(!obj(s, a).plain_text().is_empty() && !obj(s, b).plain_text().is_empty(), "the story runs through both frames");
    (a, b)
}

/// The width and height of area type's frame, in whole points.
fn frame_size(t: &TextObject) -> (i64, i64) {
    let TextKind::Area { frame } = &t.kind else { panic!("not area type") };
    let b = frame.bounds().unwrap();
    (b.width().round() as i64, b.height().round() as i64)
}

/// The frames of a threaded text add its whole text, in the first frame's shape; one frame adds the
/// text it shows.
#[test]
fn threaded_text_is_added_whole_or_by_the_frame() {
    let mut s = session();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let (a, b) = threaded(&mut s, &story);
    run(&mut s, "library.add", json!({"kind": "text", "ids": [b.0, a.0], "name": "Whole"}));
    run(&mut s, "library.add", json!({"kind": "text", "ids": [b.0], "name": "Second"}));
    let (shown, frame) = (obj(&s, b).plain_text(), frame_size(&obj(&s, a)));
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let whole = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Whole"})));
    let t = obj(&s, whole);
    assert_eq!((t.plain_text(), frame_size(&t)), (story, frame));
    let second = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Second"})));
    let t = obj(&s, second);
    assert_eq!(t.plain_text(), shown);
    assert!(!t.first_para_continues, "its first line starts a paragraph");
}

/// Text put inline in a full frame of threaded text flows on into the next, and the caret goes after
/// it there.
#[test]
fn the_caret_follows_text_placed_inline_into_the_next_frame() {
    let (mut s, _) = sale();
    let long = text(&mut s, &"many more words ".repeat(12));
    run(&mut s, "library.add", json!({"kind": "text", "ids": [long.0], "name": "Long"}));
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let (a, b) = threaded(&mut s, &story);
    let at = obj(&s, a).plain_text().len() - 1;
    edit(&mut s, a, at, at);
    let r = run(&mut s, "library.use", json!({"kind": "text", "item": "Long", "place": "inline"}));
    let (first, second) = (obj(&s, a).plain_text().len(), obj(&s, b).plain_text());
    let o = s.tool_options();
    let caret = o["start"].as_u64().unwrap() as usize;
    assert_eq!((&o["editing"], &o["end"]), (&json!(b.0), &o["start"]));
    assert_eq!(first + caret, at + "many more words ".len() * 12);
    assert!(second[..caret].ends_with("many more words "), "{second}");
    assert_eq!(r, json!({"kind": "text", "id": b.0, "caret": caret}), "the reply names the caret's frame");

    // The same without the Type tool, into the frame named.
    run(&mut s, "edit.undo", json!({}));
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let named = run(&mut s, "library.use", json!({"kind": "text", "item": "Long", "place": "inline", "id": a.0, "start": at}));
    assert_eq!(named, r);
}

/// Text put inline over all the text of a frame, its last paragraph break included, joins the
/// paragraph the next frame starts with and takes that paragraph's attributes.
#[test]
fn text_placed_inline_over_a_frame_joins_the_next_frames_paragraph() {
    let (mut s, _) = sale();
    let story = ["one"; 12].join("\n");
    let (a, b) = threaded(&mut s, &story);
    let (first, second) = (obj(&s, a).plain_text(), obj(&s, b));
    assert!(first.ends_with('\n'), "{first:?}");
    let style = second.para_at(0).style_name.clone();
    assert_ne!(style.as_deref(), Some("Head"));
    run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "place": "inline", "id": a.0, "start": 0, "end": first.len()}));
    let t = obj(&s, a);
    assert!(t.plain_text().starts_with("Sale nowone\n"), "{:?}", t.plain_text());
    assert_eq!(t.para_at(0).style_name, style);
}

/// After Select All in threaded text the item takes the place of the whole text.
#[test]
fn text_placed_inline_replaces_the_whole_story_selected() {
    let (mut s, _) = sale();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let (a, b) = threaded(&mut s, &story);
    edit(&mut s, b, 0, 0);
    run(&mut s, "select.all", json!({}));
    assert_eq!(s.tool_options()["story"], json!([a.0, b.0]));
    let r = run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "place": "inline"}));
    assert_eq!((obj(&s, a).plain_text().as_str(), obj(&s, b).plain_text().as_str()), ("Sale now", ""));
    let o = s.tool_options();
    assert_eq!((&r["id"], &r["caret"]), (&o["editing"], &o["start"]), "the reply names the caret's frame");
    assert_eq!(last_use(&s)["selectedText"]["clear"], json!([b.0]), "a replay replaces the whole text too");
}

/// An object's effects and transparency stay behind, and the reply says so; plain type has no warning.
#[test]
fn a_text_item_warns_of_the_look_it_does_not_keep() {
    let (mut s, id) = sale();
    assert!(run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]})).get("warning").is_none());
    // Each of these settings alone, with none of them left on by the one before.
    for (key, value) in [("knockout", json!("on")), ("knockoutShape", json!(true)), ("isolate", json!(true))] {
        run(&mut s, "transparency.set", json!({"ids": [id.0], (key): value}));
        let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
        assert!(r["warning"].as_str().unwrap_or_default().contains("Add it as a graphic"), "{key}: {r}");
        run(&mut s, "edit.undo", json!({}));
        let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
        assert!(r.get("warning").is_none(), "{key} undone: {r}");
    }
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "transparency.set", json!({"opacity": 40}));
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0], "name": "Faded"}));
    assert_eq!(r["existing"], true, "the same text");
    assert!(r["warning"].as_str().unwrap().contains("Add it as a graphic"), "{r}");
    assert!(run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id.0]})).get("warning").is_none());
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now"})));
    assert_eq!(s.doc().unwrap().doc.node(new).unwrap().opacity, 1.0);
}

/// Type `id` on the left perspective plane, drawn through a projection, as one undo step.
fn put_on_plane(s: &mut Session, id: NodeId) {
    let projection = Some([1.0, 0.0, 0.0, 0.2, 1.0, 0.0, 0.001, 0.0, 1.0]);
    s.edit("Attach", |d, _| {
        let plane = vectorcraft_doc::PerspectiveAttachment { projection, ..vectorcraft_doc::PerspectiveAttachment::new("left", 0.0) };
        d.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(plane));
        Ok(())
    })
    .unwrap();
}

/// The reply to `library.add` names an object's look, perspective, text wrap, slice options and attributes, each
/// alone and all of them together. A graphic keeps them all.
#[test]
fn a_text_item_names_the_perspective_and_attributes_it_does_not_keep() {
    let (mut s, id) = sale();
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let add = |s: &mut Session| run(s, "library.add", json!({"kind": "text", "ids": [id.0]}));
    s.edit("Set empty attributes", |d, _| {
        d.node_mut(id).unwrap().extras_mut().attrs = Some(Box::default());
        Ok(())
    })
    .unwrap();
    assert!(add(&mut s).get("warning").is_none(), "empty attributes");
    run(&mut s, "edit.undo", json!({}));

    let warning = |lost: &str| json!(format!("The text item does not keep its object's {lost}. Add it as a graphic to keep its look and settings."));
    let link = "attributes (such as a URL or note)";
    let settings = [
        ("effect.apply", json!({"ids": [id.0], "effect": "stylize.dropShadow"}), "effects"),
        ("transparency.set", json!({"ids": [id.0], "opacity": 40}), "transparency"),
        ("appearance.addFill", json!({"ids": [id.0]}), "fills"),
        ("object.textWrap.make", json!({"ids": [id.0]}), "text wrap"),
        ("object.slice.make", json!({"ids": [id.0]}), "slice options"),
        ("attributes.set", json!({"ids": [id.0], "url": "https://example.com/"}), link),
        ("attributes.set", json!({"ids": [id.0], "note": "Ask first"}), link),
    ];
    put_on_plane(&mut s, id);
    assert_eq!(add(&mut s)["warning"], warning("perspective"));
    run(&mut s, "edit.undo", json!({}));
    for (command, p, lost) in &settings {
        run(&mut s, command, p.clone());
        assert_eq!(add(&mut s)["warning"], warning(lost), "{command} {p}");
        run(&mut s, "edit.undo", json!({}));
        assert!(add(&mut s).get("warning").is_none(), "{command} {p} undone");
    }

    put_on_plane(&mut s, id);
    run(&mut s, "attributes.set", json!({"ids": [id.0], "url": "https://example.com/"}));
    assert_eq!(add(&mut s)["warning"], warning("perspective and attributes (such as a URL or note)"));
    run(&mut s, "object.textWrap.make", json!({"ids": [id.0]}));
    run(&mut s, "object.slice.make", json!({"ids": [id.0]}));
    run(&mut s, "transparency.set", json!({"ids": [id.0], "opacity": 40}));
    let all = "transparency, perspective, text wrap, slice options and attributes (such as a URL or note)";
    assert_eq!(add(&mut s)["warning"], warning(all));

    let r = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id.0], "name": "Sign"}));
    assert!(r.get("warning").is_none(), "{r}");
    let r = run(&mut s, "library.use", json!({"kind": "graphic", "item": r["id"], "center": [200, 200]}));
    let node = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    assert!(node.projection().is_some(), "still drawn on its plane");
    assert!(node.opacity < 1.0, "still transparent");
    assert_eq!(node.url(), Some("https://example.com/"));
    assert!(node.extras().wrap.is_some() && node.extras().slice.is_some(), "text wrap and slice options");
}

/// An effect on one of the object's added fills counts as an effect.
#[test]
fn a_text_item_names_the_effects_on_a_fill_it_does_not_keep() {
    let (mut s, id) = sale();
    run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
    run(&mut s, "effect.apply", json!({"ids": [id.0], "item": 0, "effect": "stylize.dropShadow"}));
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
    assert_eq!(r["warning"], json!("The text item does not keep its object's effects and fills. Add it as a graphic to keep its look and settings."));
}

/// The opacity and the blend mode of one of the object's added fills count as transparency.
#[test]
fn a_text_item_names_the_transparency_on_a_fill_it_does_not_keep() {
    for (setting, value) in [("opacity", json!(40)), ("blend", json!("multiply"))] {
        let (mut s, id) = sale();
        run(&mut s, "appearance.addFill", json!({"ids": [id.0]}));
        run(&mut s, "transparency.set", json!({"ids": [id.0], "item": 0, (setting): value}));
        let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
        assert_eq!(
            r["warning"],
            json!("The text item does not keep its object's transparency and fills. Add it as a graphic to keep its look and settings.")
        );
    }
}

/// An effect on the area frame itself counts as an effect.
#[test]
fn a_text_item_names_the_effects_on_an_area_frame_it_does_not_keep() {
    let mut s = session();
    let r = run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": "Sale", "size": 20, "area": {"width": 200, "height": 100}}));
    let id = NodeId(r["id"].as_u64().unwrap());
    run(&mut s, "effect.apply", json!({"ids": [id.0], "effect": "stylize.dropShadow"}));
    s.edit("Set frame effects", |d, _| {
        let n = d.node_mut(id).unwrap();
        let NodeKind::Text(t) = &mut n.kind else { panic!("not text") };
        t.type_path_paint.get_or_insert_default().effects = std::mem::take(&mut n.appearance.effects);
        Ok(())
    })
    .unwrap();
    run(&mut s, "library.create", json!({"name": "Copy"}));
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
    assert_eq!(r["warning"], json!("The text item does not keep its object's effects. Add it as a graphic to keep its look and settings."));
}

/// Two of the three frames of a threaded text add all of it, so the reply names the attributes of the third
/// frame too. One frame alone adds its own text and gives no warning.
#[test]
fn a_text_item_of_threaded_text_names_what_every_frame_loses() {
    let mut s = session();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let (a, b) = threaded(&mut s, &story);
    let c = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 220, "width": 150, "height": 100}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b.0, c]}));
    run(&mut s, "text.thread.create", json!({}));
    assert_eq!(s.doc().unwrap().doc.story_of(a), [a, b, NodeId(c.as_u64().unwrap())], "one text in three frames");
    run(&mut s, "attributes.set", json!({"ids": [c], "url": "https://example.com/"}));
    run(&mut s, "library.create", json!({"name": "Copy"}));
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [a.0, b.0]}));
    let warning = json!(
        "The text item does not keep its object's attributes (such as a URL or note). \
         Add all frames of the text as a graphic to keep its look and settings."
    );
    assert_eq!(r["warning"], warning);
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [a.0, b.0, c]}));
    assert_eq!(r["warning"], warning);
    assert!(run(&mut s, "library.add", json!({"kind": "text", "ids": [a.0]})).get("warning").is_none());
}

/// What has no text to add, and what can't be placed, is refused without an undo step or an item.
#[test]
fn text_items_that_cannot_be_added_or_placed_are_refused() {
    let (mut s, id) = sale();
    let other = text(&mut s, "Other");
    let r = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "select.none", json!({}));
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let before = undo_len(&s);
    for p in
        [json!({}), json!({"ids": []}), json!({"ids": [r]}), json!({"ids": [id.0, r]}), json!({"ids": [id.0, other.0]}), json!({"ids": [9_999_999]})]
    {
        let mut q = p.clone();
        q["kind"] = json!("text");
        assert!(s.execute("library.add", &q).is_err(), "{p}");
    }
    assert_eq!(names(&mut s), ["Sale now"]);
    for p in [
        json!({"place": "plain"}),
        json!({"place": 1}),
        json!({"item": "Missing"}),
        // No type is being edited, and none is named.
        json!({"place": "inline"}),
        json!({"place": "inline", "id": r}),
        json!({"place": "inline", "id": other.0, "start": -1}),
        json!({"place": "inline", "id": other.0, "clear": [other.0]}),
        json!({"place": "inline", "selectedText": {"id": other.0}}),
    ] {
        let mut q = json!({"kind": "text", "item": "Sale now"});
        for (k, v) in p.as_object().unwrap() {
            q[k] = v.clone();
        }
        assert!(s.execute("library.use", &q).is_err(), "{p}");
    }
    assert_eq!(undo_len(&s), before);
    assert_eq!(obj(&s, other).plain_text(), "Other");
}

/// Text items are renamed, grouped, moved, exported and removed as the library's other items are.
#[test]
fn text_items_are_organized_like_other_items() {
    let (mut s, _) = sale();
    let other = text(&mut s, "\n  Second line\nThird");
    assert_eq!(run(&mut s, "library.add", json!({"kind": "text", "ids": [other.0]}))["name"], "Second line");
    run(&mut s, "library.createGroup", json!({"name": "Ads", "items": [{"kind": "text", "item": "Sale now"}]}));
    run(&mut s, "library.renameItem", json!({"kind": "text", "item": "Sale now", "name": "Sale"}));
    assert!(s.execute("library.renameItem", &json!({"kind": "text", "item": "Sale", "name": "Second line"})).is_err(), "taken");
    run(&mut s, "library.moveItem", json!({"kind": "text", "item": "Second line", "group": "Ads", "before": "Sale"}));
    assert_eq!(names(&mut s), ["Second line", "Sale"]);
    let before = run(&mut s, "library.get", json!({}));
    let items = json!([{"kind": "text", "item": "Second line"}, {"kind": "text", "item": "Sale"}]);
    assert_eq!(before["groups"][0]["items"], items);
    // The file holds them.
    let data = run(&mut s, "library.export", json!({}))["data"].clone();
    assert_eq!(run(&mut s, "library.import", json!({"data": data}))["texts"], 2);
    let after = run(&mut s, "library.get", json!({}));
    assert_eq!((&after["texts"], &after["groups"]), (&before["texts"], &before["groups"]));
    run(&mut s, "library.removeItem", json!({"kind": "text", "item": "Sale"}));
    assert_eq!(names(&mut s), ["Second line"]);
}

/// A file written before text items loads without any, and a library without them writes no list of
/// them. Empty names and repeated ones are numbered, a broken thumbnail goes, and an item that
/// doesn't hold one type object is an error when it is used.
#[test]
fn imported_text_items_are_made_consistent() {
    let mut s = session();
    assert_eq!(run(&mut s, "library.import", json!({"data": json!({"name": "Old"}).to_string()}))["texts"], 0);
    let file = run(&mut s, "library.export", json!({}))["data"].as_str().unwrap().to_string();
    assert!(!file.contains("texts"), "{file}");

    let r = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "library.add", json!({"kind": "graphic", "ids": [r]}));
    let file: Value = serde_json::from_str(run(&mut s, "library.export", json!({}))["data"].as_str().unwrap()).unwrap();
    let art = &file["graphics"][0]["data"];
    let messy = json!({"name": "Messy", "texts": [
        {"name": " ", "data": art},
        {"name": "A", "data": "AAAA", "thumbnail": "not a picture"},
        {"name": "A", "data": "?"}
    ]});
    run(&mut s, "library.import", json!({"data": messy.to_string()}));
    assert_eq!(names(&mut s), ["Text", "A", "A 2"]);
    assert_eq!(run(&mut s, "library.get", json!({}))["texts"][1]["thumbnail"], "");
    let before = undo_len(&s);
    for item in ["Text", "A", "A 2"] {
        assert!(s.execute("library.use", &json!({"kind": "text", "item": item})).is_err(), "{item}");
    }
    assert_eq!(undo_len(&s), before);
}

/// Edited, saved and placed again, a text item has its new text with its character and paragraph
/// styles. It keeps its name, group and place in the list, and the copy placed before keeps its text.
#[test]
fn an_edited_text_item_is_saved_and_placed_again() {
    let (mut s, _) = sale();
    let second = text(&mut s, "Second");
    run(&mut s, "library.add", json!({"kind": "text", "ids": [second.0]}));
    let third = text(&mut s, "Third");
    run(&mut s, "library.add", json!({"kind": "text", "ids": [third.0]}));
    let items = json!([{"kind": "text", "item": "Second"}, {"kind": "text", "item": "Sale now"}]);
    run(&mut s, "library.createGroup", json!({"name": "Ads", "items": items}));
    let early = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now"})));
    let before = run(&mut s, "library.get", json!({}));
    let (order, old) = (names(&mut s), kept(&s));

    let id = opened(&mut s, "Sale now");
    assert_eq!(s.documents().len(), 2);
    assert_eq!(look(&obj(&s, id)), [("Sale ".into(), 20.0, None), ("now".into(), 30.0, Some("Loud"))]);
    assert!(!s.doc().unwrap().is_dirty());
    retype(&mut s, id, 0, 4, "Deals");
    let r = run(&mut s, "document.save", json!({}));
    assert_eq!((&r["kind"], &r["item"], &r["name"]), (&json!("text"), &json!("Sale now"), &json!("Sale now")));
    assert_eq!((&r["library"], &r["warnings"]), (&json!(s.libraries.all()[0].0), &json!([])));
    assert!(!s.doc().unwrap().is_dirty() && s.doc().unwrap().path.is_none());

    assert_eq!(names(&mut s), order);
    assert_eq!(run(&mut s, "library.get", json!({}))["groups"], before["groups"]);
    for (now, old) in kept(&s).iter().zip(&old) {
        assert_eq!(now != old, now.name == "Sale now", "{}: only the edited item changes", now.name);
        assert_eq!(now.thumbnail != old.thumbnail, now.name == "Sale now", "{}: its thumbnail shows the new text", now.name);
    }

    s.set_active(0);
    let again = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now"})));
    let t = obj(&s, again);
    assert_eq!(look(&t), [("Deals ".into(), 20.0, None), ("now".into(), 30.0, Some("Loud"))]);
    assert_eq!(t.para.style_name.as_deref(), Some("Head"));
    assert_eq!(obj(&s, early).plain_text(), "Sale now");
}

/// An item that is missing, of another kind or damaged is an error that opens no document.
#[test]
fn a_text_item_that_cannot_be_edited_opens_nothing() {
    let (mut s, _) = sale();
    let art = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "library.add", json!({"kind": "graphic", "ids": [art], "name": "Logo"}));
    let square = s.libraries.all()[0].1.graphics[0].data.clone();
    let texts = json!([{"name": "Art", "data": square}, {"name": "Garbled", "data": "?"}, {"name": "Other", "data": "AAAA"}]);
    run(&mut s, "library.import", json!({"data": json!({"name": "Bad", "texts": texts}).to_string()}));
    for (command, p, says) in [
        ("library.editText", json!({"library": "Copy"}), "missing `item`"),
        ("library.editText", json!({"library": "Copy", "item": "Missing"}), "no text item `Missing`"),
        ("library.editText", json!({"library": "Copy", "item": "Logo"}), "no text item `Logo`"),
        ("library.editGraphic", json!({"library": "Copy", "item": "Sale now"}), "no graphic `Sale now`"),
        ("library.editText", json!({"library": "Nowhere", "item": "Sale now"}), "Nowhere"),
        ("library.editText", json!({"library": "Bad", "item": "Art"}), "damaged"),
        ("library.editText", json!({"library": "Bad", "item": "Garbled"}), "damaged"),
        ("library.editText", json!({"library": "Bad", "item": "Other"}), "can't be read"),
    ] {
        let e = s.execute(command, &p).unwrap_err().to_string();
        assert!(e.contains(says), "{command} {p}: {e}");
        assert_eq!(s.documents().len(), 1, "{command} {p}");
    }
}

/// Other art, a second text and a text without characters are refused: the item stays as it was and
/// the document still has its change to save. A guide and empty type are left out, and the look that
/// the item does not keep is named.
#[test]
fn an_edited_text_item_holds_one_text() {
    let (mut s, _) = sale();
    let before = kept(&s);
    let id = opened(&mut s, "Sale now");
    let ellipse = json!({"x": 0, "y": 0, "width": 9, "height": 9});
    for (command, p, says) in [
        ("shape.ellipse", ellipse.clone(), "holds one text"),
        ("text.create", json!({"x": 10, "y": 50, "text": "Two"}), "holds one text"),
        ("text.editRange", json!({"id": id.0, "start": 0, "end": 8, "insert": ""}), "no characters"),
    ] {
        run(&mut s, command, p);
        let e = refused(&mut s);
        assert!(e.contains(says), "{command}: {e}");
        assert!(s.doc().unwrap().is_dirty(), "{command}");
        assert_eq!(kept(&s), before, "{command}");
        run(&mut s, "edit.undo", json!({}));
    }

    // A path and a compound path made into guides, and empty type with a look of its own.
    let guide = run(&mut s, "shape.ellipse", ellipse.clone())["id"].clone();
    run(&mut s, "select.set", json!({"ids": [guide]}));
    run(&mut s, "view.guides.make", json!({}));
    let a = run(&mut s, "shape.ellipse", ellipse)["id"].clone();
    let b = run(&mut s, "shape.rectangle", json!({"x": 5, "y": 5, "width": 9, "height": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    let compound = run(&mut s, "object.compoundPath.make", json!({}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [compound]}));
    run(&mut s, "view.guides.make", json!({}));
    let empty = text(&mut s, "Gone");
    retype(&mut s, empty, 0, 4, "");
    run(&mut s, "select.set", json!({"ids": [empty.0]}));
    run(&mut s, "transparency.set", json!({"opacity": 40}));
    retype(&mut s, id, 0, 4, "Deal");
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([]));

    let notes =
        ["the text item does not keep the transparency of its object, groups and layers", "the text item does not keep the variables and data sets"];
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "transparency.set", json!({"knockout": "on"}));
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!(notes[..1]));
    run(&mut s, "object.hide", json!({"ids": [id.0]}));
    let hidden = "the text, which is hidden or does not print in the document, shows and prints as a text item";
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([notes[0], hidden]));
    run(&mut s, "object.showAll", json!({}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "transparency.set", json!({"opacity": 40}));
    run(&mut s, "dataset.new", json!({"name": "A"}));
    retype(&mut s, id, 5, 8, "today");
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!(notes));
    s.set_active(0);
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now"})));
    assert_eq!((obj(&s, new).plain_text().as_str(), s.doc().unwrap().doc.node(new).unwrap().opacity), ("Deal today", 1.0));
}

/// Save names the note, the perspective plane, the text wrap and the slice options of the object, which the
/// item does not keep.
#[test]
fn an_edited_text_item_names_the_perspective_and_attributes_it_does_not_keep() {
    let warning = |lost: &str| json!([format!("the text item does not keep the {lost} of its object, groups and layers")]);
    let (mut s, _) = sale();
    let id = opened(&mut s, "Sale now");
    run(&mut s, "attributes.set", json!({"ids": [id.0], "note": "Ask first"}));
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], warning("attributes (such as a URL or note)"));

    let (mut s, _) = sale();
    let id = opened(&mut s, "Sale now");
    put_on_plane(&mut s, id);
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], warning("perspective"));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.textWrap.make", json!({"ids": [id.0]}));
    run(&mut s, "object.slice.make", json!({"ids": [id.0]}));
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], warning("perspective, text wrap and slice options"));
}

/// Save names the page transparency and the raster effects settings of the document, which the item
/// does not keep, each on its own.
#[test]
fn an_edited_text_item_names_the_document_settings_it_does_not_keep() {
    for (command, p, setting) in [
        ("transparency.togglePageIsolatedBlending", json!({"value": true}), "Page Isolated Blending and Page Knockout Group"),
        ("transparency.togglePageKnockoutGroup", json!({"value": true}), "Page Isolated Blending and Page Knockout Group"),
        ("document.rasterEffectsSettings", json!({"resolution": "high"}), "the Document Raster Effects Settings"),
    ] {
        let (mut s, _) = sale();
        let id = opened(&mut s, "Sale now");
        retype(&mut s, id, 0, 4, "Deal");
        assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([]), "{command}: not changed yet");
        run(&mut s, command, p);
        let warnings = run(&mut s, "document.save", json!({}))["warnings"].clone();
        assert_eq!(warnings, json!([format!("the text item does not keep {setting}")]), "{command}");
    }
}

/// Text threaded through several frames while it is edited is saved whole, in the first frame's shape.
#[test]
fn an_edited_text_item_saves_all_its_frames() {
    let mut s = session();
    let story = "The quick brown fox jumps over the lazy dog and keeps running far beyond the first frame. ".repeat(4);
    let (a, b) = threaded(&mut s, &story);
    run(&mut s, "library.create", json!({"name": "Copy"}));
    run(&mut s, "library.add", json!({"kind": "text", "ids": [a.0, b.0], "name": "Story"}));
    let id = opened(&mut s, "Story");
    let frame = frame_size(&obj(&s, id));
    let next = run(&mut s, "shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 200}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [id.0, next]}));
    run(&mut s, "text.thread.create", json!({}));
    assert_ne!(obj(&s, id).plain_text(), story, "the text runs on into the second frame");
    retype(&mut s, id, 0, 3, "One");
    run(&mut s, "document.save", json!({}));
    s.set_active(0);
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Story"})));
    let t = obj(&s, new);
    assert_eq!((t.plain_text(), frame_size(&t)), (story.replacen("The", "One", 1), frame));
}

/// Deleting an item leaves its open document as one that was never saved. Save there does not write
/// to a later item of the same name.
#[test]
fn an_edited_text_item_that_was_deleted_leaves_its_document_unsaved() {
    let (mut s, id) = sale();
    opened(&mut s, "Sale now");
    assert!(!s.doc().unwrap().is_dirty());
    run(&mut s, "library.removeItem", json!({"kind": "text", "item": "Sale now"}));
    assert!(s.doc().unwrap().is_dirty(), "the document holds the only copy of the text");
    s.set_active(0);
    run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0], "name": "Sale now"}));
    let new = kept(&s);
    s.set_active(1);
    run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Two"}));
    assert!(run(&mut s, "document.save", json!({}))["dataBase64"].is_string(), "saved as a document without a file");
    assert_eq!(kept(&s), new);
}

/// Save follows an item renamed while it is open, and leaves a new item with the old name alone.
#[test]
fn an_edited_text_item_is_saved_under_its_new_name() {
    let (mut s, first) = sale();
    let id = opened(&mut s, "Sale now");
    run(&mut s, "library.renameItem", json!({"kind": "text", "item": "Sale now", "name": "Offer"}));
    s.set_active(0);
    retype(&mut s, first, 0, 4, "Look");
    run(&mut s, "library.add", json!({"kind": "text", "ids": [first.0], "name": "Sale now"}));
    let new = kept(&s)[1].clone();
    assert_eq!(new.name, "Sale now");
    assert_eq!(run(&mut s, "library.editText", json!({"item": "Offer"}))["index"], 1, "still the open document");
    retype(&mut s, id, 0, 4, "Deal");
    let r = run(&mut s, "document.save", json!({}));
    assert_eq!((&r["item"], &r["name"]), (&json!("Offer"), &json!("Offer")));
    assert_eq!(kept(&s)[1], new);
    s.set_active(0);
    let placed = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Offer"})));
    assert_eq!(obj(&s, placed).plain_text(), "Deal now");
}

/// A text item that moves to another library while it is open is saved there, under the name it has
/// there. The other library's item of its old name stays.
#[test]
fn an_edited_text_item_is_saved_in_the_library_it_moved_to() {
    let (mut s, _) = sale();
    let from = s.libraries.current().unwrap().to_string();
    let to = run(&mut s, "library.create", json!({"name": "Other"}))["id"].as_str().unwrap().to_string();
    let other = text(&mut s, "Other sale");
    run(&mut s, "library.add", json!({"library": to, "kind": "text", "ids": [other.0], "name": "Sale now"}));
    run(&mut s, "library.editText", json!({"library": from, "item": "Sale now"}));
    let id = type_object(&s);
    let moved = run(&mut s, "library.moveItems", json!({"library": from, "items": [{"kind": "text", "item": "Sale now"}], "to": to}));
    assert_eq!(moved["items"][0]["item"], "Sale now 2");
    assert!(!s.doc().unwrap().is_dirty(), "the library still holds the text");
    retype(&mut s, id, 0, 4, "Deals");
    let r = run(&mut s, "document.save", json!({}));
    assert_eq!((r["library"].as_str(), &r["item"]), (Some(to.as_str()), &json!("Sale now 2")));
    s.set_active(0);
    for (item, want) in [("Sale now", "Other sale"), ("Sale now 2", "Deals now")] {
        let placed = placed(&run(&mut s, "library.use", json!({"library": to, "kind": "text", "item": item})));
        assert_eq!(obj(&s, placed).plain_text(), want);
    }
    assert_eq!(run(&mut s, "library.editText", json!({"library": to, "item": "Sale now 2"}))["index"], 1, "still the open document");
}

/// A failed `command.batch` that closed a text item's document and opened another item's puts the
/// first one back, and Save there writes to its own item.
#[test]
fn a_failed_batch_leaves_a_text_items_document_saving_to_it() {
    let (mut s, _) = sale();
    let second = text(&mut s, "Second");
    run(&mut s, "library.add", json!({"kind": "text", "ids": [second.0]}));
    let id = opened(&mut s, "Sale now");
    retype(&mut s, id, 0, 4, "Deal");
    let steps = json!([
        {"command": "file.close", "params": {}},
        {"command": "library.editText", "params": {"item": "Second"}},
        {"command": "library.removeItem", "params": {"kind": "text", "item": "Nothing"}},
    ]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert_eq!(s.documents().len(), 2);
    assert_eq!(obj(&s, id).plain_text(), "Deal now");
    let other = kept(&s)[1].clone();
    assert_eq!(run(&mut s, "document.save", json!({}))["item"], "Sale now");
    assert_eq!(kept(&s)[1], other);
}

/// A failed `command.batch` that closed the document of an item and moved an equal item of another
/// library onto it puts both documents back. Only the first saves to the item: the moved item's
/// document is one that was never saved.
#[test]
fn a_failed_batch_that_moved_an_item_onto_a_closed_one_leaves_one_document_saving_to_it() {
    let (mut s, _) = sale();
    let from = s.libraries.current().unwrap().to_string();
    let to = run(&mut s, "library.create", json!({"name": "Other"}))["id"].as_str().unwrap().to_string();
    let items = json!([{"kind": "text", "item": "Sale now"}]);
    run(&mut s, "library.copyItems", json!({"library": from, "items": items, "to": to}));
    run(&mut s, "library.editText", json!({"library": to, "item": "Sale now"}));
    let there = type_object(&s);
    run(&mut s, "library.editText", json!({"library": from, "item": "Sale now"}));
    let moved = type_object(&s);
    let steps = json!([
        {"command": "file.close", "params": {"index": 1}},
        {"command": "library.moveItems", "params": {"library": from, "items": items, "to": to}},
        {"command": "library.removeItem", "params": {"library": to, "kind": "text", "item": "Nothing"}},
    ]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert_eq!(s.documents().len(), 3);
    let texts = |s: &Session| s.libraries.all().iter().find(|(id, _)| *id == to).unwrap().1.texts.clone();

    s.set_active(1);
    assert!(!s.doc().unwrap().is_dirty());
    retype(&mut s, there, 0, 4, "Deal");
    let r = run(&mut s, "document.save", json!({}));
    assert_eq!((r["library"].as_str(), &r["item"]), (Some(to.as_str()), &json!("Sale now")));
    let saved = texts(&s);

    s.set_active(2);
    assert!(s.doc().unwrap().is_dirty(), "no item holds what the moved item's document has");
    retype(&mut s, moved, 0, 4, "Look");
    assert!(run(&mut s, "document.save", json!({}))["dataBase64"].is_string(), "saved as a document without a file");
    assert_eq!(texts(&s), saved, "the item keeps what its own document saved");
}

/// A document without unsaved changes, put back by a failed `command.batch` that saved other text to
/// its item and then renamed the item, counts as not saved: Save puts its text back under the new name.
#[test]
fn a_failed_batch_that_saved_and_renamed_a_text_item_leaves_its_document_not_saved() {
    let (mut s, _) = sale();
    let id = opened(&mut s, "Sale now");
    assert!(!s.doc().unwrap().is_dirty());
    let steps = json!([
        {"command": "text.editRange", "params": {"id": id.0, "start": 0, "end": 4, "insert": "Deal"}},
        {"command": "document.save", "params": {}},
        {"command": "library.renameItem", "params": {"kind": "text", "item": "Sale now", "name": "Offer"}},
        {"command": "library.removeItem", "params": {"kind": "text", "item": "Nothing"}},
    ]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert_eq!(obj(&s, id).plain_text(), "Sale now");
    assert!(s.doc().unwrap().is_dirty(), "the library holds the step's text");
    assert_eq!(run(&mut s, "document.save", json!({}))["item"], "Offer");
    s.set_active(0);
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Offer"})));
    assert_eq!(obj(&s, new).plain_text(), "Sale now");
}

/// Save does not write over an item that another program changed in the library's file, or bring back
/// one it deleted or renamed there. The library then has what its file has. The document stays open
/// with its change and can be saved to its own file, and the item opened again is the one in the
/// library's file, which Save writes to.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_text_item_changed_in_the_librarys_file_is_not_overwritten() {
    for how in ["edited", "deleted", "renamed"] {
        let dir = vectorcraft_testkit::TempDir::new("library-edit-text-elsewhere");
        let folder = dir.join("libraries");
        std::fs::create_dir(&folder).unwrap();
        let (mut s, file) = sale_on_disk(&folder);
        let id = opened(&mut s, "Sale now");
        retype(&mut s, id, 0, 4, "Deal");

        let mut other = session();
        other.libraries.set_dir(Some(folder.to_string_lossy().to_string()));
        match how {
            "edited" => {
                run(&mut other, "library.setCurrent", json!({"library": "Copy"}));
                let id = opened(&mut other, "Sale now");
                retype(&mut other, id, 0, 4, "Look");
                run(&mut other, "document.save", json!({}));
            }
            "deleted" => {
                run(&mut other, "library.removeItem", json!({"library": "Copy", "kind": "text", "item": "Sale now"}));
            }
            _ => {
                run(&mut other, "library.renameItem", json!({"library": "Copy", "kind": "text", "item": "Sale now", "name": "Offer"}));
            }
        }
        let written = std::fs::read(&file).unwrap();

        let e = refused(&mut s);
        assert!(e.contains("changed or deleted in the library's file"), "{how}: {e}");
        assert_eq!(std::fs::read(&file).unwrap(), written, "{how}");
        assert!(s.doc().unwrap().is_dirty(), "{how}");
        assert_eq!(obj(&s, id).plain_text(), "Deal now", "{how}");
        assert_eq!(kept(&s), kept(&other), "{how}: the library has what its file has");
        let own = dir.join("Deal.vectorcraft").to_string_lossy().to_string();
        assert_eq!(run(&mut s, "document.save", json!({"path": own}))["path"], own.as_str());
        if how == "edited" {
            let again = opened(&mut s, "Sale now");
            assert_eq!(obj(&s, again).plain_text(), "Look now");
            retype(&mut s, again, 0, 4, "Deal");
            assert_eq!(run(&mut s, "document.save", json!({}))["kind"], "text");
        }
    }
}

/// When another program changed the item, the error of Save adds that other items open for editing
/// were changed too only when a document is open for one: not for the item itself opened a second
/// time, and not for an item whose document was closed or has a file of its own.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_names_other_changed_items_only_while_they_are_open() {
    for (how, named) in [("reopened", false), ("closed", false), ("saved to a file", false), ("open", true)] {
        let dir = vectorcraft_testkit::TempDir::new("library-edit-text-others");
        let folder = dir.join("libraries");
        std::fs::create_dir(&folder).unwrap();
        let (mut s, _) = sale_on_disk(&folder);
        let second = text(&mut s, "Second");
        run(&mut s, "library.add", json!({"kind": "text", "ids": [second.0]}));
        opened(&mut s, if how == "reopened" { "Sale now" } else { "Second" });
        match how {
            "open" => {}
            "saved to a file" => {
                let own = dir.join("Second.vectorcraft").to_string_lossy().to_string();
                run(&mut s, "document.save", json!({"path": own}));
            }
            _ => {
                run(&mut s, "file.close", json!({}));
            }
        }
        let id = opened(&mut s, "Sale now");
        retype(&mut s, id, 0, 4, "Deal");

        let mut other = session();
        other.libraries.set_dir(Some(folder.to_string_lossy().to_string()));
        run(&mut other, "library.setCurrent", json!({"library": "Copy"}));
        for item in ["Sale now", "Second"] {
            let id = opened(&mut other, item);
            retype(&mut other, id, 0, 4, "Look");
            run(&mut other, "document.save", json!({}));
        }

        let e = refused(&mut s);
        assert!(e.contains("changed or deleted in the library's file"), "{how}: {e}");
        assert_eq!(e.contains("Other items open for editing"), named, "{how}: {e}");
        if how == "open" {
            s.set_active(1);
            assert_eq!(s.doc().unwrap().title(), "Second");
            assert!(s.doc().unwrap().is_dirty(), "its document holds the only copy of the old text");
        }
    }
}

/// A save refused in a `command.batch` also names the changed item whose document an earlier step
/// closed or saved to a file: the failed batch brings that document back, and it saves to no item. One
/// that had a file of its own before the batch does not count.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_refused_in_a_batch_names_the_item_of_a_document_that_comes_back() {
    for (how, named) in [("closed", true), ("saved to a file", true), ("closed with a file", false)] {
        let dir = vectorcraft_testkit::TempDir::new("library-edit-text-batch");
        let folder = dir.join("libraries");
        std::fs::create_dir(&folder).unwrap();
        let (mut s, _) = sale_on_disk(&folder);
        let second = text(&mut s, "Second");
        run(&mut s, "library.add", json!({"kind": "text", "ids": [second.0]}));
        let id = opened(&mut s, "Sale now");
        retype(&mut s, id, 0, 4, "Deal");
        opened(&mut s, "Second");

        let mut other = session();
        other.libraries.set_dir(Some(folder.to_string_lossy().to_string()));
        run(&mut other, "library.setCurrent", json!({"library": "Copy"}));
        for item in ["Sale now", "Second"] {
            let id = opened(&mut other, item);
            retype(&mut other, id, 0, 4, "Look");
            run(&mut other, "document.save", json!({}));
        }

        let own = dir.join("Second.vectorcraft").to_string_lossy().to_string();
        if how == "closed with a file" {
            run(&mut s, "document.save", json!({"path": own}));
        }
        let save = json!({"command": "document.save", "params": {"path": own}});
        let first = if how == "saved to a file" { save } else { json!({"command": "file.close"}) };
        let steps = json!([
            first,
            {"command": "library.editText", "params": {"item": "Sale now"}},
            {"command": "document.save"},
        ]);
        let e = s.execute("command.batch", &json!({"commands": steps})).unwrap_err().to_string();
        assert!(e.contains("changed or deleted in the library's file"), "{how}: {e}");
        assert_eq!(e.contains("Other items open for editing"), named, "{how}: {e}");
        assert_eq!(s.documents().len(), 3, "{how}");
        s.set_active(2);
        assert_eq!(s.doc().unwrap().is_dirty(), named, "{how}: without a file, its document holds the only copy of the old text");
        let saved = run(&mut s, "document.save", json!({}));
        assert_eq!((saved["dataBase64"].is_string(), saved["path"] == own.as_str()), (named, !named), "{how}: it saves to no item");
    }
}

/// A graphic that another program changed or renamed in the library's file is not overwritten either.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_graphic_changed_in_the_librarys_file_is_not_overwritten() {
    for how in ["edited", "renamed"] {
        let dir = vectorcraft_testkit::TempDir::new("library-edit-graphic-elsewhere");
        let folder = dir.to_string_lossy().to_string();
        let mut s = session();
        s.libraries.set_dir(Some(folder.clone()));
        run(&mut s, "library.create", json!({"name": "Brand"}));
        let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
        run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id], "name": "Logo"}));
        let before = s.libraries.all()[0].1.graphics[0].clone();
        let mut other = session();
        other.libraries.set_dir(Some(folder));
        run(&mut s, "library.editGraphic", json!({"library": "Brand", "item": "Logo"}));
        run(&mut s, "shape.rectangle", json!({"x": 80, "y": 0, "width": 20, "height": 20}));
        if how == "edited" {
            run(&mut other, "library.editGraphic", json!({"library": "Brand", "item": "Logo"}));
            run(&mut other, "shape.rectangle", json!({"x": 180, "y": 0, "width": 20, "height": 20}));
            run(&mut other, "document.save", json!({}));
        } else {
            run(&mut other, "library.renameItem", json!({"library": "Brand", "kind": "graphic", "item": "Logo", "name": "Mark"}));
        }
        let theirs = other.libraries.all()[0].1.graphics[0].clone();
        assert_ne!(theirs, before, "{how}");

        let e = refused(&mut s);
        assert!(e.contains("changed or deleted in the library's file"), "{how}: {e}");
        assert!(s.doc().unwrap().is_dirty(), "{how}");
        assert_eq!(s.libraries.all()[0].1.graphics[0], theirs, "{how}: the library has what its file has");
        // Another session reads the other program's graphic from the file.
        let mut third = session();
        third.libraries.set_dir(other.libraries.dir().map(str::to_string));
        assert_eq!(third.libraries.all()[0].1.graphics[0], theirs, "{how}: the file is not written");
    }
}

/// When a save is refused, another open graphic that the other program only renamed keeps its
/// document, which saves to it under its new name.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_refused_save_keeps_the_document_of_a_graphic_that_was_only_renamed() {
    let dir = vectorcraft_testkit::TempDir::new("library-edit-graphic-renamed");
    let folder = dir.to_string_lossy().to_string();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    for (name, x) in [("Logo", 0), ("Badge", 50)] {
        let id = run(&mut s, "shape.rectangle", json!({"x": x, "y": 0, "width": 20 + x, "height": 20}))["id"].clone();
        run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id], "name": name}));
    }
    let mut other = session();
    other.libraries.set_dir(Some(folder));
    for item in ["Badge", "Logo"] {
        run(&mut s, "library.editGraphic", json!({"library": "Brand", "item": item}));
        run(&mut s, "shape.rectangle", json!({"x": 180, "y": 0, "width": 20, "height": 20}));
    }
    run(&mut other, "library.removeItem", json!({"library": "Brand", "kind": "graphic", "item": "Logo"}));
    run(&mut other, "library.renameItem", json!({"library": "Brand", "kind": "graphic", "item": "Badge", "name": "Mark"}));

    let e = refused(&mut s);
    assert!(!e.contains("Other items open for editing"), "{e}");
    s.set_active(1);
    assert_eq!(s.doc().unwrap().title(), "Badge");
    let saved = run(&mut s, "document.save", json!({}));
    assert_eq!((&saved["kind"], &saved["name"]), (&json!("graphic"), &json!("Mark")));
    assert_eq!(s.libraries.all()[0].1.graphics.len(), 1, "the deleted graphic does not come back");
}
