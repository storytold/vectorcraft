//! Text commands on the Type tool's selection: the journal keeps the text they changed, and a
//! recorded action takes the text that is selected when it plays.

use serde_json::{Value, json};
use vectorcraft_doc::{Justify, NodeId, NodeKind, TextObject};
use vectorcraft_tools::{Mods, ToolKey};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 600, "height": 600}));
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn text(s: &mut Session, y: f64, text: &str) -> NodeId {
    NodeId(run(s, "text.create", json!({"x": 20, "y": y, "text": text, "size": 12}))["id"].as_u64().unwrap())
}

fn obj(s: &Session, id: NodeId) -> TextObject {
    let Some(NodeKind::Text(t)) = s.doc().unwrap().doc.node(id).map(|n| &n.kind) else { panic!("not text") };
    (**t).clone()
}

/// The Type tool with bytes `start`..`end` of `id` selected.
fn edit(s: &mut Session, id: NodeId, start: usize, end: usize) {
    run(s, "select.set", json!({"ids": [id.0]}));
    s.select_tool("type", ViewInfo::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": start, "caret": end}));
    assert_eq!(s.tool_options()["editing"], json!(id.0));
}

/// The Selection tool with `ids` selected.
fn pick(s: &mut Session, ids: &[NodeId]) {
    s.select_tool("selection", ViewInfo::default()).unwrap();
    if ids.is_empty() {
        run(s, "select.none", json!({}));
    } else {
        run(s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
    }
}

/// The text of `id` in size `size`.
fn sized(s: &Session, id: NodeId, size: f64) -> String {
    obj(s, id).runs.iter().filter(|r| r.style.size == size).map(|r| r.text.as_str()).collect()
}

/// The one step an action records for `command` with `p`, run as the panels run it.
fn recorded(s: &mut Session, command: &str, p: Value) -> Value {
    let start = s.journal.len();
    run(s, command, p);
    let mut steps = s.journal_for_action(start);
    assert_eq!(steps.len(), 1, "{steps:?}");
    let (id, params) = steps.remove(0);
    assert_eq!(id, command);
    params
}

/// The recorded step plays as an action plays it.
fn play(s: &mut Session, command: &str, step: &Value) {
    let steps = json!({"commands": [{"command": command, "params": step}]});
    s.replay("command.batch", &steps).unwrap_or_else(|e| panic!("{command} {step}: {e}"));
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn a_step_on_selected_letters_plays_on_the_letters_selected_then() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "Other line"));
    edit(&mut s, a, 0, 5);
    let step = recorded(&mut s, "text.setRangeStyle", json!({"id": a.0, "start": 0, "end": 5, "typeSelection": true, "size": 30}));
    assert_eq!(step, json!({"typeSelection": true, "size": 30}));
    assert_eq!(sized(&s, a, 30.0), "First");

    // Other letters of the same type.
    run(&mut s, "text.setRangeStyle", json!({"id": a.0, "size": 12}));
    edit(&mut s, a, 6, 11);
    let before = undo_steps(&s);
    play(&mut s, "text.setRangeStyle", &step);
    assert_eq!(sized(&s, a, 30.0), "words");
    assert_eq!(undo_steps(&s), before + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(sized(&s, a, 30.0), "");

    // Letters of other type.
    edit(&mut s, b, 6, 10);
    play(&mut s, "text.setRangeStyle", &step);
    assert_eq!((sized(&s, a, 30.0), sized(&s, b, 30.0)), (String::new(), "line".into()));
}

#[test]
fn a_step_on_selected_letters_plays_on_all_selected_type() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "Other line"));
    edit(&mut s, a, 0, 5);
    let step = recorded(&mut s, "text.setRangeStyle", json!({"id": a.0, "start": 0, "end": 5, "typeSelection": true, "size": 30}));
    pick(&mut s, &[a, b]);
    let before = undo_steps(&s);
    play(&mut s, "text.setRangeStyle", &step);
    assert_eq!((sized(&s, a, 30.0), sized(&s, b, 30.0)), ("First words".into(), "Other line".into()));
    assert_eq!(undo_steps(&s), before + 1);
}

#[test]
fn a_step_on_selected_letters_fails_with_no_type_selected() {
    let mut s = session();
    let a = text(&mut s, 50.0, "First words");
    edit(&mut s, a, 0, 5);
    let step = recorded(&mut s, "text.setRangeStyle", json!({"id": a.0, "start": 0, "end": 5, "typeSelection": true, "size": 30}));
    pick(&mut s, &[]);
    let (runs, before) = (obj(&s, a).runs, undo_steps(&s));
    for command in ["text.setRangeStyle", "text.setFormat"] {
        assert!(s.replay(command, &json!({"typeSelection": true, "underline": true})).is_err(), "{command}");
    }
    assert!(s.replay("text.setRangeStyle", &step).is_err());
    assert_eq!((obj(&s, a).runs, undo_steps(&s)), (runs, before));
}

/// Whole type recorded with the Selection tool, played on selected letters and on other type.
#[test]
fn a_step_on_whole_type_plays_on_the_type_selected_then() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "Other line"));
    pick(&mut s, &[a]);
    let step = recorded(&mut s, "text.setFormat", json!({"ids": [a.0], "typeSelection": true, "underline": true}));
    assert_eq!(step, json!({"typeSelection": true, "underline": true}));
    pick(&mut s, &[b]);
    play(&mut s, "text.setFormat", &step);
    assert_eq!(obj(&s, b).runs.iter().map(|r| r.style.underline).collect::<Vec<_>>(), [true]);
    edit(&mut s, b, 0, 5);
    play(&mut s, "text.setFormat", &json!({"typeSelection": true, "underline": false}));
    let underlined: Vec<_> = obj(&s, b).runs.iter().map(|r| (r.text.clone(), r.style.underline)).collect();
    assert_eq!(underlined, [("Other".to_string(), false), (" line".to_string(), true)]);
}

