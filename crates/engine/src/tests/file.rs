use serde_json::json;

use crate::*;

include!("support/file.rs");

/// A failed batch rolls back a Draw Normal pick and a switch that resumes Draw Inside, so the
/// document left in Draw Inside still gets it back on its object when it is current again.
#[test]
fn draw_inside_resumes_after_a_failed_batch() {
    for first_step in
        [json!({"command": "view.drawMode", "params": {"mode": "normal"}}), json!({"command": "document.activate", "params": {"index": 1}})]
    {
        let mut s = session();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let target = super::rect(&mut s, 10.0, 10.0, 100.0, 100.0);
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
        let parked = Some((target, s.draw_mode_picks));
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        let error = s
            .execute(
                "command.batch",
                &json!({"commands": [
                    first_step,
                    {"command": "view.drawMode", "params": {"mode": "invalid"}}
                ]}),
            )
            .unwrap_err();
        assert!(error.to_string().contains("batch step 1"), "{error}");
        assert_eq!(s.active_index(), Some(0));
        assert_eq!(s.docs[1].draw_inside_left, parked);

        s.execute("document.activate", &json!({"index": 1})).unwrap();
        assert_eq!((s.draw_mode, s.draw_inside), (DrawMode::Inside, Some(target)));
        let shape = s.execute("shape.ellipse", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        let d = &s.doc().unwrap().doc;
        let parent = d.parent_of(NodeId(shape)).unwrap();
        assert_eq!(d.parent_of(target), Some(parent));
        assert!(matches!(d.node(parent).unwrap().kind, NodeKind::Group { clip: true, .. }));
    }
}

/// File › Revert of the current document ends Draw Inside, even though the content read back has
/// an object with the same id, and new art then goes on the layer.
#[test]
fn reverting_the_current_document_ends_draw_inside() {
    let dir = vectorcraft_testkit::TempDir::new("draw-inside-revert");
    let path = dir.join("saved.vectorcraft");
    let mut s = session();
    let target = super::rect(&mut s, 10.0, 10.0, 100.0, 100.0);
    s.execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();
    let unsaved = super::rect(&mut s, 150.0, 10.0, 40.0, 40.0);
    s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
    s.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
    s.execute("file.revert", &json!({})).unwrap();

    assert_eq!((s.draw_mode, s.draw_inside), (DrawMode::Normal, None));
    let st = s.doc().unwrap();
    assert_eq!(st.draw_inside_left, None);
    assert!(st.doc.node(target).is_some());
    assert!(st.doc.node(unsaved).is_none());
    let shape = super::rect(&mut s, 20.0, 20.0, 40.0, 40.0);
    let d = &s.doc().unwrap().doc;
    assert!(d.parent_of(shape).and_then(|p| d.node(p)).is_some_and(|p| p.is_layer()));
}
