fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the test context")
}

fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("a window").with(f)
}

fn id() -> DialogId {
    dialog_id(KIND)
}

fn is_open(app: &VectorcraftApp) -> bool {
    host(app, |h| h.get_by_id::<HostedParamDialog>(id()).is_some())
}

/// The values the open Expand dialog shows.
fn fields(app: &VectorcraftApp) -> DialogFields {
    host(app, |h| h.get_by_id::<HostedParamDialog>(id()).map(|d| d.fields().clone())).expect("the Expand dialog")
}

/// The open dialog's `field` set as its row would.
fn set(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = ctx(app);
    host(app, |h| h.set_json_field(&ctx, id(), field, value))
}

/// OK as a click: the answer waits for the pump, which runs the expansion and answers it.
fn press_ok(app: &mut VectorcraftApp) -> Option<HeldOk> {
    let ctx = ctx(app);
    host(app, |h| h.confirm_by_id(&ctx, id()));
    crate::dialogs::host::pump(app, &ctx);
    host(app, |h| h.get_by_id::<HostedParamDialog>(id()).and_then(|d| d.held_state()))
}

/// Takes the dialog off the host, as the pass that closes an accepted one does: a trial draws no pass.
fn close(app: &VectorcraftApp) {
    let ctx = ctx(app);
    host(app, |h| h.cancel_by_id(&ctx, id()));
}

/// OK that the expansion accepts, and the dialog closing.
fn ok_and_close(app: &mut VectorcraftApp) {
    assert!(matches!(press_ok(app), Some(HeldOk::Accepted)), "OK expands");
    close(app);
}

/// The id of the one selected object.
fn selected(app: &VectorcraftApp) -> u64 {
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.len(), 1, "one object is selected");
    st.selection.objects[0].0
}

/// A rectangle with a linear gradient fill and no stroke is selected.
fn gradient_rectangle(app: &mut VectorcraftApp) {
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 60})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"kind": "linear"}})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
}

/// Object › Expand… with Alt held or not: the Alt entry runs `ui.expandDialog` with `immediate`.
fn choose_expand(app: &mut VectorcraftApp, alt: bool) {
    let params = if alt { json!({"immediate": true}) } else { json!({}) };
    app.run("ui.expandDialog", params).unwrap();
}

/// Whether the selected object is a clip group holding a gradient mesh (Expand Gradient To ›
/// Gradient Mesh) rather than solid objects; a stroke left as it was is grouped beside that clip group.
fn expanded_to_a_mesh(app: &VectorcraftApp) -> bool {
    let st = app.session.doc().unwrap();
    let mut g = st.doc.node(st.selection.objects[0]).unwrap();
    if let NodeKind::Group { children, clip: false } = &g.kind
        && let [fill, stroke] = children.as_slice()
        && matches!(stroke.kind, NodeKind::Path { .. })
    {
        g = fill;
    }
    let NodeKind::Group { children, clip: true } = &g.kind else { panic!("a clip group: {:?}", g.kind) };
    children.iter().any(|c| matches!(c.kind, NodeKind::Mesh(_)))
}
