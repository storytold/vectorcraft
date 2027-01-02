//! Integration tests: one test binary for the crate, one module per area.
// Unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../../testkit-core/src/own_process.rs"]
mod own_process;

mod abi;
mod call;
mod files;
mod import_parts;
mod safe_mode;
