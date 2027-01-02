use super::*;

include!("../../../../engine/src/tests/support/cmd/threads/tests.rs");

/// The frames of a threaded story with no text keep their own fonts through a style given to the whole story, a move and
/// the deletion of a frame. Frames that share a font go on sharing the first one's.
#[test]
fn frames_of_an_empty_story_keep_their_own_fonts() {
    let (mut s, frames) = three_frames(&TEXT.repeat(4), 200.0);
    let [a, b, c] = frames;
    s.execute("text.setText", &json!({"ids": frames, "text": ""})).unwrap();
    assert_eq!(frames.map(|id| text(&s, id)), ["", "", ""]);
    let fonts = |s: &Session, ids: &[u64]| -> Vec<(String, String)> {
        let doc = &s.doc().unwrap().doc;
        let runs = ids.iter().flat_map(|id| match &doc.node(NodeId(*id)).unwrap().kind {
            NodeKind::Text(t) => t.runs.iter(),
            _ => panic!("not text"),
        });
        runs.map(|run| (run.style.font_family.clone(), run.style.font_style.clone())).collect()
    };
    let named = |fonts: &[(&str, &str)]| -> Vec<(String, String)> { fonts.iter().map(|(f, st)| ((*f).into(), (*st).into())).collect() };

    s.execute("text.setRangeStyle", &json!({"id": a, "font": "Source Serif 4", "style": "Regular"})).unwrap();
    assert_eq!(fonts(&s, &frames), named(&[("Source Serif 4", "Regular"); 3]), "one shared font: the first frame's");

    // A restored editing copy can hold frames that differ, also one with a second empty run.
    let doc = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(NodeId(b)).unwrap().kind else { panic!("not text") };
    let second = t.runs[0].clone();
    t.runs.push(second);
    t.runs[0].style.font_family = "Source Sans 3".into();
    let bold = named(&[("Source Serif 4", "Bold"), ("Source Sans 3", "Bold"), ("Source Serif 4", "Bold")]);
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("text.setRangeStyle", &json!({"id": a, "story": true, "style": "Bold"})).unwrap();
    assert_eq!(fonts(&s, &frames), bold, "the style of the whole story");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("text.setRangeStyle", &json!({"id": a, "story": true, "style": "Bold"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "the same style again is no step");
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(fonts(&s, &frames), bold, "a moved frame");
    s.execute("text.setStyle", &json!({"ids": frames, "style": "Regular"})).unwrap();
    let regular = named(&[("Source Serif 4", "Regular"), ("Source Sans 3", "Regular"), ("Source Serif 4", "Regular")]);
    assert_eq!(fonts(&s, &frames), regular, "the style of the selected frames");
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(threads(&s), [[b, c]]);
    assert_eq!(fonts(&s, &[b, c]), regular[1..], "the frames left after a deletion");

    // A frame without runs has no style to keep: the story takes the first one it has.
    let doc = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(NodeId(b)).unwrap().kind else { panic!("not text") };
    t.runs.clear();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(fonts(&s, &[b, c]), named(&[("Source Serif 4", "Regular"); 2]), "a first frame without runs");
}

#[test]
fn empty_later_frames_keep_the_first_frames_edited_paragraph_style() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "First", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 60})).unwrap()["id"].as_u64().unwrap();
    let c = s.execute("shape.rectangle", &json!({"x": 400, "y": 10, "width": 150, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!([text(&s, a), text(&s, b), text(&s, c)], ["First", "", ""]);
    s.execute("text.setFormat", &json!({"ids": [a], "hyphenate": true})).unwrap();
    let hyphenates = |id| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.para_at(0).hyphenate,
        _ => panic!("not text"),
    };
    assert_eq!([hyphenates(a), hyphenates(b), hyphenates(c)], [true, true, true]);
}

#[test]
fn a_restyled_empty_frame_keeps_its_style_before_an_unedited_empty_frame() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "First\n", "area": {"width": 150, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 60})).unwrap()["id"].as_u64().unwrap();
    let c = s.execute("shape.rectangle", &json!({"x": 400, "y": 10, "width": 150, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!([text(&s, a), text(&s, b), text(&s, c)], ["First\n", "", ""]);
    s.execute("text.setFormat", &json!({"ids": [b], "hyphenate": true})).unwrap();
    let hyphenates = |id, para| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.para_at(para).hyphenate,
        _ => panic!("not text"),
    };
    // The empty paragraph after the break takes the style; the paragraph "First" keeps its own.
    assert_eq!([hyphenates(a, 0), hyphenates(a, 1), hyphenates(b, 0), hyphenates(c, 0)], [false, true, true, true]);
}

/// Every paragraph's left indent in frame `id`.
fn left_indents(s: &Session, id: u64) -> Vec<f64> {
    match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.paragraph_styles().iter().map(|p| p.left_indent).collect(),
        _ => panic!("not text"),
    }
}

/// Area type `height` high holding `text`, threaded into `empties` empty rectangles after it.
fn tail_thread(text: &str, height: f64, empties: usize) -> (Session, Vec<u64>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 300})).unwrap();
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": text, "area": {"width": 150, "height": height}})).unwrap());
    let mut ids = vec![a];
    for k in 0..empties {
        let x = 200.0 * (k + 1) as f64;
        ids.push(new_id(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 150, "height": 60})).unwrap()));
    }
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    (s, ids)
}

