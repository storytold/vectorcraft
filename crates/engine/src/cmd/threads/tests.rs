use super::*;

include!("../../tests/support/cmd/threads/tests.rs");

/// Duplicate copies a thread as a thread when every frame of it is copied, as Paste does: the
/// copies are linked in the same order, and typing in the first copy flows on into the second.
/// A copy of one frame alone is in no thread. Undo takes the copied thread away again.
#[test]
fn duplicating_every_frame_of_a_thread_threads_the_copies() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("edit.duplicate", &json!({"dx": 0, "dy": 100})).unwrap();
    assert_eq!(threads(&s), [[a, b]], "a copy of one frame is in no thread");
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let ids = s.execute("edit.duplicate", &json!({"dx": 0, "dy": 100})).unwrap()["ids"].clone();
    let copies: Vec<u64> = ids.as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert_eq!(threads(&s), [vec![a, b], copies.clone()]);
    assert_eq!(first_line(&s, copies[1]), first_line(&s, b), "the second copy continues the paragraph as the second frame does");
    let before = text(&s, copies[1]);
    s.execute("text.editRange", &json!({"id": copies[0], "start": 0, "end": 0, "insert": "NEW WORDS HERE "})).unwrap();
    assert_ne!(text(&s, copies[1]), before, "typing in the first copy flows on into the second");
    assert_eq!(text(&s, b), before, "the original thread is left as it was");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(threads(&s), [[a, b]]);
}

/// The session and frames of [`setup`] threaded, the second frame turned, with all the type filled
/// with one pattern placed on the page by the returned transform.
fn patterned_thread() -> (Session, u64, u64, craft_geom::Affine) {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let tile = craft_geom::Affine::translate((40.0, 70.0));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for (id, xf) in [(a, craft_geom::Affine::IDENTITY), (b, craft_geom::Affine::translate((400.0, 20.0)) * craft_geom::rotate_deg(90.0))] {
        let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(id)).map(|n| &mut n.kind) else { panic!("not text") };
        t.xf = xf;
        for r in &mut t.runs {
            r.style.fill = vectorcraft_color::Paint::Pattern { pattern: "Dots".into(), xf: xf.inverse() * tile };
        }
        refresh_bounds(t);
    }
    (s, a, b, tile)
}

/// Every character of frame `id` has the pattern where `tile` places it on the page, in one run.
fn assert_pattern_placed(d: &Document, id: u64, tile: craft_geom::Affine, what: &str) {
    let t = text_of(d, NodeId(id)).unwrap();
    assert_eq!(t.runs.len(), 1, "{what}: frame {id} has one style: {:?}", t.runs);
    let vectorcraft_color::Paint::Pattern { xf, .. } = &t.runs[0].style.fill else { panic!("{what}: {:?}", t.runs[0].style.fill) };
    for (got, want) in (t.xf * *xf).as_coeffs().into_iter().zip(tile.as_coeffs()) {
        assert!((got - want).abs() < 1e-6, "{what}: frame {id} places the pattern by {:?}", t.xf * *xf);
    }
}

/// Text that an edit moves between two frames in different spaces keeps its pattern where it is on
/// the page, into the later frame and back.
#[test]
fn text_that_reflows_into_a_turned_frame_keeps_its_pattern_in_place() {
    let (mut s, a, b, tile) = patterned_thread();
    let (first, second) = (text(&s, a), text(&s, b));
    let added = "NEW WORDS HERE AND SOME MORE OF THEM ";
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": added})).unwrap();
    assert!(text(&s, b).len() > second.len(), "text moves to the second frame");
    for id in [a, b] {
        assert_pattern_placed(&s.doc().unwrap().doc, id, tile, "typed");
    }
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": added.len(), "insert": ""})).unwrap();
    assert_eq!([text(&s, a), text(&s, b)], [first, second], "text moves back");
    for id in [a, b] {
        assert_pattern_placed(&s.doc().unwrap().doc, id, tile, "deleted");
    }
}

/// Releasing a frame and breaking a thread pour the story into frames in other spaces: its patterns
/// stay where they are on the page, and its ruby stays on its characters.
#[test]
fn released_and_broken_threads_keep_patterns_and_ruby_in_place() {
    for (command, released) in [("text.thread.releaseSelection", 0), ("text.thread.releaseSelection", 1), ("text.thread.break", 1)] {
        let (mut s, a, b, tile) = patterned_thread();
        let story = text(&s, a) + &text(&s, b);
        let (stays, base) = ([b, a][released], text(&s, a).len());
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(b)).map(|n| &mut n.kind) else { panic!("not text") };
        t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 1, "reading")];
        let selected = [a, b][released];
        s.execute("select.set", &json!({"ids": [selected]})).unwrap();
        let params = if command == "text.thread.break" { json!({"id": b, "port": "in"}) } else { json!({}) };
        s.execute(command, &params).unwrap();
        let what = format!("{command} of frame {released}");
        assert!(threads(&s).is_empty(), "{what}");
        assert_eq!(text(&s, stays), story, "{what}");
        assert_pattern_placed(&s.doc().unwrap().doc, stays, tile, &what);
        let t = text_of(&s.doc().unwrap().doc, NodeId(stays)).unwrap();
        assert_eq!(t.ruby, [vectorcraft_doc::RubySpan::new(base, base + 1, "reading")], "{what}");
    }
}

/// The text that a last frame has no room for goes to the frame before it, in another space, when the
/// last frame becomes other art: its pattern stays where it is on the page and its ruby on its
/// characters.
#[test]
fn overset_text_of_a_frame_that_leaves_keeps_its_pattern_and_ruby_in_place() {
    let (s, a, b, tile) = patterned_thread();
    let (head, tail) = (text(&s, a), text(&s, b));
    let word = tail.rfind("story").unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    let Some(NodeKind::Text(t)) = d.node_mut(NodeId(b)).map(|n| &mut n.kind) else { panic!("not text") };
    let TextKind::Area { frame } = &mut t.kind else { panic!("not area type") };
    frame.transform(craft_geom::Affine::scale_non_uniform(1.0, 0.125));
    t.ruby = vec![vectorcraft_doc::RubySpan::new(word, word + 5, "reading")];
    refresh_bounds(t);
    let shown = vectorcraft_text::thread::shown_bytes(vectorcraft_text::FontDb::global(), t);
    assert!((1..word).contains(&shown), "the frame shows {shown} bytes of its text");
    let was = frames(&d);
    d.node_mut(NodeId(b)).unwrap().kind = Node::group(NodeId(b), vec![]).kind;
    leave_threads(&mut d, &was);
    let t = text_of(&d, NodeId(a)).unwrap();
    assert_eq!(t.plain_text(), format!("{head}{}", &tail[shown..]));
    assert_pattern_placed(&d, a, tile, "overset");
    let start = head.len() + word - shown;
    assert_eq!(t.ruby, [vectorcraft_doc::RubySpan::new(start, start + 5, "reading")]);
}

/// A new text for a story whose first frame holds none of it takes the pattern of the frame that does,
/// where that frame has it on the page.
#[test]
fn a_new_story_keeps_the_pattern_of_a_later_frame_in_place() {
    let (s, a, b, tile) = patterned_thread();
    let mut d = (*s.doc().unwrap().doc).clone();
    let Some(NodeKind::Text(t)) = d.node_mut(NodeId(a)).map(|n| &mut n.kind) else { panic!("not text") };
    t.runs = vec![TextRun::new("", Default::default())];
    refresh_bounds(t);
    crate::cmd::textedit::set_story_text(&mut d, NodeId(b), "NEW WORDS").unwrap();
    assert_eq!(text_of(&d, NodeId(a)).unwrap().plain_text(), "NEW WORDS");
    assert_pattern_placed(&d, a, tile, "new story");
}

/// Duplicate Artboard copies the frames of a thread on the artboard as a thread of their own.
#[test]
fn duplicating_an_artboard_threads_its_copied_frames() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let r = s.execute("artboard.duplicate", &json!({"index": 0})).unwrap();
    let copies: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert_eq!(threads(&s), [vec![a, b], copies]);
}

/// Two artboards copied together, by Duplicate Artboards or an Alt-drag, with a frame of one thread
/// on each: the copied frames are a thread too.
#[test]
fn copying_two_artboards_threads_the_frames_that_run_between_them() {
    for (command, params, key) in [
        ("artboard.duplicate", json!({"indices": [0, 1], "art": true}), "ids"),
        ("artboard.move", json!({"indices": [0, 1], "dx": 0, "dy": 1000, "copy": true, "moveArt": true}), "moved"),
    ] {
        let (mut s, a, b) = setup();
        s.execute("text.thread.create", &json!({})).unwrap();
        s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 600, "height": 300})).unwrap();
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        s.execute("object.move", &json!({"dx": 1000, "dy": 0})).unwrap();
        let r = s.execute(command, &params).unwrap();
        let copies: Vec<u64> = r[key].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
        assert_eq!(copies.len(), 2, "{command}");
        assert_eq!(threads(&s), [vec![a, b], copies], "{command}");
    }
}

/// A file that lists a frame more than once, in its own thread or in another, flows the story
/// through each frame once: repeated places would copy its text again and again.
#[test]
fn frames_listed_twice_flow_the_story_once() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    let (fa, fb) = (NodeId(a), NodeId(b));
    d.text_threads = vec![vec![fa, fb, fa, fb, fa], vec![fb, fa], vec![fa, fb]];
    reflow(&Document::new(1.0, 1.0), &mut d);
    assert_eq!(d.text_threads, vec![vec![fa, fb]]);
    let plain = |id: NodeId| match &d.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    assert_eq!(format!("{}{}", plain(fa), plain(fb)), TEXT.repeat(4));
}