#[test]
fn a_paragraph_step_plays_on_the_paragraph_with_the_caret() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "One\nTwo"), text(&mut s, 150.0, "Three\nFour"));
    edit(&mut s, a, 1, 1);
    let step = recorded(&mut s, "text.setFormat", json!({"ids": [a.0], "start": 1, "end": 1, "typeSelection": true, "leftIndent": 24}));
    assert_eq!(step, json!({"typeSelection": true, "leftIndent": 24}));
    edit(&mut s, b, 8, 8);
    play(&mut s, "text.setFormat", &step);
    let t = obj(&s, b);
    assert_eq!((t.para_at(0).left_indent, t.para_at(1).left_indent), (0.0, 24.0));
}

#[test]
fn null_character_settings_leave_paragraph_steps_at_the_caret() {
    let mut s = session();
    let a = text(&mut s, 50.0, "One\nTwo");
    run(&mut s, "text.setStyle", json!({"id": a.0, "fill": "#ff0000", "stroke": "#0000ff"}));
    let before = obj(&s, a);
    edit(&mut s, a, 1, 1);
    play(&mut s, "text.setStyle", &json!({"typeSelection": true, "justify": "center", "leading": null, "fill": null, "stroke": null}));
    edit(&mut s, a, 1, 1);
    play(&mut s, "text.setFormat", &json!({"typeSelection": true, "leftIndent": 24, "underline": null}));
    let after = obj(&s, a);
    assert_eq!((after.para_at(0).justify, after.para_at(1).justify), (Justify::Center, before.para_at(1).justify));
    assert_eq!((after.para_at(0).left_indent, after.para_at(1).left_indent), (24.0, 0.0));
    assert_eq!(after.runs, before.runs);

    edit(&mut s, a, 1, 1);
    play(&mut s, "text.setStyle", &json!({"typeSelection": true, "fill": "none", "stroke": "none"}));
    let unpainted: String = obj(&s, a).runs.iter().filter(|r| r.style.fill.is_none() && r.style.stroke.is_none()).map(|r| r.text.as_str()).collect();
    assert_eq!(unpainted, "One\nTwo");
}

/// A switch that only says how a character setting is applied is no character setting.
#[test]
fn modifiers_leave_paragraph_steps_at_the_caret() {
    for modifier in ["keepLineGap", "keepModel"] {
        for on in [false, true] {
            let mut s = session();
            let a = text(&mut s, 50.0, "One\nTwo");
            let before = obj(&s, a).para_at(0).justify;
            edit(&mut s, a, 5, 5);
            play(&mut s, "text.setStyle", &json!({"typeSelection": true, "justify": "center", modifier: on}));
            let t = obj(&s, a);
            assert_eq!((t.para_at(0).justify, t.para_at(1).justify), (before, Justify::Center), "{modifier} {on}");
        }
    }
}

#[test]
fn nonnumeric_kerning_before_is_refused_away_from_the_line_start() {
    let mut s = session();
    let a = text(&mut s, 50.0, "First");
    let (before, undo) = (obj(&s, a).runs, undo_steps(&s));
    for (start, end) in [(2, 2), (1, 3)] {
        edit(&mut s, a, start, end);
        for value in [json!("auto"), json!("optical"), json!(false)] {
            let p = json!({"typeSelection": true, "kerningBefore": value});
            let refused = s.replay("text.setRangeStyle", &p).unwrap_err().to_string();
            assert!(refused.contains("`kerningBefore` must be a number"), "{refused}");
        }
    }
    assert_eq!((obj(&s, a).runs, undo_steps(&s)), (before, undo));
}

/// Kerning at a caret goes to the pair around it, or before the first character of a line.
#[test]
fn a_kerning_step_plays_at_the_caret() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First"), text(&mut s, 100.0, "Other"));
    edit(&mut s, a, 2, 2);
    let step = recorded(&mut s, "text.setRangeStyle", json!({"id": a.0, "start": 1, "end": 2, "typeSelection": true, "kerning": 80}));
    let kerned = |s: &Session| -> Vec<_> {
        obj(s, b)
            .runs
            .iter()
            .filter(|r| r.style.kerning.is_some() || r.style.kerning_before != 0.0)
            .map(|r| (r.text.clone(), r.style.kerning, r.style.kerning_before))
            .collect()
    };
    edit(&mut s, b, 4, 4);
    play(&mut s, "text.setRangeStyle", &step);
    assert_eq!(kerned(&s), [("e".to_string(), Some(80.0), 0.0)]);
    run(&mut s, "edit.undo", json!({}));
    edit(&mut s, b, 0, 0);
    let start = s.journal.len();
    s.replay("text.setRangeStyle", &step).unwrap();
    assert_eq!(kerned(&s), [("O".to_string(), None, 80.0)]);
    let (_, noted) = &s.journal.since(start)[0];
    assert_eq!((&noted["kerningBefore"], noted.get("kerning").filter(|v| !v.is_null())), (&json!(80), None), "{noted}");
}