/// Restyling a frame's empty last paragraph (after its final paragraph break) gives that
/// paragraph the style in the next frame as well, instead of the next frame's old style.
#[test]
fn editing_a_frames_empty_last_paragraph_survives_thread_reflow() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "a\n", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!([text(&s, a), text(&s, b)], ["a\n", ""]);
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("text.setFormat", &json!({"ids": [a], "start": 2, "end": 2, "leftIndent": 30})).unwrap();
    assert_eq!((left_indents(&s, a), left_indents(&s, b)), (vec![0.0, 30.0], vec![30.0]));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    // The same format again changes nothing and records no undo step.
    s.execute("text.setFormat", &json!({"ids": [a], "start": 2, "end": 2, "leftIndent": 30})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((left_indents(&s, a), left_indents(&s, b)), (vec![0.0, 0.0], vec![0.0]));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!((left_indents(&s, a), left_indents(&s, b)), (vec![0.0, 30.0], vec![30.0]));
    s.execute("edit.undo", &json!({})).unwrap();

    // A format of the whole frame changes its last paragraph as well.
    s.execute("text.setFormat", &json!({"ids": [a], "leftIndent": 20})).unwrap();
    assert_eq!((left_indents(&s, a), left_indents(&s, b)), (vec![20.0, 20.0], vec![20.0]));
    // Both frames formatted in one command agree.
    s.execute("text.setFormat", &json!({"ids": [a, b], "leftIndent": 40})).unwrap();
    assert_eq!((left_indents(&s, a), left_indents(&s, b)), (vec![40.0, 40.0], vec![40.0]));
}

/// The restyled empty last paragraph keeps its style when the next frame holds text that
/// continues it, and across an unedited empty frame; a later restyle of a later frame still wins.
#[test]
fn a_restyled_empty_last_paragraph_keeps_its_style_against_later_frames() {
    // One line high: the text added to the next frame stays there.
    let (mut s, ids) = tail_thread("a\n", 20.0, 1);
    let (a, b) = (ids[0], ids[1]);
    s.execute("text.editRange", &json!({"id": b, "start": 0, "end": 0, "insert": "def"})).unwrap();
    assert_eq!([text(&s, a), text(&s, b)], ["a\n", "def"]);
    s.execute("text.setFormat", &json!({"ids": [a], "start": 2, "end": 2, "leftIndent": 30})).unwrap();
    assert_eq!([text(&s, a), text(&s, b)], ["a\n", "def"]);
    assert_eq!((left_indents(&s, a), left_indents(&s, b)), (vec![0.0, 30.0], vec![30.0]));

    let (mut s, ids) = tail_thread("a\n", 60.0, 2);
    s.execute("text.setFormat", &json!({"ids": [ids[0]], "start": 2, "end": 2, "leftIndent": 30})).unwrap();
    assert_eq!(ids.iter().map(|id| left_indents(&s, *id)).collect::<Vec<_>>(), [vec![0.0, 30.0], vec![30.0], vec![30.0]]);
    s.execute("text.setFormat", &json!({"ids": [ids[2]], "leftIndent": 10})).unwrap();
    assert_eq!(ids.iter().map(|id| left_indents(&s, *id)).collect::<Vec<_>>(), [vec![0.0, 10.0], vec![10.0], vec![10.0]]);
}

/// The restyled last paragraph keeps its style with type on a path on either side of the boundary.
#[test]
fn a_restyled_empty_last_paragraph_flows_onto_type_on_a_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 300})).unwrap();
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": "a\n", "area": {"width": 150, "height": 60}})).unwrap());
    let on_path = type_on_a_line(&mut s);
    s.execute("text.thread.add", &json!({"from": a, "to": on_path})).unwrap();
    assert_eq!([text(&s, a), text(&s, on_path)], ["a\n", ""]);
    s.execute("text.setFormat", &json!({"ids": [a], "start": 2, "end": 2, "leftIndent": 30})).unwrap();
    assert_eq!((left_indents(&s, a), left_indents(&s, on_path)), (vec![0.0, 30.0], vec![30.0]));

    // Type on a path before area type.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 300})).unwrap();
    let on_path = type_on_a_line(&mut s);
    s.execute("text.editRange", &json!({"id": on_path, "start": 0, "end": 0, "insert": "a\n"})).unwrap();
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 10, "width": 150, "height": 60})).unwrap());
    s.execute("text.thread.add", &json!({"from": on_path, "to": b})).unwrap();
    assert_eq!([text(&s, on_path), text(&s, b)], ["a\n", ""]);
    s.execute("text.setFormat", &json!({"ids": [on_path], "start": 2, "end": 2, "leftIndent": 30})).unwrap();
    assert_eq!((left_indents(&s, on_path), left_indents(&s, b)), (vec![0.0, 30.0], vec![30.0]));
}

/// A restyled empty last paragraph in a numbered list is counted once, and the next frame's
/// first paragraph does not continue the paragraph before the break.
#[test]
fn a_restyled_empty_last_list_paragraph_keeps_the_counts() {
    let (mut s, ids) = tail_thread("One\nTwo\n", 60.0, 1);
    let (a, b) = (ids[0], ids[1]);
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a], "start": 8, "end": 8, "leftIndent": 30})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let frame = |id| match &doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    };
    let (ta, tb) = (frame(a), frame(b));
    let shown = [ta.plain_text(), tb.plain_text()].concat();
    assert_eq!(shown, "One\nTwo\n");
    let split = ta.paragraph_count() - 1;
    assert_eq!(ta.para_at(split).left_indent, 30.0, "{:?}", [ta.plain_text(), tb.plain_text()]);
    assert_eq!(tb.para_at(0).left_indent, 30.0);
    assert!(tb.para_at(0).list.is_some());
    assert_eq!(tb.list_count as usize, split, "the paragraphs before the shared one are counted once");
    assert_eq!(tb.first_para_continues, !ta.plain_text().ends_with('\n'));
}

