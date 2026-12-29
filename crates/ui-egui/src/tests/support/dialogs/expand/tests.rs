fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

/// The id of the one selected object.
fn selected(app: &VectorcraftApp) -> u64 {
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.len(), 1, "one object is selected");
    st.selection.objects[0].0
}

/// A closed path with a solid fill and no stroke is selected: none of Expand's options has anything to expand.
fn plain_path(app: &mut VectorcraftApp) -> u64 {
    app.run("path.create", json!({"d": "M 20 20 L 120 20 L 120 80 Z"})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    selected(app)
}
