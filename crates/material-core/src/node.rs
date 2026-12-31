use serde::{Deserialize, Serialize};

use crate::Value;
use crate::{BaseParameters, NodeId};
use std::collections::BTreeMap;

/// A node instance: a catalog definition (`def`) with parameter overrides
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portal: Option<Box<crate::DotPortal>>,
    pub id: NodeId,
    /// Catalog id, e.g. `blend`, `pixel_processor`, `output`, `input_color`, `graph_instance`
    pub def: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<crate::GraphInstance>,
    #[serde(skip)]
    pub dependency_aliases: crate::DependencyAliases,
    /// User label; empty = the definition's label
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Only labels assigned by the output creation commands may yield to the channel name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic_output_label: bool,
    /// Graph-space position of the node's top-left corner
    pub pos: [f32; 2],
    /// Values that differ from the catalog defaults
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Value>,
    /// Parameters driven by a graph input (param id → exposed input id)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub functions: BTreeMap<String, crate::FunctionGraph>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input_values: BTreeMap<String, crate::ValueType>,
    /// Explicitly shown (true) and omitted (false) image slots. Other indices follow the wires.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub image_inputs: BTreeMap<u8, bool>,
    /// Absent on legacy nodes, which derive their usage from the catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_metadata: Option<std::sync::Arc<crate::GraphPortMetadata>>,
    #[serde(default)]
    pub base: BaseParameters,
    /// A disabled node passes its first input through
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
}

impl Node {
    pub fn new(id: NodeId, def: &str, pos: [f32; 2]) -> Node {
        let mut node = Node {
            portal: None,
            id,
            def: def.into(),
            instance: None,
            dependency_aliases: None,
            label: String::new(),
            automatic_output_label: false,
            pos,
            params: BTreeMap::new(),
            bindings: BTreeMap::new(),
            functions: BTreeMap::new(),
            input_values: BTreeMap::new(),
            image_inputs: BTreeMap::new(),
            port_metadata: None,
            base: BaseParameters::default(),
            disabled: false,
        };
        if node.is_graph_port() {
            node.set_usage_bindings(Vec::new());
        }
        node
    }
}