/// A frame one line high that holds `a` and a paragraph break, threaded into a frame that holds `def`.
fn ended_before_text() -> (Session, u64, u64) {
    let (mut s, ids) = tail_thread("a\n", 20.0, 1);
    s.execute("text.editRange", &json!({"id": ids[1], "start": 0, "end": 0, "insert": "def"})).unwrap();
    assert_eq!([text(&s, ids[0]), text(&s, ids[1])], ["a\n", "def"]);
    (s, ids[0], ids[1])
}

/// Given to a frame whose text ends with a paragraph break, with no range, a paragraph command changes the
/// frame's own paragraphs, and the paragraph that the next frame starts keeps its attributes. It takes
/// the same ones when its frame is given as well.
#[test]
fn a_frame_that_ends_with_a_paragraph_break_is_formatted_without_the_next_frames_paragraph() {
    let paragraphs = |s: &Session, id: u64| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.paragraph_styles(),
        _ => panic!("not text"),
    };
    for (command, params) in [
        ("text.setFormat", json!({"leftIndent": 30})),
        ("text.tabs.set", json!({"stops": [{"position": 50}]})),
        ("text.setStyle", json!({"justify": "center"})),
        ("paraStyle.apply", json!({"name": "Spaced"})),
    ] {
        let (mut s, a, b) = ended_before_text();
        s.execute("paraStyle.new", &json!({"name": "Spaced", "attrs": {"space_after": 6.0}})).unwrap();
        let plain = paragraphs(&s, b);
        s.execute("select.set", &json!({"ids": [a]})).unwrap();
        s.execute(command, &params).unwrap();
        let own = paragraphs(&s, a);
        assert_ne!(own[0], plain[0], "{command}: the frame's paragraph changes");
        assert_eq!((&own[1..], &paragraphs(&s, b)), (&plain[..], &plain), "{command}: the next frame's paragraph stays");

        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        s.execute(command, &params).unwrap();
        assert_eq!(paragraphs(&s, b)[0], own[0], "{command}: both frames");
    }
}

/// An empty frame threaded after text goes on with its last paragraph, also when that one is empty, and one threaded
/// before the text takes the story. The paragraphs keep their attributes.
#[test]
fn an_empty_frame_beside_text_keeps_the_paragraphs_of_the_story() {
    let shape = json!({"x": 200, "y": 10, "width": 150, "height": 100});
    let places = [None, Some(json!({"to": null})), Some(json!({"rect": [200, 150, 150, 100]})), Some(json!({"at": [200, 150]}))];
    for (place, before) in places.iter().flat_map(|place| [(place, false), (place, true)]) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
        // Create threads the objects from the bottom up.
        let below = before.then(|| new_id(s.execute("shape.rectangle", &shape).unwrap()));
        let text_params = json!({"x": 10, "y": 10, "text": "One\nTwo\n", "area": {"width": 150, "height": 100}});
        let a = new_id(s.execute("text.create", &text_params).unwrap());
        let path = below.unwrap_or_else(|| new_id(s.execute("shape.rectangle", &shape).unwrap()));
        for (start, end, indent) in [(0, 3, 10), (4, 7, 20), (8, 8, 30)] {
            s.execute("text.setFormat", &json!({"ids": [a], "start": start, "end": end, "leftIndent": indent})).unwrap();
        }
        let added = if let Some(place) = place {
            let mut params = place.clone();
            params["from"] = json!(a);
            params["before"] = json!(before);
            if params.get("to").is_some() {
                params["to"] = json!(path);
            }
            new_id(s.execute("text.thread.add", &params).unwrap())
        } else {
            s.execute("select.set", &json!({"ids": [a, path]})).unwrap();
            s.execute("text.thread.create", &json!({})).unwrap();
            path
        };
        let (first, last) = if before { (added, a) } else { (a, added) };
        let what = format!("{place:?}, before {before}");
        assert_eq!(threads(&s), [[first, last]], "{what}");
        assert_eq!([text(&s, first), text(&s, last)], ["One\nTwo\n", ""], "{what}");
        assert_eq!((left_indents(&s, first), left_indents(&s, last)), (vec![10.0, 20.0, 30.0], vec![30.0]), "{what}");
    }
}

/// A list given to a frame whose text ends with a paragraph break numbers the frame's own paragraphs. Given
/// to the next frame as well, it counts on there.
#[test]
fn a_list_on_a_frame_that_ends_with_a_paragraph_break_leaves_the_next_frame_without_numbers() {
    let (mut s, a, b) = ended_before_text();
    s.execute("text.setFormat", &json!({"ids": [a], "list": "number"})).unwrap();
    assert_eq!([marker_texts(&s, a), marker_texts(&s, b)], [vec!["1."], vec![]]);
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
    assert_eq!([marker_texts(&s, a), marker_texts(&s, b)], [["1."], ["2."]]);
}

