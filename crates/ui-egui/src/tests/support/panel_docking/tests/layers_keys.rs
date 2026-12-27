/// The art of the drawing: A and B on the layer Base, C on the layer Upper above it. The rows are, top down, Upper, C,
/// Base, B and A.
struct Art {
    a: NodeId,
    b: NodeId,
    c: NodeId,
}

/// The Layers panel in front over [`Art`] with both layers open, nothing selected and the preference `on`.
fn scene(on: bool) -> (Harness, Art) {
    let mut h = Harness::new();
    let rect = |h: &mut Harness, name: &str, x: f64| {
        let id = h.app.run("shape.rectangle", json!({"x": x, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        h.app.run("layer.setProps", json!({"ids": [id], "name": name})).unwrap();
        NodeId(id)
    };
    let a = rect(&mut h, "A", 20.0);
    let b = rect(&mut h, "B", 60.0);
    h.app.run("layer.new", json!({"name": "Upper", "top": true})).unwrap();
    let c = rect(&mut h, "C", 100.0);
    let layers: Vec<NodeId> = h.app.session.active().unwrap().doc.layers.iter().map(|layer| layer.id).collect();
    h.app.run("layer.setProps", json!({"ids": [layers[0].0], "name": "Base"})).unwrap();
    for layer in layers {
        h.app.session.active_mut().unwrap().layers_open.set(layer, true);
    }
    h.app.run("select.none", json!({})).unwrap();
    h.app.run("prefs.set", json!({"key": "arrowKeysNudgeAfterLayersClick", "value": on})).unwrap();
    h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    h.frames(6);
    (h, Art { a, b, c })
}

/// Clicks at `at` with `mods` held, then waits until another click there is no double click.
fn click_at(h: &mut Harness, at: Pos2, mods: Modifiers) {
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: mods };
    h.frame(vec![Event::ModifiersChanged(mods), Event::PointerMoved(at)]);
    h.frame(vec![button(true)]);
    h.frame(vec![button(false)]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    h.frames(20);
}

/// Clicks the row named `name` on its name, with `mods` held.
#[track_caller]
fn click_name(h: &mut Harness, name: &str, mods: Modifiers) {
    let row = one_named(h, name, Role::TreeItem);
    click_at(h, row.center(), mods);
}

/// Clicks the target circle or the selection square named `name`, with `mods` held.
#[track_caller]
fn click_cell(h: &mut Harness, name: &str, mods: Modifiers) {
    let cell = one_named(h, name, Role::Button);
    click_at(h, cell.center(), mods);
}

fn select(h: &mut Harness, ids: &[NodeId]) {
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    h.app.run("select.set", json!({"ids": ids})).unwrap();
    h.frames(2);
}

fn there(h: &Harness, id: NodeId) -> bool {
    h.app.session.active().unwrap().doc.node(id).is_some()
}

fn selected(h: &Harness) -> Vec<NodeId> {
    let mut ids = h.app.session.active().unwrap().selection.objects.clone();
    ids.sort_by_key(|id| id.0);
    ids
}

fn highlighted(h: &Harness) -> Vec<NodeId> {
    h.app.session.active().unwrap().highlighted_rows()
}

/// Clicks the panel's search field, then presses Tab until the rows have the keys.
fn tab_into_the_rows(h: &mut Harness) {
    let search = h.text_field("Search layers").expect("the panel has a search field");
    h.click(search);
    assert!(!h.app.ui.layers_ui.focused, "the search field has the keys");
    for _ in 0..40 {
        if h.app.ui.layers_ui.focused {
            break;
        }
        h.press(Key::Tab, Modifiers::NONE);
    }
    assert!(h.app.ui.layers_ui.focused, "Tab reaches the rows");
}
