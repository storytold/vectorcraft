//! Integration tests: one test binary for the crate, one module per area.
// Unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod links;
mod native_canvas;
mod native_depth;
mod native_guides;
mod native_v3;
mod native_v4;
mod prop_format;
mod save_options;
mod streaming;
