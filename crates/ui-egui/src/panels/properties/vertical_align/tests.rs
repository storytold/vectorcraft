use super::*;
use crate::VectorcraftApp;
use craft::ui::contract::Props as _;
use serde_json::json;
use std::sync::Arc;
use vectorcraft_doc::Node;
use vectorcraft_doc::{NodeId, VerticalAlign};
use vectorcraft_engine::Session;

fn selected_and_threaded_frames(count: usize) -> (VectorcraftApp, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let template_id = app.run("text.create", json!({"x": 10, "y": 10, "text": "Area", "area": {"width": 100, "height": 100}})).unwrap()["id"]
        .as_u64()
        .map(NodeId)
        .unwrap();
    let state = app.session.doc_mut().unwrap();
    let doc = Arc::make_mut(&mut state.doc);
    let template = doc.node(template_id).unwrap().clone();
    let mut new_frame = || {
        let mut frame = template.clone();
        frame.id = doc.alloc_id();
        Arc::new(frame)
    };
    let selected: Vec<_> = (0..count).map(|_| new_frame()).collect();
    let last_selected = selected.last().unwrap().id;
    let unselected: Vec<_> = (0..2 * count).map(|_| new_frame()).collect();
    doc.text_threads = unselected.as_chunks::<2>().0.iter().map(|[first, second]| vec![first.id, second.id]).collect();
    doc.text_threads.push(vec![selected[0].id]);
    let layer = doc.default_layer();
    let unselected_group = doc.alloc_id();
    doc.insert(layer, 0, Node::group(unselected_group, unselected)).unwrap();
    let selected_group = doc.alloc_id();
    doc.insert(layer, 0, Node::group(selected_group, selected)).unwrap();
    app.run("select.set", json!({"ids": [selected_group.0]})).unwrap();
    (app, last_selected)
}

#[test]
fn vertical_alignment_scans_thread_members_once_for_selected_area_frames() {
    for count in [64, 128] {
        let (mut app, last_selected) = selected_and_threaded_frames(count);
        THREAD_MEMBER_VISITS.with(|visits| visits.set(0));
        assert_eq!(shown(&app), Some(Shown { shared: Some(VerticalAlign::Top), enabled: true }));
        let visits = THREAD_MEMBER_VISITS.with(|count| count.get());
        assert_eq!(visits, 2 * count, "the disjoint threads should be scanned once for {count} selected frames");
        let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        doc.text_threads[count - 1][1] = last_selected;
        assert_eq!(shown(&app), Some(Shown { shared: Some(VerticalAlign::Top), enabled: false }));
    }
}
