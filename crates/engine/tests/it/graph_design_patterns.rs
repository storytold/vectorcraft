//! Synthetic patterned designs retain the transform needed to regenerate their artwork.

use craft_geom::{Affine, Point};
use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, NodeId, generated::GeneratedArt};
use vectorcraft_engine::Session;

fn retained_patterns(s: &Session, id: NodeId) -> Vec<(Affine, Affine)> {
    let mut records = vec![];
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| {
        if let Some(generated) = &n.extras().generated {
            let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("the generated design lost its pattern") };
            records.push((generated.pattern_transform, xf));
        }
    });
    assert!(!records.is_empty(), "the graph retains its generated designs");
    records
}

#[test]
fn graph_design_retained_pattern_transforms_follow_redraw() {
    let csv = ",A,B\nFirst,3,2\nSecond,5,4";
    let source = Affine::translate((3.0, 7.0));
    let points = [Point::ZERO, Point::new(1.0, 0.0), Point::new(0.0, 1.0)];
    for kind in ["column", "line"] {
        for angle in [0, 30] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
            let shape = s.execute("shape.rectangle", &json!({"x": 600, "y": 600, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [shape]})).unwrap();
            let art = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            s.edit("Synthetic design", |d, _| {
                let n = d.node_mut(art).unwrap();
                n.appearance = Appearance::basic(Paint::Pattern { pattern: "Dots".into(), xf: source }, Paint::None, 0.0).into();
                n.extras_mut().generated = Some(Box::new(GeneratedArt::new("fixture.tiles", "Tiles", Default::default())));
                Ok(())
            })
            .unwrap();
            s.execute("graph.design", &json!({"new": "Tiles"})).unwrap();
            let id = NodeId(
                s.execute("graph.create", &json!({"type": kind, "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
                    .as_u64()
                    .unwrap(),
            );
            let command = if kind == "column" { "graph.column" } else { "graph.marker" };
            s.execute(command, &json!({"id": id.0, "design": "Tiles"})).unwrap();
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            // Rotate about the page origin to isolate the axes transform from design fitting.
            s.execute("object.rotate", &json!({"angle": angle, "origin": [0, 0], "patterns": true})).unwrap();
            s.execute("object.rotateBoundingBox", &json!({"angle": 20})).unwrap();
            let before = retained_patterns(&s, id);
            assert!(s.execute(command, &json!({"id": id.0, "design": "Missing"})).is_err());
            assert_eq!(retained_patterns(&s, id), before, "a rejected design edit preserves retained transforms");
            s.execute("graph.setData", &json!({"id": id.0, "csv": csv})).unwrap();
            let after = retained_patterns(&s, id);
            assert_eq!(after.len(), before.len());
            for ((was, shown), (now, drawn)) in before.iter().zip(&after) {
                for p in points {
                    assert!((*was * p).distance(*now * p) < 1e-6, "{kind}, {angle}: retained tiles stay with the design");
                    assert!((*shown * p).distance(*drawn * p) < 1e-6, "{kind}, {angle}: visible tiles stay with the design");
                }
            }
        }
    }
}