/// A frame left alone when a repeated listing is dropped (`[[a, b], [b, c]]` → `[[a, b], [c]]`)
/// is flowed again as a story of its own, even when no frame changed: it no longer continues a
/// paragraph from the frame before it.
#[test]
fn a_frame_left_alone_by_a_dropped_repeat_stops_continuing() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let c =
        s.execute("text.create", &json!({"x": 400, "y": 10, "text": "Tail", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    let (fa, fb, fc) = (NodeId(a), NodeId(b), NodeId(c));
    d.text_threads = vec![vec![fa, fb], vec![fb, fc]];
    if let Some(NodeKind::Text(t)) = d.node_mut(fc).map(|n| &mut n.kind) {
        t.first_para_continues = true;
    }
    let before = d.clone();
    reflow(&before, &mut d);
    assert_eq!(d.text_threads, vec![vec![fa, fb]]);
    let NodeKind::Text(t) = &d.node(fc).unwrap().kind else { panic!("not text") };
    assert!(!t.first_para_continues, "an unthreaded frame continues nothing");
    assert_eq!(t.plain_text(), "Tail");
}

/// [`ThreadIndex::threaded`] answers as [`story_of`] does, by the first thread that lists an
/// object, also for threads listed more than once, with point type, other art and missing ids.
#[test]
fn thread_index_matches_story_of() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let c = s.execute("text.create", &json!({"x": 400, "y": 10, "text": "C", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    let p = s.execute("text.create", &json!({"x": 10, "y": 250, "text": "Point"})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 400, "y": 200, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    let [fa, fb, fc, fp, fr, fx] = [a, b, c, p, r, 9_999_999].map(NodeId);
    // a's first thread has one frame beside point type, c's has one beside a rectangle, and b's
    // lists a twice.
    d.text_threads = vec![vec![fp, fa], vec![fa, fb, fa], vec![fc, fr], vec![fc, fb], vec![fx, fb]];
    let index = ThreadIndex::of(&d);
    let got: Vec<(bool, bool)> = [fa, fb, fc, fp, fr, fx].iter().map(|id| (index.threaded(*id), !story_of(&d, *id).is_empty())).collect();
    let want: Vec<(bool, bool)> = [false, true, false, false, false, false].iter().map(|t| (*t, *t)).collect();
    assert_eq!(got, want);
    d.text_threads.clear();
    assert!(!ThreadIndex::of(&d).threaded(fb));
}

#[test]
fn edits_copy_only_the_stories_of_threads_whose_frames_changed() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let c = s.execute("text.create", &json!({"x": 10, "y": 200, "text": TEXT.repeat(2), "area": {"width": 150, "height": 40}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let d = s.execute("shape.rectangle", &json!({"x": 200, "y": 220, "width": 150, "height": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [c, d]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let texts = |s: &Session| [a, b, c, d].map(|id| text(s, id));
    let copied = || COPIED.with(std::cell::Cell::get);
    let (shown, start) = (texts(&s), copied());
    // A rectangle drawn, moved and dragged beside the threads changes none of their frames.
    let r = s.execute("shape.rectangle", &json!({"x": 400, "y": 250, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.begin_interaction("Move").unwrap();
    for dx in 1..=3 {
        s.preview("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
    }
    s.commit_interaction().unwrap();
    assert_eq!(copied(), start, "edits beside the threads copied their stories");
    assert_eq!(texts(&s), shown);
    // Typing in the first thread copies and re-flows that thread's story only.
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": "NEW "})).unwrap();
    assert_eq!(copied(), start + 1);
    assert_eq!(format!("{}{}", text(&s, a), text(&s, b)), format!("NEW {}", TEXT.repeat(4)));
    assert_eq!(texts(&s)[2..], shown[2..]);
    let ids = |t: [u64; 2]| t.map(NodeId).to_vec();
    assert_eq!(s.doc().unwrap().doc.text_threads, [ids([a, b]), ids([c, d])]);
}

/// Time edits of a story of 50,000 characters threaded through 8 frames, each frame wrapping
/// around an ellipse, with one style, a style change every 10 words and a style change at every
/// word: 21 characters typed into the first frame, then 200 moves of a rectangle below the
/// frames and 200 frames of a drag of it.
/// Run with `cargo test --release -p vectorcraft-engine --lib threaded_story_edit_timing -- --ignored --nocapture`.
#[test]
#[ignore = "manual timing probe; wall-clock performance depends on machine load"]
fn threaded_story_edit_timing() {
    fn median(s: &mut Session, n: u32, f: &dyn Fn(&mut Session, f64)) -> f64 {
        let mut ms: Vec<f64> = (1..=n)
            .map(|i| {
                let start = std::time::Instant::now();
                f(s, f64::from(i));
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        ms[ms.len() / 2]
    }
    let story = format!("{}\n", TEXT.repeat(6).trim_end()).repeat(81)[..50_000].to_string();
    for words in [0, 10, 1] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 4400, "height": 1200})).unwrap();
        let area = json!({"width": 500, "height": 900});
        let first = s.execute("text.create", &json!({"x": 20, "y": 20, "text": story, "size": 9, "area": area})).unwrap()["id"].as_u64().unwrap();
        if words > 0 {
            s.edit("Restyle", |d, _| {
                let Some(NodeKind::Text(t)) = d.node_mut(NodeId(first)).map(|n| &mut n.kind) else { panic!("not text") };
                let style = t.runs[0].style.clone();
                let pieces: Vec<&str> = story.split_inclusive([' ', '\n']).collect();
                t.runs = pieces
                    .chunks(words)
                    .enumerate()
                    .map(|(i, c)| {
                        let mut run = TextRun::new(c.concat(), style.clone());
                        run.style.underline = i % 2 == 1;
                        run
                    })
                    .collect();
                refresh_bounds(t);
                Ok(())
            })
            .unwrap();
        }
        let mut ids = vec![first];
        for k in 1..8 {
            let frame = json!({"x": 20 + k * 540, "y": 20, "width": 500, "height": 900});
            ids.push(s.execute("shape.rectangle", &frame).unwrap()["id"].as_u64().unwrap());
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("text.thread.create", &json!({})).unwrap();
        for k in 0..8 {
            let e = s.execute("shape.ellipse", &json!({"x": 195 + k * 540, "y": 395, "width": 150, "height": 150})).unwrap()["id"].clone();
            s.execute("object.textWrap.make", &json!({"ids": [e]})).unwrap();
        }
        let r = s.execute("shape.rectangle", &json!({"x": 20, "y": 1100, "width": 30, "height": 30})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [r]})).unwrap();
        let typing = median(&mut s, 21, &|s, _| {
            s.execute("text.editRange", &json!({"id": first, "start": 0, "end": 0, "insert": "x"})).unwrap();
        });
        let edit = median(&mut s, 200, &|s, _| {
            s.execute("object.move", &json!({"dx": 0.5, "dy": 0})).unwrap();
        });
        s.begin_interaction("Move").unwrap();
        let frame = median(&mut s, 200, &|s, i| {
            s.preview("object.move", &json!({"dx": i * 0.25, "dy": 0})).unwrap();
        });
        s.commit_interaction().unwrap();
        let d = &s.doc().unwrap().doc;
        let runs: usize = ids.iter().filter_map(|id| text_of(d, NodeId(*id))).map(|t| t.runs.len()).sum();
        println!("{runs} runs in 8 frames: typing {typing:.1} ms, a move below them {edit:.3} ms, a drag frame {frame:.3} ms (medians)");
    }
}

/// Bounds of area type `id`'s frame on the page.
fn frame_box(s: &Session, id: u64) -> craft_geom::Rect {
    let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(id)) else { panic!("not area type") };
    let TextKind::Area { frame } = &t.kind else { panic!("not area type") };
    t.xf.transform_rect_bbox(frame.bounds().unwrap())
}

/// #2572: the text loaded from an out port threads into a closed path, into a new frame of the
/// first one's shape and size at a point, and into a new rectangle, each in one undo step.
#[test]
fn add_threads_into_a_path_a_frame_at_a_point_and_a_rectangle() {
    let (mut s, a, b) = setup();
    assert_eq!(new_id(s.execute("text.thread.add", &json!({"from": a, "to": b})).unwrap()), b);
    assert_eq!(threads(&s), [[a, b]]);
    assert!(!text(&s, b).is_empty(), "the overflow flowed into the path");
    assert_eq!(format!("{}{}", text(&s, a), text(&s, b)), TEXT.repeat(4));
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(a), NodeId(b)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(threads(&s).is_empty());
    assert!(matches!(s.doc().unwrap().doc.node(NodeId(b)).unwrap().kind, NodeKind::Path { .. }), "undo gives the path back");

    let c = new_id(s.execute("text.thread.add", &json!({"from": a, "at": [400, 200]})).unwrap());
    assert_eq!(frame_box(&s, c), craft_geom::Rect::new(400.0, 200.0, 550.0, 260.0), "the first frame's size, its top-left at the click");
    let d = new_id(s.execute("text.thread.add", &json!({"from": c, "rect": [10, 100, 300, 150]})).unwrap());
    assert_eq!(frame_box(&s, d), craft_geom::Rect::new(10.0, 100.0, 310.0, 250.0));
    assert_eq!(threads(&s), [[a, c, d]], "each new frame comes after the one it was threaded from");
    assert_eq!(format!("{}{}{}", text(&s, a), text(&s, c), text(&s, d)), TEXT.repeat(4));
    assert!(!text(&s, d).is_empty());
    // A frame threaded from the middle of a thread goes in after it.
    let e = new_id(s.execute("text.thread.add", &json!({"from": a, "at": [0, 0]})).unwrap());
    assert_eq!(threads(&s), [[a, e, c, d]]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(e)).is_none());
    assert_eq!(threads(&s), [[a, c, d]]);
}

/// A frame added to a thread is new: its lines are measured by their cap height, also after a frame
/// from a document without that setting, which keeps its own.
#[test]
fn a_frame_added_to_older_type_measures_its_lines_as_new_type_does() {
    let (mut s, a, b) = setup();
    s.edit("Older type", |d, _| {
        let Some(NodeKind::Text(t)) = d.node_mut(NodeId(a)).map(|n| &mut n.kind) else { panic!("not text") };
        t.cap_height_lines = false;
        Ok(())
    })
    .unwrap();
    s.execute("text.thread.add", &json!({"from": a, "to": b})).unwrap();
    let c = new_id(s.execute("text.thread.add", &json!({"from": a, "at": [400, 200]})).unwrap());
    let on = |id: u64| text_of(&s.doc().unwrap().doc, NodeId(id)).map(|t| t.cap_height_lines);
    assert_eq!([a, b, c].map(on), [Some(false), Some(true), Some(true)]);
}

/// #2572: the text loaded from an in port threads back: the new frame or the path clicked comes
/// before the frame it was loaded from, so the story starts there and flows on into it; in the
/// middle of a thread the new frame goes in between, each in one undo step.
#[test]
fn add_before_threads_the_story_from_the_new_frame_into_the_clicked_one() {
    let (mut s, a, b) = setup();
    let c = new_id(s.execute("text.thread.add", &json!({"from": a, "at": [400, 200], "before": true})).unwrap());
    assert_eq!(threads(&s), [[c, a]]);
    assert_eq!(frame_box(&s, c), craft_geom::Rect::new(400.0, 200.0, 550.0, 260.0), "the clicked frame's size at the click");
    assert!(TEXT.repeat(4).starts_with(&text(&s, c)) && !text(&s, c).is_empty(), "the story starts in the new frame: {:?}", text(&s, c));
    assert_eq!(format!("{}{}", text(&s, c), text(&s, a)), TEXT.repeat(4));
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(a), NodeId(c)]);
    // In between the frame and the one before it.
    let d = new_id(s.execute("text.thread.add", &json!({"from": a, "rect": [10, 100, 300, 150], "before": true})).unwrap());
    assert_eq!(threads(&s), [[c, d, a]]);
    assert_eq!(format!("{}{}{}", text(&s, c), text(&s, d), text(&s, a)), TEXT.repeat(4));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(threads(&s), [[c, a]]);
    // A closed path clicked with the in port's text comes first, with the start of the story.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(new_id(s.execute("text.thread.add", &json!({"from": a, "to": b, "before": true})).unwrap()), b);
    assert_eq!(threads(&s), [[b, a]]);
    assert!(TEXT.repeat(4).starts_with(&text(&s, b)) && !text(&s, b).is_empty());
    assert_eq!(format!("{}{}", text(&s, b), text(&s, a)), TEXT.repeat(4));
    // `before: false` is the out port's.
    let e = new_id(s.execute("text.thread.add", &json!({"from": a, "at": [0, 0], "before": false})).unwrap());
    assert_eq!(threads(&s), [[b, a, e]]);
}

fn continues(s: &Session, id: u64) -> bool {
    text_of(&s.doc().unwrap().doc, NodeId(id)).is_some_and(|t| t.first_para_continues)
}

/// A double-click on a threaded port breaks the thread there: the story flows into the frames
/// before the break and the frames after it are left empty, still threaded with each other
/// when two or more. One undo step restores the thread and its text.
#[test]
fn break_splits_the_thread_and_the_story_flows_into_the_first_part() {
    let story = TEXT.repeat(12);
    let (mut s, [a, b, c]) = three_frames(&story, 40.0);
    let d = new_id(s.execute("text.create", &json!({"x": 200, "y": 100, "text": "", "area": {"width": 150, "height": 100}})).unwrap());
    s.execute("text.thread.add", &json!({"from": c, "to": d})).unwrap();
    let all = [a, b, c, d];
    let shown: Vec<String> = all.iter().map(|id| text(&s, *id)).collect();
    assert!(shown.iter().all(|t| !t.is_empty()), "each frame shows part of the story");
    let joined = |s: &Session, ids: &[u64]| ids.iter().map(|id| text(s, *id)).collect::<String>();
    // (frame, port, threads after, the frames that hold the story, the frames left empty)
    let cases = [
        (a, "out", vec![vec![b, c, d]], vec![a], vec![b, c, d]),
        (b, "in", vec![vec![b, c, d]], vec![a], vec![b, c, d]),
        (b, "out", vec![vec![a, b], vec![c, d]], vec![a, b], vec![c, d]),
        (d, "in", vec![vec![a, b, c]], vec![a, b, c], vec![d]),
        (c, "out", vec![vec![a, b, c]], vec![a, b, c], vec![d]),
    ];
    for (id, port, after, full, empty) in cases {
        let case = format!("{port} port of {id}");
        s.execute("text.thread.break", &json!({"id": id, "port": port})).unwrap();
        assert_eq!(threads(&s), after, "{case}");
        assert_eq!(joined(&s, &full), story, "{case}: the story flows into the first part");
        assert!(empty.iter().all(|id| text(&s, *id).is_empty()), "{case}: the frames after the break are empty");
        assert!(!continues(&s, empty[0]), "{case}: the first frame after the break starts a paragraph");
        assert!(!continues(&s, a), "{case}: the first frame starts the story");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(threads(&s), [all.to_vec()], "{case}: undo");
        assert_eq!(all.iter().map(|id| text(&s, *id)).collect::<Vec<_>>(), shown, "{case}: undo");
    }
}

/// Whether the document holds area type or type on a path `id`.
fn is_frame(s: &Session, id: u64) -> bool {
    text_of(&s.doc().unwrap().doc, NodeId(id)).is_some()
}

/// Create Outlines and Object › Expand on frames of threaded text take them out of their
/// thread with the text they show, which their outlines draw, and the other frames keep the
/// text they hold: each character is in the document once. A thread left with one frame is no
/// thread. Undo threads the frames again.
#[test]
fn outlined_frames_leave_their_thread_with_their_text() {
    for command in ["type.createOutlines", "object.expand"] {
        for out in [&[0][..], &[1], &[2], &[0, 2]] {
            let (mut s, frames) = three_frames(&TEXT.repeat(4), 200.0);
            let shown = frames.map(|id| text(&s, id));
            assert_eq!(shown.concat(), TEXT.repeat(4));
            let ids: Vec<u64> = out.iter().map(|k| frames[*k]).collect();
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            s.execute(command, &json!({})).unwrap();
            let rest: Vec<u64> = frames.iter().copied().filter(|id| !ids.contains(id)).collect();
            for id in &ids {
                assert!(!is_frame(&s, *id), "{command} {out:?}: frame {id} is outlined");
            }
            let st = s.doc().unwrap();
            let groups = st.selection.objects.iter().filter(|g| matches!(st.doc.node(**g).map(|n| &n.kind), Some(NodeKind::Group { .. })));
            assert_eq!(groups.count(), ids.len(), "{command} {out:?}: the outlines are selected");
            for (id, before) in frames.iter().zip(&shown).filter(|(id, _)| rest.contains(id)) {
                assert_eq!(text(&s, *id), *before, "{command} {out:?}: frame {id} keeps its text");
            }
            assert_eq!(threads(&s), if rest.len() >= 2 { vec![rest] } else { vec![] }, "{command} {out:?}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), [frames], "{command} {out:?}: undo");
            assert_eq!(frames.map(|id| text(&s, id)), shown, "{command} {out:?}: undo");
        }
    }
}

/// Expand Appearance outlines a frame with an effect, and the frame leaves its thread with the
/// text it shows; Object › Expand of such a frame expands its appearance first.
#[test]
fn a_frame_whose_appearance_expands_leaves_its_thread_with_its_text() {
    for command in ["effect.expandAppearance", "object.expand"] {
        let (mut s, [a, b, c]) = three_frames(&TEXT.repeat(4), 200.0);
        s.execute("effect.apply", &json!({"effect": "distort.roughen", "ids": [b]})).unwrap();
        let shown = [a, b, c].map(|id| text(&s, id));
        s.execute("select.set", &json!({"ids": [b]})).unwrap();
        s.execute(command, &json!({})).unwrap();
        assert!(!is_frame(&s, b), "{command}: the frame is outlined");
        assert_eq!((text(&s, a), text(&s, c)), (shown[0].clone(), shown[2].clone()), "{command}: the other frames keep their text");
        assert_eq!(threads(&s), [[a, c]], "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(threads(&s), [[a, b, c]], "{command}: undo");
        assert_eq!([a, b, c].map(|id| text(&s, id)), shown, "{command}: undo");
    }
}

/// Object › Flatten Transparency outlines frames of threaded text with Convert All Text to
/// Outlines, and turns transparent frames into flat regions or an image: each such frame leaves
/// its thread with the text it shows, and the other frames keep the text they hold. Undo threads
/// the frames again. When the last frame is flattened, the frame before it takes the text it has
/// no room for.
#[test]
fn flattened_frames_leave_their_thread_with_their_text() {
    let cases = [(json!({"textToOutlines": true}), false), (json!({}), true), (json!({"balance": 0}), true)];
    for (options, transparent) in cases {
        for out in [&[0][..], &[1], &[2], &[0, 2]] {
            let case = format!("{options} {out:?}");
            let (mut s, frames) = three_frames(&TEXT.repeat(4), 200.0);
            let ids: Vec<u64> = out.iter().map(|k| frames[*k]).collect();
            if transparent {
                s.execute("transparency.set", &json!({"ids": ids, "opacity": 50})).unwrap();
            }
            let shown = frames.map(|id| text(&s, id));
            assert_eq!(shown.concat(), TEXT.repeat(4));
            let mut p = options.clone();
            p["ids"] = json!(ids);
            s.execute("object.flattenTransparency", &p).unwrap();
            let rest: Vec<u64> = frames.iter().copied().filter(|id| !ids.contains(id)).collect();
            for id in &ids {
                assert!(!is_frame(&s, *id), "{case}: frame {id} is flattened");
            }
            for (id, before) in frames.iter().zip(&shown).filter(|(id, _)| rest.contains(id)) {
                assert_eq!(text(&s, *id), *before, "{case}: frame {id} keeps its text");
            }
            assert_eq!(threads(&s), if rest.len() >= 2 { vec![rest] } else { vec![] }, "{case}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), [frames], "{case}: undo");
            assert_eq!(frames.map(|id| text(&s, id)), shown, "{case}: undo");
        }
    }
    let (mut s, [a, b, c]) = three_frames(&TEXT.repeat(12), 100.0);
    let shown = [a, b, c].map(|id| text(&s, id));
    let laid = {
        let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(c)) else { panic!("not area type") };
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t)
    };
    assert!(laid.overflow, "the last frame has more text than it shows");
    let end = laid.lines.last().map_or(0, |l| l.end);
    let hidden = shown[2][end..].trim_start_matches(' ');
    s.execute("object.flattenTransparency", &json!({"ids": [c], "textToOutlines": true})).unwrap();
    assert_eq!(text(&s, a), shown[0]);
    assert_eq!(text(&s, b), format!("{}{hidden}", shown[1]), "the frame before it keeps its text and takes the rest");
    assert_eq!(threads(&s), [[a, b]]);
}

/// A last frame whose ruby base crosses the visible boundary. Install it without reflowing,
/// as the last frame keeps all overflow even when a ruby base does not fit.
fn overflowing_frames_with_ruby(ruby: bool) -> (Session, [u64; 3]) {
    let (mut s, frames) = three_frames(&TEXT.repeat(12), 100.0);
    if ruby {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Some(NodeKind::Text(t)) = d.node_mut(NodeId(frames[2])).map(|n| &mut n.kind) else { panic!("not area type") };
        let len = t.plain_text().len();
        t.ruby = vec![
            vectorcraft_doc::RubySpan::new(0, 1, "shown"),
            vectorcraft_doc::RubySpan::new(1, len - 1, "crossing"),
            vectorcraft_doc::RubySpan::new(len - 1, len, "hidden"),
        ];
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let end = laid.lines.last().unwrap().end;
        assert!(1 < end && end < len - 1, "the ruby base crosses the rendered boundary");
    }
    (s, frames)
}

#[test]
fn copied_last_frame_keeps_the_text_it_renders_across_a_ruby_base() {
    let (s, [_, _, c]) = overflowing_frames_with_ruby(true);
    let d = &s.doc().unwrap().doc;
    let from = text_of(d, NodeId(c)).unwrap();
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), from);
    let end = laid.lines.last().unwrap().end;
    let mut cut = end;
    let plain = from.plain_text();
    while plain.as_bytes().get(cut) == Some(&b' ') {
        cut += 1;
    }
    if plain.as_bytes().get(cut) == Some(&b'\n') {
        cut += 1;
    }
    let mut art = d.node(NodeId(c)).unwrap().clone();
    keep_shown_text(d, &mut art);
    let NodeKind::Text(t) = &art.kind else { panic!("not area type") };
    assert_eq!(t.plain_text(), plain[..cut], "copy includes every rendered base character");
    assert_eq!(t.ruby, [from.ruby[0].clone(), vectorcraft_doc::RubySpan { end: cut, ..from.ruby[1].clone() }]);
    assert_eq!(vectorcraft_text::edit::copy_range(from, 0, cut).ruby, [from.ruby[0].clone()], "selections still require the whole base");
    let copied = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    assert_eq!(copied.ruby.len(), laid.ruby.len(), "shown readings survive extraction");
    for (a, b) in copied.ruby.iter().zip(&laid.ruby) {
        assert_eq!(a.outline, b.outline, "shown reading geometry stays intact");
    }
    assert_eq!(text(&s, c), plain, "copy leaves the story intact");

    let (mut s, [_, _, c]) = three_frames(&TEXT.repeat(12), 1.0);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = d.node_mut(NodeId(c)).map(|n| &mut n.kind) else { panic!("not area type") };
    for run in &mut t.runs {
        run.style.size *= 2.0;
    }
    let style = t.first_style();
    assert!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines.is_empty(), "no line fits");
    let mut art = d.node(NodeId(c)).unwrap().clone();
    keep_shown_text(d, &mut art);
    let NodeKind::Text(t) = &art.kind else { panic!("not area type") };
    assert!(t.plain_text().is_empty(), "no hidden base characters go into the copy");
    assert_eq!(t.first_style(), style, "an empty copy keeps its insertion style");
}

/// The text that does not fit a thread's last frame, which its outlines do not draw, stays in
/// the story: when the last frame is outlined, the frame before it takes that text after its
/// own.
#[test]
fn outlining_the_last_frame_keeps_the_text_it_has_no_room_for() {
    for ruby in [false, true] {
        let (mut s, [a, b, c]) = overflowing_frames_with_ruby(ruby);
        let shown = [a, b, c].map(|id| text(&s, id));
        let laid = {
            let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(c)) else { panic!("not area type") };
            vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t)
        };
        assert!(laid.overflow, "the last frame has more text than it shows");
        let end = laid.lines.last().map_or(0, |l| l.end);
        let hidden = shown[2][end..].trim_start_matches(' ');
        let before_ruby = text_of(&s.doc().unwrap().doc, NodeId(c)).unwrap().ruby.clone();
        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        s.execute("type.createOutlines", &json!({})).unwrap();
        assert_eq!(text(&s, a), shown[0]);
        assert_eq!(text(&s, b), format!("{}{hidden}", shown[1]), "the frame before it keeps its text and takes the rest");
        assert_eq!(threads(&s), [[a, b]]);
        if ruby {
            let d = &s.doc().unwrap().doc;
            let kept = vectorcraft_text::thread::story_ruby(&[text_of(d, NodeId(a)).unwrap(), text_of(d, NodeId(b)).unwrap()]);
            assert_eq!(kept.len(), 1, "only wholly hidden ruby returns to the story");
            assert_eq!(kept[0].text, "hidden");
            assert_eq!(kept[0].end, text(&s, a).len() + text(&s, b).len(), "hidden ruby is rebased to the surviving text");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!([a, b, c].map(|id| text(&s, id)), shown);
        assert_eq!(text_of(&s.doc().unwrap().doc, NodeId(c)).unwrap().ruby, before_ruby, "undo restores all readings");
    }
}

/// Object › Rasterize on frames of threaded text takes them out of their thread with the text
/// they show, which the image draws, and the other frames keep the text they hold. Undo threads
/// the frames again. When the last frame is rasterized, the frame before it takes the text it
/// has no room for.
#[test]
fn rasterized_frames_leave_their_thread_with_their_text() {
    for clip in [false, true] {
        for out in [&[0][..], &[1], &[2], &[0, 2]] {
            let case = format!("clippingMask {clip} {out:?}");
            let (mut s, frames) = three_frames(&TEXT.repeat(4), 200.0);
            let shown = frames.map(|id| text(&s, id));
            assert_eq!(shown.concat(), TEXT.repeat(4));
            let ids: Vec<u64> = out.iter().map(|k| frames[*k]).collect();
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            s.execute("object.rasterize", &json!({"ppi": 36, "clippingMask": clip})).unwrap();
            let rest: Vec<u64> = frames.iter().copied().filter(|id| !ids.contains(id)).collect();
            for id in &ids {
                assert!(!is_frame(&s, *id), "{case}: frame {id} is rasterized");
            }
            for (id, before) in frames.iter().zip(&shown).filter(|(id, _)| rest.contains(id)) {
                assert_eq!(text(&s, *id), *before, "{case}: frame {id} keeps its text");
            }
            assert_eq!(threads(&s), if rest.len() >= 2 { vec![rest] } else { vec![] }, "{case}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), [frames], "{case}: undo");
            assert_eq!(frames.map(|id| text(&s, id)), shown, "{case}: undo");
        }
    }
    let (mut s, [a, b, c]) = three_frames(&TEXT.repeat(12), 100.0);
    let shown = [a, b, c].map(|id| text(&s, id));
    let laid = {
        let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(c)) else { panic!("not area type") };
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t)
    };
    assert!(laid.overflow, "the last frame has more text than it shows");
    let end = laid.lines.last().map_or(0, |l| l.end);
    let hidden = shown[2][end..].trim_start_matches(' ');
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 36})).unwrap();
    assert_eq!(text(&s, a), shown[0]);
    assert_eq!(text(&s, b), format!("{}{hidden}", shown[1]), "the frame before it keeps its text and takes the rest");
    assert_eq!(threads(&s), [[a, b]]);
}

/// Frame `id`'s first line: whether its first paragraph continues from the frame before, where
/// its text starts from the frame's left edge, and how many list markers it starts with.
fn first_line(s: &Session, id: u64) -> (bool, f64, usize) {
    let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(id)) else { panic!("not area type") };
    let TextKind::Area { frame } = &t.kind else { panic!("not area type") };
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let l = &lay.lines[0];
    let x = lay.glyphs[l.glyph_start..l.glyph_end].iter().find(|g| g.len > 0).map_or(f64::NAN, |g| g.origin.x);
    let markers = lay.markers.iter().filter(|m| lay.glyphs[m.glyphs.start].line == 0).count();
    (t.first_para_continues, (x - frame.bounds().unwrap().x0 - 1e-9).round(), markers)
}

/// A paragraph's first-line indent and bullet belong to its first line, in the frame it starts
/// in: the frame it continues into starts at its left indent, without the bullet. Re-flowing,
/// saving and opening keep it, and so does a frame that Remove Threading or point type takes out of
/// its thread. In a copy of a frame and in a frame that gets the whole story, the first paragraph
/// has its first-line indent and bullet.
#[test]
fn a_paragraph_continued_into_the_next_frame_starts_it_without_its_first_line_indent_or_bullet() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "bullet"})).unwrap();
    assert_eq!((first_line(&s, a), first_line(&s, b)), ((false, 18.0, 1), (true, 18.0, 0)));
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "none", "leftIndent": 0, "firstLineIndent": 24})).unwrap();
    assert_eq!((first_line(&s, a), first_line(&s, b)), ((false, 24.0, 0), (true, 0.0, 0)));
    assert_eq!(format!("{}{}", text(&s, a), text(&s, b)), TEXT.repeat(4));
    // Typing re-flows the story and keeps it.
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": "NEW "})).unwrap();
    assert_eq!(first_line(&s, b), (true, 0.0, 0));
    // Saved and opened: a native file re-flows its threads, a restored document keeps its text.
    for name in ["thread.vectorcraft", "thread.eps"] {
        let bytes = if name.ends_with(".eps") {
            let r = s.execute("document.exportEps", &json!({})).unwrap();
            vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
        } else {
            vectorcraft_format::save(&s.doc().unwrap().doc, false)
        };
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
        assert_eq!(r["restored"], name.ends_with(".eps"), "{r}");
        assert_eq!(threads(&s), [[a, b]], "{name}");
        assert_eq!((first_line(&s, a), first_line(&s, b)), ((false, 24.0, 0), (true, 0.0, 0)), "{name}");
    }
    // A copy of the second frame is in no thread, and starts with the indent.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let copy = s.execute("edit.duplicate", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    assert_eq!((first_line(&s, b), first_line(&s, copy)), ((true, 0.0, 0), (false, 24.0, 0)));
    // …and so is a pasted one, and each copy's cached bounds and baselines are its own layout's.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let pasted = s.execute("edit.paste", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let dragged = s.execute("layer.move", &json!({"ids": [b], "target": a, "place": "above", "copy": true})).unwrap()["ids"][0].as_u64().unwrap();
    assert_eq!((first_line(&s, pasted), first_line(&s, dragged)), ((false, 24.0, 0), (false, 24.0, 0)));
    // Every text object in the document has the cached bounds and baselines of its own layout.
    let own_caches = |s: &Session, what: &str| {
        let mut texts = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                texts.push((n.id, t));
            }
        });
        for (id, t) in texts {
            let mut fresh = (**t).clone();
            refresh_bounds(&mut fresh);
            assert!(t.cached_bounds.is_some() && t.cached_bounds == fresh.cached_bounds, "{what}: {id:?}");
            assert_eq!(t.cached_baselines, fresh.cached_baselines, "{what}: {id:?}");
        }
    };
    own_caches(&s, "copies");
    // Release to Layers (Build), Release Opacity Mask, Edit Opacity Mask and Draw Inside copy the
    // frame too.
    let layer = s.doc().unwrap().doc.layer_containing(NodeId(b)).unwrap().0;
    s.execute("layer.releaseToLayers", &json!({"id": layer, "build": true})).unwrap();
    own_caches(&s, "Release to Layers (Build)");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [a, b]})).unwrap();
    s.execute("transparency.releaseOpacityMask", &json!({})).unwrap();
    own_caches(&s, "Release Opacity Mask");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id": a})).unwrap();
    own_caches(&s, "Edit Opacity Mask");
    s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
    for _ in 0..3 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 210, "y": 20, "width": 20, "height": 20})).unwrap();
    own_caches(&s, "Draw Inside");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "normal"})).unwrap();
    assert_eq!((threads(&s), first_line(&s, b)), (vec![vec![a, b]], (true, 0.0, 0)));
    // Remove Threading: each frame keeps its text, and its first line stays at the left indent.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("text.thread.remove", &json!({})).unwrap();
    assert_eq!(first_line(&s, b), (false, 0.0, 0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(first_line(&s, b), (true, 0.0, 0));
    // Released, the frame is empty and starts the next text typed into it as a paragraph.
    let continues = |s: &Session, id: u64| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.first_para_continues,
        _ => panic!("not text"),
    };
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert!(text(&s, b).is_empty() && !continues(&s, b));
    s.execute("edit.undo", &json!({})).unwrap();
    // With the first frame released, the second one holds the whole story and starts it.
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert!(threads(&s).is_empty() && text(&s, a).is_empty());
    assert_eq!(first_line(&s, b), (false, 24.0, 0));
    s.execute("edit.undo", &json!({})).unwrap();
    // Converted to point type, it is in no thread, and its first line starts where the frame's left
    // edge was.
    let left = frame_box(&s, b).x0;
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("type.convertToPointType", &json!({})).unwrap();
    assert!(!continues(&s, b));
    {
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(b)).unwrap().kind else { panic!("not text") };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let g = lay.glyphs.iter().find(|g| g.len > 0).unwrap();
        let x = (t.xf * g.origin).x - left;
        assert!(x.abs() < 1e-6, "{x}");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(first_line(&s, b), (true, 0.0, 0));
    // Text that ends the first frame with a paragraph break: the second frame starts a
    // paragraph, with its indent.
    let all = text(&s, a).len();
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": all, "insert": "Short line.\n".repeat(12)})).unwrap();
    assert!(text(&s, a).ends_with('\n'), "{:?}", text(&s, a));
    assert_eq!(first_line(&s, b), (false, 24.0, 0));
}

/// A frame pasted without the rest of its thread starts its paragraph with the first-line indent,
/// and Paste centers it so: an envelope is measured by the letters in it, which the indent moves.
#[test]
fn a_continued_frame_in_an_envelope_is_centered_with_the_indent_its_copy_has() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"width": 100, "height": 22});
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Alphabet Alphabet", "size": 12, "area": area})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "leftIndent": 0, "firstLineIndent": 24})).unwrap();
    assert_eq!(text(&s, b).trim(), "Alphabet", "setup: the second frame holds the second word");
    assert_eq!(first_line(&s, b), (true, 0.0, 0), "setup: its paragraph continues");
    let bounds = |s: &Session, id: u64| s.doc().unwrap().doc.bounds_of(&[NodeId(id)], true).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let made = s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 0})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [made]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let copy = s.execute("edit.paste", &json!({"dx": 0, "dy": 0})).unwrap()["ids"][0].as_u64().unwrap();
    let moved = bounds(&s, copy).center() - bounds(&s, made).center();
    assert!(moved.x > 20.0, "CONTROL: the indent moves the letters of the copy: {moved:?}");
    let copy = s.execute("edit.paste", &json!({"center": [300, 200]})).unwrap()["ids"][0].as_u64().unwrap();
    let center = bounds(&s, copy).center();
    assert!((center - craft_geom::Point::new(300.0, 200.0)).hypot() < 1e-6, "{center:?}");
}

