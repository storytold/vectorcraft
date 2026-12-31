use materialcraft_core::{ComponentUsage, GraphPortMetadata, Node, UsageBinding, Value};
use roxmltree::Node as XmlNode;
use std::fmt::Write as _;

use super::xml::{child_element, child_value, children_named, xml_escape};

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

pub(super) fn write(out: &mut String, node: &Node, writer: &mut super::sbs_writer::SbsWriter) {
    if let Some(metadata) = &node.port_metadata {
        write_entries(out, &metadata.entries, writer);
    }
    let rows = node.usage_bindings();
    if !rows.is_empty() {
        out.push_str("<usages>");
        for row in &rows {
            write_row(out, &row.name, row.components.as_deref(), row.color_space.as_deref());
        }
        out.push_str("</usages>");
    }
    if let Some(condition) = node.port_metadata.as_ref().map(|data| &data.visible_if).filter(|value| !value.is_empty()) {
        let _ = write!(out, "<visibleIf v=\"{}\"/>", xml_escape(condition));
    }
}

pub(super) fn write_entries(out: &mut String, entries: &[materialcraft_core::MetadataEntry], writer: &mut super::sbs_writer::SbsWriter) {
    if !entries.is_empty() {
        out.push_str("<metadata>");
        for entry in entries {
            let tag = match entry.kind {
                materialcraft_core::MetadataKind::String => "treestr",
                materialcraft_core::MetadataKind::Url => "treeurl",
            };
            let value = if let Some(path) = materialcraft_core::metadata_resource_path(entry) {
                let uid = entry.dependency().map_or(super::constant::SELF_DEPENDENCY_UID, |path| writer.external_package_uid(path));
                format!("pkg:///{path}?dependency={uid}")
            } else {
                entry.value.clone()
            };
            let _ = write!(out, "<{tag}><name v=\"{}\"/><value v=\"{}\"/></{tag}>", xml_escape(&entry.key), xml_escape(&value));
        }
        out.push_str("</metadata>");
    }
}

fn write_row(out: &mut String, name: &str, components: Option<&str>, space: Option<&str>) {
    out.push_str("<usage>");
    if let Some(components) = components {
        let _ = write!(out, "<components v=\"{}\"/>", xml_escape(components));
    }
    let _ = write!(out, "<name v=\"{}\"/>", xml_escape(name));
    if let Some(space) = space {
        let _ = write!(out, "<colorspace v=\"{}\"/>", xml_escape(space));
    }
    out.push_str("</usage>");
}
