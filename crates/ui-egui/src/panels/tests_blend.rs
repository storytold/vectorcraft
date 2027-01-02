//! The Blend panel drawn headless: its controls do nothing until the selection allows them. Make
//! needs two or more objects, Spacing and Orientation need a blend or two or more objects, and the
//! other buttons need a blend. Make blends the selection, Create Spine sets whether new blends get a
//! spine, and Spacing, Orientation, Type, Ramp, Shift, Fill to Stroke as Rings and Blend Stroke Edges
//! edit the selected blend through `object.blend.options`.

use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

#[test]
fn the_edit_target_is_reused_until_the_document_or_selection_changes() {
    use std::sync::Arc;
    use vectorcraft_doc::SymbolPart;

    use super::blend::edit_target;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = egui::Context::default();
    let art = |app: &mut VectorcraftApp| {
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let ids: Vec<NodeId> = (0..3)
            .map(|i| {
                let value = app.run("shape.rectangle", json!({"x": i * 80, "y": 0, "width": 20, "height": 20})).unwrap();
                NodeId(value["id"].as_u64().unwrap())
            })
            .collect();
        app.run("select.set", json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
        let blend = NodeId(app.run("object.blend.make", json!({"spacing": "steps", "steps": 5})).unwrap()["id"].as_u64().unwrap());
        app.run("select.set", json!({"ids": [ids[0].0, blend.0, ids[1].0]})).unwrap();
        (ids, blend)
    };
    let resolved = |app: &VectorcraftApp| edit_target(app, &ctx).0.unwrap().1;
    let (ids, blend) = art(&mut app);
    let first = resolved(&app);
    assert_eq!(*first, vec![(ids[0], Some(blend)), (blend, Some(blend)), (ids[1], Some(blend))]);
    for _ in 0..3 {
        assert!(Arc::ptr_eq(&first, &resolved(&app)), "unchanged passes reuse the resolved key");
    }

    // Release, Undo and Redo change the nearest blends while the selected ids stay the same.
    let selection = app.session.active().unwrap().selection.objects.clone();
    let mut previous = first.clone();
    for (cmd, has_blend) in [("object.blend.release", false), ("edit.undo", true), ("edit.redo", false), ("edit.undo", true)] {
        app.run(cmd, json!({})).unwrap();
        // Release selects its results; keep the original ids to isolate the document change.
        app.session.active_mut().unwrap().selection.objects = selection.clone();
        let next = resolved(&app);
        assert_ne!(previous, next, "{cmd} changes the nearest blends for the same selected ids");
        if has_blend {
            assert_eq!(next, first, "Undo restores the nearest blends");
        } else {
            assert_eq!(*next, vec![(ids[0], None), (blend, None), (ids[1], None)], "Release leaves no nearest blends");
        }
        assert!(Arc::ptr_eq(&next, &resolved(&app)), "the new revision reuses its resolution");
        previous = next;
    }

    // Only the middle selected id changes, at the same revision, length, first and last id.
    app.session.active_mut().unwrap().selection.objects[1] = ids[2];
    let changed_selection = resolved(&app);
    assert_ne!(previous, changed_selection, "a selection change updates the resolved pairs");
    assert_eq!(changed_selection[1], (ids[2], None), "the unblended rectangle has no nearest blend");
    assert!(Arc::ptr_eq(&changed_selection, &resolved(&app)), "the new selection reuses its resolution");

    // Symbol parts resolve to no blends, including when the selected object ids stay the same.
    app.session.active_mut().unwrap().selection.symbol_part = Some(SymbolPart { instance: blend, path: vec![0] });
    let part = resolved(&app);
    assert_ne!(changed_selection, part);
    assert_eq!(
        *part,
        vec![(ids[0], None), (ids[2], None), (ids[1], None)],
        "symbol-part selections keep every selected id and resolve none to a blend"
    );
    assert!(Arc::ptr_eq(&part, &resolved(&app)), "the same symbol part reuses its resolution");
    app.session.active_mut().unwrap().selection.symbol_part.as_mut().unwrap().path = vec![1];
    let other_part = resolved(&app);
    assert!(!Arc::ptr_eq(&part, &other_part), "the key is resolved for the new symbol-part selection");
    app.session.active_mut().unwrap().selection.symbol_part = None;
    let whole = resolved(&app);
    assert_ne!(other_part, whole, "leaving symbol-part selection restores the nearest blends");
    assert_eq!(whole, changed_selection);

    // The revert count invalidates the cache even at the same revision and selection.
    app.session.active_mut().unwrap().reverts += 1;
    let reverted = resolved(&app);
    assert!(!Arc::ptr_eq(&whole, &reverted), "the key is resolved for the new document state after reverting");
    assert!(Arc::ptr_eq(&reverted, &resolved(&app)));

    // Another document uses the same ids, revision, revert, history restore and rollback counts and selection.
    let st = app.session.active().unwrap();
    let (revision, reverts, restores, rollbacks, selection) =
        (st.revision, st.reverts, st.history_restores, st.rollbacks, st.selection.objects.clone());
    let (other_ids, other_blend) = art(&mut app);
    assert_eq!((other_ids, other_blend), (ids, blend));
    let st = app.session.active_mut().unwrap();
    st.revision = revision;
    st.reverts = reverts;
    st.history_restores = restores;
    st.rollbacks = rollbacks;
    st.selection.objects = selection;
    let other_document = resolved(&app);
    assert!(!Arc::ptr_eq(&reverted, &other_document), "the key is resolved for the new document state in another document");
    assert!(Arc::ptr_eq(&other_document, &resolved(&app)));
    app.run("document.activate", json!({"index": 0})).unwrap();
    let original_document = resolved(&app);
    assert!(!Arc::ptr_eq(&other_document, &original_document), "the key is resolved for the new document state when returning to the first document");
    assert_eq!(original_document, reverted);
    assert!(Arc::ptr_eq(&original_document, &resolved(&app)));
}
