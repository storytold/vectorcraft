//! Artwork Cleanup's text tools: pieces stay where their glyphs were drawn and keep their styles,
//! each command is one undo step and refuses cleanly when there is nothing to do.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{Justify, NodeId, NodeKind, TextKind, TextObject};

use crate::{EngineError, Session};

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn text(s: &mut Session, p: Value) -> NodeId {
    NodeId(s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap())
}

fn obj(s: &Session, id: NodeId) -> TextObject {
    match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.select(|_, sel| sel.set(ids.iter().copied())).unwrap();
}

fn ids(v: &Value) -> Vec<NodeId> {
    v["ids"].as_array().unwrap().iter().map(|i| NodeId(i.as_u64().unwrap())).collect()
}

/// Each drawn character of `ids` (spaces left out) with where its glyph starts on the page, in
/// the order of the objects and their text.
fn glyphs(s: &Session, ids: &[NodeId]) -> Vec<(char, Point)> {
    let mut out = vec![];
    for id in ids {
        let t = obj(s, *id);
        let text = t.plain_text();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        let mut gs: Vec<_> = lay.glyphs.iter().filter(|g| g.len > 0).collect();
        gs.sort_by_key(|g| g.byte);
        gs.dedup_by_key(|g| g.byte);
        for g in gs {
            let c = text[g.byte..].chars().next().unwrap();
            if !c.is_whitespace() {
                out.push((c, t.xf * g.origin));
            }
        }
    }
    out
}

fn assert_same_places(was: &[(char, Point)], now: &[(char, Point)]) {
    assert_eq!(was.iter().map(|g| g.0).collect::<String>(), now.iter().map(|g| g.0).collect::<String>());
    for (a, b) in was.iter().zip(now) {
        assert!((a.1 - b.1).hypot() < 0.02, "{:?} moved to {:?}", a, b);
    }
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn doc_json(s: &Session) -> String {
    serde_json::to_string(&s.doc().unwrap().doc.layers).unwrap()
}

fn other(r: Result<Value, EngineError>) -> String {
    match r {
        Err(EngineError::Other(m)) => m,
        r => panic!("expected a refusal, got {r:?}"),
    }
}

#[test]
fn break_into_words_keeps_places_styles_and_is_one_step() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 100, "text": "Hello big World", "size": 24}));
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 6, "end": 9, "size": 36, "tracking": 50})).unwrap();
    let rotated = text(&mut s, json!({"x": 300, "y": 200, "text": "Turned words", "size": 18, "rotation": 30}));
    let was = glyphs(&s, &[id, rotated]);
    let before = doc_json(&s);
    let steps = undo_steps(&s);
    select(&mut s, &[id, rotated]);
    let r = s.execute("addon.cleanup.breakText", &json!({"by": "words"})).unwrap();
    let pieces = ids(&r);
    assert_eq!(pieces.len(), 5);
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(s.doc().unwrap().selection.objects.len(), 5, "the pieces are selected");
    let texts: Vec<String> = pieces.iter().map(|p| obj(&s, *p).plain_text()).collect();
    assert_eq!(texts, ["Hello", "big", "World", "Turned", "words"]);
    assert_same_places(&was, &glyphs(&s, &pieces));
    let big = obj(&s, pieces[1]);
    assert!(matches!(big.kind, TextKind::Point));
    assert_eq!((big.runs[0].style.size, big.runs[0].style.tracking), (36.0, 50.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc_json(&s), before);
}

#[test]
fn break_area_type_into_lines_paragraphs_and_glyphs() {
    for (by, count) in [("lines", None), ("paragraphs", Some(2)), ("glyphs", None)] {
        let mut s = session();
        let id = text(
            &mut s,
            json!({"x": 40, "y": 40, "text": "A paragraph long enough to wrap in its frame\nSecond one", "size": 14, "area": {"width": 140, "height": 200}}),
        );
        let t = obj(&s, id);
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        assert!(lay.lines.len() >= 3, "the first paragraph wraps");
        let was = glyphs(&s, &[id]);
        select(&mut s, &[id]);
        let r = s.execute("addon.cleanup.breakText", &json!({"by": by})).unwrap();
        let pieces = ids(&r);
        let want = count.unwrap_or(if by == "lines" { lay.lines.len() } else { was.len() });
        assert_eq!(pieces.len(), want, "{by}");
        assert_same_places(&was, &glyphs(&s, &pieces));
        if by == "paragraphs" {
            // The wrapped lines end in line breaks.
            assert!(obj(&s, pieces[0]).plain_text().contains('\u{2028}'));
        }
    }
}

/// Tracked area type broken into lines or paragraphs stays where it was, however it is aligned:
/// a wrap after a hyphen or at a space becomes a line break or a paragraph's end, and the line
/// leaves the tracking after its last character out of its width there as it did at the wrap.
/// (Words chosen without a kerning pair across the wrap, which the pieces don't keep.)
#[test]
fn break_tracked_area_type_keeps_its_aligned_lines_in_place() {
    for justify in ["center", "right"] {
        for text_of in ["Mode-Mode-Mode", "Wave Wave Wave"] {
            for by in ["paragraphs", "lines"] {
                let mut s = session();
                let id = text(&mut s, json!({"x": 40, "y": 40, "text": text_of, "size": 20, "area": {"width": 90, "height": 200}}));
                s.execute("text.setRangeStyle", &json!({"id": id.0, "tracking": 200})).unwrap();
                s.execute("text.setStyle", &json!({"ids": [id.0], "justify": justify})).unwrap();
                let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
                assert!(lay.lines.len() > 1, "{text_of}: it wraps");
                let was = glyphs(&s, &[id]);
                select(&mut s, &[id]);
                let pieces = ids(&s.execute("addon.cleanup.breakText", &json!({"by": by})).unwrap());
                assert_same_places(&was, &glyphs(&s, &pieces));
            }
        }
    }
}

