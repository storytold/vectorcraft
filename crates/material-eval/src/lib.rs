//! Cooks a graph of a material package on the CPU: every node's images and values, through nested graphs.
#![doc(test(attr(forbid(unsafe_code))))]
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod cache;
mod cache_key;
mod cook_reuse;
mod cooked;
mod expandable_plane;
mod external_image;
mod graph_calls;
mod graph_digest;
mod graph_digests;
mod graph_execution;
mod graph_instance;
mod graph_output;
mod input_fingerprint;
mod node_execution;
mod node_output;
mod node_result;
mod node_size;
mod options;
mod parameter;
mod parameter_function;
mod port;
mod ports;
mod prepared_graph;
mod readers;
mod resolved_base_parameters;
mod resource_decoder;
mod switch_plan;
mod value_execution;
mod weak_outputs;

pub use cache::Cache;
pub use cooked::Cooked;
pub use graph_calls::cook;
pub use graph_instance::{MAX_DEPTH, resolve as instanced_graph};
pub use graph_output::{output_usage, outputs};
pub use node_output::NodeOutput;
pub use node_result::NodeResult;
pub use options::Options;
pub use ports::identifier;
pub use resolved_base_parameters::ResolvedBaseParameters;
pub use resource_decoder::ResourceDecoder;

use materialcraft_nodes::output_precision;
use port::Port;

/// The error of a node that would draw more pixels than `Options::pixels` has left.
pub const TOO_MANY_PIXELS: &str = "the graph draws more pixels than the limit allows";
/// The error of an instance that is nested deeper than [`MAX_DEPTH`].
pub const TOO_DEEP: &str = "the graph uses other graphs at too many levels";

#[cfg(test)]
mod tests;