/// Convert to Text on a frame whose text ends with a paragraph break converts the frame's own list
/// paragraphs. The one that the next frame starts stays in its list unless that frame is given as well.
#[test]
fn convert_to_text_on_a_frame_leaves_the_next_frames_paragraph_in_its_list() {
    let (mut s, a, b) = ended_before_text();
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
    for (ids, texts, numbers) in [(vec![a], ["1.\ta\n", "def"], 1), (vec![a, b], ["1.\ta\n", "2.\tdef"], 0)] {
        let reply = s.execute("text.convertListToText", &json!({"ids": ids})).unwrap();
        assert_eq!(reply["converted"].as_u64(), Some(ids.len() as u64), "{ids:?}");
        assert_eq!([a, b].map(|id| text(&s, id)), texts, "{ids:?}");
        assert_eq!([marker_texts(&s, a), marker_texts(&s, b)], [vec![], vec!["1."; numbers]], "{ids:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!([marker_texts(&s, a), marker_texts(&s, b)], [["1."], ["2."]], "{ids:?}: undo");
    }
}

/// The text goes on after a frame that is too low for a line: its paragraph keeps its attributes there too.
#[test]
fn a_frame_with_no_room_for_a_line_does_not_hide_the_paragraph_after_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 300})).unwrap();
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": "a\n", "area": {"width": 150, "height": 20}})).unwrap());
    let [b, c] = [(200, 5), (400, 60)]
        .map(|(x, height)| new_id(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 150, "height": height})).unwrap()));
    s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.editRange", &json!({"id": c, "start": 0, "end": 0, "insert": "def"})).unwrap();
    assert_eq!([a, b, c].map(|id| text(&s, id)), ["a\n", "", "def"]);
    s.execute("text.setFormat", &json!({"ids": [a], "leftIndent": 30})).unwrap();
    assert_eq!([a, b, c].map(|id| left_indents(&s, id)), [vec![30.0, 0.0], vec![0.0], vec![0.0]]);
}

/// Tab stops that the frame's own paragraphs have already are no change, and record no undo step, when the
/// next frame's paragraph has none.
#[test]
fn the_same_tab_stops_again_record_no_undo_step_before_the_next_frames_paragraph() {
    let (mut s, a, _) = ended_before_text();
    let params = json!({"ids": [a], "stops": [{"position": 50}]});
    s.execute("text.tabs.set", &params).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("text.tabs.set", &params).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

/// Attributes copied from another type object onto a frame whose text ends with a paragraph break leave the
/// next frame's paragraph as it is, unless that frame is given as well.
#[test]
fn attributes_copied_onto_a_frame_leave_the_next_frames_paragraph() {
    let (mut s, a, b) = ended_before_text();
    let source = new_id(s.execute("text.create", &json!({"x": 10, "y": 250, "text": "source"})).unwrap());
    s.execute("text.setFormat", &json!({"ids": [source], "leftIndent": 30})).unwrap();
    s.execute("appearance.copyFrom", &json!({"source": source, "ids": [a]})).unwrap();
    assert_eq!((left_indents(&s, a), left_indents(&s, b)), (vec![30.0, 0.0], vec![0.0]));
    s.execute("appearance.copyFrom", &json!({"source": source, "ids": [a, b]})).unwrap();
    assert_eq!((left_indents(&s, a), left_indents(&s, b)), (vec![30.0, 30.0], vec![30.0]));
}

/// Type on a path that goes on with a list paragraph of the frame before it keeps its numbers when it is
/// released from its path, which takes it out of its thread.
#[test]
fn type_released_from_its_path_keeps_the_numbers_it_has_in_its_thread() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 300})).unwrap();
    let story = "word word word word word\nTwo";
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 20}})).unwrap());
    let on_path = type_on_a_line(&mut s);
    s.execute("text.thread.add", &json!({"from": a, "to": on_path})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, on_path], "list": "number"})).unwrap();
    assert_eq!([text(&s, a), text(&s, on_path)], ["word word word word ", "word\nTwo"]);
    assert_eq!(marker_texts(&s, on_path), ["2."]);
    s.execute("addon.type.releasePath", &json!({"ids": [on_path], "mode": "text"})).unwrap();
    assert!(threads(&s).is_empty());
    assert_eq!(text(&s, on_path), "word\nTwo");
    assert_eq!(marker_texts(&s, on_path), ["2."]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(threads(&s), [[a, on_path]]);
    // With Keep Original the type on the path stays in its thread, and the point type above it looks the same.
    let released = s.execute("addon.type.releasePath", &json!({"ids": [on_path], "mode": "text", "keepOriginal": true})).unwrap();
    let point = released["texts"][0].as_u64().unwrap();
    assert_eq!(threads(&s), [[a, on_path]]);
    assert_eq!([on_path, point].map(|id| text(&s, id)), ["word\nTwo"; 2]);
    assert_eq!([on_path, point].map(|id| marker_texts(&s, id)), [["2."]; 2]);
}

#[test]
fn thread_flows_reflows_on_edit_and_survives_delete() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let (ta, tb) = (text(&s, a), text(&s, b));
    assert!(!ta.is_empty() && !tb.is_empty());
    assert_eq!(format!("{ta}{tb}"), TEXT.repeat(4));
    // Editing the first frame re-flows into the second.
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": "NEW "})).unwrap();
    assert_eq!(format!("{}{}", text(&s, a), text(&s, b)), format!("NEW {}", TEXT.repeat(4)));
    assert_ne!(text(&s, b), tb, "the overflow moved on");
    // Deleting the first frame moves all its text into the second.
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(text(&s, b), format!("NEW {}", TEXT.repeat(4)));
    assert!(s.doc().unwrap().doc.text_threads.is_empty(), "a one-frame thread is no thread");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.text_threads.len(), 1);
}

