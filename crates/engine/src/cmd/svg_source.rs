use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::LazyLock;

use serde::Deserialize;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_svg::source::{MAX_BYTES, Projection, SourceChanges, SourceEdit, SourcePatch, changes_with_ids, project, replay_draft, retain_ids};

use super::{CommandSpec, Result, Session, bad, cmd, has_doc};

const QUERY: &str = "document.svgSource";
const EDIT: &str = "document.editSvgSource";

// Document IDs start again in a new process. Drafts and recordings belong to the original open drawing.
static ACTION_SCOPE: LazyLock<String> = LazyLock::new(|| format!("{:016x}", RandomState::new().build_hasher().finish()));

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedEdit {
    scope: String,
    uid: u64,
    reverts: u64,
    rollbacks: u64,
    targets: BTreeMap<NodeId, u64>,
    patches: Vec<SourcePatch>,
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "document.svgSource", "SVG Source", [], None, "{} returns editable SVG for the current document → {uid, revision, identity, source}", has_doc, query),
        cmd!(
            "document.editSvgSource",
            "Edit SVG Source",
            [],
            None,
            "{uid, revision, identity?, source, baseSource?} or {recorded} edits existing objects' SVG IDs, classes and ordinary path data as one undo step. Get the revision, identity and source from document.svgSource. With an older revision, identity must still match and baseSource must exactly match the current unedited SVG. Invalid XML or unsupported changes leave the art unchanged. The recorded form plays the edits kept by Actions on their original open drawing → {changed}",
            has_doc,
            edit
        ),
    ]
}

fn encode(st: &crate::DocState, cmd: &str) -> Result<Projection> {
    let params = json!({"svg":{"images":"link"}});
    super::fileio::check_linked_scripts(cmd, "svg", st, &params)?;
    super::fileio::check_svg_source_images(cmd, st)?;
    checked_projection(&st.doc, cmd)
}

fn checked_projection(doc: &Document, cmd: &str) -> Result<Projection> {
    let projection = project(doc);
    if projection.source.len() > MAX_BYTES {
        return Err(bad(cmd, "SVG Source is limited to 1 MiB"));
    }
    Ok(projection)
}

fn query(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let source = encode(st, QUERY)?.source;
    Ok(json!({"uid":st.uid,"revision":st.revision,"identity":draft_identity(st),"source":source}))
}

/// Any of these snapshot replacements can give a numeric ID to a different object.
fn draft_identity(st: &crate::DocState) -> String {
    format!("{}:{}:{}:{}:{}", ACTION_SCOPE.as_str(), st.uid, st.reverts, st.history_restores, st.rollbacks)
}

fn edit(s: &mut Session, p: &Value) -> Result<Value> {
    if let Some(recorded) = p.get("recorded") {
        if ["uid", "revision", "identity", "source", "baseSource"].iter().all(|key| p.get(key).is_none()) {
            return edit_recorded(s, recorded);
        }
        if !s.replaying() {
            return Err(bad(EDIT, "Use either the current SVG Source draft or a recorded edit"));
        }
    }
    let st = s.doc()?;
    let stale = || bad(EDIT, "The document changed. Refresh SVG Source before editing.");
    let revision = p.get("revision").and_then(Value::as_u64).filter(|r| *r <= st.revision).ok_or_else(stale)?;
    let rebasing = revision != st.revision;
    let identity = p.get("identity");
    if p.get("uid").and_then(Value::as_u64) != Some(st.uid)
        || (rebasing && (identity.is_none() || p.get("baseSource").is_none()))
        || identity.is_some_and(|id| id.as_str() != Some(draft_identity(st).as_str()))
    {
        return Err(stale());
    }
    let source = p.get("source").and_then(Value::as_str).ok_or_else(|| bad(EDIT, "SVG Source must be text"))?;
    let old = encode(st, EDIT)?;
    if rebasing && p.get("baseSource").and_then(Value::as_str) != Some(old.source.as_str()) {
        return Err(stale());
    }
    let changes = changes_with_ids(&old.source, source).map_err(|e| bad(EDIT, e))?;
    let SourceChanges { edits, ids, mut patches } = changes;
    let result = apply_changes(s, &old, edits, ids)?;
    let st = s.doc_mut()?;
    for patch in &mut patches {
        patch.capture_committed_path(&st.doc);
    }
    let targets: BTreeMap<_, _> = patches
        .iter()
        .map(|patch| {
            let stamp = *st.svg_source_targets.entry(patch.node).or_insert(st.revision);
            (patch.node, stamp)
        })
        .collect();
    let recorded = json!({
        "scope": ACTION_SCOPE.as_str(), "uid": st.uid, "reverts": st.reverts, "rollbacks": st.rollbacks,
        "targets": targets, "patches": patches
    });
    s.note_journal("recorded", recorded);
    Ok(result)
}

