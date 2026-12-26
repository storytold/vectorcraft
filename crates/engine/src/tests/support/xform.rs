fn session() -> Session {
    let mut s = Session::new();
    // Separately created fixtures must compare equal across clock ticks.
    s.execute("file.new", &json!({"width": 800, "height": 600, "created": null})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

/// Returns a session with a group of two rectangles and a rectangle to its right, both selected.
fn group_and_rect() -> Session {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 40.0, 40.0);
    let b = rect(&mut s, 160.0, 100.0, 40.0, 40.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    rect(&mut s, 220.0, 100.0, 40.0, 40.0);
    s.execute("select.all", &json!({})).unwrap();
    s
}

/// Sends `kind` at `(x, y)` to the active tool, with Alt held when `alt` is set.
fn drag_at(s: &mut Session, kind: PointerKind, (x, y): (f64, f64), alt: bool) {
    let mods = Mods { alt, ..Mods::default() };
    s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), ViewInfo::default()).unwrap();
}

/// Sets Preferences › Selection & Anchor Display › Alt-Drag Keeps the Copy When Alt Is Released
/// First.
fn keep_copy(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "altDragKeepsCopy", "value": on})).unwrap();
}

/// Returns a session with three squares side by side, `a`, `b` and `c` from the bottom of the
/// stack up, and `b` selected; and their ids.
fn three_squares() -> (Session, [NodeId; 3]) {
    let mut s = session();
    let ids = [100.0, 200.0, 300.0].map(|x| rect(&mut s, x, 100.0, 40.0, 40.0));
    s.execute("select.set", &json!({"ids": [ids[1].0]})).unwrap();
    (s, ids)
}

/// Returns a session with the grid and the square of [`persp_session`], the grid shown with its
/// right plane active, and a group of two squares attached to the right plane beside the square,
/// with the square and the group selected; and the square's id.
fn square_and_group_in_perspective() -> (Session, NodeId) {
    let (mut s, square) = persp_session();
    let a = rect(&mut s, 525.0, 390.0, 20.0, 20.0);
    let b = rect(&mut s, 550.0, 390.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    s.execute("perspective.attach", &json!({"ids": [group], "plane": "right"})).unwrap();
    s.execute("perspective.grid.show", &json!({"visible": true})).unwrap();
    s.execute("perspective.plane.set", &json!({"plane": "right"})).unwrap();
    s.execute("select.set", &json!({"ids": [square.0, group]})).unwrap();
    (s, square)
}

/// Returns the press and the three moves of an Alt-drag on [`square_and_group_in_perspective`]: from
/// the middle of `square`, 10 pt apart along the right plane, or with `widget`, from the right
/// plane's widget, 4 pt apart to the left.
fn persp_drag(s: &Session, square: NodeId, widget: bool) -> [(f64, f64); 4] {
    let g = grid(s);
    let xy = |p: Point| (p.x, p.y);
    if widget {
        let (_, w) = g.plane_widgets().into_iter().find(|(p, _)| *p == Plane::Right).unwrap();
        [0.0, 4.0, 8.0, 12.0].map(|dx| xy(w + Vec2::new(-dx, 0.0)))
    } else {
        let c = bounds_of(&plane_pts(s, square, Plane::Right, 0.0)).center();
        let h = g.homography(Plane::Right).unwrap();
        [0.0, 10.0, 20.0, 30.0].map(|du| xy(h.apply(c + Vec2::new(du, 0.0)).unwrap()))
    }
}

/// A 2 × 2 px image placed at (0, 0)–(100, 100), selected.
fn placed_image(s: &mut Session) -> NodeId {
    s.edit("Place", |d, sel| {
        d.images.insert("pic".into(), vectorcraft_doc::ImageBlob::png(vec![]));
        let id = d.alloc_id();
        let im = vectorcraft_doc::ImageObject {
            key: "pic".into(),
            width: 2,
            height: 2,
            xf: craft_geom::Affine::scale(50.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        d.insert(d.default_layer(), 0, Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}