/// A switch that only says how a setting is applied, and a null setting, leave kerning at the caret.
#[test]
fn modifiers_and_nulls_leave_a_kerning_step_at_the_caret() {
    for (key, value) in [("keepLineGap", json!(false)), ("keepLineGap", json!(true)), ("keepSame", json!(false)), ("size", json!(null))] {
        let mut s = session();
        let a = text(&mut s, 50.0, "ABCD");
        edit(&mut s, a, 2, 2);
        play(&mut s, "text.setRangeStyle", &json!({"typeSelection": true, "kerning": 20, (key): value}));
        let kerned: String = obj(&s, a).runs.iter().filter(|r| r.style.kerning == Some(20.0)).map(|r| r.text.as_str()).collect();
        assert_eq!(kerned, "B", "{key} {value}");
    }
    // A modifier alone is no kerning: the size goes to the whole frame.
    let mut s = session();
    let a = text(&mut s, 50.0, "ABCD");
    edit(&mut s, a, 2, 2);
    play(&mut s, "text.setRangeStyle", &json!({"typeSelection": true, "size": 30, "keepLineGap": true}));
    assert_eq!(sized(&s, a, 30.0), "ABCD");
}

/// The Type tool's Alt+arrow and Tab keys record a step for the text selected when it plays.
#[test]
fn steps_from_the_type_tools_keys_play_on_the_selection() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "One\nTwo"));
    run(&mut s, "text.setFormat", json!({"ids": [a.0, b.0], "list": "bullet"}));
    let pressed = |s: &mut Session, key, mods| {
        let start = s.journal.len();
        s.tool_key(key, mods, ViewInfo::default()).unwrap();
        let steps = s.journal_for_action(start);
        assert_eq!(steps.len(), 1, "{steps:?}");
        steps[0].clone()
    };
    edit(&mut s, a, 0, 5);
    let (command, tracking) = pressed(&mut s, ToolKey::Right, Mods { alt: true, ..Default::default() });
    assert_eq!((command.as_str(), &tracking), ("type.step", &json!({"typeSelection": true, "attribute": "tracking", "by": 1.0})));
    edit(&mut s, a, 0, 0);
    let (command, level) = pressed(&mut s, ToolKey::Tab, Mods::default());
    assert_eq!((command.as_str(), &level), ("text.setFormat", &json!({"typeSelection": true, "listLevel": 2})));

    let untouched = obj(&s, a);
    edit(&mut s, b, 4, 7);
    play(&mut s, "type.step", &tracking);
    let tracked: Vec<_> = obj(&s, b).runs.iter().map(|r| (r.text.clone(), r.style.tracking > 0.0)).collect();
    assert_eq!(tracked, [("One\n".to_string(), false), ("Two".to_string(), true)]);
    edit(&mut s, b, 4, 4);
    play(&mut s, "text.setFormat", &level);
    let levels: Vec<_> = (0..2).map(|i| obj(&s, b).para_at(i).list.map(|list| list.depth())).collect();
    assert_eq!(levels, [Some(1), Some(2)]);
    assert_eq!(obj(&s, a), untouched);
}

fn threaded_story(s: &mut Session) -> (NodeId, NodeId) {
    let story = "Words that run on from the first frame into the second one, line after line, until they end there.";
    let a = NodeId(
        run(s, "text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 40}}))["id"].as_u64().unwrap(),
    );
    let b = NodeId(run(s, "shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 200}))["id"].as_u64().unwrap());
    pick(s, &[a, b]);
    run(s, "text.thread.create", json!({}));
    (a, b)
}

/// After Select All in a threaded story, and with one of its frames selected, a step styles every frame.
#[test]
fn a_step_plays_on_every_frame_of_a_story() {
    let mut s = session();
    let (a, b) = threaded_story(&mut s);
    let c = text(&mut s, 400.0, "Alone");
    edit(&mut s, c, 0, 2);
    let step = recorded(&mut s, "text.setRangeStyle", json!({"id": c.0, "start": 0, "end": 2, "typeSelection": true, "tracking": 40}));
    let all_tracked =
        |s: &Session, by: f64| [a, b].iter().all(|id| !obj(s, *id).runs.is_empty() && obj(s, *id).runs.iter().all(|r| r.style.tracking == by));
    assert!(all_tracked(&s, 0.0));
    pick(&mut s, &[b]);
    play(&mut s, "text.setRangeStyle", &step);
    assert!(all_tracked(&s, 40.0));
    run(&mut s, "edit.undo", json!({}));
    edit(&mut s, a, 0, 0);
    run(&mut s, "select.all", json!({}));
    assert_eq!(s.tool_options()["story"], json!([a.0, b.0]));
    play(&mut s, "text.setRangeStyle", &step);
    assert!(all_tracked(&s, 40.0));
}

#[test]
fn story_false_takes_the_selection_and_records_the_story() {
    let mut s = session();
    let (a, b) = threaded_story(&mut s);
    let c = text(&mut s, 400.0, "Alone");
    let p = json!({"typeSelection": true, "story": false, "underline": true});
    let runs = |s: &Session| [obj(s, a).runs, obj(s, b).runs];
    for editing in [true, false] {
        if editing {
            edit(&mut s, a, 0, 0);
            run(&mut s, "select.all", json!({}));
            assert_eq!(s.tool_options()["story"], json!([a.0, b.0]));
        } else {
            pick(&mut s, &[b]);
        }
        let start = s.journal.len();
        s.replay("text.setRangeStyle", &p).unwrap();
        let (_, noted) = s.journal.since(start)[0].clone();
        if editing {
            assert_eq!((noted["id"].as_u64(), noted["story"].as_bool()), (Some(a.0), Some(true)));
        } else {
            assert_eq!(noted["selectedText"], json!({"ids": [a.0, b.0]}));
        }
        let styled = runs(&s);
        assert_eq!([styled[0].is_empty(), styled[1].is_empty()], [false, false]);
        assert_eq!(styled.iter().flatten().filter(|r| !r.style.underline).count(), 0);
        run(&mut s, "edit.undo", json!({}));
        pick(&mut s, &[c]);
        let untouched = obj(&s, c).runs;
        s.replay("text.setRangeStyle", &noted).unwrap();
        assert_eq!(runs(&s), styled);
        assert_eq!(obj(&s, c).runs, untouched);
        run(&mut s, "edit.undo", json!({}));
    }
}

#[test]
fn story_false_takes_the_selected_characters() {
    let mut s = session();
    let a = text(&mut s, 50.0, "First words");
    edit(&mut s, a, 6, 11);
    run(&mut s, "text.setRangeStyle", json!({"typeSelection": true, "story": false, "size": 30}));
    assert_eq!(sized(&s, a, 30.0), "words");
}

/// The commands beside the Character and Paragraph panels' take the live selection the same way.
#[test]
fn styles_ruby_tabs_and_glyph_steps_play_on_the_selection() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "Other line"));
    run(&mut s, "charStyle.new", json!({"name": "Loud", "attrs": {"size": 30.0}}));
    run(&mut s, "paraStyle.new", json!({"name": "Head", "attrs": {"justify": "Center"}}));
    let range = |p: Value| {
        let mut p = p;
        p["id"] = json!(a.0);
        p["start"] = json!(0);
        p["end"] = json!(5);
        p["typeSelection"] = json!(true);
        p
    };
    edit(&mut s, a, 0, 5);
    let steps: Vec<(&str, Value)> = [
        ("charStyle.apply", json!({"name": "Loud"})),
        ("paraStyle.apply", json!({"name": "Head"})),
        ("type.ruby", json!({"text": "note"})),
        ("text.tabs.set", json!({"stops": [{"position": 72}]})),
    ]
    .into_iter()
    .map(|(command, p)| (command, recorded(&mut s, command, range(p))))
    .collect();
    let untouched = obj(&s, a);
    edit(&mut s, b, 6, 10);
    for (command, step) in &steps {
        for key in ["id", "ids", "start", "end"] {
            assert_eq!(step.get(key), None, "{command} {key}");
        }
        play(&mut s, command, step);
    }
    let t = obj(&s, b);
    assert_eq!(
        t.runs.iter().map(|r| (r.text.as_str(), r.style.style_name.as_deref())).collect::<Vec<_>>(),
        [("Other ", None), ("line", Some("Loud"))]
    );
    assert_eq!(t.para_at(0).justify, Justify::Center);
    assert_eq!(t.para_at(0).tabs.len(), 1);
    assert_eq!(t.ruby.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), [(6, 10)]);
    assert_eq!(obj(&s, a), untouched);
}

