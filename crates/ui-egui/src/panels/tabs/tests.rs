use super::*;
use vectorcraft_engine::Session;

/// Applies `f` to the ruler's values for the current paragraph and sends the result through the
/// same path a ruler edit takes.
fn edit_ruler(app: &mut VectorcraftApp, f: impl FnOnce(&mut RulerValues)) {
    let (node, para, span) = current_para(app).unwrap();
    let before = ruler_values(&para, &para.tabs);
    let mut after = before.clone();
    f(&mut after);
    apply_ruler_edit(app, &node, &para, span, &before, &after, false);
}

/// Moves both indent markers by `by` points, as a drag of the lower marker with the box does: the
/// first line's indent is relative to the left one, so it goes along.
fn move_box(v: &mut RulerValues, by: f32) {
    v.left_indent += by;
}

/// Moves the upper (first-line) marker to `at` points, as its drag does: the first line's indent is
/// relative to the left one.
fn upper_to(v: &mut RulerValues, at: f32) {
    v.first_line_indent = at - v.left_indent;
}

/// Moves the lower (left) marker alone to `at` points, as its drag does: the first line stays where it is.
fn lower_to(v: &mut RulerValues, at: f32) {
    v.first_line_indent -= at - v.left_indent;
    v.left_indent = at;
}

/// A left-aligned stop with no leader at `position`, as a click on the ruler adds one.
fn stop_at(position: f32) -> RulerStop {
    RulerStop::new(position, RulerAlign::Left, TabLeader::None)
}

/// Types `value` in the X field, as the field does for the stop or marker picked on the ruler.
fn type_position(app: &mut VectorcraftApp, value: f64) {
    let start = position_start(app).expect("a text paragraph is selected");
    preview_position(app, &start, value, Live::Released);
}

/// Runs the panel menu command `id` (`ui.tabs.*`) on the app.
fn tab_command(app: &mut VectorcraftApp, id: &str) {
    app.run(id, json!({})).unwrap();
}

/// The stops' positions of the current text.
fn stop_positions(app: &VectorcraftApp) -> Vec<f64> {
    current(app).unwrap().1.iter().map(|s| s.position).collect()
}

/// A rectangle and two area texts, the first with a stop at 40 pt and the second with one at
/// 90 pt, nothing selected. → the app and the ids of the rectangle and the two texts.
fn mixed_selection_app() -> (VectorcraftApp, [u64; 3]) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let rect = id(app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 40, "height": 40})).unwrap());
    let a = id(app.run("text.create", json!({"x": 10, "y": 20, "text": "a\tb", "area": {"width": 300, "height": 60}})).unwrap());
    let b = id(app.run("text.create", json!({"x": 10, "y": 100, "text": "c\td", "area": {"width": 250, "height": 60}})).unwrap());
    for (text, position) in [(a, 40), (b, 90)] {
        app.run("select.set", json!({"ids": [text]})).unwrap();
        app.run("text.tabs.set", json!({"stops": [{"position": position}]})).unwrap();
    }
    app.run("select.set", json!({"ids": []})).unwrap();
    (app, [rect, a, b])
}

/// With a rectangle selected first and a text after it, the panel shows the text's stops on its
/// ruler, not the "No text selected" state.
#[test]
fn the_ruler_shows_text_selected_after_an_object_that_is_not_text() {
    let (mut app, [rect, a, _]) = mixed_selection_app();
    app.run("select.set", json!({"ids": [rect, a]})).unwrap();
    let (node, stops, span) = current(&app).unwrap();
    assert_eq!(node.id.0, a);
    assert_eq!(stops.iter().map(|s| s.position).collect::<Vec<_>>(), [40.0]);
    assert_eq!(span, 300.0);
}

/// With a group selected first whose text follows a rectangle in it, the panel shows that text's
/// stops, ahead of a text selected after the group.
#[test]
fn the_ruler_shows_text_inside_a_selected_group() {
    let (mut app, [rect, a, b]) = mixed_selection_app();
    app.run("select.set", json!({"ids": [rect, b]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group, a]})).unwrap();
    let (node, stops, span) = current(&app).unwrap();
    assert_eq!(node.id.0, b);
    assert_eq!(stops.iter().map(|s| s.position).collect::<Vec<_>>(), [90.0]);
    assert_eq!(span, 250.0);
}

/// A stop added on the ruler of a mixed selection sets the first text's stops plus the new one on
/// every selected text, and leaves the rectangle as it was.
#[test]
fn a_stop_added_on_a_mixed_selection_sets_every_selected_text() {
    let (mut app, [rect, a, b]) = mixed_selection_app();
    let shape = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(rect)).unwrap().clone();
    let before = shape(&app);
    app.run("select.set", json!({"ids": [rect, a, b]})).unwrap();
    edit_ruler(&mut app, |v| v.stops.push(stop_at(60.0)));
    for text in [a, b] {
        assert_eq!(text_of(&app, text).para_at(0).tabs.iter().map(|s| s.position).collect::<Vec<_>>(), [40.0, 60.0], "text {text}");
    }
    assert_eq!(shape(&app), before);
}

fn indent_app(left: f64, first: f64) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 20, "text": "one\ntwo", "area": {"width": 300, "height": 100}})).unwrap();
    app.run("text.setFormat", json!({"leftIndent": left, "firstLineIndent": first})).unwrap();
    app
}

fn indent_values(app: &VectorcraftApp, paragraph: usize) -> (f64, f64) {
    let (node, _, _) = current(app).unwrap();
    let NodeKind::Text(t) = node.kind else { panic!("selected text") };
    let p = t.para_at(paragraph);
    (p.left_indent, p.first_line_indent)
}

#[test]
fn upper_and_lower_marker_drags_map_indents_and_undo_once() {
    let mut app = indent_app(24.0, 12.0);
    let before = app.session.active().unwrap().history.undo.len();
    edit_ruler(&mut app, |v| upper_to(v, 60.0));
    assert_eq!(indent_values(&app, 0), (24.0, 36.0));
    assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(indent_values(&app, 0), (24.0, 12.0));
    let before = app.session.active().unwrap().history.undo.len();
    edit_ruler(&mut app, |v| lower_to(v, 40.0));
    assert_eq!(indent_values(&app, 0), (40.0, -4.0));
    assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1);
    let before = app.session.active().unwrap().history.undo.len();
    edit_ruler(&mut app, |v| move_box(v, 10.0));
    assert_eq!(indent_values(&app, 0), (50.0, -4.0));
    assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1);
}

#[test]
fn mixed_indent_upper_marker_keeps_each_left_indent_in_one_undo_step() {
    let mut app = indent_app(24.0, 12.0);
    let id = current(&app).unwrap().0.id.0;
    app.run("text.setFormat", json!({"id": id, "start": 4, "end": 4, "leftIndent": 60, "firstLineIndent": -10})).unwrap();
    let before = app.session.active().unwrap().history.undo.len();
    edit_ruler(&mut app, |v| upper_to(v, 70.0));
    assert_eq!(indent_values(&app, 0), (24.0, 46.0));
    assert_eq!(indent_values(&app, 1), (60.0, 10.0));
    assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(indent_values(&app, 0), (24.0, 12.0));
    assert_eq!(indent_values(&app, 1), (60.0, -10.0));

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let a = app.run("text.create", json!({"x": 10, "y": 20, "text": "one", "area": {"width": 300, "height": 100}})).unwrap()["id"].clone();
    let b = app.run("text.create", json!({"x": 10, "y": 140, "text": "two", "area": {"width": 300, "height": 100}})).unwrap()["id"].clone();
    app.run("text.setFormat", json!({"id": a, "leftIndent": 24, "firstLineIndent": 12})).unwrap();
    app.run("text.setFormat", json!({"id": b, "leftIndent": 60, "firstLineIndent": -10})).unwrap();
    app.run("select.set", json!({"ids": [a, b.clone()]})).unwrap();
    assert_eq!(current_para(&app).unwrap().1.left_indent, 24.0);
    edit_ruler(&mut app, |v| upper_to(v, 70.0));
    assert_eq!(indent_values(&app, 0), (24.0, 46.0));
    let second = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(b.as_u64().unwrap())).unwrap();
    let NodeKind::Text(second) = &second.kind else { panic!("second text") };
    assert_eq!((second.para_at(0).left_indent, second.para_at(0).first_line_indent), (60.0, 10.0));
}

#[test]
fn lower_marker_keeps_each_first_line_position_in_one_undo_step() {
    let mut app = indent_app(24.0, 12.0);
    let id = current(&app).unwrap().0.id.0;
    app.run("text.setFormat", json!({"id": id, "start": 4, "end": 7, "firstLineIndent": 28})).unwrap();
    assert_eq!(indent_values(&app, 0), (24.0, 12.0));
    assert_eq!(indent_values(&app, 1), (24.0, 28.0));
    let before = app.session.active().unwrap().history.undo.len();
    edit_ruler(&mut app, |v| lower_to(v, 40.0));
    assert_eq!(indent_values(&app, 0), (40.0, -4.0));
    assert_eq!(indent_values(&app, 1), (40.0, 12.0));
    assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(indent_values(&app, 0), (24.0, 12.0));
    assert_eq!(indent_values(&app, 1), (24.0, 28.0));
    let before = app.session.active().unwrap().history.undo.len();
    edit_ruler(&mut app, |v| move_box(v, 16.0));
    assert_eq!(indent_values(&app, 0), (40.0, 12.0));
    assert_eq!(indent_values(&app, 1), (40.0, 28.0));
    assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1);
}

/// After Select All in threaded text, a marker change keeps the left indent and first-line position
/// of each paragraph in every frame of the story, when the edited frame's paragraphs agree and
/// another frame's differ.
#[test]
fn indent_markers_after_select_all_keep_each_story_paragraphs_indents() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let story = (1..=12).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
    let a = app.run("text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 200, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    app.run("text.setFormat", json!({"ids": [a], "leftIndent": 24, "firstLineIndent": 12})).unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [300, 10, 200, 250]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [b], "leftIndent": 60, "firstLineIndent": -10})).unwrap();
    let paragraphs = |app: &VectorcraftApp| -> Vec<(u64, f64, f64)> {
        let st = app.session.active().unwrap();
        [a, b]
            .into_iter()
            .flat_map(|id| match &st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
                NodeKind::Text(t) => {
                    (0..t.paragraph_count()).map(|i| (id, t.para_at(i).left_indent, t.para_at(i).first_line_indent)).collect::<Vec<_>>()
                }
                _ => panic!("not text"),
            })
            .collect()
    };
    assert!(paragraphs(&app).iter().any(|p| p.1 == 24.0) && paragraphs(&app).iter().any(|p| p.1 == 60.0), "{:?}", paragraphs(&app));
    let select_all = |app: &mut VectorcraftApp| {
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
        app.run("select.all", json!({})).unwrap();
        assert_eq!(super::super::character::text_story(app), Some(vec![vectorcraft_doc::NodeId(a), vectorcraft_doc::NodeId(b)]));
    };
    select_all(&mut app);

    let before = paragraphs(&app);
    let (node, para, span) = current_para(&app).unwrap();
    assert_eq!(node.id.0, a);
    let targets = indent_targets(&app, &node);
    set_marker(&mut app, IndentMarker::Upper, 70.0, &para, span, &targets, false);
    let after = paragraphs(&app);
    assert_eq!(after.len(), before.len());
    for (was, now) in before.iter().zip(&after) {
        assert_eq!((now.1, now.1 + now.2), (was.1, 70.0), "a paragraph of frame {} keeps its left indent: {after:?}", now.0);
    }
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(paragraphs(&app), before);

    select_all(&mut app);
    let (node, para, span) = current_para(&app).unwrap();
    let targets = indent_targets(&app, &node);
    set_marker(&mut app, IndentMarker::Lower, 40.0, &para, span, &targets, false);
    let after = paragraphs(&app);
    assert_eq!(after.len(), before.len());
    for (was, now) in before.iter().zip(&after) {
        assert_eq!((now.1, now.1 + now.2), (40.0, was.1 + was.2), "a paragraph of frame {} keeps its first-line position: {after:?}", now.0);
    }
}

/// After Select All in threaded text with mixed indents, a marker change that makes the first
/// frame's paragraphs wrap onto more lines pushes text into the next frame while the change is
/// applied. Every paragraph of the story still gets the new position: the upper marker keeps each
/// left indent, and the lower marker keeps each first-line position.
#[test]
fn indent_markers_after_select_all_follow_text_that_reflows_into_the_next_frame() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 1000})).unwrap();
    let story = (1..=12).map(|i| format!("p{i} aaa bbb ccc")).collect::<Vec<_>>().join("\n");
    let a = app.run("text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 200, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [300, 10, 200, 950]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [b], "leftIndent": 10})).unwrap();
    // Each paragraph of the story by its first word, with its left indent and first-line position;
    // a paragraph continued from the frame before is counted once. No paragraph of the story is
    // empty, so an empty piece (after a frame's last line break) is not one.
    let paragraphs = |app: &VectorcraftApp| -> Vec<(String, f64, f64)> {
        let st = app.session.active().unwrap();
        [a, b]
            .into_iter()
            .flat_map(|id| match &st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
                NodeKind::Text(t) => t
                    .plain_text()
                    .split('\n')
                    .enumerate()
                    .filter(|(i, text)| !text.is_empty() && (*i > 0 || !t.first_para_continues))
                    .map(|(i, text)| {
                        let p = t.para_at(i);
                        (text.split(' ').next().unwrap_or_default().to_string(), p.left_indent, p.left_indent + p.first_line_indent)
                    })
                    .collect::<Vec<_>>(),
                _ => panic!("not text"),
            })
            .collect()
    };
    let in_a = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text().len(),
        _ => panic!("not text"),
    };
    // Select All in the first frame and move `marker` to `to` → the story's paragraphs before and
    // after.
    let apply = |app: &mut VectorcraftApp, marker, to| {
        let before = paragraphs(app);
        assert_eq!(before.len(), 12, "{before:?}");
        let shown = in_a(app);
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
        app.run("select.all", json!({})).unwrap();
        let (node, para, span) = current_para(app).unwrap();
        let targets = indent_targets(app, &node);
        set_marker(app, marker, to, &para, span, &targets, false);
        let after = paragraphs(app);
        assert!(in_a(app) < shown, "the first frame holds less text once it wraps: {} of {shown} bytes, {after:?}", in_a(app));
        assert_eq!(after.iter().map(|p| &p.0).collect::<Vec<_>>(), before.iter().map(|p| &p.0).collect::<Vec<_>>());
        (before, after)
    };
    let (before, after) = apply(&mut app, IndentMarker::Upper, 150.0);
    assert!(before.iter().any(|p| p.1 == 0.0) && before.iter().any(|p| p.1 == 10.0), "{before:?}");
    for (was, now) in before.iter().zip(&after) {
        assert_eq!((now.1, now.2), (was.1, 150.0), "{} keeps its left indent and starts at 150 pt: {after:?}", now.0);
    }
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(paragraphs(&app), before);
    // First lines at 150 and 160 pt; a left indent of 180 pt leaves room for one word a line.
    app.run("text.setFormat", json!({"ids": [a, b], "firstLineIndent": 150})).unwrap();
    let (before, after) = apply(&mut app, IndentMarker::Lower, 180.0);
    assert!(before.iter().any(|p| p.2 == 150.0) && before.iter().any(|p| p.2 == 160.0), "{before:?}");
    for (was, now) in before.iter().zip(&after) {
        assert_eq!((now.1, now.2), (180.0, was.2), "{} is indented 180 pt and keeps its first-line position: {after:?}", now.0);
    }
}

/// A story of twelve paragraphs that wrap, threaded through three frames: the first two frames each
/// end inside a paragraph, which runs on into the next frame. → the app and the frames in thread
/// order.
fn split_story_app() -> (VectorcraftApp, [u64; 3]) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 900, "height": 1000})).unwrap();
    // Each paragraph takes more lines than a short frame holds.
    let words = "aaa bbb ccc ddd eee fff ggg hhh iii jjj ".repeat(3);
    let story = (1..=12).map(|i| format!("p{i} {}", words.trim_end())).collect::<Vec<_>>().join("\n");
    let a = app.run("text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 50}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [300, 10, 150, 50]})).unwrap()["id"].as_u64().unwrap();
    let c = app.run("text.thread.add", json!({"from": b, "rect": [600, 10, 250, 950]})).unwrap()["id"].as_u64().unwrap();
    for id in [b, c] {
        assert!(text_of(&app, id).first_para_continues, "frame {id} starts inside a paragraph: {:?}", text_of(&app, id).plain_text());
    }
    (app, [a, b, c])
}

