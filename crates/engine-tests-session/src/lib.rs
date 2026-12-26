//! The tests of vectorcraft-engine that use only its public API, for the session: the commands in
//! general, selection, layers, history, preferences, libraries, variables, plug-ins and scripts.
//!
//! A test that needs a private item, or a counter that only the engine's test build has, stays in
//! `crates/engine/src/tests`. `vectorcraft-engine-test-support` lists the other test crates and has
//! the helpers they share.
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

mod tests;