#[test]
fn a_journal_replay_samples_the_same_text_for_a_style() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First"), text(&mut s, 100.0, "Other"));
    run(&mut s, "text.setRangeStyle", json!({"id": b.0, "size": 30}));
    run(&mut s, "text.setFormat", json!({"ids": [b.0], "leftIndent": 24}));
    for (kind, key, value) in [("charStyle", "size", 30.0), ("paraStyle", "left_indent", 24.0)] {
        let new = format!("{kind}.new");
        let list = format!("{kind}.list");
        run(&mut s, &new, json!({"name": "Redefined", "id": a.0}));
        for (command, name, index) in [(new, "Sampled", 2), (format!("{kind}.redefine"), "Redefined", 1)] {
            pick(&mut s, &[b, a]);
            let start = s.journal.len();
            s.replay(&command, &json!({"name": name, "typeSelection": true})).unwrap();
            let (_, noted) = s.journal.since(start)[0].clone();
            assert_eq!(noted["id"], json!(b.0), "{command}");
            assert_eq!(noted.get("ids"), None, "{command}");
            let attrs = run(&mut s, &list, json!({}))["styles"][index]["attrs"].clone();
            assert_eq!(attrs[key].as_f64(), Some(value), "{command}");

            run(&mut s, "edit.undo", json!({}));
            pick(&mut s, &[a]);
            s.replay(&command, &noted).unwrap();
            assert_eq!(run(&mut s, &list, json!({}))["styles"][index]["attrs"], attrs, "{command}");
        }
    }
}

/// A replay of the journal changes the same text, whatever is selected.
#[test]
fn a_journal_replay_changes_the_recorded_text() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "Other line"));
    edit(&mut s, a, 0, 5);
    run(&mut s, "text.setRangeStyle", json!({"id": a.0, "start": 0, "end": 5, "typeSelection": true, "size": 30}));
    edit(&mut s, b, 6, 10);
    play(&mut s, "text.setRangeStyle", &json!({"typeSelection": true, "size": 40}));
    s.replay("text.setRangeStyle", &json!({"underline": true})).unwrap();
    let mut r = Session::new();
    for (id, p) in s.journal.since(0) {
        r.replay(id, p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
    }
    assert_eq!((sized(&s, a, 30.0), sized(&s, b, 40.0)), ("First".into(), "line".into()));
    assert_eq!((obj(&r, a).runs, obj(&r, b).runs), (obj(&s, a).runs, obj(&s, b).runs));
    let underlined: String = obj(&s, b).runs.iter().filter(|r| r.style.underline).map(|r| r.text.as_str()).collect();
    assert_eq!(underlined, "line", "without a target the command takes the selected letters");
}

/// The journal names all the type a step changed, for a replay with other type selected.
#[test]
fn a_journal_replay_of_a_step_on_whole_type_changes_the_same_type() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "Other line"));
    pick(&mut s, &[a, b]);
    let start = s.journal.len();
    s.replay("text.setRangeStyle", &json!({"typeSelection": true, "size": 30})).unwrap();
    let (_, noted) = s.journal.since(start)[0].clone();
    assert_eq!(noted["selectedText"], json!({"ids": [a.0, b.0]}));
    assert_eq!(s.journal_for_action(start)[0].1, json!({"typeSelection": true, "size": 30}));
    run(&mut s, "edit.undo", json!({}));
    pick(&mut s, &[]);
    s.replay("text.setRangeStyle", &noted).unwrap();
    assert_eq!((sized(&s, a, 30.0), sized(&s, b, 30.0)), ("First words".into(), "Other line".into()));
    for wrong in [json!(4), json!({"id": a.0}), json!({"ids": [a.0], "start": 0})] {
        assert!(s.replay("text.setRangeStyle", &json!({"selectedText": wrong, "size": 20})).is_err(), "{wrong}");
    }
}

