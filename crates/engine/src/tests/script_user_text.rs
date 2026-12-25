//! The text the person has selected when a script starts: what the script reads of it, and what the
//! tool has selected after the run.

use serde_json::{Value, json};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

fn selected(s: &Session) -> Vec<NodeId> {
    s.active().unwrap().selection.objects.clone()
}

fn text_at(s: &mut Session, y: f64, text: &str) -> NodeId {
    NodeId(s.execute("text.create", &json!({"x": 20, "y": y, "text": text, "size": 12})).unwrap()["id"].as_u64().unwrap())
}

/// Selects bytes `anchor` to `caret` of the text of `id` in the tool `tool`, as the person does.
fn select_text(s: &mut Session, tool: &str, id: NodeId, anchor: usize, caret: usize) {
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool(tool, ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": anchor, "caret": caret}));
    if tool != "eyedropper" {
        s.set_tool_option("prevTool", &json!("directSelection"));
    }
}

/// Point type `one two three` with bytes `anchor` to `caret` selected in the Type tool.
fn editing(anchor: usize, caret: usize) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = text_at(&mut s, 100.0, "one two three");
    select_text(&mut s, "type", id, anchor, caret);
    (s, id)
}

/// The frame the tool edits, and its anchor and caret.
fn in_tool(s: &Session) -> [Value; 3] {
    let o = s.tool_options();
    ["editing", "anchor", "caret"].map(|k| o[k].clone())
}

const FRAME: &str = "var d = app.activeDocument, t = d.textFrames[0];";

#[test]
fn a_script_reads_the_text_the_person_selected_and_leaves_it_selected() {
    for (anchor, caret) in [(4, 7), (7, 4)] {
        let (mut s, id) = editing(anchor, caret);
        let (steps, options) = (undo_steps(&s), s.tool_options());
        assert_eq!(options["prevTool"], "directSelection");
        let r = run(
            &mut s,
            &format!(
                "{FRAME} var x = d.selection; vc.log([x.typename, x.contents, x.start, app.selection.contents]);\
                 vc.log([t.textSelection.length, t.textSelection[0].contents, t.words[0].textSelection.length, t.selected]);"
            ),
        )
        .unwrap();
        assert_eq!(r["log"], json!([["TextRange", "two", 4, "two"], [1, "two", 0, true]]), "{anchor} {caret}");
        assert_eq!(r["changed"], json!([]));
        assert_eq!(undo_steps(&s), steps);
        assert_eq!(selected(&s), [id]);
        assert_eq!(s.tool_id(), "type");
        assert_eq!(s.tool_options(), options, "{anchor} {caret}");
    }
}

#[test]
fn a_script_reads_the_persons_insertion_point() {
    let (mut s, id) = editing(3, 3);
    let out = log(&mut s, &format!("{FRAME} vc.log([d.selection.typename, d.selection.length, d.selection.start, t.textSelection.length]);"));
    assert_eq!(out, [json!(["TextRange", 0, 3, 1])]);
    assert_eq!(in_tool(&s), [json!(id.0), json!(3), json!(3)]);
}

/// Typing that is not in the document yet is applied first, as one undo step, and the script reads
/// the caret after it.
#[test]
fn typing_in_progress_is_kept_before_the_script_reads_the_selection() {
    let (mut s, id) = editing(3, 3);
    let steps = undo_steps(&s);
    s.tool_text("X", ViewInfo::default()).unwrap();
    assert_eq!(s.tool_options()["typing"], true);
    let out = log(&mut s, &format!("{FRAME} vc.log([t.contents, d.selection.start, d.selection.length]);"));
    assert_eq!(out, [json!(["oneX two three", 4, 0])]);
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(in_tool(&s), [json!(id.0), json!(4), json!(4)]);
    assert_eq!(s.tool_options()["typing"], false);
}

/// The text of the type object `id`.
fn plain(s: &Session, id: NodeId) -> String {
    match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    }
}

/// Two threaded area frames whose story `text` starts in the first one, with the text of each.
fn threaded(text: &str) -> (Session, [NodeId; 2], [String; 2]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let mut area = |x: f64, width: f64, height: f64, text: &str| {
        let params = json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": width, "height": height}});
        NodeId(s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap())
    };
    let ids = [area(10.0, 90.0, 18.0, text), area(150.0, 200.0, 200.0, "")];
    s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let texts = ids.map(|id| plain(&s, id));
    (s, ids, texts)
}

const LONG: &str = "alpha beta gamma delta epsilon zeta eta theta";