#[test]
fn break_text_refuses_what_it_cannot_break() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    assert!(other(s.execute("addon.cleanup.breakText", &json!({}))).contains("point or area type"));
    let r = s.execute("addon.cleanup.breakText", &json!({"by": "sentences"}));
    assert!(matches!(r, Err(EngineError::BadParams { .. })), "{r:?}");
}

/// Two area frames threaded together, with `story` flowing through them → (first, second).
fn threaded(s: &mut Session, story: &str) -> (NodeId, NodeId) {
    let a = text(s, json!({"x": 10, "y": 300, "text": story, "size": 12, "area": {"width": 150, "height": 60}}));
    let b = NodeId(s.execute("shape.rectangle", &json!({"x": 200, "y": 300, "width": 150, "height": 60})).unwrap()["id"].as_u64().unwrap());
    select(s, &[a, b]);
    s.execute("text.thread.create", &json!({})).unwrap();
    (a, b)
}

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

#[test]
fn split_text_refuses_a_threaded_frame() {
    let mut s = session();
    let (a, _) = threaded(&mut s, "Threaded story text");
    select(&mut s, &[a]);
    edit_text(&mut s, a, 9, 9);
    let before = doc_json(&s);
    assert!(other(s.execute("addon.cleanup.splitText", &json!({}))).contains("point or area type"));
    assert_eq!(doc_json(&s), before);
}

#[test]
fn combine_puts_glyph_pieces_back_together_where_they_were() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 50, "y": 120, "text": "Water Lily", "size": 30}));
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 6, "end": 10, "fill": "#ff0000"})).unwrap();
    let was = glyphs(&s, &[id]);
    select(&mut s, &[id]);
    let pieces = ids(&s.execute("addon.cleanup.breakText", &json!({"by": "glyphs"})).unwrap());
    assert_eq!(pieces.len(), 9);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.combineText", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    let made = ids(&r);
    assert_eq!((made.len(), r["combined"].as_u64()), (1, Some(8)));
    let t = obj(&s, made[0]);
    assert_eq!(t.plain_text(), "Water Lily", "a space goes back between the words");
    assert_same_places(&was, &glyphs(&s, &made));
    let red = t.runs.iter().find(|r| r.text.contains('L')).unwrap();
    assert_ne!(red.style.fill, t.runs[0].style.fill, "styles stay");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(pieces[1]).is_some(), "undo brings the pieces back");
}

#[test]
fn point_text_cleanup_reports_contour_scale_refusals() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let contour = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Contour,
        vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)],
    ))));
    for command in ["addon.cleanup.combineText", "addon.cleanup.joinText"] {
        let mut s = session();
        let a = text(&mut s, json!({"x": 50, "y": 120, "text": "Water", "size": 30}));
        let b = text(&mut s, json!({"x": 145, "y": 120, "text": "Lily", "size": 30}));
        let refused = text(&mut s, json!({"x": 20, "y": 60, "text": "Contour", "size": 30}));
        s.edit("Set character contour", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(refused).unwrap().kind else { panic!("expected text") };
            t.runs[0].style.fill = contour.clone();
            Ok(())
        })
        .unwrap();
        s.execute("object.scale", &json!({"ids": [refused.0], "sx": 200, "sy": 300})).unwrap();
        let before = obj(&s, refused);
        assert!(other(s.execute(command, &json!({"ids": [a.0, refused.0]}))).contains("character contour"));
        assert_eq!(obj(&s, refused), before);

        select(&mut s, &[a, b, refused]);
        let reply = s.execute(command, &json!({})).unwrap();
        assert!(reply["warning"].as_str().unwrap().contains("character contour"));
        assert_eq!(reply["skipped"][0]["id"], refused.0);
        assert!(reply["skipped"][0]["reason"].as_str().unwrap().contains("character contour"));
        assert_eq!(obj(&s, a).plain_text(), "Water Lily");
        assert!(s.doc().unwrap().doc.node(b).is_none());
        assert_eq!(obj(&s, refused), before);
    }
}

#[test]
fn combine_joins_only_pieces_on_one_line_turned_alike() {
    let mut s = session();
    let a = text(&mut s, json!({"x": 50, "y": 100, "text": "Left", "size": 20}));
    let b = text(&mut s, json!({"x": 110, "y": 100, "text": "Right", "size": 20}));
    let c = text(&mut s, json!({"x": 50, "y": 200, "text": "Below", "size": 20}));
    let d = text(&mut s, json!({"x": 300, "y": 100, "text": "Turned", "size": 20, "rotation": 45}));
    let was = glyphs(&s, &[a, b]);
    select(&mut s, &[a, b, c, d]);
    let r = s.execute("addon.cleanup.combineText", &json!({})).unwrap();
    assert_eq!(ids(&r), [a]);
    assert_eq!(obj(&s, a).plain_text(), "Left Right");
    assert_same_places(&was, &glyphs(&s, &[a]));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(b).is_none() && doc.node(c).is_some() && doc.node(d).is_some());
    select(&mut s, &[c, d]);
    assert!(other(s.execute("addon.cleanup.combineText", &json!({}))).contains("combine"));
}

/// Pieces in horizontally scaled type: the tracking that puts each back where it was is measured in
/// the em as the Horizontal Scale draws it (`vectorcraft_text::spacing_scale`), as layout spaces it.
#[test]
fn combine_puts_horizontally_scaled_pieces_back_where_they_were() {
    let mut s = session();
    let a = text(&mut s, json!({"x": 50, "y": 100, "text": "Left", "size": 20}));
    let b = text(&mut s, json!({"x": 160, "y": 100, "text": "Right", "size": 20}));
    for id in [a, b] {
        s.execute("text.setRangeStyle", &json!({"id": id.0, "hScale": 200})).unwrap();
    }
    let was = glyphs(&s, &[a, b]);
    select(&mut s, &[a, b]);
    let r = s.execute("addon.cleanup.combineText", &json!({})).unwrap();
    assert_eq!(ids(&r), [a]);
    assert_eq!(obj(&s, a).plain_text(), "Left Right");
    assert_same_places(&was, &glyphs(&s, &[a]));
}