#[test]
fn an_empty_recorded_frame_list_is_a_bad_shape() {
    let mut s = session();
    let a = text(&mut s, 50.0, "First");
    pick(&mut s, &[a]);
    let refused = |s: &mut Session, selected| s.replay("text.setRangeStyle", &json!({"selectedText": selected, "size": 20})).unwrap_err().to_string();
    assert_eq!(refused(&mut s, json!({"ids": []})), refused(&mut s, json!({"id": a.0})));
    assert_eq!(sized(&s, a, 20.0), "");
}

/// A new reading needs characters: at a caret in a reading, the step fails and the reading stays.
#[test]
fn a_ruby_step_at_a_caret_keeps_the_reading_there() {
    let mut s = session();
    let a = text(&mut s, 50.0, "First words");
    edit(&mut s, a, 0, 5);
    let step = recorded(&mut s, "type.ruby", json!({"id": a.0, "start": 0, "end": 5, "typeSelection": true, "text": "note"}));
    edit(&mut s, a, 2, 2);
    let before = obj(&s, a);
    assert!(s.replay("type.ruby", &step).is_err());
    assert_eq!(obj(&s, a), before);
    assert_eq!(before.ruby.len(), 1);
    s.replay("type.ruby", &json!({"typeSelection": true, "remove": true})).unwrap();
    assert_eq!(obj(&s, a).ruby.len(), 0);
}

/// A glyph is chosen for one character, so its step needs the Type tool in the text.
#[test]
fn a_glyph_step_needs_the_type_tool() {
    let mut s = session();
    let a = text(&mut s, 50.0, "First words");
    pick(&mut s, &[a]);
    let step = json!({"typeSelection": true, "gid": 5});
    let refused = s.replay("text.setGlyphAlternate", &step).unwrap_err().to_string();
    assert!(refused.contains("select characters with the Type tool first"), "{refused}");
    // A glyph that a feature draws goes on the character before the caret, or the first of a range.
    let feature = json!({"typeSelection": true, "glyphAlternate": null, "featureChanges": ["salt"]});
    assert!(s.replay("text.setRangeStyle", &feature).is_err());
    for (at, drawn) in [((3, 3), "r"), ((6, 11), "rw")] {
        edit(&mut s, a, at.0, at.1);
        s.replay("text.setRangeStyle", &feature).unwrap();
        let salted: String = obj(&s, a).runs.iter().filter(|r| r.style.features.iter().any(|f| f == "salt")).map(|r| r.text.as_str()).collect();
        assert_eq!(salted, drawn);
    }
    edit(&mut s, a, 0, 0);
    for (command, step) in [("text.setGlyphAlternate", &step), ("text.setRangeStyle", &feature)] {
        assert!(s.replay(command, step).is_err(), "{command}: no character comes before the caret");
    }
}

#[test]
fn a_glyph_step_keeps_its_span_around_the_picked_character() {
    let mut s = session();
    let (a, b, c) = (text(&mut s, 50.0, "xé中🙂y"), text(&mut s, 100.0, "xä界🙃y"), text(&mut s, 150.0, "é"));
    edit(&mut s, a, 0, 1);
    let step = recorded(
        &mut s,
        "text.setRangeStyle",
        json!({"id": a.0, "start": 1, "end": 10, "typeSelection": true, "glyphAlternate": null, "glyphSpan": [1, 1], "size": 30}),
    );
    assert_eq!(step, json!({"typeSelection": true, "glyphAlternate": null, "glyphSpan": [1, 1], "size": 30}));
    assert_eq!(sized(&s, a, 30.0), "é中🙂");

    edit(&mut s, b, 6, 6);
    let start = s.journal.len();
    s.replay("text.setRangeStyle", &step).unwrap();
    assert_eq!(sized(&s, b, 30.0), "ä界🙃");
    let (_, noted) = s.journal.since(start)[0].clone();
    assert_eq!((&noted["id"], &noted["start"], &noted["end"]), (&json!(b.0), &json!(1), &json!(10)));
    run(&mut s, "edit.undo", json!({}));
    edit(&mut s, c, 0, 2);
    s.replay("text.setRangeStyle", &noted).unwrap();
    assert_eq!((sized(&s, b, 30.0).as_str(), sized(&s, c, 30.0).as_str()), ("ä界🙃", ""));
    play(&mut s, "text.setRangeStyle", &step);
    assert_eq!(sized(&s, c, 30.0), "é");
}

#[test]
fn a_glyph_span_takes_two_non_negative_integers() {
    let mut s = session();
    let a = text(&mut s, 50.0, "First");
    edit(&mut s, a, 1, 2);
    for span in [json!(null), json!(2), json!([1]), json!([0, 0, 0]), json!([-1, 0]), json!([0, 1.5]), json!([0, "1"])] {
        let step = json!({"typeSelection": true, "glyphAlternate": null, "glyphSpan": span, "size": 30});
        let refused = s.replay("text.setRangeStyle", &step).unwrap_err().to_string();
        assert!(refused.contains("`glyphSpan`"), "{refused}");
        let mut named = step;
        named["id"] = json!(a.0);
        named["start"] = json!(1);
        named["end"] = json!(2);
        let refused = s.execute("text.setRangeStyle", &named).unwrap_err().to_string();
        assert!(refused.contains("`glyphSpan`"), "{refused}");
    }
    assert_eq!(sized(&s, a, 30.0), "");
    let refused = s.execute("text.newTypeStyle", &json!({"glyphSpan": [1, 1]})).unwrap_err().to_string();
    assert!(refused.contains("`glyphSpan` is not a character setting for new type"), "{refused}");
}

