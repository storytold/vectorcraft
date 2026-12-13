//! Map edits of a live SVG projection back to the native nodes that produced it.

use std::collections::{BTreeMap, HashMap, HashSet};

use craft_geom::{BezPath, PathData};
use craft_svg::tree::usvg::roxmltree::{Document, Node, ParsingOptions};
use vectorcraft_doc::{MAX_COORD, NodeId};

pub const MAX_BYTES: usize = 1024 * 1024;
pub const DECIMALS: u8 = 7;
const KEY: &str = "data-vc-source-node";
const EDITABLE: [&str; 3] = ["id", "class", "d"];

pub struct SourceEdit {
    pub node: NodeId,
    pub id: Option<String>,
    pub class: Option<Vec<String>>,
    pub path: Option<SourcePathEdit>,
}

pub struct SourcePathEdit {
    pub path: PathData,
    original: String,
}

impl SourcePathEdit {
    /// SVG projection may write the result of an effect instead of the native path's points.
    pub fn matches_native(&self, path: &PathData) -> bool {
        self.original == crate::export::source_path_data(path)
    }
}

fn parse(text: &str) -> Result<Document<'_>, String> {
    if text.len() > MAX_BYTES {
        return Err("SVG Source is limited to 1 MiB".into());
    }
    let options = ParsingOptions { allow_dtd: false, nodes_limit: 60_000, ..Default::default() };
    let xml = Document::parse_with_options(text, options).map_err(|e| e.to_string())?;
    let name = xml.root_element().tag_name();
    if name.name() != "svg" || name.namespace() != Some("http://www.w3.org/2000/svg") {
        return Err("Expected an SVG document".into());
    }
    Ok(xml)
}

fn key(node: Node<'_, '_>) -> Option<NodeId> {
    node.attribute(KEY)?.parse().ok().map(NodeId)
}

fn payload_text<'a>(node: Node<'a, '_>, include_space: bool) -> impl Iterator<Item = &'a str> {
    node.children().filter(|n| n.is_text()).filter_map(|n| n.text()).filter(move |t| include_space || !t.trim().is_empty())
}

fn other_attrs<'a, 'input>(node: Node<'a, 'input>, editable: bool) -> BTreeMap<(Option<&'a str>, &'a str), &'a str> {
    node.attributes()
        .filter(|a| !editable || a.namespace().is_some() || !EDITABLE.contains(&a.name()))
        .map(|a| ((a.namespace(), a.name()), a.value()))
        .collect()
}

