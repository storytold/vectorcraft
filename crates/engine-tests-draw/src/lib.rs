//! The tests of vectorcraft-engine that use only its public API, for drawing: paths, shapes, the
//! drawing and selection tools, transforms, alignment, snapping, blends, repeats and perspective.
//!
//! A test that needs a private item, or a counter that only the engine's test build has, stays in
//! `crates/engine/src/tests`. `vectorcraft-engine-test-support` lists the other test crates and has
//! the helpers they share.
#![cfg(test)]

use std::sync::Arc;

use craft_geom::Affine;
use serde_json::Value;
use tests::{clip as tests_clip, persp_select as tests_persp_select};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, NodeId, NodeKind};
use vectorcraft_engine::*;
use vectorcraft_engine_test_support::{adding_fonts, colormgmt as tests_colormgmt, links as tests_links, tooling};

mod tests;
