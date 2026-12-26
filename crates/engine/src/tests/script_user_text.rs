//! The text the person has selected when a script starts: what the script reads of it, and what the
//! tool has selected after the run.

use serde_json::{Value, json};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

include!("support/script_user_text.rs");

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