fn text_of(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

/// With the Selection tool, tab stops set in the panel go to every paragraph of every frame of a
/// selected threaded story, its locked and hidden frames included.
#[test]
fn selection_tool_tab_stops_reach_every_frame_of_the_story() {
    let (mut app, frames) = split_story_app();
    app.run("select.set", json!({"ids": [frames[1]]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.set", json!({"ids": [frames[2]]})).unwrap();
    app.run("object.hide", json!({})).unwrap();
    app.run("select.set", json!({"ids": [frames[0]]})).unwrap();
    let stop = TabStop { position: 36.0, align: Default::default(), leader: String::new(), align_on: '.' };
    assert!(apply(&mut app, std::slice::from_ref(&stop)));
    for id in frames {
        let t = text_of(&app, id);
        let tabs: Vec<_> = (0..t.paragraph_count()).map(|i| t.para_at(i).tabs.clone()).collect();
        assert!(!tabs.is_empty(), "frame {id} holds a paragraph");
        assert!(tabs.iter().all(|tabs| *tabs == [stop.clone()]), "frame {id} takes the stop");
    }
}

/// With the Selection tool, Clear All Tabs is on when only another frame of the selected story has
/// tab stops, and clears them there.
#[test]
fn clear_all_tabs_is_on_when_another_frame_of_the_story_has_stops() {
    let (mut app, [a, b, c]) = split_story_app();
    app.run("text.tabs.set", json!({"ids": [c], "stops": [{"position": 36}]})).unwrap();
    app.run("select.set", json!({"ids": [c]})).unwrap();
    app.run("object.hide", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert!(current(&app).unwrap().1.is_empty(), "the selected frame has no stops");
    assert!(story_has_tabs(&app));
    super::super::paragraph::run_on_paragraphs(&mut app, "text.tabs.clear", json!({})).unwrap();
    for id in [a, b, c] {
        let t = text_of(&app, id);
        assert!((0..t.paragraph_count()).all(|i| t.para_at(i).tabs.is_empty()), "frame {id} has no stops");
    }
    assert!(!story_has_tabs(&app));
}

/// Each paragraph of the story of `frames` by its first word, with its left indent and first-line
/// position, counted once; each piece of a paragraph split between frames has the same values.
fn story_paragraphs(app: &VectorcraftApp, frames: &[u64]) -> Vec<(String, f64, f64)> {
    let mut out: Vec<(String, f64, f64)> = vec![];
    for (k, id) in frames.iter().enumerate() {
        let t = text_of(app, *id);
        for (i, text) in t.plain_text().split('\n').enumerate() {
            let p = t.para_at(i);
            let values = (p.left_indent, p.left_indent + p.first_line_indent);
            if i == 0 && k > 0 && t.first_para_continues {
                let last = out.last().unwrap();
                assert_eq!((last.1, last.2), values, "both pieces of {} agree", last.0);
            } else if !text.is_empty() {
                out.push((text.split(' ').next().unwrap_or_default().to_string(), values.0, values.1));
            }
        }
    }
    out
}

/// Where each target is in the story: its frame's place in `frames` and its start there.
fn story_positions(targets: &[IndentTarget], frames: &[u64]) -> Vec<(usize, usize)> {
    targets.iter().map(|p| (frames.iter().position(|f| *f == p.id).unwrap(), p.start)).collect()
}

/// With the Selection tool on every frame of a threaded story, selected last frame first, the
/// indent markers list each paragraph of the story once, in the story's order, and a marker drag
/// over mixed indents sets every paragraph in one undo step, the two split paragraphs included.
#[test]
fn indent_markers_on_selected_threaded_frames_follow_the_story_and_set_a_split_paragraph_once() {
    let (mut app, [a, b, c]) = split_story_app();
    app.run("text.setFormat", json!({"ids": [c], "leftIndent": 10})).unwrap();
    app.run("select.set", json!({"ids": [c, b, a]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect::<Vec<_>>(), vec![c, b, a]);
    let before = story_paragraphs(&app, &[a, b, c]);
    assert_eq!(before.len(), 12, "{before:?}");
    assert!(before.iter().any(|p| p.1 == 0.0) && before.iter().any(|p| p.1 == 10.0), "{before:?}");
    let (node, para, span) = current_para(&app).unwrap();
    let targets = indent_targets(&app, &node);
    let positions = story_positions(&targets, &[a, b, c]);
    assert_eq!(positions.len(), 12, "one target for each paragraph of the story: {positions:?}");
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "the targets follow the story: {positions:?}");
    let undo = app.session.active().unwrap().history.undo.len();
    set_marker(&mut app, IndentMarker::Upper, 60.0, &para, span, &targets, false);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    let after = story_paragraphs(&app, &[a, b, c]);
    assert_eq!(after.iter().map(|p| &p.0).collect::<Vec<_>>(), before.iter().map(|p| &p.0).collect::<Vec<_>>());
    for (was, now) in before.iter().zip(&after) {
        assert_eq!((now.1, now.2), (was.1, 60.0), "{} keeps its left indent and starts at 60 pt: {after:?}", now.0);
    }
}

/// A marker drag over many paragraphs of a threaded story with mixed indents sends one
/// `text.setFormat` for all of them, in one undo step, and a drag that changes no paragraph runs
/// nothing.
#[test]
fn indent_markers_over_many_threaded_paragraphs_send_one_format_command() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 900, "height": 3000})).unwrap();
    let story = (1..=128).map(|i| format!("p{i}")).collect::<Vec<_>>().join("\n");
    let a = app.run("text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 100}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [300, 10, 200, 2900]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [b], "leftIndent": 10})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let before = story_paragraphs(&app, &[a, b]);
    assert_eq!(before.len(), 128, "{before:?}");
    assert!(before.iter().any(|p| p.1 == 0.0) && before.iter().any(|p| p.1 == 10.0), "{before:?}");
    let steps = |app: &VectorcraftApp| (app.session.active().unwrap().history.undo.len(), app.session.journal.len());
    let drag = |app: &mut VectorcraftApp, marker, to| {
        let (node, para, span) = current_para(app).unwrap();
        let targets = indent_targets(app, &node);
        assert_eq!(targets.len(), 128);
        set_marker(app, marker, to, &para, span, &targets, false);
    };
    let (undo, journal) = steps(&app);
    drag(&mut app, IndentMarker::Upper, 60.0);
    assert_eq!(steps(&app), (undo + 1, journal + 1));
    let (name, params) = app.session.journal.last().cloned().unwrap();
    assert_eq!(name, "command.batch");
    let commands = params["commands"].as_array().unwrap();
    assert_eq!(commands.len(), 1, "one command for every paragraph");
    assert_eq!(commands[0]["command"], "text.setFormat");
    assert_eq!(commands[0]["params"]["paragraphIndents"].as_array().unwrap().len(), 128);
    let after = story_paragraphs(&app, &[a, b]);
    for (was, now) in before.iter().zip(&after) {
        assert_eq!((&now.0, now.1, now.2), (&was.0, was.1, 60.0), "{after:?}");
    }
    // The same position again changes no paragraph.
    drag(&mut app, IndentMarker::Upper, 60.0);
    assert_eq!(steps(&app), (undo + 1, journal + 1), "nothing ran");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(story_paragraphs(&app, &[a, b]), before);
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(story_paragraphs(&app, &[a, b]), after);
}

/// After Select All in threaded text, a paragraph split between two frames is one target.
#[test]
fn indent_markers_after_select_all_list_a_split_paragraph_once() {
    let (mut app, [a, b, c]) = split_story_app();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    app.run("select.all", json!({})).unwrap();
    let ids = [a, b, c].map(vectorcraft_doc::NodeId);
    assert_eq!(super::super::character::text_story(&app), Some(ids.to_vec()));
    let (node, _, _) = current_para(&app).unwrap();
    let positions = story_positions(&indent_targets(&app, &node), &[a, b, c]);
    assert_eq!(positions.len(), 12, "{positions:?}");
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "{positions:?}");
}

/// With the Selection tool on any frame of a threaded story, the indent markers list every
/// paragraph of the story, each once in story order: a selected story is one text. Text in a
/// selected group is listed with the story's frames, and an empty text object keeps its one
/// paragraph.
#[test]
fn indent_markers_on_some_threaded_frames_list_the_whole_story_once() {
    let (mut app, [a, b, c]) = split_story_app();
    let count = |app: &VectorcraftApp, id: u64| text_of(app, id).paragraph_count();
    let targets_of = |app: &mut VectorcraftApp, ids: Vec<u64>| {
        app.run("select.set", json!({"ids": ids})).unwrap();
        let (node, _, _) = current_para(app).unwrap();
        story_positions(&indent_targets(app, &node), &[a, b, c])
    };
    let story = count(&app, a) + count(&app, b) + count(&app, c) - 2;
    let all = targets_of(&mut app, vec![c, a, b]);
    assert_eq!(all.len(), story, "two frames that share a paragraph list it once: {all:?}");
    assert!(all.windows(2).all(|w| w[0] < w[1]), "{all:?}");
    for frame in [a, b, c] {
        assert_eq!(targets_of(&mut app, vec![frame]), all, "frame {frame} alone lists the whole story");
    }
    // A grouped empty text object besides the last frame of the story.
    let empty = app.run("text.create", json!({"x": 10, "y": 900, "text": "", "area": {"width": 100, "height": 40}})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [empty, c]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(c)).unwrap().clone();
    let targets = indent_targets(&app, &node);
    let ids: Vec<u64> = targets.iter().map(|p| p.id).collect();
    assert_eq!(ids.iter().filter(|id| **id == empty).count(), 1, "{ids:?}");
    let in_story: Vec<IndentTarget> = targets.into_iter().filter(|p| p.id != empty).collect();
    assert_eq!(story_positions(&in_story, &[a, b, c]), all);
}

/// A marker drag on one selected frame of a threaded story sets every paragraph of the story, in
/// its locked and hidden frames too, in one undo step, whether the paragraphs share their indents
/// or have their own.
#[test]
fn indent_markers_on_one_threaded_frame_set_its_locked_and_hidden_frames() {
    let (mut app, [a, b, c]) = split_story_app();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.set", json!({"ids": [c]})).unwrap();
    app.run("object.hide", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    // Every paragraph has the same indents.
    let (node, para, span) = current_para(&app).unwrap();
    let targets = indent_targets(&app, &node);
    assert_eq!(targets.len(), 12);
    let undo = app.session.active().unwrap().history.undo.len();
    set_marker(&mut app, IndentMarker::Upper, 30.0, &para, span, &targets, false);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    let shared = story_paragraphs(&app, &[a, b, c]);
    assert_eq!(shared.len(), 12, "{shared:?}");
    assert!(shared.iter().all(|p| (p.1, p.2) == (0.0, 30.0)), "{shared:?}");
    // The paragraphs of the hidden frame have a left indent of their own.
    app.run("text.setFormat", json!({"ids": [c], "leftIndent": 10})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let before = story_paragraphs(&app, &[a, b, c]);
    assert_eq!(before.len(), 12, "{before:?}");
    assert!(before.iter().any(|p| p.1 == 0.0) && before.iter().any(|p| p.1 == 10.0), "{before:?}");
    let (node, para, span) = current_para(&app).unwrap();
    let targets = indent_targets(&app, &node);
    assert_eq!(targets.len(), 12);
    let undo = app.session.active().unwrap().history.undo.len();
    set_marker(&mut app, IndentMarker::Upper, 60.0, &para, span, &targets, false);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    let after = story_paragraphs(&app, &[a, b, c]);
    assert_eq!(after.iter().map(|p| &p.0).collect::<Vec<_>>(), before.iter().map(|p| &p.0).collect::<Vec<_>>());
    for (was, now) in before.iter().zip(&after) {
        assert_eq!((now.1, now.2), (was.1, 60.0), "{} keeps its left indent and starts at 60 pt: {after:?}", now.0);
    }
}

#[test]
fn lower_marker_bounds_cover_each_touched_first_line() {
    let targets = [
        IndentTarget { id: 1, start: 0, left: 24.0, first_line: -20.0, level: 0.0 },
        IndentTarget { id: 1, start: 4, left: 24.0, first_line: 280.0, level: 0.0 },
    ];
    assert_eq!(bounded_marker_position(IndentMarker::Lower, 40.0, 300.0, &targets, true), Some(20.0));
    assert_eq!(bounded_marker_position(IndentMarker::Lower, 1200.0, 300.0, &targets, false), Some(300.0));
    // A paragraph at list level 2 is laid out 18 pt further in: its own left indent stays at 0 or more.
    let listed = [IndentTarget { id: 1, start: 0, left: 18.0, first_line: 0.0, level: 18.0 }];
    assert_eq!(bounded_marker_position(IndentMarker::Lower, 5.0, 300.0, &listed, true), Some(18.0));
}

/// A list paragraph at level 2 is laid out 18 pt further in than its left indent: the ruler shows
/// its markers there, and a marker moved on the ruler sets the paragraph's own left indent.
#[test]
fn indent_markers_show_and_set_a_list_paragraphs_laid_out_indent() {
    let mut app = indent_app(10.0, 6.0);
    app.run("text.setFormat", json!({"list": "bullet", "listLevel": 2})).unwrap();
    let para = current_para(&app).unwrap().1;
    assert_eq!((marker_position(IndentMarker::Lower, &para), marker_position(IndentMarker::Upper, &para)), (28.0, 34.0));
    edit_ruler(&mut app, |v| move_box(v, 12.0));
    assert_eq!(indent_values(&app, 0), (22.0, 6.0), "the ruler's 40 pt is the paragraph's 22 pt and the level's 18");
    edit_ruler(&mut app, |v| upper_to(v, 70.0));
    assert_eq!(indent_values(&app, 0), (22.0, 30.0));
    edit_ruler(&mut app, |v| lower_to(v, 20.0));
    assert_eq!(indent_values(&app, 0), (2.0, 50.0), "the first line stays at 70 pt");
}

/// The X field of a selected indent marker sets the marker's absolute position: the first-line
/// marker moves the first line alone, the left marker keeps the first line where it is.
#[test]
fn selected_marker_position_field_sets_its_absolute_position() {
    let mut app = indent_app(24.0, 12.0);
    app.ui.tabs_panel.marker = Some(RulerItem::FirstLine);
    type_position(&mut app, 80.0);
    assert_eq!(indent_values(&app, 0), (24.0, 56.0));
    app.ui.tabs_panel.marker = Some(RulerItem::Hanging);
    type_position(&mut app, 40.0);
    assert_eq!(indent_values(&app, 0), (40.0, 40.0));
}

/// A ruler edit that changes no value sends nothing: no undo step, and the selection stays.
#[test]
fn a_drag_that_moves_no_stop_records_no_undo_step() {
    let mut app = guide_app(&[50.0]);
    let id = current(&app).unwrap().0.id;
    let undo = app.session.active().unwrap().history.undo.len();
    edit_ruler(&mut app, |_| {});
    let st = app.session.active().unwrap();
    assert_eq!(st.history.undo.len(), undo);
    assert_eq!(st.selection.objects, vec![id]);
}

/// Area type at (10, 20), 300 by 100 pt, with stops at `stops` points, and the app.
fn guide_app(stops: &[f64]) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 20, "text": "a\tb\tc", "area": {"width": 300, "height": 100}})).unwrap();
    let stops: Vec<_> = stops.iter().map(|p| json!({"position": p})).collect();
    app.run("text.tabs.set", json!({"stops": stops})).unwrap();
    app
}

fn near(a: Point, b: Point) -> bool {
    (a - b).hypot() < 0.01
}

/// The guide for a stop at `position` on the ruler of the text `node`'s first paragraph, in
/// document space.
fn guide_of(node: &Node, position: f64) -> Option<(Point, Point)> {
    let NodeKind::Text(t) = &node.kind else { panic!("text") };
    // PLAN: assumed guide_axis(&TextObject, usize) -> Option<GuideAxis> and guide_at(GuideAxis, f64) -> (Point, Point) (type-w17)
    Some(guide_at(guide_axis(t, 0)?, position))
}

/// The guide for a stop crosses the selected area type at the place the stop would land, measured
/// from the frame's left edge, from the frame's top to its bottom.
#[test]
fn dragging_a_stop_draws_a_guide_through_the_text() {
    let app = guide_app(&[50.0]);
    let node = current(&app).unwrap().0;
    let frame = node.geometric_bounds().unwrap();
    let (a, b) = guide_of(&node, 70.0).expect("a guide for area type");
    assert!(near(a, Point::new(frame.x0 + 70.0, frame.y0)) && near(b, Point::new(frame.x0 + 70.0, frame.y1)), "{a:?} {b:?} in {frame:?}");
}

