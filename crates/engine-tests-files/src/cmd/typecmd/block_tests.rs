//! Dynamic Text's Block for area type: `type.dynamicText`, Area Type Options › Block and the refit
//! after edits.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, TextKind, TextObject};

use crate::Session;

include!("../../../../engine/src/tests/support/cmd/typecmd/block_tests.rs");

#[test]
fn editing_a_character_style_keeps_manual_leading_when_block_has_no_room() {
    for command in ["charStyle.setAttrs", "charStyle.edit"] {
        for manual_leading in [42.0, 12.0] {
            let mut s = session();
            let id = area(&mut s, 50.0, 400.0, "Inset");
            s.execute("text.areaOptions", &json!({"inset": 30})).unwrap();
            s.execute("charStyle.new", &json!({"name": "Body", "attrs": {"leading": 30}})).unwrap();
            s.execute("charStyle.apply", &json!({"name": "Body", "id": id})).unwrap();
            s.execute("text.setStyle", &json!({"ids": [id], "leading": manual_leading})).unwrap();
            s.execute("type.dynamicText", &json!({"ids": [id], "on": true})).unwrap();
            assert_eq!(text(&s, id).runs[0].style.leading, Some(manual_leading));
            let params = if command == "charStyle.edit" {
                json!({"name": "Body", "to": "Body", "attrs": {"leading": 60}})
            } else {
                json!({"name": "Body", "attrs": {"leading": 60}})
            };
            s.execute(command, &params).unwrap();
            assert_eq!(text(&s, id).runs[0].style.leading, Some(manual_leading), "{command}: {manual_leading}");
        }
    }
}

#[test]
fn block_turns_off_keeping_its_sizes_and_records_nothing_when_nothing_changes() {
    let mut s = session();
    // The tab goes to a stop that stays where it is as the size changes.
    let id = area(&mut s, 300.0, 400.0, "Fit me\nand\tme too");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let fitted = text(&s, id).runs;
    let laid = lines(&text(&s, id));
    assert_eq!(laid.iter().map(|l| l.0).collect::<Vec<_>>(), vec![0, 7], "{laid:?}");
    assert!(laid.iter().all(|l| l.1 <= l.2 + 0.01 && l.1 > l.2 * 0.95), "each line fills its room: {laid:?}");
    let n = undo_len(&s);
    assert_eq!(s.execute("type.dynamicText", &json!({"on": true})).unwrap()["on"], true);
    assert_eq!(undo_len(&s), n, "already on: no undo step");
    let r = s.execute("type.dynamicText", &json!({})).unwrap();
    assert_eq!(r["on"], false);
    assert_eq!(undo_len(&s), n + 1);
    let t = text(&s, id);
    assert!(!t.dynamic_text);
    assert_eq!(t.runs, fitted, "off keeps the sizes it was drawn at");
    // Edits no longer fit the lines.
    s.execute("text.areaOptions", &json!({"width": 100})).unwrap();
    assert_eq!(text(&s, id).runs, fitted);
    assert_eq!(s.execute("type.dynamicText", &json!({"on": false})).unwrap()["on"], false);
    assert_eq!(undo_len(&s), n + 2, "already off: no undo step");
}

#[test]
fn convert_to_point_type_turns_block_off_keeping_its_sizes() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "BIG\na much longer second line");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let sizes = |t: &TextObject| t.runs.iter().map(|r| (r.text.clone(), r.style.size, r.style.leading)).collect::<Vec<_>>();
    let fitted = sizes(&text(&s, id));
    let n = undo_len(&s);
    s.execute("type.convertToPointType", &json!({})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "one undo step");
    let t = text(&s, id);
    assert!(matches!(t.kind, TextKind::Point));
    assert!(!t.dynamic_text, "point type has Dynamic Text off");
    assert_eq!(sizes(&t), fitted, "point type keeps the sizes Block set");
    assert!(serde_json::to_value(&t).unwrap().get("dynamicText").is_none(), "saved without dynamicText");
    // Back to area type, the frame is not refitted: Block stays off.
    s.execute("type.convertToAreaType", &json!({})).unwrap();
    let t = text(&s, id);
    assert!(matches!(t.kind, TextKind::Area { .. }));
    assert!(!t.dynamic_text, "Block does not come on again");
    assert_eq!(sizes(&t), fitted);
    // Undo gives the Block frame back.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let t = text(&s, id);
    assert!(t.dynamic_text && matches!(t.kind, TextKind::Area { .. }));
    assert_eq!(sizes(&t), fitted);
}