/// A thread copied whole, but without the object it wraps around, flows again as it is pasted: the first frame takes
/// back the words that the wrap object sent on to the second, and an envelope around the second frame is measured by
/// the letters left in it. Paste centers the frames as they are then, in one undo step.
#[test]
fn a_thread_copied_without_its_wrap_object_is_centered_as_it_flows_alone() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"width": 200, "height": 22});
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Alphabet ".repeat(5), "size": 12, "area": area})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 300, "y": 10, "width": 150, "height": 40})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let words = |s: &Session| [a, b].map(|id| text(s, id).split_whitespace().count());
    let [alone, _] = words(&s);
    let wrap = new_id(s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 150, "height": 50})).unwrap());
    s.execute("object.textWrap.make", &json!({"ids": [wrap], "offset": 0})).unwrap();
    assert!(words(&s)[0] < alone, "setup: the wrap object sends words on to the second frame");
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let made = new_id(s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 0})).unwrap());
    s.execute("select.set", &json!({"ids": [a, made]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let paste = |s: &mut Session, params: Value| -> craft_geom::Rect {
        let ids = s.execute("edit.paste", &params).unwrap()["ids"].clone();
        let ids: Vec<NodeId> = ids.as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
        assert_eq!(ids.len(), 2);
        s.doc().unwrap().doc.bounds_of(&ids, true).unwrap()
    };
    let source = s.doc().unwrap().doc.bounds_of(&[NodeId(a), NodeId(made)], true).unwrap();
    let copied = paste(&mut s, json!({"dx": 0, "dy": 0}));
    assert_eq!(threads(&s).len(), 2, "setup: the copies are a thread");
    assert!((copied.center() - source.center()).hypot() > 1.0, "CONTROL: the copies have another box: {copied:?} from {source:?}");
    let steps = s.doc().unwrap().history.undo.len();
    let centered = paste(&mut s, json!({"center": [300, 200]}));
    assert!((centered.center() - craft_geom::Point::new(300.0, 200.0)).hypot() < 1e-6, "{centered:?}");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
}

/// When Create Outlines takes frames out of a thread, each frame that stays keeps the text it holds
/// and its first line where it is. One that now starts its thread or is in no thread starts a
/// paragraph without a first-line indent; a frame after one that ends inside the paragraph still
/// continues it. Undo marks the frames again.
#[test]
fn a_frame_keeps_its_text_and_its_first_line_after_outlining_other_frames() {
    for (out, want) in [
        (&[0][..], [None, Some(false), Some(true)]),
        (&[0, 2], [None, Some(false), None]),
        (&[1], [Some(false), None, Some(true)]),
        (&[2], [Some(false), Some(true), None]),
    ] {
        let (mut s, frames) = three_frames(&TEXT.repeat(4), 200.0);
        s.execute("text.setFormat", &json!({"ids": frames, "leftIndent": 0, "firstLineIndent": 24})).unwrap();
        let before = frames.map(|id| first_line(&s, id));
        assert_eq!(before, [(false, 24.0, 0), (true, 0.0, 0), (true, 0.0, 0)], "{out:?}");
        let shown = frames.map(|id| text(&s, id));
        assert_eq!(shown.concat(), TEXT.repeat(4), "{out:?}: the last frame has room for the rest");
        let ids: Vec<u64> = out.iter().map(|k| frames[*k]).collect();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("type.createOutlines", &json!({})).unwrap();
        let now = [0, 1, 2].map(|k| want[k].map(|_| (first_line(&s, frames[k]), text(&s, frames[k]))));
        let kept = [(0, 24.0), (1, 0.0), (2, 0.0)].map(|(k, x)| want[k].map(|continues| ((continues, x, 0), shown[k].clone())));
        assert_eq!(now, kept, "{out:?}: the first line and the text of each frame that stays");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(frames.map(|id| first_line(&s, id)), before, "{out:?}: undo");
    }
}

/// A line of type as it is drawn.
#[derive(Debug, PartialEq)]
struct DrawnLine {
    /// Its characters without the white space at its end.
    text: String,
    /// Where its first character starts across the page.
    x: Option<f64>,
    /// Its list marker and where that starts across the page.
    marker: Option<(String, f64)>,
}

/// The lines of type object `id`, area or point type.
fn drawn_lines(s: &Session, id: u64) -> Vec<DrawnLine> {
    let t = type_object(s, id);
    let (text, lay) = (t.plain_text(), vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t));
    let across = |g: &vectorcraft_text::PositionedGlyph| ((t.xf * g.origin).x * 1e3).round() / 1e3;
    let line = |(k, l): (usize, &vectorcraft_text::LineInfo)| {
        let first = lay.glyphs.iter().filter(|g| g.line == k && g.len > 0).min_by_key(|g| g.byte);
        let marker = lay.markers.iter().map(|m| (m, &lay.glyphs[m.glyphs.start])).find(|(_, g)| g.line == k);
        DrawnLine {
            text: text[l.start..l.end].trim_end().to_string(),
            x: first.map(across),
            marker: marker.map(|(m, g)| (m.text.clone(), across(g))),
        }
    };
    lay.lines.iter().enumerate().map(line).collect()
}

/// The params `changes` of `document.patch` with the base it names: the document as it is now.
fn based(s: &mut Session, mut changes: Value) -> Value {
    let base = s.execute("document.inspect", &json!({})).unwrap();
    for key in ["uid", "revision", "identity"] {
        changes[key] = base[key].clone();
    }
    changes
}

/// The markers of numbered paragraphs that count from `from` to `to`.
fn counted(from: u32, to: u32) -> Vec<String> {
    (from..=to).map(|n| format!("{n}.")).collect()
}

/// When a frame leaves its thread, every line of the frames that are still type stays where it is across
/// the page, with its text and its list number: a line that goes on from another frame gets no number and
/// no first-line indent, and the numbers after it count on. One undo threads the frames again.
#[test]
fn the_lines_of_a_thread_stay_as_they_are_when_a_frame_leaves_it() {
    // Each paragraph is five lines of four words. The first frame has room for four lines, the second for two.
    let paragraph = ["word"; 20].join(" ");
    let story = [paragraph.as_str(); 4].join("\n");
    for (mut look, justify, numbers) in [
        (json!({"list": "number"}), "left", ["1.", "2.", "3. 4."]),
        (json!({"list": "number", "listLevel": 2}), "left", ["1.", "2.", "3. 1."]),
        (json!({"list": "number", "direction": "rightToLeft"}), "right", ["1.", "2.", "3. 4."]),
        (json!({"leftIndent": 18, "firstLineIndent": 12}), "left", ["", "", ""]),
    ] {
        let (mut s, frames) = three_frames(&story, 280.0);
        let [a, b, c] = frames;
        look["ids"] = json!(frames);
        s.execute("text.setFormat", &look).unwrap();
        s.execute("text.setStyle", &json!({"ids": frames, "justify": justify})).unwrap();
        if look["listLevel"] == 2 {
            // The last paragraph is at the first level, which has a count of its own.
            let end = text(&s, c).len();
            s.execute("text.setFormat", &json!({"ids": [c], "start": end, "end": end, "listLevel": 1})).unwrap();
        }
        assert_eq!(frames.map(|id| marker_texts(&s, id).join(" ")), numbers, "{look}");
        assert_eq!(frames.map(|id| marked(&s.doc().unwrap().doc, NodeId(id))), [false, true, true], "{look}");
        let lines = frames.map(|id| drawn_lines(&s, id));
        assert_eq!(lines.each_ref().map(Vec::len), [4, 2, 14], "{look}");

        // The selected frame, the command, its params and the threads left.
        for (frame, command, params, left) in [
            (b, "text.thread.remove", json!({}), vec![]),
            (a, "type.convertToPointType", json!({}), vec![[b, c]]),
            (b, "type.convertToPointType", json!({}), vec![[a, c]]),
            (c, "type.convertToPointType", json!({}), vec![[a, b]]),
            (a, "type.createOutlines", json!({}), vec![[b, c]]),
            (b, "type.createOutlines", json!({}), vec![[a, c]]),
            (a, "text.thread.setNeighbor", json!({"id": a, "side": "next", "neighbor": null}), vec![[b, c]]),
            (c, "text.thread.setNeighbor", json!({"id": c, "side": "previous", "neighbor": null}), vec![[a, b]]),
            (b, "document.patch", json!({"threads": [[b, c]]}), vec![[b, c]]),
            (b, "document.patch", json!({"threads": [[b]]}), vec![[a, c]]),
        ] {
            let case = format!("{command} {params} on frame {frame} of {look}");
            s.execute("select.set", &json!({"ids": [frame]})).unwrap();
            let params = if command == "document.patch" { based(&mut s, params) } else { params };
            s.execute(command, &params).unwrap();
            assert_eq!(threads(&s), left, "{case}");
            for (id, before) in frames.iter().zip(&lines) {
                let outlined = command == "type.createOutlines" && *id == frame;
                let is_type = matches!(s.doc().unwrap().doc.node(NodeId(*id)).map(|n| &n.kind), Some(NodeKind::Text(_)));
                assert_eq!(is_type, !outlined, "{case}: frame {id}");
                if is_type {
                    assert_eq!(&drawn_lines(&s, *id), before, "{case}: frame {id}");
                }
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), [frames], "{case}: undo");
            assert_eq!(frames.map(|id| drawn_lines(&s, id)), lines, "{case}: undo");
        }
    }
}

/// A frame that starts with a whole paragraph keeps the attributes of its paragraphs, the list and the
/// first-line indent included, when Remove Threading takes it out of its thread. The number that its first
/// paragraph shows there is the start number of that paragraph from then on.
#[test]
fn a_frame_that_starts_a_paragraph_keeps_its_attributes_without_its_thread() {
    let (mut s, frames) = three_frames(&"Short line.\n".repeat(12), 200.0);
    s.execute("text.setFormat", &json!({"ids": frames, "list": "number", "firstLineIndent": 24})).unwrap();
    // A frame's paragraphs without their start numbers, and its lines.
    let look = |s: &Session, id: u64| {
        let mut paras = type_object(s, id).paragraph_styles();
        for para in &mut paras {
            para.list = para.list.map(|list| list.starting_at(None));
        }
        (paras, drawn_lines(s, id))
    };
    let starts = |s: &Session, id: u64| type_object(s, id).paragraph_styles().iter().filter_map(|para| para.list?.start).collect::<Vec<_>>();
    assert_eq!(frames.map(|id| marker_texts(&s, id)), [counted(1, 4), counted(5, 6), counted(7, 12)]);
    let before = frames.map(|id| look(&s, id));
    s.execute("select.set", &json!({"ids": [frames[1]]})).unwrap();
    s.execute("text.thread.remove", &json!({})).unwrap();
    assert!(threads(&s).is_empty());
    assert_eq!(frames.map(|id| look(&s, id)), before);
    assert_eq!(frames.map(|id| starts(&s, id)), [vec![], vec![5], vec![7]]);
}

/// Frames threaded in another order are a new story, whose numbers count from 1. The frame left out of it
/// keeps its numbers.
#[test]
fn frames_threaded_in_another_order_count_from_1() {
    let (mut s, [a, b, c]) = three_frames(&"Item\n".repeat(12), 200.0);
    s.execute("text.setFormat", &json!({"ids": [a, b, c], "list": "number"})).unwrap();
    assert_eq!([a, b, c].map(|id| marker_texts(&s, id)), [counted(1, 4), counted(5, 6), counted(7, 12)]);
    let patch = based(&mut s, json!({"threads": [[c, b]]}));
    s.execute("document.patch", &patch).unwrap();
    assert_eq!(threads(&s), [[c, b]]);
    assert_eq!([a, b, c].map(|id| marker_texts(&s, id)), [counted(1, 4), vec![], counted(1, 8)]);
}

/// The node of type object `id` after `change`, for the `replace` list of `document.patch`.
fn changed_type(s: &Session, id: u64, change: fn(&mut TextObject)) -> Value {
    let mut node = s.doc().unwrap().doc.node(NodeId(id)).unwrap().clone();
    let NodeKind::Text(t) = &mut node.kind else { panic!("{id} is not type") };
    change(t);
    serde_json::to_value(&node).unwrap()
}

/// The empty paragraph that a frame ends with is the one that the next frame starts. When a patch indents it and
/// takes the next frame out of the thread, or makes point type of that frame, the last frame keeps its
/// paragraphs as they are.
#[test]
fn a_patch_that_indents_an_empty_last_paragraph_keeps_the_frame_after_the_one_it_takes_out() {
    for (taken_out, as_point_type, shared) in [(false, false, 30.0), (true, false, 0.0), (false, true, 0.0)] {
        let case = format!("taken out {taken_out}, point type {as_point_type}");
        let (mut s, frames) = three_frames(&"Item\n".repeat(12), 200.0);
        let [a, b, c] = frames;
        let mut replace = vec![changed_type(&s, a, |t| {
            let end = t.paragraph_count();
            t.edit_paras(Some(end - 1..end), |para| para.left_indent = 30.0);
        })];
        if as_point_type {
            replace.push(changed_type(&s, b, |t| t.kind = TextKind::Point));
        }
        let lists = if taken_out { vec![[b]] } else { vec![] };
        let patch = based(&mut s, json!({"replace": replace, "threads": lists}));
        s.execute("document.patch", &patch).unwrap();
        let left = if taken_out || as_point_type { vec![a, c] } else { vec![a, b, c] };
        assert_eq!(threads(&s), [left], "{case}");
        let indents = frames.map(|id| type_object(&s, id).paragraph_styles().iter().map(|para| para.left_indent).collect::<Vec<_>>());
        assert_eq!(indents, [vec![0.0, 0.0, 0.0, 0.0, shared], vec![shared, 0.0, 0.0], vec![0.0; 7]], "{case}");
    }
}

/// The numbers of a frame count on from the text that a patch gives the frame before it, when the same patch
/// lists the thread again, takes the last frame out of it, or makes point type of that frame.
#[test]
fn numbers_count_on_from_a_frame_that_the_same_patch_edits() {
    for (listed, last) in [(Some(3), counted(7, 13)), (Some(2), counted(7, 12)), (None, counted(7, 12))] {
        let (mut s, frames) = three_frames(&"Item\n".repeat(12), 200.0);
        let [a, _, c] = frames;
        s.execute("text.setFormat", &json!({"ids": frames, "list": "number"})).unwrap();
        let mut replace = vec![changed_type(&s, a, |t| t.runs[0].text.push_str("Item\n"))];
        if listed.is_none() {
            replace.push(changed_type(&s, c, |t| t.kind = TextKind::Point));
        }
        let lists: Vec<&[u64]> = listed.iter().map(|n| &frames[..*n]).collect();
        let patch = based(&mut s, json!({"replace": replace, "threads": lists}));
        s.execute("document.patch", &patch).unwrap();
        assert_eq!(threads(&s), [&frames[..listed.unwrap_or(2)]], "{listed:?}");
        assert_eq!(frames.map(|id| marker_texts(&s, id)), [counted(1, 4), counted(5, 6), last], "{listed:?}");
    }
}

/// `story` threaded through area type frames side by side, 150 points wide and as high as `heights`. A frame with no
/// room for a line stays empty.
fn threaded_through(story: &str, heights: &[u32]) -> (Session, Vec<u64>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 1000, "height": 300})).unwrap();
    let mut ids: Vec<u64> = vec![];
    for (i, height) in heights.iter().enumerate() {
        let (x, text) = (10 + 190 * i, if i == 0 { story } else { "" });
        let area = json!({"x": x, "y": 10, "text": text, "area": {"width": 150, "height": height}});
        let id = new_id(s.execute("text.create", &area).unwrap());
        if let Some(from) = ids.last() {
            s.execute("text.thread.add", &json!({"from": from, "to": id})).unwrap();
        }
        ids.push(id);
    }
    assert_eq!(threads(&s), [ids.clone()]);
    (s, ids)
}

/// A paragraph that two frames hold takes the attributes that a patch gives it in one of them. When that takes it out
/// of its list, and the same patch takes a later frame without numbers out of the thread or makes point type of it, the
/// frames before that one count as the story now does, and the frame after it keeps the numbers it shows.
#[test]
fn a_frame_after_a_cut_keeps_its_numbers_when_the_patch_takes_a_shared_paragraph_out_of_its_list() {
    fn leave_list(para: &mut ParaStyle) {
        para.left_indent = para.laid_out_left_indent();
        para.list = None;
    }
    let first: fn(&mut TextObject) = |t| t.edit_paras(Some(0..1), leave_list);
    let last: fn(&mut TextObject) = |t| {
        let end = t.paragraph_count();
        t.edit_paras(Some(end - 1..end), leave_list);
    };
    let words = |count: usize| vec!["word"; count].join(" ");
    // Four words fill a line of a list, and 20 points of height hold a line.
    let of_four = [words(20), words(12), "Third\nFourth".into()].join("\n");
    for (story, heights, restyled, change, before, after) in [
        // The second frame ends the first paragraph, and the third one ends the second paragraph.
        (
            of_four.clone(),
            vec![60, 40, 40, 100],
            1,
            first,
            vec![counted(1, 1), counted(2, 2), vec![], counted(3, 4)],
            vec![vec![], counted(1, 1), vec![], counted(3, 4)],
        ),
        // The first frame ends with a break, and the third one ends the third paragraph.
        (
            [words(16), format!("Second\n{}", words(12)), "Fourth\nFifth".into()].join("\n"),
            vec![60, 40, 40, 100],
            0,
            last,
            vec![counted(1, 1), counted(2, 3), vec![], counted(4, 5)],
            vec![counted(1, 1), counted(1, 1), vec![], counted(4, 5)],
        ),
        // The second frame has no room for a line, and the third one ends the first paragraph.
        (
            of_four,
            vec![60, 5, 40, 40, 100],
            1,
            first,
            vec![counted(1, 1), vec![], counted(2, 2), vec![], counted(3, 4)],
            vec![vec![], vec![], counted(1, 1), vec![], counted(3, 4)],
        ),
    ] {
        for as_point_type in [false, true] {
            let case = format!("heights {heights:?}, frame {restyled}, point type {as_point_type}");
            let (mut s, frames) = threaded_through(&story, &heights);
            s.execute("text.setFormat", &json!({"ids": frames, "list": "number"})).unwrap();
            let markers = |s: &Session| frames.iter().map(|id| marker_texts(s, *id)).collect::<Vec<_>>();
            assert_eq!(markers(&s), before, "{case}");
            let mut staying = frames.clone();
            let cut = staying.remove(frames.len() - 2);
            let mut replace = vec![changed_type(&s, frames[restyled], change)];
            if as_point_type {
                replace.push(changed_type(&s, cut, |t| t.kind = TextKind::Point));
            }
            let lists = if as_point_type { vec![] } else { vec![[cut]] };
            let patch = based(&mut s, json!({"replace": replace, "threads": lists}));
            s.execute("document.patch", &patch).unwrap();
            assert_eq!(threads(&s), [staying], "{case}");
            assert_eq!(markers(&s), after, "{case}");
        }
    }
}

/// When a patch puts a paragraph that several frames hold in another paragraph style in one of them, the characters of
/// the next frame follow that style. The same patch takes the third frame out of the thread, or makes point type of it,
/// and the frame after that one keeps its style.
#[test]
fn characters_follow_the_style_that_a_patch_gives_a_shared_paragraph_while_a_frame_leaves() {
    for as_point_type in [false, true] {
        let (mut s, frames) = threaded_through(&["word"; 44].join(" "), &[60, 40, 40, 100]);
        s.execute("paraStyle.new", &json!({"name": "Marked", "attrs": {}, "charAttrs": {"underline": true}})).unwrap();
        // The style and the underline of the characters in each frame.
        let looks = |s: &Session| {
            let look = |id: &u64| {
                let t = type_object(s, *id);
                let words = t.runs.iter().filter(|run| !run.text.trim().is_empty());
                (t.para.style_name.clone(), words.map(|run| run.style.underline).collect::<Vec<_>>())
            };
            frames.iter().map(look).collect::<Vec<_>>()
        };
        let plain = (None, vec![false]);
        assert_eq!(looks(&s), vec![plain.clone(); 4], "point type {as_point_type}");
        let mut replace = vec![changed_type(&s, frames[0], |t| {
            t.edit_paras(None, |para| para.style_name = Some("Marked".into()));
            t.runs.iter_mut().for_each(|run| run.style.underline = true);
        })];
        if as_point_type {
            replace.push(changed_type(&s, frames[2], |t| t.kind = TextKind::Point));
        }
        let lists = if as_point_type { vec![] } else { vec![[frames[2]]] };
        let patch = based(&mut s, json!({"replace": replace, "threads": lists}));
        s.execute("document.patch", &patch).unwrap();
        assert_eq!(threads(&s), [[frames[0], frames[1], frames[3]]], "point type {as_point_type}");
        let marked = (Some("Marked".to_owned()), vec![true]);
        assert_eq!(looks(&s), [marked.clone(), marked, plain.clone(), plain], "point type {as_point_type}");
    }
}

/// A patch gives a shared paragraph a style with larger characters in the first frame, sets Auto Size on the second
/// frame and takes the third one out of the thread. The second frame is fitted once, to the text that the patch gives
/// it, and not again to the larger characters that it takes from the thread.
#[test]
fn a_frame_with_auto_size_is_not_fitted_to_the_style_that_the_same_patch_gives_a_shared_paragraph() {
    let (mut s, frames) = threaded_through(&["word"; 44].join(" "), &[60, 40, 40, 100]);
    s.execute("paraStyle.new", &json!({"name": "Large", "attrs": {}, "charAttrs": {"size": 16.0}})).unwrap();
    let height = |t: &TextObject| {
        let TextKind::Area { frame } = &t.kind else { panic!("not area type") };
        frame.bounds().unwrap().height()
    };
    let mut fitted = type_object(&s, frames[1]).clone();
    assert!((height(&fitted) - 40.0).abs() < 1e-6, "{}", height(&fitted));
    fitted.area.fit = vectorcraft_doc::AreaFit::AutoHeight;
    refresh_bounds(&mut fitted);
    assert!(height(&fitted) < 39.0, "the text leaves room in the frame: {}", height(&fitted));
    let replace = [
        changed_type(&s, frames[0], |t| {
            t.edit_paras(None, |para| para.style_name = Some("Large".into()));
            t.runs.iter_mut().for_each(|run| run.style.size = 16.0);
        }),
        changed_type(&s, frames[1], |t| t.area.fit = vectorcraft_doc::AreaFit::AutoHeight),
    ];
    let patch = based(&mut s, json!({"replace": replace, "threads": [[frames[2]]]}));
    s.execute("document.patch", &patch).unwrap();
    assert_eq!(threads(&s), [[frames[0], frames[1], frames[3]]]);
    let second = type_object(&s, frames[1]);
    assert_eq!((second.para.style_name.as_deref(), second.runs[0].style.size), (Some("Large"), 16.0));
    assert_eq!(second.area.fit, vectorcraft_doc::AreaFit::None);
    assert!((height(second) - height(&fitted)).abs() < 1e-6, "{} and {}", height(second), height(&fitted));
}

