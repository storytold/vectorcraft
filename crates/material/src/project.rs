//! SBS XML and its adjacent resources, either as files or a MaterialCraft ZIP.
//! Both representations use the same clean-room SBS reader and writer.

pub mod link_recovery;
mod members;
mod project_archive;
mod project_files;
pub(crate) use project_archive::ProjectArchive;
pub use project_files::ProjectFiles;

use crate::{FormatError, Result, sbs};
use materialcraft_core::{Package, Resource, Value};
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;

pub const EXT: &str = "mcraft";
pub const SBS_ENTRY: &str = "package.sbs";
// Only new projects opt into resolving package paths relative to the archive on disk
// Unmarked archives can have missing private members with exactly the same names
const EXTERNAL_PACKAGES: &[u8] = b"<?materialcraft external-packages=\"1\"?>";
/// Most bytes all members may expand to together. Without a total, many individually allowed
/// members could expand far past what one open should spend (audit: MaterialCraft #1).
const MAX_TOTAL_EXPANDED_BYTES: u64 = 1 << 30;

fn bad(message: impl Into<String>) -> FormatError {
    FormatError::BadPackage(message.into())
}

pub fn is_archive(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

/// The file opener also accepts SBS XML with no extension. Dots in parent directories
/// are unrelated to the source filename, including when reading Windows paths elsewhere.
pub(crate) fn package_path(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    !matches!(name, "" | "." | "..")
        && std::path::Path::new(name).extension().is_none_or(|ext| ext.eq_ignore_ascii_case(EXT) || ext.eq_ignore_ascii_case(sbs::SBS_EXT))
}

fn graph_references(graph: &materialcraft_core::Graph) -> impl Iterator<Item = &str> {
    let instances = graph.instances().map(|instance| instance.package.as_str());
    let legacy = graph.nodes.iter().filter_map(|node| match node.params.get("sbs_package") {
        Some(Value::Text(path)) => Some(path.as_str()),
        _ => None,
    });
    let metadata = graph.nodes.iter().flat_map(materialcraft_core::Node::metadata_dependencies);

    instances.chain(legacy).chain(metadata).filter(|path| !path.is_empty())
}

fn references(package: &Package) -> Vec<String> {
    let metadata =
        package.metadata.iter().chain(package.graphs.iter().flat_map(|graph| &graph.metadata)).filter_map(materialcraft_core::MetadataEntry::dependency);
    package.graphs.iter().flat_map(graph_references).chain(metadata).map(str::to_owned).collect()
}

/// Rewrite package references to their new runtime identities using the writer's dependency mapping.
pub fn remap_package_references(package: &mut Package, names: &BTreeMap<String, String>) {
    remap(package, names, "");
}

fn remap(package: &mut Package, names: &BTreeMap<String, String>, folder: &str) {
    if names.is_empty() {
        return;
    }

    // Only bundled siblings share a directory with their owner
    let replacement = |source: &str| {
        let path = names.get(source)?;
        let relative = path.strip_prefix(folder).and_then(|rest| rest.strip_prefix('/'));
        Some(if folder.is_empty() { path.clone() } else { relative.unwrap_or(path).to_owned() })
    };

    package.remap_header_dependencies(replacement);
    for graph in &mut package.graphs {
        // Mutable access would copy every node of a shared graph
        if !graph_references(graph).any(|path| names.contains_key(path)) {
            continue;
        }

        for instance in graph.instances_mut() {
            if let Some(path) = replacement(&instance.package) {
                instance.package = path;
            }
        }

        for node in &mut graph.nodes {
            node.remap_metadata_dependencies(replacement);
            if let Some(Value::Text(path)) = node.params.get_mut("sbs_package")
                && let Some(new) = replacement(path)
            {
                *path = new;
            }
        }
    }
}

/// Resolve archive references without allowing absolute paths or traversal outside the archive.
fn resolve(owner: &str, reference: &str) -> Result<String> {
    let reference = reference.replace('\\', "/");
    if reference.starts_with('/') || reference.contains(':') || reference.contains('\0') {
        return Err(bad("Invalid archive resource path"));
    }

    let mut components: Vec<_> = owner.rsplit_once('/').map_or(Vec::new(), |(parent, _)| parent.split('/').collect());
    for part in reference.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if components.pop().is_none() {
                    return Err(bad("Archive reference escapes its root"));
                }
            }
            name => components.push(name),
        }
    }
    Ok(components.join("/"))
}

