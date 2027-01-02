//! VectorCraft test helpers for tests that use the engine.
//!
//! - [`fixtures`]: sessions and documents in known states (empty, single/multi selection, a "rich"
//!   document touching most node kinds), with the documents and the `DocBuilder` of
//!   `vectorcraft-testkit-core`.
//! - [`strategies`]: proptest strategies for geometry and for engine command sequences ([`strategies::Op`]), and
//!   junk-parameter generators for fuzzing the command registry.
//! - [`invariants`]: structural checks for documents and sessions, and round-trip checks
//!   (`.vectorcraft`, SVG, `document.inspect`).
//! - [`path_roots`]: a sweep of the commands that take a path, which must keep to the automation roots.
//! - [`examples`]: parameters for a command, made from its params text.
//!
//! Everything in `vectorcraft-testkit-core`, which holds the helpers that do not need the engine, is
//! also here under the same path. A new helper that does not need `vectorcraft-engine` goes there.
//!
//! This crate may only be used as a dev-dependency (enforced by `cargo xtask layers`).
// Test support only (a dev-dependency of every crate that uses it): a failed setup or assertion
// must panic, like `assert!`, so the shipped-code ban on panicking (AGENTS.md › Robustness) doesn't
// apply here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod examples;
pub mod fixtures;
pub mod invariants;
pub mod path_roots;
pub mod strategies;

pub use vectorcraft_engine::Session;
// The modules above replace those of the same name.
pub use vectorcraft_testkit_core::*;