/// The person's Select All of a story ends where the script puts text beside it, and covers the
/// text the script puts in it.
#[test]
fn the_persons_whole_story_follows_the_scripts_edits() {
    let story = "var d = app.activeDocument, st = d.stories[0];";
    // The whole story is in the first frame, which is edited after the run also when the person put
    // the caret in the other one.
    for second_frame in [false, true] {
        let (mut s, [a, b], [first, second]) = threaded("ab");
        assert_eq!([first.as_str(), second.as_str()], ["ab", ""]);
        let caret_in = if second_frame { b } else { a };
        select_text(&mut s, "type", caret_in, 0, 0);
        s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": caret_in.0}));
        // The frame with the caret is the selected object during the run, also once the text is read.
        let source = "var b = st.textFrames[1]; st.words[0].duplicate(st.textRange, ElementPlacement.PLACEATEND); vc.log(b.selected);\
                      vc.log([st.textRange.contents, d.selection.contents]); vc.log(b.selected);";
        assert_eq!(log(&mut s, &format!("{story} {source}")), [json!(second_frame), json!(["abab", "ab"]), json!(second_frame)]);
        assert_eq!(in_tool(&s), [json!(a.0), json!(0), json!(2)]);
        assert_eq!(s.tool_options()["story"], Value::Null);
        assert_eq!(s.tool_options()["prevTool"], "directSelection");
        assert_eq!(selected(&s), [a], "{second_frame}");
    }

    // A selection of the whole story whose caret is at the end of the first frame's text.
    let (mut s, [a, b], [first, _]) = threaded(LONG);
    log(&mut s, &format!("{story} st.textRange.select();"));
    assert_eq!(in_tool(&s), [json!(a.0), json!(0), json!(first.len())]);
    let source = "st.words[1].contents = '\u{ed}\u{ed}\u{ed}\u{ed}'; vc.log(d.selection.contents === st.textRange.contents);";
    let out = log(&mut s, &format!("{story} {source}"));
    assert_eq!(out, [json!(true)]);
    let now = plain(&s, a);
    assert!(now.len() > first.len(), "the first frame has more bytes of text: {now:?}");
    assert_eq!(in_tool(&s), [json!(a.0), json!(0), json!(now.len())]);
    assert_eq!(s.tool_options()["story"], json!([a.0, b.0]));

    // The frame the person put the caret in stays the selected one while the whole story is selected.
    let (mut s, [a, b], _) = threaded(LONG);
    select_text(&mut s, "type", b, 0, 0);
    s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": b.0}));
    let source = "st.words[1].contents = 'two'; vc.log([d.selection.contents === st.textRange.contents, st.textFrames[0].selected, st.textFrames[1].selected]);";
    assert_eq!(log(&mut s, &format!("{story} {source}")), [json!([true, false, true])]);
    assert_eq!(in_tool(&s)[0], json!(b.0));
    assert_eq!(s.tool_options()["story"], json!([a.0, b.0]));
    assert_eq!(selected(&s), [b]);
    // It is still selected after a script that puts the text back as it was.
    let (options, text) = (s.tool_options(), plain(&s, a));
    let edit = format!("vc.run('text.editRange', {{id: {}, start: 0, end: 0, insert: 'x'}});", a.0);
    let out = log(&mut s, &format!("{edit} vc.log(app.documents.length); app.undo();"));
    assert_eq!(out, [json!(1)]);
    assert_eq!(plain(&s, a), text);
    assert_eq!(s.tool_options(), options);
}

#[test]
fn a_script_reads_a_selection_in_threaded_text() {
    let (mut s, [a, b], [first, second]) = threaded(LONG);
    assert!(first.len() > 2 && second.len() > 2, "the story flows through both frames: {first:?} {second:?}");
    let story = "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1];";
    // Part of the second frame.
    select_text(&mut s, "type", b, 2, 1);
    let options = s.tool_options();
    let out = log(&mut s, &format!("{story} vc.log([d.selection.contents, a.textSelection.length, b.textSelection[0].contents]);"));
    assert_eq!(out, [json!([second[1..2], 0, second[1..2]])]);
    assert_eq!(s.tool_options(), options);
    // Select All in the second frame selects the whole story.
    s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": b.0}));
    let options = s.tool_options();
    assert_eq!(options["story"], json!([a.0, b.0]));
    let all = first.clone() + &second;
    let out = log(&mut s, &format!("{story} vc.log([d.selection.contents, a.textSelection[0].contents, b.textSelection[0].contents]);"));
    assert_eq!(out, [json!([all, first, second])]);
    assert_eq!(s.tool_options(), options);
}

#[test]
fn a_script_changes_or_ends_the_persons_text_selection() {
    let tool = |id: NodeId, anchor: usize, caret: usize| [json!(id.0), json!(anchor), json!(caret)];
    for (change, now, range) in [
        ("t.words[2].select();", "three", (8, 13)),
        ("t.characters[7].select(true);", "two ", (4, 8)),
        ("t.characters[4].deSelect();", "wo", (5, 7)),
        // The text before the selection grows by two characters, and the caret stays at its start.
        ("t.words[0].contents = 'first';", "two", (9, 6)),
    ] {
        let (mut s, id) = editing(7, 4);
        let out = log(&mut s, &format!("{FRAME} vc.log(d.selection.contents); {change} vc.log(d.selection.contents);"));
        assert_eq!(out, [json!("two"), json!(now)], "{change}");
        assert_eq!(in_tool(&s), tool(id, range.0, range.1), "{change}");
        assert_eq!(s.tool_options()["prevTool"], "directSelection", "{change}");
    }
    for (end, objects) in [("d.selection = null;", 0), ("t.selected = true;", 1), ("t.textRange.deSelect();", 1)] {
        let (mut s, id) = editing(7, 4);
        let out = log(&mut s, &format!("{FRAME} vc.log(d.selection.contents); {end} vc.log([d.selection.length, t.textSelection.length]);"));
        assert_eq!(out, [json!("two"), json!([objects, 0])], "{end}");
        assert_eq!(s.tool_options()["editing"], Value::Null, "{end}");
        assert_eq!(selected(&s), vec![id; objects], "{end}");
    }
}

