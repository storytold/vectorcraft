fn graph(s: &mut Session, ty: &str) -> NodeId {
    let csv = ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6";
    NodeId(
        s.execute("graph.create", &json!({"type": ty, "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"].as_u64().unwrap(),
    )
}

fn group<'a>(n: &'a vectorcraft_doc::Node, name: &str) -> &'a vectorcraft_doc::Node {
    n.children().unwrap().iter().find(|c| c.name.as_deref() == Some(name)).unwrap_or_else(|| panic!("no {name}"))
}

/// The generated group stored for series `index`, not a sibling that happens to share its name.
fn series(n: &vectorcraft_doc::Node, index: u32) -> &vectorcraft_doc::Node {
    n.children().unwrap().iter().find(|c| c.extras().series_index == Some(index)).unwrap_or_else(|| panic!("no series {index}"))
}

/// The anchors of each shape of both series of graph `g` (its columns among them), and its box angle, in paint order.
fn series_shapes(g: &vectorcraft_doc::Node) -> Vec<(Vec<craft_geom::Point>, f64)> {
    let mut out = vec![];
    for index in 0..2 {
        series(g, index).walk(&mut |n| {
            if n.children().is_none() {
                let corners = n.path_data().map(|p| p.anchors().map(|(_, _, an)| an.p).collect()).unwrap_or_default();
                out.push((corners, n.bbox_angle));
            }
        });
    }
    out
}

/// The shapes `now` ([`series_shapes`]) have the places and the box angles of `was`. There is at least one.
fn assert_same_shapes(was: &[(Vec<craft_geom::Point>, f64)], now: &[(Vec<craft_geom::Point>, f64)], what: &str) {
    assert_eq!(was.len(), now.len(), "{what}");
    assert!(!was.is_empty(), "{what}");
    for ((wp, wa), (np, na)) in was.iter().zip(now) {
        assert!((wa - na).abs() < 1e-6, "{what}: a column at {wa}° is now at {na}°");
        assert_eq!(wp.len(), np.len(), "{what}");
        for (a, b) in wp.iter().zip(np) {
            assert!(a.distance(*b) < 1e-6, "{what}: a column corner at {a:?} is now at {b:?}");
        }
    }
}

/// A column graph whose series 0 draws the design "Square": the graph, series 0's first copy of the design, a path
/// inside that copy, and the first mark of series 1, drawn plain.
fn design_art() -> (Session, NodeId, NodeId, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let id = graph(&mut s, "column");
    save_design(&mut s, "Square");
    s.execute("graph.column", &json!({"id": id.0, "seriesIndexes": [0], "design": "Square"})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    let copy = series(&n, 0).children().unwrap()[0].clone();
    assert!(matches!(copy.kind, NodeKind::Group { .. }));
    let mut art = vec![];
    copy.walk(&mut |m| {
        if matches!(m.kind, NodeKind::Path { .. }) {
            art.push(m.id);
        }
    });
    let mark = series(&n, 1).children().unwrap()[0].clone();
    assert!(matches!(mark.kind, NodeKind::Path { .. }));
    (s, id, copy.id, art[0], mark.id)
}

/// The colors of series `index`'s marks: each mark's top fill and stroke paint and its stroke weight.
fn marks_of(s: &Session, id: NodeId, index: u32) -> Vec<(Paint, Paint, f64)> {
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    let marks = series(&n, index).children().unwrap().to_vec();
    marks.iter().map(|m| (m.appearance.fill_paint(), m.appearance.stroke_paint(), m.appearance.stroke_width())).collect()
}

/// The topmost fill (`true`) or stroke (`false`) row of `mark`.
fn top_row(s: &Session, mark: NodeId, fill: bool) -> usize {
    s.doc().unwrap().doc.node(mark).unwrap().appearance.items.iter().rposition(|it| it.is_fill() == fill).unwrap()
}

/// The box a gradient on `mark`'s fill (`stroke` false) or stroke is placed on.
fn paint_box_of(mark: &vectorcraft_doc::Node, stroke: bool) -> craft_geom::Rect {
    let b = mark.geometric_bounds().unwrap();
    if stroke { vectorcraft_doc::appearance::stroke_paint_bounds(b, mark.appearance.stroke_width()) } else { b }
}

/// A new column graph, the fill of series 0's marks and those marks' ids.
fn column_marks() -> (Session, NodeId, Paint, Vec<NodeId>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let id = graph(&mut s, "column");
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    let marks = series(&n, 0).children().unwrap().to_vec();
    (s, id, marks[0].appearance.fill_paint(), marks.iter().map(|m| m.id).collect())
}

/// The first thin line of series 0, and every other path of the series (its markers and legend swatch).
fn line_parts(s: &Session, id: NodeId) -> (vectorcraft_doc::Node, Vec<vectorcraft_doc::Node>) {
    let parts = series_parts(s, id, 0);
    let (lines, others): (Vec<_>, Vec<_>) =
        parts.into_iter().partition(|m| m.appearance.fill_paint().is_none() && m.appearance.stroke_width() == 1.0);
    (lines[0].clone(), others)
}

/// Run `case` on each of `cases`, and fail naming every case that failed, not only the first one.
fn every_case<T: std::fmt::Debug>(cases: impl IntoIterator<Item = T>, case: impl Fn(&T)) {
    let failed: Vec<T> = cases.into_iter().filter(|c| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| case(c))).is_err()).collect();
    assert!(failed.is_empty(), "failed cases: {failed:?}");
}

