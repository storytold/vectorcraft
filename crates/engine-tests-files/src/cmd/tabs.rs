mod tests {
    use serde_json::json;

    use crate::Session;

    /// A paragraph that already holds more than 256 stops (from a file) can lose them one at a
    /// time: a list no longer than every targeted paragraph's own is taken, a longer one is not, and
    /// a paragraph with fewer stops targeted beside it keeps the limit.
    #[test]
    fn stops_can_be_removed_from_a_paragraph_holding_more_than_the_limit() {
        use vectorcraft_doc::{NodeId, NodeKind, TabAlign, TabStop};
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb\nc\td"})).unwrap()["id"].as_u64().unwrap());
        let held: Vec<TabStop> =
            (0..300).map(|i| TabStop { position: f64::from(i), align: TabAlign::Left, leader: String::new(), align_on: '.' }).collect();
        s.edit("Load", |d, _| {
            if let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) {
                t.edit_paras(None, |pa| pa.tabs = held.clone());
            }
            Ok(())
        })
        .unwrap();
        let list = |n: i32| json!({ "stops": (0..n).map(|i| json!({"position": i})).collect::<Vec<_>>() });
        assert!(s.execute("text.tabs.set", &list(301)).unwrap_err().to_string().contains("at most 256 tab stops"));
        assert_eq!(s.execute("text.tabs.set", &list(299)).unwrap()["stops"], json!(299));
        assert_eq!(s.execute("text.tabs.get", &json!({})).unwrap()["stops"].as_array().unwrap().len(), 299);
        // The second paragraph (bytes 4 on) now holds 2 stops: 298 for both paragraphs is refused,
        // and 298 for the first alone is taken.
        s.execute("text.tabs.set", &json!({"stops": [{"position": 1}, {"position": 2}], "start": 4, "end": 4})).unwrap();
        let mut both = list(298);
        assert!(s.execute("text.tabs.set", &both).is_err());
        both["start"] = json!(0);
        both["end"] = json!(0);
        assert_eq!(s.execute("text.tabs.set", &both).unwrap()["stops"], json!(298));
    }

    #[test]
    fn set_get_clear_tabs() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 20, "text": "Item\t9.99"})).unwrap();
        s.execute("text.tabs.set", &json!({"stops": [{"position": 200, "align": "decimal"}, {"position": 80, "leader": "."}]})).unwrap();
        let g = s.execute("text.tabs.get", &json!({})).unwrap();
        assert_eq!(g["stops"][0]["position"], json!(80.0));
        assert_eq!(g["stops"][0]["leader"], json!("."));
        assert_eq!(g["stops"][1]["align"], json!("decimal"));
        assert!(s.execute("text.tabs.set", &json!({"stops": [{"position": 10, "align": "diagonal"}]})).is_err());
        s.execute("text.tabs.clear", &json!({})).unwrap();
        assert_eq!(s.execute("text.tabs.get", &json!({})).unwrap()["stops"], json!([]));
    }

    /// Setting the stops every targeted paragraph already holds records no undo step. When one
    /// targeted paragraph holds other stops, the command still sets them all.
    #[test]
    fn setting_the_same_stops_records_no_undo_step() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb\nc\td"})).unwrap();
        let stops = json!({"stops": [{"position": 0}, {"position": 20, "leader": "."}]});
        s.execute("text.tabs.set", &stops).unwrap();
        let undo = |s: &Session| s.active().unwrap().history.undo.len();
        let before = undo(&s);
        s.execute("text.tabs.set", &stops).unwrap();
        s.execute("text.tabs.set", &json!({"stops": [{"position": 20, "leader": "."}, {"position": 0}]})).unwrap();
        assert_eq!(undo(&s), before);
        s.execute("text.tabs.clear", &json!({})).unwrap();
        s.execute("text.tabs.clear", &json!({})).unwrap();
        assert_eq!(undo(&s), before + 1);
        // The second paragraph (bytes 4 on) takes other stops; setting the first paragraph's stops
        // on both paragraphs changes the second.
        s.execute("text.tabs.set", &stops).unwrap();
        s.execute("text.tabs.set", &json!({"stops": [{"position": 50}], "start": 4, "end": 4})).unwrap();
        let before = undo(&s);
        s.execute("text.tabs.set", &stops).unwrap();
        assert_eq!(undo(&s), before + 1);
        assert_eq!(s.execute("text.tabs.get", &json!({"start": 4})).unwrap()["stops"][1]["position"], json!(20.0));
    }

    /// #1877: a leader set the way the Tabs panel sets it fills the tab's gap with its dots.
    #[test]
    fn tab_leader_fills_the_gap_with_its_characters() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "AAA\t20", "size": 12})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.tabs.set", &json!({"stops": [{"position": 200, "align": "left", "leader": ".", "alignOn": "."}]})).unwrap();
        let st = s.doc().unwrap();
        let Some(vectorcraft_doc::NodeKind::Text(t)) = st.doc.node(vectorcraft_doc::NodeId(id)).map(|n| &n.kind) else { panic!() };
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let x_of = |b: usize| lay.glyphs.iter().find(|g| g.byte == b).unwrap().origin.x;
        let (from, to) = (x_of(3), x_of(4));
        assert!(to - from > 150.0, "{from}..{to}");
        // Contours drawn inside the gap: only the leader's dots can be there.
        let mut dots = 0;
        for g in &lay.glyphs {
            let mut contours: Vec<kurbo::BezPath> = vec![];
            for el in g.outline.elements() {
                match (el, contours.last_mut()) {
                    (kurbo::PathEl::MoveTo(_), _) | (_, None) => contours.push(kurbo::BezPath::from_vec(vec![*el])),
                    (_, Some(c)) => c.push(*el),
                }
            }
            for c in contours {
                let r = kurbo::Shape::bounding_box(&c);
                if r.x0 > from - 1e-6 && r.x1 < to + 1e-6 {
                    assert!(r.width() < 3.0 && r.height() < 3.0, "not a dot: {r:?}");
                    dots += 1;
                }
            }
        }
        assert!(dots > 30, "{dots} dots in a {} pt gap", to - from);
    }
}
