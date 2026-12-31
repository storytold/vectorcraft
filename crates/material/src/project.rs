//! A `.mcraft` file: a ZIP with one SBS document at its root, and the pictures and packages the document uses.

mod link_recovery;
mod members;
mod project_archive;
pub(crate) use project_archive::ProjectArchive;

use crate::{FormatError, Result, sbs};
use materialcraft_core::{Package, Resource, ResourceBytes, Value};
use std::cell::Cell;
use std::collections::BTreeMap;

pub(crate) const EXT: &str = "mcraft";
// Only new projects opt into resolving package paths relative to the archive on disk
// Unmarked archives can have missing private members with exactly the same names
const EXTERNAL_PACKAGES: &[u8] = b"<?materialcraft external-packages=\"1\"?>";

fn bad(message: impl Into<String>) -> FormatError {
    FormatError::BadPackage(message.into())
}

pub(crate) fn is_archive(bytes: &[u8]) -> bool {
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
    let metadata = package
        .metadata
        .iter()
        .chain(package.graphs.iter().flat_map(|graph| &graph.metadata))
        .filter_map(materialcraft_core::MetadataEntry::dependency);
    package.graphs.iter().flat_map(graph_references).chain(metadata).map(str::to_owned).collect()
}

/// Rewrite package references to the names the packages have in `Package::dependencies`.
fn remap(package: &mut Package, names: &BTreeMap<String, String>) {
    if names.is_empty() {
        return;
    }

    let replacement = |source: &str| names.get(source).cloned();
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

/// Read the document of an archive and the packages inside the archive that it uses. The unpacked members and the
/// pictures inside the documents are charged to `budget`.
pub(crate) fn read(bytes: &[u8], identity: &str, budget: &Cell<u64>) -> Result<sbs::SbsRead> {
    let archive = ProjectArchive::open(bytes, budget.get())?.unpack()?;
    let unpacked = archive.files.values().map(|bytes| bytes.len() as u64).sum();
    budget.set(budget.get().checked_sub(unpacked).ok_or_else(|| bad("The archive unpacks to too many bytes"))?);
    ArchiveReader::new(&archive, identity, budget)?.read()
}

/// The namespace for dependencies private to this archive identity.
fn dependency_prefix(identity: &str) -> String {
    format!("mcraft://{identity}!/")
}

pub(crate) fn detach_archive_member(resource: &mut Resource) {
    // A library SBS can retain shared aliases, but must write its own copy of an archive member
    if !resource.bytes.is_empty() && !resource.source.starts_with("sbs://") {
        resource.source.clear();
    }
}

/// The unpacked members of an archive, by path, and the path of its document.
pub(crate) struct ProjectFiles {
    entry: String,
    files: BTreeMap<String, ResourceBytes>,
}

struct ArchiveReader<'a> {
    archive: &'a ProjectFiles,
    prefix: String,
    external_packages: bool,
    members: members::Members<'a>,
    /// Packages that are used and whose own references were not followed yet
    pending: BTreeMap<String, sbs::SbsRead>,
    packages: BTreeMap<String, Package>,
    /// Another caller may need a graph in a previously rejected candidate
    candidates: BTreeMap<&'a str, Result<sbs::SbsRead>>,
    warnings: Vec<String>,
    root_referenced: bool,
}

impl<'a> ArchiveReader<'a> {
    fn new(archive: &'a ProjectFiles, identity: &str, budget: &'a Cell<u64>) -> Result<Self> {
        let xml = archive.files.get(&archive.entry).ok_or_else(|| bad("Missing SBS entry"))?;
        let members = members::Members::new(archive, budget);
        let initial = members.read(&archive.entry, identity)?;
        Ok(Self {
            archive,
            prefix: dependency_prefix(identity),
            external_packages: xml.as_slice().trim_ascii_end().ends_with(EXTERNAL_PACKAGES),
            members,
            pending: BTreeMap::from([(archive.entry.clone(), initial)]),
            packages: BTreeMap::new(),
            candidates: BTreeMap::new(),
            warnings: Vec::new(),
            root_referenced: false,
        })
    }