/// Auto and Optical recorded at the start of a line, where they set no space, are kept for another caret.
#[test]
fn auto_and_optical_kerning_at_the_start_of_a_line_play_inside_it() {
    let mut s = session();
    let a = text(&mut s, 50.0, "First");
    run(&mut s, "text.setRangeStyle", json!({"id": a.0, "kerning": 60}));
    for (caret, mode, letter) in [(3, "optical", "r"), (2, "auto", "i")] {
        // As the Kerning field sends it, and as the command finds the caret itself.
        let sent = json!({"id": a.0, "start": 0, "end": 1, "typeSelection": true, "kerningBefore": 0, "caretKerning": mode});
        for p in [sent, json!({"typeSelection": true, "kerning": mode})] {
            edit(&mut s, a, 0, 0);
            run(&mut s, "text.setRangeStyle", json!({"id": a.0, "start": 0, "end": 1, "kerningBefore": 50}));
            let step = recorded(&mut s, "text.setRangeStyle", p);
            assert_eq!(step, json!({"typeSelection": true, "kerning": mode}));
            assert_eq!(obj(&s, a).runs[0].style.kerning_before, 0.0);
            edit(&mut s, a, caret, caret);
            s.replay("text.setRangeStyle", &step).unwrap();
            let kerned = obj(&s, a).runs.iter().find(|r| r.text.contains(letter)).map(|r| (r.style.kerning, r.style.optical_kerning));
            assert_eq!(kerned, Some((None, mode == "optical")), "{mode}");
        }
    }
    edit(&mut s, a, 0, 0);
    assert!(s.replay("text.setRangeStyle", &json!({"typeSelection": true, "kerning": "optcal"})).is_err());
    for mode in [json!("optcal"), json!(0)] {
        let named = json!({"id": a.0, "start": 0, "end": 1, "typeSelection": true, "kerningBefore": 0, "caretKerning": mode});
        let refused = s.execute("text.setRangeStyle", &named).unwrap_err().to_string();
        assert!(refused.contains("`caretKerning`"), "{refused}");
    }
}

/// Change Case plays on the characters selected then, else on every frame of the selected story.
#[test]
fn a_change_case_step_plays_on_the_selection() {
    let mut s = session();
    let story = "words that run on from the first frame into the second one, line after line, until they end there.";
    let a = NodeId(
        run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 40}}))["id"]
            .as_u64()
            .unwrap(),
    );
    let b = NodeId(run(&mut s, "shape.rectangle", json!({"x": 200, "y": 10, "width": 250, "height": 200}))["id"].as_u64().unwrap());
    pick(&mut s, &[a, b]);
    run(&mut s, "text.thread.create", json!({}));
    let c = text(&mut s, 400.0, "alone here");
    edit(&mut s, c, 0, 5);
    let step = recorded(&mut s, "type.changeCase", json!({"id": c.0, "start": 0, "end": 5, "typeSelection": true, "case": "upper"}));
    assert_eq!(step, json!({"typeSelection": true, "case": "upper"}));
    edit(&mut s, c, 6, 10);
    play(&mut s, "type.changeCase", &step);
    assert_eq!(obj(&s, c).plain_text(), "ALONE HERE");
    pick(&mut s, &[b]);
    play(&mut s, "type.changeCase", &step);
    let whole = format!("{}{}", obj(&s, a).plain_text(), obj(&s, b).plain_text());
    assert!(!whole.contains(char::is_lowercase) && whole.starts_with("WORDS") && whole.ends_with("THERE."), "{whole}");
}

/// A step that names its text without the mark, as a script or an action saved earlier does, keeps it.
#[test]
fn a_step_with_an_explicit_range_keeps_it() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "Other line"));
    edit(&mut s, b, 0, 5);
    let named = json!({"id": a.0, "start": 6, "end": 11, "size": 30});
    let step = recorded(&mut s, "text.setRangeStyle", named.clone());
    assert_eq!(step, named);
    run(&mut s, "text.setRangeStyle", json!({"id": a.0, "size": 12}));
    play(&mut s, "text.setRangeStyle", &step);
    assert_eq!((sized(&s, a, 30.0), sized(&s, b, 30.0)), ("words".into(), String::new()));
}

#[test]
fn action_studio_plays_a_step_on_the_letters_selected_then() {
    let mut s = session();
    let (a, b) = (text(&mut s, 50.0, "First words"), text(&mut s, 100.0, "Other line"));
    edit(&mut s, a, 0, 5);
    run(&mut s, "actionStudio.setRecording", json!({"paused": false}));
    run(&mut s, "text.setRangeStyle", json!({"id": a.0, "start": 0, "end": 5, "typeSelection": true, "size": 30}));
    run(&mut s, "actionStudio.setRecording", json!({"paused": true}));
    let entry = s.doc().unwrap().action_studio.nodes.last().unwrap().id();
    pick(&mut s, &[]);
    assert!(cmd::actionstudio::play_off_reason(&s, entry).is_some());
    edit(&mut s, b, 6, 10);
    assert_eq!(cmd::actionstudio::play_off_reason(&s, entry), None);
    run(&mut s, "actionStudio.play", json!({"id": entry}));
    assert_eq!((sized(&s, a, 30.0), sized(&s, b, 30.0)), ("First".into(), "line".into()));
}