/// A frame that is the only one left of its thread, because the same patch takes one frame out and makes point type of
/// the other, keeps the Auto Size that the patch gives it.
#[test]
fn a_frame_that_a_patch_leaves_alone_keeps_the_auto_size_it_gets() {
    let (mut s, frames) = threaded_through(&["word"; 44].join(" "), &[60, 40, 100]);
    let replace = [
        changed_type(&s, frames[0], |t| t.area.fit = vectorcraft_doc::AreaFit::AutoHeight),
        changed_type(&s, frames[1], |t| t.kind = TextKind::Point),
    ];
    let patch = based(&mut s, json!({"replace": replace, "threads": [[frames[2]]]}));
    s.execute("document.patch", &patch).unwrap();
    assert!(threads(&s).is_empty(), "{:?}", threads(&s));
    assert_eq!(type_object(&s, frames[0]).area.fit, vectorcraft_doc::AreaFit::AutoHeight);
}

/// A frame that starts its own paragraph keeps it when the frame between it and an open paragraph leaves.
#[test]
fn a_frame_that_starts_a_paragraph_keeps_its_break_when_the_middle_frame_leaves() {
    for (words, forced, continues) in [(20, false, false), (20, true, false), (24, false, true)] {
        // The first paragraph takes one line. The second takes five or six lines of four words each.
        let mut second = vec!["word"; words].join(" ");
        if forced {
            second.replace_range(59..60, "\u{2028}");
        }
        let story = format!("First\n{second}\nThird\nFourth");
        let (mut s, frames @ [a, b, c]) = three_frames(&story, 200.0);
        s.execute("text.setFormat", &json!({"ids": frames, "list": "number"})).unwrap();
        if !continues {
            s.execute("text.setFormat", &json!({"ids": [c], "start": 0, "end": 0, "leftIndent": 7, "firstLineIndent": 3})).unwrap();
        }
        let before = frames.map(|id| text(&s, id));
        let markers = frames.map(|id| marker_texts(&s, id));
        let lines = frames.map(|id| drawn_lines(&s, id));
        assert_eq!(lines.each_ref().map(Vec::len), [4, 2, if continues { 3 } else { 2 }]);
        assert!(!before[0].ends_with('\n'));
        assert_eq!(before[0].ends_with('\u{2028}'), forced);
        assert_eq!(before[1].ends_with('\n'), !continues);
        assert!(type_object(&s, b).first_para_continues);
        assert_eq!(type_object(&s, c).first_para_continues, continues);
        assert_eq!(markers, [counted(1, 2), vec![], counted(3, 4)]);
        let styles = |s: &Session| {
            let mut paras = type_object(s, c).paragraph_styles();
            for p in &mut paras {
                p.list = p.list.map(|list| list.starting_at(None));
            }
            paras
        };
        let c_styles = styles(&s);
        let a_text = if continues { before[0].clone() } else { format!("{}\n", before[0]) };

        for command in ["type.convertToPointType", "type.createOutlines", "document.patch"] {
            s.execute("select.set", &json!({"ids": [b]})).unwrap();
            let params = if command == "document.patch" { based(&mut s, json!({"threads": [[b]]})) } else { json!({}) };
            s.execute(command, &params).unwrap();
            let case = format!("{command}, forced {forced}, continues {continues}");
            assert_eq!(threads(&s), [[a, c]], "{case}");
            assert_eq!(text(&s, a), a_text, "{case}");
            assert_eq!(drawn_lines(&s, a), lines[0], "{case}");
            if !continues {
                assert_eq!(text(&s, c), before[2], "{case}");
                assert_eq!(marker_texts(&s, c), markers[2], "{case}");
                assert_eq!(drawn_lines(&s, c), lines[2], "{case}");
                assert_eq!(styles(&s), c_styles, "{case}");
                assert!(!type_object(&s, c).first_para_continues, "{case}");
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), [frames], "{case}, undo");
            assert_eq!(frames.map(|id| text(&s, id)), before, "{case}, undo");
            assert_eq!(frames.map(|id| marker_texts(&s, id)), markers, "{case}, undo");
        }
    }
}

/// Continued paragraphs join across a removed frame only if their paragraph attributes match.
#[test]
fn continued_paragraphs_join_only_with_matching_attributes_when_the_middle_frame_leaves() {
    let second = ["word"; 16].join(" ");
    let third = ["word"; 8].join(" ");
    let story = format!("First\n{second}\n{third}\nFourth");
    for left_indent in [0, 30] {
        let (mut s, frames @ [a, b, c]) = three_frames(&story, 200.0);
        s.execute("text.setFormat", &json!({"ids": frames, "list": "number"})).unwrap();
        if left_indent != 0 {
            let start = text(&s, b).find('\n').unwrap() + 1;
            s.execute("text.setFormat", &json!({"ids": [b], "start": start, "end": start + 1, "leftIndent": left_indent})).unwrap();
        }
        let before = frames.map(|id| text(&s, id));
        let markers = frames.map(|id| marker_texts(&s, id));
        let lines = frames.map(|id| drawn_lines(&s, id));
        assert_eq!(lines.each_ref().map(Vec::len), [4, 2, 2]);
        assert_eq!(frames.map(|id| type_object(&s, id).first_para_continues), [false, true, true]);
        assert!(!before[0].ends_with('\n'));
        assert!(before[1].contains('\n') && !before[1].ends_with('\n'));
        let a_paras = type_object(&s, a).paragraph_styles();
        let expected_indent = if left_indent == 0 { a_paras.last().unwrap().left_indent } else { f64::from(left_indent) };
        assert_eq!(type_object(&s, c).paragraph_styles()[0].left_indent, expected_indent);
        assert_eq!(markers, [counted(1, 2), counted(3, 3), counted(4, 4)]);
        let a_text = if left_indent == 0 { before[0].clone() } else { format!("{}\n", before[0]) };

        for command in ["type.convertToPointType", "type.createOutlines", "document.patch"] {
            let case = format!("{command}, left indent {left_indent}");
            s.execute("select.set", &json!({"ids": [b]})).unwrap();
            let params = if command == "document.patch" { based(&mut s, json!({"threads": [[b]]})) } else { json!({}) };
            s.execute(command, &params).unwrap();
            assert_eq!(threads(&s), [[a, c]], "{case}");
            assert_eq!(text(&s, a), a_text, "{case}");
            assert_eq!(drawn_lines(&s, c), lines[2], "{case}");
            assert_eq!(marker_texts(&s, c), markers[2], "{case}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), [frames], "{case}: undo");
            assert_eq!(frames.map(|id| text(&s, id)), before, "{case}: undo");
            assert_eq!(frames.map(|id| marker_texts(&s, id)), markers, "{case}: undo");
        }
    }
}

/// The largest number that a paragraph can be given is 999,999,999. One that shows a larger number in its thread
/// gets that one when its frame leaves the thread, and the paragraph after it counts on.
#[test]
fn a_number_past_the_largest_start_number_becomes_the_largest_one() {
    let (mut s, [a, b, c]) = three_frames(&"Item\n".repeat(12), 200.0);
    s.execute("text.setFormat", &json!({"ids": [a, b, c], "list": "number"})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a], "start": 0, "end": 0, "startNumber": 999_999_996})).unwrap();
    assert_eq!(marker_texts(&s, b), ["1000000000.", "1000000001."]);
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("text.thread.remove", &json!({})).unwrap();
    assert_eq!(marker_texts(&s, b), ["999999999.", "1000000000."]);
}

/// The indents of a right-to-left list paragraph are mirrored in horizontal type only. There they change places in
/// the part of such a paragraph that Remove Threading leaves without the list.
#[test]
fn the_indents_of_a_right_to_left_list_paragraph_change_places_in_horizontal_type_only() {
    for (vertical, indents) in [(false, (0.0, 18.0)), (true, (18.0, 0.0))] {
        let (mut s, frames) = three_frames(&["word"; 80].join(" "), 200.0);
        let b = frames[1];
        s.execute("select.set", &json!({"ids": frames})).unwrap();
        if vertical {
            s.execute("type.orientation.vertical", &json!({})).unwrap();
        }
        s.execute("text.setFormat", &json!({"ids": frames, "list": "number", "direction": "rightToLeft"})).unwrap();
        assert!(marked(&s.doc().unwrap().doc, NodeId(b)) && !text(&s, b).is_empty(), "vertical {vertical}: the paragraph goes on");
        s.execute("text.thread.remove", &json!({})).unwrap();
        let para = type_object(&s, b).para_at(0);
        assert_eq!((para.left_indent, para.right_indent), indents, "vertical {vertical}");
        assert_eq!((para.first_line_indent, para.list), (0.0, None), "vertical {vertical}");
    }
}

/// Whether frame `id` of `d` is marked as continuing a paragraph.
fn marked(d: &Document, id: NodeId) -> bool {
    text_of(d, id).unwrap().first_para_continues
}

/// The marks of `thread`'s frames, each found from the frames before it: a frame continues a
/// paragraph when the last of them with text does not end with a paragraph break. A frame left
/// alone continues nothing.
fn marks_by_scan(d: &Document, thread: &[NodeId]) -> Vec<bool> {
    (0..thread.len())
        .map(|k| {
            thread.len() >= 2
                && thread[..k]
                    .iter()
                    .rev()
                    .map(|id| text_of(d, *id).unwrap().plain_text())
                    .find(|t| !t.is_empty())
                    .is_some_and(|t| !t.ends_with('\n'))
        })
        .collect()
}

/// When frames leave their threads (from the start, the middle or the end of a thread, outlined or
/// with their type under a new id, leaving a thread with one frame), each frame that stays takes
/// the mark found from the frames before it, and a thread that lost no frame keeps its marks.
#[test]
fn frames_that_stay_after_others_leave_their_threads_take_the_marks_of_their_place() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let mut frame = |text: &str| {
        NodeId(new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": text, "area": {"width": 150, "height": 60}})).unwrap()))
    };
    let [a1, a2, a3, a4, a5] = ["One", "", "Two\n", "Three", "Four"].map(&mut frame);
    let [b1, b2] = ["Alpha", "Beta"].map(&mut frame);
    let [c1, c2] = ["x", "y"].map(&mut frame);
    let [d1, d2, d3, d4] = ["M", "N\n", "O", "P"].map(&mut frame);
    let rect = NodeId(new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 400, "width": 20, "height": 20})).unwrap()));
    let mut d = (*s.doc().unwrap().doc).clone();
    d.text_threads = vec![vec![a1, a2, a3, a4, a5], vec![b1, b2], vec![c1, c2], vec![d1, d2, d3, d4]];
    // Every mark is the opposite of what it becomes, or (in the thread that loses no frame) wrong.
    for id in [a1, a2, a3, a4, a5, b1, b2, c1, d1, d2, d3, d4] {
        if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
            t.first_para_continues = true;
        }
    }
    let shown: Vec<(NodeId, String)> = d.text_threads.iter().flatten().map(|id| (*id, text_of(&d, *id).unwrap().plain_text())).collect();
    let was = frames(&d);
    // a1, b2 and d3 become a rectangle; a4 becomes a group holding its type under a new id.
    let outline = d.node(rect).unwrap().kind.clone();
    for id in [a1, b2, d3] {
        d.node_mut(id).unwrap().kind = outline.clone();
    }
    let mut kept = d.node(a4).unwrap().clone();
    kept.id = d.alloc_id();
    let new_a4 = kept.id;
    let layer = d.parent_of(a4);
    d.remove(a4).unwrap();
    d.insert(layer, usize::MAX, Node::group(a4, vec![std::sync::Arc::new(kept)])).unwrap();
    leave_threads(&mut d, &was);
    assert_eq!(d.text_threads, vec![vec![a2, a3, new_a4, a5], vec![c1, c2], vec![d1, d2, d4]]);
    for thread in [&[a2, a3, new_a4, a5][..], &[b1], &[d1, d2, d4]] {
        let want = marks_by_scan(&d, thread);
        assert_eq!(thread.iter().map(|id| marked(&d, *id)).collect::<Vec<_>>(), want, "{thread:?}");
    }
    assert_eq!([a2, a3, new_a4, a5, b1, d1, d2, d4].map(|id| marked(&d, id)), [false, false, false, true, false, false, true, false]);
    assert_eq!([c1, c2].map(|id| marked(&d, id)), [true, false], "a thread that lost no frame keeps its marks");
    assert!(!matches!(d.node(a4).unwrap().kind, NodeKind::Text(_)), "the group in the frame's place is not type");
    for (id, before) in shown {
        let now = if id == a4 { new_a4 } else { id };
        if let Some(t) = text_of(&d, now) {
            assert_eq!(t.plain_text(), before, "frame {id:?} keeps its text");
        }
    }
}

/// The frames that stay in a long thread after one leaves are marked in one pass over the thread.
#[test]
fn a_long_thread_is_marked_in_one_pass_when_a_frame_leaves() {
    const FRAMES: usize = 256;
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let first = NodeId(new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": "w0", "area": {"width": 150, "height": 60}})).unwrap()));
    let rect = NodeId(new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 200, "width": 20, "height": 20})).unwrap()));
    let mut d = (*s.doc().unwrap().doc).clone();
    let layer = d.parent_of(first);
    let model = d.node(first).unwrap().clone();
    let mut thread = vec![first];
    for k in 1..FRAMES {
        let mut n = model.clone();
        n.id = d.alloc_id();
        if let NodeKind::Text(t) = &mut n.kind {
            t.runs.truncate(1);
            t.runs[0].text = format!("w{k}");
            t.first_para_continues = true;
        }
        thread.push(d.insert(layer, usize::MAX, n).unwrap());
    }
    d.text_threads = vec![thread.clone()];
    let was = frames(&d);
    let out = thread[FRAMES / 2];
    d.node_mut(out).unwrap().kind = d.node(rect).unwrap().kind.clone();
    MARK_VISITS.with(|c| c.set(0));
    leave_threads(&mut d, &was);
    let visits = MARK_VISITS.with(std::cell::Cell::get);
    let rest: Vec<NodeId> = thread.iter().copied().filter(|id| *id != out).collect();
    assert_eq!(d.text_threads, vec![rest.clone()]);
    assert!(visits <= FRAMES, "{visits} frames visited to mark a thread of {} frames", rest.len());
    assert_eq!(rest.iter().map(|id| marked(&d, *id)).collect::<Vec<_>>(), marks_by_scan(&d, &rest));
}

/// `count` threads of `per` area type frames each, made in one edit, each frame holding a word.
fn many_threads(count: usize, per: usize) -> (Session, Vec<Vec<NodeId>>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let first = NodeId(new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": "w", "area": {"width": 150, "height": 60}})).unwrap()));
    let threads = s
        .edit("Make", |d, _| {
            let layer = d.parent_of(first);
            let model = d.node(first).unwrap().clone();
            let mut threads = vec![];
            for _ in 0..count {
                let mut thread = vec![];
                for _ in 0..per {
                    let mut n = model.clone();
                    n.id = d.alloc_id();
                    thread.push(d.insert(layer, usize::MAX, n).unwrap());
                }
                threads.push(thread);
            }
            d.text_threads = threads.clone();
            Ok(threads)
        })
        .unwrap();
    assert_eq!(s.doc().unwrap().doc.text_threads, threads);
    (s, threads)
}

/// Select the first frame of each of `threads`.
fn select_firsts(s: &mut Session, threads: &[Vec<NodeId>]) {
    let ids: Vec<u64> = threads.iter().map(|t| t[0].0).collect();
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
}

/// Reset the count of [`Ids`] lookups, run `f`, and give its result with the lookups it made.
fn looks<T>(f: impl FnOnce() -> T) -> (T, usize) {
    ID_LOOKS.with(|c| c.set(0));
    let out = f();
    (out, ID_LOOKS.with(std::cell::Cell::get))
}

/// Whether Release Selection and Remove Threading are available is found in one pass over the
/// threads' frames, however many frames are selected.
#[test]
fn thread_commands_are_offered_after_one_pass_over_the_threads() {
    let (mut s, made) = many_threads(300, 3);
    let (threads, loose) = made.split_at(150);
    s.edit("Unthread", |d, _| {
        d.text_threads = threads.to_vec();
        Ok(())
    })
    .unwrap();
    // 450 frames out of any thread, then the last frame of the last thread.
    let mut ids: Vec<u64> = loose.iter().flatten().map(|id| id.0).collect();
    ids.push(threads[149][2].0);
    s.execute("select.set", &json!({ "ids": ids })).unwrap();
    let (offered, n) = looks(|| has_thread_selection(&s));
    assert!(offered.is_ok());
    assert!(n <= 2 * (451 + 450), "{n} id lookups");
    s.execute("select.set", &json!({ "ids": ids[..450] })).unwrap();
    assert!(has_thread_selection(&s).is_err(), "frames out of any thread are no threaded text");
    let rect = new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 200, "width": 20, "height": 20})).unwrap());
    s.execute("select.set", &json!({"ids": [rect]})).unwrap();
    assert!(has_thread_selection(&s).is_err(), "a rectangle is no threaded text");
}

/// The frames of the selected frames' threads are listed with one lookup per frame.
#[test]
fn the_frames_threaded_with_a_selection_are_listed_in_one_pass() {
    let (s, threads) = many_threads(150, 3);
    let firsts: Vec<NodeId> = threads.iter().map(|t| t[0]).collect();
    let d = &s.doc().unwrap().doc;
    let (all, n) = looks(|| with_threads(d, &firsts));
    let mut want = firsts.clone();
    want.extend(threads.iter().flat_map(|t| t[1..].iter().copied()));
    assert_eq!(all, want);
    assert!(n <= 4 * (150 + 450), "{n} id lookups");
}

/// The last frames of many threads copied out of them are found with a few lookups per frame and
/// per object copied.
#[test]
fn the_last_frames_copied_out_of_many_threads_are_found_in_one_pass() {
    let (s, threads) = many_threads(150, 3);
    let d = &s.doc().unwrap().doc;
    let lasts: Vec<std::sync::Arc<Node>> = threads.iter().map(|t| std::sync::Arc::new(d.node(t[2]).unwrap().clone())).collect();
    let mut art = Node::group(NodeId(u64::MAX), lasts);
    let before = art.clone();
    let ((), n) = looks(|| keep_shown_text(d, &mut art));
    assert!(n <= 4 * (151 + 450), "{n} id lookups");
    assert_eq!(art, before, "each copied frame already shows all of its word");
}

/// Threading one frame of each of many threads merges them in one pass, in the order of the
/// selection.
#[test]
fn creating_a_thread_from_many_threads_merges_them_in_one_pass() {
    let (mut s, threads) = many_threads(150, 3);
    select_firsts(&mut s, &threads);
    let (made, n) = looks(|| s.execute("text.thread.create", &json!({})));
    made.unwrap();
    assert!(n <= 8 * (150 + 450), "{n} id lookups");
    assert_eq!(s.doc().unwrap().doc.text_threads, vec![threads.concat()]);
}

/// Release Selection on one frame of each of many threads finds the selected frames with one
/// lookup per frame.
#[test]
fn releasing_frames_of_many_threads_takes_one_pass() {
    let (mut s, threads) = many_threads(150, 3);
    select_firsts(&mut s, &threads);
    let (released, n) = looks(|| s.execute("text.thread.releaseSelection", &json!({})));
    released.unwrap();
    assert!(n <= 2 * 450, "{n} id lookups");
    let rest: Vec<Vec<NodeId>> = threads.iter().map(|t| t[1..].to_vec()).collect();
    assert_eq!(s.doc().unwrap().doc.text_threads, rest);
}

/// Remove Threading on the last frame of each of many threads finds the selected frames with one
/// lookup per frame.
#[test]
fn removing_the_threads_of_many_frames_takes_one_pass() {
    let (mut s, threads) = many_threads(150, 3);
    let lasts: Vec<u64> = threads.iter().map(|t| t[2].0).collect();
    s.execute("select.set", &json!({ "ids": lasts })).unwrap();
    let (removed, n) = looks(|| s.execute("text.thread.remove", &json!({})));
    removed.unwrap();
    assert!(n <= 2 * 450, "{n} id lookups");
    assert!(s.doc().unwrap().doc.text_threads.is_empty());
}

/// The text that a thread's last frame has no room for is measured as the frame lays it out,
/// without the first-line indent of the paragraph it continues: when the frame is outlined, the
/// frame before it takes only that text.
#[test]
fn outlining_a_continued_last_frame_keeps_only_the_text_it_has_no_room_for() {
    let (mut s, [a, b, c]) = three_frames(&TEXT.repeat(12), 100.0);
    s.execute("text.setFormat", &json!({"ids": [a, b, c], "leftIndent": 0, "firstLineIndent": 72})).unwrap();
    assert_eq!(first_line(&s, c), (true, 0.0, 0));
    let shown = [a, b, c].map(|id| text(&s, id));
    let laid = {
        let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(c)) else { panic!("not area type") };
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t)
    };
    assert!(laid.overflow, "the last frame has more text than it shows");
    let end = laid.lines.last().map_or(0, |l| l.end);
    let hidden = shown[2][end..].trim_start_matches(' ');
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    assert_eq!(text(&s, b), format!("{}{hidden}", shown[1]));
}

/// The text that a thread's last frame has no room for is measured with the frame's numbered
/// paragraphs counted on from the frames before it: when the frame is outlined, the frame before
/// it takes only that text.
#[test]
fn outlining_a_numbered_last_frame_keeps_only_the_text_it_has_no_room_for() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let items: String = (1..=7).map(|i| format!("Item {i}\n")).collect();
    let story = format!("{items}{}", TEXT.repeat(4));
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 106}})).unwrap());
    let c = new_id(s.execute("text.create", &json!({"x": 200, "y": 10, "text": "", "area": {"width": 150, "height": 20}})).unwrap());
    s.execute("text.thread.add", &json!({"from": a, "to": c})).unwrap();
    // A hanging indent that "I." fits and "VIII." does not: the text after "VIII." starts at
    // the next tab stop.
    s.execute("text.setFormat", &json!({"ids": [a, c], "number": "upperRoman", "leftIndent": 14, "firstLineIndent": -14})).unwrap();
    let shown = [a, c].map(|id| text(&s, id));
    assert!(shown[0].ends_with("Item 7\n") && shown[1].starts_with("The quick"), "{shown:?}");
    let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(c)).cloned() else { panic!("not area type") };
    assert_eq!(t.list_count, 7);
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert_eq!(laid.markers.first().map(|m| m.text.as_str()), Some("VIII."));
    assert!(laid.overflow, "the last frame has more text than it shows");
    let end = laid.lines.last().map_or(0, |l| l.end);
    let from_one = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &TextObject { list_count: 0, ..t });
    assert_ne!(from_one.lines.last().map_or(0, |l| l.end), end, "counted from 1, the frame would show other text");
    let hidden = shown[1][end..].trim_start_matches(' ');
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    assert_eq!(text(&s, a), format!("{}{hidden}", shown[0]));
}