/// When a text wrap object pushes the paragraph's lines right, the guide is measured from where the
/// first line starts, as the layout measures the stops, and a first-line indent does not move it.
#[test]
fn the_stop_guide_starts_where_a_wrap_object_lets_the_line_start() {
    let mut app = guide_app(&[70.0]);
    let text = current(&app).unwrap().0.id.0;
    app.run("text.setFormat", json!({"firstLineIndent": 12})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 200})).unwrap();
    app.run("object.textWrap.make", json!({"offset": 0})).unwrap();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    let node = current(&app).unwrap().0;
    let (a, b) = guide_of(&node, 70.0).unwrap();
    assert!((a.x - 130.0).abs() < 0.01 && (b.x - 130.0).abs() < 0.01, "70 pt right of the wrap object's edge at 60: {a:?} {b:?}");
    // The tab after "a" ends at the stop: "b" starts 70 pt right of the wrap object's edge.
    let NodeKind::Text(t) = &node.kind else { panic!("text") };
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let b_at = lay.glyphs.iter().find(|g| t.plain_text().get(g.byte..).is_some_and(|s| s.starts_with('b'))).unwrap().origin.x;
    assert!(((t.xf * Point::new(b_at, 0.0)).x - 130.0).abs() < 0.01, "b at {b_at}");
}

/// The guide for each stop of a ruler drag is at that stop's position from the frame's left edge.
#[test]
fn a_command_drag_guide_follows_the_grabbed_stop() {
    let app = guide_app(&[30.0, 50.0, 80.0]);
    let node = current(&app).unwrap().0;
    let x0 = node.geometric_bounds().unwrap().x0;
    for position in [30.0, 50.0, 80.0] {
        let (a, _) = guide_of(&node, position).unwrap();
        assert!((a.x - (x0 + position)).abs() < 0.01, "{a:?} for the stop at {position}");
    }
}

/// The guide turns with rotated area type, and runs through point type from the type's origin
/// across its lines; in vertical type it runs across the columns.
#[test]
fn the_stop_guide_follows_rotated_point_and_vertical_type() {
    // Rotated area type: the guide is the frame's edge moved 70 pt along the frame's top.
    let mut app = guide_app(&[50.0]);
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    let node = current(&app).unwrap().0;
    let NodeKind::Text(t) = &node.kind else { panic!("text") };
    let TextKind::Area { frame } = &t.kind else { panic!("area type") };
    let local = frame.bounds().unwrap();
    let (a, b) = guide_of(&node, 70.0).unwrap();
    let (ea, eb) = (t.xf * Point::new(local.x0 + 70.0, local.y0), t.xf * Point::new(local.x0 + 70.0, local.y1));
    assert!(near(a, ea) && near(b, eb), "{a:?} {b:?}, expected {ea:?} {eb:?}");
    assert!((a.x - b.x).abs() > 10.0, "not upright: {a:?} {b:?}");
    // Point type with its origin at (10, 20): the guide is upright at 10 + 70 and crosses the baseline.
    for vertical in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("text.create", json!({"x": 10, "y": 20, "text": "a\tb", "vertical": vertical})).unwrap();
        app.run("text.tabs.set", json!({"stops": [{"position": 50}]})).unwrap();
        let node = current(&app).unwrap().0;
        let (a, b) = guide_of(&node, 70.0).unwrap_or_else(|| panic!("a guide, vertical {vertical}"));
        let NodeKind::Text(t) = &node.kind else { panic!("text") };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let at = t.xf * lay.physical_point(Point::new(70.0, 0.0));
        if vertical {
            assert!((a.y - at.y).abs() < 0.01 && (b.y - at.y).abs() < 0.01, "across the column: {a:?} {b:?}, {at:?}");
            assert!((a.x - b.x).abs() > 1.0, "{a:?} {b:?}");
        } else {
            assert!((a.x - 80.0).abs() < 0.01 && (b.x - 80.0).abs() < 0.01, "{a:?} {b:?}");
            assert!(a.y < 19.0 && b.y > 20.0, "across the baseline: {a:?} {b:?}");
        }
    }
}

/// An X typed past the next stop keeps the stop selected once the stops are sorted. An X the
/// stops cannot take (past 100,000 pt) leaves the stops and the selection as they were.
#[test]
fn an_x_typed_past_the_next_stop_keeps_the_stop_selected() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({})).unwrap();
    app.session.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb", "area": {"width": 300, "height": 100}})).unwrap();
    app.session.execute("text.tabs.set", &json!({"stops": [{"position": 30}, {"position": 50}]})).unwrap();
    app.ui.tabs_panel.stop = 0;
    type_position(&mut app, 70.0);
    assert_eq!(stop_positions(&app), [50.0, 70.0]);
    assert_eq!(app.ui.tabs_panel.stop, 1);
    app.ui.tabs_panel.stop = 0;
    type_position(&mut app, 200000.0);
    assert_eq!(stop_positions(&app), [50.0, 70.0]);
    assert_eq!(app.ui.tabs_panel.stop, 0);
    // An X less than 1e-6 pt above another stop merges the two into the stop already there,
    // which is selected.
    app.session.execute("text.tabs.set", &json!({"stops": [{"position": 30}, {"position": 50}, {"position": 70}]})).unwrap();
    app.ui.tabs_panel.stop = 0;
    type_position(&mut app, 50.0000001);
    assert_eq!(stop_positions(&app), [50.0, 70.0]);
    assert_eq!(app.ui.tabs_panel.stop, 0);
}

/// The undo steps of the active document.
fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The Tabs panel over a text whose stops are at `positions`, each with its own leader (`a`, `b`, …), with stop `picked`
/// picked, and the text's id.
fn stops_panel(positions: &[f64], picked: usize) -> (crate::tests::panel_harness::Panel, u64) {
    let (mut app, ids) = decimal_stops_app(1, positions);
    let stops: Vec<_> = positions.iter().zip('a'..).map(|(p, leader)| json!({"position": p, "leader": leader.to_string()})).collect();
    app.run("text.tabs.set", json!({"stops": stops})).unwrap();
    app.ui.tabs_panel.stop = picked;
    (crate::tests::panel_harness::Panel::new(app, show), ids[0])
}

/// Each stop's position and leader in the panel's document.
fn led_stops(panel: &crate::tests::panel_harness::Panel, id: u64) -> Vec<(f64, String)> {
    stops_of(&panel.app(), id).into_iter().map(|(position, leader, _)| (position, leader)).collect()
}

fn led(stops: &[(f64, &str)]) -> Vec<(f64, String)> {
    stops.iter().map(|(position, leader)| (*position, (*leader).to_string())).collect()
}

#[test]
fn reset_panels_keep_a_tabs_x_wheel_as_a_separate_undo_step() {
    for panel_name in ["character", "paragraph"] {
        let (mut panel, id) = stops_panel(&[30.0], 0);
        panel.app().run("text.setFormat", json!({"id": id, "underline": true, "spaceBefore": 8})).unwrap();
        let before = panel.app().session.active().unwrap().doc.clone();
        let steps = undo_steps(&panel.app());
        panel.wheel_field("X:", 1);
        assert_eq!(led_stops(&panel, id), led(&[(31.0, "a")]));
        assert_eq!(undo_steps(&panel.app()), steps);
        let moved = panel.app().session.active().unwrap().doc.clone();

        panel.app().run(&format!("ui.{panel_name}.reset"), json!({})).unwrap();
        assert_eq!(undo_steps(&panel.app()), steps + 2, "{panel_name}: the tab move and reset have separate undo steps");
        let reset = panel.app().session.active().unwrap().doc.clone();
        panel.end_wheel();
        assert_eq!(panel.app().session.active().unwrap().doc, reset, "{panel_name}: the wheel's release leaves the reset in place");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, moved);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, before);
    }
}

/// Moving the first stop past its neighbor pushes the end of the paragraph into the next frame.
fn reflowing_tabs_x_preview() -> (VectorcraftApp, u64, GestureId) {
    use craft::behavior::Mixed;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let text = "a\tone two three four";
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 18}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"id": a, "underline": true})).unwrap();
    app.run("text.tabs.set", json!({"id": a, "stops": [{"position": 30}, {"position": 105}]})).unwrap();
    app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.select_tool("type");
    let caret = text.len();
    assert_eq!(text_of(&app, a).plain_text(), text);
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": caret}));
    let id = GestureId::new(1);
    apply_position(
        &mut app,
        &[EditEvent::begin(id, Mixed::Same(Some(30.0)), "X".into(), None), EditEvent::update(id, Some(120.0))].into_iter().collect(),
    );
    assert_eq!(stop_positions(&app), [105.0, 120.0]);
    assert!(text_of(&app, a).plain_text().len() < caret, "the preview shortens the edited frame");
    assert_ne!(super::super::character::text_editing_for_preview(&app), super::super::character::text_editing_shown(&app));
    assert_eq!(app.ui.tabs_panel.stop, 0, "the pick is still pending");
    (app, a, id)
}

#[test]
fn character_reset_picks_the_moved_stop_after_a_tabs_x_preview_reflows() {
    let (mut app, a, _) = reflowing_tabs_x_preview();
    let steps = undo_steps(&app);
    let moved = app.session.active().unwrap().doc.clone();

    app.run("ui.character.reset", json!({})).unwrap();
    assert_eq!(stop_positions(&app)[app.ui.tabs_panel.stop], 120.0, "the moved stop stays picked");
    assert!(!text_of(&app, a).first_style().underline);
    assert_eq!(undo_steps(&app), steps + 2);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, moved);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(stop_positions(&app), [30.0, 105.0]);
}

#[test]
fn removing_a_reflowing_tabs_x_edit_picks_the_moved_stop() {
    let (mut app, _, id) = reflowing_tabs_x_preview();
    let steps = undo_steps(&app);
    apply_position(&mut app, &EditEvent::cancel(id, CancelReason::Removed, None).into());
    assert_eq!(stop_positions(&app)[app.ui.tabs_panel.stop], 120.0, "the moved stop stays picked");
    assert_eq!(undo_steps(&app), steps + 1);
}

#[test]
fn a_text_edit_does_not_keep_a_tabs_x_preview_replaced_by_another_write() {
    let (mut panel, id) = stops_panel(&[30.0], 0);
    let before = panel.app().session.active().unwrap().doc.clone();
    let steps = undo_steps(&panel.app());
    panel.wheel_field("X:", 1);
    assert_eq!(led_stops(&panel, id), led(&[(31.0, "a")]));

    let mut app = panel.app();
    app.session.preview("text.setFormat", &json!({"id": id, "spaceBefore": 8})).unwrap();
    super::super::character::text_editing_kept(&mut app).unwrap();
    assert!(app.session.in_interaction(), "X no longer owns the last preview");
    assert_eq!(undo_steps(&app), steps);
    app.session.cancel_interaction().unwrap();
    assert_eq!(app.session.active().unwrap().doc, before);
}

#[test]
fn ending_a_tabs_x_draft_leaves_its_replacement_preview_open() {
    for clear in [false, true] {
        let (mut app, a, id) = reflowing_tabs_x_preview();
        let steps = undo_steps(&app);
        app.session.preview("text.setFormat", &json!({"id": a, "spaceBefore": 8})).unwrap();
        let replacement = app.session.active().unwrap().doc.clone();

        let event = if clear { EditEvent::update(id, None) } else { EditEvent::cancel(id, CancelReason::Escape, None) };
        apply_position(&mut app, &event.into());
        assert!(app.session.in_interaction(), "the Tabs X draft no longer owns the last preview");
        assert_eq!(app.session.active().unwrap().doc, replacement);
        assert_eq!(undo_steps(&app), steps);
    }
}

/// A wheel run over X moves the picked stop at each notch, past a neighbor that keeps its place, also after the two met.
/// The panel shows the moving stop, which stays picked after the run, and the run is one undo step.
#[test]
fn a_wheel_run_on_x_moves_the_picked_stop_past_its_neighbor_as_it_turns() {
    use craft::ui::contract::Role;
    let (mut panel, id) = stops_panel(&[30.0, 32.0], 0);
    let before = undo_steps(&panel.app());
    panel.wheel_field("X:", 1);
    assert_eq!(led_stops(&panel, id), led(&[(31.0, "a"), (32.0, "b")]), "the first notch shows");
    panel.wheel_on("X:", 1);
    assert_eq!(led_stops(&panel, id).len(), 1, "the two stops meet at 32 pt");
    panel.wheel_on("X:", 2);
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (34.0, "a")]), "the neighbor is back in its place");
    assert_eq!(panel.value_role("Leader:", Role::TEXT_INPUT).as_deref(), Some("a"), "the panel shows the moving stop");
    let revision = panel.app().session.active().unwrap().revision;
    panel.frame();
    panel.frame();
    assert_eq!(panel.app().session.active().unwrap().revision, revision, "a still pointer changes nothing");
    assert_eq!(undo_steps(&panel.app()), before, "the run is not over");
    panel.end_wheel();
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (34.0, "a")]));
    let finished = {
        let app = panel.app();
        (undo_steps(&app), app.ui.tabs_panel.stop)
    };
    assert_eq!(finished, (before + 1, 1), "one undo step, the moved stop picked");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(led_stops(&panel, id), led(&[(30.0, "a"), (32.0, "b")]));
}

/// The text follows a value as it is typed in X. Escape and an emptied field put the stop back with no undo step and keep
/// it picked, and Enter keeps the typed position as one undo step.
#[test]
fn typing_in_x_moves_the_picked_stop_as_it_is_typed() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut panel, id) = stops_panel(&[30.0, 50.0], 0);
    let before = undo_steps(&panel.app());
    let at_first = led(&[(30.0, "a"), (50.0, "b")]);
    let moved = led(&[(50.0, "b"), (70.0, "a")]);
    for (clears, end, stops, steps, picked) in
        [(false, Key::Escape, &at_first, before, 0), (true, Key::Enter, &at_first, before, 0), (false, Key::Enter, &moved, before + 1, 1)]
    {
        draft(&mut panel, "X:", Role::SPIN_BUTTON, "70");
        assert_eq!((led_stops(&panel, id), undo_steps(&panel.app())), (moved.clone(), before), "the typed position shows");
        if clears {
            panel.key(Key::A, Modifiers::COMMAND);
            panel.key(Key::Backspace, Modifiers::NONE);
        }
        panel.key(end, Modifiers::NONE);
        assert_eq!((&led_stops(&panel, id), undo_steps(&panel.app())), (stops, steps), "{end:?}, emptied: {clears}");
        assert_eq!(panel.app().ui.tabs_panel.stop, picked, "{end:?}, emptied: {clears}");
        assert!(!panel.app().session.in_interaction(), "{end:?}, emptied: {clears}: no preview is open");
    }
}

/// Clearing X restores its preview and keeps the same draft, including the picked stop across a neighbor.
#[test]
fn typing_x_after_clearing_its_preview_stays_one_gesture() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut panel, id) = stops_panel(&[10.0, 30.0], 0);
    let before = led_stops(&panel, id);
    let depth = undo_steps(&panel.app());
    draft(&mut panel, "X:", Role::SPIN_BUTTON, "25");
    let gesture = *panel.app().edit_previews.keys().next().unwrap();
    assert_eq!(led_stops(&panel, id), led(&[(25.0, "a"), (30.0, "b")]));
    assert_eq!(undo_steps(&panel.app()), depth);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.key(Key::Backspace, Modifiers::NONE);
    assert_eq!(led_stops(&panel, id), before, "clear restores the original stops immediately");
    assert_eq!(undo_steps(&panel.app()), depth);
    panel.frame();
    panel.type_text("40");
    assert_eq!(led_stops(&panel, id), led(&[(30.0, "b"), (40.0, "a")]), "replacement previews before Enter");
    assert!(panel.app().session.in_interaction());
    assert!(panel.app().edit_previews.contains_key(&gesture), "the replacement belongs to the same gesture");
    assert_eq!(undo_steps(&panel.app()), depth);
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(led_stops(&panel, id), led(&[(30.0, "b"), (40.0, "a")]));
    assert_eq!(panel.app().ui.tabs_panel.stop, 1);
    assert_eq!(undo_steps(&panel.app()), depth + 1);
    assert!(!panel.app().session.in_interaction());
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(led_stops(&panel, id), before);
}

