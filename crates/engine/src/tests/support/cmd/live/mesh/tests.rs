fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// A selected 2 × 2 gradient mesh on a 40 pt square at `x`, its points shading across both sides.
fn mesh(s: &mut Session, x: f64) -> NodeId {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40}))["id"].as_u64().unwrap_or_default();
    run(s, "object.mesh.create", json!({"rows": 2, "cols": 2}));
    for k in 0..9u32 {
        let color = format!("#{:02x}{:02x}40", (k % 3) * 120, (k / 3) * 120);
        run(s, "object.mesh.setPointColor", json!({"id": id, "index": k, "color": color}));
    }
    NodeId(id)
}