/// Join Point Text makes one object of stacked one-line pieces: lines top to bottom as paragraphs,
/// pieces on a line left to right, each line's baseline where it was (its leading is the distance
/// from the line above), in one undo step. A piece turned unlike the top-left one stays.
#[test]
fn join_stacks_lines_into_one_object_with_their_spacing() {
    let mut s = session();
    let a = text(&mut s, json!({"x": 50, "y": 100, "text": "First", "size": 20}));
    let b = text(&mut s, json!({"x": 120, "y": 101, "text": "line", "size": 20}));
    let c = text(&mut s, json!({"x": 50, "y": 130, "text": "Second", "size": 20}));
    let d = text(&mut s, json!({"x": 50, "y": 166, "text": "Third", "size": 20}));
    let turned = text(&mut s, json!({"x": 300, "y": 300, "text": "Turned", "size": 20, "rotation": 45}));
    let was = glyphs(&s, &[a, c, d]);
    select(&mut s, &[d, b, turned, c, a]);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.joinText", &json!({})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!((r["id"].as_u64(), r["joined"].as_u64(), r["lines"].as_u64()), (Some(a.0), Some(4), Some(3)));
    let t = obj(&s, a);
    assert_eq!(t.plain_text(), "First line\nSecond\nThird");
    assert_eq!(t.runs.iter().filter(|r| r.text.contains("Third")).map(|r| r.style.leading).collect::<Vec<_>>(), [Some(36.0)]);
    // Each line's first glyph is where it was.
    let now = glyphs(&s, &[a]);
    for ch in ['F', 'S', 'T'] {
        let (p, q) = (was.iter().find(|g| g.0 == ch).unwrap().1, now.iter().find(|g| g.0 == ch).unwrap().1);
        assert!((p - q).hypot() < 0.05, "{ch}: {p:?} moved to {q:?}");
    }
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(b).is_none() && doc.node(c).is_none() && doc.node(d).is_none() && doc.node(turned).is_some());
    select(&mut s, &[turned]);
    assert!(other(s.execute("addon.cleanup.joinText", &json!({}))).contains("join"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(c).is_some(), "undo brings the pieces back");
}

#[test]
fn remove_line_and_paragraph_breaks() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 60, "text": "one\u{2028}two \u{2028}three\nfour\n\nfive", "size": 12}));
    select(&mut s, &[id]);
    let before = doc_json(&s);
    let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": "line"})).unwrap();
    assert_eq!(r["removed"], 2);
    assert_eq!(obj(&s, id).plain_text(), "one two three\nfour\n\nfive");
    let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph"})).unwrap();
    assert_eq!(r["removed"], 3);
    let t = obj(&s, id);
    assert_eq!((t.plain_text().as_str(), t.paragraph_count()), ("one two three four five", 1));
    assert_eq!(other(s.execute("addon.cleanup.removeBreaks", &json!({"kind": "line"}))), "No line breaks to remove");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc_json(&s), before);
    assert!(matches!(s.execute("addon.cleanup.removeBreaks", &json!({})), Err(EngineError::BadParams { .. })));
}

/// The Type tool editing `id` with bytes `anchor..caret` selected.
fn edit_text(s: &mut Session, id: NodeId, anchor: usize, caret: usize) {
    s.select_tool("type", Default::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": anchor, "caret": caret}));
}

#[test]
fn remove_breaks_in_the_characters_a_type_tool_selected() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 60, "text": "a\nb\nc", "size": 12}));
    select(&mut s, &[id]);
    edit_text(&mut s, id, 0, 2);
    s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph"})).unwrap();
    assert_eq!(obj(&s, id).plain_text(), "a b\nc");
}