/// A format command changes the stops during the X preview and shares its Undo step. The old draft cannot overwrite the new stops.
#[test]
fn an_x_draft_does_not_replace_stops_changed_by_a_format_command() {
    use craft::ui::contract::Role;
    let (app, ids) = decimal_stops_app(2, &[40.0]);
    let before = stops_of(&app, ids[1]);
    let depth = undo_steps(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    draft(&mut panel, "X:", Role::SPIN_BUTTON, "70");
    let mut previewed = before.clone();
    previewed[0].0 = 70.0;
    assert_eq!(stops_of(&panel.app(), ids[0]), previewed, "X previews on input");
    assert_eq!(stops_of(&panel.app(), ids[1]), before);
    panel.app().run("text.tabs.set", json!({"stops": [{"position": 80, "align": "decimal", "leader": "-"}]})).unwrap();
    let changed = stops_of(&panel.app(), ids[0]);
    assert_eq!(changed, vec![(80.0, "-".to_string(), '.')]);
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(stops_of(&panel.app(), ids[0]), changed, "the stale X draft does not replace the command");
    assert_eq!(stops_of(&panel.app(), ids[1]), before);
    assert_eq!(undo_steps(&panel.app()), depth + 1, "the preview and format command share one Undo step");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(stops_of(&panel.app(), ids[0]), before, "Undo restores the original target's stops");
    assert_eq!(stops_of(&panel.app(), ids[1]), before, "Undo leaves the other target's stops at their original values");

    let mut fresh = before.clone();
    fresh[0].0 = 60.0;
    draft(&mut panel, "X:", Role::SPIN_BUTTON, "60");
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(stops_of(&panel.app(), ids[0]), fresh, "a fresh X edit applies after Undo");
    assert_eq!(stops_of(&panel.app(), ids[1]), before);
}

/// A wheel run over X in a paragraph with no stops adds one stop at its first notch and moves it.
#[test]
fn a_wheel_run_on_x_without_stops_adds_one_stop() {
    let (mut panel, id) = stops_panel(&[], 0);
    let before = undo_steps(&panel.app());
    panel.wheel_field("X:", 2);
    let shown = led_stops(&panel, id);
    assert!(shown.len() == 1 && shown[0].0 > 0.0, "the stop shows before the run ends: {shown:?}");
    panel.end_wheel();
    assert_eq!((led_stops(&panel, id), undo_steps(&panel.app())), (shown, before + 1));
}

/// A wheel run over X with the first-line marker picked moves the first line at each notch: alone in one paragraph, and to
/// the same place in paragraphs whose left indents differ, where a run back to where it began changes nothing.
#[test]
fn a_wheel_run_on_x_moves_the_first_line_marker_as_it_turns() {
    for second_left in [24.0, 40.0] {
        let mut app = indent_app(24.0, 12.0);
        let id = current(&app).unwrap().0.id.0;
        app.run("text.setFormat", json!({"paragraphIndents": [{"id": id, "start": 4, "leftIndent": second_left}]})).unwrap();
        app.ui.tabs_panel.marker = Some(RulerItem::FirstLine);
        let before = undo_steps(&app);
        let indents = |panel: &crate::tests::panel_harness::Panel| {
            let app = panel.app();
            (indent_values(&app, 0), indent_values(&app, 1))
        };
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        let began = indents(&panel);
        let moved = ((24.0, 15.0), (second_left, 39.0 - second_left));
        panel.wheel_field("X:", 3);
        assert_eq!((indents(&panel), undo_steps(&panel.app())), (moved, before), "left indent {second_left}: the notches show");
        panel.end_wheel();
        assert_eq!((indents(&panel), undo_steps(&panel.app())), (moved, before + 1), "left indent {second_left}: one undo step");
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(indents(&panel), began);
        if second_left == 24.0 {
            panel.wheel_field("X:", 3);
            panel.wheel_on("X:", -3);
            panel.end_wheel();
            assert_eq!((indents(&panel), undo_steps(&panel.app())), (began, before), "a run back changes nothing");
        }
    }
}

/// A wheel run past the place an indent marker's bounds allow goes on: the marker waits there and comes back with the
/// wheel, and the run stays one undo step.
#[test]
fn a_wheel_run_past_a_markers_bounds_stays_one_edit() {
    let mut app = indent_app(0.0, 296.0);
    app.ui.tabs_panel.marker = Some(RulerItem::FirstLine);
    let before = undo_steps(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    let span = current(&panel.app()).unwrap().2;
    panel.wheel_field("X:", 8);
    assert_eq!(indent_values(&panel.app(), 0), (0.0, span), "the marker stops at the end of the ruler");
    panel.wheel_on("X:", -6);
    assert_eq!(indent_values(&panel.app(), 0), (0.0, 298.0));
    panel.end_wheel();
    let finished = {
        let app = panel.app();
        (indent_values(&app, 0), undo_steps(&app))
    };
    assert_eq!(finished, ((0.0, 298.0), before + 1));
}

/// A wheel run over X ends where another command changes the stops, and leaves that command's stops alone. One whose text
/// is no longer selected keeps what it set there and leaves the newly selected text alone.
#[test]
fn a_wheel_run_on_x_ends_with_the_stops_it_moves() {
    let (mut panel, id) = stops_panel(&[30.0, 50.0], 0);
    panel.wheel_field("X:", 1);
    panel.app().run("text.tabs.set", json!({"stops": [{"position": 80, "leader": "c"}, {"position": 90, "leader": "d"}]})).unwrap();
    panel.wheel_on("X:", 2);
    panel.end_wheel();
    assert_eq!(led_stops(&panel, id), led(&[(80.0, "c"), (90.0, "d")]), "the command's stops stay");

    let (app, ids) = decimal_stops_app(2, &[40.0]);
    let other = stops_of(&app, ids[1]);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.wheel_field("X:", 1);
    panel.app().run("select.set", json!({"ids": [ids[1]]})).unwrap();
    panel.frame();
    panel.wheel_on("X:", 2);
    panel.end_wheel();
    assert_eq!(stops_of(&panel.app(), ids[0])[0].0, 41.0, "the first text keeps the notch it took");
    assert_eq!(stops_of(&panel.app(), ids[1]), other, "the second takes none");
}

/// A panel command during a wheel run over X acts on the moved stop, which the panel shows, and a panel that goes away
/// during a run leaves the moved stop picked.
#[test]
fn the_moved_stop_is_picked_when_a_command_or_a_closed_panel_ends_the_run() {
    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (35.0, "a"), (60.0, "c")]));
    tab_command(&mut panel.app(), DELETE_TAB);
    panel.end_wheel();
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (60.0, "c")]), "Delete Tab takes the stop that moved");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (35.0, "a"), (60.0, "c")]), "Undo restores the moved stop");

    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    let gesture = *panel.app().edit_previews.keys().next().expect("the wheel opened a preview");
    crate::edits::end_removed(&mut panel.app(), &[gesture]);
    assert_eq!(panel.app().ui.tabs_panel.stop, 1);
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (35.0, "a"), (60.0, "c")]));
}

#[test]
fn closing_tabs_after_a_canvas_press_keeps_the_moved_stop_picked() {
    use craft::behavior::Mixed;

    let (mut app, ids) = decimal_stops_app(1, &[30.0, 32.0, 60.0]);
    let id = ids[0];
    let steps = undo_steps(&app);
    let selected = app.session.active().unwrap().selection.objects.clone();
    let gesture = GestureId::new(1);
    crate::tests::taskbar::on_canvas(&mut app, |rig| {
        rig.fx.settle();
        apply_position(
            &mut rig.app(),
            &[EditEvent::begin(gesture, Mixed::Same(Some(30.0)), "X".into(), None), EditEvent::update(gesture, Some(35.0))].into_iter().collect(),
        );
        assert!(removed_preview_may_commit(&rig.app(), gesture));
        assert_eq!(stop_positions(&rig.app()), [32.0, 35.0, 60.0]);
        let at = rig.app().canvas_view().unwrap().to_screen(craft_geom::Point::new(45.0, 26.0));
        rig.fx.frame(vec![egui::Event::PointerMoved(at)]);
        rig.fx.frame(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(!rig.app().session.in_interaction(), "the canvas press kept the preview");
    });
    assert_eq!(app.session.active().unwrap().selection.objects, selected);
    assert_eq!(undo_steps(&app), steps + 1);

    app.begin_interaction("Paragraph").unwrap();
    app.session.preview("text.setFormat", &json!({"id": id, "spaceBefore": 8})).unwrap();
    let replacement = app.session.active().unwrap().doc.clone();
    crate::edits::end_removed(&mut app, &[gesture]);
    assert!(app.session.in_interaction(), "removal leaves the replacement open");
    assert_eq!(app.session.active().unwrap().doc, replacement);
    assert_eq!(undo_steps(&app), steps + 1);
    app.session.cancel_interaction().unwrap();

    tab_command(&mut app, DELETE_TAB);
    assert_eq!(stop_positions(&app), [32.0, 60.0], "Delete Tab removes the moved stop");
}

#[test]
fn a_canvas_press_on_another_text_does_not_transfer_the_moved_stop_pick() {
    use craft::behavior::Mixed;

    let (mut app, ids) = decimal_stops_app(2, &[30.0, 32.0, 60.0]);
    let steps = undo_steps(&app);
    let gesture = GestureId::new(1);
    crate::tests::taskbar::on_canvas(&mut app, |rig| {
        rig.fx.settle();
        apply_position(
            &mut rig.app(),
            &[EditEvent::begin(gesture, Mixed::Same(Some(30.0)), "X".into(), None), EditEvent::update(gesture, Some(35.0))].into_iter().collect(),
        );
        assert!(removed_preview_may_commit(&rig.app(), gesture));
        let at = rig.app().canvas_view().unwrap().to_screen(craft_geom::Point::new(45.0, 106.0));
        rig.fx.frame(vec![egui::Event::PointerMoved(at)]);
        rig.fx.frame(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(current(&rig.app()).unwrap().0.id, NodeId(ids[1]), "the press selects the other text");
    });
    crate::edits::end_removed(&mut app, &[gesture]);
    assert_eq!(undo_steps(&app), steps + 1, "the original preview keeps its undo step");
    tab_command(&mut app, DELETE_TAB);
    assert_eq!(stop_positions(&app), [32.0, 60.0], "Delete Tab uses the original pick on the newly selected text");
    assert_eq!(stops_of(&app, ids[0]).iter().map(|s| s.0).collect::<Vec<_>>(), [32.0, 35.0, 60.0]);
}

#[test]
fn closing_tabs_after_clear_history_keeps_the_moved_stop_picked() {
    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    let gesture = position_gesture(&panel.app()).expect("the wheel opened a preview");
    panel.app().run("edit.clearHistory", json!({})).unwrap();
    assert!(!panel.app().session.in_interaction());
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (35.0, "a"), (60.0, "c")]));

    crate::edits::end_removed(&mut panel.app(), &[gesture]);
    tab_command(&mut panel.app(), DELETE_TAB);
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (60.0, "c")]), "Delete Tab removes the committed move");
}

#[test]
fn undo_and_redo_of_a_fill_edit_keep_the_recovered_stop_picked() {
    for redo in [false, true] {
        let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
        panel.wheel_field("X:", 5);
        panel.app().run("edit.clearHistory", json!({})).unwrap();
        panel.end_wheel();
        {
            let mut app = panel.app();
            app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 1, "fill": "#20965f"})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            if redo {
                app.run("edit.redo", json!({})).unwrap();
            }
        }
        assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (35.0, "a"), (60.0, "c")]));
        tab_command(&mut panel.app(), DELETE_TAB);
        assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (60.0, "c")]), "redo: {redo}");
    }
}

#[test]
fn clearing_and_recreating_stops_does_not_revive_the_recovered_pick() {
    for (clear, redraw) in [(CLEAR_ALL, true), ("text.tabs.clear", false)] {
        let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
        panel.wheel_field("X:", 5);
        panel.app().run("edit.clearHistory", json!({})).unwrap();
        panel.end_wheel();
        let moved = current(&panel.app()).unwrap().1;
        panel.app().run(clear, json!({})).unwrap();
        assert!(led_stops(&panel, id).is_empty());
        if redraw {
            panel.frame();
        }
        panel.app().run("text.tabs.set", json!({"stops": stops_json(&moved)})).unwrap();
        assert_eq!(current(&panel.app()).unwrap().1, moved);
        tab_command(&mut panel.app(), DELETE_TAB);
        assert_eq!(led_stops(&panel, id), led(&[(35.0, "a"), (60.0, "c")]), "{clear}");
    }
}

#[test]
fn clearing_the_unselected_owner_retires_its_recovered_pick() {
    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    panel.app().run("edit.clearHistory", json!({})).unwrap();
    panel.end_wheel();
    let mut app = panel.app();
    let moved = current(&app).unwrap().1;
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run("text.tabs.clear", json!({"ids": [id]})).unwrap();
    assert!(stops_of(&app, id).is_empty());
    app.run("text.tabs.set", json!({"ids": [id], "stops": stops_json(&moved)})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    tab_command(&mut app, DELETE_TAB);
    drop(app);
    assert_eq!(led_stops(&panel, id), led(&[(35.0, "a"), (60.0, "c")]));
}

#[test]
fn undoing_a_committed_tab_clear_does_not_revive_the_recovered_pick() {
    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    panel.app().run("edit.clearHistory", json!({})).unwrap();
    panel.end_wheel();
    tab_command(&mut panel.app(), CLEAR_ALL);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (35.0, "a"), (60.0, "c")]));
    tab_command(&mut panel.app(), DELETE_TAB);
    assert_eq!(led_stops(&panel, id), led(&[(35.0, "a"), (60.0, "c")]));
}

#[test]
fn a_tab_clear_preview_retires_the_recovered_pick_only_if_committed() {
    for commit in [false, true] {
        let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
        panel.wheel_field("X:", 5);
        panel.app().run("edit.clearHistory", json!({})).unwrap();
        panel.end_wheel();
        let moved = current(&panel.app()).unwrap().1;
        {
            let mut app = panel.app();
            assert!(app.run("text.tabs.set", json!({"stops": [{"position": 200000}]})).is_err());
            app.begin_interaction("Tabs").unwrap();
            app.session.preview("text.tabs.clear", &json!({})).unwrap();
        }
        assert!(led_stops(&panel, id).is_empty());
        panel.frame();
        {
            let mut app = panel.app();
            if commit {
                app.session.commit_interaction().unwrap();
                app.run("text.tabs.set", json!({"stops": stops_json(&moved)})).unwrap();
            } else {
                app.session.cancel_interaction().unwrap();
            }
            assert_eq!(current(&app).unwrap().1, moved);
            tab_command(&mut app, DELETE_TAB);
        }
        let expected = if commit { led(&[(35.0, "a"), (60.0, "c")]) } else { led(&[(32.0, "b"), (60.0, "c")]) };
        assert_eq!(led_stops(&panel, id), expected, "committed: {commit}");
    }
}

#[test]
fn a_second_x_draft_keeps_editing_the_recovered_stop() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    panel.app().run("edit.clearHistory", json!({})).unwrap();
    panel.end_wheel();
    panel.frame();
    let before = led(&[(32.0, "b"), (35.0, "a"), (60.0, "c")]);
    let depth = undo_steps(&panel.app());
    assert_eq!(panel.value_role("Leader:", Role::TEXT_INPUT).as_deref(), Some("a"), "the recovered stop is shown");

    draft(&mut panel, "X:", Role::SPIN_BUTTON, "2");
    assert_eq!(led_stops(&panel, id), led(&[(2.0, "a"), (32.0, "b"), (60.0, "c")]));
    let gesture = position_gesture(&panel.app()).expect("typing opened a preview");
    panel.frame();
    panel.type_text("5");
    assert_eq!(led_stops(&panel, id), led(&[(25.0, "a"), (32.0, "b"), (60.0, "c")]));
    assert_eq!(position_gesture(&panel.app()), Some(gesture));
    assert_eq!(undo_steps(&panel.app()), depth);
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(undo_steps(&panel.app()), depth + 1);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(led_stops(&panel, id), before);
}

#[test]
fn closing_tabs_and_ending_a_font_hover_recovers_the_committed_stop_pick_in_either_order() {
    use craft::behavior::Preview;

    for hover_ends_first in [false, true] {
        let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
        panel.wheel_field("X:", 5);
        let gesture = position_gesture(&panel.app()).expect("the wheel opened a preview");
        let owner = egui::Id::unique("font hover");
        let mut app = panel.app();
        app.run("edit.clearHistory", json!({})).unwrap();
        let committed = app.session.active().unwrap().doc.clone();
        crate::font_menu::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
        assert!(app.session.in_interaction(), "font hover opened a replacement preview");
        let hover = app.session.active().unwrap().doc.clone();
        assert_ne!(hover, committed, "the hover changes the text");

        if hover_ends_first {
            let mut output = craft::ui::runtime::frame::FrameOutput::default();
            output.ended_previews.push(owner);
            output.removed_gestures.push(gesture);
            app.frame_input(output);
        } else {
            crate::edits::end_removed(&mut app, &[gesture]);
            assert!(app.session.in_interaction(), "closing Tabs leaves the hover open");
            assert_eq!(app.session.active().unwrap().doc, hover);
            crate::font_menu::apply_preview(&mut app, owner, Preview::Ended, None);
        }
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().doc, committed);
        tab_command(&mut app, DELETE_TAB);
        drop(app);

        assert_eq!(
            led_stops(&panel, id),
            led(&[(32.0, "b"), (60.0, "c")]),
            "Delete Tab removes the committed move, hover ends first: {hover_ends_first}"
        );
    }
}

#[test]
fn removing_a_canceled_x_draft_does_not_pick_an_identical_later_stop() {
    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    let mut app = panel.app();
    let gesture = position_gesture(&app).expect("the wheel opened a preview");
    let moved = current(&app).unwrap().1;
    app.session.cancel_interaction().unwrap();
    assert_eq!(stop_positions(&app), [30.0, 32.0, 60.0]);
    app.run("text.tabs.set", json!({"stops": stops_json(&moved)})).unwrap();
    assert_eq!(current(&app).unwrap().1, moved);

    crate::edits::end_removed(&mut app, &[gesture]);
    tab_command(&mut app, DELETE_TAB);
    drop(app);
    assert_eq!(led_stops(&panel, id), led(&[(35.0, "a"), (60.0, "c")]), "Delete Tab uses the original index");
}

