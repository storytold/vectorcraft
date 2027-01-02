//! Integration tests: one test binary for the crate, one module per area.
// Unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod envelope_region;
#[path = "../../../testkit-core/src/own_process.rs"]
mod own_process;

mod depth_limit_compound_shape;
mod envelope_ink;
mod envelope_region_geometric;
mod envelope_region_overlap;
mod trim_inner_lobes;