/// With `ids` left out, the characters the Type tool selected lose their breaks, and the rest of
/// the text keeps them. `ids: null` is refused and changes nothing.
#[test]
fn remove_breaks_with_ids_left_out_in_the_characters_a_type_tool_selected() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 60, "text": "a\nb\nc", "size": 12}));
    select(&mut s, &[id]);
    edit_text(&mut s, id, 0, 2);
    assert!(s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph", "ids": null})).is_err());
    assert_eq!(obj(&s, id).plain_text(), "a\nb\nc");
    s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph"})).unwrap();
    assert_eq!(obj(&s, id).plain_text(), "a b\nc");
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

/// Lock `id` (`locked`), else hide it, as an undo step of its own.
fn lock_or_hide(s: &mut Session, id: NodeId, locked: bool) {
    s.edit("Lock or Hide", |d, _| {
        let n = d.node_mut(id).unwrap();
        if locked {
            n.locked = true;
        } else {
            n.visible = false;
        }
        Ok(())
    })
    .unwrap();
}

/// Remove Breaks takes the locked and hidden type that `ids` names, and the locked member of a
/// group it names, as one undo step; from the selection it takes only type that can be edited, and
/// nothing changed makes no undo step.
#[test]
fn remove_breaks_named_locked_and_hidden_type() {
    let mut s = session();
    let locked = text(&mut s, json!({"x": 40, "y": 60, "text": "a\nb", "size": 12}));
    let hidden = text(&mut s, json!({"x": 40, "y": 120, "text": "c\nd", "size": 12}));
    let grouped = text(&mut s, json!({"x": 40, "y": 180, "text": "e\nf", "size": 12}));
    let free = text(&mut s, json!({"x": 40, "y": 240, "text": "g\nh", "size": 12}));
    select(&mut s, &[grouped, free]);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    lock_or_hide(&mut s, locked, true);
    lock_or_hide(&mut s, hidden, false);
    lock_or_hide(&mut s, grouped, true);
    select(&mut s, &[locked, hidden]);
    let steps = undo_steps(&s);
    assert_eq!(other(s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph"}))), "No paragraph breaks to remove");
    assert_eq!(undo_steps(&s), steps, "the selected locked and hidden type stays as it is");
    let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph", "ids": [locked.0, hidden.0, group.0]})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(r["removed"], 4);
    for (id, now) in [(locked, "a b"), (hidden, "c d"), (grouped, "e f"), (free, "g h")] {
        assert_eq!(obj(&s, id).plain_text(), now);
    }
    assert_eq!(other(s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph", "ids": [locked.0]}))), "No paragraph breaks to remove");
    assert_eq!(undo_steps(&s), steps + 1, "nothing changed, no undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(obj(&s, locked).plain_text(), "a\nb");
}

/// A threaded story whose frames `ids` all names is read as one text even when a frame is locked.
#[test]
fn remove_breaks_named_story_with_a_locked_frame() {
    let mut s = session();
    let (a, b) = threaded(&mut s, "one\ntwo");
    lock_or_hide(&mut s, a, true);
    let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph", "ids": [a.0, b.0]})).unwrap();
    assert_eq!(r["removed"], 1);
    assert_eq!(obj(&s, a).plain_text(), "one two");
}

/// Type on a locked artboard stays as it is even when `ids` names it, with no undo step.
#[test]
fn remove_breaks_named_type_on_a_locked_artboard() {
    let mut s = session();
    let on_board = text(&mut s, json!({"x": 40, "y": 60, "text": "a\nb", "size": 12}));
    s.edit("Lock Artboard", |d, _| {
        d.artboards[0].locked = true;
        Ok(())
    })
    .unwrap();
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.removeBreaks", &json!({"kind": "paragraph", "ids": [on_board.0]}));
    assert_eq!(other(r), "No paragraph breaks to remove");
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(obj(&s, on_board).plain_text(), "a\nb");
}

/// Break Text, Combine and Join Point Text, Set Alignment, Keep Position and Reset Text Transform
/// act on the locked and hidden type that `ids` names (type in a locked layer included), each as
/// one undo step, and leave it as it is when it is only selected.
#[test]
fn named_locked_and_hidden_type() {
    let mut s = session();
    let words = text(&mut s, json!({"x": 40, "y": 100, "text": "Two words", "size": 14}));
    lock_or_hide(&mut s, words, true);
    select(&mut s, &[words]);
    assert!(s.execute("addon.cleanup.breakText", &json!({"by": "words"})).is_err());
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.breakText", &json!({"by": "words", "ids": [words.0]})).unwrap();
    assert_eq!((ids(&r).len(), undo_steps(&s)), (2, steps + 1));
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the locked pieces stay unselected");

    let mut s = session();
    let a = text(&mut s, json!({"x": 50, "y": 100, "text": "Left", "size": 20}));
    let b = text(&mut s, json!({"x": 110, "y": 100, "text": "Right", "size": 20}));
    lock_or_hide(&mut s, a, false);
    lock_or_hide(&mut s, b, false);
    select(&mut s, &[a, b]);
    assert!(s.execute("addon.cleanup.combineText", &json!({})).is_err());
    let r = s.execute("addon.cleanup.combineText", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(ids(&r), [a]);
    assert_eq!(obj(&s, a).plain_text(), "Left Right");
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the hidden object stays unselected");

    let mut s = session();
    let first = text(&mut s, json!({"x": 50, "y": 100, "text": "First", "size": 20}));
    let second = text(&mut s, json!({"x": 50, "y": 130, "text": "Second", "size": 20}));
    let layer = s.doc().unwrap().doc.layers[0].id;
    lock_or_hide(&mut s, layer, true);
    select(&mut s, &[first, second]);
    assert!(s.execute("addon.cleanup.joinText", &json!({})).is_err());
    let r = s.execute("addon.cleanup.joinText", &json!({"ids": [first.0, second.0]})).unwrap();
    assert_eq!(r["id"].as_u64(), Some(first.0));
    assert_eq!(obj(&s, first).plain_text(), "First\nSecond");
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the object in the locked layer stays unselected");

    let mut s = session();
    let lines = text(&mut s, json!({"x": 50, "y": 100, "text": "a\nlonger line", "size": 20}));
    lock_or_hide(&mut s, lines, false);
    select(&mut s, &[lines]);
    assert!(s.execute("addon.cleanup.alignInPlace", &json!({"align": "center"})).is_err());
    s.execute("addon.cleanup.alignInPlace", &json!({"align": "center", "ids": [lines.0]})).unwrap();
    assert!(obj(&s, lines).para_styles().all(|p| p.justify == Justify::Center));

    let mut s = session();
    let turned = text(&mut s, json!({"x": 300, "y": 200, "text": "Turned", "size": 18, "rotation": 30}));
    lock_or_hide(&mut s, turned, true);
    select(&mut s, &[turned]);
    assert!(s.execute("addon.cleanup.resetTextTransform", &json!({})).is_err());
    let steps = undo_steps(&s);
    s.execute("addon.cleanup.resetTextTransform", &json!({"ids": [turned.0]})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    let [_, b, c, _, _, _] = obj(&s, turned).xf.as_coeffs();
    assert!(b.abs() < 1e-9 && c.abs() < 1e-9, "the rotation is gone");
}

/// Combine Point Text joins named pieces only with pieces as visible and as locked, a group's lock
/// included: a visible piece and a hidden one beside it, or a free piece and one in a locked group,
/// stay as they are, with no undo step.
#[test]
fn combine_keeps_hidden_and_locked_pieces_apart() {
    let mut s = session();
    let a = text(&mut s, json!({"x": 50, "y": 100, "text": "Left", "size": 20}));
    let b = text(&mut s, json!({"x": 110, "y": 100, "text": "Right", "size": 20}));
    lock_or_hide(&mut s, b, false);
    let steps = undo_steps(&s);
    assert!(s.execute("addon.cleanup.combineText", &json!({"ids": [a.0, b.0]})).is_err());
    assert_eq!(undo_steps(&s), steps);
    assert_eq!((obj(&s, a).plain_text(), obj(&s, b).plain_text()), ("Left".into(), "Right".into()));
    let d = &s.doc().unwrap().doc;
    assert!(d.is_visible(a) && !d.is_visible(b), "the visible text stays shown and the hidden text stays hidden");

    let mut s = session();
    let a = text(&mut s, json!({"x": 50, "y": 100, "text": "Left", "size": 20}));
    let b = text(&mut s, json!({"x": 110, "y": 100, "text": "Right", "size": 20}));
    select(&mut s, &[b]);
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    lock_or_hide(&mut s, group, true);
    let steps = undo_steps(&s);
    assert!(s.execute("addon.cleanup.combineText", &json!({"ids": [a.0, group.0]})).is_err());
    assert_eq!(undo_steps(&s), steps);
    assert_eq!((obj(&s, a).plain_text(), obj(&s, b).plain_text()), ("Left".into(), "Right".into()));
}

/// Join Point Text joins only the named pieces as visible and as locked as the top-left one: a
/// hidden piece between two visible lines stays as it is, hidden, and a hidden top-left piece
/// with only a visible one below it joins nothing, with no undo step.
#[test]
fn join_keeps_a_hidden_piece_apart() {
    let mut s = session();
    let first = text(&mut s, json!({"x": 50, "y": 100, "text": "First", "size": 20}));
    let hidden = text(&mut s, json!({"x": 50, "y": 130, "text": "Hidden", "size": 20}));
    let third = text(&mut s, json!({"x": 50, "y": 160, "text": "Third", "size": 20}));
    lock_or_hide(&mut s, hidden, false);
    let steps = undo_steps(&s);
    let r = s.execute("addon.cleanup.joinText", &json!({"ids": [first.0, hidden.0, third.0]})).unwrap();
    assert_eq!((r["id"].as_u64(), r["joined"].as_u64(), undo_steps(&s)), (Some(first.0), Some(2), steps + 1));
    assert_eq!(obj(&s, first).plain_text(), "First\nThird");
    assert_eq!(obj(&s, hidden).plain_text(), "Hidden");
    let d = &s.doc().unwrap().doc;
    assert!(d.is_visible(first) && !d.is_visible(hidden), "the visible text stays shown and the hidden text stays hidden");
    assert!(d.node(third).is_none());

    let mut s = session();
    let top = text(&mut s, json!({"x": 50, "y": 100, "text": "Top", "size": 20}));
    let below = text(&mut s, json!({"x": 50, "y": 130, "text": "Below", "size": 20}));
    lock_or_hide(&mut s, top, false);
    let steps = undo_steps(&s);
    assert!(s.execute("addon.cleanup.joinText", &json!({"ids": [top.0, below.0]})).is_err());
    assert_eq!(undo_steps(&s), steps);
    assert_eq!((obj(&s, top).plain_text(), obj(&s, below).plain_text()), ("Top".into(), "Below".into()));
    assert!(s.doc().unwrap().doc.is_visible(below));
}

#[test]
fn split_at_the_cursor_and_around_a_selection() {
    for (anchor, caret, want) in [(6, 6, &["Split", "here please"][..]), (6, 10, &["Split", "here", "please"][..])] {
        let mut s = session();
        let id = text(&mut s, json!({"x": 40, "y": 60, "text": "Split here please", "size": 20, "justify": "center"}));
        let was = glyphs(&s, &[id]);
        select(&mut s, &[id]);
        let r = s.execute("addon.cleanup.splitText", &json!({}));
        assert!(matches!(&r, Err(EngineError::Disabled(_, why)) if why.contains("Type tool")), "{r:?}");
        edit_text(&mut s, id, anchor, caret);
        let steps = undo_steps(&s);
        let r = s.execute("addon.cleanup.splitText", &json!({})).unwrap();
        assert_eq!(undo_steps(&s), steps + 1);
        let pieces = ids(&r);
        let texts: Vec<String> = pieces.iter().map(|p| obj(&s, *p).plain_text()).collect();
        assert_eq!(texts, want);
        assert_same_places(&was, &glyphs(&s, &pieces));
        assert!(s.tool_options()["editing"].is_null(), "editing ends");
    }
}

#[test]
fn split_keeps_the_later_lines_of_a_wrapped_piece() {
    let mut s = session();
    let id = text(
        &mut s,
        json!({"x": 40, "y": 40, "text": "First words then a long run of text that wraps in the frame", "size": 14, "area": {"width": 160, "height": 200}}),
    );
    let was = glyphs(&s, &[id]);
    select(&mut s, &[id]);
    edit_text(&mut s, id, 6, 6);
    let pieces = ids(&s.execute("addon.cleanup.splitText", &json!({})).unwrap());
    assert_eq!(pieces.len(), 2);
    assert_same_places(&was, &glyphs(&s, &pieces));
}

/// Fill every character of `id` with pattern tiles and stroke it with a placed linear gradient, and
/// scale the object by `scale`.
fn give_placed_paints(s: &mut Session, id: NodeId, scale: f64) {
    use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};

    let mut stroke =
        GradientPaint::new(Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)]));
    stroke.geom = Some(GradientGeom { start: Point::new(2.0, -8.0), end: Point::new(30.0, -3.0), aspect: 1.0, focal: None });
    s.edit("Placed paints", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
        for r in &mut t.runs {
            r.style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Affine::translate((3.0, 5.0)) * Affine::rotate(0.4) };
            r.style.stroke = Paint::Gradient(Box::new(stroke.clone()));
            r.style.stroke_width = 1.0;
        }
        t.xf *= Affine::scale(scale);
        Ok(())
    })
    .unwrap();
}

/// Each character of `ids` (spaces left out) with where its glyph starts on the page, and where on
/// the page three corners of its fill's pattern tile and the ends of its stroke's gradient are.
fn placed_paints(s: &Session, ids: &[NodeId]) -> Vec<(char, Point, [Point; 5])> {
    use vectorcraft_color::Paint;

    let mut out = vec![];
    for id in ids {
        let t = obj(s, *id);
        let styles = t.runs.iter().flat_map(|r| r.text.chars().filter(|c| !c.is_whitespace()).map(move |_| &r.style));
        let drawn = glyphs(s, &[*id]);
        assert_eq!(drawn.len(), styles.clone().count(), "a glyph for each character");
        for ((c, at), style) in drawn.into_iter().zip(styles) {
            let (Paint::Pattern { xf, .. }, Paint::Gradient(g)) = (&style.fill, &style.stroke) else { panic!("{c}: another paint") };
            let (tile, geom) = (t.xf * *xf, g.geom.unwrap());
            let places = [tile * Point::ZERO, tile * Point::new(10.0, 0.0), tile * Point::new(0.0, 10.0), t.xf * geom.start, t.xf * geom.end];
            out.push((c, at, places));
        }
    }
    out
}

fn assert_same_paints(was: &[(char, Point, [Point; 5])], now: &[(char, Point, [Point; 5])]) {
    assert_eq!(was.iter().map(|g| g.0).collect::<String>(), now.iter().map(|g| g.0).collect::<String>());
    for (a, b) in was.iter().zip(now) {
        assert!(a.2.iter().zip(&b.2).all(|(p, q)| p.distance(*q) < 1e-4), "the paints of {} moved from {:?} to {:?}", a.0, a.2, b.2);
    }
}

/// Break Text and Split Text at Cursor keep the pattern tiles and placed gradients of the
/// characters where they were on the page, and Combine Point Text puts the pieces back together with
/// one paint for them all.
#[test]
fn break_split_and_combine_keep_placed_paints_where_they_were() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 60, "y": 120, "text": "Water Lily", "size": 24, "rotation": 30}));
    give_placed_paints(&mut s, id, 1.0);
    let was = placed_paints(&s, &[id]);
    select(&mut s, &[id]);
    let pieces = ids(&s.execute("addon.cleanup.breakText", &json!({"by": "glyphs"})).unwrap());
    assert_eq!(pieces.len(), 9);
    assert_same_paints(&was, &placed_paints(&s, &pieces));
    let made = ids(&s.execute("addon.cleanup.combineText", &json!({})).unwrap());
    assert_eq!(made.len(), 1);
    assert_same_paints(&was, &placed_paints(&s, &made));
    let t = obj(&s, made[0]);
    let first = &t.runs[0].style;
    assert!(t.runs.iter().all(|r| r.style.fill == first.fill && r.style.stroke == first.stroke), "the characters share one paint");

    let id = text(&mut s, json!({"x": 200, "y": 60, "text": "Split here please", "size": 20, "justify": "center"}));
    give_placed_paints(&mut s, id, 1.0);
    let was = placed_paints(&s, &[id]);
    select(&mut s, &[id]);
    edit_text(&mut s, id, 6, 10);
    let pieces = ids(&s.execute("addon.cleanup.splitText", &json!({})).unwrap());
    assert_eq!(pieces.len(), 3);
    assert_same_paints(&was, &placed_paints(&s, &pieces));
}