/// As above for a list at level 2: the last frame's numbered paragraphs are counted on from the
/// count the frames before it reached at that level.
#[test]
fn outlining_a_last_frame_numbered_at_a_deeper_level_keeps_only_the_text_it_has_no_room_for() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let items: String = (1..=7).map(|i| format!("Item {i}\n")).collect();
    let story = format!("{items}{}", TEXT.repeat(4));
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 106}})).unwrap());
    let c = new_id(s.execute("text.create", &json!({"x": 200, "y": 10, "text": "", "area": {"width": 150, "height": 20}})).unwrap());
    s.execute("text.thread.add", &json!({"from": a, "to": c})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, c], "number": "upperRoman", "listLevel": 2, "leftIndent": 14, "firstLineIndent": -14})).unwrap();
    let shown = [a, c].map(|id| text(&s, id));
    assert!(shown[0].ends_with("Item 7\n") && shown[1].starts_with("The quick"), "{shown:?}");
    let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(c)).cloned() else { panic!("not area type") };
    assert_eq!((t.list_count, t.list_level_counts.as_slice()), (0, &[7][..]));
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert_eq!(laid.markers.first().map(|m| m.text.as_str()), Some("VIII."));
    assert!(laid.overflow, "the last frame has more text than it shows");
    let end = laid.lines.last().map_or(0, |l| l.end);
    let from_one = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &TextObject { list_level_counts: vec![], ..t });
    assert_ne!(from_one.lines.last().map_or(0, |l| l.end), end, "counted from 1, the frame would show other text");
    let hidden = shown[1][end..].trim_start_matches(' ');
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    assert_eq!(text(&s, a), format!("{}{hidden}", shown[0]));
}

/// New Symbol and Redefine Symbol on a thread's last frame numbered at level 2: the symbol's
/// art holds the text the frame shows, measured with the count the frames before it reached at
/// that level, and the frame before it takes the rest.
#[test]
fn a_symbol_of_a_last_frame_numbered_at_a_deeper_level_holds_the_text_it_shows() {
    for command in ["symbol.new", "symbol.update"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
        let items: String = (1..=7).map(|i| format!("Item {i}\n")).collect();
        let story = format!("{items}{}", TEXT.repeat(4));
        let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 106}})).unwrap());
        let c = new_id(s.execute("text.create", &json!({"x": 200, "y": 10, "text": "", "area": {"width": 150, "height": 20}})).unwrap());
        s.execute("text.thread.add", &json!({"from": a, "to": c})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [a, c], "number": "upperRoman", "listLevel": 2, "leftIndent": 14, "firstLineIndent": -14}))
            .unwrap();
        let shown = [a, c].map(|id| text(&s, id));
        assert!(shown[0].ends_with("Item 7\n") && shown[1].starts_with("The quick"), "{command}: {shown:?}");
        let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(c)).cloned() else { panic!("not area type") };
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        assert!(laid.overflow, "{command}: the last frame has more text than it shows");
        let end = laid.lines.last().map_or(0, |l| l.end);
        let from_one = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &TextObject { list_level_counts: vec![], ..t });
        assert_ne!(from_one.lines.last().map_or(0, |l| l.end), end, "{command}: counted from 1, the frame would show other text");
        let hidden = shown[1][end..].trim_start_matches(' ');
        let name = if command == "symbol.update" {
            let mark = new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 200, "width": 20, "height": 20})).unwrap());
            s.execute("select.set", &json!({"ids": [mark]})).unwrap();
            s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
            "Mark"
        } else {
            "Story"
        };
        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        s.execute(command, &json!({"name": name})).unwrap();
        let held = symbol_texts(&s, name);
        assert_eq!(held.iter().map(|t| t.trim_end()).collect::<Vec<_>>(), [shown[1][..end].trim_end()], "{command}: the symbol's art");
        assert_eq!(text(&s, a), format!("{}{hidden}", shown[0]), "{command}: the frame before it takes the rest");
    }
}

/// A story of one-line paragraphs that each start with a quotation mark, threaded from area
/// type `a` into the rectangle `b`, which shows the paragraphs that `a` has no room for.
fn quoted_thread() -> (Session, u64, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let story = "“Quoted.”\n".repeat(20);
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert!(text(&s, b).starts_with('“'));
    (s, a, b)
}

/// Frame `id`'s Optical Margin Alignment setting, and whether its glyphs start left of its frame
/// (its lines' opening quotation marks hang).
fn optical(s: &Session, id: u64) -> (bool, bool) {
    let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(id)) else { panic!("not area type") };
    let TextKind::Area { frame } = &t.kind else { panic!("not area type") };
    (t.optical_margin, t.cached_bounds.unwrap().x0 < frame.bounds().unwrap().x0 - 1.0)
}

/// Optical Margin Alignment is a setting of the whole thread: Type › Optical Margin Alignment
/// in any frame sets it in every frame of the thread, in one undo step, and the lines in every
/// frame hang. Typing keeps it, and frames taken out of the thread keep it.
#[test]
fn optical_margin_alignment_is_set_for_every_frame_of_a_thread() {
    let (mut s, a, b) = quoted_thread();
    assert_eq!((optical(&s, a), optical(&s, b)), ((false, false), (false, false)));
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let r = s.execute("type.opticalMarginAlignment", &json!({})).unwrap();
    assert_eq!(r, json!({"on": true, "ids": [a, b]}));
    assert_eq!((optical(&s, a), optical(&s, b)), ((true, true), (true, true)), "the second frame's lines hang too");
    // Turned off from the second frame, it is off in both, and one undo turns it back on in both.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    assert_eq!(s.execute("type.opticalMarginAlignment", &json!({})).unwrap()["on"], false);
    assert_eq!((optical(&s, a), optical(&s, b)), ((false, false), (false, false)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((optical(&s, a), optical(&s, b)), ((true, true), (true, true)));
    // Typing in the first frame re-flows the story and keeps the setting.
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": "“New.”\n"})).unwrap();
    assert_eq!((optical(&s, a), optical(&s, b)), ((true, true), (true, true)));
    // Any edit that sets one frame sets the thread.
    s.edit("Set", |d, _| {
        let Some(NodeKind::Text(t)) = d.node_mut(NodeId(b)).map(|n| &mut n.kind) else { panic!("not text") };
        t.optical_margin = false;
        refresh_bounds(t);
        Ok(())
    })
    .unwrap();
    assert_eq!((optical(&s, a), optical(&s, b)), ((false, false), (false, false)));
    s.execute("edit.undo", &json!({})).unwrap();
    // Released or unthreaded, each frame keeps it.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert_eq!((optical(&s, a).0, optical(&s, b).0), (true, true));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("text.thread.remove", &json!({})).unwrap();
    assert!(threads(&s).is_empty());
    assert_eq!((optical(&s, a), optical(&s, b)), ((true, true), (true, true)));
}

/// Threading type into a thread gives the joined thread the setting of its first frame.
#[test]
fn a_thread_takes_its_first_frames_optical_margin_alignment() {
    let (mut s, a, b) = quoted_thread();
    s.execute("text.thread.remove", &json!({})).unwrap();
    s.execute("type.opticalMarginAlignment", &json!({"ids": [a], "on": true})).unwrap();
    assert_eq!((optical(&s, a).0, optical(&s, b).0), (true, false));
    // Threaded again in stacking order: the second frame takes the first one's setting.
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!((optical(&s, a), optical(&s, b)), ((true, true), (true, true)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((optical(&s, a).0, optical(&s, b).0), (true, false));
    // From `b`'s out port into `a`: `a` joins `b`'s thread after it and takes its setting.
    s.execute("text.thread.add", &json!({"from": b, "to": a})).unwrap();
    assert_eq!(threads(&s), [[b, a]]);
    assert_eq!((optical(&s, a).0, optical(&s, b).0), (false, false));
    // A new frame threaded from a frame takes the thread's setting.
    s.execute("type.opticalMarginAlignment", &json!({"ids": [a], "on": true})).unwrap();
    let c = new_id(s.execute("text.thread.add", &json!({"from": a, "at": [400, 10]})).unwrap());
    assert_eq!([a, b, c].map(|id| optical(&s, id).0), [true; 3]);
}

/// The anti-aliasing method (`text.setFormat {antiAlias}`) belongs to each frame and is saved
/// only when not Sharp. A range sets its frame in one undo step. Threading and opening preserve
/// different methods on the frames of a thread.
#[test]
fn the_anti_aliasing_method_is_set_for_each_frame_of_a_thread() {
    use vectorcraft_doc::text::TypeAntiAlias::{self, Crisp, None as Hard, Sharp, Strong};
    let method = |s: &Session, id: u64| text_of(&s.doc().unwrap().doc, NodeId(id)).map(|t| t.anti_alias);
    let saved = |s: &Session, id: u64| serde_json::to_value(text_of(&s.doc().unwrap().doc, NodeId(id)).unwrap()).unwrap().get("antiAlias").cloned();
    let (mut s, a, b) = quoted_thread();
    assert_eq!((method(&s, a), method(&s, b)), (Some(Sharp), Some(Sharp)));
    assert_eq!(saved(&s, a), None, "Sharp is not saved");
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let err = s.execute("text.setFormat", &json!({"antiAlias": "smooth"})).unwrap_err().to_string();
    assert!(err.contains("`antiAlias` must be"), "{err}");
    s.execute("text.setFormat", &json!({"antiAlias": "crisp"})).unwrap();
    assert_eq!((method(&s, a), method(&s, b)), (Some(Sharp), Some(Crisp)), "only the selected frame takes it");
    assert_eq!(saved(&s, b), Some(json!("crisp")));
    // A range of characters sets its whole frame.
    s.execute("text.setFormat", &json!({"ids": [a], "start": 0, "end": 1, "antiAlias": "none"})).unwrap();
    assert_eq!((method(&s, a), method(&s, b)), (Some(Hard), Some(Crisp)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((method(&s, a), method(&s, b)), (Some(Sharp), Some(Crisp)), "one undo step");
    // A new frame does not change the methods of the existing frames.
    s.execute("text.setFormat", &json!({"ids": [b], "antiAlias": "strong"})).unwrap();
    let c = new_id(s.execute("text.thread.add", &json!({"from": b, "at": [400, 10]})).unwrap());
    assert_eq!([a, b, c].map(|id| method(&s, id)), [Some(Sharp), Some(Strong), Some(Strong)]);
    s.execute("edit.undo", &json!({})).unwrap();
    // Threading existing frames with different methods preserves both.
    let (mut joined, first_id, second_id) = quoted_thread();
    joined.execute("text.thread.remove", &json!({})).unwrap();
    joined.execute("text.setFormat", &json!({"ids": [first_id], "antiAlias": "crisp"})).unwrap();
    joined.execute("text.setFormat", &json!({"ids": [second_id], "antiAlias": "strong"})).unwrap();
    joined.execute("select.set", &json!({"ids": [first_id, second_id]})).unwrap();
    joined.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!((method(&joined, first_id), method(&joined, second_id)), (Some(Crisp), Some(Strong)));
    joined.execute("text.editRange", &json!({"id": first_id, "start": 0, "end": 0, "insert": "New "})).unwrap();
    assert_eq!((method(&joined, first_id), method(&joined, second_id)), (Some(Crisp), Some(Strong)), "reflow keeps both methods");
    joined.execute("text.thread.remove", &json!({})).unwrap();
    assert_eq!((method(&joined, first_id), method(&joined, second_id)), (Some(Crisp), Some(Strong)), "unthreading keeps both methods");
    let first: [TypeAntiAlias; 2] = [Crisp, Hard];
    for (one, name) in [(first, "old.vectorcraft"), ([Hard, Crisp], "old.vectorcraft"), (first, "old.eps"), ([Hard, Crisp], "old.eps")] {
        for (id, m) in [(a, one[0]), (b, one[1])] {
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(id)).map(|n| &mut n.kind) else { panic!("not text") };
            t.anti_alias = m;
        }
        let bytes = if name.ends_with(".eps") {
            let r = s.execute("document.exportEps", &json!({})).unwrap();
            vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
        } else {
            vectorcraft_format::save(&s.doc().unwrap().doc, false)
        };
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
        assert_eq!(r["restored"], name.ends_with(".eps"), "{r}");
        assert_eq!(threads(&s), [[a, b]], "{name}");
        assert_eq!((method(&s, a), method(&s, b)), (Some(one[0]), Some(one[1])), "{name}, frame methods");
    }
}

/// A file saved with the frames of one thread set differently opens with the first frame's
/// setting in every frame: a native file, and an EPS file restored from the document it carries.
#[test]
fn a_thread_saved_with_differing_frames_opens_with_the_first_frames_setting() {
    let (mut s, a, b) = quoted_thread();
    for (first, name) in [(true, "old.vectorcraft"), (false, "old.vectorcraft"), (true, "old.eps"), (false, "old.eps")] {
        for (id, on) in [(a, first), (b, !first)] {
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(id)).map(|n| &mut n.kind) else { panic!("not text") };
            t.optical_margin = on;
        }
        let bytes = if name.ends_with(".eps") {
            let r = s.execute("document.exportEps", &json!({})).unwrap();
            vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
        } else {
            vectorcraft_format::save(&s.doc().unwrap().doc, false)
        };
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
        assert_eq!(r["restored"], name.ends_with(".eps"), "{r}");
        assert_eq!(threads(&s), [[a, b]], "{name}");
        assert_eq!((optical(&s, a), optical(&s, b)), ((first, first), (first, first)), "{name}, first frame {first}");
    }
}

/// The writing direction of each of the frames `ids` (true: vertical).
fn vertical<const N: usize>(s: &Session, ids: [u64; N]) -> [bool; N] {
    ids.map(|id| {
        let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(id)) else { panic!("not area type") };
        t.vertical
    })
}

/// Whether each frame of the thread `ids` holds the part of the story that its layout, in its
/// writing direction, has room for: the parts that [`vectorcraft_text::thread::distribute`]
/// gives the frames as they are now.
fn flows_as_laid_out(s: &Session, ids: &[u64]) -> bool {
    let d = &s.doc().unwrap().doc;
    let frames: Vec<&TextObject> = ids.iter().map(|id| text_of(d, NodeId(*id)).unwrap()).collect();
    let story = vectorcraft_text::thread::story(&frames);
    let paras = vectorcraft_text::thread::story_paras(&frames, &[]);
    let parts = vectorcraft_text::thread::distribute(vectorcraft_text::FontDb::global(), &frames, &story, &paras);
    let texts = |runs: &[TextRun]| runs.iter().map(|r| r.text.as_str()).collect::<String>();
    parts.iter().zip(&frames).all(|(part, f)| texts(&part.runs) == f.plain_text())
}

/// Type Orientation is a setting of the whole thread: Type › Type Orientation in any frame sets
/// it in every frame of the thread, in one undo step, and the story flows through the frames in
/// that direction. Typing keeps it, and frames taken out of the thread keep it.
#[test]
fn type_orientation_is_set_for_every_frame_of_a_thread() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let r = s.execute("type.orientation.vertical", &json!({})).unwrap();
    assert_eq!(r, json!({"vertical": true, "ids": [a, b]}));
    assert_eq!(vertical(&s, [a, b]), [true, true], "the second frame is vertical too");
    assert!(flows_as_laid_out(&s, &[a, b]));
    assert_eq!(format!("{}{}", text(&s, a), text(&s, b)), TEXT.repeat(4));
    // Set back from the second frame, both are horizontal, and one undo makes both vertical.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    assert_eq!(s.execute("type.orientation.horizontal", &json!({})).unwrap()["ids"], json!([b, a]));
    assert_eq!(vertical(&s, [a, b]), [false, false]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(vertical(&s, [a, b]), [true, true]);
    // Typing in the first frame re-flows the story and keeps the direction.
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": "NEW "})).unwrap();
    assert_eq!(vertical(&s, [a, b]), [true, true]);
    assert!(flows_as_laid_out(&s, &[a, b]));
    // Any edit that sets one frame sets the thread.
    s.edit("Set", |d, _| {
        let Some(NodeKind::Text(t)) = d.node_mut(NodeId(b)).map(|n| &mut n.kind) else { panic!("not text") };
        t.vertical = false;
        refresh_bounds(t);
        Ok(())
    })
    .unwrap();
    assert_eq!(vertical(&s, [a, b]), [false, false]);
    assert!(flows_as_laid_out(&s, &[a, b]));
    s.execute("edit.undo", &json!({})).unwrap();
    // Released or unthreaded, each frame keeps it.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert_eq!(vertical(&s, [a, b]), [true, true]);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("text.thread.remove", &json!({})).unwrap();
    assert!(threads(&s).is_empty());
    assert_eq!(vertical(&s, [a, b]), [true, true]);
}

/// Threading type gives the joined thread the writing direction of its first frame, and the
/// story flows through every frame in that direction.
#[test]
fn a_thread_takes_its_first_frames_type_orientation() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let area = json!({"width": 150, "height": 60});
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": TEXT.repeat(4), "area": area, "vertical": true})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 60, "height": 200})).unwrap());
    let c = new_id(s.execute("shape.rectangle", &json!({"x": 300, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(vertical(&s, [a, b, c]), [true; 3]);
    assert!(!text(&s, b).is_empty() && !text(&s, c).is_empty());
    assert!(flows_as_laid_out(&s, &[a, b, c]), "the middle frame holds what fits it as vertical type");
    // From `c`'s out port into horizontal area type `d`: `d` joins the thread and becomes vertical.
    let d = new_id(s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Own text.", "area": {"width": 150, "height": 190}})).unwrap());
    s.execute("text.thread.add", &json!({"from": c, "to": d})).unwrap();
    assert_eq!(threads(&s), [[a, b, c, d]]);
    assert_eq!(vertical(&s, [a, b, c, d]), [true; 4]);
    assert!(flows_as_laid_out(&s, &[a, b, c, d]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(vertical(&s, [d]), [false], "undo gives `d` its own direction back");
}

/// A file saved with the frames of one thread in different writing directions opens with the
/// first frame's direction in every frame, and the story flows through them in it: a native
/// file, and an EPS file restored from the document it carries.
#[test]
fn a_thread_saved_with_differing_orientations_opens_with_the_first_frames() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    for (first, name) in [(true, "old.vectorcraft"), (false, "old.vectorcraft"), (true, "old.eps"), (false, "old.eps")] {
        for (id, on) in [(a, first), (b, !first)] {
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(id)).map(|n| &mut n.kind) else { panic!("not text") };
            t.vertical = on;
            refresh_bounds(t);
        }
        let bytes = if name.ends_with(".eps") {
            let r = s.execute("document.exportEps", &json!({})).unwrap();
            vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
        } else {
            vectorcraft_format::save(&s.doc().unwrap().doc, false)
        };
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
        assert_eq!(r["restored"], name.ends_with(".eps"), "{r}");
        assert_eq!(threads(&s), [[a, b]], "{name}");
        assert_eq!(vertical(&s, [a, b]), [first, first], "{name}, first frame vertical: {first}");
        assert!(flows_as_laid_out(&s, &[a, b]), "{name}, first frame vertical: {first}");
        assert_eq!(format!("{}{}", text(&s, a), text(&s, b)), TEXT.repeat(4), "{name}");
    }
}

/// A thread restored from an EPS file whose frames share one writing direction keeps its text
/// in its frames as saved.
#[test]
fn a_restored_thread_in_one_direction_keeps_its_text_as_saved() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    let story = TEXT.repeat(4);
    for (id, part) in [(a, &story[..10]), (b, &story[10..])] {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(id)).map(|n| &mut n.kind) else { panic!("not text") };
        t.runs = vec![TextRun::new(part.to_string(), t.runs[0].style.clone())];
        refresh_bounds(t);
    }
    let r = s.execute("document.exportEps", &json!({})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let r = s.execute("document.open", &json!({"name": "saved.eps", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    assert_eq!(r["restored"], true, "{r}");
    assert_eq!((text(&s, a), text(&s, b)), (story[..10].to_string(), story[10..].to_string()));
}

/// A threaded frame restored from a file with Auto Size on keeps its size when it turns from
/// vertical to horizontal: as the file opens, when the first frame is horizontal, and with Type
/// Orientation, when the whole thread is vertical.
#[test]
fn a_restored_threaded_frame_with_auto_size_keeps_its_size_when_it_turns_horizontal() {
    for first_vertical in [false, true] {
        let (mut s, a, b) = setup();
        s.execute("text.thread.create", &json!({})).unwrap();
        for (id, on) in [(a, first_vertical), (b, true)] {
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(id)).map(|n| &mut n.kind) else { panic!("not text") };
            t.vertical = on;
            if id == b {
                t.area.fit = vectorcraft_doc::AreaFit::AutoHeight;
            }
            refresh_bounds(t);
        }
        let saved = frame_box(&s, b);
        let r = s.execute("document.exportEps", &json!({})).unwrap();
        let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
        let r = s.execute("document.open", &json!({"name": "saved.eps", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
        assert_eq!(r["restored"], true, "{r}");
        if first_vertical {
            s.execute("select.set", &json!({"ids": [a]})).unwrap();
            s.execute("type.orientation.horizontal", &json!({})).unwrap();
        }
        assert_eq!(vertical(&s, [a, b]), [false, false], "first frame vertical: {first_vertical}");
        assert_eq!(frame_box(&s, b), saved, "first frame vertical: {first_vertical}");
        assert!(flows_as_laid_out(&s, &[a, b]), "first frame vertical: {first_vertical}");
    }
}

/// List levels in a thread: a deeper level's count runs on into the next frame, which saves
/// it (`listLevelCounts`), and a pasted copy of that frame counts every level from 1.
#[test]
fn list_levels_count_on_through_a_thread() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let items = (1..=10).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "number", "listLevel": 2})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a], "listLevel": 1, "start": 0, "end": 0})).unwrap();
    let frame = |s: &Session, id: u64| text_of(&s.doc().unwrap().doc, NodeId(id)).cloned().unwrap();
    let numbers =
        |t: &TextObject| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).markers.iter().map(|m| m.text.clone()).collect::<Vec<_>>();
    let first = numbers(&frame(&s, a));
    assert!((2..10).contains(&first.len()), "both frames hold items: {first:?}");
    let expected: Vec<String> = std::iter::once("1.".to_string()).chain((1..=9).map(|n| format!("{n}."))).collect();
    assert_eq!([first.clone(), numbers(&frame(&s, b))].concat(), expected);
    let b_counts = frame(&s, b).list_counts();
    assert_eq!(b_counts.parts(), (1, vec![first.len() as u32 - 1]));
    let reopened = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let Some(NodeKind::Text(back)) = reopened.node(NodeId(b)).map(|n| &n.kind) else { panic!("text") };
    assert_eq!((back.list_counts(), numbers(back)), (b_counts, numbers(&frame(&s, b))), "reopened");
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let copy = s.doc().unwrap().selection.objects.first().copied().unwrap();
    assert_ne!(copy, NodeId(b));
    let pasted = frame(&s, copy.0);
    assert_eq!((pasted.list_count, pasted.list_level_counts.as_slice()), (0, &[][..]));
    assert_eq!(numbers(&pasted).first().map(String::as_str), Some("1."), "a pasted copy counts from 1");
}

/// An edit that leaves the threads as they were looks for list counts to restart only in the
/// nodes it changed, not in every node of the document; a pasted copy of a frame still counts
/// from 1.
#[test]
fn an_edit_looks_for_counts_to_restart_only_in_what_it_changed() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let items = (1..=10).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
    let rects: Vec<u64> = (0..200)
        .map(|i| new_id(s.execute("shape.rectangle", &json!({"x": 400 + i % 20, "y": 200 + i / 20, "width": 5, "height": 5})).unwrap()))
        .collect();
    let nodes = s.doc().unwrap().doc.node_count();
    assert!(nodes > 200, "{nodes}");
    let visits = || COUNT_VISITS.with(std::cell::Cell::get);
    let indexed = || COUNT_INDEXED.with(std::cell::Cell::get);
    let indexed_at_start = indexed();
    let start = visits();
    // One character typed into the first frame: the layer and that frame changed.
    s.execute("text.editRange", &json!({"id": a, "start": 0, "end": 0, "insert": "x"})).unwrap();
    assert_eq!(visits() - start, 2, "nodes looked at for one typed character, of {nodes}");
    assert!(counts_of(&s, b).0 > 0, "the second frame counts on from the first");
    // A rectangle added at the top of the layer: the layer and the rectangle.
    let start = visits();
    let added = new_id(s.execute("shape.rectangle", &json!({"x": 10, "y": 250, "width": 5, "height": 5})).unwrap());
    assert_eq!(visits() - start, 2, "nodes looked at for a new rectangle, of {nodes}");
    // The bottom object brought to the front moves every other object down one place: only the
    // layer changed.
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let start = visits();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    assert_eq!(visits() - start, 1, "nodes looked at for Bring to Front, of {nodes}");
    // And sent to the back again.
    let start = visits();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    assert_eq!(visits() - start, 1, "nodes looked at for Send to Back, of {nodes}");
    // The two bottom objects brought to the front together.
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let start = visits();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    assert_eq!(visits() - start, 1, "nodes looked at for Bring to Front of two objects, of {nodes}");
    // Two neighbors deleted: only the layer changed.
    s.execute("select.set", &json!({"ids": [rects[0], rects[1]]})).unwrap();
    let start = visits();
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(visits() - start, 1, "nodes looked at for deleting two objects, of {nodes}");
    // Objects deleted toward both ends of the layer, two near the bottom and one next to the top:
    // only the layer changed.
    s.execute("select.set", &json!({"ids": [rects[2], rects[3], added]})).unwrap();
    let start = visits();
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(visits() - start, 1, "nodes looked at for deleting objects at both ends, of {nodes}");
    assert!(indexed() - indexed_at_start < 10, "objects indexed by id to find what changed: {}", indexed() - indexed_at_start);
    // A pasted copy of the second frame is a node the edit added: it counts from 1.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let start = visits();
    s.execute("edit.paste", &json!({})).unwrap();
    let copy = s.doc().unwrap().selection.objects.first().copied().unwrap();
    assert!(visits() - start < 10, "nodes looked at for a paste: {}", visits() - start);
    assert_eq!(counts_of(&s, copy.0), (0, vec![]), "a pasted copy counts from 1");
}

/// Every second object brought to the front in one edit is found among the objects passed over by
/// one look each, not by a search of all of them, and without an index of the whole layer.
#[test]
fn alternate_objects_brought_to_front_are_matched_with_one_look_each() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let rects: Vec<u64> = (0..200)
        .map(|i| new_id(s.execute("shape.rectangle", &json!({"x": 10 + i % 20, "y": 10 + i / 20, "width": 5, "height": 5})).unwrap()))
        .collect();
    let nodes = s.doc().unwrap().doc.node_count();
    let alternate: Vec<u64> = rects.iter().copied().step_by(2).collect();
    s.execute("select.set", &json!({"ids": alternate})).unwrap();
    let counts = || [&COUNT_VISITS, &COUNT_INDEXED, &COUNT_PASSED].map(|c| c.with(std::cell::Cell::get));
    let start = counts();
    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
    let end = counts();
    let [visited, indexed, passed] = std::array::from_fn(|i| end[i] - start[i]);
    let order: Vec<u64> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
    let moved: Vec<u64> = rects.iter().skip(1).step_by(2).chain(&alternate).copied().collect();
    assert_eq!(order, moved, "the moved objects are in front");
    assert_eq!(visited, 1, "only the layer changed, of {nodes} nodes");
    assert_eq!(indexed, 0, "objects of the layer indexed by id, of {nodes}");
    assert!(passed > 0 && passed <= alternate.len(), "looks at objects passed over for {} moved ones: {passed}", alternate.len());
}

/// An opened document whose type in no thread carries list counts (a file written with them)
/// counts that type from 1 before any edit.
#[test]
fn an_opened_document_restarts_counts_of_type_in_no_thread() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let items = (1..=3).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
    let t = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}})).unwrap());
    s.execute("text.setFormat", &json!({"ids": [t], "list": "number"})).unwrap();
    let mut doc = (*s.doc().unwrap().doc).clone();
    let Some(NodeKind::Text(text)) = doc.node_mut(NodeId(t)).map(|n| &mut n.kind) else { panic!("text") };
    text.list_count = 5;
    text.list_level_counts = vec![2];
    let saved = vectorcraft_format::save(&doc, false);
    let mut opened = Session::new();
    opened.add_document(vectorcraft_format::load(&saved).unwrap(), None);
    assert_eq!(counts_of(&opened, t), (0, vec![]), "opened");
    let Some(back) = text_of(&opened.doc().unwrap().doc, NodeId(t)) else { panic!("area type") };
    assert!(back.cached_bounds.is_some(), "measured again once opened");
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), back);
    assert_eq!(laid.markers.first().map(|m| m.text.as_str()), Some("1."));
    // Listed in a thread with no other frame left, the type is in no thread either.
    doc.text_threads = vec![vec![NodeId(t), NodeId(t + 1000)]];
    let mut opened = Session::new();
    opened.add_document(doc, None);
    assert_eq!(counts_of(&opened, t), (0, vec![]), "opened as the one frame left of its thread");
}