/// Copy leaves the person's characters selected, with the caret at the same end. Cut takes them out,
/// and the tool has the insertion point there and goes back to the same tool after the edit.
#[test]
fn copy_and_cut_take_the_characters_the_person_selected() {
    let (mut s, _) = editing(7, 4);
    let (steps, options) = (undo_steps(&s), s.tool_options());
    let r = run(&mut s, "app.copy(); vc.log(app.selection.contents);").unwrap();
    assert_eq!(r["log"], json!(["two"]));
    assert_eq!(r["copied"], json!(true));
    assert_eq!(s.clipboard.text().as_deref(), Some("two"));
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(s.tool_options(), options);

    let (mut s, id) = editing(7, 4);
    let steps = undo_steps(&s);
    let r = run(&mut s, &format!("{FRAME} app.cut(); vc.log([t.contents, d.selection.length, d.selection.start]);")).unwrap();
    assert_eq!(r["log"], json!([["one  three", 0, 4]]));
    assert_eq!(r["copied"], json!(true));
    assert_eq!(s.clipboard.text().as_deref(), Some("two"));
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(s.tool_id(), "type");
    assert_eq!(in_tool(&s), [json!(id.0), json!(4), json!(4)]);
    assert_eq!(s.tool_options()["prevTool"], "directSelection");
    assert_eq!(selected(&s), [id]);
}

#[test]
fn copy_and_cut_do_nothing_at_the_persons_insertion_point() {
    let (mut s, id) = editing(3, 3);
    let (steps, options) = (undo_steps(&s), s.tool_options());
    let r = run(&mut s, &format!("{FRAME} app.copy(); app.cut(); vc.log([t.contents, d.textFrames.length]);")).unwrap();
    assert_eq!(r["log"], json!([["one two three", 1]]));
    assert_eq!(r.get("copied"), None);
    assert!(s.clipboard.is_empty());
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(s.tool_options(), options);
    assert_eq!(selected(&s), [id]);
}

/// The pasted text takes the place of the person's characters, or goes in at the insertion point,
/// and the same tool has the insertion point after it.
#[test]
fn paste_puts_text_where_the_person_selected_it() {
    for tool in ["type", "areaType", "verticalType", "eyedropper"] {
        for (anchor, caret, text, now) in [(7, 4, "one XY three", 6), (3, 3, "oneXY two three", 5)] {
            let (mut s, id) = editing(0, 0);
            s.execute("clipboard.importText", &json!({"text": "XY"})).unwrap();
            select_text(&mut s, tool, id, anchor, caret);
            let source = format!("{FRAME} app.paste(); vc.log([t.contents, d.selection.length, d.selection.start, d.textFrames.length]);");
            assert_eq!(log(&mut s, &source), [json!([text, 0, now, 1])], "{tool} {text}");
            assert_eq!(s.tool_id(), tool, "{text}");
            assert_eq!(in_tool(&s), [json!(id.0), json!(now), json!(now)], "{tool} {text}");
            assert_eq!(selected(&s), [id], "{tool} {text}");
        }
    }
}

/// Cutting the person's whole story leaves the insertion point in its first frame, also when the
/// person edits another one. The tool goes back to the same tool after the edit.
#[test]
fn cutting_the_persons_whole_story_goes_on_in_its_first_frame() {
    let (mut s, [a, b], [first, second]) = threaded(LONG);
    select_text(&mut s, "type", b, 0, 0);
    s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": b.0}));
    let steps = undo_steps(&s);
    let story = "var d = app.activeDocument, st = d.stories[0], a = st.textFrames[0], b = st.textFrames[1];";
    let out = log(&mut s, &format!("{story} app.cut(); vc.log([a.contents, b.contents, d.selection.length, a.selected, b.selected]);"));
    assert_eq!(out, [json!(["", "", 0, true, false])]);
    assert_eq!(s.clipboard.text(), Some(first + &second));
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(in_tool(&s), [json!(a.0), json!(0), json!(0)]);
    assert_eq!(s.tool_options()["story"], Value::Null);
    assert_eq!(s.tool_options()["prevTool"], "directSelection");
    assert_eq!(selected(&s), [a]);
}

/// A tool goes on editing type whose group is selected, and a cut leaves the group selected.
#[test]
fn a_cut_in_type_of_a_selected_group_keeps_the_group_selected() {
    let (mut s, id) = editing(7, 4);
    s.execute("object.group", &json!({"ids": [id.0]})).unwrap();
    let group = selected(&s);
    assert_eq!(group.len(), 1);
    assert_ne!(group, [id]);
    assert_eq!(in_tool(&s), [json!(id.0), json!(7), json!(4)]);
    log(&mut s, "app.cut();");
    assert_eq!(plain(&s, id), "one  three");
    assert_eq!(selected(&s), group);
    assert_eq!(in_tool(&s), [json!(id.0), json!(4), json!(4)]);

    // Also when the insertion point, or the selected text, is in another frame of the group then.
    let duplicate = "var st = app.activeDocument.stories[0]; st.words[0].duplicate(st.textRange, ElementPlacement.PLACEATEND);";
    for (source, caret) in [("app.cut();", 0), (duplicate, 2)] {
        let (mut s, [a, b], _) = threaded("ab");
        select_text(&mut s, "type", b, 0, 0);
        s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap();
        let group = selected(&s);
        assert_eq!(group.len(), 1, "{source}");
        s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": b.0}));
        log(&mut s, source);
        assert_eq!(selected(&s), group, "{source}");
        assert_eq!(in_tool(&s), [json!(a.0), json!(0), json!(caret)], "{source}");
    }
}

