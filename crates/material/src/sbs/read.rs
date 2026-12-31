use super::{placeholder::report_placeholders, sbs_read::SbsRead, sbs_reader::SbsReader, warnings::Warnings, xml::child_value};
use crate::{FormatError, Result};
use materialcraft_core::Package;
use roxmltree::Node as XmlNode;
use std::collections::{HashMap, HashSet};

/// Read an SBS document. `linked` returns the bytes of a file that the document names, and `resource_budget` holds the
/// bytes of pictures inside the document that can still be unpacked.
pub(crate) fn read_sbs(
    bytes: &[u8],
    name: &str,
    linked: &dyn Fn(&str) -> Option<Vec<u8>>,
    resource_budget: &std::cell::Cell<u64>,
) -> Result<SbsRead> {
    read_with_pattern_limit(bytes, name, linked, resource_budget, super::constant::MAX_CLONED_PATTERN_FUNCTION_NODES)
}

pub(super) fn read_with_pattern_limit(
    bytes: &[u8],
    name: &str,
    linked: &dyn Fn(&str) -> Option<Vec<u8>>,
    resource_budget: &std::cell::Cell<u64>,
    pattern_function_nodes_left: usize,
) -> Result<SbsRead> {
    let doc = craft_sbs::PackageDocument::parse(bytes).map_err(|error| FormatError::BadPackage(error.to_string()))?;
    let text = doc.text();
    let mut warnings = Warnings::default();
    let package_name = doc.package_name(name);

    // Include one probe byte so a valid inline asset can use the exact retained limit
    let inflation_work = std::cell::Cell::new(resource_budget.get().saturating_add(1));
    let mut reader = SbsReader {
        inflation_work,
        resource_budget,
        pattern_function_nodes_left,
        text,
        warnings: &mut warnings,
        dependencies: HashMap::new(),
        graph_names: HashSet::new(),
        unique_materials: HashMap::new(),
        resource_names: HashMap::new(),
        external_resource_names: HashMap::new(),
        direct_resource_names: HashMap::new(),
        used_resource_names: HashSet::new(),
    };

    for (uid, file) in doc.dependencies() {
        reader.dependencies.insert(uid.to_string(), file.to_string());
    }

    // Load resources before resolving graph references
    let content = doc.content();
    let mut pkg = Package::new(&package_name);
    pkg.description = child_value(doc.root(), "desc").unwrap_or_default().into();
    pkg.metadata = super::port_metadata::read_entries(doc.root(), &reader.dependencies);
    pkg.format_version = doc.format_version().filter(|version| !version.trim().is_empty()).map(str::to_string);
    let mut graph_elements: Vec<(String, XmlNode)> = Vec::new();
    if let Some(content) = content {
        reader.collect_items(content, "", &mut pkg, &mut graph_elements, linked)?;
        super::linked_resources::read(&mut reader, content, &mut pkg, linked);
        super::resource_replacement::read_direct(&mut reader, content, &mut pkg, linked);
    }

    // Name every graph first so instances can refer to graphs defined later in the file
    let mut names: Vec<String> = Vec::new();
    for (path, graph) in &graph_elements {
        let identifier = child_value(*graph, "identifier").unwrap_or("").trim();
        let name = if identifier.is_empty() { "Graph" } else { identifier }.to_string();
        reader.graph_names.insert(path.clone());
        if !graph.has_tag_name("function") {
            reader.unique_materials.entry(name.clone()).and_modify(|unique| *unique = None).or_insert_with(|| Some(path.clone()));
        }
        names.push(name);
    }

    for ((path, graph), name) in graph_elements.iter().zip(names) {
        let mut graph = reader.read_graph(*graph, name);
        graph.folder = path.rsplit_once('/').map_or("", |(folder, _)| folder).into();
        pkg.graphs.push(graph);
    }

    report_placeholders(&pkg, reader.warnings);
    super::sbs_value::warn_invalid_values(doc.root(), &mut warnings);
    Ok(SbsRead { pkg, warnings: warnings.finish() })
}
