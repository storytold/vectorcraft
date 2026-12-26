//! The document's named Mojikumi sets and the paragraphs, styles, and graph labels that use them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{MojikumiSet, NodeKind, ParaStyle};

use super::textstyles::each_node_with_text_mut;
use super::typecmd::refresh_bounds;
use super::{CommandSpec, Result, Session, bad, cmd, has_doc};

pub const SET: &str = "type.mojikumiSets.set";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "type.mojikumiSets.list", "Mojikumi Sets", [], None, "{} return the active document's custom Mojikumi sets → {sets}", has_doc, list),
        cmd!(
            "type.mojikumiSets.set",
            "Mojikumi Settings…",
            ["Type"],
            None,
            "{sets: [{name, from?: previous name, base, rules?: {previousClass: {nextClass: {minimum, desired, maximum, priority}}}}]} replace the active document's named sets in one Undo step. Spacing uses thousandths of an em. A renamed set updates its users, and a deleted set's users take its built-in base. Both names are compared in lowercase.`lineStart` is a previous class only and `lineEnd` a next class only; the rules do not apply to type on a path, nor `lineStart` to right-to-left paragraphs. → {sets}",
            has_doc,
            set
        ),
    ]
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({"sets": s.doc()?.doc.mojikumi_sets.as_slice()}))
}

fn set(s: &mut Session, params: &Value) -> Result<Value> {
    let sets = params.get("sets").and_then(Value::as_array).ok_or_else(|| bad(SET, "give the complete list of sets"))?;
    if sets.len() > vectorcraft_doc::text::KINSOKU_SETS_MAX {
        return Err(bad(SET, "a document can have up to 256 Mojikumi sets"));
    }
    let before = s.doc()?.doc.mojikumi_sets.as_slice();
    let mut updates: HashMap<String, Option<Arc<MojikumiSet>>> = before.iter().map(|set| (set.name.to_lowercase(), None)).collect();
    let mut names = HashSet::new();
    let mut sources = HashSet::new();
    let mut after = Vec::with_capacity(sets.len());
    for value in sets {
        let mut fields = value.as_object().cloned().ok_or_else(|| bad(SET, "each set must be an object"))?;
        let source = match fields.remove("from") {
            None => None,
            Some(Value::String(name)) if updates.contains_key(&name.trim().to_lowercase()) => Some(name.trim().to_lowercase()),
            Some(_) => return Err(bad(SET, "`from` must name an existing Mojikumi set")),
        };
        if let Some(key) = fields.keys().find(|key| !matches!(key.as_str(), "name" | "base" | "rules")) {
            return Err(bad(SET, format!("unknown set field `{key}`")));
        }
        let mut set: MojikumiSet = serde_json::from_value(Value::Object(fields)).map_err(|error| bad(SET, error.to_string()))?;
        if set.has_misplaced_line_edge() {
            return Err(bad(SET, "a rule can have `lineStart` only as its previous class and `lineEnd` only as its next class"));
        }
        set.name = set.name.trim().to_owned();
        let key = set.name.to_lowercase();
        if key.is_empty() || key.chars().count() > vectorcraft_doc::text::KINSOKU_NAME_MAX || key.chars().any(char::is_control) {
            return Err(bad(SET, "a Mojikumi set needs a name of 1 to 128 characters without control characters"));
        }
        let preset = matches!(
            key.as_str(),
            "none"
                | "lineendhalf"
                | "yakumonohankaku"
                | "gyomatsuyakumonohankaku"
                | "gyomatsuyakumonozenkaku"
                | "yakumonozenkaku"
                | "gyomatsuyakumonozenkakuorhankaku"
                | "tsumegumi"
                | "betagumi"
        );
        // A document saved with a set of its own under one of these names keeps it.
        if (preset && !updates.contains_key(&key)) || !names.insert(key.clone()) {
            return Err(bad(SET, format!("`{}` is already a Mojikumi set name", set.name)));
        }
        if let Some(source) = source.or_else(|| updates.contains_key(&key).then_some(key)) {
            if !sources.insert(source.clone()) {
                return Err(bad(SET, format!("more than one set replaces `{source}`")));
            }
            updates.insert(source, Some(Arc::new(set.clone())));
        }
        after.push(set);
    }
    if before == after.as_slice() && before.iter().all(|old| updates.get(&old.name.to_lowercase()).and_then(|value| value.as_deref()) == Some(old)) {
        return list(s, &Value::Null);
    }

    let fix = |paragraph: &mut ParaStyle| -> bool {
        let Some(old) = paragraph.mojikumi_set.as_ref() else { return false };
        let Some(change) = updates.get(&old.name.to_lowercase()) else { return false };
        if change.as_deref() == Some(old.as_ref()) {
            return false;
        }
        paragraph.mojikumi = change.as_ref().map_or(old.base, |new| new.base);
        paragraph.mojikumi_set = change.clone();
        true
    };
    s.edit("Mojikumi Settings", |doc, _| {
        *doc.mojikumi_sets = after;
        for style in doc.para_styles.iter_mut() {
            let Some(set) = style.attrs.get("mojikumi_set") else { continue };
            let Some(name) = set.get("name").and_then(Value::as_str) else { continue };
            if let Some(change) = updates.get(&name.to_lowercase()) {
                let base = change.as_ref().map(|new| json!(new.base)).or_else(|| set.get("base").cloned());
                if let Some(base) = base {
                    style.attrs.insert("mojikumi".into(), base);
                }
                style.attrs.insert("mojikumi_set".into(), json!(change));
            }
        }
        each_node_with_text_mut(doc, &mut |node| {
            if let Some(graph) = node.extras_if_any().and_then(|extras| extras.graph.as_deref_mut()) {
                for paragraph in super::kinsokusets::label_paras(&mut graph.label_styles) {
                    fix(paragraph);
                }
            }
            if let NodeKind::Text(text) = &mut node.kind {
                let mut changed = false;
                for paragraph in text.para_styles_mut() {
                    changed |= fix(paragraph);
                }
                if changed {
                    refresh_bounds(text);
                }
            }
            Ok(())
        })
    })?;
    list(s, &Value::Null)
}

#[cfg(test)]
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
