/// An authored link that can share its resolved file with differently spelled references.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DependencySite {
    Instance,
    GraphFunction { node: u32 },
    BaseFunction { parameter: crate::BaseParameter, node: u32 },
    ParameterFunction { parameter: String, node: u32 },
    DynamicFunction { parameter: String, node: u32 },
    PatternFunction { owner: String, pattern: u32, parameter: String, node: u32 },
    Metadata { entry: usize },
}

/// Original library alias and resolved file per link. Shared across copies and undo snapshots.
pub type DependencyAliases = Option<std::sync::Arc<Vec<(DependencySite, String, String)>>>;