/// Validate and unpack the archive once, including when the catalog needs the layout XML.
pub fn unpack(bytes: &[u8]) -> Result<ProjectFiles> {
    ProjectArchive::open(bytes, MAX_TOTAL_EXPANDED_BYTES)?.unpack()
}

pub fn read(bytes: &[u8], identity: &str) -> Result<sbs::SbsRead> {
    read_files(&unpack(bytes)?, identity, None, &|reference| sbs::library::read(reference).ok())
}

/// The namespace for dependencies private to this archive identity.
pub fn dependency_prefix(identity: &str) -> String {
    format!("mcraft://{identity}!/")
}

/// Move a recovered archive into its own namespace, including unresolved references.
pub fn rebase_archive_members(package: &mut Package, old_identity: &str, new_identity: &str) {
    let old_prefix = dependency_prefix(old_identity);
    let new_prefix = dependency_prefix(new_identity);
    let names: BTreeMap<_, _> = references(package)
        .into_iter()
        .chain(package.dependencies.keys().cloned())
        .chain(package.dependencies.values().flat_map(|source| references(source)))
        .filter_map(|name| {
            let member = name.strip_prefix(&old_prefix)?;
            let destination = format!("{new_prefix}{member}");
            Some((name, destination))
        })
        .collect();

    remap_package_references(package, &names);
    package.dependencies = std::mem::take(&mut package.dependencies)
        .into_iter()
        .map(|(name, mut source)| {
            remap_package_references(std::sync::Arc::make_mut(&mut source), &names);
            (names.get(&name).cloned().unwrap_or(name), source)
        })
        .collect();
}

pub(crate) fn detach_archive_member(resource: &mut Resource) {
    // A library SBS can retain shared aliases, but must write its own copy of an archive member
    if !resource.bytes.is_empty() && !resource.source.starts_with("sbs://") {
        resource.source.clear();
    }
}