#[test]
fn a_run_that_fails_leaves_the_persons_text_selection_as_it_was() {
    for (source, message) in [
        ("var d = app.activeDocument; d.selection = null; throw new Error('stop');", "stop"),
        ("app.activeDocument.textFrames[0].contents = 'x'; app.selectTool('pen'); throw new Error('stop');", "stop"),
        // The text is shorter than the person's selection when the run fails.
        ("app.activeDocument.textFrames[0].textRange.select(); app.cut(); throw new Error('stop');", "stop"),
        ("app.cut(); app.paste(); app.paste(); throw new Error('stop');", "stop"),
        ("var = 1;", "SyntaxError"),
    ] {
        let (mut s, id) = editing(7, 4);
        let (steps, options) = (undo_steps(&s), s.tool_options());
        let e = run(&mut s, source).unwrap_err().to_string();
        assert!(e.contains(message), "{source} {e}");
        assert_eq!(s.tool_id(), "type", "{source}");
        assert_eq!(s.tool_options(), options, "{source}");
        assert_eq!(selected(&s), [id], "{source}");
        assert_eq!(undo_steps(&s), steps, "{source}");
        assert_eq!(plain(&s, id), "one two three", "{source}");
        assert!(s.clipboard.is_empty(), "{source}");
    }
}

/// `script.run` refuses such arguments before the run begins. A run that begins with them ends
/// after the fresh tool took the place of the person's.
#[test]
fn a_run_refused_for_its_arguments_leaves_the_persons_text_selected() {
    let nested = (0..70).fold(json!(1), |v, _| json!([v]));
    let (mut s, id) = editing(7, 4);
    let options = s.tool_options();
    let request = script::Request {
        name: "t.js".into(),
        name_given: true,
        file: None,
        checked_real: None,
        source: "1;".into(),
        args: [("a".to_string(), nested)].into_iter().collect(),
        fuel: script::DEFAULT_FUEL,
        locale: "en_US".into(),
        answers: Vec::new(),
        module: false,
        actions: Vec::new(),
    };
    let e = s.script_start(request).unwrap_err().to_string();
    assert!(e.contains("nested more than 64 levels deep"), "{e}");
    assert_eq!(s.tool_options(), options);
    assert_eq!(selected(&s), [id]);
}

/// The run gives the text back to the tool that held it, and `app.selectTool` chooses another one.
#[test]
fn each_tool_that_holds_text_has_it_again_after_the_run() {
    for tool in ["type", "areaType", "verticalType", "eyedropper"] {
        let (mut s, id) = editing(0, 0);
        select_text(&mut s, tool, id, 7, 4);
        let options = s.tool_options();
        assert_eq!(log(&mut s, "vc.log(app.selection.contents);"), [json!("two")], "{tool}");
        assert_eq!(s.tool_id(), tool);
        assert_eq!(s.tool_options(), options, "{tool}");
    }
    let (mut s, id) = editing(7, 4);
    assert_eq!(log(&mut s, "app.selectTool('verticalType'); vc.log(app.selection.contents);"), [json!("two")]);
    assert_eq!(s.tool_id(), "verticalType");
    assert_eq!(in_tool(&s), [json!(id.0), json!(7), json!(4)]);
    assert_eq!(log(&mut s, "app.selectTool('pen'); vc.log(app.selection.length);"), [json!(1)]);
    assert_eq!(s.tool_id(), "pen");
    assert_eq!(selected(&s), [id]);
}

/// A run in the app, one slice for each frame.
#[test]
fn a_run_in_the_app_gives_the_text_back_when_it_ends_or_is_stopped() {
    let pump = |s: &mut Session| (0..10_000).find_map(|_| s.script_pump()).expect("the run ends");
    let start = |s: &mut Session, source: &str| {
        s.script_frames = true;
        assert_eq!(run(s, source).unwrap()["running"], true);
    };
    let (mut s, id) = editing(7, 4);
    let options = s.tool_options();
    start(&mut s, "vc.log(app.selection.contents);");
    assert_eq!(pump(&mut s).unwrap()["log"], json!(["two"]));
    assert_eq!(s.tool_options(), options);
    start(&mut s, "while (true) {}");
    assert!(s.script_pump().is_none());
    assert!(s.script_abandon());
    assert_eq!(s.tool_options(), options);
    // A tool the person chooses while the script runs stays chosen.
    start(&mut s, "vc.log(app.selection.contents);");
    s.select_tool("selection", ViewInfo::default()).unwrap();
    assert_eq!(pump(&mut s).unwrap()["log"], json!(["two"]));
    assert_eq!(s.tool_id(), "selection");
    assert_eq!(selected(&s), [id]);
    // Another type tool does not go on with the text either, also when it is in another frame then.
    for caret_in in [0, 1] {
        let (mut s, frames, _) = threaded("ab");
        select_text(&mut s, "type", frames[caret_in], 0, 0);
        s.set_tool_option("selectAll", &json!({"story": frames.map(|id| id.0), "editing": frames[caret_in].0}));
        start(&mut s, "var st = app.activeDocument.stories[0]; st.words[0].duplicate(st.textRange, ElementPlacement.PLACEATEND);");
        s.select_tool("areaType", ViewInfo::default()).unwrap();
        pump(&mut s).unwrap();
        assert_eq!(plain(&s, frames[0]), "abab", "{caret_in}");
        assert_eq!(s.tool_id(), "areaType", "{caret_in}");
        assert_eq!(s.tool_options()["editing"], Value::Null, "{caret_in}");
    }
    // Unless the script selected text or left an insertion point, which needs a type tool.
    for (source, range) in [("app.activeDocument.textFrames[0].words[0].select();", [0, 3]), ("app.cut();", [4, 4])] {
        let (mut s, id) = editing(7, 4);
        start(&mut s, source);
        s.select_tool("selection", ViewInfo::default()).unwrap();
        pump(&mut s).unwrap();
        assert_eq!(s.tool_id(), "type", "{source}");
        assert_eq!(in_tool(&s), [json!(id.0), json!(range[0]), json!(range[1])], "{source}");
    }
}