/// New Symbol from a numbered thread keeps each frame's count in the symbol's art, so the art
/// looks as it did; Break Link puts the frames in no thread, and each counts from 1.
#[test]
fn a_symbol_made_of_a_numbered_thread_keeps_its_numbers() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let items = (1..=10).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
    let count = |t: &TextObject| t.list_count;
    let carried = text_of(&s.doc().unwrap().doc, NodeId(b)).map(count).unwrap();
    assert!(carried > 0);
    let instance = new_id(s.execute("symbol.new", &json!({"name": "Numbered"})).unwrap());
    let counts = |n: &Node| {
        let mut counts = vec![];
        n.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                counts.push(t.list_count);
            }
        });
        counts.sort_unstable();
        counts
    };
    let doc = &s.doc().unwrap().doc;
    assert_eq!(counts(&doc.symbols.iter().find(|x| x.name == "Numbered").unwrap().art), [0, carried]);
    // Break Link puts the frames on the artboard in no thread: each counts from 1.
    s.execute("select.set", &json!({"ids": [instance]})).unwrap();
    s.execute("symbol.breakLink", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.layers.iter().flat_map(|l| counts(l)).collect::<Vec<_>>(), [0, 0]);
}

/// What a frame has from its thread: its list count, the marks of polytonic Greek of its first and last
/// paragraphs, and whether its first paragraph goes on from the frame before.
type FrameState = (u32, (bool, bool), bool);

/// The state of a story of its own.
const OWN_STORY: FrameState = (0, (false, false), false);

/// The [`FrameState`] of each type object in `n`, back to front, opacity masks left out.
fn frame_states(n: &Node) -> Vec<FrameState> {
    let mut states = vec![];
    n.walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            states.push((t.list_count, (t.polytonic_ends.first, t.polytonic_ends.last), t.first_para_continues));
        }
    });
    states
}

/// The [`FrameState`] of each of the page's objects `ids`.
fn states_of(s: &Session, ids: &[u64]) -> Vec<FrameState> {
    let doc = &s.doc().unwrap().doc;
    ids.iter().flat_map(|id| frame_states(doc.node(NodeId(*id)).unwrap())).collect()
}

/// The art of symbol `name`.
fn symbol_art(s: &Session, name: &str) -> std::sync::Arc<Node> {
    s.doc().unwrap().doc.symbols.iter().find(|x| x.name == name).unwrap().art.clone()
}

/// New Symbol, Redefine Symbol and Duplicate Symbol keep a paragraph that continues from the frame before,
/// also in the art of an opacity mask that the symbol's art has.
#[test]
fn symbols_made_of_a_thread_keep_its_continued_paragraph() {
    let (mut s, frames) = greek_thread(["λέγοντες ", "ἔχοντες"]);
    let page = states_of(&s, &frames);
    assert_eq!(page.last(), Some(&(0, (true, true), true)));
    s.execute("symbol.new", &json!({"name": "Story", "ids": frames, "keepArt": true})).unwrap();
    s.execute("symbol.duplicate", &json!({"name": "Story", "newName": "Twin"})).unwrap();
    let square = new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 10, "width": 50, "height": 50})).unwrap());
    s.execute("symbol.new", &json!({"name": "Other", "ids": [square], "keepArt": true})).unwrap();
    s.execute("symbol.update", &json!({"name": "Other", "ids": frames, "keepArt": true})).unwrap();
    for name in ["Story", "Twin", "Other"] {
        assert_eq!(frame_states(&symbol_art(&s, name)), page, "{name}");
    }
    let saved = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let mut opened = Session::new();
    opened.add_document(vectorcraft_format::load(&saved).unwrap(), None);
    assert_eq!(frame_states(&symbol_art(&opened, "Story")), page, "saved and opened");
    assert_eq!(states_of(&opened, &frames), page, "the thread, saved and opened");

    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let story = Node::clone(&doc.symbols.iter().find(|x| x.name == "Story").unwrap().art);
    let mask = vectorcraft_doc::OpacityMask::new(story, true);
    doc.node_mut(NodeId(square)).unwrap().extras_mut().mask = Some(Box::new(mask));
    s.execute("symbol.new", &json!({"name": "Masked", "ids": [square], "keepArt": true})).unwrap();
    let layer = NodeId(s.execute("symbol.edit", &json!({"name": "Masked"})).unwrap()["layer"].as_u64().unwrap());
    let masks_in = |n: &Node| {
        let mut states = vec![];
        n.walk(&mut |n| states.extend(n.extras().mask.iter().flat_map(|m| frame_states(&m.art))));
        states
    };
    assert_eq!(masks_in(&symbol_art(&s, "Masked")), page, "in a mask of the symbol's art");
    assert_eq!(masks_in(s.doc().unwrap().doc.node(layer).unwrap()), page, "in that mask on the editing layer");
}

/// Each copy of an opacity mask made of a thread keeps its continued paragraph: that of a duplicate, of an
/// offset path and of a path released from a compound path.
#[test]
fn copies_of_an_opacity_mask_made_of_a_thread_keep_its_continued_paragraph() {
    let (mut s, frames) = greek_thread(["λέγοντες ", "ἔχοντες"]);
    let page = states_of(&s, &frames);
    assert_eq!(page.last(), Some(&(0, (true, true), true)));
    s.execute("symbol.new", &json!({"name": "Story", "ids": frames, "keepArt": true})).unwrap();
    let mask_with_story = |s: &mut Session, id: u64| {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let story = Node::clone(&doc.symbols.iter().find(|x| x.name == "Story").unwrap().art);
        doc.node_mut(NodeId(id)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(story, true)));
    };
    let square = |s: &mut Session, x: f64| new_id(s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 50, "height": 50})).unwrap());
    let masks = |s: &Session| {
        let mut masks = vec![];
        s.doc().unwrap().doc.walk(|n| masks.extend(n.extras().mask.iter().map(|m| frame_states(&m.art))));
        masks
    };
    let one = square(&mut s, 10.0);
    mask_with_story(&mut s, one);
    s.execute("select.set", &json!({"ids": [one]})).unwrap();
    s.execute("edit.duplicate", &json!({"dx": 0, "dy": 60})).unwrap();
    assert_eq!(masks(&s), vec![page.clone(); 2], "a duplicate");
    s.execute("object.path.offsetPath", &json!({"offset": 5})).unwrap();
    assert_eq!(masks(&s), vec![page.clone(); 3], "an offset path");
    let pair = [200.0, 300.0].map(|x| square(&mut s, x));
    s.execute("select.set", &json!({"ids": pair})).unwrap();
    let compound = new_id(s.execute("object.compoundPath.make", &json!({})).unwrap());
    mask_with_story(&mut s, compound);
    s.execute("object.compoundPath.release", &json!({"ids": [compound]})).unwrap();
    assert_eq!(masks(&s), vec![page; 5], "the paths of a compound path");
}

/// A pattern tile and an opacity mask made of a thread keep what its frames took from it on the layer where
/// they are edited, and after an edit there. A file saved during pattern editing opens with it on that layer,
/// and Done puts it in the pattern.
#[test]
fn editing_a_pattern_or_a_mask_made_of_a_thread_keeps_what_its_frames_took_from_it() {
    for edits_mask in [false, true] {
        let (mut s, frames) = greek_thread(["λέγοντες ", "ἔχοντες"]);
        let page = states_of(&s, &frames);
        assert_eq!(page.last(), Some(&(0, (true, true), true)));
        if edits_mask {
            let square = new_id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 400, "height": 100})).unwrap());
            s.execute("object.arrange.sendToBack", &json!({"ids": [square]})).unwrap();
            s.execute("select.set", &json!({"ids": frames})).unwrap();
            let group = new_id(s.execute("object.group", &json!({})).unwrap());
            s.execute("select.set", &json!({"ids": [square, group]})).unwrap();
            s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
            s.execute("transparency.editOpacityMask", &json!({"id": square})).unwrap();
        } else {
            s.execute("select.set", &json!({"ids": frames})).unwrap();
            s.execute("object.pattern.make", &json!({"name": "Story"})).unwrap();
        }
        let edited = |s: &Session| {
            let doc = &s.doc().unwrap().doc;
            let layer = if edits_mask { doc.mask_edit.map(|e| e.layer) } else { doc.pattern_edit.as_ref().map(|e| e.layer) };
            doc.node(layer.unwrap()).unwrap().clone()
        };
        assert_eq!(frame_states(&edited(&s)), page, "entering keeps it, in a mask: {edits_mask}");
        s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        assert_eq!(frame_states(&edited(&s)), page, "an edit keeps it, in a mask: {edits_mask}");
        if !edits_mask {
            let saved = vectorcraft_format::save(&s.doc().unwrap().doc, false);
            let mut opened = Session::new();
            opened.add_document(vectorcraft_format::load(&saved).unwrap(), None);
            assert_eq!(frame_states(&edited(&opened)), page, "saved and opened during pattern editing");
            opened.execute("object.pattern.done", &json!({})).unwrap();
            let tile = &opened.doc().unwrap().doc.pattern("Story").unwrap().art;
            assert_eq!(tile.iter().flat_map(|n| frame_states(n)).collect::<Vec<_>>(), page, "in the pattern after Done");
            // The last frame of a thread made on the layer whose other frames are gone.
            let mut alone = vectorcraft_format::load(&saved).unwrap();
            let last = edited(&s).children().unwrap().last().unwrap().id;
            alone.text_threads = vec![vec![last]];
            let mut opened = Session::new();
            opened.add_document(alone, None);
            assert_eq!(frame_states(&edited(&opened)).last(), Some(&OWN_STORY), "a frame left alone in its thread");
        }
    }
}

/// Type on the symbol editing layer that is converted to point type, or threaded there and taken out of
/// that thread again, is a story of its own.
#[test]
fn type_on_the_symbol_editing_layer_that_leaves_a_thread_starts_its_own_story() {
    let (mut s, frames) = greek_thread(["λέγοντες ", "ἔχοντες"]);
    s.execute("symbol.new", &json!({"name": "Story", "ids": frames, "keepArt": true})).unwrap();
    let layer = NodeId(s.execute("symbol.edit", &json!({"name": "Story"})).unwrap()["layer"].as_u64().unwrap());
    let children = s.doc().unwrap().doc.node(layer).unwrap().children().unwrap();
    let ids: Vec<u64> = children.iter().map(|n| n.id.0).collect();
    let [_, second] = ids[..] else { panic!("two frames on the editing layer") };
    assert_eq!(states_of(&s, &[second]), [(0, (true, true), true)]);
    s.execute("type.convertToPointType", &json!({"ids": [second]})).unwrap();
    assert_eq!(states_of(&s, &[second]), [OWN_STORY], "point type");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(states_of(&s, &[second]), [(0, (true, true), true)], "undone");
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(states_of(&s, &[second]), [(0, (true, true), true)], "threaded on the layer");
    s.execute("text.thread.remove", &json!({})).unwrap();
    assert_eq!(states_of(&s, &[second]), [OWN_STORY], "out of that thread");
}

/// A frame moved from the symbol editing layer to a layer of the page starts its paragraph there, with its
/// first-line indent. The frame has no list numbers and no Greek, only the continued paragraph.
#[test]
fn a_frame_moved_off_the_symbol_editing_layer_starts_its_paragraph() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "leftIndent": 0, "firstLineIndent": 24})).unwrap();
    assert_eq!(states_of(&s, &[a, b]), [OWN_STORY, (0, (false, false), true)]);
    let page = s.doc().unwrap().doc.parent_of(NodeId(a)).unwrap().0;
    s.execute("symbol.new", &json!({"name": "Story", "ids": [a, b], "keepArt": true})).unwrap();
    let layer = NodeId(s.execute("symbol.edit", &json!({"name": "Story"})).unwrap()["layer"].as_u64().unwrap());
    let ids: Vec<u64> = s.doc().unwrap().doc.node(layer).unwrap().children().unwrap().iter().map(|n| n.id.0).collect();
    let second = ids.into_iter().find(|id| continues(&s, *id)).expect("the second frame continues the paragraph on the layer");
    assert_eq!(first_line(&s, second), (true, 0.0, 0));
    s.execute("layer.move", &json!({"ids": [second], "target": page})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(second)), Some(NodeId(page)));
    assert_eq!(first_line(&s, second), (false, 24.0, 0));
}

/// A file can say that a paragraph of type in no thread continues from another frame. It opens as the start
/// of a story, without the character a repeat mark would stand for.
#[test]
fn type_in_no_thread_opens_without_a_continued_paragraph() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "leftIndent": 0, "firstLineIndent": 24})).unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    d.text_threads.clear();
    let Some(NodeKind::Text(t)) = d.node_mut(NodeId(b)).map(|n| &mut n.kind) else { panic!("not text") };
    assert!(t.first_para_continues);
    t.first_para_lead = Some('時');
    let read = vectorcraft_format::load(&vectorcraft_format::save(&d, false)).unwrap();
    assert!(text_of(&read, NodeId(b)).unwrap().first_para_continues, "the file holds it");
    let mut opened = Session::new();
    opened.add_document(read, None);
    assert_eq!(first_line(&opened, b), (false, 24.0, 0));
    assert_eq!(text_of(&opened.doc().unwrap().doc, NodeId(b)).unwrap().first_para_lead, None);
}

/// The art of a symbol made of a thread keeps each frame's count, its marks of polytonic Greek and its
/// continued paragraph on the symbol editing layer and after an edit there. A duplicate of a frame made on
/// that layer is a story of its own.
#[test]
fn editing_a_symbol_made_of_a_thread_keeps_what_its_frames_took_from_it() {
    let state = |n: &Node| frame_states(n).pop();
    let (mut s, frames) = greek_thread(["λέγοντες ", "ἔχοντες"]);
    s.execute("symbol.new", &json!({"name": "Story", "ids": frames, "keepArt": true})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = std::sync::Arc::make_mut(&mut doc.symbols.iter_mut().find(|x| x.name == "Story").unwrap().art);
    let [_, second] = art.children_mut().unwrap().as_mut_slice() else { panic!("two frames") };
    let NodeKind::Text(t) = &mut std::sync::Arc::make_mut(second).kind else { panic!("a frame") };
    assert!(t.first_para_continues && t.cached_bounds.is_some(), "New Symbol keeps the continued paragraph and its layout");
    t.list_count = 3;
    let kept = (3, (true, true), true);
    let stored = |s: &Session| -> Vec<FrameState> {
        let symbol = s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Story").unwrap();
        symbol.art.children().unwrap().iter().filter_map(|n| state(n)).collect()
    };
    assert_eq!(stored(&s).last(), Some(&kept));

    let layer = NodeId(s.execute("symbol.edit", &json!({"name": "Story"})).unwrap()["layer"].as_u64().unwrap());
    let edited = |s: &Session| -> Vec<(u64, FrameState)> {
        let children = s.doc().unwrap().doc.node(layer).unwrap().children().unwrap();
        children.iter().filter_map(|n| Some((n.id.0, state(n)?))).collect()
    };
    let entered = edited(&s);
    let [(_, first), (id, second)] = entered.as_slice() else { panic!("two frames on the editing layer") };
    assert_eq!(*second, kept, "entering keeps it");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(edited(&s), entered, "an edit on the layer keeps it");
    assert_eq!(stored(&s), [*first, kept], "and so does the symbol");

    let copy = s.execute("edit.duplicate", &json!({"dx": 0, "dy": 60})).unwrap()["ids"][0].as_u64().unwrap();
    let after = edited(&s);
    assert_eq!(after.iter().find(|(id, _)| *id == copy).map(|(_, state)| *state), Some(OWN_STORY));
    assert!(after.contains(&entered[1]), "the frame it was made of keeps it");
}

/// New Symbol and Redefine Symbol on frames of threaded text replace them with an instance
/// whose art holds the text they show, and the frames leave their thread: the other frames keep
/// the text they hold, so each character is drawn once. Undo threads the frames again. When the
/// last frame goes into the symbol, the frame before it takes the text it has no room for, and
/// the symbol's art holds only the text the frame shows.
#[test]
fn frames_made_into_a_symbol_leave_their_thread_with_their_text() {
    let symbol = |s: &mut Session, command: &str, ids: &[u64]| {
        let name = if command == "symbol.update" {
            let mark = new_id(s.execute("shape.rectangle", &json!({"x": 400, "y": 200, "width": 20, "height": 20})).unwrap());
            s.execute("select.set", &json!({"ids": [mark]})).unwrap();
            s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
            "Mark"
        } else {
            "Story"
        };
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute(command, &json!({"name": name})).unwrap();
        name
    };
    for command in ["symbol.new", "symbol.update"] {
        for out in [&[0][..], &[1], &[2], &[0, 2]] {
            let case = format!("{command} {out:?}");
            let (mut s, frames) = three_frames(&TEXT.repeat(4), 200.0);
            let shown = frames.map(|id| text(&s, id));
            assert_eq!(shown.concat(), TEXT.repeat(4));
            let ids: Vec<u64> = out.iter().map(|k| frames[*k]).collect();
            let name = symbol(&mut s, command, &ids);
            let rest: Vec<u64> = frames.iter().copied().filter(|id| !ids.contains(id)).collect();
            for id in &ids {
                assert!(!is_frame(&s, *id), "{case}: frame {id} is in the symbol");
            }
            let mut held: Vec<String> = out.iter().map(|k| shown[*k].clone()).collect();
            held.sort();
            assert_eq!(symbol_texts(&s, name), held, "{case}: the symbol's art holds the text the frames show");
            for (id, before) in frames.iter().zip(&shown).filter(|(id, _)| rest.contains(id)) {
                assert_eq!(text(&s, *id), *before, "{case}: frame {id} keeps its text");
            }
            assert_eq!(threads(&s), if rest.len() >= 2 { vec![rest] } else { vec![] }, "{case}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(threads(&s), [frames], "{case}: undo");
            assert_eq!(frames.map(|id| text(&s, id)), shown, "{case}: undo");
        }
        let (mut s, [a, b, c]) = three_frames(&TEXT.repeat(12), 100.0);
        let shown = [a, b, c].map(|id| text(&s, id));
        let laid = {
            let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(c)) else { panic!("not area type") };
            vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t)
        };
        assert!(laid.overflow, "the last frame has more text than it shows");
        let end = laid.lines.last().map_or(0, |l| l.end);
        let hidden = shown[2][end..].trim_start_matches(' ');
        let name = symbol(&mut s, command, &[c]);
        assert_eq!(text(&s, a), shown[0], "{command}");
        assert_eq!(text(&s, b), format!("{}{hidden}", shown[1]), "{command}: the frame before it keeps its text and takes the rest");
        assert_eq!(threads(&s), [[a, b]], "{command}");
        let held = symbol_texts(&s, name);
        let held: Vec<&str> = held.iter().map(|t| t.trim_end()).collect();
        assert_eq!(held, [shown[2][..end].trim_end()], "{command}: the symbol's art holds what the frame shows");
        // With every frame of the thread in the symbol, the last frame keeps all its text.
        let (mut s, frames) = three_frames(&TEXT.repeat(12), 100.0);
        let mut shown = frames.map(|id| text(&s, id)).to_vec();
        shown.sort();
        let name = symbol(&mut s, command, &frames);
        assert_eq!(symbol_texts(&s, name), shown, "{command}: the whole thread");
        assert!(threads(&s).is_empty(), "{command}: the whole thread");
    }
}

