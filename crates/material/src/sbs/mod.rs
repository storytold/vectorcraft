//! Reads an SBS document into a package of graphs and pictures.

mod base_parameters;
mod connection;
mod constant;
mod embedded;
mod embedded_error;
mod filter_map;
mod function_graph;
mod function_instance;
mod graph_attributes;
mod image_input;
mod input_bridge;
mod instance_interface;
mod linked_resources;
mod node_parameter;
mod output_bridge;
mod parameter_array;
mod parameter_widget;
mod pattern_graph;
mod placeholder;
mod port_metadata;
mod preview_binding;
mod read;
mod read_node;
mod resource_replacement;
mod sbs_read;
mod sbs_reader;
mod sbs_value;
mod type_code;
mod warnings;
mod xml;

pub(crate) use constant::SBS_EXT;
pub(crate) use read::read_sbs;
pub(crate) use sbs_read::SbsRead;

#[cfg(test)]
mod tests;