/// Combine Point Text keeps the pattern tiles and placed gradients of every piece where they were on
/// the page, pieces with baselines a little apart and scaled objects included.
#[test]
fn combine_keeps_the_placed_paints_of_each_piece_where_they_were() {
    for scale in [1.0, 2.0] {
        let mut s = session();
        let a = text(&mut s, json!({"x": 50, "y": 100, "text": "Lens", "size": 20}));
        let b = text(&mut s, json!({"x": 160, "y": 102, "text": "Right", "size": 20}));
        for id in [a, b] {
            give_placed_paints(&mut s, id, scale);
        }
        let was = placed_paints(&s, &[a, b]);
        select(&mut s, &[a, b]);
        let made = ids(&s.execute("addon.cleanup.combineText", &json!({})).unwrap());
        assert_eq!(made, [a]);
        assert_eq!(obj(&s, a).plain_text(), "Lens Right");
        assert_same_paints(&was, &placed_paints(&s, &made));
    }
}

/// Join Point Text moves pieces to the lines it sets: the pattern tiles and placed gradients of each
/// piece move as far as its characters do.
#[test]
fn join_moves_placed_paints_with_their_characters() {
    let mut s = session();
    let a = text(&mut s, json!({"x": 50, "y": 100, "text": "Upper", "size": 20}));
    let b = text(&mut s, json!({"x": 160, "y": 101, "text": "line", "size": 20}));
    let c = text(&mut s, json!({"x": 90, "y": 130, "text": "Second", "size": 20}));
    for id in [a, b, c] {
        give_placed_paints(&mut s, id, 1.0);
    }
    let was = placed_paints(&s, &[a, b, c]);
    select(&mut s, &[a, b, c]);
    s.execute("addon.cleanup.joinText", &json!({})).unwrap();
    assert_eq!(obj(&s, a).plain_text(), "Upper line\nSecond");
    let now = placed_paints(&s, &[a]);
    assert_eq!(was.len(), now.len());
    for ((c, from, before), (d, to, after)) in was.iter().zip(&now) {
        assert_eq!(c, d);
        let moved = *to - *from;
        for (p, q) in before.iter().zip(after) {
            assert!((*p + moved).distance(*q) < 0.02, "{c} moved {moved:?}, its paints {before:?} to {after:?}");
        }
    }
    let moved = |ch: char| {
        let at = |of: &[(char, Point, [Point; 5])]| of.iter().find(|g| g.0 == ch).unwrap().1;
        at(&was).distance(at(&now))
    };
    assert!(moved('U') < 0.02 && moved('l') > 10.0 && moved('S') > 10.0, "Upper stays, the others close up to it");
}

