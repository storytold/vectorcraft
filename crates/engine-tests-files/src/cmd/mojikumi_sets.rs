use std::sync::Arc;

use serde_json::json;
use vectorcraft_doc::{MojikumiSet, NodeKind};
use vectorcraft_engine::Session;

pub(crate) use vectorcraft_engine::cmd::mojikumi_sets::*;

mod tests {
    use super::*;
    use vectorcraft_doc::{Mojikumi, NodeId};

    /// A rule after a line's end or before a line's start would never apply, so it is refused.
    #[test]
    fn a_mojikumi_rule_with_a_line_edge_on_the_wrong_side_is_refused() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let spacing = json!({"minimum": 0, "desired": 250, "maximum": 500, "priority": 1});
        let sets = |before: &str, after: &str| json!({"sets": [{"name": "Editorial", "base": "none", "rules": {before: {after: spacing.clone()}}}]});
        for (before, after) in [("lineEnd", "comma"), ("comma", "lineStart")] {
            assert!(session.execute(SET, &sets(before, after)).is_err(), "{before} then {after}");
        }
        assert!(session.doc().unwrap().doc.mojikumi_sets.is_empty());
        for (before, after) in [("lineStart", "comma"), ("comma", "lineEnd")] {
            session.execute(SET, &sets(before, after)).unwrap();
        }
    }

    /// A new custom set can't take a preset's name, in any case. One that a document already has
    /// under such a name stays, and can be edited.
    #[test]
    fn a_preset_name_is_refused_for_a_new_mojikumi_set_and_kept_for_a_saved_one() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        for name in ["TsumeGumi", "betaGumi", "GyomatsuYakumonoZenkakuOrHankaku", "YakumonoZenkaku"] {
            assert!(session.execute(SET, &json!({"sets": [{"name": name, "base": "none"}]})).is_err(), "{name}");
        }
        assert!(session.doc().unwrap().doc.mojikumi_sets.is_empty());
        let saved = MojikumiSet::new("TsumeGumi".into(), Mojikumi::YakumonoHankaku);
        Arc::make_mut(&mut session.doc_mut().unwrap().doc).mojikumi_sets.push(saved);
        session.execute(SET, &json!({"sets": [{"name": "TsumeGumi", "base": "tsumeGumi"}, {"name": "Editorial", "base": "betaGumi"}]})).unwrap();
        let bases: Vec<Mojikumi> = session.doc().unwrap().doc.mojikumi_sets.iter().map(|set| set.base).collect();
        assert_eq!(bases, [Mojikumi::TsumeGumi, Mojikumi::BetaGumi]);

        // The preset's value chooses the preset, and the name in another case the document's set.
        let own = MojikumiSet::new("betaGumi".into(), Mojikumi::None);
        Arc::make_mut(&mut session.doc_mut().unwrap().doc).mojikumi_sets.push(own.clone());
        let id = session.execute("text.create", &json!({"text": "一。", "x": 20, "y": 20})).unwrap()["id"].as_u64().unwrap();
        for (name, base, set) in [("betaGumi", Mojikumi::BetaGumi, None), ("BETAGUMI", Mojikumi::None, Some(&own))] {
            session.execute("text.setFormat", &json!({"id": id, "mojikumi": name})).unwrap();
            let NodeKind::Text(text) = &session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not a text object") };
            assert_eq!((text.para.mojikumi, text.para.mojikumi_set.as_deref()), (base, set), "{name}");
        }
    }

    #[test]
    fn renaming_or_deleting_mojikumi_sets_updates_their_users_and_undo_restores_them() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let first = json!({"sets": [{"name": "Editorial", "base": "yakumonoHankaku"}]});
        session.execute(SET, &first).unwrap();
        let id = session.execute("text.create", &json!({"text": "A1", "x": 20, "y": 20})).unwrap()["id"].as_u64().unwrap();
        session.execute("text.setFormat", &json!({"id": id, "mojikumi": "Editorial"})).unwrap();
        let read = |s: &Session| {
            let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not a text object") };
            (text.para.mojikumi, text.para.mojikumi_set.as_ref().map(|set| set.name.clone()))
        };

        let renamed = json!({"sets": [{"name": "Book", "from": "editorial", "base": "lineEndHalf"}]});
        session.execute(SET, &renamed).unwrap();
        assert_eq!(read(&session), (Mojikumi::LineEndHalf, Some("Book".into())));
        session.execute(SET, &json!({"sets": []})).unwrap();
        assert_eq!(read(&session), (Mojikumi::LineEndHalf, None));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(read(&session), (Mojikumi::LineEndHalf, Some("Book".into())));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(read(&session), (Mojikumi::YakumonoHankaku, Some("Editorial".into())));
    }
}
