//! Import referenced resource declarations without recursively importing their owner's graphs.
use super::{
    constant::{MAX_XML_NODES, SELF_DEPENDENCY},
    sbs_reader::SbsReader,
    xml::{child_element, child_value},
};
use materialcraft_core::Package;
use roxmltree::Node;
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

fn relative_to(owner: &str, file: &str) -> String {
    let file = file.replace('\\', "/");
    if file.contains(':') || file.starts_with('/') {
        return file;
    }

    let owner = owner.replace('\\', "/");
    owner.rsplit_once('/').map_or_else(|| file.clone(), |(folder, _)| format!("{folder}/{file}"))
}

fn resource_path(resource: Node<'_, '_>) -> String {
    let mut parts: Vec<_> =
        resource.ancestors().skip(1).filter(|node| node.has_tag_name("group")).filter_map(|node| child_value(node, "identifier")).collect();
    parts.reverse();
    parts.push(child_value(resource, "identifier").unwrap_or(""));
    parts.join("/")
}

pub(super) fn read(reader: &mut SbsReader<'_, '_>, content: Node<'_, '_>, pkg: &mut Package, linked: &dyn Fn(&str) -> Option<Vec<u8>>) {
    const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
    const MAX_SOURCE_PACKAGES: usize = 64;
    const MAX_IMPORTED_RESOURCES: usize = 1024;

    let mut needed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for parameter in content.descendants().filter(|node| {
        node.has_tag_name("parameter") && matches!(child_value(*node, "name"), Some("bitmapresourcepath" | "vectorresourcepath" | "fontdata"))
    }) {
        let Some(url) = child_element(parameter, "paramValue").and_then(|value| child_value(value, "constantValueString")) else { continue };
        let (path, dependency) = reader.resolve_reference(url);
        if let Some(file) = dependency.filter(|file| file != SELF_DEPENDENCY) {
            needed.entry(file).or_default().insert(path);
        }
    }

    // Dependency resources cannot trigger recursive graph loads or unbounded XML work
    // What an archive unpacks also counts against the budget of the whole file
    let budget = reader.resource_budget;
    let mut remaining = MAX_SOURCE_BYTES;
    let mut remaining_data = crate::MAX_RESOURCE as usize;
    if needed.len() > MAX_SOURCE_PACKAGES {
        reader.warnings.add("Only the first 64 resource dependencies were read");
    }

    for (file, paths) in needed.into_iter().take(MAX_SOURCE_PACKAGES) {
        let result = (|| -> Result<(), String> {
            let bytes = linked(&file).ok_or("source package is unavailable")?;

            // Apply separate XML and resource budgets without inflating unrelated members
            let (xml, archive) = if crate::project::is_archive(&bytes) {
                let mut archive =
                    crate::project::ProjectArchive::open(&bytes, (remaining + remaining_data) as u64).map_err(|error| error.to_string())?;
                let xml = archive.root_xml(budget.get().min(remaining as u64)).map_err(|error| error.to_string())?;
                budget.set(budget.get().saturating_sub(xml.len() as u64));
                (Cow::Owned(xml), Some(RefCell::new(archive)))
            } else {
                (Cow::Borrowed(bytes.as_slice()), None)
            };
            remaining = remaining.checked_sub(xml.len()).ok_or("linked resource XML exceeds 64 MiB")?;

            let package_doc =
                craft_sbs::PackageDocument::parse_with_limits(&xml, MAX_SOURCE_BYTES as u64, MAX_XML_NODES).map_err(|err| match err {
                    craft_sbs::Error::InvalidUtf8(_) => "source package is not UTF-8",
                    craft_sbs::Error::NotPackage => "source is not an SBS package",
                    _ => "source package is not valid XML",
                })?;
            let document = package_doc.document();

            for resource in document.descendants().filter(|node| node.has_tag_name("resource")) {
                let path = resource_path(resource);
                if !paths.contains(&path) || reader.external_resource_names.contains_key(&(file.clone(), path.clone())) {
                    continue;
                }

                if reader.external_resource_names.len() >= MAX_IMPORTED_RESOURCES {
                    return Err("linked resources exceed the 1024-resource limit".into());
                }

                let identifier = child_value(resource, "identifier").unwrap_or("resource");
                let imported_index = pkg.resources.len();
                let name = reader.read_resource(resource, identifier, &path, pkg, &|reference| {
                    if let Some(archive) = &archive
                        && !reference.starts_with("sbs://")
                    {
                        let bytes = archive.borrow_mut().read_root_resource(reference, budget.get().min(remaining_data as u64)).ok().flatten()?;
                        budget.set(budget.get().saturating_sub(bytes.len() as u64));
                        return Some(bytes);
                    }

                    linked(&relative_to(&file, reference)).filter(|bytes| bytes.len() <= remaining_data)
                });

                if let Some(imported) = pkg.resources.get_mut(imported_index) {
                    if archive.is_some() {
                        crate::project::detach_archive_member(imported);
                    } else if !imported.source.is_empty() {
                        imported.source = relative_to(&file, &imported.source);
                    }

                    if let Some(left) = remaining_data.checked_sub(imported.bytes.len()) {
                        remaining_data = left;
                    } else {
                        imported.bytes = materialcraft_core::ResourceBytes::new(Vec::new());
                        reader.warnings.add("Linked resource data exceeds 256 MiB; remaining data is unavailable");
                    }
                }

                reader.external_resource_names.insert((file.clone(), path), name);
            }

            Ok(())
        })();
        if let Err(error) = result {
            reader.warnings.add(format!("Could not load resources from `{file}`: {error}"));
        }
    }
}
