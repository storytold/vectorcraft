//! The text a script selects: `TextRange.select` and `deSelect`, `textSelection`, and `selection`
//! while text is selected.

use serde_json::{Value, json};

use crate::*;

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.active().unwrap().selection.objects.clone()
}

/// A 400 × 300 pt document with nothing selected and point type holding `text`.
fn doc_with(text: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = s.execute("text.create", &json!({"x": 20, "y": 100, "text": text, "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.none", &json!({})).unwrap();
    (s, NodeId(id))
}

/// Two threaded area frames, the first one line high, with the text of each. The one paragraph of
/// their story starts in the first and goes on in the second.
fn threaded() -> (Session, (NodeId, String), (NodeId, String)) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let mut area = |x: f64, width: f64, height: f64, text: &str| {
        let params = json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": width, "height": height}});
        NodeId(s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap())
    };
    let a = area(10.0, 90.0, 18.0, "alpha beta gamma delta epsilon zeta eta theta");
    let b = area(150.0, 200.0, 200.0, "");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let text = |id: NodeId| match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    let (first, second) = (text(a), text(b));
    assert!(!first.is_empty() && second.contains(' '), "the story flows through both frames: {first:?} {second:?}");
    (s, (a, first), (b, second))
}

/// The bytes the current tool has selected, and the frame they are in.
fn in_tool(s: &Session) -> (Value, Value, Value) {
    let o = s.tool_options();
    (o["editing"].clone(), o["start"].clone(), o["end"].clone())
}

/// The variables most of the scripts here use: the active document and its topmost text frame.
const FRAME: &str = "var d = app.activeDocument, t = d.textFrames[0];";

#[test]
fn select_makes_the_range_the_selected_text() {
    let (mut s, id) = doc_with("one two three");
    let before = undo_steps(&s);
    let r = run(
        &mut s,
        &format!(
            "{FRAME} var w = t.words[1]; vc.log([t.textSelection.length, d.selection.length]);\
             vc.log(w.select() === undefined);\
             var x = d.selection; vc.log([x.typename, x.contents, x.start, app.selection.contents]);\
             vc.log([t.textSelection.length, t.textSelection[0].contents, t.textRange.textSelection[0].contents]);\
             vc.log([t.words[2].textSelection.length, t.characters[4].textSelection[0].contents, t.story.textSelection[0].contents]);\
             w.length = 1; vc.log([w.contents, d.selection.contents, t.selected]);"
        ),
    )
    .unwrap();
    assert_eq!(r["log"], json!([[0, 0], true, ["TextRange", "two", 4, "two"], [1, "two", "two"], [0, "t", "two"], ["t", "two", true]]));
    // The document is as it was, and the Type tool has the text selected.
    assert_eq!(r["changed"], json!([]));
    assert_eq!(undo_steps(&s), before);
    assert_eq!(selected(&s), vec![id]);
    assert_eq!(s.tool_id(), "type");
    assert_eq!(in_tool(&s), (json!(id.0), json!(4), json!(7)));
}

#[test]
fn a_failed_run_selects_no_text() {
    let (mut s, _) = doc_with("one two three");
    let e = failure(&mut s, &format!("{FRAME} t.words[1].select(); throw new Error('stop');"));
    assert!(e.contains("stop"), "{e}");
    assert_eq!(s.tool_id(), "selection");
    assert_eq!(selected(&s), Vec::<NodeId>::new());
}

/// Undo inside the run that takes the type away takes the text selection too, and Redo does not
/// bring it back.
#[test]
fn an_undo_that_removes_the_type_ends_the_text_selection() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let out = log(
        &mut s,
        "var d = app.activeDocument, t = d.textFrames.add(); t.contents = 'new type'; t.words[0].select();\
         vc.log(d.selection.contents);\
         for (var i = 0; i < 8; i++) app.undo(); vc.log([d.textFrames.length, d.selection.length]);\
         for (var j = 0; j < 8; j++) app.redo(); vc.log([d.textFrames[0].contents, d.textFrames[0].textSelection.length]);",
    );
    assert_eq!(out, [json!("new"), json!([0, 0]), json!(["new type", 0])]);
    assert_eq!(s.tool_id(), "selection");
}

