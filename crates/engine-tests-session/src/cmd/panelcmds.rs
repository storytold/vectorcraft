use std::sync::Arc;

use serde_json::json;
use vectorcraft_doc::{Mojikumi, NodeId, NodeKind};
use vectorcraft_engine::Session;

mod mojikumi_tests {
    use super::*;
    use vectorcraft_doc::{MojikumiSet, ParaStyle};

    fn style(s: &Session, id: NodeId) -> &ParaStyle {
        let document = &s.doc().unwrap().doc;
        let NodeKind::Text(text) = &document.node(id).unwrap().kind else { panic!("not a text object") };
        &text.para
    }

    #[test]
    fn selecting_named_mojikumi_and_switching_back_to_a_preset_is_undoable() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let named = MojikumiSet::new("Editorial".into(), Mojikumi::YakumonoHankaku);
        Arc::make_mut(&mut session.doc_mut().unwrap().doc).mojikumi_sets.push(named.clone());
        let result = session.execute("text.create", &json!({"x": 10, "y": 10, "text": "あいう"})).unwrap();
        let id = NodeId(result["id"].as_u64().unwrap());

        assert!(session.execute("text.setFormat", &json!({"id": id.0, "mojikumi": "Absent"})).is_err());
        assert!(style(&session, id).mojikumi_set.is_none());
        session.execute("text.setFormat", &json!({"id": id.0, "mojikumi": "  editorial  "})).unwrap();
        assert_eq!(style(&session, id).mojikumi_set.as_deref(), Some(&named));
        assert_eq!(style(&session, id).mojikumi, named.base);

        session.execute("text.setFormat", &json!({"id": id.0, "mojikumi": "lineEndHalf"})).unwrap();
        assert!(style(&session, id).mojikumi_set.is_none());
        assert_eq!(style(&session, id).mojikumi, Mojikumi::LineEndHalf);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(style(&session, id).mojikumi_set.as_deref(), Some(&named));
    }

    #[test]
    fn paragraph_styles_replace_custom_and_builtin_mojikumi_in_both_directions() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let named = MojikumiSet::new("Editorial".into(), Mojikumi::YakumonoHankaku);
        Arc::make_mut(&mut session.doc_mut().unwrap().doc).mojikumi_sets.push(named.clone());
        let result = session.execute("text.create", &json!({"x": 10, "y": 10, "text": "あいう"})).unwrap();
        let id = NodeId(result["id"].as_u64().unwrap());
        session.execute("paraStyle.new", &json!({"name": "Custom", "attrs": {"mojikumi_set": named}})).unwrap();
        session.execute("paraStyle.new", &json!({"name": "Preset", "attrs": {"mojikumi": "lineEndHalf"}})).unwrap();

        session.execute("paraStyle.apply", &json!({"name": "Custom", "id": id.0})).unwrap();
        assert_eq!(style(&session, id).mojikumi_set.as_deref(), Some(&named));
        assert_eq!(style(&session, id).mojikumi, named.base);

        session.execute("paraStyle.apply", &json!({"name": "Preset", "id": id.0})).unwrap();
        assert!(style(&session, id).mojikumi_set.is_none());
        assert_eq!(style(&session, id).mojikumi, Mojikumi::LineEndHalf);
    }
}
