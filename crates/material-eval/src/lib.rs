#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod cache;
mod cache_key;
mod cook_observer;
pub use cook_observer::CookObserver;
#[cfg(not(target_arch = "wasm32"))]
mod branch_schedule;
mod cook_reuse;
mod cooked;
mod device_value;
pub use device_value::DeviceValue;
mod expandable_plane;
mod external_image;
mod graph_digest;
mod graph_digests;
pub use graph_digest::write_graph_cook_content;
mod gpu_function_execution;
mod gpu_work;
mod graph_calls;
mod graph_execution;
mod gray_filter_graph;
pub use gpu_work::GpuWork;
mod graph_instance;
mod graph_output;
mod input_fingerprint;
mod node_execution;
mod node_output;
mod node_result;
mod node_size;
mod options;
mod weak_outputs;
use materialcraft_nodes::output_precision;
mod editor_preview;
mod preview_batch;
mod preview_cache;
pub use preview_cache::PreviewCache;
mod parameter;
mod parameter_function;
mod port;
mod ports;
mod prepared_graph;
mod preview_delta;
mod preview_plan;
pub use preview_plan::PreviewPlan;
mod preview_sampling;
mod readers;
pub use editor_preview::{NODE_FACE_SIDE, PreviewSource};
mod resolved_base_parameters;
mod resource_decoder;
mod switch_plan;
mod time;
mod value_execution;
mod value_input_label;

pub use cache::Cache;
pub use cooked::Cooked;
pub use expandable_plane::resident_floats;
pub use graph_calls::{cook, cook_with_slices};
pub use graph_execution::graph_output_size;
pub use graph_output::{output_usage, outputs};
pub use node_execution::error_image;
pub use node_output::NodeOutput;
pub use node_result::NodeResult;
pub use node_size::node_size;
pub use options::Options;
pub use port::Port;
pub use ports::{identifier, instance_graph, ports, ports_with_connections, primary_image_input};
pub use preview_sampling::PreviewSampling;
pub use resolved_base_parameters::ResolvedBaseParameters;
pub use resource_decoder::ResourceDecoder;
pub use time::now_ms;
pub use value_input_label::value_input_label;

#[cfg(test)]
mod tests;