#[test]
fn set_alignment_keeps_the_text_in_place() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 100, "y": 60, "text": "Stay put", "size": 20}));
    let multi = text(&mut s, json!({"x": 100, "y": 160, "text": "Short\u{2028}The longest line", "size": 20}));
    let was = glyphs(&s, &[id]);
    let longest: Vec<_> = glyphs(&s, &[multi]).into_iter().skip(5).collect();
    select(&mut s, &[id, multi]);
    for align in ["center", "right", "left"] {
        s.execute("addon.cleanup.alignInPlace", &json!({"align": align})).unwrap();
        assert_same_places(&was, &glyphs(&s, &[id]));
        assert_same_places(&longest, &glyphs(&s, &[multi]).into_iter().skip(5).collect::<Vec<_>>());
    }
    assert_eq!(obj(&s, id).para.justify, Justify::Left);
    assert!(other(s.execute("addon.cleanup.alignInPlace", &json!({"align": "left"}))).contains("already"));
    assert!(matches!(s.execute("addon.cleanup.alignInPlace", &json!({"align": "up"})), Err(EngineError::BadParams { .. })));
}

#[test]
fn reset_text_transform_takes_off_rotation_and_with_scale_the_horizontal_scale() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 100, "y": 100, "text": "Tilted", "size": 20, "rotation": 30}));
    s.execute("text.setRangeStyle", &json!({"id": id.0, "hScale": 150})).unwrap();
    let centre = |s: &Session| {
        let t = obj(s, id);
        t.xf * vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds.center()
    };
    let was = centre(&s);
    let size = obj(&s, id).effective_char_style(&obj(&s, id).runs[0].style).unwrap().size;
    select(&mut s, &[id]);
    s.execute("addon.cleanup.resetTextTransform", &json!({})).unwrap();
    let t = obj(&s, id);
    let [_, b, c, _, _, _] = t.xf.as_coeffs();
    assert!(b.abs() < 1e-9 && c.abs() < 1e-9, "{:?}", t.xf);
    assert!((centre(&s) - was).hypot() < 1e-6);
    assert!((t.effective_char_style(&t.runs[0].style).unwrap().size - size).abs() < 1e-6, "the size stays");
    assert!(t.runs[0].style.h_scale > 100.0, "the horizontal scale stays");
    assert!(other(s.execute("addon.cleanup.resetTextTransform", &json!({}))).contains("no transform"));
    s.execute("addon.cleanup.resetTextTransform", &json!({"scale": true})).unwrap();
    assert_eq!(obj(&s, id).runs[0].style.h_scale, 100.0);
}