/// Another tool the person chooses while a script runs ends the edit, also when they choose the
/// first tool again before the run ends, fails or is stopped.
#[test]
fn a_tool_chosen_again_in_a_run_does_not_have_the_text_again() {
    let start = |s: &mut Session, source: &str| {
        s.script_frames = true;
        assert_eq!(run(s, source).unwrap()["running"], true);
    };
    let pump = |s: &mut Session| (0..10_000).find_map(|_| s.script_pump()).expect("the run ends");
    let choose = |s: &mut Session, tools: &[&str]| {
        for tool in tools {
            s.select_tool(tool, ViewInfo::default()).unwrap();
        }
    };
    let away_and_back = ["selection", "type"];
    for source in ["vc.log(app.selection.contents);", "throw new Error('no');", "while (true) {}"] {
        let (mut s, id) = editing(7, 4);
        start(&mut s, source);
        if source.starts_with("while") {
            assert!(s.script_pump().is_none());
            choose(&mut s, &away_and_back);
            assert!(s.script_abandon());
        } else {
            choose(&mut s, &away_and_back);
            assert_eq!(pump(&mut s).is_err(), source.starts_with("throw"), "{source}");
        }
        assert_eq!(s.tool_id(), "type", "{source}");
        assert_eq!(s.tool_options()["editing"], Value::Null, "{source}");
        assert_eq!(selected(&s), [id], "{source}");
    }
    // Also with the whole story selected, whose selected text is then in either frame.
    for caret_in in [0, 1] {
        let (mut s, frames, _) = threaded("ab");
        select_text(&mut s, "type", frames[caret_in], 0, 0);
        s.set_tool_option("selectAll", &json!({"story": frames.map(|id| id.0), "editing": frames[caret_in].0}));
        start(&mut s, "var st = app.activeDocument.stories[0]; st.words[0].duplicate(st.textRange, ElementPlacement.PLACEATEND);");
        choose(&mut s, &away_and_back);
        pump(&mut s).unwrap();
        assert_eq!(plain(&s, frames[0]), "abab", "{caret_in}");
        assert_eq!(s.tool_options()["editing"], Value::Null, "{caret_in}");
    }
    // New type is not new any more, and the objects from before it are selected.
    for (source, stays) in [("vc.log(1);", true), ("app.activeDocument.textFrames[0].contents = '';", false)] {
        let (mut s, id, rect) = new_type();
        s.tool_text("new", ViewInfo::default()).unwrap();
        start(&mut s, source);
        choose(&mut s, &away_and_back);
        pump(&mut s).unwrap();
        assert_eq!(s.tool_options()["editing"], Value::Null, "{source}");
        assert_eq!(s.active().unwrap().doc.node(id).is_some(), stays, "{source}");
        assert_eq!(selected(&s), [rect], "{source}");
    }
    // Text the script selects itself is selected in the tool.
    let (mut s, id) = editing(7, 4);
    start(&mut s, "app.activeDocument.textFrames[0].words[0].select();");
    choose(&mut s, &away_and_back);
    pump(&mut s).unwrap();
    assert_eq!(s.tool_id(), "type");
    assert_eq!(in_tool(&s), [json!(id.0), json!(0), json!(3)]);
}

/// Going to another document or to another view while a script runs ends the edit, also when the
/// person comes back before the run ends, fails or is stopped. The script's own switch does not.
#[test]
fn a_document_left_and_shown_again_in_a_run_does_not_have_the_text_again() {
    let start = |s: &mut Session, source: &str| {
        s.script_frames = true;
        assert_eq!(run(s, source).unwrap()["running"], true);
    };
    let pump = |s: &mut Session| (0..10_000).find_map(|_| s.script_pump()).expect("the run ends");
    let in_front = |s: &mut Session| {
        s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        assert!(s.set_active(0));
    };
    let leave = |s: &mut Session, name: &str| match name {
        "another document and back" => assert!(s.set_active(1) && s.set_active(0)),
        "another document" => assert!(s.set_active(1)),
        _ => s.reset_tool(),
    };
    for name in ["another document and back", "another document", "another view"] {
        for source in ["vc.log(app.selection.contents);", "throw new Error('no');", "while (true) {}"] {
            let (mut s, id) = editing(0, 0);
            in_front(&mut s);
            select_text(&mut s, "type", id, 7, 4);
            start(&mut s, source);
            if source.starts_with("while") {
                assert!(s.script_pump().is_none());
                leave(&mut s, name);
                assert!(s.script_abandon());
            } else {
                leave(&mut s, name);
                assert_eq!(pump(&mut s).is_err(), source.starts_with("throw"), "{name} {source}");
            }
            assert_eq!(s.tool_id(), "type", "{name} {source}");
            assert_eq!(s.tool_options()["editing"], Value::Null, "{name} {source}");
            assert_eq!(s.docs[0].selection.objects, [id], "{name} {source}");
        }
    }
    // New type is not new any more, and the objects from before it are selected.
    for (source, stays) in [("vc.log(1);", true), ("app.activeDocument.textFrames[0].contents = '';", false)] {
        let (mut s, id, rect) = new_type();
        s.tool_text("new", ViewInfo::default()).unwrap();
        start(&mut s, source);
        // A document opened while the script runs is in front until it is closed.
        s.add_document(Document::new(300.0, 300.0), None);
        assert!(s.close_document(1));
        pump(&mut s).unwrap();
        assert_eq!(s.tool_options()["editing"], Value::Null, "{source}");
        assert_eq!(s.active().unwrap().doc.node(id).is_some(), stays, "{source}");
        assert_eq!(selected(&s), [rect], "{source}");
    }
    let (mut s, id) = editing(0, 0);
    in_front(&mut s);
    select_text(&mut s, "type", id, 7, 4);
    log(&mut s, "var d = app.activeDocument; app.activeDocument = app.documents[1]; app.activeDocument = d;");
    assert_eq!(in_tool(&s), [json!(id.0), json!(7), json!(4)]);
}

