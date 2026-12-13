use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_svg::source::{DECIMALS, MAX_BYTES, changes};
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
    let edits = changes(&old, source).map_err(|e| bad(EDIT, e))?;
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
    fn simplifying_a_projected_path_keeps_its_geometry_editable() {
        let mut session = editing_session();
        let id = add_named_path(&mut session, "Editable", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let path = original["source"].as_str().unwrap();
        let straight = path.replace("C20 10 30 50 50 10", "L50 10");
        assert_eq!(apply_source(&mut session, &original, straight)["changed"], 1);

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
    fn renaming_a_projected_id_preserves_the_other_objects_id_through_undo() {
        let mut session = editing_session();
        let renamed = add_named_path(&mut session, "C", None);
        let other = add_named_path(&mut session, "C", None);
        let original = session.execute(QUERY, &json!({})).unwrap();
        let source = original["source"].as_str().unwrap();
        assert!(marked_element(source, renamed).contains("id=\"C\""));
        assert!(marked_element(source, other).contains("id=\"C-2\""));

        let draft = source.replacen("id=\"C\"", "id=\"D\"", 1);
        assert_eq!(apply_source(&mut session, &original, draft)["changed"], 1);
        let current = session.execute(QUERY, &json!({})).unwrap();
        let source = current["source"].as_str().unwrap();
        assert!(marked_element(source, renamed).contains("id=\"D\""));
        assert!(marked_element(source, other).contains("id=\"C-2\""), "the untouched object's emitted ID is preserved");
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute(QUERY, &json!({})).unwrap()["source"], original["source"]);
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
        let doc = &session.doc().unwrap().doc;
        let exported = vectorcraft_svg::export(doc, &ExportOptions::default());
        assert!(exported.contains("id=\"NamedPath\""), "normal export falls back to the object name");
    }
}