/// A frame of a numbered thread pasted while an opacity mask is edited numbers from 1 in the
/// mask art too.
#[test]
fn a_frame_pasted_into_an_edited_opacity_mask_numbers_from_1() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let items = (1..=10).map(|i| format!("Item {i}")).collect::<Vec<_>>().join("\n");
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": items, "area": {"width": 150, "height": 60}})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "list": "number"})).unwrap();
    assert!(text_of(&s.doc().unwrap().doc, NodeId(b)).is_some_and(|t| t.list_count > 0));
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let obj = new_id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 400, "height": 280})).unwrap());
    let m = new_id(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 200})).unwrap());
    s.execute("select.set", &json!({"ids": [obj, m]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut counts = vec![];
    doc.node(NodeId(obj)).unwrap().extras().mask.as_ref().unwrap().art.walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            counts.push(t.list_count);
        }
    });
    assert_eq!(counts, [0], "the pasted frame in the mask art");
}

/// A duplicate of a frame that carried a count of 99 or more numbers from 1 and has the layout
/// bounds of what it draws: "01." leaves the text at the left indent, where a three-digit
/// number pushed it on to the next tab stop and the paragraph took more lines.
#[test]
fn a_duplicated_frame_numbers_from_1_with_its_own_bounds() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let story = format!("{}Itemized lists paragraph text", "x\n".repeat(110));
    let a = new_id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 1500}})).unwrap());
    let b = new_id(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 100, "height": 300})).unwrap());
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [a, b], "number": "twoDigits"})).unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let copy = s.execute("edit.duplicate", &json!({"dx": 200})).unwrap()["ids"][0].as_u64().unwrap();
    let laid = |s: &Session, id: u64| {
        let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(id)) else { panic!("area type") };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        (lay.markers[0].text.clone(), lay.lines.len(), lay.bounds, t.cached_bounds.unwrap())
    };
    let (number, lines, _, _) = laid(&s, b);
    let (copy_number, copy_lines, bounds, cached) = laid(&s, copy);
    assert!(number.len() == 4 && number.starts_with('1'), "a three-digit number: {number}");
    assert_eq!(copy_number, "01.");
    assert!(copy_lines < lines, "{copy_lines} {lines}");
    assert!((cached.y1 - bounds.y1).abs() < 1e-6, "the copy's bounds: {cached:?} {bounds:?}");
}

/// Release Selection that leaves one frame of a thread gives that frame the whole story and
/// the layout bounds of its new text.
#[test]
fn the_frame_a_release_leaves_alone_has_the_bounds_of_the_whole_story() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    s.execute("text.thread.releaseSelection", &json!({})).unwrap();
    assert!(threads(&s).is_empty());
    assert_eq!(text(&s, b), TEXT.repeat(4));
    let Some(t) = text_of(&s.doc().unwrap().doc, NodeId(b)) else { panic!("area type") };
    let bounds = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds;
    let cached = t.cached_bounds.unwrap();
    assert!((cached.y0 - bounds.y0).abs() < 1e-6 && (cached.y1 - bounds.y1).abs() < 1e-6, "{cached:?} {bounds:?}");
}

/// Twelve paragraphs that wrap, threaded through three frames, the first two of which end inside
/// a paragraph; the last frame's paragraphs are indented 10 pt. → the session and the frames.
fn split_story() -> (Session, [u64; 3]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 900, "height": 1000})).unwrap();
    let words = "aaa bbb ccc ddd eee fff ggg hhh iii jjj ".repeat(3);
    let story = (1..=12).map(|i| format!("p{i} {}", words.trim_end())).collect::<Vec<_>>().join("\n");
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 50}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 50]})).unwrap()["id"].as_u64().unwrap();
    let c = s.execute("text.thread.add", &json!({"from": b, "rect": [600, 10, 250, 950]})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setFormat", &json!({"ids": [c], "leftIndent": 10})).unwrap();
    for id in [b, c] {
        assert!(text_of(&s.doc().unwrap().doc, NodeId(id)).unwrap().first_para_continues, "frame {id} starts inside a paragraph");
    }
    (s, [a, b, c])
}

/// Each frame's text, paragraph styles and whether it continues a paragraph.
fn frames_of(s: &Session, frames: &[u64]) -> Vec<(String, Vec<vectorcraft_doc::ParaStyle>, bool)> {
    frames
        .iter()
        .map(|id| {
            let t = text_of(&s.doc().unwrap().doc, NodeId(*id)).unwrap();
            (t.plain_text(), t.paragraph_styles(), t.first_para_continues)
        })
        .collect()
}

/// One entry for each paragraph of the story: a paragraph split between frames by its piece in the
/// later frame. Each takes indents of its own, wide enough to move text between the frames.
fn indent_entries(s: &Session, frames: &[u64]) -> Vec<Value> {
    let mut out = vec![];
    for (k, id) in frames.iter().enumerate() {
        let t = text_of(&s.doc().unwrap().doc, NodeId(*id)).unwrap();
        let next_continues = frames.get(k + 1).is_some_and(|n| text_of(&s.doc().unwrap().doc, NodeId(*n)).unwrap().first_para_continues);
        let plain = t.plain_text();
        let pieces: Vec<&str> = plain.split('\n').collect();
        let mut start = 0;
        for (i, piece) in pieces.iter().enumerate() {
            if i + 1 < pieces.len() || !next_continues {
                let n = out.len() as f64;
                out.push(json!({"id": id, "start": start, "leftIndent": 20.0 + n, "firstLineIndent": 15.0 - n}));
            }
            start += piece.len() + 1;
        }
    }
    out
}

/// `paragraphIndents` sets each paragraph of a threaded story as one `text.setFormat` command for
/// each paragraph would, the story's last paragraph first, with a paragraph split between frames
/// set once; the story flows again once, and Undo and Redo take the whole change as one step.
#[test]
fn paragraph_indents_flow_a_threaded_story_once_as_one_command_per_paragraph_would() {
    let (mut one, frames) = split_story();
    let (mut each, _) = split_story();
    let entries = indent_entries(&one, &frames);
    assert_eq!(entries.len(), 12, "one entry for each paragraph of the story: {entries:?}");
    let commands: Vec<Value> = entries
        .iter()
        .rev()
        .map(|e| {
            json!({"command": "text.setFormat", "params": {
                "ids": [e["id"]], "start": e["start"], "end": e["start"], "leftIndent": e["leftIndent"], "firstLineIndent": e["firstLineIndent"]
            }})
        })
        .collect();
    each.execute("command.batch", &json!({"label": "Left Indent", "commands": commands})).unwrap();
    let start = frames_of(&one, &frames);
    let undo = one.doc().unwrap().history.undo.len();
    let copied = COPIED.with(std::cell::Cell::get);
    let r = one.execute("text.setFormat", &json!({"paragraphIndents": entries})).unwrap();
    assert_eq!(COPIED.with(std::cell::Cell::get), copied + 1, "the story flows again once");
    // The first frame holds only the start of the paragraph that runs on into the second.
    assert_eq!(r, json!({"ids": frames[1..]}));
    assert_eq!(one.doc().unwrap().history.undo.len(), undo + 1);
    let set = frames_of(&one, &frames);
    assert_ne!(set, start);
    assert_eq!(set, frames_of(&each, &frames));
    one.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frames_of(&one, &frames), start);
    one.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(frames_of(&one, &frames), set);
}

/// Thousands of paragraphs of a threaded story are set by one edit, which flows the story again
/// once.
#[test]
fn paragraph_indents_over_thousands_of_paragraphs_flow_the_story_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 900, "height": 1000})).unwrap();
    let story = vec!["x"; 5000].join("\n");
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 300}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = s.execute("text.thread.add", &json!({"from": a, "rect": [300, 10, 150, 300]})).unwrap()["id"].as_u64().unwrap();
    let entries: Vec<Value> = [a, b]
        .into_iter()
        .flat_map(|id| {
            let t = text_of(&s.doc().unwrap().doc, NodeId(id)).unwrap();
            let count = t.paragraph_count();
            (0..count).map(move |i| json!({"id": id, "start": 2 * i, "leftIndent": (i % 7) as f64}))
        })
        .collect();
    assert!(entries.len() >= 5000, "{}", entries.len());
    let (undo, copied) = (s.doc().unwrap().history.undo.len(), COPIED.with(std::cell::Cell::get));
    s.execute("text.setFormat", &json!({"paragraphIndents": entries})).unwrap();
    assert_eq!((s.doc().unwrap().history.undo.len(), COPIED.with(std::cell::Cell::get)), (undo + 1, copied + 1));
    let t = text_of(&s.doc().unwrap().doc, NodeId(a)).unwrap();
    assert_eq!((t.para_at(0).left_indent, t.para_at(1).left_indent, t.para_at(8).left_indent), (0.0, 1.0, 1.0));
}

/// `paragraphIndents` that would change no paragraph leaves the document and its history alone, and
/// a bad one is refused before anything changes.
#[test]
fn paragraph_indents_check_every_entry_and_skip_a_change_that_changes_nothing() {
    let (mut s, [a, b, c]) = split_story();
    let start = frames_of(&s, &[a, b, c]);
    let undo = s.doc().unwrap().history.undo.len();
    let copied = COPIED.with(std::cell::Cell::get);
    let r =
        s.execute("text.setFormat", &json!({"paragraphIndents": [{"id": a, "start": 0, "leftIndent": 0}, {"id": c, "start": 0, "leftIndent": 10}]}));
    assert_eq!(r.unwrap(), json!({"ids": [a, c]}));
    assert_eq!((s.doc().unwrap().history.undo.len(), COPIED.with(std::cell::Cell::get)), (undo, copied), "nothing to change");
    let paragraph = text(&s, c).find('\n').unwrap() + 1;
    let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 900, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let ok = json!({"id": c, "start": paragraph, "leftIndent": 30});
    for bad in [
        json!({"paragraphIndents": []}),
        json!({"paragraphIndents": {"id": a, "start": 0, "leftIndent": 30}}),
        json!({"paragraphIndents": [ok, {"id": a, "start": 0, "leftIndent": 30}], "ids": [a]}),
        json!({"paragraphIndents": [ok, {"id": a, "start": 0, "leftIndent": 30}], "leftIndent": 5}),
        json!({"paragraphIndents": [ok, 3]}),
        json!({"paragraphIndents": [ok, {"id": a, "start": 0}]}),
        json!({"paragraphIndents": [ok, {"id": a, "start": 0, "leftIndent": "30"}]}),
        json!({"paragraphIndents": [ok, {"id": a, "start": 0, "leftIndent": 1300}]}),
        json!({"paragraphIndents": [ok, {"id": a, "start": 0, "firstLineIndent": -1297}]}),
        json!({"paragraphIndents": [ok, {"id": a, "start": 0, "leftIndent": 30, "spaceBefore": 4}]}),
        json!({"paragraphIndents": [ok, {"id": "a", "start": 0, "leftIndent": 30}]}),
        json!({"paragraphIndents": [ok, {"id": rect, "start": 0, "leftIndent": 30}]}),
        json!({"paragraphIndents": [ok, {"id": 999_999, "start": 0, "leftIndent": 30}]}),
        json!({"paragraphIndents": [ok, {"id": a, "leftIndent": 30}]}),
        json!({"paragraphIndents": [ok, {"id": a, "start": -1, "leftIndent": 30}]}),
        json!({"paragraphIndents": [ok, {"id": a, "start": 1, "leftIndent": 30}]}),
        json!({"paragraphIndents": [ok, {"id": c, "start": paragraph, "leftIndent": 31}]}),
        json!({"paragraphIndents": [ok, {"id": c, "start": paragraph, "leftIndent": 30, "firstLineIndent": 0}]}),
        json!({"paragraphIndents": vec![ok.clone(); crate::cmd::panelcmds::MAX_PARAGRAPH_INDENTS + 1]}),
    ] {
        assert!(s.execute("text.setFormat", &bad).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{bad}");
        assert_eq!(frames_of(&s, &[a, b, c]), start, "{bad}");
    }
    // The same entry twice is one change.
    s.execute("text.setFormat", &json!({"paragraphIndents": [ok, ok]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(text_of(&s.doc().unwrap().doc, NodeId(c)).unwrap().para_at(1).left_indent, 30.0);
}

/// `leftIndentPosition` and `firstLinePosition` give the paragraphs of a threaded story indents of their own in one edit,
/// which flows the story again once, and the same positions again change nothing.
#[test]
fn marker_positions_flow_a_threaded_story_once_and_skip_a_change_that_changes_nothing() {
    let (mut s, frames) = split_story();
    let lefts = |s: &Session| -> Vec<(f64, f64)> {
        let indents = |id: &u64| {
            let t = text_of(&s.doc().unwrap().doc, NodeId(*id)).unwrap();
            (0..t.paragraph_count()).map(|i| (t.para_at(i).left_indent, t.para_at(i).first_line_indent)).collect::<Vec<_>>()
        };
        frames.iter().flat_map(indents).collect()
    };
    let steps = |s: &Session| (s.doc().unwrap().history.undo.len(), COPIED.with(std::cell::Cell::get));
    let before = lefts(&s);
    assert!(before.iter().any(|p| p.0 == 0.0) && before.iter().any(|p| p.0 == 10.0), "{before:?}");
    let (undo, copied) = steps(&s);
    let first_line = json!({"ids": frames, "firstLinePosition": 60});
    s.execute("text.setFormat", &first_line).unwrap();
    assert_eq!(steps(&s), (undo + 1, copied + 1));
    let after = lefts(&s);
    assert!(after.contains(&(0.0, 60.0)) && after.contains(&(10.0, 50.0)), "{after:?}");
    assert_eq!(after.iter().find(|p| p.0 + p.1 != 60.0), None);
    s.execute("text.setFormat", &first_line).unwrap();
    assert_eq!(steps(&s), (undo + 1, copied + 1), "nothing to change");
    // Other type that does change leaves the story as it is.
    let other = s.execute("text.create", &json!({"x": 10, "y": 900, "text": "one"})).unwrap()["id"].as_u64().unwrap();
    let (undo, copied) = steps(&s);
    let [a, b, c] = frames;
    s.execute("text.setFormat", &json!({"ids": [a, b, c, other], "firstLinePosition": 60})).unwrap();
    assert_eq!(steps(&s), (undo + 1, copied), "the story does not flow again");
    assert_eq!(type_object(&s, other).para_at(0).first_line_indent, 60.0);
}

/// The type object `id`, point type included, which [`text_of`] leaves out because it cannot be a frame.
fn type_object(s: &Session, id: u64) -> &TextObject {
    let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(NodeId(id)).map(|n| &n.kind) else { panic!("object {id} is not type") };
    t
}

/// The marker positions take the place of a paragraph's list level in the same call, stop its indents at 1296 pt, and
/// are refused beside another value for the same marker, before anything changes.
#[test]
fn marker_positions_use_the_list_level_and_refuse_conflicting_params() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 900, "height": 1000})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "one"})).unwrap()["id"].as_u64().unwrap();
    let indents = |s: &Session| {
        let para = type_object(s, id).para_at(0);
        (para.left_indent, para.first_line_indent)
    };
    let listed = json!({"ids": [id], "list": "bullet", "listLevel": 3, "leftIndentPosition": 50, "firstLinePosition": 40});
    s.execute("text.setFormat", &listed).unwrap();
    assert_eq!(indents(&s), (14.0, -10.0), "the third level is 36 pt further in");
    // The first line stays at 40 pt while the level changes too, also when the paragraph's own left indent does not.
    for (level, left, wanted) in [(1, 14, (14.0, 26.0)), (3, 50, (14.0, -10.0))] {
        s.execute("text.setFormat", &json!({"ids": [id], "listLevel": level, "leftIndentPosition": left})).unwrap();
        assert_eq!(indents(&s), wanted, "level {level}");
    }
    let undo = s.doc().unwrap().history.undo.len();
    for bad in [
        json!({"leftIndentPosition": 20, "leftIndent": 5}),
        json!({"leftIndentPosition": 20, "firstLineIndent": 5}),
        json!({"firstLinePosition": 20, "firstLineIndent": 5}),
        json!({"leftIndentPosition": 20, "firstLinePosition": 5, "moveFirstLine": true}),
        json!({"leftIndent": 20, "moveFirstLine": true}),
        json!({"moveFirstLine": false}),
        json!({"leftIndentPosition": 20, "moveFirstLine": 1}),
        json!({"leftIndentPosition": "20"}),
        json!({"leftIndentPosition": null}),
        json!({"firstLinePosition": -1}),
        json!({"firstLinePosition": 100_001}),
    ] {
        let mut p = bad.clone();
        p["ids"] = json!([id]);
        assert!(s.execute("text.setFormat", &p).is_err(), "{bad}");
        assert_eq!((indents(&s), s.doc().unwrap().history.undo.len()), ((14.0, -10.0), undo), "{bad}");
    }
    s.execute("text.setFormat", &json!({"ids": [id], "leftIndentPosition": 5000, "moveFirstLine": true})).unwrap();
    assert_eq!(indents(&s), (1296.0, -10.0));
    // The first line cannot stay 2000 pt left of the left indent.
    s.execute("text.setFormat", &json!({"ids": [id], "list": "none", "leftIndent": 0, "firstLineIndent": -1000})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [id], "leftIndentPosition": 1000})).unwrap();
    assert_eq!(indents(&s), (1000.0, -1296.0));
    // The first line stays at the edge when the paragraph leaves its list, which takes the hanging indent away.
    s.execute("text.setFormat", &json!({"ids": [id], "list": "bullet", "leftIndent": 18, "firstLineIndent": -18})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [id], "list": "none", "leftIndentPosition": 50})).unwrap();
    assert_eq!(indents(&s), (50.0, -50.0));
    // Moving both markers by zero keeps the first line at the edge when the list is removed.
    s.execute("text.setFormat", &json!({"ids": [id], "list": "bullet", "leftIndent": 18, "firstLineIndent": -18})).unwrap();
    s.execute("text.setFormat", &json!({"ids": [id], "list": "none", "leftIndentPosition": 18, "moveFirstLine": true})).unwrap();
    assert_eq!(indents(&s), (18.0, -18.0));
}

/// A number or an anti-aliasing method that the text has already leaves a threaded story as it is.
#[test]
fn a_format_the_story_has_already_does_not_flow_it_again() {
    let (mut s, [a, b, c]) = split_story();
    let numbered = json!({"ids": [a, b, c], "list": "number", "startNumber": 4, "antiAlias": "crisp"});
    s.execute("text.setFormat", &numbered).unwrap();
    let other = s.execute("text.create", &json!({"x": 10, "y": 900, "text": "one"})).unwrap()["id"].as_u64().unwrap();
    let copied = COPIED.with(std::cell::Cell::get);
    let mut again = numbered;
    again["ids"] = json!([a, b, c, other]);
    s.execute("text.setFormat", &again).unwrap();
    assert_eq!(COPIED.with(std::cell::Cell::get), copied, "the story does not flow again");
    let t = type_object(&s, other);
    assert!(t.para_at(0).list.is_some_and(|l| l.number.is_some()));
    assert_eq!(t.anti_alias, vectorcraft_doc::text::TypeAntiAlias::Crisp);
}