/// Type on a path along a line beside the area type of [`setup`].
fn type_on_a_line(s: &mut Session) -> u64 {
    let line = new_id(s.execute("shape.line", &json!({"x1": 10, "y1": 250, "x2": 110, "y2": 250})).unwrap());
    new_id(s.execute("text.createInPath", &json!({"path": line, "mode": "onPath", "text": ""})).unwrap())
}

/// Type on a path threads as area type does, in any mix: a story flows from area type along a
/// path and on into area type, and a new frame threaded from type on a path at a point is type
/// on a path of the same shape.
#[test]
fn type_on_a_path_threads_with_area_type() {
    let (mut s, a, b) = setup();
    let on_path = type_on_a_line(&mut s);
    s.execute("text.thread.add", &json!({"from": a, "to": on_path})).unwrap();
    s.execute("text.thread.add", &json!({"from": on_path, "to": b})).unwrap();
    assert_eq!(threads(&s), [[a, on_path, b]]);
    let shares = [a, on_path, b].map(|id| text(&s, id));
    assert!(shares.iter().all(|t| !t.is_empty()), "each frame takes a share: {shares:?}");
    assert_eq!(shares.concat(), TEXT.repeat(4));

    let c = new_id(s.execute("text.thread.add", &json!({"from": on_path, "at": [300, 250]})).unwrap());
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(c)).unwrap().kind else { panic!("not text") };
    assert!(matches!(t.kind, TextKind::OnPath { .. }), "type on a path, as the frame it was threaded from");
    assert_eq!(threads(&s), [[a, on_path, c, b]]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(threads(&s), [[a, on_path, b]]);
}

/// The paragraph break added to type on a path when the middle frame leaves stays with it.
#[test]
fn a_paragraph_after_type_on_a_path_keeps_its_start_when_the_middle_frame_leaves() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let a = type_on_a_line(&mut s);
    let story = "word word word word word word\nThree";
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": story})).unwrap();
    let [b, c] = [(10, 20), (200, 100)].map(|(x, height)| {
        new_id(s.execute("text.create", &json!({"x": x, "y": 10, "text": "", "area": {"width": 150, "height": height}})).unwrap())
    });
    s.execute("text.thread.add", &json!({"from": a, "to": b})).unwrap();
    s.execute("text.thread.add", &json!({"from": b, "to": c})).unwrap();
    let frames = [a, b, c];
    s.execute("text.setFormat", &json!({"ids": frames, "list": "number"})).unwrap();
    let before = frames.map(|id| text(&s, id));
    let markers = marker_texts(&s, c);
    assert!(!before[0].contains('\n'));
    assert!(before[1].ends_with('\n'));
    assert_eq!(before[2], "Three");
    assert_eq!(markers, ["2."]);

    s.execute("type.convertToPointType", &json!({"ids": [b]})).unwrap();
    assert_eq!(threads(&s), [[a, c]]);
    assert_eq!(text(&s, a), format!("{}\n", before[0]));
    assert_eq!(text(&s, c), before[2]);
    assert_eq!(marker_texts(&s, c), markers);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frames.map(|id| text(&s, id)), before);
}

/// Type on a path released from its thread gives its text back to the frame before it.
#[test]
fn type_on_a_path_is_released_from_its_thread() {
    let (mut s, a, _) = setup();
    let on_path = type_on_a_line(&mut s);
    s.execute("text.thread.add", &json!({"from": a, "to": on_path})).unwrap();
    assert!(!text(&s, on_path).is_empty());
    s.execute("select.set", &json!({"ids": [on_path]})).unwrap();
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert!(threads(&s).is_empty());
    assert!(text(&s, on_path).is_empty());
    assert_eq!(text(&s, a), TEXT.repeat(4));
}

/// Area type threaded into from an out port takes the overflow at once, before its own text.
#[test]
fn add_into_area_type_flows_the_story_into_it() {
    let (mut s, a, _) = setup();
    let c = new_id(s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Own text.", "area": {"width": 150, "height": 190}})).unwrap());
    s.execute("text.thread.add", &json!({"from": a, "to": c})).unwrap();
    assert_eq!(threads(&s), [[a, c]]);
    assert_eq!(format!("{}{}", text(&s, a), text(&s, c)), format!("{}Own text.", TEXT.repeat(4)));
    assert!(text(&s, c).len() > "Own text.".len(), "the overflow flowed into the frame: {:?}", text(&s, c));
}

#[test]
fn add_refuses_bad_params_and_leaves_the_document_alone() {
    let (mut s, a, b) = setup();
    let line = new_id(s.execute("shape.line", &json!({"x1": 0, "y1": 280, "x2": 50, "y2": 290})).unwrap());
    let before = s.doc().unwrap().doc.clone();
    for p in [
        json!({"to": b}),
        json!({"from": b, "at": [0, 0]}),
        json!({"from": 9999, "at": [0, 0]}),
        json!({"from": -1, "at": [0, 0]}),
        json!({"from": a}),
        json!({"from": a, "to": b, "at": [0, 0]}),
        json!({"from": a, "to": a}),
        json!({"from": a, "to": line}),
        json!({"from": a, "to": 9999}),
        json!({"from": a, "at": [0]}),
        json!({"from": a, "at": ["1", 2]}),
        json!({"from": a, "rect": [0, 0, -10, 10]}),
        json!({"from": a, "rect": [0, 0, 10, 0]}),
        json!({"from": a, "rect": [0, 0, 10]}),
        json!({"from": a, "rect": "big"}),
        json!({"from": a, "at": [0, 0], "before": "yes"}),
        json!({"from": a, "at": [0, 0], "before": 1}),
    ] {
        assert!(s.execute("text.thread.add", &p).is_err(), "{p} was accepted");
        assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before), "{p} changed the document");
    }
    s.execute("text.thread.add", &json!({"from": a, "to": b})).unwrap();
    let c = new_id(s.execute("text.create", &json!({"x": 10, "y": 200, "text": "x", "area": {"width": 50, "height": 20}})).unwrap());
    assert!(s.execute("text.thread.add", &json!({"from": c, "to": b})).is_err(), "a frame already threaded");
}

