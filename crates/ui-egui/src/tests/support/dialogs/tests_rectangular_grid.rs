const KIND: &str = "rectangularGrid";

/// The window's dialog host and its context; a test app gets its window before it opens a dialog.
fn host(app: &VectorcraftApp) -> (WindowDialogs, egui::Context) {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    (super::host::window_dialogs(&ctx), ctx)
}

/// The open dialog of `kind`, as the host lists it.
fn open_dialog(app: &VectorcraftApp, kind: &str) -> Option<OpenDialog> {
    let id = dialog_id(kind);
    app.dialogs()?.with(|h| h.open_dialogs().into_iter().find(|d| d.id == id))
}

/// Whether the dialog of `kind` is open.
pub(super) fn is_open(app: &VectorcraftApp, kind: &str) -> bool {
    open_dialog(app, kind).is_some()
}

/// The value of `key` in the open dialog of `kind` (null when it has none).
pub(super) fn field_of(app: &VectorcraftApp, kind: &str, key: &str) -> Value {
    open_dialog(app, kind).and_then(|d| d.fields?.get(key).cloned()).unwrap_or_default()
}

/// Set `key` of the open dialog of `kind`, as automation does; a row refuses a value it cannot hold.
pub(super) fn set_of(app: &mut VectorcraftApp, kind: &str, key: &str, value: Value) -> Result<(), String> {
    let (host, ctx) = host(app);
    host.with(|h| h.set_json_field(&ctx, dialog_id(kind), key, value))
}

/// Press OK on the dialog of `kind` and let the app answer it; the reason when it refuses.
pub(super) fn try_confirm(app: &mut VectorcraftApp, kind: &str) -> Result<(), String> {
    let id = dialog_id(kind);
    let (host, ctx) = host(app);
    host.with(|h| h.confirm_by_id(&ctx, id));
    super::host::pump(app, &ctx);
    // The app's answer to a held OK reaches the dialog in its next pass, which closes it or shows the refusal.
    super::tests::frame(app, vec![]);
    let refused = match host.with(|h| h.held_state(id)) {
        Some(HeldOk::Refused(reason)) => Err(reason.as_str().to_owned()),
        _ => Ok(()),
    };
    super::tests::frame(app, vec![]);
    refused
}

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    app.select_tool(KIND);
    // Pointer-up persists tool settings even for a click. Seed them so opening/cancelling can
    // be compared with the complete pre-click preferences, including an unchanged store.
    saved_counts(&mut app, 5, 5);
    app
}

fn saved_counts(app: &mut VectorcraftApp, rows: u32, columns: u32) {
    let values = json!({"rows": rows, "columns": columns});
    app.session.set_tool_options(Some(KIND), values.as_object().unwrap());
}

fn view() -> ViewInfo {
    ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..Default::default() }
}

fn pointer(app: &mut VectorcraftApp, kind: PointerKind, p: Point) {
    crate::canvas::dispatch(app, &PointerEvent::new(kind, p.x, p.y), view());
}

fn click(app: &mut VectorcraftApp, at: Point) {
    app.select_tool(KIND);
    pointer(app, PointerKind::Down, at);
    assert!(!is_open(app, KIND), "the dialog opens on release");
    pointer(app, PointerKind::Up, at);
    assert!(is_open(app, KIND));
    assert!(!app.session.tool_busy());
    assert!(!app.session.in_interaction());
}

fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    set_of(app, KIND, key, value).unwrap();
}

/// OK on the dialog of `kind`: the group it created, which is the selection.
fn confirm_of(app: &mut VectorcraftApp, kind: &str) -> NodeId {
    try_confirm(app, kind).unwrap();
    assert!(!is_open(app, kind));
    *app.session.doc().unwrap().selection.objects.first().expect("confirmation selects the created group")
}

fn paths(app: &VectorcraftApp, id: NodeId) -> Vec<PathData> {
    let doc = &app.session.doc().unwrap().doc;
    let group = doc.node(id).unwrap();
    assert!(matches!(group.kind, NodeKind::Group { .. }));
    group.children().unwrap().iter().map(|n| n.path_data().expect("every grid child is an editable path").clone()).collect()
}

fn assert_path(path: &PathData, expected: &[Point], closed: bool) {
    assert_eq!(path.subpaths.len(), 1);
    let subpath = &path.subpaths[0];
    assert_eq!(subpath.closed, closed);
    assert_eq!(subpath.anchors.len(), expected.len());
    for (anchor, expected) in subpath.anchors.iter().zip(expected) {
        assert!(anchor.p.distance(*expected) < 1e-7, "{:?} != {expected:?}", anchor.p);
        assert!(anchor.h_in.distance(anchor.p) < 1e-7 && anchor.h_out.distance(anchor.p) < 1e-7, "grid edges stay straight");
    }
}
