//! Document Tools' commands: the timestamped copy's name and place with the document left as it
//! was, symbols made of layers, a folder of images traced, and bad params refused.

use std::path::{Path, PathBuf};

use serde_json::json;
use vectorcraft_doc::NodeId;

use crate::Session;

include!("../../../tests/support/cmd/addons/document/tests.rs");

#[test]
fn flood_fill_refuses_isolation_without_an_edit_and_is_disabled() {
    let mut s = boards();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.isolate", &json!({"id": group})).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.isolation, Some(NodeId(group)));
    let before = (st.doc.clone(), st.selection.clone(), st.history.undo.len(), s.paint.clone());
    let info = crate::find_command(FLOOD).unwrap().info(&s);
    assert!(!info.enabled);
    assert!(info.disabled_reason.unwrap().contains("exit isolation mode"));
    for params in [json!({}), json!({"layer": "Layer 1"}), json!({"layer": "Paper", "all": true})] {
        let error = super::flood_fill::flood_fill_artboards(&mut s, &params).unwrap_err().to_string();
        assert!(error.contains("exit isolation mode"), "{error}");
        let error = s.execute(FLOOD, &params).unwrap_err().to_string();
        assert!(error.contains("exit isolation mode"), "{error}");
        let st = s.doc().unwrap();
        assert_eq!(*st.doc, *before.0);
        assert_eq!(st.selection, before.1);
        assert_eq!(st.history.undo.len(), before.2);
        assert_eq!(s.paint, before.3);
        assert_eq!(st.isolation, Some(NodeId(group)));
    }
}

#[test]
fn flood_fill_action_batch_rejects_non_object_params_at_preflight() {
    let mut s = boards();
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len(), s.paint.clone());
    for params in [json!([]), json!([{}]), json!(5), json!(true), json!("all")] {
        let batch = json!({"commands": [{"command": FLOOD, "params": params}]});
        for error in [s.check_params("action.batch", &batch).unwrap_err(), s.execute("action.batch", &batch).unwrap_err()] {
            let error = error.to_string();
            assert!(error.contains("action step 1 (`addon.document.floodFillArtboards`)"), "{error}");
            assert!(error.contains("the params must be an object"), "{error}");
        }
        assert_eq!(*s.doc().unwrap().doc, *before.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), before.1);
        assert_eq!(s.paint, before.2);
    }
}

/// A folder too big to list in full is refused rather than traced in part.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn batch_trace_folder_refuses_a_folder_it_cannot_list_in_full() {
    let dir = folder("batch-trace-big");
    let src = dir.join("in");
    std::fs::create_dir_all(&src).unwrap();
    for i in 0..=super::batch_trace::MAX_FILES * 2 {
        std::fs::write(src.join(format!("note-{i}.txt")), "").unwrap();
    }
    png(&src.join("logo.png"), true);
    let mut s = Session::new();
    let e = s.execute("addon.document.batchTraceFolder", &json!({"folder": src, "destinationFolder": dir.join("out")})).unwrap_err();
    assert!(e.to_string().contains("more than"), "{e}");
    assert!(!dir.join("out").exists(), "nothing traced");
    let _ = std::fs::remove_dir_all(&dir);
}