/// A frame released from a thread that keeps two or more frames gives its text back to them:
/// the story flows through them once.
#[test]
fn release_from_a_longer_thread_keeps_the_story_once() {
    let (mut s, a, b) = setup();
    let c = new_id(s.execute("text.create", &json!({"x": 10, "y": 100, "text": "", "area": {"width": 150, "height": 40}})).unwrap());
    s.execute("text.thread.add", &json!({"from": a, "to": c})).unwrap();
    s.execute("text.thread.add", &json!({"from": c, "to": b})).unwrap();
    assert_eq!(threads(&s), [[a, c, b]]);
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert_eq!(threads(&s), [[a, b]]);
    assert!(text(&s, c).is_empty());
    assert_eq!(format!("{}{}", text(&s, a), text(&s, b)), TEXT.repeat(4));
}

/// A thread of `n` frames (2 or 3), each showing part of the story: area type `a` of [`setup`],
/// for 3 an area type frame that is empty until it is threaded, then the rectangle `b`.
fn thread_of(n: usize) -> (Session, Vec<u64>) {
    let (mut s, a, b) = setup();
    let frames = if n == 3 {
        let c = new_id(s.execute("text.create", &json!({"x": 10, "y": 100, "text": "", "area": {"width": 150, "height": 40}})).unwrap());
        s.execute("text.thread.add", &json!({"from": a, "to": c})).unwrap();
        s.execute("text.thread.add", &json!({"from": c, "to": b})).unwrap();
        vec![a, c, b]
    } else {
        s.execute("text.thread.add", &json!({"from": a, "to": b})).unwrap();
        vec![a, b]
    };
    assert_eq!(threads(&s), std::slice::from_ref(&frames));
    assert!(frames.iter().all(|id| !text(&s, *id).is_empty()), "each frame shows part of the story");
    (s, frames)
}

/// Convert To Point Type on a frame of threaded text takes it out of its thread with the text
/// it holds, and the other frames keep the text they hold: the story holds each character once.
/// A thread left with one frame is no thread. Undo threads the frame again.
#[test]
fn a_frame_converted_to_point_type_leaves_its_thread_with_its_text() {
    // Soft wraps of the point type become line breaks, so its characters are compared without
    // white space.
    let squeeze = |t: &str| t.split_whitespace().collect::<String>();
    for n in [2, 3] {
        for k in 0..n {
            let (mut s, frames) = thread_of(n);
            let shown: Vec<String> = frames.iter().map(|id| text(&s, *id)).collect();
            let id = frames[k];
            s.execute("type.convertToPointType", &json!({"ids": [id]})).unwrap();
            let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
            assert!(matches!(t.kind, TextKind::Point), "{n} frames, frame {k}: point type");
            assert_eq!(squeeze(&text(&s, id)), squeeze(&shown[k]), "{n} frames, frame {k}: the point type keeps its text");
            for (f, before) in frames.iter().zip(&shown).filter(|(f, _)| **f != id) {
                assert_eq!(text(&s, *f), *before, "{n} frames, frame {k}: frame {f} keeps its text");
            }
            let rest: Vec<u64> = frames.iter().copied().filter(|f| *f != id).collect();
            assert_eq!(threads(&s), if rest.len() >= 2 { vec![rest] } else { vec![] }, "{n} frames, frame {k}");
            let all: String = frames.iter().map(|f| text(&s, *f)).collect();
            assert_eq!(squeeze(&all), squeeze(&TEXT.repeat(4)), "{n} frames, frame {k}: each character once");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), std::slice::from_ref(&frames));
            assert_eq!(frames.iter().map(|f| text(&s, *f)).collect::<Vec<_>>(), shown, "{n} frames, frame {k}: undo");
        }
    }
}

#[test]
fn release_and_remove() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let tb = text(&s, b);
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("text.thread.remove", &json!({})).unwrap();
    assert_eq!(text(&s, b), tb, "remove keeps what each frame shows");
    assert!(s.doc().unwrap().doc.text_threads.is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert_eq!(text(&s, b), "");
    assert_eq!(text(&s, a), TEXT.repeat(4), "the story returns to the remaining frame");
}

