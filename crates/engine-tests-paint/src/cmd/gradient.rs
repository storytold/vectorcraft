use std::sync::Arc;

use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

mod tests {
    use super::*;
    use vectorcraft_color::Color;

    #[test]
    fn fill_paint_snapshots_follow_text_scope_and_report_missing_targets() {
        let mut s = Session::new();
        assert!(s.gradient_fill_paints().is_err());
        s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
        let a = s
            .execute("text.create", &json!({"x": 10, "y": 10, "text": "First frame ".repeat(40), "area": {"width": 150, "height": 60}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        s.execute("text.thread.create", &json!({})).unwrap();
        let red = Paint::solid(Color::rgb8(200, 20, 30));
        let blue = Paint::solid(Color::rgb8(20, 30, 200));
        s.edit("Text fixture", |doc, _| {
            for (id, paint) in [(a, &red), (b, &blue)] {
                let NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text frame") };
                assert!(!text.plain_text().is_empty());
                for run in &mut text.runs {
                    run.style.fill = paint.clone();
                }
            }
            Ok(())
        })
        .unwrap();
        s.select_tool("type", Default::default()).unwrap();
        s.set_tool_option("textSelection", &json!({"id": b, "start": 0, "end": 1}));
        let (first, paints) = s.gradient_fill_paints().unwrap();
        assert_eq!(first, blue);
        assert!(paints.all_paints_match(|p| p == &blue));
        s.set_tool_option("selectAll", &json!({"story": [a, b], "editing": b}));
        let (first, paints) = s.gradient_fill_paints().unwrap();
        assert_eq!(first, red, "the whole story starts with its first frame");
        assert!(!paints.all_paints_match(|p| p == &red), "later frames participate");
        s.set_tool_option("select", &json!({"start": 0, "end": 0}));
        assert!(s.gradient_fill_paints().unwrap().1 == s.gradient_edit_paints(false).unwrap(), "a caret retains whole-object scope");
        s.set_tool_option("textSelection", &json!({"id": u64::MAX, "start": 0, "end": 1}));
        assert!(s.gradient_fill_paints().is_err(), "a vanished text target is reported");
    }

    #[test]
    fn selected_story_fill_snapshot_includes_empty_frames() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
        let a =
            s.execute("text.create", &json!({"x": 10, "y": 10, "text": "AB", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        s.execute("text.thread.create", &json!({})).unwrap();
        let red = Paint::solid(Color::rgb8(200, 20, 30));
        let blue = Paint::solid(Color::rgb8(30, 20, 200));
        for empty_first in [false, true] {
            s.edit("Text fixture", |doc, _| {
                for (id, empty) in [(a, empty_first), (b, !empty_first)] {
                    let NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text frame") };
                    text.runs.truncate(1);
                    text.runs[0].text = if empty { "" } else { "AB" }.into();
                    text.runs[0].style.fill = red.clone();
                    // Type too tall for the first frame flows to the second one and leaves the first one empty.
                    text.runs[0].style.size = if empty_first { 100.0 } else { 12.0 };
                }
                Ok(())
            })
            .unwrap();
            // An edit lays the thread out again and gives the empty frame the story's fill. A fill of its own is set on
            // the document directly.
            let doc = Arc::make_mut(&mut s.active_mut().unwrap().doc);
            for (id, empty) in [(a, empty_first), (b, !empty_first)] {
                let NodeKind::Text(text) = &mut doc.node_mut(NodeId(id)).unwrap().kind else { panic!("text frame") };
                assert_eq!(text.plain_text(), if empty { "" } else { "AB" }, "the text of frame {id} with the first frame empty: {empty_first}");
                if empty {
                    text.runs[0].style.fill = blue.clone();
                }
            }
            s.select_tool("type", Default::default()).unwrap();
            s.set_tool_option("textSelection", &json!({"id": if empty_first { b } else { a }, "start": 0, "end": 1}));
            s.set_tool_option("selectAll", &json!({"story": [a, b], "editing": if empty_first { b } else { a }}));
            let (first, paints) = s.gradient_fill_paints().unwrap();
            assert_eq!(first, if empty_first { blue.clone() } else { red.clone() }, "the first frame supplies its actual fill");
            assert!(paints.all_paints_match(|p| p == &red || p == &blue), "each frame retains its fill");
            assert!(!paints.all_paints_match(|p| p == &red), "the empty frame participates");
            assert!(!paints.all_paints_match(|p| p == &blue), "the frame with text participates");
            let color = first.color().unwrap();
            let ramp = s.gradient_from_fill_color(&first).unwrap();
            s.execute("paint.setFill", &json!({"gradient": vectorcraft_tools::params::gradient_params(&ramp)})).unwrap();
            for id in [a, b] {
                let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text frame") };
                assert!(text.runs.iter().all(|run| matches!(&run.style.fill, Paint::Gradient(g) if g.gradient.stops[0].color == color)));
            }
        }
    }
}
