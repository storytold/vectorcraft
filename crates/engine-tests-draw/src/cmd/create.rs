use craft_geom::{Anchor, AnchorKind, Point};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::{EngineError, Session};

mod path_create_tests {
    use super::*;

    #[test]
    fn path_create_corrects_svg_arcs_and_rejects_invalid_input_atomically() {
        let mut session = Session::new();
        session.execute("file.new", &json!({})).unwrap();
        let created = session.execute("path.create", &json!({"d": "M50 150 A0.000001 0.000001 0 0 , 1 150 150"})).unwrap();
        let id = NodeId(created["id"].as_u64().unwrap());
        let active = session.active().unwrap();
        let path = active.doc.node(id).unwrap().path_data().unwrap();
        assert!(path.bounds().unwrap().height() > 49.0);
        let revision = active.revision;
        let selection = active.selection.clone();

        for invalid in ["M0 0 L5 5 A10".into(), format!("M0 0 A10 10 0 0 1 20 0 {}", "h1 ".repeat(100_000))] {
            assert!(matches!(session.execute("path.create", &json!({"d": invalid})), Err(EngineError::BadParams { .. })));
            let active = session.active().unwrap();
            assert_eq!(active.revision, revision);
            assert_eq!(active.selection, selection);
        }
    }

    #[test]
    fn path_create_preserves_move_only_subpaths() {
        let mut session = Session::new();
        session.execute("file.new", &json!({})).unwrap();
        for (segment, expected_segments) in [("A10 10 0 0 1 20 0", 2), ("L20 0", 1)] {
            let d = format!("M100 100 M0 0 {segment} M200 200");
            let created = session.execute("path.create", &json!({"d": d})).unwrap();
            let id = NodeId(created["id"].as_u64().unwrap());
            let path = session.active().unwrap().doc.node(id).unwrap().path_data().unwrap();

            let [first, contour, last] = path.subpaths.as_slice() else { panic!("expected three editable subpaths for {d}") };
            assert_eq!(first.anchors.to_vec(), [Anchor::corner(Point::new(100.0, 100.0))]);
            assert_eq!(last.anchors.to_vec(), [Anchor::corner(Point::new(200.0, 200.0))]);
            assert_eq!(contour.segment_count(), expected_segments);
        }
    }

    #[test]
    fn path_create_preserves_smooth_shorthand_and_arc_joins() {
        let mut session = Session::new();
        session.execute("file.new", &json!({})).unwrap();
        let d = "M0 0 C2 4 8 4 10 0 S18 -4 20 0 Q25 5 30 0 T40 0 A10 10 0 0 1 60 0";
        let created = session.execute("path.create", &json!({"d": d})).unwrap();
        let id = NodeId(created["id"].as_u64().unwrap());
        let path = session.active().unwrap().doc.node(id).unwrap().path_data().unwrap();
        let anchors = &path.subpaths[0].anchors;
        for index in [1, 3, 5] {
            assert_eq!(anchors[index].kind, AnchorKind::Smooth, "join {index}");
        }
        assert_eq!(anchors[2].kind, AnchorKind::Corner);
    }
}