/// Runs `steps` while the Action Studio list records, and groups their entries.
fn studio_group(s: &mut Session, steps: impl FnOnce(&mut Session)) -> u64 {
    run(s, "actionStudio.setRecording", json!({"paused": false}));
    steps(s);
    run(s, "actionStudio.setRecording", json!({"paused": true}));
    let entries: Vec<u64> = s.doc().unwrap().action_studio.nodes.iter().map(|node| node.id()).collect();
    for entry in &entries[1..] {
        run(s, "actionStudio.group", json!({"id": entry, "target": entries[0]}));
    }
    let nodes = &s.doc().unwrap().action_studio.nodes;
    assert_eq!(nodes.len(), 1);
    nodes[0].id()
}

/// Plays `group` with the Selection tool and nothing selected → the type it made.
fn played_type(s: &mut Session, group: u64) -> NodeId {
    pick(s, &[]);
    let next = s.doc().unwrap().doc.peek_next_id();
    run(s, "actionStudio.play", json!({"id": group}));
    let made = NodeId(next);
    assert!(matches!(s.doc().unwrap().doc.node(made).map(|node| &node.kind), Some(NodeKind::Text(_))));
    made
}

fn first_word_in_30(id: NodeId) -> Value {
    json!({"id": id.0, "start": 0, "end": 5, "typeSelection": true, "size": 30})
}

#[test]
fn an_action_studio_group_formats_the_letters_of_the_type_it_makes() {
    let mut s = session();
    let mut first = NodeId(0);
    let group = studio_group(&mut s, |s| {
        first = text(s, 50.0, "First words");
        run(s, "text.setRangeStyle", first_word_in_30(first));
    });
    run(&mut s, "text.setRangeStyle", json!({"id": first.0, "size": 12}));
    let made = played_type(&mut s, group);
    assert_eq!((sized(&s, made, 30.0), sized(&s, first, 30.0)), ("First".into(), String::new()));

    // The format step alone makes no type: it takes the type that is selected.
    let Some(vectorcraft_doc::LiveNode::Group(entries)) = s.doc().unwrap().action_studio.nodes.first().cloned() else { panic!("no group") };
    let b = text(&mut s, 200.0, "Other line");
    pick(&mut s, &[b]);
    let format = entries.children.iter().find(|entry| entry.command == "text.setRangeStyle").unwrap().id;
    run(&mut s, "actionStudio.play", json!({"id": format}));
    assert_eq!((sized(&s, b, 30.0), sized(&s, first, 30.0)), ("Other line".into(), String::new()));
}

/// Type from a preview that is kept is the entry's as well.
#[test]
fn an_action_studio_group_formats_the_type_a_kept_preview_made() {
    let mut s = session();
    let mut first = NodeId(0);
    let group = studio_group(&mut s, |s| {
        s.begin_interaction("Type").unwrap();
        let made = s.preview("text.create", &json!({"x": 20, "y": 50, "text": "First words", "size": 12})).unwrap();
        s.commit_interaction().unwrap();
        first = NodeId(made["id"].as_u64().unwrap());
        run(s, "text.setRangeStyle", first_word_in_30(first));
    });
    run(&mut s, "text.setRangeStyle", json!({"id": first.0, "size": 12}));
    let made = played_type(&mut s, group);
    assert_eq!((sized(&s, made, 30.0), sized(&s, first, 30.0)), ("First".into(), String::new()));
}

#[test]
fn an_action_studio_group_formats_the_type_a_batch_made() {
    let mut s = session();
    let mut second = NodeId(0);
    let group = studio_group(&mut s, |s| {
        let line = |y: f64, text: &str| json!({"command": "text.create", "params": {"x": 20, "y": y, "text": text, "size": 12}});
        let made = run(s, "command.batch", json!({"commands": [line(50.0, "Other line"), line(100.0, "First words")]}));
        second = NodeId(made["results"][1]["id"].as_u64().unwrap());
        run(s, "text.setRangeStyle", first_word_in_30(second));
    });
    run(&mut s, "text.setRangeStyle", json!({"id": second.0, "size": 12}));
    let other = played_type(&mut s, group);
    let sizes: Vec<String> = [other.0, other.0 + 1].map(|id| sized(&s, NodeId(id), 30.0)).into();
    assert_eq!(sizes, ["", "First"]);
    assert_eq!(sized(&s, second, 30.0), "");
}

/// One batch can make type and format it, and the group plays the same each time.
#[test]
fn an_action_studio_batch_formats_the_letters_of_the_type_it_makes() {
    let mut s = session();
    let next = s.doc().unwrap().doc.peek_next_id();
    let line = |y: f64, text: &str| json!({"command": "text.create", "params": {"x": 20, "y": y, "text": text, "size": 12}});
    let group = studio_group(&mut s, |s| {
        let format = json!({"command": "text.setRangeStyle", "params": first_word_in_30(NodeId(next))});
        run(s, "command.batch", json!({"commands": [line(50.0, "First words"), format, line(100.0, "Other line")]}));
        run(s, "text.setRangeStyle", json!({"id": next + 1, "start": 0, "end": 5, "typeSelection": true, "size": 40}));
    });
    assert_eq!(sized(&s, NodeId(next), 30.0), "First");
    for _ in 0..2 {
        let first = played_type(&mut s, group);
        let other = NodeId(first.0 + 1);
        assert_eq!((sized(&s, first, 30.0), sized(&s, first, 40.0)), ("First".into(), String::new()));
        assert_eq!((sized(&s, other, 30.0), sized(&s, other, 40.0)), (String::new(), "Other".into()));
    }
}

