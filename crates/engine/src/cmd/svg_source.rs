use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_svg::source::{DECIMALS, MAX_BYTES, SourceChanges, changes_with_ids, retain_ids};
use vectorcraft_svg::{ExportOptions, ImageMode};

use super::{CommandSpec, Result, Session, bad, cmd, has_doc};

const QUERY: &str = "document.svgSource";
const EDIT: &str = "document.editSvgSource";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "document.svgSource", "SVG Source", [], None, "{} returns editable SVG for the current document → {uid, revision, source}", has_doc, query),
        cmd!(
            "document.editSvgSource",
            "Edit SVG Source",
            [],
            None,
            "{uid, revision, source} edits existing objects' SVG IDs, classes and ordinary path data as one undo step. The source and revision come from document.svgSource. A stale revision, invalid XML or unsupported change leaves the art unchanged → {changed}",
            has_doc,
            edit
        ),
    ]
}

fn encode(st: &crate::DocState, cmd: &str) -> Result<String> {
    let opts = ExportOptions { artboard: None, editor_markers: true, decimals: DECIMALS, images: ImageMode::Link, ..Default::default() };
    let params = json!({"svg":{"images":"link"}});
    super::fileio::check_linked_scripts(cmd, "svg", st, &params)?;
    super::fileio::check_linked_images(cmd, "svg", st, &st.doc, &params)?;
    let source = vectorcraft_svg::export(&st.doc, &opts);
    if source.len() > MAX_BYTES {
        return Err(bad(cmd, "SVG Source is limited to 1 MiB"));
    }
    Ok(source)
}

fn query(s: &mut Session, _: &Value) -> Result<Value> {
    let st = s.doc()?;
    let source = encode(st, QUERY)?;
    Ok(json!({"uid":st.uid,"revision":st.revision,"source":source}))
}

fn edit(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    if p.get("uid").and_then(Value::as_u64) != Some(st.uid) || p.get("revision").and_then(Value::as_u64) != Some(st.revision) {
        return Err(bad(EDIT, "The document changed. Refresh SVG Source before editing."));
    }
    let source = p.get("source").and_then(Value::as_str).ok_or_else(|| bad(EDIT, "SVG Source must be text"))?;
    let old = encode(st, EDIT)?;
    let SourceChanges { edits, ids } = changes_with_ids(&old, source).map_err(|e| bad(EDIT, e))?;
    if edits.is_empty() {
        return Ok(json!({"changed":0}));
    }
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
    s.edit("Edit SVG Source", |doc, selection| {
        for edit in edits {
            let node = doc.node_mut(edit.node).ok_or_else(|| bad(EDIT, "An edited object disappeared"))?;
            if let Some(path) = edit.path {
                let slot = node.path_data_mut().ok_or_else(|| bad(EDIT, "The edited object is not a path"))?;
                *slot = path.path;
                selection.anchors.remove(&edit.node);
                selection.segments.remove(&edit.node);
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
            retain_ids(doc, ids);
        }
        Ok(())
    })?;
    Ok(json!({"changed":count}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::NodeId;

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
        let draft = source.replace("id=\"Original\"", "id=\"Updated\"").replace("C20 10 30 50 50 10", "C20 10 30 70 50 10");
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
        assert!(element.contains("id=\"Updated\"") && element.contains("C20 10 30 70 50 10"), "{element}");
        assert!(marked_element(replay, unrelated).contains("id=\"Unrelated\""));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], before["source"]);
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
