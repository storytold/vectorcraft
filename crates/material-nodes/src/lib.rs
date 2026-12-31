//! The nodes of a material graph and the functions that drive their parameters, drawn on the CPU.
#![doc(test(attr(forbid(unsafe_code))))]
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod atomic;
pub mod catalog;
pub mod function;
pub mod image_storage;
pub mod ops;
pub mod output_precision;
pub mod pattern;
mod raster;

mod bitmap_color_space;
mod cook_context;
pub mod graph_interface;
mod image_input;
mod node_definition;
mod node_definition_builder;
mod output_value_type;
mod parameter;
mod parameter_definition;
mod parameter_descriptor;
mod port_definition;
mod port_kind;
mod random;
mod texture_sampler;
pub use texture_sampler::sample_uniform;

pub use bitmap_color_space::BitmapColorSpace;
pub use catalog::{catalog, find};
pub use cook_context::{CookContext, GraphVariables};
pub use image_input::{MAX_IMAGE_INPUTS, image_input_prefix};
pub use node_definition::NodeDefinition;
pub(crate) use node_definition_builder::node;
pub use output_value_type::{OutputValues, output_port_value_type, output_value_type};
pub use parameter::{accepts_scalar_function, clamp_params, numeric_limits, resolve_params};
pub use parameter_definition::ParameterDefinition;
pub use parameter_descriptor::ParameterDescriptor;
pub use port_definition::PortDefinition;
pub use port_kind::PortKind;
pub use texture_sampler::{resize_bound_image, resize_connected_image, resize_input_level};

/// The error of a node whose cancel flag was set.
pub const CANCELED: &str = "cook canceled";

pub type CookResult = Result<Vec<craft_texture::Image>, String>;
pub type Cook = fn(&CookContext<'_>) -> CookResult;

#[cfg(test)]
mod tests;
