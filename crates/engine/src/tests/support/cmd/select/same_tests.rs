#[track_caller]
fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("`{cmd}` {p} failed: {e}"))
}

fn id(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}")))
}

fn sel(s: &mut Session, ids: &[NodeId]) {
    run(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
}

/// A 10 × 10 rectangle at (`x`, `y`) filled with `hex`.
fn rect(s: &mut Session, x: f64, y: f64, hex: &str) -> NodeId {
    let r = id(&run(s, "shape.rectangle", json!({"x": x, "y": y, "width": 10.0, "height": 10.0})));
    run(s, "paint.setFill", json!({"ids": [r.0], "color": hex}));
    r
}

/// A compound path of three rectangles at `y`, filled with `hex` → the compound path and its
/// member paths.
fn compound(s: &mut Session, y: f64, hex: &str) -> (NodeId, Vec<NodeId>) {
    let members: Vec<NodeId> = [0.0, 20.0, 40.0].map(|x| rect(s, 300.0 + x, y, hex)).into();
    sel(s, &members);
    let c = id(&run(s, "object.compoundPath.make", json!({})));
    run(s, "paint.setFill", json!({"ids": [c.0], "color": hex}));
    (c, members)
}

/// A Live Paint group of two overlapping squares at `y`, its left face red, its middle face blue and
/// its right face red → the group and its faces.
fn live_paint(s: &mut Session, y: f64) -> (NodeId, Vec<NodeId>) {
    let a = id(&run(s, "shape.rectangle", json!({"x": 0.0, "y": y, "width": 100.0, "height": 100.0})));
    let b = id(&run(s, "shape.rectangle", json!({"x": 50.0, "y": y, "width": 100.0, "height": 100.0})));
    sel(s, &[a, b]);
    let g = id(&run(s, "livePaint.make", json!({})));
    let faces = [(25.0, "#ff0000"), (75.0, "#0000ff"), (125.0, "#ff0000")]
        .map(|(x, hex)| NodeId(run(s, "livePaint.fill", json!({"group": g.0, "point": [x, y + 50.0], "color": hex}))["face"].as_u64().unwrap()))
        .into();
    (g, faces)
}

/// Red fill below a black stroke on the reference; the rows of `reversed` are the other way round.
fn red_and_blue_with_strokes(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    run(s, "file.new", json!({"width": 800, "height": 600}));
    let reference = rect(s, 10.0, 10.0, "#ff0000");
    let reversed = rect(s, 30.0, 10.0, "#ff0000");
    let blue = rect(s, 50.0, 10.0, "#0000ff");
    let rows = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.items.iter().map(|i| i.is_fill()).collect::<Vec<_>>();
    assert_eq!(rows(s, reference), [true, false], "a rectangle paints its fill below its stroke");
    assert_eq!(rows(s, blue), [true, false]);
    run(s, "appearance.moveItem", json!({"ids": [reversed.0], "from": 0, "to": 1}));
    assert_eq!(rows(s, reversed), [false, true]);
    (reference, reversed, blue)
}
