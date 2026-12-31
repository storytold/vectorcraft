use materialcraft_core::{Graph, Node};
use materialcraft_nodes::NodeDefinition;

/// Literal output size; cooking also evaluates any attached parameter function
pub fn node_size(graph: &Graph, definition: Option<&NodeDefinition>, node: &Node, input: Option<(u32, u32)>, maximum: Option<u32>) -> (u32, u32) {
    if node.disabled
        && let Some((width, height)) = input
    {
        return limit([width, height], maximum);
    }
    let (size, size_underflow) = graph.resolved_output_size(None, None);
    let parent = crate::ResolvedBaseParameters { size, size_underflow, ..Default::default() };
    let input = input
        .filter(|_| !definition.is_some_and(|definition| definition.generator))
        .map(|(width, height)| crate::ResolvedBaseParameters { size: [width, height], ..parent });
    let resolved = crate::ResolvedBaseParameters::resolve(&node.base, input, parent);

    limit(resolved.size, maximum)
}

/// A pixel processor can address individual bitmap texels, for example the permutation table in 3D Perlin.
/// Resizing that table merges adjacent addresses even when its entire contents fit in the preview.
pub(crate) fn cook_size(size: [u32; 2], node: &Node, index: &materialcraft_core::GraphIndex<'_>, options: &crate::Options<'_>) -> (u32, u32) {
    let [width, height] = size;
    if options.preserve_preview_lookups
        && let Some(side) = options.max_size
        && width.max(height) > side
        && u64::from(width) * u64::from(height) <= u64::from(side).pow(2)
        && node.def == "bitmap"
        && !node.disabled
        && node.base.size_mode == materialcraft_core::SizeMode::Absolute
        && !node.base.functions.contains_key(&materialcraft_core::BaseParameter::OutputSize)
        && options.only.as_ref().is_some_and(|roots| !roots.contains(&node.id))
    {
        let consumers = index.outgoing(node.id);
        if !consumers.is_empty() && consumers.iter().all(|edge| index.node(edge.to).is_some_and(|target| target.def == "pixel_processor" && !target.disabled)) {
            return (width, height);
        }
    }

    limit(size, options.max_size)
}

pub(crate) fn limit([width, height]: [u32; 2], maximum: Option<u32>) -> (u32, u32) {
    match maximum {
        Some(maximum) if width.max(height) > maximum => {
            let scale = f64::from(maximum.max(1)) / f64::from(width.max(height));
            (((f64::from(width) * scale).round() as u32).max(1), ((f64::from(height) * scale).round() as u32).max(1))
        }
        _ => (width, height),
    }
}
