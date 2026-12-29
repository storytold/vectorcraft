fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

/// A rectangle `w` by `h` centered on (`x`, `y`).
fn rect(s: &mut Session, (x, y): (f64, f64), (w, h): (f64, f64)) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x - w / 2.0, "y": y - h / 2.0, "width": w, "height": h})).unwrap())
}

/// Blends `first`, centered on `from`, into `last`, centered on `to`, aligned to a spine that goes
/// to `bends` in between. The blend's keys are turned by how far the spine turns from its start.
fn blend_round(s: &mut Session, (first, from): (NodeId, Point), (last, to): (NodeId, Point), bends: &[Point]) -> NodeId {
    let g = id_of(&s.execute("object.blend.make", &json!({"ids": [first.0, last.0], "steps": 1, "orientation": "path"})).unwrap());
    for (i, bend) in bends.iter().enumerate() {
        let start = if i == 0 { from } else { bends[i - 1] };
        let on = start.midpoint(to);
        s.execute("object.blend.spine.addAnchor", &json!({"id": g.0, "x": on.x, "y": on.y})).unwrap();
        s.execute("object.blend.spine.moveAnchor", &json!({"id": g.0, "anchor": i + 1, "x": bend.x, "y": bend.y})).unwrap();
    }
    g
}

/// A bar (220, 240)–(280, 260) that its blend draws turned a quarter turn, as (240, 220)–(260, 280).
fn quarter_turned_bar(s: &mut Session) -> NodeId {
    let a = rect(s, (50.0, 50.0), (20.0, 20.0));
    let bar = rect(s, (250.0, 250.0), (60.0, 20.0));
    blend_round(s, (a, Point::new(50.0, 50.0)), (bar, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    bar
}

/// The anchors of path `id` where the canvas draws them.
fn drawn(s: &Session, id: NodeId) -> Vec<Point> {
    drawn_object(&s.doc().unwrap().doc, id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect()
}

/// Asserts that `at` are `want`, within the rounding of a turn and its inverse.
#[track_caller]
fn assert_at(at: &[Point], want: &[Point], why: &str) {
    assert!(at.len() == want.len() && at.iter().zip(want).all(|(a, w)| a.distance(*w) < 1e-6), "{why}: {at:?}, not {want:?}");
}

/// `at` with the points `moved` moved by (`dx`, `dy`).
fn with_moved(at: &[Point], moved: &[usize], (dx, dy): (f64, f64)) -> Vec<Point> {
    at.iter().enumerate().map(|(i, p)| if moved.contains(&i) { *p + craft_geom::Vec2::new(dx, dy) } else { *p }).collect()
}