/// A batch that starts with an Undo keeps what its later steps make, for the steps after them. The Undo makes nothing.
#[test]
fn an_action_studio_batch_with_an_undo_keeps_the_type_its_other_steps_make() {
    let mut s = session();
    // The type made after the Undo takes the id of the type that it takes back.
    let id = text(&mut s, 50.0, "Taken back");
    let entry = studio_group(&mut s, |s| {
        let undo = json!({"command": "edit.undo", "params": {}});
        let create = json!({"command": "text.create", "params": {"x": 20, "y": 50, "text": "First words", "size": 12}});
        let format = json!({"command": "text.setRangeStyle", "params": first_word_in_30(id)});
        run(s, "command.batch", json!({"commands": [undo, create, format]}));
    });
    assert_eq!((obj(&s, id).plain_text().as_str(), sized(&s, id, 30.0).as_str()), ("First words", "First"));
    let made = &s.doc().unwrap().action_studio.find_entry(entry).unwrap().made;
    assert_eq!(made.iter().map(|made| (made.step, made.roots.as_slice())).collect::<Vec<_>>(), [(Some(1), &[id.0][..])]);
}

/// Undo and Redo leave the list alone: the group formats the same letters after each of them.
#[test]
fn an_action_studio_group_plays_the_same_after_undo_and_redo() {
    let mut s = session();
    let mut first = NodeId(0);
    let group = studio_group(&mut s, |s| {
        first = text(s, 50.0, "First words");
        run(s, "text.setRangeStyle", first_word_in_30(first));
    });
    let plays = |s: &mut Session| {
        let made = played_type(s, group);
        assert_eq!(sized(s, made, 30.0), "First");
        made
    };
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.node(first).is_none());
    run(&mut s, "edit.redo", json!({}));
    run(&mut s, "edit.redo", json!({}));
    let second = plays(&mut s);
    assert_ne!(second, first);
    for _ in 0..3 {
        run(&mut s, "edit.undo", json!({}));
    }
    // The type that the group makes has the id of the type taken back.
    assert_eq!(plays(&mut s), first);
    assert_eq!(plays(&mut s), second);
}

/// Type that Redo brings back is the type its entry made, also for a step recorded since.
#[test]
fn an_action_studio_group_formats_type_brought_back_by_redo() {
    let mut s = session();
    let group = studio_group(&mut s, |s| {
        let first = text(s, 50.0, "First words");
        run(s, "edit.undo", json!({}));
        run(s, "edit.redo", json!({}));
        run(s, "text.setRangeStyle", first_word_in_30(first));
    });
    let made = played_type(&mut s, group);
    assert_eq!(sized(&s, made, 30.0), "First");
}

/// Two entries that made type with one id, an Undo between them, each keep the steps recorded after them.
#[test]
fn action_studio_steps_format_the_type_of_their_own_time() {
    let mut s = session();
    let group = studio_group(&mut s, |s| {
        let undone = text(s, 50.0, "First words");
        run(s, "text.setRangeStyle", first_word_in_30(undone));
        run(s, "edit.undo", json!({}));
        run(s, "edit.undo", json!({}));
        let later = text(s, 100.0, "Other line");
        assert_eq!(later, undone);
        run(s, "text.setRangeStyle", json!({"id": later.0, "start": 0, "end": 5, "typeSelection": true, "size": 40}));
    });
    let steps = run(&mut s, "actionStudio.steps", json!({"id": group}));
    let named: Vec<&Value> = [1, 3].map(|n| &steps["steps"][n]["params"]["pickedArt"]["/id"]).into();
    assert!(named.iter().all(|mark| mark.is_string()) && named[0] != named[1], "{named:?}");
    let first = played_type(&mut s, group);
    let other = NodeId(first.0 + 1);
    assert_eq!((sized(&s, first, 30.0), sized(&s, first, 40.0)), ("First".into(), String::new()));
    assert_eq!((sized(&s, other, 30.0), sized(&s, other, 40.0)), (String::new(), "Other".into()));
}

/// After an Undo, other type can get the id of the type an entry made.
#[test]
fn an_action_studio_group_does_not_take_undone_type_for_later_type() {
    let mut s = session();
    let group = studio_group(&mut s, |s| {
        let undone = text(s, 50.0, "First words");
        run(s, "actionStudio.setRecording", json!({"paused": true}));
        run(s, "edit.undo", json!({}));
        let later = text(s, 100.0, "Other line");
        assert_eq!(later, undone);
        run(s, "actionStudio.setRecording", json!({"paused": false}));
        run(s, "text.setRangeStyle", first_word_in_30(later));
    });
    let steps = run(&mut s, "actionStudio.steps", json!({"id": group}));
    assert_eq!(steps["steps"][1]["params"], json!({"typeSelection": true, "size": 30}));
}

#[test]
fn action_studio_can_make_styles_with_no_type_selected() {
    let mut s = session();
    pick(&mut s, &[]);
    for (command, list, attrs) in
        [("charStyle.new", "charStyle.list", json!({"size": 30})), ("paraStyle.new", "paraStyle.list", json!({"left_indent": 24}))]
    {
        run(&mut s, "actionStudio.setRecording", json!({"paused": false}));
        run(&mut s, command, json!({"typeSelection": true, "attrs": attrs}));
        run(&mut s, "actionStudio.setRecording", json!({"paused": true}));
        let entry = s.doc().unwrap().action_studio.nodes.last().unwrap().id();
        assert_eq!(cmd::actionstudio::play_off_reason(&s, entry), None, "{command}");
        run(&mut s, "actionStudio.play", json!({"id": entry}));
        let styles = run(&mut s, list, json!({}));
        assert_eq!(styles["styles"].as_array().unwrap().len(), 3, "{command}");
        assert_eq!(styles["styles"][2]["attrs"], styles["styles"][1]["attrs"], "{command}");
    }
}