    fn read(mut self) -> Result<sbs::SbsRead> {
        while let Some((file, mut read)) = self.pending.pop_first() {
            self.warnings.append(&mut read.warnings);
            let names = self.follow(&file, &read.pkg);
            remap(&mut read.pkg, &names);
            self.packages.insert(file, read.pkg);
        }
        self.repair_moved_graphs();

        // Keep the root alias when a graph refers to its archive member by filename
        let root = &self.archive.entry;
        let mut package = if self.root_referenced { self.packages.get(root).cloned() } else { self.packages.remove(root) }
            .ok_or_else(|| bad("Missing SBS package"))?;
        package.dependencies =
            self.packages.into_iter().map(|(path, package)| (format!("{}{path}", self.prefix), std::sync::Arc::new(package))).collect();
        Ok(sbs::SbsRead { pkg: package, warnings: self.warnings })
    }

    /// Load the archived packages that `package` uses, and return the names its references get.
    fn follow(&mut self, file: &str, package: &Package) -> BTreeMap<String, String> {
        let mut names = BTreeMap::new();
        for reference in references(package) {
            if reference.starts_with("sbs://") || names.contains_key(&reference) {
                continue;
            }

            // These packages are files outside the archive, which are not read
            if self.external_packages && file == self.archive.entry && !reference.contains("://") && package_path(&reference) {
                self.warnings.push(format!("The package `{reference}` is outside the file and was not read"));
                continue;
            }

            let Ok(original) = resolve(file, &reference) else {
                // Isolate invalid references after ZIP entries have been validated
                self.warnings.push(format!("Ignored invalid archived dependency `{reference}` in `{file}`"));
                names.insert(reference.clone(), format!("{}{reference}", self.prefix));
                continue;
            };

            // Keep even a missing reference private to this archive
            names.insert(reference.clone(), format!("{}{original}", self.prefix));
            let Some(target) = self.members.find(&original, file) else {
                self.warnings.push(format!("Could not resolve archived dependency `{original}` in `{file}`"));
                continue;
            };
            if target != file && !self.load(target, &original, &reference, file, package) {
                continue;
            }

            self.root_referenced |= target == self.archive.entry;
            if target != original {
                names.insert(reference, format!("{}{target}", self.prefix));
            }
        }
        names
    }

    /// Load the archive member `target` for `reference`, unless it is loaded already. `false` when it cannot be used.
    fn load(&mut self, target: &'a str, original: &str, reference: &str, file: &str, caller: &Package) -> bool {
        let loaded = self.packages.get(target).or_else(|| self.pending.get(target).map(|read| &read.pkg));
        let source = match loaded {
            Some(source) => source,
            None => match self.candidates.entry(target).or_insert_with(|| self.members.read(target, target)) {
                Ok(read) => &read.pkg,
                Err(error) => {
                    self.warnings.push(format!("Could not read archived dependency `{original}` in `{file}`: {error}"));
                    return false;
                }
            },
        };

        if target != original && !link_recovery::accepts(caller, reference, source) {
            self.warnings.push(format!("Could not resolve `{original}` in `{file}`: `{target}` lacks a unique matching graph"));
            return false;
        }

        if let Some(Ok(next)) = self.candidates.remove(target) {
            self.pending.insert(target.to_owned(), next);
        }
        true
    }

    /// Resolve graph moves after all members are available, including forward references and cycles.
    fn repair_moved_graphs(&mut self) {
        if self.packages.len() < 2 && !self.root_referenced {
            return;
        }

        let (packages, warnings) = (&self.packages, &mut self.warnings);
        let repairs: Vec<_> = packages
            .iter()
            .filter_map(|(path, package)| {
                let repaired = link_recovery::reconnect(package, |file| packages.get(file.strip_prefix(&self.prefix)?), warnings)?;
                Some((path.clone(), repaired))
            })
            .collect();
        self.packages.extend(repairs);
    }
}

#[cfg(test)]
#[path = "project.test.rs"]
mod tests;