#[test]
fn break_refuses_a_port_with_no_thread_and_bad_params() {
    let (mut s, [a, b, c]) = three_frames(&TEXT.repeat(4), 200.0);
    let lone = new_id(s.execute("text.create", &json!({"x": 400, "y": 10, "text": "Alone.", "area": {"width": 100, "height": 100}})).unwrap());
    let ids = [a, b, c, lone];
    let shown: Vec<String> = ids.iter().map(|id| text(&s, *id)).collect();
    let before = threads(&s);
    for params in [
        json!({"id": a, "port": "in"}),
        json!({"id": c, "port": "out"}),
        json!({"id": lone, "port": "out"}),
        json!({"id": lone, "port": "in"}),
        json!({"id": a, "port": "up"}),
        json!({"id": a}),
        json!({"port": "out"}),
        json!({"id": 9999, "port": "out"}),
    ] {
        assert!(s.execute("text.thread.break", &params).is_err(), "{params}");
    }
    assert_eq!(threads(&s), before);
    assert_eq!(ids.iter().map(|id| text(&s, *id)).collect::<Vec<_>>(), shown);
}

/// Expand Appearance keeps type whose only effect is a shadow or Crop Marks as type under a new
/// id, in a group under the frame's id: the type takes the frame's place in its thread, and
/// each frame keeps its text, the last frame the text it has no room for too. Type in a group
/// with Crop Marks keeps its id and stays in its thread.
#[test]
fn type_that_expand_appearance_keeps_takes_its_frames_place() {
    for (effect, grouped) in [("stylize.dropShadow", false), ("cropMarks", false), ("cropMarks", true)] {
        for k in [1, 2] {
            let case = format!("{effect} grouped {grouped} frame {k}");
            let (mut s, frames) = three_frames(&TEXT.repeat(12), 100.0);
            let id = frames[k];
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            let target = if grouped { new_id(s.execute("object.group", &json!({})).unwrap()) } else { id };
            s.execute("effect.apply", &json!({"effect": effect, "item": null, "ids": [target]})).unwrap();
            let shown = frames.map(|id| text(&s, id));
            s.execute("select.set", &json!({"ids": [target]})).unwrap();
            s.execute("effect.expandAppearance", &json!({})).unwrap();
            let mut types = vec![];
            if let Some(n) = s.doc().unwrap().doc.node(NodeId(target)) {
                n.walk(&mut |m| {
                    if matches!(m.kind, NodeKind::Text(_)) {
                        types.push(m.id.0);
                    }
                });
            }
            let [kept] = types[..] else { panic!("{case}: the type is kept: {types:?}") };
            assert_eq!(kept == id, grouped, "{case}: the type has a new id unless it was in a group");
            let mut now = frames;
            now[k] = kept;
            assert_eq!(threads(&s), [now], "{case}: the type takes the frame's place");
            assert_eq!(now.map(|id| text(&s, id)), shown, "{case}: each frame keeps its text");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), [frames], "{case}: undo");
            assert_eq!(frames.map(|id| text(&s, id)), shown, "{case}: undo");
        }
    }
}

/// One count runs through a thread: the second frame's numbered paragraphs go on from the
/// first frame's, also after an edit, a save and a reopen. A frame converted to point type and the
/// frames of a thread that Remove Threading breaks keep their numbers. A pasted or duplicated copy
/// of a frame and the frame a Release Selection leaves alone count from 1.
#[test]
fn numbered_list_paragraphs_count_on_through_a_thread() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let items = (1..=10).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
    let all = |from: usize| (from..=10).map(|n| format!("{n}.")).collect::<Vec<_>>();
    let first = marker_texts(&s, a);
    assert!((2..10).contains(&first.len()), "both frames hold items: {first:?}");
    assert_eq!([first.clone(), marker_texts(&s, b)].concat(), all(1));
    // Typing a paragraph into the first frame numbers it and moves the rest on.
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": "Item 0\n"})).unwrap();
    assert_eq!([marker_texts(&s, a), marker_texts(&s, b)].concat(), [vec!["1.".to_string()], all(2), vec!["11.".to_string()]].concat());
    s.execute("edit.undo", &json!({})).unwrap();
    let reopened = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let Some(NodeKind::Text(back)) = reopened.node(NodeId(b)).map(|n| &n.kind) else { panic!("text") };
    let after: Vec<String> = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), back).markers.iter().map(|m| m.text.clone()).collect();
    assert_eq!(after, all(first.len() + 1), "reopened");
    // A pasted copy of the second frame is in no thread.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let copy = s.doc().unwrap().selection.objects.first().copied().unwrap();
    assert_ne!(copy, NodeId(b));
    assert_eq!(marker_texts(&s, copy.0).first().map(String::as_str), Some("1."));
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let duplicate = s.execute("edit.duplicate", &json!({"dx": 10})).unwrap()["ids"][0].as_u64().unwrap();
    assert_eq!(marker_texts(&s, duplicate).first().map(String::as_str), Some("1."), "a duplicate");
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let moved = s.execute("layer.move", &json!({"ids": [b], "target": layer, "copy": true})).unwrap()["ids"][0].as_u64().unwrap();
    assert_eq!(marker_texts(&s, moved).first().map(String::as_str), Some("1."), "a copy dragged in the Layers panel");
    assert_eq!(marker_texts(&s, b), all(first.len() + 1), "the frame itself");
    // Convert To Point Type takes the second frame out of the thread with its text and its numbers.
    s.execute("type.convertToPointType", &json!({"ids": [b]})).unwrap();
    assert!(threads(&s).is_empty());
    assert_eq!(marker_texts(&s, b), all(first.len() + 1), "the frame converted to point type");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(marker_texts(&s, b), all(first.len() + 1), "undo");
    // Remove Threading: each frame is a story of its own, with the numbers it showed.
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("text.thread.remove", &json!({})).unwrap();
    assert!(threads(&s).is_empty());
    assert_eq!([marker_texts(&s, a), marker_texts(&s, b)], [first.clone(), all(first.len() + 1)], "Remove Threading");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(marker_texts(&s, b), all(first.len() + 1), "undo");
    // Release Selection of the first frame: the second one holds the whole story, from 1.
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert!(threads(&s).is_empty());
    assert_eq!(marker_texts(&s, b), all(1), "the frame left holds the story");
}

