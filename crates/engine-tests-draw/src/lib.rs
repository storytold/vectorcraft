//! The tests of vectorcraft-engine that use only its public API, for drawing: paths, shapes, the
//! drawing and selection tools, transforms, alignment, snapping, blends, repeats and perspective.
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
use tests::{clip as tests_clip, persp_select as tests_persp_select};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_engine::*;
use vectorcraft_engine_test_support::{adding_fonts, colormgmt as tests_colormgmt, links as tests_links, tooling};

mod cmd;
mod tests;
