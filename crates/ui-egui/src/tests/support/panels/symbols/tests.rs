fn symbols(app: &mut VectorcraftApp) -> Vec<String> {
    let list = app.run("symbol.list", json!({})).unwrap();
    list["symbols"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap_or_default().to_string()).collect()
}

/// `draw` in the panel harness over `app`, with the app's dialogs on the fixture's window, as the
/// app's own window hosts them.
fn harness(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Panel {
    let panel = Panel::new(app, draw);
    let ctx = panel.ctx().clone();
    *panel.app().ui_ctx_mut() = Some(ctx);
    panel
}

/// The Symbols panel in the panel harness.
fn panel(app: VectorcraftApp) -> Panel {
    harness(app, show)
}

/// Art carried off the canvas above the Symbols panel: a row for each named object (a layer too), whose drag
/// carries that object (`PanelDrag::Art`) as a move carried off the canvas does; production's tests set that
/// payload too, as no panel row carries art.
fn art_and_symbols(app: &mut VectorcraftApp, ui: &mut Ui) {
    use craft::ui::contract::{ListDrag, ShowCollection as _};
    if let Some(st) = app.session.active() {
        let (document, reverts) = (st.uid, st.reverts);
        let mut named = Vec::new();
        st.doc.walk(|n| {
            if let Some(name) = &n.name {
                named.push((name.clone(), n.id));
            }
        });
        let keys: Vec<usize> = (0..named.len()).collect();
        let rows = craft::behavior::keyed(&keys, |key: &usize| *key);
        let ids: Vec<NodeId> = named.iter().map(|(_, id)| *id).collect();
        ui.allocate_ui(vec2(ui.available_width(), 200.0), |ui| {
            let _ = craft::ui::list::List::<usize>::new("Art off the canvas")
                .drag_payload(move |drag: &ListDrag<usize>| ids.get(drag.grabbed).map(|id| PanelDrag::Art { document, reverts, ids: vec![*id] }))
                .show_items(ui, &rows, &mut |key, _| craft::ui::list::ListRow::new(named[*key].0.clone()));
        });
    }
    show(app, ui);
}

/// The context the app's dialogs open on.
fn window(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the app has a window")
}

/// The dialog on top of the app's window: its id, its key and its fields, as automation reads them.
fn top(app: &VectorcraftApp) -> Option<(DialogId, String, Value)> {
    let open = app.dialogs()?.with(|host| host.open_dialogs());
    let dialog = open.last()?;
    Some((dialog.id, dialog.key.clone().unwrap_or_default(), dialog.fields.clone().unwrap_or_default()))
}

fn dialog_kind(app: &VectorcraftApp) -> Option<String> {
    top(app).map(|(_, key, _)| key)
}

/// Field `name` of the top dialog.
fn field(app: &VectorcraftApp, name: &str) -> Value {
    top(app).map_or(Value::Null, |(_, _, fields)| fields[name].clone())
}

/// Sets field `name` of the top dialog, as automation does.
fn set_field(app: &VectorcraftApp, name: &str, value: Value) {
    let (ctx, (id, ..)) = (window(app), top(app).expect("an open dialog"));
    let host = app.dialogs().expect("a window");
    host.with(|h| h.set_json_field(&ctx, id, name, value)).unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// OK on the top dialog, as automation answers it. Symbol Options holds its OK: the frame's pump
/// runs it, and the dialog closes with the answer its OK accepted, as its next pass closes it; an
/// OK the app refuses keeps the dialog open.
fn ok(app: &mut VectorcraftApp) {
    let (ctx, (id, ..)) = (window(app), top(app).expect("an open dialog"));
    let host = app.dialogs().expect("a window");
    for _ in 0..2 {
        host.with(|h| h.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(app, &ctx);
    }
}

/// Cancel on the top dialog, as Esc gives it, then the frame's pump.
fn cancel(app: &mut VectorcraftApp) {
    let (ctx, (id, ..)) = (window(app), top(app).expect("an open dialog"));
    app.dialogs().expect("a window").with(|h| h.cancel_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
}

/// Names object `id`, as its Layers row shows it.
fn name_object(app: &mut VectorcraftApp, id: NodeId, name: &str) {
    app.run("layer.setProps", json!({ "id": id.0, "name": name })).unwrap();
}

/// A document with one selected 30 × 20 rectangle.
fn one_rect() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [rect] })).unwrap();
    app
}

/// Symbols A, B and C, of which only B has an instance (named "Placed").
fn abc_doc() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    for (i, name) in ["A", "B", "C"].into_iter().enumerate() {
        app.run("shape.rectangle", json!({"x": 10.0 + 40.0 * i as f64, "y": 10, "width": 30, "height": 20})).unwrap();
        let id = NodeId(app.run("symbol.new", json!({"name": name})).unwrap()["id"].as_u64().unwrap());
        // A and C lose their instances; B keeps its own.
        if name == "B" {
            name_object(&mut app, id, "Placed");
        } else {
            app.run("edit.clear", json!({"ids": [id.0]})).unwrap();
        }
    }
    app
}

/// The app a table row starts from.
type Setup = fn() -> VectorcraftApp;

/// A document with symbol "Leaf", whose instance stands where its rectangle was, and symbol
/// "Dot", which no instance uses; "Dot" is current.
fn leaf_and_dot() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    for (name, x) in [("Leaf", 10), ("Dot", 150)] {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap();
        app.run("symbol.new", json!({"name": name})).unwrap();
    }
    // Dot's instance goes: no art uses Dot.
    app.run("edit.clear", json!({})).unwrap();
    app.run("symbol.setCurrent", json!({"name": "Dot"})).unwrap();
    app
}

/// `leaf_and_dot` with a selected 60 × 20 rectangle; returns its id.
fn leaf_dot_and_rect() -> (VectorcraftApp, NodeId) {
    let mut app = leaf_and_dot();
    let rect = NodeId(app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [rect.0]})).unwrap();
    (app, rect)
}

/// The instances of symbol `name` in the active document, and the ordinary paths in it.
fn art(app: &VectorcraftApp, name: &str) -> (usize, usize) {
    let (mut instances, mut paths) = (0, 0);
    for l in &app.session.active().unwrap().doc.layers {
        l.walk(&mut |n| match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } if symbol == name => instances += 1,
            NodeKind::Path { .. } => paths += 1,
            _ => {}
        });
    }
    (instances, paths)
}

/// The first instance of symbol `name` in the active document.
fn instance_of(app: &VectorcraftApp, name: &str) -> Option<NodeId> {
    let mut found = None;
    for l in &app.session.active()?.doc.layers {
        l.walk(&mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && symbol == name
                && found.is_none()
            {
                found = Some(n.id);
            }
        });
    }
    found
}

/// The art of symbol `name` in the active document.
fn symbol_art(app: &VectorcraftApp, name: &str) -> Arc<Node> {
    let doc = &app.session.active().unwrap().doc;
    doc.symbols.iter().find(|s| s.name == name).map(|s| s.art.clone()).unwrap_or_else(|| panic!("a {name} symbol"))
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The panel in `view` on a document with the symbols A, B and C, of which B is clicked.
fn clicked_b(view: &str) -> Panel {
    let mut app = abc_doc();
    app.run("ui.panelView", json!({"panel": "symbols", "view": view})).unwrap();
    let mut p = panel(app);
    p.click("B");
    p
}
