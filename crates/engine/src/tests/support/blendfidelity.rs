fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn steps(s: &Session, g: NodeId) -> Vec<Node> {
    vectorcraft_doc::live::expand_live(&node(s, g))
}

fn make(s: &mut Session, ids: &[NodeId], steps: u32) -> NodeId {
    id_of(&s.execute("object.blend.make", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "steps": steps})).unwrap())
}

/// A dimension with the shape it measures and two blends, all selected, and the generation budget
/// that one of the blends fits. Expand lifts the dimension out first, and is then refused.
fn dimension_and_two_blends(s: &mut Session) -> (NodeId, NodeId, NodeId, usize) {
    let shape = rect(s, 0.0, 300.0, 100.0, 100.0);
    let source = json!({"kind": "segment", "edge": {"node": shape.0, "subpath": 0, "segment": 0}});
    let dimension = id_of(&s.execute("dimension.create", &json!({"source": source})).unwrap());
    let mut blend = |y| {
        let (a, b) = (rect(s, 0.0, y, 10.0, 10.0), rect(s, 100.0, y, 10.0, 10.0));
        make(s, &[a, b], 1)
    };
    let (a, b) = (blend(0.0), blend(100.0));
    let one_blend = steps(s, a).len() + 1;
    s.execute("select.set", &json!({"ids": [dimension.0, shape.0, a.0, b.0]})).unwrap();
    (dimension, a, b, one_blend)
}

pub(crate) fn stretched_blend(d: &mut vectorcraft_doc::Document) -> Node {
    use craft_geom::{Affine, PathData, SubPath};
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let mut children: Vec<_> = [[(-4.0, 0.0), (4.0, -1.0), (0.0, 2.0)], [(0.0, -2.0), (2.0, 1.0), (-1.0, 1.0)]]
        .into_iter()
        .map(|points| {
            let path = PathData::single(SubPath::polyline(&points.map(|(x, y)| Point::new(x, y)), true));
            Arc::new(Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default_art()))
        })
        .collect();
    let mut spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
    spec.matches = vectorcraft_doc::blend::blend_matches(&children, &spec);
    for child in &mut children {
        Arc::make_mut(child).transform(Affine::scale_non_uniform(1.0, 4.0), false);
    }
    let mut fresh = spec.clone();
    fresh.matches.clear();
    assert_ne!(
        vectorcraft_doc::blend::blend_expand(&children, &spec)[1].path_data(),
        vectorcraft_doc::blend::blend_expand(&children, &fresh)[1].path_data()
    );
    Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) })
}

pub(crate) fn blend_middle(node: &Node) -> craft_geom::PathData {
    let NodeKind::Blend { children, spec } = &node.kind else { panic!("expected a live blend") };
    vectorcraft_doc::blend::blend_expand(children, spec)[1].path_data().unwrap().clone()
}
