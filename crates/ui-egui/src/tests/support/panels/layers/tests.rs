/// Answers the newest open dialog (OK when `ok`, Cancel otherwise) and runs what the answer asks for.
fn answer(app: &mut VectorcraftApp, ctx: &egui::Context, ok: bool) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| {
            let Some(id) = host.open_dialogs().last().map(|d| d.id) else { return };
            if ok {
                host.confirm_by_id(ctx, id);
            } else {
                host.cancel_by_id(ctx, id);
            }
        });
    }
    crate::dialogs::host::pump(app, ctx);
}

/// A document with two rectangles on one layer → (app, layer, [bottom, top]).
pub(super) fn two_rects() -> (VectorcraftApp, NodeId, [NodeId; 2]) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let a = run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    let b = run(&mut app, "shape.rectangle", json!({"x": 60, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
    run(&mut app, "select.none", json!({}));
    let layer = app.session.active().unwrap().doc.layers[0].id;
    (app, layer, [NodeId(a), NodeId(b)])
}

/// The message of the confirmation open now, if one is.
fn asked(app: &VectorcraftApp) -> Option<String> {
    // PLAN: assumed `confirm::open_question(&VectorcraftApp) -> Option<(String, String, String)>` (widgets-w10, files-w20).
    crate::dialogs::confirm::open_question(app).map(|(message, _, _)| message)
}

/// Layer 1 holding rectangle `c` and a sublayer holding rectangle `a` and a group of
/// rectangle `b`, every row open, nothing selected → (app, [layer, sub, g, b, a, c]): the rows
/// top down.
pub(super) fn nested() -> (VectorcraftApp, [NodeId; 6]) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let run = |app: &mut VectorcraftApp, id: &str, p: serde_json::Value| app.session.execute(id, &p).unwrap();
    let id = |v: serde_json::Value| NodeId(v["id"].as_u64().unwrap());
    run(&mut app, "file.new", json!({"width": 400, "height": 400}));
    let layer = app.session.active().unwrap().doc.layers[0].id;
    let c = id(run(&mut app, "shape.rectangle", json!({"x": 300, "y": 0, "width": 20, "height": 20})));
    let sub = id(run(&mut app, "layer.newSublayer", json!({"name": "Sub"})));
    let a = id(run(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})));
    let b = id(run(&mut app, "shape.rectangle", json!({"x": 100, "y": 0, "width": 20, "height": 20})));
    run(&mut app, "select.set", json!({"ids": [b.0]}));
    let g = id(run(&mut app, "object.group", json!({})));
    run(&mut app, "select.none", json!({}));
    expand(&mut app, &json!({})).unwrap();
    (app, [layer, sub, g, b, a, c])
}

pub(super) fn rows_of(app: &VectorcraftApp) -> Vec<NodeId> {
    app.session.active().unwrap().highlighted_rows()
}

/// The undo steps of the active document.
pub(super) fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// Names object `id` `name`, so its target circle is "Target {name}".
pub(super) fn name_row(app: &mut VectorcraftApp, id: NodeId, name: &str) {
    app.session.execute("layer.setProps", &json!({"ids": [id.0], "name": name})).unwrap();
}

/// Right-clicks the row named `row`, opening its menu.
fn row_menu_on(panel: &mut crate::tests::panel_harness::Panel, row: &str) {
    panel.secondary_click_role(row, craft::ui::contract::Role::TREE_ITEM);
}