/// A type tool the script chooses does not have the person's text when the person ended its edit
/// while the script ran, whichever way they ended it and in either frame of a story. It has text
/// the script selects, and the person's text when they stayed in it.
#[test]
fn a_tool_the_script_chooses_does_not_have_text_the_person_left() {
    const PICK: &str = "app.selectTool('type');";
    let finish = |s: &mut Session, source: &str, leave: &str| {
        s.script_frames = true;
        assert_eq!(run(s, source).unwrap()["running"], true);
        match leave {
            "tool" => {
                s.select_tool("selection", ViewInfo::default()).unwrap();
            }
            "document" => {
                s.add_document(Document::new(300.0, 300.0), None);
                assert!(s.close_document(1));
            }
            "view" => s.reset_tool(),
            _ => {}
        }
        (0..10_000).find_map(|_| s.script_pump()).expect("the run ends").unwrap();
        assert_eq!(s.tool_id(), "type", "{leave} {source}");
    };
    for leave in ["tool", "document", "view"] {
        let (mut s, id) = editing(7, 4);
        finish(&mut s, PICK, leave);
        assert_eq!(s.tool_options()["editing"], Value::Null, "{leave}");
        assert_eq!(selected(&s), [id], "{leave}");
        let (mut s, id) = editing(7, 4);
        finish(&mut s, &format!("app.activeDocument.textFrames[0].words[0].select(); {PICK}"), leave);
        assert_eq!(in_tool(&s), [json!(id.0), json!(0), json!(3)], "{leave}");
        for caret_in in [0, 1] {
            let (mut s, frames, _) = threaded("ab");
            select_text(&mut s, "type", frames[caret_in], 0, 0);
            s.set_tool_option("selectAll", &json!({"story": frames.map(|id| id.0), "editing": frames[caret_in].0}));
            let source = "var st = app.activeDocument.stories[0]; st.words[0].duplicate(st.textRange, ElementPlacement.PLACEATEND);";
            finish(&mut s, &format!("{source} {PICK}"), leave);
            assert_eq!(s.tool_options()["editing"], Value::Null, "{leave} {caret_in}");
        }
        // The edit's end discards new type that the script emptied.
        let (mut s, id, rect) = new_type();
        s.tool_text("new", ViewInfo::default()).unwrap();
        finish(&mut s, &format!("app.activeDocument.textFrames[0].contents = ''; {PICK}"), leave);
        assert!(s.active().unwrap().doc.node(id).is_none(), "{leave}");
        assert_eq!(selected(&s), [rect], "{leave}");
    }
    let (mut s, id) = editing(7, 4);
    finish(&mut s, PICK, "");
    assert_eq!(in_tool(&s), [json!(id.0), json!(7), json!(4)]);
}

/// A type tool and the Eyedropper hand selected characters to each other while a script runs, as
/// they do without one, so the edit goes on in the tool chosen last, whether the run ends or
/// fails. An insertion point is not handed over, and no other tool hands characters on.
#[test]
fn a_type_tool_and_the_eyedropper_hand_selected_characters_on_in_a_run() {
    let cases: [(&str, &[&str], usize, bool); 9] = [
        ("type", &["eyedropper"], 7, true),
        ("eyedropper", &["areaType"], 7, true),
        ("type", &["eyedropper", "type"], 7, true),
        ("eyedropper", &["type", "eyedropper"], 7, true),
        ("type", &["eyedropper", "areaType"], 7, true),
        ("type", &["eyedropper"], 4, false),
        ("type", &["eyedropper", "type"], 4, false),
        ("type", &["areaType", "type"], 7, false),
        ("type", &["selection", "type", "eyedropper"], 7, false),
    ];
    for (tool, chosen, anchor, kept) in cases {
        for source in ["vc.log(1);", "throw new Error('no');"] {
            let (mut s, id) = editing(0, 0);
            select_text(&mut s, tool, id, anchor, 4);
            s.script_frames = true;
            assert_eq!(run(&mut s, source).unwrap()["running"], true);
            for tool in chosen {
                s.select_tool(tool, ViewInfo::default()).unwrap();
            }
            let ended = (0..10_000).find_map(|_| s.script_pump()).expect("the run ends");
            assert_eq!(ended.is_err(), source.starts_with("throw"));
            assert_eq!(Some(&s.tool_id()), chosen.last(), "{tool} {chosen:?} {anchor}");
            let now = if kept { [json!(id.0), json!(anchor), json!(4)] } else { [const { Value::Null }; 3] };
            assert_eq!(in_tool(&s), now, "{tool} {chosen:?} {anchor} {source}");
        }
    }
}

/// The tool edits text of the active document. A document in the back has objects selected, and the
/// person's text is not given to the tool when the script makes another document active.
#[test]
fn the_persons_text_is_selected_in_the_active_document_only() {
    let (mut s, id) = editing(4, 7);
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let other = text_at(&mut s, 50.0, "back or front");
    select_text(&mut s, "type", other, 0, 4);
    let source = "var b = app.documents[1]; vc.log([app.selection.contents, b.selection.length, b.selection[0].typename, b.textFrames[0].textSelection.length]);";
    assert_eq!(log(&mut s, source), [json!(["back", 1, "TextFrame", 0])]);
    assert_eq!(in_tool(&s), [json!(other.0), json!(0), json!(4)]);
    assert_eq!(log(&mut s, "vc.log(app.selection.contents); app.activeDocument = app.documents[1];"), [json!("back")]);
    assert_eq!(selected(&s), [id]);
    assert_eq!(s.tool_options()["editing"], Value::Null);
}