#[test]
fn closing_tabs_during_a_selection_preview_uses_the_committed_text() {
    for keep_selection in [false, true] {
        let (app, ids) = decimal_stops_app(2, &[30.0, 32.0, 60.0]);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        panel.wheel_field("X:", 5);
        let mut app = panel.app();
        let gesture = position_gesture(&app).expect("the wheel opened a preview");
        app.run("edit.clearHistory", json!({})).unwrap();
        assert_eq!(stop_positions(&app), [32.0, 35.0, 60.0], "the first text keeps the move");

        let (committed, previewed) = if keep_selection { (ids[0], ids[1]) } else { (ids[1], ids[0]) };
        app.run("select.set", json!({"ids": [committed]})).unwrap();
        app.begin_interaction("Selection").unwrap();
        app.session.preview("select.set", &json!({"ids": [previewed]})).unwrap();
        assert_eq!(current(&app).unwrap().0.id, NodeId(previewed));

        crate::edits::end_removed(&mut app, &[gesture]);
        assert!(app.session.in_interaction(), "closing Tabs leaves the replacement open");
        assert_eq!(current(&app).unwrap().0.id, NodeId(previewed));
        app.session.cancel_interaction().unwrap();
        assert_eq!(current(&app).unwrap().0.id, NodeId(committed));
        tab_command(&mut app, DELETE_TAB);
        assert_eq!(stop_positions(&app), [32.0, 60.0], "Delete Tab uses the committed selection's pick: {keep_selection}");
    }
}

#[test]
fn tab_commands_during_a_selection_preview_use_the_visible_paragraphs_pick() {
    for command in [DELETE_TAB, REPEAT_TAB] {
        let (app, ids) = decimal_stops_app(2, &[30.0, 32.0, 60.0]);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        panel.wheel_field("X:", 5);
        let mut app = panel.app();
        let gesture = position_gesture(&app).expect("the wheel opened a preview");
        app.run("edit.clearHistory", json!({})).unwrap();
        app.begin_interaction("Selection").unwrap();
        app.session.preview("select.set", &json!({"ids": [ids[1]]})).unwrap();
        crate::edits::end_removed(&mut app, &[gesture]);
        assert!(app.session.in_interaction(), "closing Tabs leaves the replacement open");
        assert_eq!(current(&app).unwrap().0.id, NodeId(ids[1]));

        let committed = stops_of(&app, ids[0]);
        tab_command(&mut app, command);
        let positions = stop_positions(&app);
        if command == DELETE_TAB {
            assert_eq!(positions, [32.0, 60.0], "Delete Tab removes the visible paragraph's first stop");
        } else {
            assert_eq!(&positions[..3], [30.0, 60.0, 90.0], "Repeat Tab uses the visible paragraph's first interval");
        }
        assert_eq!(stops_of(&app, ids[0]), committed);
    }
}

#[test]
fn redrawing_tabs_keeps_recovery_scoped_even_when_both_paragraphs_have_the_same_stops() {
    let (mut app, ids) = decimal_stops_app(2, &[30.0, 32.0, 60.0]);
    app.run(
        "text.tabs.set",
        json!({"ids": [ids[1]], "stops": [
            {"position": 32, "align": "decimal"}, {"position": 35, "align": "decimal"}, {"position": 60, "align": "decimal"}
        ]}),
    )
    .unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.wheel_field("X:", 5);
    {
        let mut app = panel.app();
        app.run("edit.clearHistory", json!({})).unwrap();
        assert_eq!(stops_of(&app, ids[0]), stops_of(&app, ids[1]));
        app.begin_interaction("Selection").unwrap();
        app.session.preview("select.set", &json!({"ids": [ids[1]]})).unwrap();
    }
    panel.frame();
    {
        let mut app = panel.app();
        assert!(app.session.in_interaction(), "redrawing leaves the replacement open");
        app.session.cancel_interaction().unwrap();
    }
    panel.frame();
    let mut app = panel.app();
    assert_eq!(current(&app).unwrap().0.id, NodeId(ids[0]));
    app.run("select.set", json!({"ids": [ids[1]]})).unwrap();
    tab_command(&mut app, DELETE_TAB);
    assert_eq!(stop_positions(&app), [35.0, 60.0], "the second paragraph still uses its first stop");
    app.run("select.set", json!({"ids": [ids[0]]})).unwrap();
    tab_command(&mut app, REPEAT_TAB);
    tab_command(&mut app, DELETE_TAB);
    assert_eq!(&stop_positions(&app)[..3], [32.0, 38.0, 41.0], "Repeat and Delete both use the recovered pick in the first paragraph");
}

#[test]
fn a_replacement_preview_showing_the_same_stops_does_not_recover_a_stale_pick() {
    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    let mut app = panel.app();
    let gesture = position_gesture(&app).expect("the wheel opened a preview");
    let moved = current(&app).unwrap().1;
    assert_eq!(stop_positions(&app), [32.0, 35.0, 60.0]);
    app.run("edit.clearHistory", json!({})).unwrap();
    app.run("text.tabs.set", json!({"stops": [{"position": 30, "leader": "a"}, {"position": 32, "leader": "b"}, {"position": 60, "leader": "c"}]}))
        .unwrap();
    app.begin_interaction("Tabs").unwrap();
    app.session.preview("text.tabs.set", &json!({"stops": stops_json(&moved)})).unwrap();
    assert_eq!(current(&app).unwrap().1, moved);

    crate::edits::end_removed(&mut app, &[gesture]);
    assert_eq!(current(&app).unwrap().1, moved, "closing Tabs leaves the replacement open");
    app.session.cancel_interaction().unwrap();
    tab_command(&mut app, DELETE_TAB);
    drop(app);

    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (60.0, "c")]), "Delete Tab removes the original pick at 30");
}

#[test]
fn redrawing_tabs_with_fewer_previewed_stops_preserves_the_committed_pick() {
    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    {
        let mut app = panel.app();
        app.run("edit.clearHistory", json!({})).unwrap();
        app.begin_interaction("Tabs").unwrap();
        app.session.preview("text.tabs.set", &json!({"stops": [{"position": 40}]})).unwrap();
        assert_eq!(stop_positions(&app), [40.0]);
    }
    panel.frame();
    panel.frame();
    let mut app = panel.app();
    assert_eq!(stop_positions(&app), [40.0], "redrawing leaves the preview open");
    app.session.cancel_interaction().unwrap();
    tab_command(&mut app, DELETE_TAB);
    drop(app);

    assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (60.0, "c")]), "Delete Tab removes the committed move");
}

#[test]
fn a_tabs_x_preview_committed_by_clear_history_ignores_the_wheels_late_release() {
    for delete_before_release in [false, true] {
        let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
        panel.wheel_field("X:", 5);
        panel.app().run("edit.clearHistory", json!({})).unwrap();
        if delete_before_release {
            tab_command(&mut panel.app(), DELETE_TAB);
        }
        panel.end_wheel();
        assert_eq!(undo_steps(&panel.app()), usize::from(delete_before_release), "release adds no undo step");
        if !delete_before_release {
            tab_command(&mut panel.app(), DELETE_TAB);
        }
        assert_eq!(led_stops(&panel, id), led(&[(32.0, "b"), (60.0, "c")]), "Delete Tab removes the committed move");
    }
}

#[test]
fn closing_tabs_after_clear_history_keeps_a_reflowed_stop_picked() {
    let (mut app, _, gesture) = reflowing_tabs_x_preview();
    app.run("edit.clearHistory", json!({})).unwrap();
    crate::edits::end_removed(&mut app, &[gesture]);
    let (node, para, _) = current_para(&app).unwrap();
    let picked = app.ui.tabs_panel.stop_for(shown_stop_target(&app, &node), &para.tabs);
    assert_eq!(para.tabs[picked].position, 120.0, "the pick survives after the starting range is gone");
}

#[test]
fn closing_tabs_after_the_committed_stops_are_replaced_keeps_the_original_index() {
    let (mut panel, id) = stops_panel(&[30.0, 32.0, 60.0], 0);
    panel.wheel_field("X:", 5);
    let gesture = position_gesture(&panel.app()).expect("the wheel opened a preview");
    let mut app = panel.app();
    app.run("edit.clearHistory", json!({})).unwrap();
    app.run("text.tabs.set", json!({"stops": [{"position": 32, "leader": "b"}, {"position": 35, "leader": "z"}, {"position": 60, "leader": "c"}]}))
        .unwrap();
    crate::edits::end_removed(&mut app, &[gesture]);
    tab_command(&mut app, DELETE_TAB);
    drop(app);

    assert_eq!(led_stops(&panel, id), led(&[(35.0, "z"), (60.0, "c")]), "a replacement at the same coordinate is a different stop");
}

#[test]
fn closing_tabs_after_clear_history_does_not_pick_a_stop_in_another_paragraph() {
    let mut app = indent_app(0.0, 0.0);
    let id = current(&app).unwrap().0.id.0;
    app.run("text.tabs.set", json!({"start": 0, "end": 0, "stops": [{"position": 30}, {"position": 32}, {"position": 60}]})).unwrap();
    app.run("text.tabs.set", json!({"start": 4, "end": 4, "stops": [{"position": 32}, {"position": 35}, {"position": 60}]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.wheel_field("X:", 5);
    let gesture = position_gesture(&panel.app()).expect("the wheel opened a preview");
    let mut app = panel.app();
    app.run("edit.clearHistory", json!({})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 4, "caret": 4}));
    assert_eq!(text_of(&app, id).para_at(0).tabs, text_of(&app, id).para_at(1).tabs, "both paragraphs show the same stops");

    crate::edits::end_removed(&mut app, &[gesture]);
    tab_command(&mut app, DELETE_TAB);
    assert_eq!(stop_positions(&app), [35.0, 60.0], "the second paragraph keeps its original pick");
    assert_eq!(stops_of(&app, id).iter().map(|s| s.0).collect::<Vec<_>>(), [32.0, 35.0, 60.0]);
}

/// A position typed in the X field of a paragraph with no stops adds a stop there with the chosen
/// alignment, keeps its hundredths of a point, picks it, and is one undo step.
#[test]
fn typing_x_into_a_paragraph_without_stops_adds_and_selects_a_stop() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 20, "text": "a\tb", "area": {"width": 300, "height": 100}})).unwrap();
    assert!(current(&app).unwrap().1.is_empty());
    app.ui.tabs_panel.align = TabAlign::Right;
    app.ui.tabs_panel.stop = 3;
    let before = undo_steps(&app);
    type_position(&mut app, 36.47);
    let stops = current(&app).unwrap().1;
    assert_eq!(stops.iter().map(|s| (s.position, s.align)).collect::<Vec<_>>(), [(36.47, TabAlign::Right)]);
    assert_eq!(app.ui.tabs_panel.stop, 0);
    assert_eq!(undo_steps(&app), before + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert!(current(&app).unwrap().1.is_empty());
}

/// In vertical type the position field is Y, and a position typed there for a paragraph with no
/// stops adds a stop.
#[test]
fn typing_y_into_vertical_type_without_stops_adds_a_stop() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 20, "text": "a\tb", "vertical": true})).unwrap();
    type_position(&mut app, 48.0);
    let stops = current(&app).unwrap().1;
    assert_eq!(stops.iter().map(|s| (s.position, s.align)).collect::<Vec<_>>(), [(48.0, TabAlign::Left)]);
}

/// A first stop past 100,000 pt adds no stop and records no undo step. A negative position adds
/// the stop at 0 pt.
#[test]
fn a_refused_first_stop_adds_nothing_and_records_no_undo() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 20, "text": "a\tb", "area": {"width": 300, "height": 100}})).unwrap();
    let before = undo_steps(&app);
    type_position(&mut app, 200000.0);
    assert!(current(&app).unwrap().1.is_empty());
    assert_eq!(undo_steps(&app), before);
    type_position(&mut app, -5.0);
    assert_eq!(stop_positions(&app), [0.0]);
    assert_eq!(undo_steps(&app), before + 1);
}

/// With the Selection tool on two texts, a first stop typed for the shown text, which has no
/// stops, becomes every selected text's stops in one undo step, replacing the other text's stop.
#[test]
fn typing_the_first_stop_over_mixed_paragraphs_uses_the_displayed_list() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let a = id(app.run("text.create", json!({"x": 10, "y": 20, "text": "a\tb", "area": {"width": 300, "height": 60}})).unwrap());
    let b = id(app.run("text.create", json!({"x": 10, "y": 100, "text": "c\td", "area": {"width": 250, "height": 60}})).unwrap());
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("text.tabs.set", json!({"stops": [{"position": 90}]})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    assert_eq!(current(&app).unwrap().0.id.0, a);
    let before = undo_steps(&app);
    type_position(&mut app, 25.0);
    for text in [a, b] {
        assert_eq!(text_of(&app, text).para_at(0).tabs.iter().map(|s| s.position).collect::<Vec<_>>(), [25.0], "text {text}");
    }
    assert_eq!(undo_steps(&app), before + 1);
}

/// The panel menu's Repeat Tab, Delete Tab and Clear All Tabs can be chosen while the text has
/// tab stops and show no check mark. Repeat Tab and Delete Tab act on the stop selected on the
/// ruler, and Clear All Tabs removes every stop.
#[test]
fn panel_menu_repeats_deletes_and_clears_tab_stops() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({})).unwrap();
    app.session.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb", "area": {"width": 300, "height": 100}})).unwrap();
    app.session.execute("text.tabs.set", &json!({"stops": [{"position": 30}, {"position": 50, "leader": "."}]})).unwrap();
    // Repeat Tab with the second stop selected: 20 copies of it, 20 pt apart (its distance from
    // the first stop), leader and all.
    app.ui.tabs_panel.stop = 1;
    tab_command(&mut app, "ui.tabs.repeatTab");
    let repeated = stop_positions(&app);
    assert_eq!((repeated.len(), &repeated[..4]), (22, &[30.0, 50.0, 70.0, 90.0][..]));
    assert!(current(&app).unwrap().1[2..].iter().all(|s| s.leader == "."));
    // Delete Tab removes the selected stop.
    tab_command(&mut app, "ui.tabs.deleteTab");
    assert_eq!(stop_positions(&app)[..3], [30.0, 70.0, 90.0]);
    // Clear All Tabs removes every stop, in one undo step of its own name.
    tab_command(&mut app, "ui.tabs.clearAll");
    assert!(stop_positions(&app).is_empty());
    assert_eq!(app.session.active().unwrap().history.undo.last().unwrap().label, "Clear All Tabs");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(stop_positions(&app).len(), 21);
}

#[test]
fn panel_menu_does_not_change_stops_while_an_indent_marker_is_selected() {
    let mut app = indent_app(24.0, 12.0);
    app.session.execute("text.tabs.set", &json!({"stops": [{"position": 50}, {"position": 70}]})).unwrap();
    app.ui.tabs_panel.stop = 1;
    app.ui.tabs_panel.marker = Some(RulerItem::FirstLine);
    let before = current(&app).unwrap().1;
    assert!(!can(&app, REPEAT_TAB) && !can(&app, DELETE_TAB), "Repeat Tab and Delete Tab are off");
    // A disabled command refuses; the stops stay as they were either way.
    let _ = app.run("ui.tabs.repeatTab", json!({}));
    assert_eq!(current(&app).unwrap().1, before);
    let _ = app.run("ui.tabs.deleteTab", json!({}));
    assert_eq!(current(&app).unwrap().1, before);
}

/// With 256 stops, a click on an empty part of the ruler adds none and shows the limit in the
/// status bar. Repeat Tab near the end of the list adds copies only up to 256 stops and shows the
/// limit too.
#[test]
fn the_ruler_and_repeat_tab_stop_at_256_stops() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({})).unwrap();
    app.session.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb", "area": {"width": 300, "height": 100}})).unwrap();
    // 250 stops 1 pt apart from 0 pt, then six 2 pt apart from 260 pt.
    let start: Vec<f64> = (0..250).map(f64::from).chain((0..6).map(|i| 260.0 + 2.0 * f64::from(i))).collect();
    let stops: Vec<Value> = start.iter().map(|p| json!({"position": p})).collect();
    app.session.execute("text.tabs.set", &json!({ "stops": stops })).unwrap();
    app.ui.tabs_panel.stop = 3;
    edit_ruler(&mut app, |v| v.stops.push(stop_at(290.0)));
    assert_eq!(stop_positions(&app), start);
    assert_eq!(app.ui.tabs_panel.stop, 3);
    assert_eq!(app.ui.status, "at most 256 tab stops");
    // Repeat Tab on the stop at 260 pt (11 pt past the one before it): five copies, not 20.
    app.status("");
    app.ui.tabs_panel.stop = 250;
    tab_command(&mut app, "ui.tabs.repeatTab");
    let repeated = stop_positions(&app);
    assert_eq!(repeated.len(), 256);
    assert_eq!(repeated[249..], [249.0, 260.0, 271.0, 282.0, 293.0, 304.0, 315.0]);
    assert_eq!(app.ui.status, "at most 256 tab stops");
}