fn valid_id(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// An edit may change the ID, CSS class list and path data of an existing object. Structure and
/// other attributes must match the projection, so an unsupported edit cannot silently lose native art.
pub fn changes(original: &str, draft: &str) -> Result<Vec<SourceEdit>, String> {
    let old = parse(original)?;
    let new = parse(draft)?;
    let mut keys = HashMap::new();
    for n in old.descendants().filter(|n| n.is_element()) {
        if let Some(key) = key(n) {
            *keys.entry(key).or_insert(0_u32) += 1;
        }
    }
    let mut all_ids = HashSet::new();
    let mut parents = HashMap::new();
    let mut after = new.descendants().filter(|n| n.is_element());
    let mut changes = Vec::new();
    for a in old.descendants().filter(|n| n.is_element()) {
        let Some(b) = after.next() else { return Err("Adding or removing SVG elements is unavailable in SVG Source".into()) };
        let edit_key = key(a).filter(|id| keys.get(id) == Some(&1));
        let parent = a.parent_element().and_then(|parent| parents.get(&parent.id())).copied();
        let include_space = parent.is_some_and(|(_, include_space)| include_space) || matches!(a.tag_name().name(), "text" | "tspan" | "textPath");
        if a.tag_name() != b.tag_name()
            || parent.map(|(id, _)| id) != b.parent_element().map(|parent| parent.id())
            || a.attribute(KEY) != b.attribute(KEY)
            || !payload_text(a, include_space).eq(payload_text(b, include_space))
            || other_attrs(a, edit_key.is_some()) != other_attrs(b, edit_key.is_some())
        {
            return Err("SVG Source can edit the ID, classes, and path data on existing objects".into());
        }
        parents.insert(a.id(), (b.id(), include_space));
        if let Some(id) = b.attribute("id")
            && !all_ids.insert(id)
        {
            return Err("SVG element IDs must be unique".into());
        }
        let Some(node) = edit_key else { continue };
        let different = |name| (a.attribute(name) != b.attribute(name)).then(|| b.attribute(name).unwrap_or_default());
        let id = different("id").map(str::to_owned);
        if id.as_ref().is_some_and(|id| !id.is_empty() && (id.len() > 256 || !valid_id(id))) {
            return Err("Use an SVG ID beginning with a letter or underscore, with letters, numbers, periods, hyphens or underscores".into());
        }
        let class = different("class").map(|classes| classes.split_ascii_whitespace().map(str::to_owned).collect::<Vec<_>>());
        if class.as_ref().is_some_and(|classes| classes.len() > 128 || classes.iter().any(|c| c.len() > 256)) {
            return Err("SVG Source supports up to 128 classes per object, each up to 256 bytes".into());
        }
        let path = different("d")
            .map(|value| -> Result<SourcePathEdit, String> {
                let bezier = BezPath::from_svg(value).map_err(|e| format!("Invalid SVG path: {e}"))?;
                let path = PathData::from_bezpath(&bezier);
                if a.tag_name().name() != "path" || path.is_empty() {
                    return Err("Enter a nonempty path description in the d attribute".into());
                }
                let valid = path
                    .subpaths
                    .iter()
                    .flat_map(|subpath| &subpath.anchors)
                    .all(|anchor| [anchor.p, anchor.h_in, anchor.h_out].into_iter().all(|p| p.x.abs() <= MAX_COORD && p.y.abs() <= MAX_COORD));
                if !valid {
                    return Err("Path coordinates are outside VectorCraft's drawing range".into());
                }
                Ok(SourcePathEdit { path, original: a.attribute("d").unwrap_or_default().to_owned() })
            })
            .transpose()?;
        if id.is_some() || class.is_some() || path.is_some() {
            changes.push(SourceEdit { node, id, class, path });
        }
    }
    if after.next().is_some() {
        return Err("Adding or removing SVG elements is unavailable in SVG Source".into());
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg"><path data-vc-source-node="42" id="mark" d="M0 0 L10 10"/></svg>"#;

    #[test]
    fn only_supported_attributes_are_changed() {
        let next = SOURCE.replace("id=\"mark\"", "id=\"icon\" class=\"brand primary\"").replace("L10 10", "L20 15");
        let edits = changes(SOURCE, &next).unwrap();
        let [edit] = edits.as_slice() else { panic!("expected exactly one edit") };
        assert_eq!(edit.node, NodeId(42));
        assert_eq!(edit.id.as_deref(), Some("icon"));
        assert_eq!(edit.class.as_deref(), Some(["brand".to_owned(), "primary".to_owned()].as_slice()));
        assert!(edit.path.is_some());
        assert!(changes(SOURCE, &next.replace("node=\"42\"", "node=\"43\"")).is_err());
        assert!(changes(SOURCE, &next.replace("L20 15", "Lbad")).is_err());
        assert!(changes(SOURCE, &next.replace("id=\"icon\"", "id=\"icon\" opacity=\"0.5\"")).is_err());
    }

    #[test]
    fn path_edits_require_the_original_native_geometry() {
        let edits = changes(SOURCE, &SOURCE.replace("L10 10", "L20 15")).unwrap();
        let edit = edits[0].path.as_ref().unwrap();
        let path = |text| PathData::from_bezpath(&BezPath::from_svg(text).unwrap());
        assert!(edit.matches_native(&path("M0 0 L10 10")));
        assert!(!edit.matches_native(&path("M0 0 L5 5")));
        let outside = SOURCE.replace("L10 10", &format!("L{} 10", MAX_COORD * 2.0));
        assert!(changes(SOURCE, &outside).is_err());
    }

    #[test]
    fn formatting_is_ignored_except_where_text_whitespace_is_visible() {
        let original = r#"<svg xmlns="http://www.w3.org/2000/svg"><g><text><tspan> a</tspan></text></g></svg>"#;
        let formatted = original.replace("<g>", "\n <g>").replace("<text>", "<!-- group --> <text>");
        assert!(changes(original, &formatted).unwrap().is_empty());
        assert!(changes(original, &formatted.replace("> a<", ">a<")).is_err());
        assert!(changes(original, &formatted.replace("<g>", "<g/>").replace("</g>", "")).is_err());
    }
}