/// A click with the Type tool made empty point type, with Select Newly Drawn Objects off and a
/// rectangle selected before it. The type and the rectangle.
fn new_type() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.prefs.select_newly_drawn_objects = false;
    s.prefs.placeholder_text = false;
    let rect = s.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [rect]})).unwrap();
    s.select_tool("type", ViewInfo::default()).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 50.0, 80.0), ViewInfo::default()).unwrap();
    }
    let id = s.tool_options()["editing"].as_u64().unwrap();
    (s, NodeId(id), NodeId(rect))
}

/// New point type the person empties after a run is discarded when its edit ends, as without the
/// run.
#[test]
fn new_type_emptied_after_a_run_is_discarded() {
    let (mut s, id, rect) = new_type();
    s.tool_text("new", ViewInfo::default()).unwrap();
    assert_eq!(log(&mut s, "vc.log(app.selection.typename);"), [json!("TextRange")]);
    for _ in 0..3 {
        s.tool_key(ToolKey::Backspace, Mods::default(), ViewInfo::default()).unwrap();
    }
    s.select_tool("selection", ViewInfo::default()).unwrap();
    assert!(s.active().unwrap().doc.node(id).is_none());
    assert_eq!(selected(&s), [rect]);
}

/// The edit of new type ends with a run after which its text is not selected any more: the objects
/// from before the type are selected, unless the script selected others, and type the script
/// emptied is discarded.
#[test]
fn a_run_that_leaves_new_type_ends_its_edit() {
    const T: &str = "app.activeDocument.textFrames[0]";
    for (change, stays, picks) in [
        // The range of the text is stale after an edit by `vc.run`.
        ("vc.run('text.editRange', {id: ID, start: 0, end: 0, insert: 'x'});".to_string(), true, None),
        (format!("{T}.selected = true;"), true, Some(true)),
        (format!("app.selectTool('pen'); {T}.selected = true;"), true, Some(true)),
        (format!("{T}.selected = false; {T}.selected = true;"), true, Some(true)),
        (
            "var d = app.activeDocument, l = d.layers[0]; d.pathItems[0].locked = true; l.hasSelectedArtwork = false; l.hasSelectedArtwork = true;"
                .to_string(),
            true,
            Some(true),
        ),
        // The layer's art is selected already.
        ("var d = app.activeDocument, l = d.layers[0]; d.pathItems[0].locked = true; l.hasSelectedArtwork = true;".to_string(), true, Some(true)),
        ("app.selectTool('pen'); vc.run('command.batch', {commands: [{command: 'select.set', params: {ids: [ID]}}]});".to_string(), true, Some(true)),
        // Objects chosen in another document are not a choice in this one.
        (
            "app.selectTool('pen'); var a = app.activeDocument; var b = app.documents.add(); b.selection = null; app.activeDocument = a;".to_string(),
            true,
            None,
        ),
        (format!("{T}.contents = ''; app.activeDocument.selection = null;"), false, Some(false)),
        (format!("{T}.contents = ''; app.documents.add();"), false, None),
    ] {
        let (mut s, id, rect) = new_type();
        s.tool_text("new", ViewInfo::default()).unwrap();
        log(&mut s, &change.replace("ID", &id.0.to_string()));
        let st = &s.docs[0];
        assert_eq!(st.doc.node(id).is_some(), stays, "{change}");
        let now = match picks {
            None => vec![rect],
            Some(true) => vec![id],
            Some(false) => vec![],
        };
        assert_eq!(st.selection.objects, now, "{change}");
        assert_eq!(s.tool_options()["editing"], Value::Null, "{change}");
    }
}

/// `hasSelectedArtwork = true` on a layer with no art to select leaves the person's text selected.
#[test]
fn a_layer_without_art_keeps_the_persons_text_selected() {
    let (mut s, id) = editing(4, 7);
    log(&mut s, "app.activeDocument.layers.add().hasSelectedArtwork = true;");
    assert_eq!(in_tool(&s), [json!(id.0), json!(4), json!(7)]);
}

/// New type a run empties is discarded in the run's undo step, whether the script or the person
/// chose the other tool: one Undo takes back the run and the discard, and one Redo makes both again.
#[test]
fn discarding_the_new_type_a_run_emptied_is_part_of_its_undo_step() {
    const EMPTY: &str = "app.activeDocument.textFrames[0].contents = '';";
    const MOVE: &str = "app.activeDocument.pathItems[0].translate(10, 0);";
    for (script_picks, moves) in [(true, true), (true, false), (false, true), (false, false)] {
        let (mut s, id, _) = new_type();
        s.tool_text("new", ViewInfo::default()).unwrap();
        // A run applies the typing in progress as its own step first.
        assert_eq!(log(&mut s, "vc.log(app.selection.typename);"), [json!("TextRange")]);
        let (steps, before) = (undo_steps(&s), s.active().unwrap().doc.clone());
        s.script_frames = true;
        let pick = if script_picks { "app.selectTool('pen');" } else { "" };
        let source = format!("{EMPTY}{}{pick}", if moves { MOVE } else { "" });
        assert_eq!(run(&mut s, &source).unwrap()["running"], true, "{source}");
        if !script_picks {
            s.select_tool("selection", ViewInfo::default()).unwrap();
        }
        (0..10_000).find_map(|_| s.script_pump()).expect("the run ends").unwrap();
        let after = s.active().unwrap().doc.clone();
        assert!(after.node(id).is_none(), "{script_picks}");
        assert_eq!(undo_steps(&s), steps + 1, "{script_picks}");
        assert_eq!(s.active().unwrap().history.undo.last().unwrap().label, crate::script::STEP_LABEL);
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.active().unwrap().doc == before, "{script_picks}");
        s.execute("edit.redo", &json!({})).unwrap();
        assert!(s.active().unwrap().doc == after, "{script_picks}");
        assert_eq!(undo_steps(&s), steps + 1, "{script_picks}");
    }
}

