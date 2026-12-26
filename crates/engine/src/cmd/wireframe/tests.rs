#![allow(clippy::unwrap_used, clippy::panic)]

use serde_json::{Value, json};
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

include!("../../tests/support/cmd/wireframe/tests.rs");

#[test]
fn a_3d_object_becomes_a_selected_group_of_stroked_edges_in_one_undo_step() {
    for effect in [
        "threeD.extrude",
        "threeD.classicExtrude",
        "threeD.revolve",
        "threeD.classicRevolve",
        "threeD.inflate",
        "threeD.rotate",
        "threeD.classicRotate",
    ] {
        let (mut s, id) = setup(Some(effect));
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().name = Some("Box".into());
        let before = s.doc().unwrap().doc.clone();
        let history = undo_len(&s);
        let out = run(&mut s, json!({})).unwrap_or_else(|e| panic!("{effect}: {e}"));
        assert_eq!(out["ids"], json!([id.0]), "{effect}");
        let st = s.doc().unwrap();
        let group = st.doc.node(id).unwrap();
        let NodeKind::Group { children, clip: false } = &group.kind else { panic!("{effect}: a group") };
        assert!(!children.is_empty(), "{effect}");
        assert_eq!(group.name.as_deref(), Some("Box"), "{effect}");
        assert!(group.appearance.effects.is_empty(), "{effect}: the effect is gone");
        for c in children {
            assert!(c.path_data().is_some(), "{effect}: paths only");
            let [AppearanceItem::Stroke(stroke)] = c.appearance.items.as_slice() else { panic!("{effect}: one stroke and no fill") };
            assert_eq!(stroke.width, super::WIRE_WEIGHT);
        }
        assert_eq!(st.selection.objects, vec![id], "{effect}");
        assert_eq!(undo_len(&s), history + 1, "{effect}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc, before, "{effect}");
    }
}