#[test]
fn bad_params_and_other_type_are_refused() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "Fit me");
    for bad in [
        json!({"on": "yes"}),
        json!({"on": 1}),
        json!({"wordGap": "wide"}),
        json!({"wordGap": -1}),
        json!({"wordGap": 1001}),
        json!({"lineGap": 1297}),
        json!({"lineGap": -1297}),
        json!({"lineGap": true}),
    ] {
        assert!(s.execute("type.dynamicText", &bad).is_err(), "{bad}");
    }
    assert!(!text(&s, id).dynamic_text);
    let point = s.execute("text.create", &json!({"x": 10, "y": 500, "text": "point"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [point]})).unwrap();
    // Off leaves point type as it is, with no undo step, and a gap needs it turned on.
    let n = undo_len(&s);
    assert_eq!(s.execute("type.dynamicText", &json!({"on": false})).unwrap()["ids"], json!([point]));
    let e = s.execute("type.dynamicText", &json!({"on": false, "wordGap": 200})).unwrap_err().to_string();
    assert!(e.contains("need area type"), "{e}");
    assert_eq!(undo_len(&s), n);
    assert!(matches!(text(&s, point).kind, TextKind::Point));
    let shape = s.execute("shape.rectangle", &json!({"x": 500, "y": 500, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [shape]})).unwrap();
    let e = s.execute("type.dynamicText", &json!({})).unwrap_err().to_string();
    assert!(e.contains("select type on a path or area type"), "{e}");
    // With point type selected too, both turn on, the point type as area type with Block on.
    s.execute("select.set", &json!({"ids": [id, point]})).unwrap();
    let n = undo_len(&s);
    let r = s.execute("type.dynamicText", &json!({})).unwrap();
    assert_eq!(r["ids"], json!([id, point]));
    assert!(text(&s, id).dynamic_text && text(&s, point).dynamic_text);
    assert!(matches!(text(&s, point).kind, TextKind::Area { .. }));
    assert_eq!(undo_len(&s), n + 1);
    // A gap with only type on a path selected is an error, and nothing changes.
    let path = s.execute("path.create", &json!({"d": "M60 550 L340 550"})).unwrap()["id"].as_u64().unwrap();
    let along = s.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Along"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [along]})).unwrap();
    let n = undo_len(&s);
    for gap in [json!({"wordGap": 300}), json!({"on": false, "lineGap": 2})] {
        let e = s.execute("type.dynamicText", &gap).unwrap_err().to_string();
        assert!(e.contains("need area type"), "{e}");
    }
    assert_eq!(undo_len(&s), n);
    assert!(!text(&s, along).dynamic_text);
}

#[test]
fn block_round_trips_through_the_native_format() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "Fit me\nand me too");
    s.execute("type.dynamicText", &json!({"wordGap": 120, "lineGap": 3})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let bytes = vectorcraft_format::save(&doc, false);
    let back = vectorcraft_format::load(&bytes).unwrap();
    let NodeKind::Text(t) = &back.node(NodeId(id)).unwrap().kind else { panic!("text") };
    assert_eq!((t.dynamic_text, t.area.word_gap, t.area.line_gap), (true, 120.0, 3.0));
    assert_eq!(t.runs, text(&s, id).runs, "the fitted sizes are saved in the characters");
    // Saved as `dynamicText` with the gaps beside the area options; missing gaps read as their
    // defaults, which are left out when saved.
    let saved = serde_json::to_value(&**t).unwrap();
    assert_eq!((&saved["dynamicText"], &saved["area"]["wordGap"], &saved["area"]["lineGap"]), (&json!(true), &json!(120.0), &json!(3.0)));
    let plain = serde_json::from_value::<vectorcraft_doc::AreaOptions>(json!({})).unwrap();
    assert_eq!((plain.word_gap, plain.line_gap), (100.0, 0.0));
    let plain: Value = serde_json::to_value(&plain).unwrap();
    assert!(plain.get("wordGap").is_none() && plain.get("lineGap").is_none(), "{plain}");
    // Turned off, it opens off with the sizes it had.
    s.execute("type.dynamicText", &json!({"on": false})).unwrap();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let NodeKind::Text(t) = &back.node(NodeId(id)).unwrap().kind else { panic!("text") };
    assert!(!t.dynamic_text);
    assert_eq!(t.runs, text(&s, id).runs);
}