#[test]
fn replace_missing_fonts_with_the_default_or_a_chosen_font() {
    let mut s = session();
    let gone = text(&mut s, json!({"x": 40, "y": 60, "text": "Lost", "size": 20, "font": "No Such Font Family", "style": "Bold"}));
    let kept = text(&mut s, json!({"x": 40, "y": 120, "text": "Fine", "size": 20}));
    let fine = obj(&s, kept);
    let r = s.execute("addon.cleanup.replaceFonts", &json!({})).unwrap();
    assert_eq!((r["runs"].as_u64(), r["font"].as_str()), (Some(1), Some("Source Sans 3")));
    let t = obj(&s, gone);
    assert_eq!((t.runs[0].style.font_family.as_str(), t.runs[0].style.font_style.as_str()), ("Source Sans 3", "Bold"));
    assert_eq!(obj(&s, kept), fine);
    assert_eq!(other(s.execute("addon.cleanup.replaceFonts", &json!({}))), "No fonts are missing");
    let r = s.execute("addon.cleanup.replaceFonts", &json!({"font": "No Such Font Family"}));
    assert!(matches!(r, Err(EngineError::BadParams { .. })), "{r:?}");
}

/// The export warning about missing fonts for the type `s`'s document writes.
fn substitution_warning(s: &Session) -> Option<String> {
    let d = &s.doc().unwrap().doc;
    crate::cmd::fonts::substitution_warning(d, &d.layers, None, crate::cmd::fileio::HiddenArtwork::Omitted)
}

#[test]
fn replace_missing_fonts_clears_a_retained_postscript_name() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 60, "text": "Imported", "font": "Source Sans 3"}));
    let name = "MissingCleanupPS-Regular";
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    s.edit("Set Non-Text Font Names", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
        let mut style = t.runs[0].style.clone();
        style.font_postscript = Some(name.into());
        t.runs.push(vectorcraft_doc::TextRun::new("", style.clone()));
        t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Mark"), style));
        Ok(())
    })
    .unwrap();
    let before = steps(&s);
    assert_eq!(other(s.execute("addon.cleanup.replaceFonts", &json!({}))), "No fonts are missing");
    assert_eq!(steps(&s), before);

    s.edit("Set Imported Font Name", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
        t.runs[0].style.font_postscript = Some(name.into());
        Ok(())
    })
    .unwrap();

    let before = steps(&s);
    let result = s.execute("addon.cleanup.replaceFonts", &json!({"font": "Source Sans 3"})).unwrap();
    assert_eq!(result, json!({"runs": 1, "font": "Source Sans 3"}));
    assert_eq!(obj(&s, id).runs[0].style.font_postscript, None);
    assert_eq!(steps(&s), before + 1);
    assert_eq!(other(s.execute("addon.cleanup.replaceFonts", &json!({}))), "No fonts are missing");
    assert_eq!(steps(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(obj(&s, id).runs[0].style.font_postscript.as_deref(), Some(name));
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

#[test]
fn hyphenated_lines_keep_their_hyphens_as_point_type() {
    let original = "Internationalization of typography requires extraordinary consideration";
    for (command, params) in [
        ("type.convertToPointType", json!({})),
        ("addon.cleanup.breakText", json!({"by": "lines"})),
        ("addon.cleanup.breakText", json!({"by": "words"})),
        ("addon.cleanup.breakText", json!({"by": "paragraphs"})),
    ] {
        let mut s = session();
        let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 400}, "text": original}));
        s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
        // The lines that end inside a word.
        let hyphenated = lay.lines.iter().skip(1).filter(|l| !original[..l.start].ends_with(' ')).count();
        assert!(hyphenated > 0, "a word is hyphenated");
        select(&mut s, &[id]);
        let r = s.execute(command, &params).unwrap();
        let pieces: Vec<String> = ids(&r).iter().map(|p| obj(&s, *p).plain_text()).collect();
        // The conversion and a paragraph broken out keep their lines in one object.
        let joined = pieces.join("\n").replace('\u{2028}', "\n");
        assert_eq!(joined.matches('-').count(), hyphenated, "{command} {params}: {joined:?}");
        assert_eq!(joined.replace("-\n", "").replace('\n', " "), original, "{command} {params}");
    }
}

