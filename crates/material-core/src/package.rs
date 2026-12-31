use crate::Resource;
use crate::{CoreError, Graph, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    /// Freeform package description and ordered text and resource entries
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata: Vec<crate::MetadataEntry>,
    /// Original SBS format header. The writer chooses its schema revision for new packages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_version: Option<String>,
    pub graphs: Vec<Graph>,
    /// Explicit SBS group paths, including folders without graphs
    #[serde(default)]
    pub folders: Vec<String>,
    /// Descriptions of SBS groups, keyed by their full folder path.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub folder_descriptions: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub resources: Vec<Resource>,
    /// Resolved source packages shared by cooks; SBS stores their file references instead
    #[serde(skip)]
    pub dependencies: std::collections::BTreeMap<String, std::sync::Arc<Package>>,
    /// Authored library link and resolved file per use, kept out of the serialized document.
    #[serde(skip)]
    pub dependency_aliases: crate::DependencyAliases,
    /// Format version of `package.json`
    #[serde(default = "version")]
    pub version: u32,
}

fn version() -> u32 {
    1
}

impl Package {
    /// The external resource packages referenced by the package and its graph ports.
    pub fn metadata_dependencies(&self) -> impl Iterator<Item = &str> {
        self.metadata
            .iter()
            .filter_map(crate::MetadataEntry::dependency)
            .chain(self.graphs.iter().flat_map(|graph| &graph.metadata).filter_map(crate::MetadataEntry::dependency))
            .chain(self.graphs.iter().flat_map(|graph| &graph.nodes).flat_map(crate::Node::metadata_dependencies))
    }

    /// Rebase package metadata with the same mapping used by the ports.
    pub fn remap_header_dependencies(&mut self, mut replacement: impl FnMut(&str) -> Option<String>) {
        for graph in &mut self.graphs {
            for index in 0..graph.metadata.len() {
                if let Some(path) = graph.metadata[index].dependency().and_then(&mut replacement)
                    && path != graph.metadata[index].package
                {
                    graph.metadata[index].package = path;
                }
            }
        }
        for entry in &mut self.metadata {
            if let Some(path) = entry.dependency().and_then(&mut replacement) {
                entry.package = path;
            }
        }
    }

    pub fn new(name: &str) -> Package {
        Package {
            name: name.into(),
            description: String::new(),
            metadata: Vec::new(),
            format_version: None,
            graphs: Vec::new(),
            folders: Vec::new(),
            folder_descriptions: Default::default(),
            resources: Vec::new(),
            version: 1,
            dependencies: Default::default(),
            dependency_aliases: Default::default(),
        }
    }

    pub fn graph(&self, i: usize) -> Result<&Graph> {
        self.graphs.get(i).ok_or(CoreError::NoGraph(i))
    }

    pub fn graph_mut(&mut self, i: usize) -> Result<&mut Graph> {
        self.graphs.get_mut(i).ok_or(CoreError::NoGraph(i))
    }

    pub fn graph_by_name(&self, name: &str) -> Option<(usize, &Graph)> {
        // Compares the parts of `Graph::sbs_path` without building the path of every graph
        let at_path = |g: &Graph| match g.folder.is_empty() {
            true => g.name == name,
            false => name.strip_prefix(g.folder.as_str()).and_then(|rest| rest.strip_prefix('/')) == Some(g.name.as_str()),
        };
        self.graphs.iter().enumerate().find(|(_, g)| at_path(g)).or_else(|| {
            let mut matches = self.graphs.iter().enumerate().filter(|(_, g)| g.name == name);
            let first = matches.next()?;
            matches.next().is_none().then_some(first)
        })
    }

    pub fn resource(&self, name: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.name == name)
    }

    pub fn instance_package(&self, node: &crate::Node) -> Option<&Package> {
        match node.instance.as_ref().map(|instance| instance.package.as_str()) {
            Some(file) if !file.is_empty() => self.dependencies.get(file).map(AsRef::as_ref),
            _ => Some(self),
        }
    }

    pub fn instance_graph(&self, node: &crate::Node) -> Option<(usize, &Graph)> {
        let name = node.instance.as_ref().map(|instance| instance.graph.as_str()).or_else(|| match node.params.get("graph") {
            Some(crate::Value::Text(name)) => Some(name.as_str()),
            _ => None,
        })?;
        self.instance_package(node)?.graph_by_name(name)
    }
}
