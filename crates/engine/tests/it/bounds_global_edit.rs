use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

fn run(s: &mut Session, cmd: &str, params: Value) -> Value {
    s.execute(cmd, &params).unwrap_or_else(|err| panic!("{cmd}: {err}"))
}

fn rectangle(s: &mut Session, x: f64) -> NodeId {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": 100, "width": 9, "height": 50}))["id"].as_u64().unwrap();
    run(s, "paint.setStroke", json!({"none": true}));
    NodeId(id)
}

fn geometric(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

#[test]
fn transform_review_global_edit_routes_the_candidate_before_ranking() {
    for (mixed, align_model) in [(false, true), (true, true), (false, false)] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 400}));
        let partner = rectangle(&mut s, 91.0);
        let model = rectangle(&mut s, 101.0);
        let aligned = if align_model { model } else { partner };
        run(&mut s, "object.setPixelAligned", json!({"id": aligned.0}));
        let wire =
            run(&mut s, "connector.create", json!({"start": {"object": partner.0, "port": "right"}, "end": [105, 165]}))["id"].as_u64().unwrap();
        let path = mixed.then(|| run(&mut s, "path.create", json!({"d": "M105 110 L180 180"}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [model.0]}));
        let global = run(&mut s, "select.globalEdit", json!({"appearance": false, "size": true}));
        assert_eq!(global["count"], 2, "{global}");
        run(&mut s, "select.set", json!({"ids": [model.0, wire]}));
        if let Some(line) = path {
            run(&mut s, "select.anchors", json!({"id": line, "anchors": [[0, 0]], "mode": "add"}));
        }
        // The propagated partner moves its port from x=100 to the model's right
        // edge minus 10. The first fit is closer after propagation moves that port.
        let (x, requested, expected) = if align_model { (100.2, 11.4, 11.0) } else { (98.0, 10.6, 10.0) };
        run(&mut s, "object.setBounds", json!({"basis": "page", "reference": 0, "x": x, "width": requested}));
        let bounds = s.selection_page_bounds().unwrap();
        assert!((bounds.width() - expected).abs() < 1e-9, "mixed={mixed}, align_model={align_model}: {bounds:?}");
        assert!((geometric(&s, NodeId(wire)).x0 - geometric(&s, partner).x1).abs() < 1e-9);
    }
}

#[test]
fn transform_review_unrelated_global_edit_does_not_round_connector_resize() {
    for mixed in [false, true] {
        for preview in [false, true] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 400, "height": 400}));
            let port = rectangle(&mut s, 91.0);
            let aligned = rectangle(&mut s, 101.0);
            run(&mut s, "object.setPixelAligned", json!({"id": aligned.0}));
            let wire = NodeId(
                run(&mut s, "connector.create", json!({"start": {"object": port.0, "port": "right"}, "end": [105, 165]}))["id"].as_u64().unwrap(),
            );
            let path = mixed.then(|| run(&mut s, "path.create", json!({"d": "M105 110 L180 180"}))["id"].as_u64().unwrap());
            run(&mut s, "select.set", json!({"ids": [aligned.0]}));
            assert_eq!(run(&mut s, "select.globalEdit", json!({"appearance": false, "size": true}))["count"], 2);
            run(&mut s, "select.set", json!({"ids": [wire.0]}));
            if let Some(line) = path {
                run(&mut s, "select.anchors", json!({"id": line, "anchors": [[0, 0]], "mode": "add"}));
            }
            let params = json!({"basis": "page", "reference": 0, "x": 103.0, "width": 11.4});
            if preview {
                s.begin_interaction("Resize").unwrap();
                s.preview("object.setBounds", &params).unwrap();
            } else {
                run(&mut s, "object.setBounds", params);
            }
            let bounds = geometric(&s, wire);
            // Routing puts the bound end back at x=100. The free end stays where the fit put it.
            assert!((bounds.x0 - 100.0).abs() < 1e-9 && (bounds.x1 - 114.4).abs() < 1e-9, "mixed={mixed}, preview={preview}: {bounds:?}");
        }
    }
}
