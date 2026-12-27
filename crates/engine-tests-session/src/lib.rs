//! The tests of vectorcraft-engine that use only its public API, for the session: the commands in
//! general, selection, layers, history, preferences, libraries, variables, plug-ins and scripts.
//!
//! A test that needs a private item, or a counter that only the engine's test build has, stays in
//! `crates/engine/src`, beside the code it tests. `vectorcraft-engine-test-support` lists the other
//! test crates and has the helpers they share.
//!
//! The modules other than `tests` have the paths and names of the engine modules whose tests they
//! hold. Where the test modules take items through `super`, as they did in the engine, the module
//! above them imports those from the engine. A helper that the tests here and the tests left in the
//! engine both use is in `crates/engine/src/tests/support`, under the same path, and both sides
//! include it.
#![cfg(test)]

use std::sync::Arc;

use craft_geom::Affine;
use serde_json::Value;
use tests::{large_edits as tests_large_edits, menucmds as tests_menucmds};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, NodeId, NodeKind, canvas::coord_limit};
use vectorcraft_engine::*;
use vectorcraft_engine_test_support::{
    colormgmt as tests_colormgmt, links as tests_links, linkspanel as tests_linkspanel, persp_select as tests_persp_select, runs_with_empty_params,
    tooling,
};

mod cmd;
mod file_access;
mod guard;
mod journal;
mod schemas;
mod session;
mod steps;
mod tests;