/// Repeat Tab on the first stop spaces the copies by the stop's distance from the paragraph's
/// left indent (18 pt further in for each list level past the first), from the paragraph the
/// caret is in while the Type tool edits text.
#[test]
fn repeat_tab_measures_the_first_stop_from_the_left_indent() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({})).unwrap();
    app.session.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb\nc\td", "area": {"width": 300, "height": 100}})).unwrap();
    app.session.execute("text.setFormat", &json!({"leftIndent": 20})).unwrap();
    app.session.execute("text.tabs.set", &json!({"stops": [{"position": 50}]})).unwrap();
    // 30 pt from the indent at 20: copies at 80, 110, ...
    app.ui.tabs_panel.stop = 0;
    tab_command(&mut app, "ui.tabs.repeatTab");
    let repeated = stop_positions(&app);
    assert_eq!((repeated.len(), &repeated[..4]), (21, &[50.0, 80.0, 110.0, 140.0][..]));
    // A stop left of the indent: 15 pt from the indent at 20.
    app.session.execute("text.tabs.set", &json!({"stops": [{"position": 5}]})).unwrap();
    tab_command(&mut app, "ui.tabs.repeatTab");
    assert_eq!(stop_positions(&app)[..4], [5.0, 20.0, 35.0, 50.0]);
    // A list paragraph at level 2 is set 18 pt further in, at 38: copies every 12 pt.
    app.session.execute("text.setFormat", &json!({"list": "bullet", "listLevel": 2})).unwrap();
    app.session.execute("text.tabs.set", &json!({"stops": [{"position": 50}]})).unwrap();
    tab_command(&mut app, "ui.tabs.repeatTab");
    assert_eq!(stop_positions(&app)[..3], [50.0, 62.0, 74.0]);
    // The Type tool's caret in the second paragraph, indented 40 pt: its stop at 50 repeats
    // every 10 pt, and the first paragraph keeps its stop.
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    let id = app.run("text.create", json!({"x": 10, "y": 20, "text": "a\tb\nc\td"})).unwrap()["id"].clone();
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.run("text.setFormat", json!({"id": id, "leftIndent": 20})).unwrap();
    app.run("text.setFormat", json!({"id": id, "start": 4, "end": 7, "leftIndent": 40})).unwrap();
    app.run("text.tabs.set", json!({"id": id, "stops": [{"position": 50}]})).unwrap();
    app.session.set_tool_option("select", &json!({"start": 5, "end": 5}));
    tab_command(&mut app, "ui.tabs.repeatTab");
    assert_eq!(stop_positions(&app)[..3], [50.0, 60.0, 70.0]);
    app.session.set_tool_option("select", &json!({"start": 0, "end": 0}));
    assert_eq!(stop_positions(&app), [50.0]);
}

/// After Delete Tab removes the last stop, the ruler shows the stop before it selected, and
/// Delete Tab removes that one next.
#[test]
fn delete_tab_after_the_last_stop_deletes_the_stop_the_ruler_shows_selected() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({})).unwrap();
    app.session.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb", "area": {"width": 300, "height": 100}})).unwrap();
    app.session.execute("text.tabs.set", &json!({"stops": [{"position": 30}, {"position": 50}]})).unwrap();
    app.ui.tabs_panel.stop = 1;
    tab_command(&mut app, "ui.tabs.deleteTab");
    assert_eq!(current(&app).unwrap().1.len(), 1);
    tab_command(&mut app, "ui.tabs.deleteTab");
    assert!(current(&app).unwrap().1.is_empty());
}

/// The panel's rect while it floats.
fn tabs_rect(app: &VectorcraftApp) -> egui::Rect {
    app.ui.dock_workspace.layout().floating.iter().find(|w| w.contains(&"tabs".to_string())).unwrap().rect
}

/// Sets the canvas to a 1000 by 700 pt area starting `top` points down the window, at `zoom`.
fn show_canvas(app: &mut VectorcraftApp, top: f32, zoom: f64) {
    if let Some(v) = app.view_mut() {
        v.rect = egui::Rect::from_min_size(egui::pos2(50.0, top), egui::vec2(1000.0, 700.0));
        v.zoom = zoom;
    }
}

/// Position Panel Above Text on text narrower than a floating panel can be at the zoom: the panel
/// comes out wider than asked, and its ruler draws the text at the zoom, running on past the text,
/// so its marks stay over the text. A ruler wider than the narrowest panel, for other text or in
/// another document fits the span to its width as before.
#[test]
fn above_text_keeps_the_zoom_on_a_ruler_wider_than_asked() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    app.session.execute("text.create", &json!({"x": 40, "y": 200, "text": "a\tb", "area": {"width": 100, "height": 100}})).unwrap();
    show_canvas(&mut app, 40.0, 0.5);
    let (node, _, span) = current(&app).unwrap();
    place_above_text(&mut app, &node, span);
    // The panel asked for: a 50 pt ruler, less than the narrowest panel's.
    let asked = tabs_rect(&app).width();
    assert!((asked - RULER_LEFT * 2.0 - 50.0).abs() < 0.01, "{asked}");
    // Screen points per point of text on a ruler `width` wide, for the selected text.
    let scale = |app: &VectorcraftApp, width: f32| {
        let (node, _, span) = current(app).unwrap();
        // PLAN: assumed ruler_scale(&VectorcraftApp, &Node, f64, f32) -> f64 (type-w17 note 8)
        ruler_scale(app, &node, span, width)
    };
    let narrowest = crate::panel_docking::PANEL_MIN_WIDTH;
    let fitted = (f64::from(narrowest) - 8.0) / span;
    let at_zoom = scale(&app, narrowest);
    assert!((at_zoom - 0.5).abs() < 1e-3, "{at_zoom}");
    let other =
        app.session.execute("text.create", &json!({"x": 300, "y": 200, "text": "c", "area": {"width": 100, "height": 100}})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [other]})).unwrap();
    assert!((scale(&app, narrowest) - fitted).abs() < 1e-3, "other text fits its span to the ruler");
    app.session.execute("select.set", &json!({"ids": [node.id.0]})).unwrap();
    assert!((scale(&app, narrowest) - 0.5).abs() < 1e-3);
    // At another zoom the ruler follows it.
    if let Some(v) = app.view_mut() {
        v.zoom = 2.0;
    }
    assert!((scale(&app, narrowest) - 2.0).abs() < 1e-3, "another zoom");
    if let Some(v) = app.view_mut() {
        v.zoom = 0.5;
    }
    app.session.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    app.session.execute("text.create", &json!({"x": 40, "y": 200, "text": "d", "area": {"width": 100, "height": 100}})).unwrap();
    if let Some(v) = app.view_mut() {
        v.zoom = 0.5;
    }
    assert!((scale(&app, narrowest) - fitted).abs() < 1e-3, "another document");
    assert!(app.session.set_active(0));
    assert!((scale(&app, narrowest) - 0.5).abs() < 1e-3);
    // The panel made wider than the narrowest floating window fits the span to its ruler again.
    let at = tabs_rect(&app).min;
    crate::panel_docking::place_floating(&mut app, "tabs", at, 400.0).unwrap();
    let wide = scale(&app, tabs_rect(&app).width());
    assert!((wide - (400.0 - 8.0) / span).abs() < 1e-3, "{wide}");
}

/// Position Panel Above Text floats the panel over the text, its ruler's 0 on the frame's left
/// edge and a stop's mark over the column it sets, at any zoom (#729).
#[test]
fn above_text_puts_the_ruler_over_the_text_at_the_zoom() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    app.session.execute("text.create", &json!({"x": 40, "y": 200, "text": "a\tb", "area": {"width": 300, "height": 100}})).unwrap();
    for zoom in [1.0, 2.0] {
        // The canvas starts low enough in the window for the panel to fit above the text at 200%.
        show_canvas(&mut app, 440.0, zoom);
        let (node, _, span) = current(&app).unwrap();
        above_text(&mut app, &node, span).unwrap();
        let g = tabs_rect(&app);
        let frame = egui::Rect::from_points(&app.canvas_view().unwrap().quad(node.geometric_bounds().unwrap()));
        assert!((g.min.x + RULER_LEFT - frame.left()).abs() < 0.01, "0 on the frame's left edge");
        assert!(g.min.y < frame.top(), "above the text");
        // The ruler (the panel less its margins) spans the frame at this zoom.
        let ruler = g.width() - RULER_LEFT * 2.0;
        assert!((ruler - frame.width()).abs() < 0.01, "{ruler} {}", frame.width());
        assert!((ruler - 300.0 * zoom as f32).abs() < 0.01);
    }
    let windows = app.ui.dock_workspace.layout().floating.iter().filter(|w| w.contains(&"tabs".to_string())).count();
    assert_eq!(windows, 1, "placed again, not floated twice");
}

/// Text near the top of the window: Position Panel Above Text puts the panel just below the text,
/// so the panel does not go above the screen and the text stays in view. Text with no room below
/// it either gets the panel at the window's top.
#[test]
fn above_text_keeps_the_panel_bar_in_the_window() {
    for (text_height, below) in [(100.0, true), (760.0, false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        app.session.execute("text.create", &json!({"x": 40, "y": 10, "text": "a\tb", "area": {"width": 300, "height": text_height}})).unwrap();
        show_canvas(&mut app, 40.0, 1.0);
        let (node, _, span) = current(&app).unwrap();
        let frame = egui::Rect::from_points(&app.canvas_view().unwrap().quad(node.geometric_bounds().unwrap()));
        assert!(frame.top() < 240.0, "no room above the text");
        above_text(&mut app, &node, span).unwrap();
        let top = if below { frame.bottom() + 6.0 } else { 0.0 };
        assert_eq!(tabs_rect(&app).min.y, top, "text {text_height} high");
    }
}

/// Position Panel Above Text puts the panel at the window's top when the place below the text is
/// above the window (text panned above the canvas), or when the panel at the height it floats at
/// does not fit below the text in the canvas.
#[test]
fn above_text_puts_the_panel_at_the_top_when_below_the_text_does_not_fit() {
    // The view's centre and the text's height: panned so the text is above the canvas, and a text
    // whose bottom leaves the canvas 14 points less room than the height the panel floats at (the
    // text's top is at 60 on screen, the canvas's bottom at 740 and the panel 6 below the text).
    let floats = crate::panel_docking::floating_height(&VectorcraftApp::new(Session::new(), Default::default()), "tabs");
    for (center_y, text_height) in [(600.0, 100.0), (350.0, f64::from(694.0 - floats))] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 600, "height": 800})).unwrap();
        app.session.execute("text.create", &json!({"x": 40, "y": 20, "text": "a\tb", "area": {"width": 300, "height": text_height}})).unwrap();
        show_canvas(&mut app, 40.0, 1.0);
        if let Some(v) = app.view_mut() {
            v.center = craft_geom::Point::new(300.0, center_y);
        }
        let (node, _, span) = current(&app).unwrap();
        above_text(&mut app, &node, span).unwrap();
        // Neither above the text (off the window) nor below it (inside the canvas): at the window's top.
        let (top, canvas) = (tabs_rect(&app).min.y, app.canvas_view().unwrap().rect);
        assert!(canvas.top() > 0.0, "canvas {canvas:?}");
        assert_eq!(top, 0.0, "view centered at y {center_y}: panel top {top}, canvas {canvas:?}");
    }
}

/// An app with area texts that each have decimal stops, aligned on a period with no leader, at
/// `positions`, and the first text selected. → the app and the texts' ids.
fn decimal_stops_app(texts: usize, positions: &[f64]) -> (VectorcraftApp, Vec<u64>) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let stops: Vec<_> = positions.iter().map(|p| json!({"position": p, "align": "decimal"})).collect();
    let ids: Vec<u64> = (0..texts)
        .map(|i| {
            let y = 20.0 + 80.0 * i as f64;
            let id = app.run("text.create", json!({"x": 10, "y": y, "text": "a\t1.5", "area": {"width": 300, "height": 60}})).unwrap();
            let id = id["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            app.run("text.tabs.set", json!({"stops": stops})).unwrap();
            id
        })
        .collect();
    app.run("select.set", json!({"ids": [ids[0]]})).unwrap();
    (app, ids)
}

/// The stops of the first paragraph of text `id` as (position, leader, align on).
fn stops_of(app: &VectorcraftApp, id: u64) -> Vec<(f64, String, char)> {
    text_of(app, id).para_at(0).tabs.iter().map(|s| (s.position, s.leader.clone(), s.align_on)).collect()
}

/// Selects all of the focused field's text, types `text` and leaves it unentered.
fn draft(panel: &mut crate::tests::panel_harness::Panel, label: &str, role: craft::ui::contract::Role, text: &str) {
    panel.click_role(label, role);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
}

/// The Left Indent drag sets each selected paragraph once on release, including any paragraph
/// that the indent pushes into the next frame.
#[test]
fn a_left_indent_drag_at_a_threaded_frames_end_sets_every_selected_paragraph_on_release() {
    for at_frame_end in [false, true] {
        check_left_indent_drag(at_frame_end);
    }
}

fn check_left_indent_drag(at_frame_end: bool) {
    use craft::ui::contract::Role;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 1000})).unwrap();
    let story = (1..=12).map(|i| format!("p{i} aaa bbb ccc")).collect::<Vec<_>>().join("\n");
    let a = app.run("text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 200, "height": 60}})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [300, 10, 200, 950]})).unwrap()["id"].as_u64().unwrap();
    let shown = text_of(&app, a).plain_text();
    let end = if at_frame_end { shown.len() } else { shown.rfind('\n').unwrap() };
    let selected: Vec<_> = shown[..end].split('\n').enumerate().map(|(i, _)| format!("p{}", i + 1)).collect();
    assert!(selected.len() >= 3, "{shown:?}");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": end}));
    let undo = undo_steps(&app);
    // Each paragraph of the story by its first word, with its left indent; a paragraph continued
    // from the frame before is counted once.
    let lefts = |app: &VectorcraftApp| -> Vec<(String, f64)> {
        [a, b]
            .into_iter()
            .flat_map(|id| {
                let t = text_of(app, id);
                t.plain_text()
                    .split('\n')
                    .enumerate()
                    .filter(|(i, text)| !text.is_empty() && (*i > 0 || !t.first_para_continues))
                    .map(|(i, text)| (text.split(' ').next().unwrap_or_default().to_string(), t.para_at(i).left_indent))
                    .collect::<Vec<_>>()
            })
            .collect()
    };

    let before = lefts(&app);
    let ruler = ruler_id(&app, edited_paragraph(&app, &current_para(&app).unwrap().0));
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    let per_point = (panel.rect("Tabs").width() - 8.0) / 200.0;
    let from = panel.rect_role("Left Indent", Role::SLIDER).center();
    // Either position wraps every paragraph onto more lines, which pushes selected paragraphs into
    // the next frame once it is applied.
    panel.drag_hold_role("Left Indent", Role::SLIDER, egui::vec2(130.0 * per_point, 0.0));
    panel.frame_with(vec![egui::Event::PointerMoved(from + egui::vec2(160.0 * per_point, 0.0))]);
    let released = f64::from(TextRuler::dragging(panel.ctx(), ruler).unwrap().position);
    assert!(released > 140.0, "the released position: {released}");
    {
        let app = panel.app();
        assert_eq!(lefts(&app), before, "the held drag changes no paragraph");
        assert_eq!(text_of(&app, a).plain_text(), shown, "the held drag moves no text into the next frame");
        assert_eq!(undo_steps(&app), undo);
    }
    panel.release();

    let app = panel.app();
    let expected: Vec<_> = before
        .into_iter()
        .map(|(name, left)| {
            let left = if selected.contains(&name) { released } else { left };
            (name, left)
        })
        .collect();
    assert_eq!(lefts(&app), expected, "selection ends at byte {end} of {shown:?}");
    assert!(text_of(&app, a).plain_text().len() < end, "the indent pushes text into the next frame");
    assert_eq!(undo_steps(&app), undo + 1);
}