/// Selecting other characters of new type goes on with its edit, and the type is discarded when the
/// person empties it then.
#[test]
fn new_type_whose_other_text_a_script_selects_is_still_new() {
    let (mut s, id, rect) = new_type();
    s.tool_text("new", ViewInfo::default()).unwrap();
    log(&mut s, "app.activeDocument.textFrames[0].textRange.select();");
    assert_eq!(in_tool(&s), [json!(id.0), json!(0), json!(3)]);
    s.tool_key(ToolKey::Backspace, Mods::default(), ViewInfo::default()).unwrap();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    assert!(s.active().unwrap().doc.node(id).is_none());
    assert_eq!(selected(&s), [rect]);
}

/// The edit of new type goes on after a cut or a paste. At its end the objects from before the type
/// are selected, and type the cut left empty is discarded, also from the Eyedropper Tool.
#[test]
fn a_cut_or_a_paste_in_new_type_goes_on_with_its_edit() {
    for (source, caret, stays) in
        [("app.cut();", 0, false), ("app.cut(); app.paste();", 3, true), ("app.cut(); app.selectTool('eyedropper');", 0, false)]
    {
        let (mut s, id, rect) = new_type();
        s.tool_text("new", ViewInfo::default()).unwrap();
        s.set_tool_option("select", &json!({"start": 0, "end": 3}));
        log(&mut s, source);
        assert_eq!(s.clipboard.text().as_deref(), Some("new"), "{source}");
        assert_eq!(in_tool(&s), [json!(id.0), json!(caret), json!(caret)], "{source}");
        s.select_tool("selection", ViewInfo::default()).unwrap();
        assert_eq!(s.active().unwrap().doc.node(id).is_some(), stays, "{source}");
        assert_eq!(selected(&s), [rect], "{source}");
    }
}

/// The edit of new type ends when the script, or the person while it runs, chooses a tool that
/// holds no text: the objects from before the type are selected, and type the script emptied is
/// discarded.
#[test]
fn choosing_another_tool_in_a_run_ends_the_edit_of_new_type() {
    let empty = "app.activeDocument.textFrames[0].contents = '';";
    for (source, stays) in [("app.selectTool('pen');", true), (empty, false), (&format!("{empty} app.selectTool('pen');"), false)] {
        let (mut s, id, rect) = new_type();
        s.tool_text("new", ViewInfo::default()).unwrap();
        s.script_frames = true;
        assert_eq!(run(&mut s, source).unwrap()["running"], true);
        if !source.contains("selectTool") {
            s.select_tool("selection", ViewInfo::default()).unwrap();
        }
        (0..10_000).find_map(|_| s.script_pump()).expect("the run ends").unwrap();
        assert_eq!(s.tool_id(), if source.contains("selectTool") { "pen" } else { "selection" }, "{source}");
        assert_eq!(s.active().unwrap().doc.node(id).is_some(), stays, "{source}");
        assert_eq!(selected(&s), [rect], "{source}");
    }
}

/// With Select Newly Drawn Objects off, ending the edit of new type selects the objects that were
/// selected before it. A run in between keeps the edit, and that selection for its end. New point
/// type that is still empty is taken away before the script starts, as when its edit ends.
#[test]
fn a_run_while_new_type_is_edited_keeps_the_selection_from_before_it() {
    for typed in ["new", ""] {
        let (mut s, id, rect) = new_type();
        if typed.is_empty() {
            assert_eq!(log(&mut s, "var d = app.activeDocument; vc.log([d.textFrames.length, d.selection[0].typename]);"), [json!([0, "PathItem"])]);
            assert_eq!(s.tool_options()["editing"], Value::Null);
        } else {
            s.tool_text(typed, ViewInfo::default()).unwrap();
            assert_eq!(log(&mut s, "vc.log([app.selection.typename, app.selection.start]);"), [json!(["TextRange", 3])]);
            assert_eq!(in_tool(&s), [json!(id.0), json!(3), json!(3)]);
            assert_eq!(selected(&s), [id]);
            s.select_tool("selection", ViewInfo::default()).unwrap();
        }
        assert_eq!(selected(&s), [rect], "{typed}");
    }
}

/// The text the run starts with counts toward the data a run passes, also when the script does not
/// read it, and a run it ends leaves the text selected.
#[test]
fn the_persons_text_counts_toward_the_runs_data_limit() {
    let ends = |text: &str| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let id = text_at(&mut s, 100.0, text);
        select_text(&mut s, "type", id, 0, 2);
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 12)));
        let r = run(&mut s, "app.activeDocument.selection = null;");
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        (r.err().map(|e| e.to_string()), s.tool_options()["editing"] == json!(id.0))
    };
    assert_eq!(ends("ab cd"), (None, false));
    let (e, kept) = ends(&"ab ".repeat(1400));
    let e = e.unwrap_or_default();
    assert!(e.contains("more data"), "{e}");
    assert!(kept);
}
