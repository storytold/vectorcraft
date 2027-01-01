//! Artwork Cleanup's text tools: pieces stay where their glyphs were drawn and keep their styles,
//! each command is one undo step and refuses cleanly when there is nothing to do.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{Justify, NodeId, NodeKind, TextKind, TextObject};

use crate::{EngineError, Session};

include!("../../../../../../engine/src/tests/support/cmd/addons/cleanup/text/tests.rs");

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

/// Type converted from a painted frame keeps the frame's paint without drawing it, and combines with
/// other point type.
#[test]
fn combine_ignores_frame_paint_retained_after_conversion_to_point_type() {
    let mut s = session();
    let a = text(&mut s, json!({"x": 50, "y": 80, "text": "Left", "size": 20, "area": {"width": 100, "height": 60}}));
    s.execute("paint.setFill", &json!({"id": a.0, "typePaths": true, "color": "#ff0000"})).unwrap();
    assert!(obj(&s, a).type_path_appearance().is_some());
    s.execute("type.convertToPointType", &json!({"ids": [a.0]})).unwrap();
    let converted = obj(&s, a);
    assert!(converted.type_path_paint.is_some() && converted.type_path_appearance().is_none());
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &converted);
    let baseline = (converted.xf * Point::new(0.0, layout.lines[0].baseline)).y;
    let b = text(&mut s, json!({"x": 110, "y": baseline, "text": "Right", "size": 20}));
    let was = glyphs(&s, &[a, b]);
    let made = s.execute("addon.cleanup.combineText", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(ids(&made), [a]);
    assert_eq!(obj(&s, a).plain_text(), "Left Right");
    assert_same_places(&was, &glyphs(&s, &[a]));
    assert!(s.doc().unwrap().doc.node(b).is_none());
}

/// Pieces on one line with the same Transform effect, its distance stored as `100` and as `100.0`,
/// combine. With Random on, each piece draws at its own place and stays apart.
#[test]
fn combine_keeps_pieces_apart_that_a_random_transform_moves_apart() {
    for (random, combines) in [(false, true), (true, false)] {
        let mut s = session();
        let a = text(&mut s, json!({"x": 50, "y": 100, "text": "Left", "size": 20}));
        let b = text(&mut s, json!({"x": 110, "y": 100, "text": "Right", "size": 20}));
        for (id, distance) in [(a, json!(100)), (b, json!(100.0))] {
            select(&mut s, &[id]);
            s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": distance, "random": random}})).unwrap();
        }
        select(&mut s, &[a, b]);
        assert_eq!(s.execute("addon.cleanup.combineText", &json!({})).is_ok(), combines, "random {random}");
        assert_eq!(obj(&s, a).plain_text(), if combines { "Left Right" } else { "Left" });
        assert_eq!(s.doc().unwrap().doc.node(b).is_none(), combines);
    }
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

/// A right-to-left paragraph is aligned right, whichever composer sets its lines: a piece of several
/// lines starts where its first character was drawn, also in a line that a tab spreads over the frame.
#[test]
fn split_keeps_the_start_of_a_piece_of_a_right_aligned_line_with_a_tab() {
    for composer in ["everyLine", "standardEveryLine"] {
        let mut s = session();
        let wrapped = "First words\tthen a long run of text that wraps in the frame";
        let id = text(&mut s, json!({"x": 40, "y": 40, "text": wrapped, "size": 14, "area": {"width": 160, "height": 200}}));
        s.execute("text.setFormat", &json!({"ids": [id.0], "composer": composer, "direction": "rightToLeft"})).unwrap();
        let was = glyphs(&s, &[id]);
        select(&mut s, &[id]);
        edit_text(&mut s, id, 6, 6);
        let pieces = ids(&s.execute("addon.cleanup.splitText", &json!({})).unwrap());
        assert_eq!(pieces.len(), 2, "{composer}");
        let now = glyphs(&s, &[pieces[1]]);
        assert_eq!((now[0].0, was[5].0), ('w', 'w'), "{composer}");
        assert!((now[0].1 - was[5].1).hypot() < 0.02, "{composer}: {:?} moved to {:?}", was[5], now[0]);
    }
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