fn spec(s: &Session, id: NodeId) -> GraphSpec {
    s.doc().unwrap().doc.node(id).unwrap().extras().graph.as_deref().unwrap().clone()
}

fn two_scale_graph(s: &mut Session) -> NodeId {
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let csv = ",a,b\nQ1,10,1000\nQ2,5,500";
    NodeId(
        s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    )
}

/// A graph design: a 10 × 10 rectangle at the back and a 20-wide ellipse over it, saved as `name`.
fn save_design(s: &mut Session, name: &str) {
    let r = s.execute("shape.rectangle", &json!({"x": 600, "y": 600, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let e = s.execute("shape.ellipse", &json!({"x": 595, "y": 600, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [r, e]})).unwrap();
    s.execute("graph.design", &json!({"new": name})).unwrap();
}

/// A new document with a graph of type `ty` whose marks draw the design "Tag", a line of type. The design's type has half
/// the width it takes in the fonts there are, as another font would give it, and the graph is drawn with it so.
fn graph_of_narrow_tags(ty: &str) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let text = s.execute("text.create", &json!({"x": 600, "y": 600, "text": "Tag", "size": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [text]})).unwrap();
    s.execute("graph.design", &json!({"new": "Tag"})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut std::sync::Arc::make_mut(&mut d.graph_designs[0].art).kind else { panic!("the design is a line of type") };
    let laid = t.cached_bounds.unwrap();
    t.cached_bounds = Some(craft_geom::Rect::new(laid.x0, laid.y0, laid.x0 + laid.width() / 2.0, laid.y1));
    let id = graph(&mut s, ty);
    let command = if ty == "line" { "graph.marker" } else { "graph.column" };
    s.execute(command, &json!({"id": id.0, "design": "Tag"})).unwrap();
    (s, id)
}

/// The copies of designs in `n`, each with its id and its box, in paint order. There is at least one.
fn design_copies(n: &vectorcraft_doc::Node) -> Vec<(NodeId, craft_geom::Rect)> {
    let mut copies = vec![];
    n.walk(&mut |m| {
        if m.extras().graph_design_art {
            copies.push((m.id, m.geometric_bounds().unwrap()));
        }
    });
    assert!(!copies.is_empty(), "the graph draws its design");
    copies
}

/// The copies `now` ([`design_copies`]) are those of `was`, in the same boxes.
fn assert_same_copies(was: &[(NodeId, craft_geom::Rect)], now: &[(NodeId, craft_geom::Rect)], what: &str) {
    assert_eq!(was.iter().map(|(id, _)| *id).collect::<Vec<_>>(), now.iter().map(|(id, _)| *id).collect::<Vec<_>>(), "{what}");
    for ((_, a), (_, b)) in was.iter().zip(now) {
        let moved = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1];
        assert!(moved.iter().all(|by| by.abs() < 1e-6), "{what}: {a:?} became {b:?}");
    }
}

/// The marks of series `index` (legend swatch last) and their bounds.
fn series_parts(s: &Session, id: NodeId, index: u32) -> Vec<vectorcraft_doc::Node> {
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    series(&n, index).children().unwrap().iter().map(|c| (**c).clone()).collect()
}

/// Graph design "Coin" in the active document: a 10 × 10 rectangle filled with global swatch "Gold".
fn save_coin_design(s: &mut Session) {
    s.execute("swatch.new", &json!({"name": "Gold", "color": "#d4a017", "global": true})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 600, "y": 600, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Gold", "ids": [r]})).unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("graph.design", &json!({"new": "Coin"})).unwrap();
}

/// Load a saved document holding [`save_coin_design`]'s design as a swatch library (Other
/// Library…) → its id.
fn load_coin_library(s: &mut Session) -> String {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    save_coin_design(&mut src);
    let bytes = vectorcraft_format::save_file(&src.doc().unwrap().doc);
    let p = json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "Coins.vectorcraft"});
    let r = s.execute("swatch.library.load", &p).unwrap();
    assert_eq!(r["graphDesigns"], 1);
    r["library"].as_str().unwrap().to_string()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Whether some object of `n` is filled with a colour linked to swatch `name`.
fn paints_with_swatch(n: &vectorcraft_doc::Node, name: &str) -> bool {
    let mut found = false;
    n.walk(&mut |m| found |= m.appearance.items.iter().any(|it| matches!(it.paint(), Paint::Solid { swatch: Some(w), .. } if w == name)));
    found
}

/// A column design: a `w` × `h` rectangle at the back, a `w`-wide ellipse over its top `top` points and a rectangle
/// over the rest, with a horizontal guide line between them when `guide`, saved as `name`.
fn save_column_design(s: &mut Session, name: &str, (w, h, top): (f64, f64, f64), guide: bool) {
    let shape = |s: &mut Session, kind: &str, x: f64, y: f64, w: f64, h: f64| {
        s.execute(kind, &json!({"x": 600.0 + x, "y": 600.0 + y, "width": w, "height": h})).unwrap()["id"].as_u64().unwrap()
    };
    let mut ids = vec![shape(s, "shape.rectangle", 0.0, 0.0, w, h), shape(s, "shape.ellipse", 0.0, 0.0, w, top)];
    ids.push(shape(s, "shape.rectangle", w / 4.0, top, w / 2.0, h - top));
    if guide {
        let line =
            s.execute("shape.line", &json!({"x1": 600, "y1": 600.0 + top, "x2": 600.0 + w, "y2": 600.0 + top})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        ids.push(line);
    }
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("graph.design", &json!({"new": name})).unwrap();
}

/// A column graph of one series with `values`, its value axis 0 to 50 over 200 points (4 points a unit), the zero
/// line at y = 300.
fn one_series(s: &mut Session, ty: &str, values: &[f64]) -> NodeId {
    let rows: Vec<Vec<f64>> = values.iter().map(|v| vec![*v]).collect();
    let p = json!({"type": ty, "x": 100, "y": 100, "width": 300, "height": 200, "series": ["A"], "rows": rows});
    let id = NodeId(s.execute("graph.create", &p).unwrap()["id"].as_u64().unwrap());
    s.execute("graph.setType", &json!({"id": id.0, "axisMin": 0, "axisMax": 50})).unwrap();
    id
}

/// The bounds of the backmost object (the frame) of each copy of a design inside `n`, a column drawn with it.
fn frames(n: &vectorcraft_doc::Node) -> Vec<craft_geom::Rect> {
    n.children().unwrap().iter().filter_map(|c| c.children()?.first()?.geometric_bounds()).collect()
}

/// A column design with totals: a 10 × 10 rectangle at the back, type "%31" set from 2 points above its top, and a
/// group of type "Votes" inside it and type "%02 and %00" set from 4 points below it, with a horizontal guide line 5
/// points from the top when `guide`, saved as `name`. Returns the points the two totals are set from.
fn save_totals_design(s: &mut Session, name: &str, guide: bool) -> [craft_geom::Point; 2] {
    let id_of = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let frame = id_of(s.execute("shape.rectangle", &json!({"x": 600, "y": 600, "width": 10, "height": 10})).unwrap());
    let above = id_of(s.execute("text.create", &json!({"x": 600, "y": 598, "text": "%31", "size": 4})).unwrap());
    let votes = id_of(s.execute("text.create", &json!({"x": 601, "y": 606, "text": "Votes", "size": 3})).unwrap());
    let below = id_of(s.execute("text.create", &json!({"x": 600, "y": 614, "text": "%02 and %00", "size": 4})).unwrap());
    let origin = |s: &Session, id: u64| match &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.xf * craft_geom::Point::ZERO,
        k => panic!("type: {k:?}"),
    };
    let points = [origin(s, above), origin(s, below)];
    s.execute("select.set", &json!({"ids": [votes, below]})).unwrap();
    let inner = id_of(s.execute("object.group", &json!({})).unwrap());
    let mut ids = vec![frame, above, inner];
    if guide {
        let line = id_of(s.execute("shape.line", &json!({"x1": 600, "y1": 605, "x2": 610, "y2": 605})).unwrap());
        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        s.execute("view.guides.make", &json!({})).unwrap();
        ids.push(line);
    }
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("graph.design", &json!({"new": name})).unwrap();
    points
}

/// The text of each piece of type inside `n`, in paint order.
fn texts_in(n: &vectorcraft_doc::Node) -> Vec<String> {
    let mut out = vec![];
    n.walk(&mut |c| {
        if let NodeKind::Text(t) = &c.kind {
            out.push(t.plain_text());
        }
    });
    out
}

/// The type among `nodes`, each as its text and the point it is set from; each must be type at its own size.
fn totals_of(nodes: &[std::sync::Arc<vectorcraft_doc::Node>]) -> Vec<(String, craft_geom::Point)> {
    nodes
        .iter()
        .map(|n| match &n.kind {
            NodeKind::Text(t) => {
                let [a, b, c, d, x, y] = t.xf.as_coeffs();
                assert_eq!([a, b, c, d], [1.0, 0.0, 0.0, 1.0], "a total keeps its size: {:?}", t.xf);
                (t.plain_text(), craft_geom::Point::new(x, y))
            }
            k => panic!("a total: {k:?}"),
        })
        .collect()
}

fn close(a: craft_geom::Point, b: craft_geom::Point) -> bool {
    (a - b).hypot() < 1e-6
}

fn make(s: &mut Session, ty: &str, csv: &str) -> NodeId {
    NodeId(
        s.execute("graph.create", &json!({"type": ty, "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"].as_u64().unwrap(),
    )
}

/// The Axes and Legend texts with their size and fill, after the graph is drawn again.
fn label_looks(s: &mut Session, id: NodeId) -> Vec<(String, f64, String)> {
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6"})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    let mut out = vec![];
    for g in ["Axes", "Legend"] {
        for c in group(&n, g).children().unwrap() {
            if let NodeKind::Text(t) = &c.kind {
                let st = &t.runs[0].style;
                out.push((t.plain_text(), st.size, st.fill.color().map(|c| c.to_hex()).unwrap_or_default()));
            }
        }
    }
    out
}

fn text_id(s: &Session, id: NodeId, grp: &str, text: &str) -> NodeId {
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    group(&n, grp).children().unwrap().iter().find(|c| matches!(&c.kind, NodeKind::Text(t) if t.plain_text() == text)).unwrap().id
}

/// Every opacity mask in `n` lies on its object, as in the design of [`masked_design_graph`], and is
/// unlinked. There is at least one.
fn masks_lie_on_their_objects(n: &vectorcraft_doc::Node, when: &str) {
    let mut masks = 0;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        let Some(mask) = &n.extras().mask else { return };
        masks += 1;
        assert!(!mask.linked, "{when}: the mask stays unlinked");
        let (object, art) = (n.geometric_bounds().unwrap(), mask.art.geometric_bounds().unwrap());
        let off = (object.x0 - art.x0).abs() + (object.y0 - art.y0).abs() + (object.x1 - art.x1).abs() + (object.y1 - art.y1).abs();
        assert!(off < 1e-6, "{when}: the object is at {object:?} and its mask at {art:?}");
    });
    assert!(masks > 0, "{when}: the copies keep their masks");
}

/// A graph of type `kind`, "column" or "line", that draws its columns or markers with a design that
/// has an unlinked opacity mask, whose art has one too.
fn masked_design_graph(kind: &str) -> (Session, NodeId) {
    use vectorcraft_doc::{Node, OpacityMask};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let mark = NodeId(s.execute("shape.rectangle", &json!({"x": 600, "y": 600, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    s.edit("Masked design", |d, _| {
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(600.0, 600.0, 610.0, 610.0));
        let unlinked = |art: Node| {
            let mut mask = OpacityMask::new(art, true);
            mask.linked = false;
            Some(Box::new(mask))
        };
        let inner = Node::path(d.alloc_id(), shape.clone(), vectorcraft_doc::Appearance::default_art());
        let mut outer = Node::path(d.alloc_id(), shape, vectorcraft_doc::Appearance::default_art());
        outer.extras_mut().mask = unlinked(inner);
        d.node_mut(mark).unwrap().extras_mut().mask = unlinked(outer);
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [mark.0]})).unwrap();
    s.execute("graph.design", &json!({"new": "Masked"})).unwrap();
    let id = graph(&mut s, kind);
    let command = if kind == "column" { "graph.column" } else { "graph.marker" };
    s.execute(command, &json!({"id": id.0, "design": "Masked"})).unwrap();
    (s, id)
}

/// Label `text` of group `grp` of graph `id`.
fn label_node(s: &Session, id: NodeId, grp: &str, text: &str) -> vectorcraft_doc::Node {
    s.doc().unwrap().doc.node(text_id(s, id, grp, text)).unwrap().clone()
}

/// The character style of the first run of label `text` in group `grp`.
fn label_run_style(s: &Session, id: NodeId, grp: &str, text: &str) -> CharStyle {
    let NodeKind::Text(t) = label_node(s, id, grp, text).kind else { panic!("{text} is not type") };
    t.runs[0].style.clone()
}

/// The lines in graph `id`'s Axes group (axis lines, tick marks and a radar graph's rings), in paint order.
fn line_nodes(s: &Session, id: NodeId) -> Vec<vectorcraft_doc::Node> {
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    group(&n, "Axes").children().unwrap().iter().filter(|c| !matches!(c.kind, NodeKind::Text(_))).map(|c| (**c).clone()).collect()
}

/// How line `n` looks: its stroke color (empty without one), stroke weight and object opacity.
fn line_look(n: &vectorcraft_doc::Node) -> (String, f64, f32) {
    let stroke = n.appearance.stroke_paint().color().map(|c| c.to_hex()).unwrap_or_default();
    (stroke, n.appearance.stroke_width(), n.opacity)
}

/// The looks of graph `id`'s lines after it is drawn again: more than three (a radar graph's
/// three spokes come first, then its rings).
fn redrawn_line_looks(s: &mut Session, id: NodeId) -> Vec<(String, f64, f32)> {
    s.execute("graph.setData", &json!({"id": id.0, "csv": ",2024,2025\nQ1,3,2\nQ2,5,4\nQ3,-1,6"})).unwrap();
    let looks: Vec<_> = line_nodes(s, id).iter().map(line_look).collect();
    assert!(looks.len() > 3, "the graph is drawn with its lines: {looks:?}");
    looks
}