/// Release Selection gives the frames that stay the whole story. Its list paragraphs count from 1 in the
/// first of those frames, whichever frames leave, and no paragraph gets a start number.
#[test]
fn the_frames_that_release_selection_leaves_number_the_story_from_1() {
    for (out, shown) in [(vec![0], 12), (vec![1], 12), (vec![2], 6), (vec![0, 1], 12), (vec![0, 2], 2), (vec![1, 2], 4)] {
        let (mut s, frames) = three_frames(&"Item\n".repeat(12), 200.0);
        s.execute("text.setFormat", &json!({"ids": frames, "list": "number"})).unwrap();
        let released: Vec<u64> = out.iter().map(|i: &usize| frames[*i]).collect();
        s.execute("select.set", &json!({"ids": released})).unwrap();
        s.execute("text.thread.releaseSelection", &json!({})).unwrap();
        let stay: Vec<u64> = frames.into_iter().filter(|id| !released.contains(id)).collect();
        let numbers = stay.iter().flat_map(|id| marker_texts(&s, *id)).collect::<Vec<_>>();
        assert_eq!(numbers, (1..=shown).map(|n| format!("{n}.")).collect::<Vec<_>>(), "released {out:?}");
        let doc = &s.doc().unwrap().doc;
        let paras = stay.iter().flat_map(|id| match &doc.node(NodeId(*id)).unwrap().kind {
            NodeKind::Text(t) => t.paragraph_styles(),
            _ => panic!("not text"),
        });
        assert_eq!(paras.filter_map(|para| para.list?.start).collect::<Vec<_>>(), Vec::<u32>::new(), "released {out:?}");
    }
}

/// A frame converted to point type has no count of a thread and keeps the numbers it showed, also
/// after an edit elsewhere; the frames left in the thread keep counting on, with their numbers.
#[test]
fn a_frame_converted_to_point_type_keeps_its_numbers_after_an_unrelated_edit() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 700, "height": 300})).unwrap();
    let items = (1..=15).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 60})).unwrap());
    let c = new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b, c], "list": "number"})).unwrap();
    assert!(counts_of(&s, b).0 > 0 && counts_of(&s, c).0 > counts_of(&s, b).0, "{:?} {:?}", counts_of(&s, b), counts_of(&s, c));
    let shown = [a, b, c].map(|id| marker_texts(&s, id));
    assert_eq!(shown.concat(), (1..=15).map(|n| format!("{n}.")).collect::<Vec<_>>(), "setup: one count through the thread");
    s.execute("type.convertToPointType", &json!({"ids": [b]})).unwrap();
    assert_eq!(threads(&s), [vec![a, c]]);
    assert_eq!([a, b, c].map(|id| marker_texts(&s, id)), shown, "converted to point type");
    assert_eq!(counts_of(&s, b), (0, vec![]), "the frame converted to point type");
    let c_counts = counts_of(&s, c);
    assert!(c_counts.0 > 0, "the last frame counts on from the first");
    let r = new_id(s.execute("shape.rectangle", &json!({"x": 600, "y": 250, "width": 10, "height": 10})).unwrap());
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(counts_of(&s, b), (0, vec![]), "after an unrelated edit");
    assert_eq!(counts_of(&s, c), c_counts, "the thread's last frame after an unrelated edit");
    assert_eq!([a, b, c].map(|id| marker_texts(&s, id)), shown, "after an unrelated edit");
}

/// New Symbol and Redefine Symbol with `keepArt: true` on a frame of threaded text leave the
/// thread as it was: every frame stays a frame of the thread with the text it holds, and the
/// symbol's art holds a copy of the text the frame shows.
#[test]
fn frames_kept_as_art_by_a_new_or_redefined_symbol_stay_in_their_thread() {
    for command in ["symbol.new", "symbol.update"] {
        let (mut s, frames) = three_frames(&TEXT.repeat(4), 200.0);
        let shown = frames.map(|id| text(&s, id));
        let name = if command == "symbol.update" {
            let mark = new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 200, "width": 20, "height": 20})).unwrap());
            s.execute("select.set", &json!({"ids": [mark]})).unwrap();
            s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
            "Mark"
        } else {
            "Story"
        };
        s.execute("select.set", &json!({"ids": [frames[1]]})).unwrap();
        let r = s.execute(command, &json!({"name": name, "keepArt": true})).unwrap();
        assert!(r["id"].is_null(), "{command}: {r}");
        assert_eq!(threads(&s), [frames], "{command}: the thread is as it was");
        assert_eq!(frames.map(|id| text(&s, id)), shown, "{command}: each frame keeps its text");
        assert_eq!(symbol_texts(&s, name), [shown[1].clone()], "{command}: the symbol's art holds the text the frame shows");
    }
}