#[test]
fn the_selected_text_follows_the_scripts_edits_and_ends_when_its_range_is_stale() {
    let (mut s, id) = doc_with("one two three");
    let out = log(&mut s, &format!("{FRAME} t.words[1].select(); t.words[0].contents = 'first'; vc.log([d.selection.contents, d.selection.start]);"));
    assert_eq!(out, [json!(["two", 6])]);
    assert_eq!(in_tool(&s), (json!(id.0), json!(6), json!(9)));
    // An edit by `vc.run` and an undo make the ranges before them stale.
    let insert = format!("vc.run('text.editRange', {{id: {}, start: 0, end: 0, insert: 'x'}});", id.0);
    for (last, change) in [("third", insert.as_str()), ("last", "app.undo();")] {
        s.select_tool("selection", ViewInfo::default()).unwrap();
        let out = log(
            &mut s,
            &format!(
                "{FRAME} t.words[2].contents = '{last}'; t.words[1].select(); vc.log(d.selection.contents);\
                 {change} vc.log(t.textSelection.length);"
            ),
        );
        assert_eq!(out, [json!("two"), json!(0)], "{change}");
        assert_eq!(s.tool_id(), "selection", "{change}");
    }
}

#[test]
fn select_with_add_to_document_joins_touching_text_and_refuses_the_rest() {
    let (mut s, id) = doc_with("one two three");
    let other = s.execute("text.create", &json!({"x": 20, "y": 200, "text": "four", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.none", &json!({})).unwrap();
    // The type made last is `textFrames[0]`.
    let out = log(
        &mut s,
        "var d = app.activeDocument, t = d.textFrames[1], o = d.textFrames[0];\
         function add(r, v) { try { r.select(v); } catch (e) { vc.log(e.message); } vc.log(d.selection.contents); }\
         t.words[0].select(); add(t.characters[3], true); add(t.words[1], true); add(t.words[0], true);\
         add(t.words[2], true); add(o.textRange, true); add(t.words[2], 1); add(t.words[2], false);",
    );
    let apart = json!("addToDocument: the range does not touch the selected text, and only one range of text can be selected");
    assert_eq!(
        out,
        [
            json!("one "),
            json!("one two"),
            json!("one two"),
            apart.clone(),
            json!("one two"),
            apart,
            json!("one two"),
            json!("addToDocument must be true or false"),
            json!("one two"),
            json!("three")
        ]
    );
    assert_eq!(selected(&s), vec![id]);
    // With no text selected, the other selected objects stay selected.
    let out = log(
        &mut s,
        "var d = app.activeDocument; d.selection = d.textFrames[0]; d.textFrames[1].words[0].select(true);\
         vc.log([d.selection.contents, d.textFrames[0].selected, d.textFrames[1].selected]);",
    );
    assert_eq!(out, [json!(["one", true, true])]);
    assert_eq!(selected(&s), vec![NodeId(other), id]);
    assert_eq!(in_tool(&s), (json!(id.0), json!(0), json!(3)));
    // An insertion point has no selected characters, so its text frame stays selected too.
    let out = log(
        &mut s,
        "var d = app.activeDocument, r = d.textFrames[0].characters[1]; r.length = 0; r.select(); d.textFrames[1].words[0].select(true);\
         vc.log([d.selection.contents, d.textFrames[0].selected, d.textFrames[1].selected]);",
    );
    assert_eq!(out, [json!(["one", true, true])]);
    assert_eq!(selected(&s), vec![NodeId(other), id]);
    // `undefined` is false, as leaving the argument out is.
    let out = log(
        &mut s,
        "var d = app.activeDocument, t = d.textFrames[1]; t.words[0].select(); t.words[1].select(undefined); vc.log(d.selection.contents);",
    );
    assert_eq!(out, [json!("two")]);
}

#[test]
fn deselect_takes_characters_off_the_ends_of_the_selected_text() {
    let (mut s, id) = doc_with("one two three");
    let out = log(
        &mut s,
        &format!(
            "{FRAME} function off(r) {{ try {{ r.deSelect(); }} catch (e) {{ vc.log(e.message); }}\
             var x = t.textSelection; vc.log(x.length ? x[0].contents : null); }}\
             off(t.textRange); t.textRange.select(); off(t.words[2]); off(t.words[2]); off(t.characters[0]); off(t.words[1]);\
             off(t.textRange); vc.log([d.selection.length, d.selection[0].typename]);"
        ),
    );
    assert_eq!(
        out,
        [
            Value::Null,
            json!("one two "),
            json!("one two "),
            json!("ne two "),
            json!("deSelect: the range is in the middle of the selected text, and only one range of text can be selected"),
            json!("ne two "),
            Value::Null,
            json!([1, "TextFrame"])
        ]
    );
    assert_eq!(selected(&s), vec![id]);
    assert_eq!(s.tool_id(), "selection");
}

#[test]
fn an_empty_range_is_an_insertion_point() {
    let (mut s, id) = doc_with("one two three");
    let source = format!("{FRAME} var r = t.characters[1]; r.length = 0; r.select();");
    let out = log(
        &mut s,
        &format!(
            "{source} vc.log([d.selection.typename, d.selection.length, d.selection.start, t.textSelection.length, t.words[1].textSelection.length]);"
        ),
    );
    assert_eq!(out, [json!(["TextRange", 0, 1, 1, 0])]);
    assert_eq!(in_tool(&s), (json!(id.0), json!(1), json!(1)));
    // It has no characters to keep, and `deSelect` of text it is in ends it.
    let out = log(
        &mut s,
        &format!(
            "{source} t.words[2].select(true); vc.log(d.selection.contents); r.select(); t.words[0].deSelect(); vc.log(t.textSelection.length);"
        ),
    );
    assert_eq!(out, [json!("three"), json!(0)]);
}

#[test]
fn a_whole_story_or_text_in_one_of_its_frames_is_selected() {
    let (mut s, (a, first), (b, second)) = threaded();
    let story = "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1];";
    let out = log(
        &mut s,
        &format!(
            "{story} st.textRange.select();\
             vc.log([st.textSelection[0].contents, a.textSelection[0].contents, b.textSelection[0].contents, d.selection.contents]);\
             vc.log([st.words[1].textSelection[0].contents, a.selected, b.selected]);"
        ),
    );
    let all = first.clone() + &second;
    assert_eq!(out, [json!([all, first, second, all]), json!(["beta", true, false])]);
    assert_eq!(in_tool(&s), (json!(a.0), json!(0), json!(first.len())));
    assert_eq!(s.tool_options()["story"], json!([a.0, b.0]));
    // The rest of a story is in one frame, or cannot be selected.
    let out = log(
        &mut s,
        &format!(
            "{story} st.textRange.select(); var m = ''; try {{ b.words[0].deSelect(); }} catch (e) {{ m = e.message; }}\
             vc.log([m, d.selection.contents]); a.textRange.deSelect(); vc.log([d.selection.contents, a.textSelection.length, a.selected, b.selected]);\
             a.textRange.select(); m = ''; try {{ b.words[0].select(true); }} catch (e) {{ m = e.message; }} vc.log([m, d.selection.contents]);\
             b.textRange.select(true); vc.log(d.selection.contents); b.textRange.select();"
        ),
    );
    let several = "a text selection is in one text frame or is the whole story: this range is part of the text of several frames";
    let middle = "deSelect: the range is in the middle of the selected text, and only one range of text can be selected";
    assert_eq!(out, [json!([middle, all]), json!([second, 0, false, true]), json!([several, first]), json!(all)]);
    assert_eq!(selected(&s), vec![b]);
    assert_eq!(in_tool(&s), (json!(b.0), json!(0), json!(second.len())));
    assert_eq!(s.tool_options()["story"], Value::Null);
}

#[test]
fn text_of_a_hidden_or_locked_frame_is_not_selected() {
    for hide in ["t.locked = true;", "t.hidden = true;"] {
        for add in ["", "true"] {
            let (mut s, id) = doc_with("one two");
            let out = log(
                &mut s,
                &format!(
                    "{FRAME} {hide} try {{ t.words[0].select({add}); }} catch (e) {{ vc.log(e.message); }}\
                     vc.log([d.selection.length, t.textSelection.length]);"
                ),
            );
            assert_eq!(out, [json!(format!("Cannot select TextFrame {}", id.0)), json!([0, 0])], "{hide} {add}");
            assert_eq!(s.tool_id(), "selection");
        }
    }
}

#[test]
fn assigning_the_selection_selects_text_or_ends_the_text_selection() {
    let (mut s, _) = doc_with("one two three");
    let out = log(
        &mut s,
        &format!(
            "{FRAME} d.selection = t.words[0]; vc.log(t.textSelection[0].contents);\
             app.selection = d.selection; vc.log(t.textSelection[0].contents);\
             d.selection = t; vc.log([d.selection.length, d.selection[0].typename, t.textSelection.length]);\
             t.words[1].select(); t.selected = false; t.selected = true; vc.log([d.selection[0].typename, t.textSelection.length]);\
             t.words[1].select(); vc.run('select.none', {{}}); vc.log([d.selection.length, t.textSelection.length]);\
             t.words[1].select(); app.executeMenuCommand('deselectall'); vc.log(d.selection.length);\
             t.words[1].select(); d.selection = null; vc.log(d.selection.length);"
        ),
    );
    assert_eq!(out, [json!("one"), json!("one"), json!([1, "TextFrame", 0]), json!(["TextFrame", 0]), json!([0, 0]), json!(0), json!(0)]);
    assert_eq!(s.tool_id(), "selection");
    // Text of another document is refused.
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let e = failure(&mut s, "app.activeDocument.selection = app.documents[1].textFrames[0].textRange;");
    assert!(e.contains("Cannot select text of another document"), "{e}");
}

#[test]
fn the_tool_chosen_with_select_tool_keeps_or_ends_the_text_selection() {
    let (mut s, id) = doc_with("one two three");
    let out = log(&mut s, &format!("{FRAME} t.words[1].select(); app.selectTool('pen'); vc.log(t.textSelection.length);"));
    assert_eq!(out, [json!(0)]);
    assert_eq!(s.tool_id(), "pen");
    log(&mut s, &format!("{FRAME} app.selectTool('rectangle'); t.words[1].select();"));
    assert_eq!(s.tool_id(), "type");
    assert_eq!(in_tool(&s), (json!(id.0), json!(4), json!(7)));
    let out = log(&mut s, &format!("{FRAME} t.words[2].select(); app.selectTool('verticalType'); vc.log(t.textSelection.length);"));
    assert_eq!(out, [json!(1)]);
    assert_eq!(s.tool_id(), "verticalType");
    assert_eq!(in_tool(&s), (json!(id.0), json!(8), json!(13)));
    // A type tool that is current already stays.
    log(&mut s, &format!("{FRAME} t.words[0].select();"));
    assert_eq!(s.tool_id(), "verticalType");
    assert_eq!(in_tool(&s), (json!(id.0), json!(0), json!(3)));
}

/// The text frame is the only object selected already, so these leave the selected objects as they
/// are.
#[test]
fn selecting_the_text_frame_as_an_object_ends_the_text_selection() {
    let (mut s, id) = doc_with("one two three");
    let set = format!("vc.run('select.set', {{ids: [{}]}});", id.0);
    let batch = |steps: &str| format!("vc.run('command.batch', {{commands: [{steps}]}});");
    let step = format!("{{command: 'select.set', params: {{ids: [{}]}}}}", id.0);
    let in_batch = batch(&step);
    // An action played on each data set runs its steps as a batch of its own.
    s.execute("dataset.new", &json!({"name": "Row"})).unwrap();
    let action = |steps: &str| format!("vc.run('action.batch', {{source: 'datasets', commands: [{steps}]}});");
    let in_action = action(&step);
    let find = "vc.run('document.find', {text: 'two', select: true});";
    let find_in_batch = batch("{command: 'document.find', params: {text: 'two', select: true}}");
    // The second step selects the frame again.
    let hide_and_show = batch("{command: 'object.hide', params: {}}, {command: 'object.showAll', params: {}}");
    let art = format!("vc.run('layer.selectAll', {{id: {}}});", id.0);
    let target = format!("vc.run('layer.target', {{id: {}}});", id.0);
    for select in [
        "t.selected = true;",
        "d.selection = t;",
        "d.selection = [t];",
        "app.executeMenuCommand('selectall');",
        set.as_str(),
        in_batch.as_str(),
        in_action.as_str(),
        find,
        find_in_batch.as_str(),
        hide_and_show.as_str(),
        art.as_str(),
        target.as_str(),
        "vc.run('edit.findNext', {find: 'three'});",
        "vc.run('addon.select.byArtboards', {artboards: [0]});",
    ] {
        s.select_tool("selection", ViewInfo::default()).unwrap();
        let out = log(&mut s, &format!("{FRAME} t.words[1].select(); {select} vc.log([d.selection.length, t.textSelection.length]); app.copy();"));
        assert_eq!(out, [json!([1, 0])], "{select}");
        assert_eq!(s.tool_id(), "selection", "{select}");
    }
    // A command that selects nothing keeps the text selected, on its own and in a batch, and so do a
    // batch that fails after it selected the frame and a canceled preview that selected it.
    let failing = batch(&format!("{step}, {{command: 'select.set', params: {{ids: [999999]}}}}"));
    let failed = format!("try {{ {failing} }} catch (e) {{ vc.log('failed'); }}");
    let list = "{command: 'select.savedList', params: {}}";
    let preview = format!("{{command: 'command.batch', params: {{commands: [{step}]}}}}");
    let canceled = format!("vc.run('command.batch', {{discard: true, preview: {preview}, commands: [{list}]}});");
    let front = format!("vc.run('object.arrange.bringToFront', {{ids: [{}]}});", id.0);
    for (keep, logged) in [
        (front.as_str(), vec![json!("two")]),
        ("vc.run('select.savedList', {});", vec![json!("two")]),
        ("vc.run('document.find', {text: 'two'});", vec![json!("two")]),
        ("vc.run('edit.findNext', {find: 'four'});", vec![json!("two")]),
        (batch(list).as_str(), vec![json!("two")]),
        (action(list).as_str(), vec![json!("two")]),
        (canceled.as_str(), vec![json!("two")]),
        (failed.as_str(), vec![json!("failed"), json!("two")]),
    ] {
        s.select_tool("selection", ViewInfo::default()).unwrap();
        let out = log(&mut s, &format!("{FRAME} t.words[1].select(); {keep}vc.log(d.selection.contents);"));
        assert_eq!(out, logged, "{keep}");
    }
    // The text frame is all that a clipping path clips.
    s.select_tool("selection", ViewInfo::default()).unwrap();
    let path = s.execute("shape.rectangle", &json!({"x": 10, "y": 80, "width": 100, "height": 40})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id.0, path]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let edit = "vc.run('object.clippingMask.editContents', {});";
    let out = log(&mut s, &format!("{FRAME} t.words[1].select(); {edit} vc.log([d.selection.length, t.selected, t.textSelection.length]);"));
    assert_eq!(out, [json!([1, true, 0])]);
}

/// Copy and Cut take objects, so they do not run in place of a copy of the selected characters.
#[test]
fn copy_and_cut_throw_while_text_is_selected() {
    let (mut s, id) = doc_with("one two three");
    for call in ["app.copy();", "app.cut();"] {
        let e = failure(&mut s, &format!("{FRAME} t.words[1].select(); {call}"));
        assert!(e.contains("copying selected text is not available yet"), "{call} {e}");
        assert!(s.clipboard.is_empty(), "{call}");
    }
    log(&mut s, &format!("{FRAME} t.words[1].select(); d.selection = t; app.copy();"));
    assert!(!s.clipboard.is_empty());
    assert_eq!(selected(&s), vec![id]);
}

#[test]
fn text_selected_in_a_document_in_the_back_is_not_given_to_the_tool() {
    let (mut s, id) = doc_with("one two three");
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let out = log(&mut s, "var d = app.documents[1]; d.textFrames[0].words[1].select(); vc.log([app.selection.length, d.selection.contents]);");
    assert_eq!(out, [json!([0, "two"])]);
    assert_eq!(s.documents()[0].selection.objects, vec![id]);
    assert_eq!(s.tool_id(), "selection");
    // It is when the script makes the document active.
    log(&mut s, "var d = app.documents[1]; d.textFrames[0].words[1].select(); app.activeDocument = d;");
    assert_eq!(s.tool_id(), "type");
    assert_eq!(in_tool(&s), (json!(id.0), json!(4), json!(7)));
}

/// Selecting text and reading the text selection of a long frame count the frame's text toward the
/// data a run passes, and the same calls on a short one do not reach the limit.
#[test]
fn text_selections_count_the_text_they_read_toward_the_runs_data_limit() {
    for call in ["a.select();", "a.textSelection;", "b.deSelect();", "d.selection;"] {
        let source = format!("{FRAME} var a = t.words[0], b = t.words[1]; a.select(); for (var i = 0; i < 50; i++) {{ {call} }}");
        let ends = |text: &str| {
            let (mut s, _) = doc_with(text);
            crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 17)));
            let r = run(&mut s, &source);
            crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
            r.err().map(|e| e.to_string())
        };
        assert_eq!(ends("ab cd"), None, "{call}");
        let e = ends(&"ab ".repeat(1400)).unwrap_or_default();
        assert!(e.contains("more data"), "{call} {e}");
    }
}
