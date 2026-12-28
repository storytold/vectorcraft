use std::sync::Arc;

use serde_json::json;
use vectorcraft_doc::{MojikumiSet, NodeKind};
use vectorcraft_engine::Session;

pub(crate) use vectorcraft_engine::cmd::mojikumi_sets::*;

mod tests {
    use super::*;
    use vectorcraft_doc::{Mojikumi, MojikumiClass, NodeId};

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

    const EXPORT: &str = "type.mojikumiSets.export";

    /// A session whose document has the sets "Editorial" and "Book".
    fn session() -> Session {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let spacing = json!({"minimum": 0, "desired": 125, "maximum": 500, "priority": 1});
        let sets = json!({"sets": [
            {"name": "Editorial", "base": "lineEndHalf", "rules": {"closingBracket": {"lineEnd": spacing}}},
            {"name": "Book", "base": "betaGumi"},
        ]});
        session.execute(SET, &sets).unwrap();
        session
    }

    fn names(session: &Session) -> Vec<String> {
        session.doc().unwrap().doc.mojikumi_sets.iter().map(|set| set.name.clone()).collect()
    }

    fn steps(session: &Session) -> usize {
        session.doc().unwrap().history.undo.len()
    }

    /// The sets named go to a file, and Import adds them to another document in one undo step. A second import finds
    /// them there, and records nothing.
    #[test]
    fn mojikumi_sets_go_to_another_document_through_a_file() {
        let dir = vectorcraft_testkit::TempDir::new("mojikumi-sets-file");
        let path = dir.join("sets.mjk").to_string_lossy().into_owned();
        let mut from = session();
        let before = steps(&from);
        let written = from.execute(EXPORT, &json!({"path": path, "names": ["editorial"]})).unwrap();
        assert_eq!(written, json!({"path": path, "count": 1, "warnings": []}));
        assert_eq!(steps(&from), before);

        let mut to = Session::new();
        to.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        let read = to.execute(IMPORT, &json!({"path": path})).unwrap();
        assert_eq!(read["imported"], json!(["Editorial"]));
        assert_eq!((names(&to), steps(&to)), (vec!["Editorial".to_owned()], 1));
        let spacing = |session: &Session, before, after| session.doc().unwrap().doc.mojikumi_sets[0].full_spacing(before, after).ems();
        for pair in [(MojikumiClass::ClosingBracket, MojikumiClass::LineEnd), (MojikumiClass::Comma, MojikumiClass::Hiragana)] {
            assert_eq!(spacing(&to, pair.0, pair.1), spacing(&from, pair.0, pair.1), "{pair:?}");
        }

        to.execute(IMPORT, &json!({"path": path})).unwrap();
        assert_eq!((names(&to), steps(&to)), (vec!["Editorial".to_owned()], 1));
        to.execute("edit.undo", &json!({})).unwrap();
        assert!(names(&to).is_empty());
    }

    #[test]
    fn importing_an_exported_fixed_gap_into_its_own_document_adds_no_set_or_undo_step() {
        let mut session = session();
        let spacing = json!({"minimum": 100, "desired": 100, "maximum": 100, "priority": 1});
        let sets = json!({"sets": [{"name": "Editorial", "base": "betaGumi", "rules": {"closingBracket": {"lineEnd": spacing}}}]});
        let before = session.execute(SET, &sets).unwrap();
        let undo = steps(&session);
        let written = session.execute(EXPORT, &json!({})).unwrap();
        let read = session.execute(IMPORT, &json!({"dataBase64": &written["dataBase64"]})).unwrap();
        assert_eq!(read["imported"], json!([]));
        assert_eq!(session.execute("type.mojikumiSets.list", &json!({})).unwrap(), before);
        assert_eq!(steps(&session), undo);
    }

    /// A set takes no name from another set or a preset, and only reading a file changes nothing.
    #[test]
    fn an_imported_mojikumi_set_gets_a_free_name() {
        let mut session = session();
        let named = |name: &str| MojikumiSet::new(name.into(), Mojikumi::YakumonoHankaku);
        let file = |sets: &[MojikumiSet]| vectorcraft_format::base64_encode(&file_bytes(sets).unwrap().0);
        // İ is two characters in lowercase, the case that names are compared and measured in.
        let long = [named(&"長".repeat(200)), named(&"長".repeat(200)), named(&"İ".repeat(65))];
        let data = file(&[vec![named("editorial"), named("TsumeGumi"), named(" \u{7} ")], long.to_vec()].concat());
        let before = steps(&session);
        let read = session.execute(IMPORT, &json!({"dataBase64": data, "apply": false})).unwrap();
        assert_eq!((&read["sets"][0]["name"], &read["imported"]), (&json!("editorial"), &json!([])));
        assert_eq!((names(&session).len(), steps(&session)), (2, before));

        let read = session.execute(IMPORT, &json!({"dataBase64": data})).unwrap();
        // The two long names are cut to the same set, which is added once.
        let added = ["editorial 2".to_owned(), "TsumeGumi 2".into(), "Mojikumi Set".into(), "長".repeat(128), "İ".repeat(64)];
        assert_eq!(names(&session)[2..], added);
        assert_eq!(read["imported"], json!(added));
        assert_eq!(steps(&session), before + 1);

        // The sets are there now, the first two under their numbered names, and Mojikumi Settings takes all of them back.
        let read = session.execute(IMPORT, &json!({"dataBase64": data})).unwrap();
        assert_eq!((names(&session).len(), steps(&session), &read["imported"]), (7, before + 1, &json!([])));
        let sets = session.execute("type.mojikumiSets.list", &json!({})).unwrap();
        session.execute(SET, &sets).unwrap();
        assert_eq!(steps(&session), before + 1);
    }

