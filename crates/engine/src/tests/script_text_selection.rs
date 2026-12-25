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

/// Two threaded area frames, the first one line high, with the story `text`, and the text of each.
fn threaded_with(text: &str) -> (Session, (NodeId, String), (NodeId, String)) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let mut area = |x: f64, width: f64, height: f64, text: &str| {
        let params = json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": width, "height": height}});
        NodeId(s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap())
    };
    let a = area(10.0, 90.0, 18.0, text);
    let b = area(150.0, 200.0, 200.0, "");
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let text = |id: NodeId| match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    let (first, second) = (text(a), text(b));
    assert!(!first.is_empty() && !second.is_empty(), "the story flows through both frames: {first:?} {second:?}");
    (s, (a, first), (b, second))
}

/// [`threaded_with`] a story of one paragraph, which starts in the first frame and goes on in the
/// second.
fn threaded() -> (Session, (NodeId, String), (NodeId, String)) {
    let frames = threaded_with("alpha beta gamma delta epsilon zeta eta theta");
    assert!(frames.2.1.contains(' '), "the second frame holds several words: {:?}", frames.2.1);
    frames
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

/// Text put in before the selected word takes the word into the second frame, which is then the
/// selected object, so commands on the selection and the Type tool act on the frame the word is in.
#[test]
fn selected_text_that_flows_into_another_frame_selects_that_frame() {
    let story = "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1];";
    let push = "st.words[0].contents = 'alpha alpha alpha alpha';";
    let (mut s, _, (b, _)) = threaded();
    let out = log(
        &mut s,
        &format!("{story} st.words[1].select(); vc.log([a.selected, b.selected]); {push} vc.log([a.selected, b.selected, d.selection.contents]);"),
    );
    assert_eq!(out, [json!([true, false]), json!([false, true, "beta"])]);
    assert_eq!(selected(&s), vec![b]);
    let text = match &s.active().unwrap().doc.node(b).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    let at = text.find("beta").unwrap();
    assert_eq!(in_tool(&s), (json!(b.0), json!(at), json!(at + 4)));
    // It is selected before a command acts on the selection, and at the end of a run that reads
    // nothing after the edit.
    let (mut s, ..) = threaded();
    let out = log(&mut s, &format!("{story} st.words[1].select(); {push} vc.run('object.hide', {{}}); vc.log([a.hidden, b.hidden]);"));
    assert_eq!(out, [json!([false, true])]);
    let (mut s, _, (b, _)) = threaded();
    log(&mut s, &format!("{story} st.words[1].select(); {push}"));
    assert_eq!(selected(&s), vec![b]);
    assert_eq!(in_tool(&s).0, json!(b.0));
    // A frame that was selected as an object before `select(true)` stays selected.
    let (mut s, ..) = threaded();
    let out = log(&mut s, &format!("{story} d.selection = a; st.words[1].select(true); {push} vc.log([a.selected, b.selected]);"));
    assert_eq!(out, [json!([true, true])]);
    // A larger size moves the word too, and Undo and Redo take the selection back and forth with it.
    let (mut s, ..) = threaded();
    let read = "vc.log([a.selected, b.selected, d.selection.contents]);";
    let out = log(&mut s, &format!("{story} st.words[1].select(); a.words[0].size = 40; {read} app.undo(); {read} app.redo(); {read}"));
    assert_eq!(out, [json!([false, true, "beta"]), json!([true, false, "beta"]), json!([false, true, "beta"])]);
    // So do Undo and Redo as steps of a batch.
    for (steps, back) in [("{command: 'edit.undo'}", true), ("{command: 'edit.undo'}, {command: 'edit.redo'}", false)] {
        let (mut s, ..) = threaded();
        let batch = format!("vc.run('command.batch', {{commands: [{steps}]}});");
        let out = log(&mut s, &format!("{story} st.words[1].select(); a.words[0].size = 40; {read} {batch} {read}"));
        assert_eq!(out, [json!([false, true, "beta"]), json!([back, !back, "beta"])], "{steps}");
    }
    // The layer the script chose stays the current one.
    let (mut s, ..) = threaded();
    let layer = "var n = d.layers.add(); n.name = 'New'; st.words[1].select(); d.activeLayer = n;";
    let out = log(&mut s, &format!("{story} {layer} {push} vc.log([a.selected, b.selected, d.activeLayer.name]);"));
    assert_eq!(out, [json!([false, true, "New"])]);
    // Neither the text nor the frame it was in is selected any more when the frame it flows into
    // cannot be selected, so Cut leaves the first frame alone.
    let (mut s, (a, _), _) = threaded();
    let read = "vc.log([a.selected, b.selected, st.textSelection.length]);";
    let out = log(&mut s, &format!("{story} b.locked = true; st.words[1].select(); {push} {read} app.cut();"));
    assert_eq!(out, [json!([false, false, 0])]);
    assert!(s.active().unwrap().doc.node(a).is_some());
    assert_eq!(selected(&s), vec![]);
    assert_eq!(s.tool_id(), "selection");
    // So it is with a frame that was selected as an object before `select(true)`, and the other
    // objects stay selected.
    let (mut s, (a, _), _) = threaded();
    let out = log(&mut s, &format!("{story} b.locked = true; d.selection = a; st.words[1].select(true); {push} {read} app.cut();"));
    assert_eq!(out, [json!([false, false, 0])]);
    assert!(s.active().unwrap().doc.node(a).is_some());
    assert_eq!(selected(&s), vec![]);
    let (mut s, ..) = threaded();
    let both = "var p = d.pathItems.rectangle(50, 50, 10, 10); d.selection = [a, p]; st.words[1].select(true);";
    let out = log(&mut s, &format!("{story} b.locked = true; {both} {push} {read} vc.log(p.selected);"));
    assert_eq!(out, [json!([false, false, 0]), json!(true)]);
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

/// Selecting an anchor point ends the text selection, also when the point is selected already and
/// no command runs. Taking an unselected point off the selection keeps the text selected.
#[test]
fn selecting_a_selected_anchor_point_ends_the_text_selection() {
    let (mut s, id) = doc_with("one two three");
    let path = s.execute("shape.rectangle", &json!({"x": 10, "y": 80, "width": 100, "height": 40})).unwrap()["id"].clone();
    for (anchor, value, texts) in [(0, "ANCHORPOINT", 0), (1, "ANCHORPOINT", 0), (1, "NOSELECTION", 1)] {
        s.select_tool("selection", ViewInfo::default()).unwrap();
        s.execute("select.anchorsMany", &json!({"items": [{"id": path, "anchors": [[0, anchor]]}], "mode": "set"})).unwrap();
        let source = format!(
            "{FRAME} var p = d.pathItems[0].pathPoints[0]; t.words[0].select(true);\
             vc.log([p.selected == PathPointSelection.ANCHORPOINT, t.textSelection.length]);\
             p.selected = PathPointSelection.{value}; vc.log(t.textSelection.length);"
        );
        assert_eq!(log(&mut s, &source), [json!([anchor == 0, 1]), json!(texts)], "{anchor} {value}");
        let edited = if texts == 1 { json!(id.0) } else { Value::Null };
        assert_eq!(s.tool_options()["editing"], edited, "{anchor} {value}");
    }
}

/// The text the clipboard holds.
fn on_clipboard(s: &Session) -> Option<String> {
    s.clipboard.text()
}

/// Point type "Big small" at 12 pt, with "Big" at 40 pt.
fn big_and_small() -> (Session, NodeId) {
    let (mut s, id) = doc_with("Big small");
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": 3, "size": 40})).unwrap();
    (s, id)
}

#[test]
fn copied_characters_keep_their_attributes_where_they_are_pasted() {
    let (mut s, id) = big_and_small();
    let before = undo_steps(&s);
    let r = run(
        &mut s,
        &format!(
            "{FRAME} t.words[0].select(); app.copy(); vc.log([d.selection.contents, t.contents]);\
             t.words[1].select(); app.paste();\
             vc.log([t.contents, d.selection.length, d.selection.start, t.characters[3].size, t.characters[4].size, t.characters[6].size]);\
             var w = t.words[0], r = t.characters[0]; r.length = 0; r.select(); app.paste();\
             vc.log([t.contents, d.selection.start, w.contents, w.start]);"
        ),
    )
    .unwrap();
    // The word that starts at the insertion point does not take the pasted text in.
    assert_eq!(r["log"], json!([["Big", "Big small"], ["Big Big", 0, 7, 12, 40, 40], ["BigBig Big", 3, "Big", 3]]));
    assert_eq!(r["copied"], json!(true));
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(on_clipboard(&s).as_deref(), Some("Big"));
    // The insertion point after the pasted text is selected in the Type tool.
    assert_eq!(in_tool(&s), (json!(id.0), json!(3), json!(3)));
}

#[test]
fn cut_takes_the_characters_out_and_leaves_an_insertion_point() {
    let (mut s, id) = doc_with("one two three");
    let before = undo_steps(&s);
    let r = run(
        &mut s,
        &format!(
            "{FRAME} var last = t.words[2]; t.words[1].select(); app.cut();\
             vc.log([t.contents, d.selection.length, d.selection.start, last.contents, last.start]);"
        ),
    )
    .unwrap();
    assert_eq!(r["log"], json!([["one  three", 0, 4, "three", 5]]));
    assert_eq!(r["copied"], json!(true));
    assert_eq!(undo_steps(&s), before + 1);
    assert_eq!(on_clipboard(&s).as_deref(), Some("two"));
    assert_eq!(in_tool(&s), (json!(id.0), json!(4), json!(4)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(log(&mut s, &format!("{FRAME} vc.log(t.contents);")), [json!("one two three")]);
}

#[test]
fn copy_and_cut_at_an_insertion_point_keep_the_clipboard() {
    let (mut s, _) = doc_with("one two three");
    log(&mut s, &format!("{FRAME} t.words[0].select(); app.copy();"));
    let before = undo_steps(&s);
    let r = run(
        &mut s,
        &format!("{FRAME} var r = t.characters[5]; r.length = 0; r.select(); app.copy(); app.cut(); vc.log([t.contents, d.selection.start]);"),
    )
    .unwrap();
    assert_eq!(r["log"], json!([["one two three", 5]]));
    assert_eq!(r.get("copied"), None);
    assert_eq!(undo_steps(&s), before);
    assert_eq!(on_clipboard(&s).as_deref(), Some("one"));
}

/// The pasted characters are the ones they replace, so the document is not edited.
#[test]
fn pasting_the_same_characters_edits_nothing() {
    let (mut s, id) = big_and_small();
    let before = undo_steps(&s);
    let r = run(&mut s, &format!("{FRAME} t.words[0].select(); app.copy(); app.paste(); vc.log([t.contents, d.selection.length]);")).unwrap();
    assert_eq!(r["log"], json!([["Big small", 0]]));
    assert_eq!(r["changed"], json!([]));
    assert_eq!(undo_steps(&s), before);
    assert_eq!(in_tool(&s), (json!(id.0), json!(3), json!(3)));
    // A whole story over itself too.
    let (mut s, (_, first), (_, second)) = threaded();
    let before = undo_steps(&s);
    let source = "var st = app.activeDocument.stories[0]; st.textRange.select(); app.copy(); app.paste();\
                  vc.log([st.textRange.contents, app.selection.length, app.selection.start]);";
    let r = run(&mut s, source).unwrap();
    let all = first + &second;
    assert_eq!(r["log"], json!([[all, 0, all.len()]]));
    assert_eq!(r["changed"], json!([]));
    assert_eq!(undo_steps(&s), before);
}

/// Pasted text that flows into a locked frame leaves the insertion point in the frame it was put
/// into, so the next call acts on text and not on the text frame.
#[test]
fn the_insertion_point_stays_out_of_a_locked_frame() {
    let (mut s, (a, first), (_, second)) = threaded();
    let out = log(
        &mut s,
        "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1]; b.locked = true;\
         a.textRange.select(); app.copy(); app.paste(); app.paste();\
         vc.log([st.textRange.contents, d.selection.length, d.selection.start == a.characters.length, a.selected, b.selected]);\
         app.cut(); vc.log(d.textFrames.length);",
    );
    let twice = first.clone() + &first + &second;
    assert_eq!(out, [json!([twice, 0, true, true, false]), json!(2)]);
    assert_eq!(selected(&s), vec![a]);
    // The first word of the second frame starts where the locked first one ends.
    let (mut s, (_, first), (b, second)) = threaded();
    let word = first.split_whitespace().count();
    let start = second.len() - second.trim_start().len();
    let out = log(
        &mut s,
        &format!(
            "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1]; a.locked = true;\
             st.words[{word}].select(); app.cut(); vc.log([d.selection.length, d.selection.start, a.selected, b.selected]);"
        ),
    );
    assert_eq!(out, [json!([0, start, false, true])]);
    assert_eq!(selected(&s), vec![b]);
}

#[test]
fn a_whole_story_is_cut_and_pasted() {
    let (mut s, (_, first), (b, second)) = threaded();
    let story = "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1];";
    let out = log(
        &mut s,
        &format!(
            "{story} st.textRange.select(); app.cut(); vc.log([a.contents, b.contents, d.selection.length, a.selected, b.selected]);\
             app.paste(); vc.log([st.textRange.contents, d.selection.length, d.selection.start, a.selected, b.selected]);"
        ),
    );
    let all = first.clone() + &second;
    assert_eq!(out, [json!(["", "", 0, true, false]), json!([all, 0, all.len(), false, true])]);
    assert_eq!(on_clipboard(&s), Some(all));
    assert_eq!(selected(&s), vec![b]);
    assert_eq!(in_tool(&s), (json!(b.0), json!(second.len()), json!(second.len())));
    assert_eq!(s.tool_options()["story"], Value::Null);
    // Text pasted at the end of the first frame flows into the second one, with the insertion point
    // after it.
    let out = log(
        &mut s,
        &format!(
            "{story} a.textRange.select(); app.copy(); app.paste(); vc.log([d.selection.start, a.selected]); app.paste();\
             vc.log([st.textRange.contents, d.selection.length, d.selection.start, a.selected, b.selected]);"
        ),
    );
    let twice = first.clone() + &first + &second;
    assert_eq!(out, [json!([first.len(), true]), json!([twice, 0, 2 * first.len(), false, true])]);
    assert_eq!(selected(&s), vec![b]);
}

/// Cut and Paste move the insertion point into a frame that was not selected, in another layer than
/// the current one: the current layer, the highlighted Layers panel rows and the default fill and
/// stroke stay. `select()` makes the frame's layer current.
#[test]
fn an_insertion_point_that_changes_frames_keeps_the_current_layer() {
    let story = "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1];";
    // The type is black without a stroke.
    let paints = "var c = new RGBColor(); c.red = 255; d.defaultFillColor = c; d.defaultStrokeColor = c;";
    let painted = "vc.log([d.defaultFillColor.red, d.defaultStrokeColor.red]);";
    let read = "vc.log([a.selected, b.selected, d.activeLayer.name]);";
    for (select, edit, frames) in [
        // The first word of the second frame comes after the text of the first one.
        ("st.words[a.words.length].select();", "app.cut();", [true, false]),
        // The second paste flows into the second frame.
        ("a.textRange.select(); app.copy(); app.paste();", "app.paste();", [false, true]),
    ] {
        let (mut s, ..) = threaded();
        run(&mut s, "var d = app.activeDocument; d.layers[0].name = 'Old'; d.layers.add().name = 'New';").unwrap();
        let new = s.active().unwrap().active_layer.unwrap();
        let highlight = format!("vc.run('layer.highlight', {{ids: [{}], mode: 'set'}});", new.0);
        let out = log(&mut s, &format!("{story} {select} {read} {highlight} {paints} {edit} {read} {painted}"));
        assert_eq!(out, [json!([!frames[0], !frames[1], "Old"]), json!([frames[0], frames[1], "New"]), json!([255, 255])], "{edit}");
        assert_eq!(s.active().unwrap().highlighted_rows(), vec![new], "{edit}");
    }
}

/// Text pasted over the last line of a frame, its paragraph break included, joins the paragraph the
/// next frame starts with and takes that paragraph's attributes. Pasted over the whole story, it
/// keeps its own.
#[test]
fn a_paste_over_a_frames_last_line_joins_the_next_frames_paragraph() {
    for (range, text, read) in [("a.textRange", "onetwo", "Justification.RIGHT"), ("st.textRange", "one", "Justification.CENTER")] {
        let (mut s, (_, first), (_, second)) = threaded_with("one\ntwo");
        assert_eq!((first.as_str(), second.as_str()), ("one\n", "two"));
        let source = format!(
            "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1];\
             a.textRange.characters[0].justification = Justification.CENTER; b.textRange.justification = Justification.RIGHT;\
             st.words[0].select(); app.copy(); {range}.select(); app.paste(); vc.log([a.contents, a.textRange.justification]);"
        );
        assert_eq!(log(&mut s, &source), [json!([text, read])], "{range}");
    }
}

/// A story is replaced as a whole, so one text frame that may not change refuses the edit. Its
/// text can be copied.
#[test]
fn cut_and_paste_of_a_story_refuse_a_hidden_or_locked_frame() {
    for hide in ["b.locked = true;", "b.hidden = true;"] {
        let (mut s, (_, first), (b, second)) = threaded();
        let story = "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1];";
        log(&mut s, &format!("{story} a.words[0].select(); app.copy(); {hide}"));
        let before = undo_steps(&s);
        let out = log(
            &mut s,
            &format!(
                "{story} st.textRange.select(); function t(f) {{ try {{ app[f](); }} catch (e) {{ vc.log(e.message); }} }}\
                 t('cut'); t('paste'); vc.log([st.textRange.contents, d.selection.contents]);"
            ),
        );
        let refused = json!(format!("Cannot edit TextFrame {}: it, or a layer or group it is in, is hidden or locked", b.0));
        let all = first + &second;
        assert_eq!(out, [refused.clone(), refused, json!([all, all])], "{hide}");
        assert_eq!(undo_steps(&s), before, "{hide}");
        assert_eq!(on_clipboard(&s).as_deref(), Some("alpha"), "{hide}");
        log(&mut s, &format!("{story} st.textRange.select(); app.copy();"));
        assert_eq!(on_clipboard(&s), Some(all), "{hide}");
    }
}

/// The clipboard holds one copy, of objects or of characters.
#[test]
fn paste_takes_what_was_copied_last() {
    let (mut s, id) = doc_with("one two three");
    s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 20, "height": 20})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let out = log(
        &mut s,
        &format!(
            "{FRAME} var p = d.pathItems[0]; t.words[0].select(); app.copy(); d.selection = p; app.copy();\
             t.words[1].select(); app.paste(); vc.log([t.contents, t.textSelection.length, d.pathItems.length, d.selection[0].typename]);\
             d.selection = p; app.copy(); t.words[0].select(); app.copy(); t.words[1].select(); app.paste();\
             vc.log([t.contents, t.textSelection.length, d.pathItems.length, d.textFrames.length]);"
        ),
    );
    assert_eq!(out, [json!(["one two three", 0, 2, "PathItem"]), json!(["one one three", 1, 2, 1])]);
    assert_eq!(selected(&s), vec![id]);
    // An artboard that holds only type is pasted as an artboard.
    let (mut s, _) = doc_with("one two three");
    let out = log(
        &mut s,
        &format!(
            "{FRAME} vc.run('artboard.copy', {{indices: [0], art: true}}); t.words[0].select(); app.paste();\
             vc.log([t.contents, d.artboards.length, d.textFrames.length]);"
        ),
    );
    assert_eq!(out, [json!(["one two three", 2, 2])]);
}

/// The text of type copied as objects, and characters with the `pasteTextFormatting` preference
/// `plain`, take the attributes of the text around them.
#[test]
fn type_copied_as_objects_and_plain_pastes_take_the_attributes_of_the_text_around() {
    let (mut s, _) = doc_with("a small one");
    let mark = s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 5, "height": 5})).unwrap()["id"].clone();
    s.execute("symbol.new", &json!({"name": "Mark", "ids": [mark]})).unwrap();
    let big = s.execute("text.create", &json!({"x": 20, "y": 200, "text": "Big", "size": 40})).unwrap()["id"].clone();
    s.execute("text.insertInline", &json!({"id": big, "at": 1, "symbol": "Mark"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    // The type made last is `textFrames[0]`. Its inline graphic is not pasted.
    let out = log(
        &mut s,
        "var d = app.activeDocument, t = d.textFrames[1]; d.selection = d.textFrames[0]; app.copy(); t.words[1].select(); app.paste();\
         vc.log([t.contents, t.characters[2].size, d.selection.length, d.selection.start, d.textFrames.length]);",
    );
    assert_eq!(out, [json!(["a Big one", 12, 0, 5, 2])]);
    let (mut s, _) = big_and_small();
    s.execute("prefs.set", &json!({"key": "pasteTextFormatting", "value": "plain"})).unwrap();
    let out = log(
        &mut s,
        &format!(
            "{FRAME} t.words[0].select(); app.copy(); t.words[1].select(); app.paste(); vc.log([t.contents, t.characters[0].size, t.characters[4].size]);"
        ),
    );
    assert_eq!(out, [json!(["Big Big", 40, 12])]);
    // A control character in text from another app is left out.
    s.execute("clipboard.importText", &json!({"text": "x\u{b}y"})).unwrap();
    let out = log(&mut s, &format!("{FRAME} t.words[1].select(); app.paste(); vc.log(t.contents);"));
    assert_eq!(out, [json!("Big xy")]);
}

/// Text from another document pasted at the end of a full frame flows into the next one, and the
/// script's ranges after it move with the text.
#[test]
fn text_of_another_document_that_flows_into_the_next_frame_moves_the_ranges_after_it() {
    // Only one of these words fits in the first frame, whichever follows it.
    let (mut s, (_, first), (_, second)) = threaded_with("understanding understanding understanding");
    assert_eq!(first.trim_end(), "understanding");
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let from = s.execute("text.create", &json!({"x": 20, "y": 100, "text": first, "size": 12})).unwrap()["id"].clone();
    s.execute("charStyle.new", &json!({"name": "Accent", "attrs": {"size": 12}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Accent", "id": from})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    log(&mut s, "app.activeDocument.textFrames[0].textRange.select(); app.copy();");
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let n = first.chars().count();
    // The first paste puts the same words over the first frame's own, and the second one leaves
    // that frame as it is.
    let out = log(
        &mut s,
        &format!(
            "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], c = st.characters[{n}], was = c.contents;\
             a.textRange.select(); app.paste(); var kept = a.contents; app.paste();\
             vc.log([st.textRange.contents, a.contents == kept, c.start, c.contents == was]);"
        ),
    );
    let twice = first.clone() + &first + &second;
    assert_eq!(out, [json!([twice, true, 2 * n, true])]);
    assert!(s.doc().unwrap().doc.char_styles.iter().any(|x| x.name == "Accent"));
}

#[test]
fn a_failed_run_puts_the_cut_text_and_the_clipboard_back() {
    let (mut s, _) = doc_with("one two three");
    log(&mut s, &format!("{FRAME} t.words[0].select(); app.copy();"));
    let before = undo_steps(&s);
    let e = failure(&mut s, &format!("{FRAME} t.words[1].select(); app.cut(); app.paste(); app.paste(); throw new Error('stop');"));
    assert!(e.contains("stop"), "{e}");
    assert_eq!(on_clipboard(&s).as_deref(), Some("one"));
    assert_eq!(undo_steps(&s), before);
    assert_eq!(log(&mut s, &format!("{FRAME} vc.log(t.contents);")), [json!("one two three")]);
}

/// The pasted text is counted before anything else of the paste, so a text past the limit ends the
/// run where a short one gives the error of the locked frame, which the script catches.
#[test]
fn pasted_text_counts_toward_the_runs_data_limit_before_it_is_put_in() {
    let ends = |text: &str| {
        let (mut s, ..) = threaded();
        s.execute("clipboard.importText", &json!({"text": text})).unwrap();
        let source = "var st = app.activeDocument.stories[0]; st.textFrames[1].locked = true; st.textRange.select();\
                      try { app.paste(); vc.log('pasted'); } catch (e) { vc.log(e.message.indexOf('Cannot edit TextFrame')); }";
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 15)));
        let r = run(&mut s, source);
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        r.map(|r| r["log"].clone()).map_err(|e| e.to_string())
    };
    assert_eq!(ends("ab cd"), Ok(json!([0])));
    let e = ends(&"ab ".repeat(11_000)).unwrap_err();
    assert!(e.contains("more data"), "{e}");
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

/// A step that an `action.batch` plays on the data sets ends the text selection when it selects the
/// text frame, which is the only selected object already, and a step that selects nothing keeps it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_step_of_a_data_set_batch_that_selects_the_text_frame_ends_the_text_selection() {
    let (mut s, id) = doc_with("one two three");
    s.execute("dataset.new", &json!({"name": "Row"})).unwrap();
    let select = format!("{{command: 'select.set', params: {{ids: [{}]}}}}", id.0);
    let list = "{command: 'select.savedList', params: {}}";
    for (step, left) in [(select.as_str(), 0), (list, 1)] {
        s.select_tool("selection", ViewInfo::default()).unwrap();
        let out = log(
            &mut s,
            &format!(
                "{FRAME} t.words[1].select();\
                 var r = vc.run('action.batch', {{source: 'datasets', commands: [{step}]}});\
                 vc.log([r.failed, d.selection.length > 0, t.textSelection.length]);"
            ),
        );
        assert_eq!(out, [json!([0, true, left])], "{step}");
    }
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