/// A number set or taken away in the same call as other attributes holds for a paragraph that goes on in later
/// frames, also when a frame between them is not among the objects of the call.
#[test]
fn a_number_given_with_other_attributes_holds_for_a_paragraph_split_between_frames() {
    // The number of the paragraph each frame starts in, and of the one it ends in.
    let starts = |s: &Session, frames: &[u64]| -> Vec<[Option<u32>; 2]> {
        let ends = |id: &u64| {
            let t = type_object(s, *id);
            [0, t.paragraph_count() - 1].map(|i| t.para_at(i).list.unwrap().start)
        };
        frames.iter().map(ends).collect()
    };
    let (mut s, [a, b, c]) = split_story();
    s.execute("text.setFormat", &json!({"ids": [a, b, c], "list": "number", "startNumber": 4})).unwrap();
    assert_eq!(type_object(&s, a).paragraph_count(), 1, "the first paragraph goes on in the second frame");
    assert_eq!(starts(&s, &[a, b, c]), [[Some(4), Some(4)], [Some(4), None], [None, None]]);
    s.execute("text.setFormat", &json!({"ids": [a, b, c], "restartNumbering": false, "spaceBefore": 5})).unwrap();
    assert_eq!(starts(&s, &[a, b, c]), [[None, None]; 3]);
    // A range that holds the first frame's part of the paragraph but not the second frame's sets the whole paragraph.
    let at = text(&s, b).find('\n').unwrap() + 1;
    assert!(at < text(&s, a).len(), "the range is inside the first frame's text");
    let hanging = |s: &Session| [a, b].map(|id| type_object(s, id).para_at(0).roman_hanging);
    assert_eq!(hanging(&s), [false, false]);
    s.execute("text.setFormat", &json!({"ids": [a, b], "start": at, "end": at, "startNumber": 8, "romanHangingPunctuation": true})).unwrap();
    assert_eq!(starts(&s, &[a, b]), [[Some(8), Some(8)], [Some(8), None]]);
    assert_eq!(hanging(&s), [true, true]);
    // One paragraph in three frames, the middle one of which the call leaves out.
    let story = "aaa bbb ccc ddd ".repeat(20);
    let d = s.execute("text.create", &json!({"x": 10, "y": 100, "text": story, "size": 12, "area": {"width": 150, "height": 40}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let e = s.execute("text.thread.add", &json!({"from": d, "rect": [10, 200, 150, 40]})).unwrap()["id"].as_u64().unwrap();
    let f = s.execute("text.thread.add", &json!({"from": e, "rect": [10, 300, 150, 400]})).unwrap()["id"].as_u64().unwrap();
    assert_eq!([d, e, f].map(|id| type_object(&s, id).first_para_continues), [false, true, true]);
    s.execute("text.setFormat", &json!({"ids": [d, f], "list": "number", "startNumber": 6})).unwrap();
    assert_eq!(starts(&s, &[d, e, f]), [[Some(6), Some(6)]; 3]);
}

/// Kurikaeshi Moji Shori: a frame whose first paragraph continues carries the last character of
/// that paragraph in the frames before that a repeat mark can stand for, looking past frames that
/// hold only repeat marks and stopping at the paragraph's start; a frame that starts a paragraph
/// carries none. Flowing the story and opening a file both set it.
#[test]
fn a_continued_frame_carries_the_character_a_repeat_mark_stands_for() {
    let leads = |texts: &[&str], continues: &[bool]| first_para_leads(&texts.iter().map(|t| t.to_string()).collect::<Vec<_>>(), continues, None);
    assert_eq!(leads(&["時", "々す"], &[false, true]), [None, Some('時')]);
    assert_eq!(leads(&["時", "々", "々"], &[false, true, true]), [None, Some('時'), Some('時')]);
    assert_eq!(leads(&["時\nか\u{3099}", "ゝ"], &[false, true]), [None, Some('か')]);
    assert_eq!(leads(&["時\n々", "々"], &[false, true]), [None, None]);
    assert_eq!(leads(&["時\n", "々"], &[false, false]), [None, None]);
    assert_eq!(leads(&[], &[]), Vec::<Option<char>>::new());
    // Opening a file marks the frames as they were saved.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let mut ids = Vec::new();
    for (x, text) in [(10, "日時"), (200, "々す")] {
        let id =
            s.execute("text.create", &json!({"x": x, "y": 10, "text": text, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
        ids.push(NodeId(id));
    }
    let mut d = (*s.doc().unwrap().doc).clone();
    d.text_threads = vec![ids.clone()];
    mark_continued(&mut d);
    let tb = text_of(&d, ids[1]).unwrap();
    assert!(tb.first_para_continues);
    assert_eq!(tb.first_para_lead, Some('時'));
    // Flowing the story through the frames sets it from the text each frame now holds.
    reflow(&d.clone(), &mut d);
    let (ta, tb) = (text_of(&d, ids[0]).unwrap(), text_of(&d, ids[1]).unwrap());
    assert_eq!([ta.plain_text(), tb.plain_text()].concat(), "日時々す");
    assert!(tb.first_para_continues);
    assert_eq!(tb.first_para_lead, vectorcraft_text::repeat_base(&ta.plain_text()));
}

/// A frame taken out of its thread starts its paragraph, without the character a repeat mark there stood
/// for. So does type in no thread that a file gives only that character.
#[test]
fn a_frame_that_leaves_its_thread_has_no_repeat_mark_character() {
    for command in ["text.thread.remove", "text.thread.releaseSelection", "edit.duplicate", "open"] {
        let (mut s, a, b) = setup();
        s.execute("text.thread.create", &json!({})).unwrap();
        let mut d = (*s.doc().unwrap().doc).clone();
        let Some(NodeKind::Text(t)) = d.node_mut(NodeId(b)).map(|n| &mut n.kind) else { panic!("not text") };
        assert!(t.first_para_continues);
        t.first_para_lead = Some('時');
        let mut left = b;
        if command == "open" {
            t.first_para_continues = false;
            d.text_threads.clear();
            s = Session::new();
            s.add_document(d, None);
        } else {
            s.doc_mut().unwrap().doc = std::sync::Arc::new(d);
            let ids = if command == "text.thread.remove" { vec![a, b] } else { vec![b] };
            s.execute("select.set", &json!({ "ids": ids })).unwrap();
            if command == "edit.duplicate" {
                left = s.execute(command, &json!({"dx": 200})).unwrap()["ids"][0].as_u64().unwrap();
            } else {
                s.execute(command, &json!({})).unwrap();
            }
        }
        let t = text_of(&s.doc().unwrap().doc, NodeId(left)).unwrap();
        assert_eq!((t.first_para_continues, t.first_para_lead), (false, None), "{command}");
    }
}

/// Two threaded frames of hyphenated Greek that hold `texts`, each as wide as `λέγον-` and two lines
/// high.
fn greek_thread(texts: [&str; 2]) -> (Session, [u64; 2]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let style = vectorcraft_doc::CharStyle { language: Some("el".into()), ..Default::default() };
    let line = vectorcraft_text::layout(
        vectorcraft_text::FontDb::global(),
        &TextObject::point(craft_geom::Point::ZERO, "λέγον-", vectorcraft_doc::CharStyle::default()),
    );
    let width = line.lines[0].x1 - line.lines[0].x0 + 1.0;
    let area = json!({"width": width, "height": 34});
    let ids = [10, 200].map(|x| new_id(s.execute("text.create", &json!({"x": x, "y": 10, "text": "x", "area": area})).unwrap()));
    s.edit("Fill", |d, _| {
        for (id, text) in ids.iter().zip(texts) {
            if let Some(NodeKind::Text(t)) = d.node_mut(NodeId(*id)).map(|n| &mut n.kind) {
                t.runs = vec![TextRun::new(text, style.clone())];
                t.set_all_paras(ParaStyle { hyphenate: true, justify: vectorcraft_doc::Justify::JustifyLeft, ..Default::default() });
            }
        }
        d.text_threads = vec![ids.map(NodeId).to_vec()];
        Ok(())
    })
    .unwrap();
    assert_eq!([text(&s, ids[0]), text(&s, ids[1])], texts, "each frame keeps its words");
    (s, ids)
}

/// Whether the first and the last paragraph of a frame are marked as polytonic Greek, and how
/// many characters it sets before its first hyphen.
fn greek_frame_breaks(t: &TextObject) -> ((bool, bool), Option<usize>) {
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let at = laid.glyphs.iter().find(|g| g.len == 0).map(|g| t.plain_text()[..g.byte].chars().count());
    ((t.polytonic_ends.first, t.polytonic_ends.last), at)
}

fn greek_breaks(d: &Document, id: u64) -> ((bool, bool), Option<usize>) {
    greek_frame_breaks(text_of(d, NodeId(id)).unwrap())
}

/// A word breaks by the spelling of its whole paragraph when the polytonic letter is in another
/// frame of the thread: an edit there, its undo and a break of the thread lay the word out again.
#[test]
fn a_greek_word_follows_the_spelling_of_its_paragraph_in_another_frame() {
    let (mut s, [a, b]) = greek_thread(["λέγοντες ", "ἔχοντες"]);
    let breaks = |s: &Session, id: u64| greek_breaks(&s.doc().unwrap().doc, id);
    assert_eq!(breaks(&s, a), ((true, true), Some(5)));
    s.execute("text.editRange", &json!({"id": b, "start": 0, "end": "ἔ".len(), "insert": "έ"})).unwrap();
    assert_eq!([text(&s, a), text(&s, b)], ["λέγοντες ", "έχοντες"]);
    assert_eq!(breaks(&s, a), ((false, false), Some(4)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(breaks(&s, a), ((true, true), Some(5)));
    s.execute("text.thread.setNeighbor", &json!({"id": a, "side": "next", "neighbor": null})).unwrap();
    assert_eq!([text(&s, a), text(&s, b)], ["λέγοντες ", "ἔχοντες"]);
    assert_eq!(breaks(&s, a), ((false, false), Some(4)), "a story of its own");
    assert_eq!(breaks(&s, b).0, (false, false), "its own text says what it is in");
}

/// Opening a file marks threaded frames by the text they hold. Copying a frame with a fresh ID
/// preserves its marks, and restarting frames outside a thread clears them.
#[test]
fn polytonic_marks_are_set_on_open_and_dropped_out_of_a_thread() {
    let (s, [a, b]) = greek_thread(["λέγοντες ", "ἔχοντες"]);
    let mut d = (*s.doc().unwrap().doc).clone();
    for id in [a, b] {
        if let Some(NodeKind::Text(t)) = d.node_mut(NodeId(id)).map(|n| &mut n.kind) {
            t.polytonic_ends = PolytonicEnds::default();
        }
    }
    assert_eq!(greek_breaks(&d, a).1, Some(4));
    mark_continued(&mut d);
    assert_eq!(greek_breaks(&d, a), ((true, true), Some(5)));
    assert_eq!(greek_breaks(&d, b).0, (true, true));
    let first = d.node(NodeId(a)).unwrap().clone();
    let copy = d.reid(&first);
    assert!(matches!(&copy.kind, NodeKind::Text(t) if t.polytonic_ends.first && t.polytonic_ends.last));
    d.text_threads.clear();
    restart_all_unthreaded_counts(&mut d);
    assert_eq!(greek_breaks(&d, a), ((false, false), Some(4)));
}

/// A symbol made of a thread keeps the line breaks of its frames, and a duplicate of one frame is a
/// story of its own.
#[test]
fn symbol_art_keeps_polytonic_marks_and_an_unthreaded_duplicate_drops_them() {
    let (mut s, [a, b]) = greek_thread(["λέγοντες ", "ἔχοντες"]);
    s.execute("symbol.new", &json!({"name": "Greek", "ids": [a, b], "keepArt": true})).unwrap();
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let duplicate = s.execute("edit.duplicate", &json!({"dx": 10})).unwrap()["ids"][0].as_u64().unwrap();

    let d = &s.doc().unwrap().doc;
    let symbol = d.symbols.iter().find(|symbol| symbol.name == "Greek").unwrap();
    let [first, second] = symbol.art.children().unwrap().as_slice() else { panic!("expected two frames in the symbol") };
    let (NodeKind::Text(first), NodeKind::Text(second)) = (&first.kind, &second.kind) else { panic!("expected text frames") };
    assert_eq!([first.plain_text(), second.plain_text()], ["λέγοντες ", "ἔχοντες"]);
    assert_eq!(greek_frame_breaks(first), ((true, true), Some(5)));
    assert_eq!(second.polytonic_ends, PolytonicEnds { first: true, last: true });
    assert_eq!(greek_breaks(d, duplicate), ((false, false), Some(4)));
}

/// The last frame of a thread goes into a symbol without the text it has no room for. Its words break
/// there as on the page, by the spelling of the paragraph the shown text ends in.
#[test]
fn symbol_art_of_a_last_frame_breaks_greek_by_the_paragraph_it_shows() {
    for (story, marks, shown) in
        [("λέγοντες έχοντες\nἔχοντες", (false, true), (false, false)), ("λέγοντες ἔχοντες\nέχοντες", (true, false), (true, true))]
    {
        let (mut s, [_, b]) = greek_thread(["λέγοντες\n", story]);
        let (page, at) = greek_breaks(&s.doc().unwrap().doc, b);
        assert_eq!(page, marks, "{story}: on the page");
        assert_eq!(at, Some(if marks.0 { 5 } else { 4 }), "{story}: on the page");
        s.execute("symbol.new", &json!({"name": "Greek", "ids": [b], "keepArt": true})).unwrap();

        let d = &s.doc().unwrap().doc;
        let symbol = d.symbols.iter().find(|symbol| symbol.name == "Greek").unwrap();
        let mut copy = None;
        symbol.art.walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                copy = Some(t);
            }
        });
        let copy = copy.unwrap();
        assert_eq!(copy.plain_text(), "λέγοντες ", "{story}: only the text it shows");
        assert_eq!(greek_frame_breaks(copy), (shown, at), "{story}: in the symbol");
    }
}

/// A frame whose type becomes outlines takes its polytonic letter out of the thread, and the frames
/// that stay break their words by the text they hold.
#[test]
fn a_frame_that_leaves_its_thread_takes_its_greek_spelling_along() {
    let (s, [a, b]) = greek_thread(["λέγοντες ", "ἔχοντες"]);
    let mut d = (*s.doc().unwrap().doc).clone();
    let was = frames(&d);
    d.node_mut(NodeId(b)).unwrap().kind = Node::group(NodeId(b), vec![]).kind;
    leave_threads(&mut d, &was);
    assert!(d.text_threads.is_empty());
    assert_eq!(greek_breaks(&d, a), ((false, false), Some(4)));
}

/// When the second of four frames is missing or becomes point type or a group, the last two stay
/// threaded and the remaining frames keep their text and glyph positions. A copy with all frames
/// keeps the whole thread. A copy with no frames has no threads.
#[test]
fn a_copy_without_a_frame_of_a_thread_threads_the_neighbors_that_are_left() {
    let (mut s, [a, b, c]) = three_frames(&TEXT.repeat(4), 60.0);
    s.execute("text.setFormat", &json!({"ids": [a, b, c], "firstLineIndent": 20})).unwrap();
    s.execute("text.thread.add", &json!({"from": c, "rect": [200, 100, 150, 120]})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let d = doc.text_threads[0][3].0;
    let look = |doc: &Document, id: u64| {
        let t = text_of(doc, NodeId(id)).unwrap();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let glyphs: Vec<_> = lay.glyphs.iter().map(|g| (g.gid, [g.origin.x, g.origin.y].map(|v| (v * 1e3).round()))).collect();
        (t.plain_text(), glyphs)
    };
    assert!(!text(&s, d).is_empty() && [b, c, d].iter().all(|id| text_of(&doc, NodeId(*id)).unwrap().first_para_continues));

    let mut point = text_of(&doc, NodeId(b)).unwrap().clone();
    point.kind = TextKind::Point;
    let replacements =
        [("missing", None), ("point type", Some(NodeKind::Text(Box::new(point)))), ("group", Some(Node::group(NodeId(b), vec![]).kind))];
    for (case, replacement) in replacements {
        let mut copy = (*doc).clone();
        if let Some(kind) = replacement {
            copy.node_mut(NodeId(b)).unwrap().kind = kind;
        } else {
            copy.remove(NodeId(b)).unwrap();
        }
        keep_held_frames(&mut copy);
        assert_eq!(copy.text_threads, [[NodeId(c), NodeId(d)]], "{case}");
        restart_all_unthreaded_counts(&mut copy);
        mark_continued(&mut copy);
        for id in [a, c, d] {
            assert_eq!(look(&copy, id), look(&doc, id), "{case}, frame {id}");
        }
    }

    let mut empty = (*doc).clone();
    for id in [a, b, c, d] {
        empty.remove(NodeId(id)).unwrap();
    }
    keep_held_frames(&mut empty);
    assert!(empty.text_threads.is_empty());

    let mut whole = (*doc).clone();
    keep_held_frames(&mut whole);
    assert_eq!(whole.text_threads, doc.text_threads);
    assert!(std::sync::Arc::ptr_eq(&whole.layers[0], &doc.layers[0]));
}

/// When two neighbors need different indents for a shared paragraph, every frame of the run they are in stands alone,
/// also the last one, which agrees with the frame before it. Each keeps its glyph positions.
#[test]
fn a_copy_keeps_opposite_direction_list_continuations_in_separate_frames() {
    use vectorcraft_doc::text::{Bullet, ParaList};

    let listed = ParaStyle {
        left_indent: 18.0,
        first_line_indent: -18.0,
        right_indent: 6.0,
        list: Some(ParaList::bulleted(Bullet::Dot)),
        ..Default::default()
    };
    let mut doc = Document::new(960.0, 60.0);
    let layer = doc.default_layer().unwrap();
    let ids = [(0.0, "Start "), (240.0, "שלום עולם "), (480.0, "Hello world "), (720.0, "and more")].map(|(x, text)| {
        let mut t = TextObject::point(kurbo::Point::ZERO, text, vectorcraft_doc::CharStyle::default());
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 240.0, 60.0)) };
        t.set_all_paras(listed.clone());
        t.first_para_continues = x > 0.0;
        let id = doc.alloc_id();
        doc.insert(Some(layer), usize::MAX, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
        id
    });
    doc.text_threads = vec![ids.to_vec()];
    let [first, second, third, fourth] = ids;
    let glyphs = |doc: &Document, id| {
        let t = text_of(doc, id).unwrap();
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        layout.glyphs.iter().map(|g| (g.gid, [g.origin.x, g.origin.y].map(|v| (v * 1e3).round()))).collect::<Vec<_>>()
    };

    let mut copy = doc.clone();
    copy.remove(first).unwrap();
    keep_held_frames(&mut copy);
    reflow(&Document::new(1.0, 1.0), &mut copy);
    restart_all_unthreaded_counts(&mut copy);
    mark_continued(&mut copy);
    assert!(copy.text_threads.is_empty(), "{:?}", copy.text_threads);
    for id in [second, third, fourth] {
        let expected = glyphs(&doc, id);
        assert!(!expected.is_empty());
        assert_eq!(glyphs(&copy, id), expected, "frame {}", id.0);
    }
    // The last two frames agree: without the one that differs, they stay threaded.
    let mut copy = doc.clone();
    copy.remove(second).unwrap();
    keep_held_frames(&mut copy);
    assert_eq!(copy.text_threads, [[third, fourth]]);
}

/// Kurikaeshi Moji Shori: the leads of a thread whose frames hold only repeat marks come from one
/// pass over the frames, each frame's text gone through once, not once for every frame after it.
#[test]
fn continued_frame_leads_go_through_each_frame_once() {
    let n = 2000;
    let mut texts = vec!["時".to_string()];
    texts.extend(std::iter::repeat_n("々\u{2028}".to_string(), n - 1));
    let continues: Vec<bool> = (0..n).map(|k| k > 0).collect();
    let before = lead_scans();
    let leads = first_para_leads(&texts, &continues, None);
    assert!(lead_scans() - before <= n, "{} frame texts gone through for {n} frames", lead_scans() - before);
    assert_eq!(leads.first(), Some(&None));
    assert!(leads.iter().skip(1).all(|l| *l == Some('時')));
    // A paragraph break stops the carry, and a frame that starts a paragraph carries nothing.
    let leads = first_para_leads(&["時".into(), "々\nす".into(), "々".into(), "日".into(), "々".into()], &[false, true, true, false, true], None);
    assert_eq!(leads, [None, Some('時'), Some('す'), None, Some('日')]);
}

#[test]
fn review_settled_thread_does_not_rewrite_its_opacity_mask() {
    let (mut session, a, b) = setup();
    session.execute("text.thread.create", &json!({})).unwrap();
    let before = (*session.doc().unwrap().doc).clone();
    let mut doc = before.clone();
    let (a, b) = (NodeId(a), NodeId(b));
    let layer = doc.default_layer().unwrap();
    // A layout refresh can change a frame without changing what fits.
    doc.node_mut(a).unwrap().name = Some("First frame".into());
    let mask_art = super::super::maskedit::mask_group(doc.layers[0].children().unwrap().clone());
    let object = doc.alloc_id();
    let mut host = Node::group(object, vec![]);
    host.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
    doc.layers.push(std::sync::Arc::new(host));
    doc.mask_edit = Some(vectorcraft_doc::MaskEdit { object, layer });
    let editing = doc.clone();
    reflow(&before, &mut doc);
    assert!(!super::super::maskedit::sync(&mut doc), "a settled thread must leave the stored mask art alone");
    assert!(doc.mask_edit.is_some());
    assert!([a, b].into_iter().all(|id| std::ptr::eq(editing.node(id).unwrap(), doc.node(id).unwrap())));
}

/// A group listed twice is copied twice, and the thread inside each copy is a thread of its own.
#[test]
fn copying_a_threaded_group_listed_twice_threads_both_copies() {
    let (mut s, a, b) = setup();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("object.transform", &json!({"ids": [group, group], "matrix": [1, 0, 0, 1, 0, 100], "copy": true})).unwrap();
    let mut want = vec![vec![a, b]];
    for id in r["ids"].as_array().unwrap() {
        let copy = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        want.push(copy.children().unwrap().iter().map(|k| k.id.0).collect());
    }
    assert_eq!(want.len(), 3, "two copies");
    assert_eq!(threads(&s), want);
}

/// Threading a frame that keeps the lines its file laid it out in composes its text: it shows all
/// of its share, and one that holds the whole story keeps no lines of its own either.
#[test]
fn threading_a_frame_with_its_files_lines_composes_the_story() {
    use vectorcraft_doc::{TextKind, TextObject};
    let db = vectorcraft_text::FontDb::global();
    let boxed = |x: f64, text: &str, width: f64, height: f64| {
        let mut t = TextObject::point(kurbo::Point::ZERO, text, vectorcraft_doc::CharStyle::default());
        t.xf = kurbo::Affine::IDENTITY;
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + width, height)) };
        t
    };
    let long = TEXT.repeat(4);
    let ends = |t: &TextObject| -> Vec<usize> { vectorcraft_text::layout(db, t).lines.iter().map(|l| l.end).collect() };
    let from_file = |text: &str, w: f64, height: f64| {
        let mut t = boxed(0.0, text, w, height);
        t.keep_source_lines(ends(&boxed(0.0, text, w * 1.008, 2000.0)), vec![]);
        t
    };
    // A frame whose file's lines, a little wider, show more of the text than fits once it is composed.
    let width = (240..480)
        .map(|w| f64::from(w) / 2.0)
        .find(|&w| {
            ends(&from_file(&long, w, 60.0)).last().is_some_and(|&end| vectorcraft_text::layout(db, &boxed(0.0, &long[..end], w, 60.0)).overflow)
        })
        .expect("a width whose file's lines show more");
    for (text, height) in [(long.as_str(), 60.0), (long.as_str(), 2000.0)] {
        let mut doc = Document::new(900.0, 2000.0);
        let ids = [from_file(text, width, height), boxed(400.0, "", 200.0, 2000.0)].map(|t| {
            let id = doc.alloc_id();
            let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
            layer.children_mut().unwrap().push(std::sync::Arc::new(Node::new(id, NodeKind::Text(Box::new(t)))));
            id
        });
        doc.text_threads = vec![ids.to_vec()];
        reflow(&Document::new(1.0, 1.0), &mut doc);
        let [first, second] = ids.map(|id| text_of(&doc, id).unwrap().clone());
        assert!(first.source_lines.is_none(), "{height}");
        assert!(!vectorcraft_text::layout(db, &first).overflow, "{height}: the frame shows all of its share");
        assert_eq!(first.plain_text() + &second.plain_text(), text, "{height}");
    }
}