#[test]
fn written_hyphens_take_no_aki_or_tsume_and_leave_glyph_choices() {
    let original = "Internationalization of typography requires extraordinary consideration";
    for (command, params) in [("type.convertToPointType", json!({})), ("addon.cleanup.breakText", json!({"by": "lines"}))] {
        let mut s = session();
        let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 400}, "text": original}));
        s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [id.0], "akiLeft": 100, "akiRight": 100, "tsume": 50})).unwrap();
        // A glyph choice on the first character after a break inside a word.
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
        let b = lay.lines.iter().skip(1).map(|l| l.start).find(|&b| !original[..b].ends_with(' ')).expect("a word is hyphenated");
        let ch = original[b..].chars().next().unwrap();
        s.edit("t", |d, _| {
            if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
                let choice = vectorcraft_doc::GlyphChoice { ch, gid: 1, font: String::new(), version: String::new() };
                vectorcraft_text::edit::style_range(&mut t.runs, b, b + 1, |st| st.glyph_alternate = Some(choice.clone()));
            }
            Ok(())
        })
        .unwrap();
        select(&mut s, &[id]);
        let r = s.execute(command, &params).unwrap();
        let runs: Vec<_> = ids(&r).iter().flat_map(|p| obj(&s, *p).runs).collect();
        let hyphens: Vec<_> = runs.iter().filter(|r| r.text.contains('-')).collect();
        assert!(!hyphens.is_empty(), "{command}");
        assert!(hyphens.iter().all(|r| r.style.aki_left == 0.0 && r.style.aki_right == 0.0 && r.style.tsume == 0.0), "{command}: {runs:?}");
        assert!(runs.iter().any(|r| r.style.tsume == 50.0), "{command}: {runs:?}");
        assert!(runs.iter().any(|r| r.style.glyph_alternate.is_some()), "{command}: {runs:?}");
    }
}

#[test]
fn written_hyphens_leave_right_aligned_kerned_and_tracked_lines_in_place() {
    let original = "Internationalization of typography requires extraordinary consideration";
    // Manual kerning throughout in both cases, so no font pair sets the written hyphen apart from the drawn one.
    for format in [json!({"kerning": 100}), json!({"kerning": 0, "tracking": -50})] {
        let mut s = session();
        let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 400}, "text": original}));
        s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
        let mut params = format.clone();
        params["ids"] = json!([id.0]);
        s.execute("text.setFormat", &params).unwrap();
        s.execute("text.setStyle", &json!({"ids": [id.0], "justify": "right"})).unwrap();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
        assert!(lay.lines.iter().skip(1).any(|l| !original[..l.start].ends_with(' ')), "{format}: a word is hyphenated");
        let was = glyphs(&s, &[id]);
        select(&mut s, &[id]);
        let converted = ids(&s.execute("type.convertToPointType", &json!({})).unwrap());
        // The drawn hyphens are not characters of the area type; the written ones are of the point type.
        let now: Vec<_> = glyphs(&s, &converted).into_iter().filter(|g| g.0 != '-').collect();
        assert_same_places(&was, &now);
    }
}

#[test]
fn ruby_after_a_hyphenated_wrap_stays_on_its_characters() {
    let original = "Internationalization of typography requires extraordinary consideration";
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 120, "height": 400}, "text": original}));
    s.execute("text.setFormat", &json!({"ids": [id.0], "hyphenate": true})).unwrap();
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
    let b = lay.lines.iter().skip(1).map(|l| l.start).find(|&b| !original[..b].ends_with(' ')).expect("a word is hyphenated");
    s.execute("type.ruby", &json!({"ids": [id.0], "text": "かん", "start": b, "end": b + 3})).unwrap();
    select(&mut s, &[id]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let t = obj(&s, id);
    let spans: Vec<_> = t.ruby.iter().map(|r| t.plain_text().get(r.start..r.end).map(str::to_string)).collect();
    assert_eq!(spans, [original.get(b..b + 3).map(str::to_string)]);
}

#[test]
fn a_wrap_after_an_inline_graphic_keeps_the_next_glyph_choice() {
    let mut s = session();
    let id = text(&mut s, json!({"x": 40, "y": 40, "size": 16, "area": {"width": 20, "height": 400}, "text": "M"}));
    s.edit("t", |d, _| {
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            let style = t.runs[0].style.clone();
            let mut chosen = style.clone();
            chosen.glyph_alternate = Some(vectorcraft_doc::GlyphChoice { ch: 'M', gid: 1, font: String::new(), version: String::new() });
            let graphic = vectorcraft_doc::TextRun::inline(vectorcraft_doc::text::InlineArt::new("Mark"), style);
            t.runs = vec![graphic, vectorcraft_doc::TextRun::new("M", chosen)];
        }
        Ok(())
    })
    .unwrap();
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &obj(&s, id));
    let graphic = vectorcraft_doc::text::INLINE_CHAR;
    assert_eq!(lay.lines.iter().map(|l| l.start).collect::<Vec<_>>(), [0, graphic.len_utf8()]);
    select(&mut s, &[id]);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    let t = obj(&s, id);
    assert_eq!(t.plain_text(), format!("{graphic}\nM"));
    assert!(t.runs.iter().any(|r| r.text == "M" && r.style.glyph_alternate.is_some()), "{:?}", t.runs);
}