/// A stop dragged onto another stop merges with it on release in one undo step. The next drag
/// moves the remaining stop and records its own undo step.
#[test]
fn a_stop_drag_released_on_another_stop_applies_the_merge_once() {
    use craft::ui::contract::Role;
    let (mut app, _) = decimal_stops_app(1, &[0.0, 80.0]);
    app.run("text.setFormat", json!({"leftIndent": 40})).unwrap();
    let undo = undo_steps(&app);
    let ruler = ruler_id(&app, edited_paragraph(&app, &current_para(&app).unwrap().0));
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    let width = panel.rect("Tabs").width();
    panel.drag_hold_role("Decimal Tab at 80.0 pt", Role::SLIDER, egui::vec2(-width / 3.0, 0.0));
    let held = TextRuler::dragging(panel.ctx(), ruler).unwrap();
    assert_eq!(held.item, RulerItem::Stop(0), "the grabbed stop takes the first stop's index");
    assert_eq!(stop_positions(&panel.app()), vec![0.0, 80.0]);
    assert_eq!(undo_steps(&panel.app()), undo);
    // A visible ruler keeps the merge pending even when the grabbed stop's part is gone.
    for _ in 0..40 {
        panel.frame();
    }
    craft::ui::testing::memory::dispose_evicted(panel.ctx());
    panel.frame();
    assert!(panel.app().ui.tabs_panel.drag.is_some());

    panel.release();
    panel.frame();
    assert_eq!(stop_positions(&panel.app()), vec![0.0]);
    assert_eq!(undo_steps(&panel.app()), undo + 1);

    panel.drag_hold_role("Decimal Tab at 0.0 pt", Role::SLIDER, egui::vec2(width / 3.0, 0.0));
    assert!(panel.app().ui.tabs_panel.drag.is_some());
    assert_eq!(stop_positions(&panel.app()), vec![0.0]);
    assert_eq!(undo_steps(&panel.app()), undo + 1);
    panel.release();
    assert!(matches!(stop_positions(&panel.app()).as_slice(), [position] if *position > 0.0));
    assert_eq!(undo_steps(&panel.app()), undo + 2);
}

/// Hiding the ruler until its gesture is removed discards a pending edit. Reopening it and
/// releasing an unrelated click must leave both the stops and undo history unchanged.
#[test]
fn a_removed_ruler_drag_never_applies_on_an_unrelated_release() {
    use craft::ui::contract::Role;
    use std::{cell::Cell, rc::Rc};
    let (app, _) = decimal_stops_app(1, &[40.0]);
    let undo = undo_steps(&app);
    let visible = Rc::new(Cell::new(true));
    let shown = Rc::clone(&visible);
    let mut panel = crate::tests::panel_harness::Panel::showing(app, move |app, ui| {
        if shown.get() {
            show(app, ui);
        }
    });
    panel.drag_hold_role("Decimal Tab at 40.0 pt", Role::SLIDER, egui::vec2(40.0, 0.0));
    assert!(panel.app().ui.tabs_panel.drag.as_ref().unwrap().proposed.is_some());
    visible.set(false);
    panel.release();
    // Leave the component unshown through the runtime's gesture eviction.
    for _ in 0..40 {
        panel.frame();
    }
    // The host drops evicted slots outside the frame hooks, emitting their removal notifications.
    craft::ui::testing::memory::dispose_evicted(panel.ctx());
    panel.frame();
    assert!(panel.app().ui.tabs_panel.drag.is_none(), "removing the ruler discards the pending proposal");
    visible.set(true);
    panel.frame();
    let outside = egui::pos2(700.0, 500.0);
    panel.drag_hold_between(outside, outside);
    panel.release();
    assert_eq!(stop_positions(&panel.app()), vec![40.0]);
    assert_eq!(undo_steps(&panel.app()), undo);
    // The reopened ruler still accepts a fresh drag.
    panel.drag_hold_role("Decimal Tab at 40.0 pt", Role::SLIDER, egui::vec2(40.0, 0.0));
    panel.release();
    assert!(stop_positions(&panel.app())[0] > 40.0);
    assert_eq!(undo_steps(&panel.app()), undo + 1);
}

/// Removing another component preserves a live ruler drag. Repeated cleanup after commit changes nothing.
#[test]
fn removing_another_gesture_preserves_the_pending_ruler_drag() {
    use craft::ui::contract::Role;
    let (app, _) = decimal_stops_app(1, &[40.0]);
    let undo = undo_steps(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.drag_hold_role("Decimal Tab at 40.0 pt", Role::SLIDER, egui::vec2(40.0, 0.0));
    let id = panel.app().ui.tabs_panel.drag.as_ref().unwrap().id;
    crate::edits::end_removed(&mut panel.app(), &[]);
    crate::edits::end_removed(&mut panel.app(), &[id.next()]);
    assert!(panel.app().ui.tabs_panel.drag.is_some());
    panel.release();
    assert!(stop_positions(&panel.app())[0] > 40.0);
    assert_eq!(undo_steps(&panel.app()), undo + 1);
    crate::edits::end_removed(&mut panel.app(), &[id]);
    crate::edits::end_removed(&mut panel.app(), &[id]);
    assert!(panel.app().ui.tabs_panel.drag.is_none());
    assert_eq!(undo_steps(&panel.app()), undo + 1);
}

/// Linking another frame to the selected frame during a stop drag discards the drag on release.
#[test]
fn a_stop_drag_released_after_linking_a_frame_sets_no_text() {
    use craft::ui::contract::Role;
    let (app, ids) = decimal_stops_app(2, &[40.0]);
    let [a, b] = [ids[0], ids[1]];
    let (node, para, _) = current_para(&app).unwrap();
    let edited = edited_paragraph(&app, &node);
    let values = ruler_values(&para, &para.tabs);
    let ruler = ruler_id(&app, edited);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.drag_hold_role("Decimal Tab at 40.0 pt", Role::SLIDER, egui::vec2(40.0, 0.0));
    assert!(TextRuler::dragging(panel.ctx(), ruler).unwrap().position > 40.0);

    let (before, undo) = {
        let mut app = panel.app();
        let linked = app.run("text.thread.setNeighbor", json!({"id": a, "side": "next", "neighbor": b})).unwrap();
        assert_eq!(linked["changed"], json!(true));
        let (node, para, _) = current_para(&app).unwrap();
        assert_eq!(edited_paragraph(&app, &node), edited);
        assert_eq!(ruler_values(&para, &para.tabs), values);
        ([stops_of(&app, a), stops_of(&app, b)], undo_steps(&app))
    };
    panel.frame();
    panel.release();

    let app = panel.app();
    assert_eq!([stops_of(&app, a), stops_of(&app, b)], before);
    assert_eq!(undo_steps(&app), undo);
}

/// A ruler drag that is released after the selection moved to another text whose ruler shows the
/// same values sets neither text, also when the selection moved back before the release.
#[test]
fn a_ruler_drag_released_after_the_selection_moves_sets_no_text() {
    use craft::ui::contract::Role;
    for back in [false, true] {
        let (app, ids) = decimal_stops_app(2, &[40.0]);
        let old = ruler_id(&app, edited_paragraph(&app, &current_para(&app).unwrap().0));
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        panel.drag_hold_role("Left Indent", Role::SLIDER, egui::vec2(40.0, 0.0));
        assert!(TextRuler::dragging(panel.ctx(), old).is_some());
        panel.app().run("select.set", json!({"ids": [ids[1]]})).unwrap();
        panel.frame();
        let current = {
            let app = panel.app();
            ruler_id(&app, edited_paragraph(&app, &current_para(&app).unwrap().0))
        };
        assert!(TextRuler::dragging(panel.ctx(), current).is_none());
        if back {
            panel.app().run("select.set", json!({"ids": [ids[0]]})).unwrap();
            panel.frame();
            assert!(TextRuler::dragging(panel.ctx(), old).is_none());
        }
        panel.release();
        let app = panel.app();
        for id in &ids {
            assert_eq!(text_of(&app, *id).para_at(0).left_indent, 0.0, "text {id}, selection moved back: {back}");
        }
    }
}

/// A group drag keeps each stop's attributes when it lands on another stop's old position.
#[test]
fn stops_dragged_together_keep_their_own_alignment_and_leader() {
    for (first, second, end) in [(36.0, 72.0, 108.0), (31_000.002, 31_900.0, 32_800.0)] {
        for move_all in [false, true] {
            let mut app = guide_app(&[]);
            app.run(
                "text.tabs.set",
                json!({"stops": [{"position": first, "align": "center", "leader": ".", "alignOn": ","}, {"position": second, "align": "right"}]}),
            )
            .unwrap();
            let (node, para, span) = current_para(&app).unwrap();
            let before = ruler_values(&para, &para.tabs);
            let mut after = before.clone();
            if move_all {
                let shift = after.stops[1].position - after.stops[0].position;
                for stop in &mut after.stops {
                    stop.position += shift;
                }
            } else {
                after.stops[0].position = end as f32;
                after.stops.swap(0, 1);
            }
            apply_ruler_edit(&mut app, &node, &para, span, &before, &after, move_all);
            let stops: Vec<_> = current(&app).unwrap().1.into_iter().map(|s| (s.position, s.align, s.leader, s.align_on)).collect();
            let mut attributes = [(TabAlign::Center, ".".to_string(), ','), (TabAlign::Right, String::new(), '.')];
            if !move_all {
                attributes.swap(0, 1);
            }
            let expected = [second, end].into_iter().zip(attributes).map(|(at, (align, leader, on))| (at, align, leader, on)).collect::<Vec<_>>();
            assert_eq!(stops, expected, "group drag: {move_all}");
        }
    }
}

/// A value typed in the X, Leader or Align On field and not yet entered is dropped when the
/// selection moves to another text whose stop holds the same values. X keeps its original preview;
/// Enter leaves the new target untouched. A fresh edit for the newly selected text still sets its stop.
#[test]
fn a_field_value_typed_before_the_selection_changes_does_not_reach_the_new_text() {
    use craft::ui::contract::Role;
    for (label, role, typed) in [("X:", Role::SPIN_BUTTON, "70"), ("Leader:", Role::TEXT_INPUT, "-"), ("Align On:", Role::TEXT_INPUT, ",")] {
        let (app, ids) = decimal_stops_app(2, &[40.0]);
        let (a, b) = (ids[0], ids[1]);
        let before = stops_of(&app, a);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        draft(&mut panel, label, role, typed);
        let original = stops_of(&panel.app(), a);
        let mut expected = before.clone();
        if label == "X:" {
            expected[0].0 = 70.0;
        }
        assert_eq!(original, expected, "{label}: input frame changes only X");
        assert_eq!(stops_of(&panel.app(), b), before, "the new target is untouched on input");
        panel.app().run("select.set", json!({"ids": [b]})).unwrap();
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        for id in [a, b] {
            assert_eq!(
                &stops_of(&panel.app(), id),
                if id == a { &original } else { &before },
                "{label} {typed:?} typed for text {a}, entered after selecting text {b}: text {id}"
            );
        }
        draft(&mut panel, label, role, typed);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(stops_of(&panel.app(), a), original, "{label} {typed:?} typed for text {b}: text {a}");
        assert_ne!(stops_of(&panel.app(), b), before, "{label} {typed:?} typed for text {b} sets its stop");
    }
}

/// A value typed in the X, Leader or Align On field and not yet entered is dropped when Undo takes its text away
/// and new text whose stop holds the same values takes the undone text's id: Enter then leaves the new text's stops
/// as they were.
#[test]
fn a_field_value_typed_before_undo_does_not_reach_text_that_takes_the_undone_texts_id() {
    use craft::ui::contract::Role;
    for (label, role, typed) in [("X:", Role::SPIN_BUTTON, "70"), ("Leader:", Role::TEXT_INPUT, "-"), ("Align On:", Role::TEXT_INPUT, ",")] {
        let (app, ids) = decimal_stops_app(1, &[40.0]);
        let before = stops_of(&app, ids[0]);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        draft(&mut panel, label, role, typed);
        let again = {
            let mut app = panel.app();
            if label == "X:" {
                assert_eq!(stops_of(&app, ids[0])[0].0, 70.0, "X previews on the input frame");
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(stops_of(&app, ids[0]), before, "Undo restores the preview before removing the text");
            }
            // Undo the stops, then the text itself.
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            let id = app.run("text.create", json!({"x": 10, "y": 20, "text": "a\t1.5", "area": {"width": 300, "height": 60}})).unwrap()["id"]
                .as_u64()
                .unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            app.run("text.tabs.set", json!({"stops": [{"position": 40.0, "align": "decimal"}]})).unwrap();
            id
        };
        assert_eq!(again, ids[0], "the new text takes the undone text's id");
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(stops_of(&panel.app(), again), before, "{label} {typed:?} typed before Undo, entered for the new text");
    }
}

/// A value typed in the X, Leader or Align On field for text duplicated in a preview and not yet entered is dropped
/// when canceling the preview takes the copy away and a new copy takes its id: Enter then leaves the new copy's
/// stops as they were. Typing leaves the original Duplicate and the temporary copy's stops intact.
#[test]
fn a_field_value_typed_before_a_canceled_preview_does_not_reach_text_that_takes_the_copys_id() {
    use craft::ui::contract::Role;
    for (label, role, typed) in [("X:", Role::SPIN_BUTTON, "70"), ("Leader:", Role::TEXT_INPUT, "-"), ("Align On:", Role::TEXT_INPUT, ",")] {
        let (mut app, ids) = decimal_stops_app(1, &[40.0]);
        let before = stops_of(&app, ids[0]);
        app.session.begin_interaction("Duplicate").unwrap();
        app.session.preview("edit.duplicate", &json!({})).unwrap();
        let duplicate = app.session.active().unwrap().interaction.as_ref().unwrap().id;
        let copy = app.session.active().unwrap().selection.objects.clone();
        assert!(copy.len() == 1 && copy[0].0 != ids[0], "the preview selects the copy");
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        draft(&mut panel, label, role, typed);
        {
            let mut app = panel.app();
            assert_eq!(
                app.session.active().unwrap().interaction.as_ref().map(|it| (it.id, it.label.as_str())),
                Some((duplicate, "Duplicate")),
                "{label}: typing leaves the external Duplicate alive"
            );
            assert_eq!(stops_of(&app, copy[0].0), before, "{label}: typing leaves the temporary copy's stops unchanged");
            let rollbacks = app.session.active().unwrap().rollbacks;
            app.session.cancel_interaction().unwrap();
            assert!(app.session.active().unwrap().rollbacks > rollbacks, "canceling the preview advances the rollback count");
            app.run("edit.duplicate", json!({})).unwrap();
            assert_eq!(app.session.active().unwrap().selection.objects, copy, "the new copy takes the canceled copy's id");
        }
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(stops_of(&panel.app(), copy[0].0), before, "{label} {typed:?} typed before the preview was canceled, entered for the new copy");
    }
}

/// A Leader value typed with two texts selected and not yet entered is dropped when the selection
/// changes to the first text and a third one: the panel still shows the first text, but Enter
/// would set every selected text's stops.
#[test]
fn a_field_value_typed_before_other_texts_join_the_selection_does_not_reach_them() {
    let (app, ids) = decimal_stops_app(3, &[40.0]);
    let before = stops_of(&app, ids[0]);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.app().run("select.set", json!({"ids": [ids[0], ids[1]]})).unwrap();
    draft(&mut panel, "Leader:", craft::ui::contract::Role::TEXT_INPUT, "-");
    panel.app().run("select.set", json!({"ids": [ids[0], ids[2]]})).unwrap();
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    for &id in &ids {
        assert_eq!(
            stops_of(&panel.app(), id),
            before,
            "Leader typed for texts {} and {}, entered after selecting {} and {}: text {id}",
            ids[0],
            ids[1],
            ids[0],
            ids[2]
        );
    }
}

/// A Leader or Align On value typed for one stop and not yet entered is dropped when the ruler
/// picks another stop of the paragraph with the same leader and alignment character.
#[test]
fn a_field_value_typed_before_another_stop_is_picked_does_not_reach_that_stop() {
    use craft::ui::contract::Role;
    for (label, typed) in [("Leader:", "-"), ("Align On:", ",")] {
        let (app, ids) = decimal_stops_app(1, &[30.0, 60.0]);
        let before = stops_of(&app, ids[0]);
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        panel.app().ui.tabs_panel.stop = 0;
        draft(&mut panel, label, Role::TEXT_INPUT, typed);
        panel.app().ui.tabs_panel.stop = 1;
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(stops_of(&panel.app(), ids[0]), before, "{label} {typed:?} typed for the first stop, entered after picking the second");
    }
}

/// An X value typed in one document and not yet entered is dropped when another document becomes
/// active, also when the text selected there has the same id and the same stops.
#[test]
fn an_x_value_typed_before_another_document_is_activated_does_not_reach_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ids: Vec<u64> = (0..2)
        .map(|_| {
            app.run("file.new", json!({})).unwrap();
            let id = app.run("text.create", json!({"x": 10, "y": 20, "text": "a\t1.5", "area": {"width": 300, "height": 60}})).unwrap();
            let id = id["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            app.run("text.tabs.set", json!({"stops": [{"position": 40, "align": "decimal"}]})).unwrap();
            id
        })
        .collect();
    assert_eq!(ids[0], ids[1], "the two documents' texts have the same id");
    let id = ids[0];
    let before = stops_of(&app, id);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    draft(&mut panel, "X:", craft::ui::contract::Role::SPIN_BUTTON, "70");
    let mut previewed = before.clone();
    previewed[0].0 = 70.0;
    assert_eq!(stops_of(&panel.app(), id), previewed, "the original document previews on the input frame");
    panel.app().run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(stops_of(&panel.app(), id), before, "activation leaves the new document untouched");
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    for index in [0, 1] {
        panel.app().run("document.activate", json!({"index": index})).unwrap();
        assert_eq!(
            &stops_of(&panel.app(), id),
            if index == 1 { &previewed } else { &before },
            "X typed in the second document, entered after activating the first: document {index}"
        );
    }
}

/// The stops of every paragraph of text `id` as (position, leader, align on).
fn paragraph_stops(app: &VectorcraftApp, id: u64) -> Vec<Vec<(f64, String, char)>> {
    let t = text_of(app, id);
    (0..t.paragraph_count()).map(|i| t.para_at(i).tabs.iter().map(|s| (s.position, s.leader.clone(), s.align_on)).collect()).collect()
}

/// Clear All Tabs returns an error on a paragraph without stops and leaves a size scrub open.
#[test]
fn clear_all_without_stops_leaves_a_size_scrub_open() {
    use super::super::character::{apply_text_event, format};
    use craft::behavior::{CancelReason, Mixed};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "One paragraph.", "size": 12, "area": {"width": 150, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    assert!(stop_positions(&app).is_empty());
    let before = app.session.active().unwrap().doc.clone();

    let id = GestureId::new(1);
    let size = |app: &mut VectorcraftApp, value: &f64| format(app, json!({"size": value}));
    apply_text_event(&mut app, &EditEvent::begin(id, Mixed::Same(12.0), "Size".into(), None), size);
    apply_text_event(&mut app, &EditEvent::update(id, 24.0), size);
    assert_eq!(text_of(&app, a).runs[0].style.size, 24.0);
    assert_eq!(app.run(CLEAR_ALL, json!({})), Err(format!("{CLEAR_ALL} is not available")));
    assert!(app.session.in_interaction());
    apply_text_event(&mut app, &EditEvent::cancel(id, CancelReason::Escape, None), size);
    assert_eq!(app.session.active().unwrap().doc, before);
}

/// Two threaded frames with different stops in the first two paragraphs and the caret in the second paragraph.
fn threaded_tabs_at_caret() -> (VectorcraftApp, u64, u64, usize) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let text = "First paragraph wraps over lines.\nSecond paragraph.";
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let caret = text.find("Second").unwrap() + 1;
    for (at, stops) in [(0, [36, 72]), (caret, [90, 110])] {
        let stops = json!([{"position": stops[0]}, {"position": stops[1]}]);
        app.run("text.tabs.set", json!({"id": a, "start": at, "end": at, "stops": stops})).unwrap();
    }
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": caret, "caret": caret}));
    assert_eq!(stop_positions(&app), [90.0, 110.0]);
    (app, a, b, caret)
}

/// Changes the first-line indent during a dialog's live preview that moved the selected paragraphs: from the ruler when the
/// dialog keeps outside edits as steps of their own (`marked`), else from the X field. Either one indents the paragraphs
/// the Type tool's range selects in the text without the preview.
fn indent_edit_over_dialog_preview(marked: bool) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let text = "Aaaa\nBbbb\nCccc\nDddd\nEeee\nFfff\nGggg\nHhhh\nIiii\nJjjj";
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    let baseline = text_of(&app, b).plain_text();
    let second = baseline.find('\n').unwrap() + 1;
    app.run("text.setFormat", json!({"paragraphIndents": [{"id": b, "start": second, "leftIndent": 10}]})).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 1, "caret": second + 1}));
    let mut preview = crate::dialogs::preview::LivePreview::default();
    preview.run(&mut app, true, "Format", "text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap().unwrap();
    if marked {
        preview.keep_outside_edits(&mut app);
    }
    let (_, start, _) = super::super::character::text_editing_shown(&app).unwrap();
    assert!(start > 1);

    if marked {
        let (node, para, span) = current_para(&app).unwrap();
        let before = ruler_values(&para, &para.tabs);
        let mut after = before.clone();
        after.first_line_indent += 20.0;
        apply_ruler_edit(&mut app, &node, &para, span, &before, &after, false);
    } else {
        app.ui.tabs_panel.marker = Some(RulerItem::FirstLine);
        type_position(&mut app, 20.0);
        assert!(!app.text_preview);
    }

    let text = text_of(&app, b);
    assert_eq!(text.plain_text(), baseline);
    let first = text.paragraphs_in(1, 1).start;
    let second = text.paragraphs_in(second, second).start;
    let first_line = |i| text.para_at(i).laid_out_left_indent() + text.para_at(i).first_line_indent;
    assert!(first_line(first) > 0.0);
    assert_eq!(first_line(first), first_line(second));
    assert_eq!(text.para_at(second + 1).first_line_indent, 0.0);
}

