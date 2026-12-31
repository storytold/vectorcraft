use materialcraft_core::{ComponentUsage, GraphPortMetadata, Node, UsageBinding, Value};
use roxmltree::Node as XmlNode;

use super::xml::{child_element, child_value, children_named};

pub(super) fn read(element: XmlNode, dependencies: &std::collections::HashMap<String, String>) -> GraphPortMetadata {
    let usages = child_element(element, "usages")
        .into_iter()
        .flat_map(|usages| children_named(usages, "usage"))
        .map(|row| UsageBinding {
            name: child_value(row, "name").unwrap_or_default().into(),
            components: child_value(row, "components").map(str::to_owned),
            color_space: child_value(row, "colorspace").map(str::to_owned),
        })
        .collect();
    let entries = read_entries(element, dependencies);
    GraphPortMetadata { usages, entries, visible_if: child_value(element, "visibleIf").unwrap_or_default().into(), widget: None }
}

pub(super) fn read_entries(element: XmlNode, dependencies: &std::collections::HashMap<String, String>) -> Vec<materialcraft_core::MetadataEntry> {
    child_element(element, "metadata")
        .into_iter()
        .flat_map(|meta| meta.children())
        .filter_map(|entry| {
            use materialcraft_core::{MetadataEntry, MetadataKind};
            let kind = match entry.tag_name().name() {
                "treestr" => MetadataKind::String,
                "treeurl" => MetadataKind::Url,
                _ => return None,
            };

            let key = child_value(entry, "name")?.to_owned();
            let raw = child_value(entry, "value").unwrap_or_default();
            let (value, package) = if kind == MetadataKind::Url
                && let Some((path, uid)) = raw.strip_prefix("pkg:///").and_then(|v| v.split_once("?dependency="))
                && let Some(package) = dependencies.get(uid)
            {
                (path.to_owned(), if package == super::constant::SELF_DEPENDENCY { String::new() } else { package.clone() })
            } else {
                (raw.to_owned(), String::new())
            };
            Some(MetadataEntry { key, kind, value, package })
        })
        .collect()
}

pub(super) fn apply(node: &mut Node, metadata: std::sync::Arc<GraphPortMetadata>) {
    let first = metadata.usages.first();
    let index = first.map_or(ComponentUsage::ANY_INDEX, |row| ComponentUsage::index(&row.name));
    node.params.insert("usage".into(), Value::Enum(index));
    if let Some(space) = first.and_then(|row| row.color_space.as_ref()) {
        node.params.insert("usage_color_space".into(), Value::Text(space.clone()));
    }
    node.port_metadata = Some(metadata);
}