#[test]
fn threaded_frames_are_refused_and_threading_turns_block_off() {
    let mut s = session();
    let a = area(&mut s, 200.0, 300.0, "Fit me\nand me too");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let fitted = text(&s, a).runs;
    let b = s.execute("shape.rectangle", &json!({"x": 400, "y": 40, "width": 200, "height": 300})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let n = undo_len(&s);
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    let t = text(&s, a);
    assert!(!t.dynamic_text, "threading turns Block off");
    assert_eq!(t.runs, fitted, "the text keeps its sizes");
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let e = s.execute("type.dynamicText", &json!({"on": true})).unwrap_err().to_string();
    assert!(e.contains("area type in a thread") && e.contains(&a.to_string()), "{e}");
    let runs = text(&s, a).runs;
    let e = s.execute("text.areaOptions", &json!({"fit": "block"})).unwrap_err().to_string();
    assert!(e.contains("area type in a thread") && e.contains(&a.to_string()), "{e}");
    assert_eq!(text(&s, a).runs, runs, "Area Type Options refuses it too, changing nothing");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(text(&s, a).dynamic_text, "undo brings it back with the thread gone");
    assert!(matches!(text(&s, a).kind, TextKind::Area { .. }));
}

#[test]
fn point_type_under_a_text_wrap_object_turns_into_block_that_holds_every_line() {
    let mut s = session();
    let id = point(&mut s, "One\nTwo\nThree\nA much longer line than the rest", json!({}));
    // A wrap object above the type, across the top of the frame it becomes.
    let r = s.execute("shape.rectangle", &json!({"x": 250, "y": 80, "width": 400, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("object.textWrap.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert!(t.dynamic_text && matches!(t.kind, TextKind::Area { .. }));
    assert!(!t.wrap.is_empty(), "the new area type takes the wrap object");
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow, "the frame holds every line around the wrap");
    // A wrap object deeper than any size Block sets, across the whole frame: the lines go below it.
    let id = point(&mut s, "Below", json!({"x": 1000, "y": 100}));
    let r = s.execute("shape.rectangle", &json!({"x": 900, "y": 80, "width": 400, "height": 9000})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("object.textWrap.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert!(t.dynamic_text && !t.wrap.is_empty());
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow, "the frame reaches past a deep wrap object");
    // An inverted wrap object far below the type holds the lines inside it: the frame reaches it.
    let id = point(&mut s, "Inside", json!({"x": 1600, "y": 100}));
    let r = s.execute("shape.rectangle", &json!({"x": 1550, "y": 9000, "width": 400, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("object.textWrap.make", &json!({})).unwrap();
    s.execute("object.textWrap.options", &json!({"invert": true})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert!(t.dynamic_text && !t.wrap.is_empty());
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow, "the frame reaches a distant inverted wrap object");
}

/// Without Block (point type, and area type with Block off) a leading change sets the
/// characters' leading and leaves the line gap.
#[test]
fn a_leading_change_without_block_sets_the_leading() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "one\ntwo");
    s.execute("text.areaOptions", &json!({"lineGap": 5})).unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "leading": 30})).unwrap();
    let t = text(&s, id);
    assert_eq!(t.area.line_gap, 5.0);
    assert!(t.runs.iter().all(|r| r.style.leading == Some(30.0)));
    let id = point(&mut s, "one\ntwo", json!({}));
    s.execute("type.step", &json!({"attribute": "leading", "by": 1, "id": id, "start": 0, "end": 3})).unwrap();
    let t = text(&s, id);
    assert_eq!(t.area.line_gap, 0.0);
    assert_eq!(t.runs[0].style.leading, Some(12.0 * 1.2 + s.prefs.type_size_increment));
}

/// `text.setRangeStyle {leading}` on a range of Block text moves the line gap by the change to
/// the leading of the range's first character, and the range keeps the leading given.
#[test]
fn a_range_leading_change_with_block_on_moves_the_line_gap() {
    let mut s = session();
    let id = block_text(&mut s);
    let second = vectorcraft_text::edit::style_at(&text(&s, id).runs, 5).size;
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 10, "leading": second + 5.0})).unwrap();
    let t = text(&s, id);
    assert!((t.area.line_gap - 5.0).abs() < 1e-9, "line gap {}", t.area.line_gap);
    assert!(leading_at(&t, 4).is_some_and(|l| (l - second - 5.0).abs() < 1e-9), "{:?}", leading_at(&t, 4));
    assert_eq!(t.plain_text(), "BIG\na much longer second line\nmid one", "the runs hold the text");
    assert_eq!(t.runs.len(), 3, "{:?}", t.runs);
    assert!(t.runs.iter().all(|r| r.style.leading.is_some_and(|l| (l - r.style.size - 5.0).abs() < 1e-9)), "every line spreads");
    // Reset Panel's form: the leading is set and Block keeps the line gap.
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 10, "leading": "auto", "keepLineGap": true})).unwrap();
    assert!((text(&s, id).area.line_gap - 5.0).abs() < 1e-9);
    s.execute("text.setStyle", &json!({"ids": [id], "leading": "auto", "keepLineGap": true})).unwrap();
    assert!((text(&s, id).area.line_gap - 5.0).abs() < 1e-9);
    assert!(s.execute("text.setStyle", &json!({"ids": [id], "leading": 30, "keepLineGap": 1})).is_err(), "keepLineGap takes a bool");
}

