use crate::{Cooked, identifier};
use craft_texture::Image;
use materialcraft_core::{ComponentUsage, Graph, Node, NodeId};

pub fn output_usage(node: &Node) -> &'static str {
    let index = node.primary_usage_index();
    if index != ComponentUsage::ANY_INDEX {
        return ComponentUsage::from_index(index).id;
    }

    // A custom role can declare a familiar alias for the same samples
    // Keep an explicit Any and never borrow the role of another packed channel
    let Some((first, aliases)) = node.port_metadata.as_ref().and_then(|metadata| metadata.usages.split_first()) else {
        return ComponentUsage::ANY.id;
    };
    if first.name.trim().is_empty() || first.name.trim().eq_ignore_ascii_case(ComponentUsage::ANY.id) {
        return ComponentUsage::ANY.id;
    }

    let alias = aliases
        .iter()
        .filter(|row| row.components == first.components && row.color_space == first.color_space)
        .map(|row| ComponentUsage::index(&row.name))
        .find(|&index| index != ComponentUsage::ANY_INDEX);
    ComponentUsage::from_index(alias.unwrap_or(index)).id
}

/// The graph's output nodes with their usage id and image, in node order
pub fn outputs<'c>(graph: &Graph, cooked: &'c Cooked) -> Vec<(NodeId, &'static str, String, Option<&'c Image>)> {
    graph.nodes.iter().filter(|n| n.def == "output").map(|n| (n.id, output_usage(n), identifier(n), cooked.image(n.id, 0))).collect()
}