/// The catalog has already parsed the root to inspect its layout. Use the same document for
/// the graph and record external reads through the catalog's resource tracker.
pub fn read_files(
    archive: &ProjectFiles,
    identity: &str,
    catalog_document: Option<&sbs::SbsDocument<'_>>,
    linked: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<sbs::SbsRead> {
    let root = &archive.entry;
    let external_packages = archive.xml()?.trim_ascii_end().ends_with(EXTERNAL_PACKAGES);
    let prefix = dependency_prefix(identity);
    let members = members::Members::new(archive, linked);
    let initial = members.read(root, identity, catalog_document)?;
    let mut pending = BTreeMap::from([(root.clone(), initial)]);
    let mut packages = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut root_referenced = false;

    // Another caller may need a graph in a previously rejected candidate
    let mut candidates = BTreeMap::new();
    while let Some((file, mut read)) = pending.pop_first() {
        warnings.append(&mut read.warnings);
        let mut names = BTreeMap::new();
        for reference in references(&read.pkg) {
            if reference.starts_with("sbs://") || names.contains_key(&reference) {
                continue;
            }

            // The engine resolves these links under the caller's file access rules
            // Assets and older archives still use the private member resolver below
            if external_packages && file == *root && !reference.contains("://") && package_path(&reference) {
                continue;
            }

            let Ok(original) = resolve(&file, &reference) else {
                // Isolate invalid references after ZIP entries have been validated
                warnings.push(format!("Ignored invalid archived dependency `{reference}` in `{file}`"));
                names.insert(reference.clone(), format!("{prefix}{reference}"));
                continue;
            };

            // Keep even a missing reference private to this archive
            names.insert(reference.clone(), format!("{prefix}{original}"));
            let Some(target) = members.find(&original, &file) else {
                warnings.push(format!("Could not resolve archived dependency `{original}` in `{file}`"));
                continue;
            };

            if target != file {
                let loaded = packages.get(target).or_else(|| pending.get(target).map(|read| &read.pkg));
                let source = match loaded {
                    Some(source) => source,
                    None => match candidates.entry(target).or_insert_with(|| members.read(target, target, None)) {
                        Ok(read) => &read.pkg,
                        Err(error) => {
                            warnings.push(format!("Could not read archived dependency `{original}` in `{file}`: {error}"));
                            continue;
                        }
                    },
                };

                if target != original && !link_recovery::accepts(&read.pkg, &reference, source) {
                    warnings.push(format!("Could not resolve `{original}` in `{file}`: `{target}` lacks a unique matching graph"));
                    continue;
                }

                if let Some(Ok(next)) = candidates.remove(target) {
                    pending.insert(target.to_owned(), next);
                }
            }

            root_referenced |= target == root;
            if target != original {
                names.insert(reference, format!("{prefix}{target}"));
            }
        }

        remap(&mut read.pkg, &names, "");
        packages.insert(file, read.pkg);
    }

    // Resolve graph moves after all members are available, including forward references and cycles
    if packages.len() > 1 || root_referenced {
        let unchanged = BTreeMap::new();
        let repairs: Vec<_> = packages
            .iter()
            .filter_map(|(path, package)| {
                let repaired = link_recovery::reconnect(package, &unchanged, |file| packages.get(file.strip_prefix(&prefix)?), &mut warnings)?;
                Some((path.clone(), repaired))
            })
            .collect();
        packages.extend(repairs);
    }

    // Keep the root alias when a graph refers to its archive member by filename
    let mut root_package =
        if catalog_document.is_some() && packages.len() == 1 && !root_referenced { packages.remove(root) } else { packages.get(root).cloned() }
            .ok_or_else(|| bad("Missing SBS package"))?;
    root_package.dependencies = packages.into_iter().map(|(path, package)| (format!("{prefix}{path}"), std::sync::Arc::new(package))).collect();
    Ok(sbs::SbsRead { pkg: root_package, warnings })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_files(path: &std::path::Path, files: &ProjectFiles) -> Result<()> {
    write_resources(path, &files.files, &files.entry, craft_atomic::NewFilePermissions::PlatformDefault)?;
    crate::write_atomic(path, files.xml()?)
}

#[cfg(not(target_arch = "wasm32"))]
fn write_resources(
    path: &std::path::Path,
    files: &BTreeMap<String, materialcraft_core::ResourceBytes>,
    entry: &str,
    permissions: craft_atomic::NewFilePermissions,
) -> Result<()> {
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let root = std::fs::canonicalize(parent).map_err(|error| bad(error.to_string()))?;
    ensure_directory(&root, "resources")?;
    for (name, bytes) in files {
        if name == entry {
            continue;
        }

        if !name.starts_with("resources/") || resolve("", name)? != *name {
            return Err(bad(format!("Invalid resource path `{name}`")));
        }

        if let Some((folder, _)) = name.rsplit_once('/') {
            ensure_directory(&root, folder)?;
        }
        let target = root.join(name);

        // Existing assets are immutable: they may be used by another SBS in this directory
        match craft_atomic::AtomicFs::create_new(&craft_atomic::RealFs, &target, permissions) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(bytes.as_slice()).and_then(|_| file.sync_all()) {
                    let _ = std::fs::remove_file(&target);
                    return Err(bad(error.to_string()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if std::fs::symlink_metadata(&target).map_err(|error| bad(error.to_string()))?.file_type().is_symlink()
                    || std::fs::metadata(&target).map_err(|error| bad(error.to_string()))?.len() != bytes.len() as u64
                    || std::fs::read(&target).map_err(|error| bad(error.to_string()))? != bytes.as_slice()
                {
                    return Err(bad(format!("Refusing to overwrite a different resource: {}", target.display())));
                }
            }
            Err(error) => return Err(bad(error.to_string())),
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn ensure_directory(root: &std::path::Path, relative: &str) -> Result<()> {
    let mut path = root.to_path_buf();
    for component in relative.split('/') {
        path.push(component);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.file_type().is_symlink() && metadata.is_dir() => {}
            Ok(_) => return Err(bad(format!("Resource directory is not a regular directory: {}", path.display()))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&path).map_err(|error| bad(error.to_string()))?,
            Err(error) => return Err(bad(error.to_string())),
        }
    }
    Ok(())
}

#[test]
fn remapping_without_links_preserves_shared_graphs() {
    let mut document = Package::new("Material");
    let mut graph = materialcraft_core::Graph::new("Surface");
    graph.add_node("uniform", [0.0; 2]);
    document.graphs.push(graph);
    let mut snapshot = document.clone();

    remap(&mut snapshot, &BTreeMap::new(), "");

    assert!(document.graphs[0].weak_snapshot().ptr_eq(&snapshot.graphs[0].weak_snapshot()));

    let unrelated = BTreeMap::from([("external.sbs".into(), "resources/1.sbs".into())]);
    remap(&mut snapshot, &unrelated, "resources");

    assert!(document.graphs[0].weak_snapshot().ptr_eq(&snapshot.graphs[0].weak_snapshot()));
}
