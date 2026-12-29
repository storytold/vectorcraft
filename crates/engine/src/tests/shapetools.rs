//! Shape tools: the selection they keep on show moves by its centre point (Attributes › Show
//! Center) and turns from the rotate zone just outside a corner of its box, as the Selection
//! tool's do, through the whole engine (#5477).

use serde_json::json;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

include!("support/shapetools.rs");

#[test]
fn a_rectangle_drag_joining_a_panel_preview_keeps_the_prior_selection() {
    use PointerKind::{Down, Drag, Up};
    for real_time in [true, false] {
        let (mut s, seed) = seeded(false);
        s.prefs.real_time_drawing = real_time;
        s.select_tool("rectangle", view()).unwrap();
        s.begin_interaction("Transform").unwrap();
        s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();

        gesture(&mut s, NONE, &[(Down, 100.0, 100.0), (Drag, 200.0, 180.0)]);
        let interaction = s.doc().unwrap().interaction.as_ref().unwrap();
        assert!(interaction.tool_joined && !interaction.tool);
        gesture(&mut s, NONE, &[(Up, 200.0, 180.0)]);
        assert_eq!(selected(&s), [seed], "real-time: {real_time}");
        assert_eq!(objects(&s), 2);
        assert!(!s.in_interaction());
    }
}

#[test]
fn a_failed_batch_leaves_no_selection_restoration_in_the_journal() {
    for tool in ["pen", "type"] {
        let (mut s, _) = seeded_two_documents(false);
        s.select_tool(tool, view()).unwrap();
        if tool == "type" {
            gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
        } else {
            pen_clicks(&mut s, &[(100.0, 100.0), (200.0, 150.0)]);
        }
        let art = newest(&s);
        let start = s.journal.len();
        let activate = json!({"command": "document.activate", "params": {"index": 1}});
        let error =
            s.execute("command.batch", &json!({"commands": [activate, {"command": "document.activate", "params": {"index": 99}}]})).unwrap_err();
        assert!(error.to_string().contains("batch step 1"), "{error}");
        assert_eq!(s.active_index(), Some(0));
        assert_eq!(selected(&s), [art]);
        assert!(s.doc().unwrap().doc.node(art).is_some());
        assert!(s.journal.since(start).is_empty());
        assert!(s.batch_step_prefix.is_none());

        s.execute("command.batch", &json!({"commands": [activate]})).unwrap();
        let recorded = s.journal.since(start);
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].1["commands"], json!([activate]));
        assert_eq!(s.documents()[0].selection.objects, [art]);
    }
}

#[test]
fn a_recorded_batch_switch_skips_incompatible_symbol_part_targets() {
    let (mut s, rect) = seeded_two_documents(true);
    let step = |id: u64| json!({"command": "symbol.instance.selectPart", "params": {"id": id, "path": []}, "restoredSelection": true});
    let activate = json!({"command": "document.activate", "params": {"index": 1}});
    let incompatible = step(rect.0);
    assert!(s.execute("symbol.instance.selectPart", &incompatible["params"]).is_err());
    let result = s.replay("command.batch", &json!({"commands": [incompatible, activate]})).unwrap();
    assert_eq!(result["results"][0]["skipped"], true);
    assert_eq!(s.active_index(), Some(1));
    assert_eq!(s.documents()[0].selection.objects, [rect]);

    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let symbol = s.execute("symbol.new", &json!({"name": "Symbol", "ids": [rect.0], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
    let result = s.replay("command.batch", &json!({"commands": [step(symbol), activate]})).unwrap();
    assert!(result["results"][0].get("skipped").is_none());
    assert_eq!(s.documents()[0].selection.symbol_part.as_ref().unwrap().instance, NodeId(symbol));
    assert!(crate::cmd::fileio::skipped_restoration(&crate::EngineError::Other("unrelated error".into())).is_none());
}

/// The stopEditing option ends the edit and discards the pending selection restoration.
#[test]
fn stopping_a_new_type_edit_drops_its_pending_reselection() {
    let (mut s, _) = seeded(false);
    s.select_tool("type", view()).unwrap();
    gesture(&mut s, NONE, &[(PointerKind::Down, 200.0, 200.0), (PointerKind::Up, 200.0, 200.0)]);
    s.tool_text("Hi", view()).unwrap();
    let text = newest(&s);

    s.set_tool_option_cmd(&json!({"key": "stopEditing", "value": true})).unwrap();

    assert!(!s.tool_wants_text());
    assert!(s.tool.replace_text_reselection(None).is_none());
    s.select_tool("selection", view()).unwrap();
    assert_eq!(selected(&s), [text]);
}