/// A range inside one character styles nothing, so it leaves the line gap.
#[test]
fn a_leading_on_a_range_inside_one_character_leaves_the_line_gap() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "\u{e9}t\u{e9}\nsecond line");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    s.execute("charStyle.new", &json!({"name": "Loose", "attrs": {"leading": 50}})).unwrap();
    let gap = text(&s, id).area.line_gap;
    let range = json!({"start": 0, "end": 1});
    let mut setstyle = json!({"ids": [id], "leading": 50});
    let mut setrange = json!({"id": id, "leading": 50});
    let mut apply = json!({"name": "Loose", "id": id});
    for p in [&mut setstyle, &mut setrange, &mut apply] {
        p.as_object_mut().unwrap().extend(range.as_object().unwrap().clone());
    }
    for (c, p) in [("text.setStyle", setstyle), ("text.setRangeStyle", setrange), ("charStyle.apply", apply)] {
        s.execute(c, &p).unwrap_or_else(|e| panic!("{c}: {e}"));
        assert_eq!(text(&s, id).area.line_gap, gap, "{c}");
    }
}

/// `type.step {attribute: "leading"}` (Alt+Up/Down) on Block text moves the line gap by the step.
#[test]
fn a_leading_step_with_block_on_moves_the_line_gap() {
    let mut s = session();
    let id = block_text(&mut s);
    let inc = s.prefs.type_size_increment;
    s.execute("type.step", &json!({"attribute": "leading", "by": -1, "id": id, "start": 0, "end": 3})).unwrap();
    let t = text(&s, id);
    assert!((t.area.line_gap + inc).abs() < 1e-9, "line gap {}", t.area.line_gap);
    assert!(leading_at(&t, 0).is_some_and(|l| (l - t.runs[0].style.size + inc).abs() < 1e-9));
}
