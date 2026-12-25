//! Text items of the Libraries panel: type kept with its styles and placed in another document with
//! them, without them, or into the type being edited.

use serde_json::{Value, json};
use vectorcraft_doc::{CharStyle, NodeId, NodeKind, ParaStyle, TextKind, TextObject};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn text(s: &mut Session, t: &str) -> NodeId {
    NodeId(run(s, "text.create", json!({"x": 100, "y": 100, "text": t, "size": 20}))["id"].as_u64().unwrap())
}

fn obj(s: &Session, id: NodeId) -> TextObject {
    let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(id).map(|n| &n.kind) else { panic!("not text") };
    (**t).clone()
}

/// The one object `r`, the answer to `library.use`, names.
fn placed(r: &Value) -> NodeId {
    assert_eq!((&r["kind"], r["ids"].as_array().map(Vec::len)), (&json!("text"), Some(1)), "{r}");
    NodeId(r["ids"][0].as_u64().unwrap())
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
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

/// A session with library `Copy` holding the text item `Sale now`: the 20 pt type "Sale now", its
/// "now" in character style `Loud` (30 pt), in the centered paragraph style `Head`. Returns the type too.
fn sale() -> (Session, NodeId) {
    let mut s = session();
    let id = text(&mut s, "Sale now");
    run(&mut s, "charStyle.new", json!({"name": "Loud", "attrs": {"size": 30.0}}));
    run(&mut s, "paraStyle.new", json!({"name": "Head", "attrs": {"justify": "Center", "space_after": 8.0}}));
    run(&mut s, "charStyle.apply", json!({"name": "Loud", "id": id.0, "start": 5, "end": 8}));
    run(&mut s, "paraStyle.apply", json!({"name": "Head", "id": id.0}));
    run(&mut s, "library.create", json!({"name": "Copy"}));
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0]}));
    assert_eq!((&r["name"], &r["existing"], &r["kind"]), (&json!("Sale now"), &json!(false), &json!("text")));
    (s, id)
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
    let before = steps(&s);
    let r = run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "center": [150, 120]}));
    assert_eq!(steps(&s), before + 1, "one undo step");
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
    let before = steps(&s);
    let r = run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now", "place": "inline"}));
    assert_eq!(r, json!({"kind": "text", "id": id.0, "caret": 12}));
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), "Buy Sale now today");
    assert_eq!(look(&t), [("Buy Sale ".into(), 20.0, None), ("now".into(), 30.0, Some("Loud")), (" today".into(), 20.0, None)]);
    let o = s.tool_options();
    assert_eq!((&o["editing"], &o["start"], &o["end"]), (&json!(id.0), &json!(12), &json!(12)));
    assert_eq!(steps(&s), before + 1, "one undo step");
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
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "transparency.set", json!({"opacity": 40}));
    let r = run(&mut s, "library.add", json!({"kind": "text", "ids": [id.0], "name": "Faded"}));
    assert_eq!(r["existing"], true, "the same text");
    assert!(r["warning"].as_str().unwrap().contains("Add it as a graphic"), "{r}");
    assert!(run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id.0]})).get("warning").is_none());
    let new = placed(&run(&mut s, "library.use", json!({"kind": "text", "item": "Sale now"})));
    assert_eq!(s.doc().unwrap().doc.node(new).unwrap().opacity, 1.0);
}

/// What has no text to add, and what can't be placed, is refused without an undo step or an item.
#[test]
fn text_items_that_cannot_be_added_or_placed_are_refused() {
    let (mut s, id) = sale();
    let other = text(&mut s, "Other");
    let r = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "select.none", json!({}));
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let before = steps(&s);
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
    assert_eq!(steps(&s), before);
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
    let before = steps(&s);
    for item in ["Text", "A", "A 2"] {
        assert!(s.execute("library.use", &json!({"kind": "text", "item": item})).is_err(), "{item}");
    }
    assert_eq!(steps(&s), before);
}