#[test]
fn ruler_indent_edit_uses_the_paragraphs_before_a_dialog_preview() {
    indent_edit_over_dialog_preview(true);
}

#[test]
fn position_field_uses_the_paragraphs_before_an_unmarked_dialog_preview() {
    indent_edit_over_dialog_preview(false);
}

/// The X field refuses a range that is in one frame on show and in two frames without the dialog's live preview, and says
/// so in the status bar.
#[test]
fn position_field_refuses_a_range_split_between_base_frames() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc", "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 2, "caret": 2}));
    let mut preview = crate::dialogs::preview::LivePreview::default();
    preview.run(&mut app, true, "Format", "text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap().unwrap();
    app.session.set_tool_option("select", &json!({"start": 2, "end": 8}));
    app.ui.tabs_panel.marker = Some(RulerItem::FirstLine);

    assert!(position_start(&mut app).is_none());
    assert_eq!(app.ui.status, vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME);
    assert!(!app.text_preview);
}

/// Delete Tab uses the paragraph at the caret after a size scrub reflows threaded text.
/// The other paragraph keeps its stops, and the size and stop edits undo separately.
#[test]
fn delete_tab_keeps_a_size_scrub_and_edits_the_paragraph_at_the_caret() {
    use super::super::character::{apply_text_event, format, text_editing};
    use craft::behavior::Mixed;

    let (mut app, a, b, caret) = threaded_tabs_at_caret();
    let before = app.session.active().unwrap().doc.clone();

    let id = GestureId::new(1);
    let size = |app: &mut VectorcraftApp, value: &f64| format(app, json!({"size": value}));
    apply_text_event(&mut app, &EditEvent::begin(id, Mixed::Same(12.0), "Size".into(), None), size);
    apply_text_event(&mut app, &EditEvent::update(id, 30.0), size);
    assert_eq!(text_editing(&app), Some((NodeId(a), caret, caret)));
    assert!(text_of(&app, a).plain_text().len() < caret - 1, "the caret now shows in the first paragraph");
    assert_eq!(stop_positions(&app), [36.0, 72.0]);
    let sized = app.session.active().unwrap().doc.clone();
    let other = paragraph_stops(&app, b).pop().unwrap();
    assert_eq!(other.iter().map(|s| s.0).collect::<Vec<_>>(), [90.0, 110.0]);

    tab_command(&mut app, DELETE_TAB);
    assert_eq!(stop_positions(&app), [72.0]);
    assert_eq!(paragraph_stops(&app, b).last(), Some(&other));
    apply_text_event(&mut app, &EditEvent::commit(id, Mixed::Same(12.0), 36.0), size);
    assert_eq!(text_of(&app, a).runs[0].style.size, 30.0);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, sized);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().doc, before);
}

/// Keeping a reflowing size preview during a ruler drag preserves the stop edit for the displayed paragraph.
#[test]
fn a_tab_stop_drag_survives_keeping_a_reflowing_size_preview() {
    use super::super::character::{apply_text_event, format, text_editing, text_editing_shown};
    use crate::tests::panel_harness::Panel;
    use craft::{behavior::Mixed, ui::contract::Role};

    let (mut app, _, _, _) = threaded_tabs_at_caret();
    let id = GestureId::new(1);
    let size = |app: &mut VectorcraftApp, value: &f64| format(app, json!({"size": value}));
    apply_text_event(&mut app, &EditEvent::begin(id, Mixed::Same(12.0), "Size".into(), None), size);
    apply_text_event(&mut app, &EditEvent::update(id, 30.0), size);
    let shown = text_editing_shown(&app);
    assert_ne!(text_editing(&app), shown);
    assert_eq!(stop_positions(&app), [36.0, 72.0]);

    let mut panel = Panel::new(app, show);
    panel.drag_hold_role("Left Tab at 36.0 pt", Role::SLIDER, egui::vec2(-40.0, 0.0));
    {
        let mut app = panel.app();
        assert!(app.ui.tabs_panel.drag.as_ref().unwrap().proposed.is_some());
        assert!(app.session.in_interaction());
        crate::edits::settle_open_preview(&mut app, id);
        assert!(!app.session.in_interaction());
        assert_eq!(text_editing(&app), shown);
    }
    panel.frame();
    assert!(panel.app().ui.tabs_panel.drag.is_some());
    panel.release();

    let stops = stop_positions(&panel.app());
    assert_eq!(stops.len(), 2);
    assert!(stops[0] < 36.0);
    assert_eq!(stops[1], 72.0);
}

/// A size scrub brings the caret's paragraph back into its frame, and Tabs shows its stops.
#[test]
fn tabs_show_the_caret_paragraph_that_a_size_scrub_brings_back() {
    use super::super::character::{apply_text_event, format, text_editing};
    use craft::behavior::{CancelReason, Mixed};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let first = "Wide text.\n";
    let text = format!("{first}Second.");
    let area = json!({"x": 10, "y": 10, "text": text, "size": 12, "font": "JetBrains Mono", "area": {"width": 110, "height": 50}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let caret = first.len() + 1;
    for (at, position) in [(0, 36), (caret, 90)] {
        app.run("text.tabs.set", json!({"id": a, "start": at, "end": at, "stops": [{"position": position}]})).unwrap();
    }
    app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": caret, "caret": caret}));
    assert_eq!(stop_positions(&app), [90.0]);

    // The larger first word pushes the rest of its paragraph out of the frame.
    let word_end = "Wide".len();
    app.run("text.setRangeStyle", json!({"id": a, "start": 0, "end": word_end, "size": 36})).unwrap();
    let frame_end = text_of(&app, a).plain_text().len();
    assert!((word_end..first.len()).contains(&frame_end));
    assert_eq!(stop_positions(&app), [36.0]);

    let id = GestureId::new(1);
    let size = |app: &mut VectorcraftApp, value: &f64| format(app, json!({"size": value}));
    apply_text_event(&mut app, &EditEvent::begin(id, Mixed::Same(36.0), "Size".into(), None), size);
    apply_text_event(&mut app, &EditEvent::update(id, 12.0), size);
    assert_eq!(text_editing(&app), Some((NodeId(a), frame_end, frame_end)));
    let shown = text_of(&app, a);
    assert!(shown.plain_text().len() > caret);
    assert_ne!(shown.paragraphs_in(frame_end, frame_end).start, shown.paragraphs_in(caret, caret).start);
    assert_eq!(stop_positions(&app), [90.0]);
    apply_text_event(&mut app, &EditEvent::cancel(id, CancelReason::Escape, None), size);
}

/// An X value typed with the Type tool's insertion point in the first paragraph and not yet
/// entered is dropped when the insertion point moves to the second paragraph, or the selection
/// grows over both, though both paragraphs hold the same stops.
#[test]
fn an_x_value_typed_before_the_type_tool_selection_changes_does_not_reach_other_paragraphs() {
    for (anchor, caret) in [(6, 6), (0, 9)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        let id = app.run("text.create", json!({"x": 10, "y": 20, "text": "a\t1.5\nb\t2.5", "area": {"width": 300, "height": 80}})).unwrap();
        let id = id["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("text.tabs.set", json!({"stops": [{"position": 40, "align": "decimal"}]})).unwrap();
        let before = paragraph_stops(&app, id);
        assert_eq!(before.len(), 2);
        assert_eq!(before[0], before[1], "both paragraphs hold the same stops");
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 0}));
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        draft(&mut panel, "X:", craft::ui::contract::Role::SPIN_BUTTON, "70");
        let mut previewed = before.clone();
        previewed[0][0].0 = 70.0;
        assert_eq!(paragraph_stops(&panel.app(), id), previewed, "only the original paragraph previews on input");
        panel.app().session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(
            paragraph_stops(&panel.app(), id),
            previewed,
            "X typed at the start of the text, entered with the Type tool's selection at {anchor}..{caret}"
        );
    }
}

/// An X value typed for the first-line marker and not yet entered is dropped when the ruler picks
/// the left indent's box. The first line keeps its previewed position; the left indent stays put.
#[test]
fn an_x_value_typed_before_another_indent_marker_is_picked_does_not_move_it() {
    let mut app = indent_app(0.0, 0.0);
    app.ui.tabs_panel.marker = Some(RulerItem::FirstLine);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    draft(&mut panel, "X:", craft::ui::contract::Role::SPIN_BUTTON, "20");
    assert_eq!(indent_values(&panel.app(), 0), (0.0, 20.0), "the first line previews on input");
    panel.app().ui.tabs_panel.marker = Some(RulerItem::LeftBox);
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(indent_values(&panel.app(), 0), (0.0, 20.0), "X typed for the first-line marker, entered after picking the left indent's box");
}

/// An X value typed and not yet entered is dropped when File › Revert restores the document, also
/// when the restored text is selected again and holds the same stops.
#[test]
fn an_x_value_typed_before_file_revert_does_not_reach_the_restored_text() {
    struct SavedFile(std::path::PathBuf);
    impl Drop for SavedFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    let (mut app, ids) = decimal_stops_app(1, &[40.0]);
    let id = ids[0];
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let path = SavedFile(std::env::temp_dir().join(format!("vc-ui-tabs-draft-revert-{}.vectorcraft", std::process::id())));
    app.run("file.saveAs", json!({"path": path.0})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 200, "width": 40, "height": 40})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let before = stops_of(&app, id);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    draft(&mut panel, "X:", craft::ui::contract::Role::SPIN_BUTTON, "70");
    let mut previewed = before.clone();
    previewed[0].0 = 70.0;
    assert_eq!(stops_of(&panel.app(), id), previewed, "X previews before Revert");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    assert_eq!(stops_of(&panel.app(), id), before, "Revert restores the previewed stop immediately");
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(stops_of(&panel.app(), id), before, "X typed before File › Revert, entered after selecting the restored text");
}

/// A Leader value typed with the Type tool's selection over all of a threaded frame's text and not
/// yet entered is dropped when Select All takes the whole story, though the frame's range stays
/// the same: Enter would set the stops of every frame of the story.
#[test]
fn a_field_value_typed_before_select_all_takes_the_story_does_not_reach_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    let story = (1..=8).map(|i| format!("{i}\t1.5")).collect::<Vec<_>>().join("\n");
    let a = app.run("text.create", json!({"x": 10, "y": 20, "text": story, "area": {"width": 300, "height": 50}})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("text.tabs.set", json!({"stops": [{"position": 40, "align": "decimal"}]})).unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [10, 300, 300, 200]})).unwrap()["id"].as_u64().unwrap();
    assert!(!text_of(&app, a).plain_text().is_empty() && !text_of(&app, b).plain_text().is_empty(), "the story runs through both frames");
    let before = (paragraph_stops(&app, a), paragraph_stops(&app, b));
    let len = text_of(&app, a).plain_text().len();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": len}));
    let range = super::super::character::text_editing(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    draft(&mut panel, "Leader:", craft::ui::contract::Role::TEXT_INPUT, "-");
    panel.app().run("select.all", json!({})).unwrap();
    assert_eq!(super::super::character::text_editing(&panel.app()), range, "Select All leaves the frame's range as it was");
    assert!(super::super::character::text_story(&panel.app()).is_some(), "Select All takes the story");
    panel.frame();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    let after_a = paragraph_stops(&panel.app(), a);
    let after_b = paragraph_stops(&panel.app(), b);
    assert_eq!((after_a, after_b), before, "Leader typed for frame {a}'s text, entered after Select All took the story");
}

/// Each alignment button's symbol is painted with characters the interface fonts have a glyph for, so
/// no button shows a missing-glyph box in place of its symbol.
#[test]
fn the_alignment_buttons_paint_characters_the_interface_fonts_draw() {
    use craft::ui::fonts::{FontRef, Sample, missing_glyphs};
    let panel = crate::tests::panel_harness::Panel::new(guide_app(&[40.0]), show);
    let stack = crate::ui_fonts::stack_without_craft_fonts();
    for (align, glyph) in ALIGNS {
        assert_eq!(panel.painted(glyph).len(), 1, "the {align:?} button paints {glyph:?}");
        let missing = missing_glyphs(&stack, &FontRef::proportional(), [Sample::new("en", "Tabs", glyph)], false);
        assert!(missing.is_empty(), "the {align:?} button: {missing:?}");
    }
}