    /// A name too long for a number is cut for it, and a set with a number of its own does not stand for one whose
    /// name is free.
    #[test]
    fn an_imported_mojikumi_set_is_only_taken_for_its_own_copy() {
        let named = |name: &str, base| MojikumiSet::new(name.into(), base);
        let long = "a".repeat(128);
        let mut own = vec![named(&long, Mojikumi::None), named("Book 2", Mojikumi::TsumeGumi)];
        let sets = [named(&long, Mojikumi::TsumeGumi), named("Book", Mojikumi::TsumeGumi)];
        for _ in 0..2 {
            assert_eq!(add_file_sets(&mut own, &sets, |_| false), [2, 3]);
            let names: Vec<&str> = own.iter().map(|set| set.name.as_str()).collect();
            assert_eq!(names, [long.as_str(), "Book 2", &format!("{} 2", "a".repeat(123)), "Book"]);
        }
        assert_eq!(add_file_sets(&mut own, &[named("book", Mojikumi::TsumeGumi)], |_| false), [3]);
        assert_eq!(own.len(), 4);
        assert_eq!(own[3].name, "Book");
    }

    /// A set that a file holds twice under a name in use is added once. One with that name and other spacing, and one
    /// whose own name is the numbered one, are sets of their own.
    #[test]
    fn a_mojikumi_set_that_a_file_repeats_is_added_once() {
        let named = |name: &str, base| MojikumiSet::new(name.into(), base);
        let sets = [
            named("TsumeGumi", Mojikumi::None),
            named("tsumegumi", Mojikumi::None),
            named("TsumeGumi", Mojikumi::BetaGumi),
            named("TsumeGumi", Mojikumi::None),
            named("Book 2", Mojikumi::None),
            named("Book", Mojikumi::None),
        ];
        let mut own = vec![named("Book", Mojikumi::BetaGumi)];
        assert_eq!(add_file_sets(&mut own, &sets, |_| false), [1, 1, 2, 1, 3, 4]);
        let names: Vec<&str> = own.iter().map(|set| set.name.as_str()).collect();
        assert_eq!(names, ["Book", "TsumeGumi 2", "TsumeGumi 3", "Book 2", "Book 3"]);
    }

    /// A rule with the base's own spacing holds a gap that a justified line opens without it, so the set of a file
    /// without that rule is a second set.
    #[test]
    fn an_imported_mojikumi_set_does_not_stand_for_one_with_a_rule_like_its_base() {
        let plain = MojikumiSet::new("Editorial".into(), Mojikumi::BetaGumi);
        let mut ruled = plain.clone();
        let (comma, text) = (MojikumiClass::Comma, MojikumiClass::Ideographic);
        ruled.set_spacing(comma, text, plain.full_spacing(comma, text));
        let mut own = vec![ruled];
        for _ in 0..2 {
            assert_eq!(add_file_sets(&mut own, std::slice::from_ref(&plain), |_| false), [1]);
            assert_eq!((own.len(), own[1].name.as_str(), own[1].spacing(comma, text)), (2, "Editorial 2", None));
        }
    }

    /// A refused import or export changes no set and writes no file.
    #[test]
    fn mojikumi_set_files_that_cannot_be_used_are_refused() {
        let dir = vectorcraft_testkit::TempDir::new("mojikumi-sets-refused");
        let mut session = session();
        let (before, undo) = (names(&session), steps(&session));
        let many: Vec<_> = (0..255).map(|i| MojikumiSet::new(format!("Set {i}"), Mojikumi::YakumonoHankaku)).collect();
        let base64 = |bytes: &[u8]| vectorcraft_format::base64_encode(bytes);
        for (params, why) in [
            (json!({}), "give one of path or dataBase64"),
            (json!({"path": "a.mjk", "dataBase64": ""}), "give one of path or dataBase64"),
            (json!({"path": " "}), "give one of path or dataBase64"),
            (json!({"dataBase64": "?"}), "not base64"),
            (json!({"dataBase64": base64(b"{}")}), "not an .mjk file"),
            (json!({"dataBase64": base64(&vec![b' '; MAX_FILE_BYTES + 1])}), "larger than 4 MB"),
            (json!({"dataBase64": base64(&file_bytes(&many).unwrap().0)}), "up to 256"),
            (json!({"dataBase64": base64(b"{}"), "apply": "no"}), "apply"),
        ] {
            let error = session.execute(IMPORT, &params).unwrap_err().to_string();
            assert!(error.contains(why), "{why}: {error}");
        }
        let path = dir.join("sets.mjk");
        let text = path.to_string_lossy();
        for params in [
            json!({"path": ""}),
            json!({"path": text, "names": ["Other"]}),
            json!({"path": text, "names": []}),
            json!({"path": text, "names": "Book"}),
        ] {
            assert!(session.execute(EXPORT, &params).is_err(), "{params}");
        }
        assert!(!path.exists());
        assert_eq!((names(&session), steps(&session)), (before, undo));
    }
}
