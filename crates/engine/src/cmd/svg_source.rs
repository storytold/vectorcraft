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
}
