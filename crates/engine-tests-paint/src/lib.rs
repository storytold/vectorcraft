//! The tests of vectorcraft-engine that use only its public API, for painting: colors, swatches,
//! gradients, patterns, strokes, brushes, symbols, graphic styles, effects, envelopes and Expand.
//!
//! A test that needs a private item, or a counter that only the engine's test build has, stays in
//! `crates/engine/src/tests`. `vectorcraft-engine-test-support` lists the other test crates and has
//! the helpers they share.
#![cfg(test)]

use std::sync::Arc;

use craft_geom::Affine;
use serde_json::Value;
use tests::{adjust as tests_adjust, outlinestroke as tests_outlinestroke};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_engine::*;
use vectorcraft_engine_test_support::{
    colormgmt as tests_colormgmt, links as tests_links, menucmds as tests_menucmds, persp_select as tests_persp_select, runs_with_empty_params,
    tooling,
};

mod tests;
