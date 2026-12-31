//! Editing and preview extensions for MaterialCraft. The shared library supplies the document
//! values, annotation types, port metadata and parameters. The editable graph owns nodes with
//! explicit image slots, and its package includes publication and resource attributes.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod component_usage;
mod dependency_site;
mod graph;
mod graph_index;
mod graph_port_metadata;
mod material_channel;
mod missing_node;
mod node;
mod package;
mod resource;

pub use craft_material_document::{
    Attributes, BaseParameter, BaseParameters, CanvasAnnotations, Comment, Connection, CoreError, Curve, CurvePoint, DEFAULT_PARENT_SIZE, DotPortal,
    EvaluationEnvironment, ExposedParameter, Frame, FunctionGraph, FunctionNode, GRAPH_TYPES, Gradient, GradientKey, GraphInputWidget, GraphInstance,
    GraphKind, GraphPort, GraphPortMetadata, GraphSizeOffset, MAX_SIZE_LOG2, MIN_SIZE_LOG2, MISSING_NODE, MetadataEntry, MetadataKind, NodeId, OutputFormat,
    PACKAGE_EXT, ParameterEditor, ParameterInheritance, ParentExtent, PatternGraph, PatternNode, PatternNodeKind, Pin, PngRasterInfo, Preset, ResourceBytes,
    Result, SizeMode, UsageBinding, Value, ValueType, linear_to_srgb, offset_dimensions, offset_dimensions_with_clipping, parse_color, png_raster_info,
    png_sample_format, srgb_to_linear, visibility,
};

pub use component_usage::ComponentUsage;
pub use dependency_site::{DependencyAliases, DependencySite};
pub use graph::{Graph, GraphData, GraphTemplate};
pub use graph_index::GraphIndex;
pub use material_channel::MaterialChannel;
pub use missing_node::missing_ports;
pub use node::Node;
pub use package::{Package, metadata_resource_path};
pub use resource::Resource;

/// Preserve an intentionally blank label in the document while naming its controls.
pub fn exposed_label(input: &ExposedParameter) -> &str {
    if input.label.is_empty() { &input.id } else { &input.label }
}

/// Imported zero-based dropdowns use enum indices in place of explicit integer codes.
pub fn has_choice_list(input: &ExposedParameter) -> bool {
    input.has_integer_list() || (matches!(input.default, Value::Enum(_)) && !input.options.is_empty())
}