fn edit_recorded(s: &mut Session, value: &Value) -> Result<Value> {
    let recorded = RecordedEdit::deserialize(value).map_err(|e| bad(EDIT, e.to_string()))?;
    let st = s.doc()?;
    if recorded.scope != ACTION_SCOPE.as_str() || recorded.uid != st.uid || recorded.reverts != st.reverts {
        return Err(bad(EDIT, "This SVG Source action belongs to its original open drawing"));
    }
    if recorded.rollbacks != st.rollbacks
        || recorded.patches.iter().any(|patch| {
            let expected = recorded.targets.get(&patch.node);
            expected.is_none() || st.svg_source_targets.get(&patch.node) != expected
        })
    {
        return Err(bad(EDIT, "A recorded SVG Source object is missing"));
    }
    let old = encode(st, EDIT)?;
    let draft = replay_draft(&old.source, &recorded.patches).map_err(|e| bad(EDIT, e))?;
    let changes = changes_with_ids(&old.source, &draft).map_err(|e| bad(EDIT, e))?;
    apply_changes(s, &old, changes.edits, changes.ids)
}

fn apply_changes(s: &mut Session, old: &Projection, edits: Vec<SourceEdit>, ids: Option<HashMap<NodeId, Option<String>>>) -> Result<Value> {
    if edits.is_empty() {
        return Ok(json!({"changed":0}));
    }
    let st = s.doc()?;
    let editable = st.doc.editable();
    for change in &edits {
        let node = st.doc.node(change.node).filter(|n| editable(n.id)).ok_or_else(|| bad(EDIT, "An edited SVG object is locked or hidden"))?;
        if let Some(edit) = &change.path
            && (!matches!(&node.kind, NodeKind::Path { path, live: None, guide: false, clipping: false, .. } if edit.matches_native(path))
                || !node.appearance.effects.is_empty())
        {
            return Err(bad(EDIT, "Path data can be edited only on ordinary paths that show their native geometry"));
        }
    }
    let count = edits.len();
    drop(editable);
    s.edit_validated(
        "Edit SVG Source",
        |doc, selection| {
            for edit in edits {
                let node = doc.node_mut(edit.node).ok_or_else(|| bad(EDIT, "An edited object disappeared"))?;
                if let Some(path) = edit.path {
                    let slot = node.path_data_mut().ok_or_else(|| bad(EDIT, "The edited object is not a path"))?;
                    *slot = path.path;
                    selection.select_path_whole(edit.node);
                }
                if edit.id.is_some() || edit.class.is_some() {
                    let mut extras = node.extras_mut();
                    let attributes = extras.attrs.get_or_insert_with(Default::default);
                    if let Some(id) = edit.id {
                        attributes.svg_id = Some(id);
                    }
                    if let Some(classes) = edit.class {
                        attributes.classes = classes;
                    }
                }
            }
            if let Some(ids) = &ids {
                retain_ids(doc, ids, &old.assigned_ids).map_err(|error| bad(EDIT, error))?;
            }
            Ok(())
        },
        |doc| checked_projection(doc, EDIT).map(drop),
    )?;
    Ok(json!({"changed":count}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_svg::ExportOptions;

    fn editing_session() -> Session {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 120, "height": 100})).unwrap();
        session
    }

    fn apply_source(session: &mut Session, original: &Value, draft: String) -> Value {
        session.execute(EDIT, &json!({"uid": original["uid"], "revision": original["revision"], "source": draft})).unwrap()
    }

    fn add_named_path(session: &mut Session, name: &str, svg_id: Option<&str>) -> NodeId {
        let node = session.execute("path.create", &json!({"d": "M10 10 C20 10 30 50 50 10"})).unwrap();
        let id = NodeId(node["id"].as_u64().unwrap());
        session
            .edit("Name path", |doc, _| {
                let node = doc.node_mut(id).unwrap();
                node.name = Some(name.to_owned());
                if let Some(svg_id) = svg_id {
                    let mut extras = node.extras_mut();
                    extras.attrs.get_or_insert_with(Default::default).svg_id = Some(svg_id.to_owned());
                }
                Ok(())
            })
            .unwrap();
        id
    }

    fn marked_element(source: &str, id: NodeId) -> &str {
        let marker = format!("data-vc-source-node=\"{}\"", id.0);
        source.lines().find(|line| line.contains(&marker)).unwrap().trim()
    }

    #[test]
    fn svg_source_checks_working_layer_image_access() {
        use vectorcraft_doc::{ImageObject, LinkInfo, Node};
        let dir = vectorcraft_testkit::TempDir::new("source-image");
        let path = dir.join("linked.png");
        std::fs::write(&path, []).unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[dir.as_path()], &[]).unwrap();
        for symbol in [true, false] {
            let mut session = editing_session();
            let id = add_named_path(&mut session, "Artwork", None);
            if symbol {
                session.execute("symbol.new", &json!({"name":"Artwork","ids":[id.0]})).unwrap();
                session.execute("symbol.edit", &json!({"name":"Artwork"})).unwrap();
            } else {
                session.execute("transparency.makeOpacityMask", &json!({"ids":[id.0]})).unwrap();
            }
            // Put the linked image directly on the live work layer, before any sync to its definition.
            let st = session.doc_mut().unwrap();
            let doc = std::sync::Arc::make_mut(&mut st.doc);
            let layer = doc.symbol_edit.as_ref().map(|e| e.layer).or(doc.mask_edit.map(|e| e.layer)).unwrap();
            let image = doc.alloc_id();
            let node = Node::new(
                image,
                NodeKind::Image(Box::new(ImageObject {
                    key: "linked".into(),
                    width: 10,
                    height: 10,
                    xf: craft_geom::Affine::IDENTITY,
                    link: Some(LinkInfo { path: path.to_string_lossy().into_owned(), ..Default::default() }),
                    placement: Default::default(),
                    pixels: None,
                })),
            );
            doc.insert(Some(layer), 0, node).unwrap();
            let allowed = crate::file_access::confine(roots.as_ref(), || session.execute(QUERY, &json!({}))).unwrap();
            assert!(allowed["source"].as_str().unwrap().contains("linked.png"));
            let denied = crate::file_access::AutomationRoots::none();
            let query = crate::file_access::confine(Some(&denied), || session.execute(QUERY, &json!({})));
            assert!(query.is_err(), "working layer images require read access");
            let edit = crate::file_access::confine(Some(&denied), || session.execute(EDIT, &allowed));
            assert!(edit.is_err(), "a draft also requires read access to its projection");
        }
    }

    #[test]
    fn svg_source_records_committed_pixel_geometry() {
        let mut session = editing_session();
        session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        session.paint.stroke = vectorcraft_color::Paint::None;
        let made = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        session.execute("object.setPixelAligned", &json!({"id":id.0,"on":true})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let start = session.journal.len();
        let draft = source.replace("M10 10 L50 10", "M10 10.2 L60 10.2");
        assert_ne!(draft, source);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let committed = session.execute(QUERY, &json!({})).unwrap();
        assert!(committed["source"].as_str().unwrap().contains("M10 10 L60 10"));
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);

        session.execute("edit.clear", &json!({"ids":[id.0]})).unwrap();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0, "undo restored the original object");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], committed["source"]);
    }

    #[test]
    fn svg_source_geometry_replacement_clears_the_key_anchor() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Shape", None);
        let key = Some((id, (0, 1)));
        session
            .select(|_, selection| {
                selection.objects = vec![id];
                selection.key_anchor = key;
            })
            .unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert_eq!(apply_source(&mut session, &original, source.replace("C20 10 30 50 50 10", "L70 10"))["changed"], 1);
        assert_eq!(session.doc().unwrap().selection.key_anchor, None);
        assert_eq!(session.doc().unwrap().selection.objects, vec![id]);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().selection.key_anchor, key);
    }

    #[test]
    fn svg_source_disallows_geometry_edits_with_object_effects() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Shape", None);
        session.execute("effect.apply", &json!({"ids":[id.0],"effect":"blur.gaussian","item":null,"params":{"radius":3}})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let old = "C20 10 30 50 50 10";
        assert!(source.contains(old));
        let draft = source.replace(old, "C20 10 30 70 50 10");
        let error = session.execute(EDIT, &json!({"uid":original["uid"],"revision":original["revision"],"source":draft})).unwrap_err();
        assert!(error.to_string().contains("ordinary paths"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), original);
    }

    #[test]
    fn svg_source_draft_survives_selection_but_rejects_a_changed_projection() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Shape", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let base = original["source"].as_str().unwrap();
        let request = json!({
            "uid": original["uid"], "revision": original["revision"], "identity": original["identity"], "baseSource": base,
            "source": base.replace("id=\"Shape\"", "id=\"Edited\""),
        });
        session.execute("select.none", &json!({})).unwrap();
        assert_ne!(session.doc().unwrap().revision, original["revision"].as_u64().unwrap());
        let mut unverified = request.clone();
        unverified.as_object_mut().unwrap().remove("identity");
        assert!(session.execute(EDIT, &unverified).unwrap_err().to_string().contains("Refresh SVG Source"));
        assert_eq!(session.execute(EDIT, &request).unwrap()["changed"], 1);
        let changed = session.execute(QUERY, &json!({})).unwrap();
        assert!(marked_element(changed["source"].as_str().unwrap(), id).contains("id=\"Edited\""));
        assert!(session.execute(EDIT, &request).unwrap_err().to_string().contains("Refresh SVG Source"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), changed);
    }

    #[test]
    fn svg_source_draft_rejects_an_identical_replacement_after_undo() {
        let mut session = editing_session();
        let path = json!({"d":"M10 10 L50 10"});
        let created = session.execute("path.create", &path).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let base = original["source"].as_str().unwrap();
        let draft = base.replace("L50 10", "L70 10");
        assert_ne!(draft, base);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("path.create", &path).unwrap()["id"], created["id"]);
        let replacement = session.execute(QUERY, &json!({})).unwrap();
        assert_eq!(replacement["source"], original["source"]);
        let error = session
            .execute(
                EDIT,
                &json!({
                    "uid": original["uid"], "revision": original["revision"], "identity": original["identity"],
                    "baseSource": base, "source": draft,
                }),
            )
            .unwrap_err();
        assert!(error.to_string().contains("Refresh SVG Source"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), replacement);
    }

    #[test]
    fn svg_source_draft_rejects_identical_art_after_revert() {
        let mut session = editing_session();
        add_named_path(&mut session, "Shape", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let base = original["source"].as_str().unwrap();
        let document = (*session.doc().unwrap().doc).clone();
        assert!(session.replace_document(0, document));
        let replacement = session.execute(QUERY, &json!({})).unwrap();
        assert_eq!(replacement["source"], original["source"]);
        let request = json!({
            "uid": original["uid"], "revision": original["revision"], "identity": original["identity"],
            "baseSource": base, "source": base.replace("id=\"Shape\"", "id=\"Edited\""),
        });
        assert!(session.execute(EDIT, &request).unwrap_err().to_string().contains("Refresh SVG Source"));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), replacement);
    }

    #[test]
    fn svg_source_action_replays_when_redo_restores_its_object() {
        let mut session = editing_session();
        let made = session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let draft = source.replace("M10 10 L50 10", "M10 10 L70 10");
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        assert!(session.execute(command, params).is_err(), "the object has not been restored yet");
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        let after = session.execute(QUERY, &json!({})).unwrap();
        assert!(marked_element(after["source"].as_str().unwrap(), id).contains("M10 10 L70 10"));
    }

    #[test]
    fn svg_source_action_preserves_a_reserved_node_id_through_history() {
        let mut fixture = editing_session();
        let path = add_named_path(&mut fixture, "Shape", None);
        let mut doc = (*fixture.doc().unwrap().doc).clone();
        let id = NodeId(u64::MAX);
        doc.node_mut(path).unwrap().id = id;
        doc.fix_next_id();
        assert!(id.0 > doc.peek_next_id());
        let mut session = Session::new();
        session.add_document(doc, None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(marked_element(source, id).contains("id=\"Shape\""));
        let start = session.journal.len();
        let draft = source.replace("id=\"Shape\"", "id=\"Edited\"");
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };

        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0);
        session.execute("edit.undo", &json!({})).unwrap();
        session.begin_undo_group();
        session.execute("path.create", &json!({"d":"M10 20 L50 20"})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        session.end_undo_group(true);
        assert!(marked_element(session.execute(QUERY, &json!({})).unwrap()["source"].as_str().unwrap(), id).contains("id=\"Shape\""));
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
    }

    #[test]
    fn editing_an_ordinary_projected_path_is_one_undo_step() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 120, "height": 100})).unwrap();
        let old_curve = "C20 10 30 50 50 10";
        let new_curve = "C20 10 30 70 50 10";
        session.execute("path.create", &json!({"d": format!("M10 10 {old_curve}")})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(source.contains(old_curve));
        let request = json!({
            "uid": original["uid"],
            "revision": original["revision"],
            "source": source.replace(old_curve, new_curve),
        });
        assert_eq!(session.execute(EDIT, &request).unwrap()["changed"], 1);
        assert!(session.execute(QUERY, &json!({})).unwrap()["source"].as_str().unwrap().contains(new_curve));
        assert!(session.execute(EDIT, &request).is_err(), "the previous revision is stale");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
    }

    #[test]
    fn recorded_svg_source_edits_replay_after_undo_and_an_unrelated_edit() {
        let mut session = editing_session();
        let edited = add_named_path(&mut session, "Original", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let draft = source.replace("id=\"Original\"", "id=\"Updated\" class=\"replayed\"").replace("C20 10 30 50 50 10", "C 20,10 30,70 50,10");
        let recording = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(recording);
        assert_eq!(action.len(), 1, "a single source edit records one action step");

        session.execute("edit.undo", &json!({})).unwrap();
        let unrelated = add_named_path(&mut session, "Unrelated", None);
        let before = session.execute(QUERY, &json!({})).unwrap();
        assert_ne!(before["revision"], original["revision"]);
        let (command, params) = &action[0];
        session.execute(command, params).expect("the recorded SVG action should replay after the revision changes");
        let current = session.execute(QUERY, &json!({})).unwrap();
        let replay = current["source"].as_str().unwrap();
        let element = marked_element(replay, edited);
        assert!(element.contains("id=\"Updated\"") && element.contains("class=\"replayed\"") && element.contains("C20 10 30 70 50 10"), "{element}");
        assert!(marked_element(replay, unrelated).contains("id=\"Unrelated\""));
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0, "repeating the applied edits does nothing");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], before["source"]);

        session.execute("file.new", &json!({"width": 120, "height": 100})).unwrap();
        add_named_path(&mut session, "Original", None);
        let other = session.execute(QUERY, &json!({})).unwrap();
        let error = session.execute(command, params).unwrap_err().to_string();
        assert!(error.contains("original open drawing"), "{error}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), other);

        session.execute("document.activate", &json!({"index": 0})).unwrap();
        session.execute("edit.clear", &json!({"ids": [edited.0]})).unwrap();
        let missing = session.execute(QUERY, &json!({})).unwrap();
        let error = session.execute(command, params).unwrap_err().to_string();
        assert!(error.contains("object is missing"), "{error}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), missing);
    }

    #[test]
    fn simplifying_a_projected_path_keeps_its_geometry_editable() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Editable", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let path = original["source"].as_str().unwrap();
        let straight = path.replace("C20 10 30 50 50 10", "L50 10");
        assert_eq!(apply_source(&mut session, &original, straight)["changed"], 1);
        assert!(vectorcraft_svg::export(&session.doc().unwrap().doc, &ExportOptions::default()).contains("<line "));

        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        let element = marked_element(source, id);
        assert!(element.starts_with("<path ") && element.contains("d=\"M10 10 L50 10\""), "a straight native path remains editable: {element}");
        let edited = source.replace("M10 10 L50 10", "M10 10 L60 20");
        assert_eq!(apply_source(&mut session, &current, edited)["changed"], 1);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], current["source"]);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
    }

    #[test]
    fn a_path_with_multiple_fills_has_one_editable_geometry() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{AppearanceItem, FillLayer};

        let mut session = editing_session();
        let id = add_named_path(&mut session, "Layered", None);
        session
            .edit("Stack fills", |doc, _| {
                let mut top = FillLayer::new(Paint::solid(Color::rgb8(20, 30, 200)));
                top.opacity = 0.5;
                doc.node_mut(id).unwrap().appearance.items =
                    vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(200, 20, 30)))), AppearanceItem::Fill(top)];
                Ok(())
            })
            .unwrap();
        let appearance = session.doc().unwrap().doc.node(id).unwrap().appearance.clone();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let old_curve = "C20 10 30 50 50 10";
        let new_curve = "C20 10 30 70 50 10";
        assert_eq!(source.matches(old_curve).count(), 2);
        let editable = source.lines().find(|line| line.contains("data-vc-source-path=")).expect("one path projects the native edit");
        assert_eq!(source.matches("data-vc-source-path=").count(), 1);
        let copy = source.lines().find(|line| line.contains(old_curve) && *line != editable).unwrap();
        let copy_only = source.replacen(copy, &copy.replace(old_curve, new_curve), 1);
        assert!(session.execute(EDIT, &json!({"uid":original["uid"],"revision":original["revision"],"source":copy_only})).is_err());

        let edited = source.replacen(editable, &editable.replace(old_curve, new_curve), 1).replacen("id=\"Layered\"", "id=\"Renamed\"", 1);
        assert_eq!(apply_source(&mut session, &original, edited)["changed"], 1);
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(marked_element(source, id).contains("id=\"Renamed\""));
        assert_eq!(source.matches(new_curve).count(), 2);
        assert_eq!(session.doc().unwrap().doc.node(id).unwrap().appearance, appearance);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
    }

    #[test]
    fn a_grouped_single_fill_or_stroke_has_one_editable_geometry() {
        use vectorcraft_color::{BlendMode, Color, Paint};
        use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};

        for stroke_only in [false, true] {
            let mut session = editing_session();
            let id = add_named_path(&mut session, "Grouped", None);
            session
                .edit("Set blended appearance", |doc, _| {
                    let paint = Paint::solid(Color::rgb8(200, 20, 30));
                    let item = if stroke_only {
                        let mut stroke = StrokeLayer::new(paint, 2.0);
                        stroke.blend = BlendMode::Multiply;
                        AppearanceItem::Stroke(stroke)
                    } else {
                        let mut fill = FillLayer::new(paint);
                        fill.blend = BlendMode::Multiply;
                        AppearanceItem::Fill(fill)
                    };
                    doc.node_mut(id).unwrap().appearance.items = vec![item];
                    Ok(())
                })
                .unwrap();
            let original = session.execute(QUERY, &json!({})).unwrap();
            let source = original["source"].as_str().unwrap();
            assert!(marked_element(source, id).starts_with("<g "));
            assert_eq!(source.matches("data-vc-source-path=").count(), 1, "stroke only: {stroke_only}");
            let draft = source.replace("C20 10 30 50 50 10", "C20 10 30 70 50 10");
            assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
            let current = session.execute(QUERY, &json!({})).unwrap();
            assert!(current["source"].as_str().unwrap().contains("C20 10 30 70 50 10"));
            session.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
        }
    }

    #[test]
    fn first_svg_id_edit_cannot_steal_the_id_of_a_hidden_object() {
        let mut session = editing_session();
        let visible = add_named_path(&mut session, "Visible", None);
        let hidden = add_named_path(&mut session, "Hidden", None);
        session
            .edit("Hide path", |doc, _| {
                doc.node_mut(hidden).unwrap().visible = false;
                Ok(())
            })
            .unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(marked_element(source, visible).contains("id=\"Visible\""));
        assert!(!source.contains("id=\"Hidden\""));
        let draft = source.replace("id=\"Visible\"", "id=\"Hidden\"");
        let request = json!({"uid": original["uid"], "revision": original["revision"], "source": draft});
        let result = session.execute(EDIT, &request);
        assert!(result.is_err_and(|error| error.to_string().contains("outside SVG Source")));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), original);
    }

    #[test]
    fn recorded_svg_edit_does_not_follow_a_reused_node_id() {
        let mut session = editing_session();
        let path = json!({"d": "M10 10 C20 10 30 50 50 10"});
        let made = session.execute("path.create", &path).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let element = marked_element(source, id);
        let draft = source.replace(element, &element.replacen("<path ", "<path class=\"edited\" ", 1));
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected exactly one recorded SVG Source edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1, "redo restored the original object");
        session.execute("edit.undo", &json!({})).unwrap();
        session.execute("edit.undo", &json!({})).unwrap();
        let replacement = session.execute("path.create", &path).unwrap();
        assert_eq!(replacement["id"], made["id"], "the replacement deliberately reuses the same numeric ID");
        let before = session.execute(QUERY, &json!({})).unwrap();
        let result = session.execute(command, params);
        assert!(result.is_err_and(|error| error.to_string().contains("A recorded SVG Source object is missing")));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
    }

    #[test]
    fn recorded_svg_edit_rejects_an_oversized_global_edit_result() {
        let mut session = editing_session();
        session.execute("path.create", &json!({"d":"M10 30 L50 30"})).unwrap();
        session.execute("path.create", &json!({"d":"M10 10 L50 10"})).unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        // One expanded path fits in SVG Source. Two copies from Global Edit exceed the limit.
        let long_path = format!("M10 10 L50 10 L1000000.25 1000000.25 {}", "h1 v1 h-1 v-1 ".repeat(7_500));
        let draft = original["source"].as_str().unwrap().replace("M10 10 L50 10", &long_path);
        let start = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(start);
        let [(command, params)] = action.as_slice() else { panic!("expected one recorded edit") };
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
        let before = session.execute(QUERY, &json!({})).unwrap();
        let st = session.doc().unwrap();
        let history = (st.history.undo.len(), st.history.redo.len());
        let selection = st.selection.clone();
        let journal = session.journal.len();
        let result = session.execute(command, params);
        assert!(matches!(result, Err(error) if error.to_string().contains("1 MiB")));
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), before);
        let st = session.doc().unwrap();
        assert_eq!((st.history.undo.len(), st.history.redo.len()), history);
        assert_eq!(st.selection, selection);
        assert_eq!(session.journal.len(), journal);

        session.execute("select.globalEdit", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
        let after = session.execute(QUERY, &json!({})).unwrap();
        assert!(after["source"].as_str().unwrap().contains("M10 30 L50 30"));
    }

    #[test]
    fn renaming_a_projected_id_preserves_the_other_objects_id_through_undo() {
        let mut session = editing_session();
        let renamed = add_named_path(&mut session, "C", None);
        let other = add_named_path(&mut session, "C", None);
        let link = add_named_path(&mut session, "Link", None);
        session
            .edit("Link to the second path", |doc, _| {
                doc.node_mut(other).unwrap().locked = true;
                doc.node_mut(link).unwrap().edit_attrs(|attrs| attrs.url = "#C-2".into());
                Ok(())
            })
            .unwrap();
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(marked_element(source, renamed).contains("id=\"C\""));
        assert!(marked_element(source, other).contains("id=\"C-2\""));
        assert!(source.contains("xlink:href=\"#C-2\""));

        let draft = source.replacen("id=\"C\"", "id=\"D\"", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(marked_element(source, renamed).contains("id=\"D\""));
        assert!(marked_element(source, other).contains("id=\"C-2\""), "the untouched object's emitted ID is preserved");
        assert!(source.contains("xlink:href=\"#C-2\""));
        let doc = &session.doc().unwrap().doc;
        assert!(doc.node(other).unwrap().extras().attrs.as_deref().and_then(|attrs| attrs.svg_id.as_ref()).is_none());
        let exported = vectorcraft_svg::export(doc, &ExportOptions::default());
        assert!(exported.contains("id=\"C-2\"") && exported.contains("xlink:href=\"#C-2\""));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
    }

    #[test]
    fn replay_accepts_canonical_classes_and_a_cleared_id() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Original", Some("custom-id"));
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        let draft = source.replace("id=\"custom-id\"", "id=\"\" class=\"brand  primary\"");
        let recording = session.journal.len();
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let action = session.journal_for_action(recording);
        let (command, params) = &action[0];
        let current = session.execute(QUERY, &json!({})).unwrap();
        let projected = marked_element(current["source"].as_str().unwrap(), id);
        assert!(projected.contains("class=\"brand primary\""));
        assert!(!projected.contains("id=\""));
        assert_eq!(session.execute(command, params).unwrap()["changed"], 0, "canonical output counts as already applied");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(command, params).unwrap()["changed"], 1);
    }

    #[test]
    fn an_id_edit_preserves_hidden_assignments_and_can_clear_a_visible_id() {
        let mut session = editing_session();
        let first = add_named_path(&mut session, "C", None);
        let hidden = add_named_path(&mut session, "C", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let draft = original["source"].as_str().unwrap().replacen("id=\"C\"", "id=\"D\"", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        assert_eq!(session.doc().unwrap().doc.svg_source_id(hidden, "C"), Some("C-2"));
        session
            .edit("Hide the second path", |doc, _| {
                doc.node_mut(hidden).unwrap().visible = false;
                Ok(())
            })
            .unwrap();
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(!source.contains(&format!("data-vc-source-node=\"{}\"", hidden.0)));
        let collision = source.replacen("id=\"D\"", "id=\"C-2\" class=\"collision\"", 1);
        let request = json!({"uid": current["uid"], "revision": current["revision"], "source": collision});
        let recorded = session.journal.len();
        let error = session.execute(EDIT, &request).unwrap_err().to_string();
        assert!(error.contains("ID is already assigned"), "{error}");
        assert_eq!(session.execute(QUERY, &json!({})).unwrap(), current);
        assert_eq!(session.journal.len(), recorded);
        assert_eq!(session.doc().unwrap().doc.svg_source_id(hidden, "C"), Some("C-2"));

        let draft = source.replacen("id=\"D\"", "id=\"E\"", 1);
        assert_eq!(apply_source(&mut session, &current, draft)["changed"], 1);
        assert_eq!(session.doc().unwrap().doc.svg_source_id(hidden, "C"), Some("C-2"));
        session
            .edit("Show the second path", |doc, _| {
                doc.node_mut(hidden).unwrap().visible = true;
                Ok(())
            })
            .unwrap();
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(marked_element(source, hidden).contains("id=\"C-2\""));
        let draft = source.replacen("id=\"E\"", "id=\"\"", 1);
        assert_eq!(apply_source(&mut session, &current, draft)["changed"], 1);
        assert!(session.doc().unwrap().doc.svg_source_id(first, "E").is_none());
        let cleared = session.execute(QUERY, &json!({})).unwrap();
        assert!(!marked_element(cleared["source"].as_str().unwrap(), first).contains("id=\""));
    }

    #[test]
    fn retained_projected_ids_survive_saving_and_do_not_follow_pasted_or_removed_nodes() {
        let mut session = editing_session();
        let renamed = add_named_path(&mut session, "C", None);
        let retained = add_named_path(&mut session, "C", None);
        assert!(serde_json::to_value(&*session.doc().unwrap().doc).unwrap().get("svg_source_ids").is_none());
        let original = session.execute(QUERY, &json!({})).unwrap();
        let draft = original["source"].as_str().unwrap().replacen("id=\"C\"", "id=\"D\"", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let saved = session.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap();

        let mut reopened = Session::new();
        reopened.execute("document.open", &json!({"name": "identity.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();
        let projected = reopened.execute(QUERY, &json!({})).unwrap();
        let source = projected["source"].as_str().unwrap();
        assert!(marked_element(source, renamed).contains("id=\"D\""));
        assert!(marked_element(source, retained).contains("id=\"C-2\""), "the unchanged ID survives native save and reopen");

        reopened.execute("select.set", &json!({"ids": [retained.0]})).unwrap();
        reopened.execute("edit.copy", &json!({})).unwrap();
        let pasted = reopened.execute("edit.paste", &json!({})).unwrap();
        let copy = NodeId(pasted["ids"][0].as_u64().unwrap());
        assert_ne!(copy, retained);
        assert!(reopened.doc().unwrap().doc.svg_source_id(copy, "C").is_none());
        let projected = reopened.execute(QUERY, &json!({})).unwrap();
        let source = projected["source"].as_str().unwrap();
        assert!(marked_element(source, retained).contains("id=\"C-2\""));
        assert!(!marked_element(source, copy).contains("id=\"C-2\""), "the copied object allocates its own ID");

        reopened.execute("select.set", &json!({"ids": [retained.0]})).unwrap();
        reopened.execute("edit.clear", &json!({})).unwrap();
        let new_path = add_named_path(&mut reopened, "C-2", None);
        let projected = reopened.execute(QUERY, &json!({})).unwrap();
        assert!(marked_element(projected["source"].as_str().unwrap(), new_path).contains("id=\"C-2\""));
        let saved = reopened.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap();
        reopened.execute("document.open", &json!({"name": "after-delete.vectorcraft", "dataBase64": saved["dataBase64"]})).unwrap();
        assert!(reopened.doc().unwrap().doc.node(retained).is_none());
        assert!(reopened.doc().unwrap().doc.svg_source_id(retained, "C").is_none(), "retained IDs for removed nodes are omitted when saving");
        let projected = reopened.execute(QUERY, &json!({})).unwrap();
        assert!(marked_element(projected["source"].as_str().unwrap(), new_path).contains("id=\"C-2\""));
    }

    #[test]
    fn clearing_a_custom_svg_id_falls_back_to_the_name_in_normal_export() {
        let mut session = editing_session();
        add_named_path(&mut session, "NamedPath", Some("custom-id"));
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(source.contains("id=\"custom-id\""));
        let draft = source.replacen(" id=\"custom-id\"", "", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let edited = session.execute(QUERY, &json!({})).unwrap();
        let source = edited["source"].as_str().unwrap();
        assert!(!source.contains("id=\"custom-id\"") && !source.contains("id=\"NamedPath\""));
        let doc = &session.doc().unwrap().doc;
        let exported = vectorcraft_svg::export(doc, &ExportOptions::default());
        assert!(exported.contains("id=\"NamedPath\""), "normal export falls back to the object name");
    }
}
