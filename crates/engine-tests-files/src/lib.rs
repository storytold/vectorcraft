//! The tests of vectorcraft-engine that use only its public API, for files and type: opening,
//! saving, placing and exporting, links, color management, flattening, printing, and type.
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

use serde_json::Value;
use tests::{colormgmt as tests_colormgmt, links as tests_links, textimport as tests_textimport};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, NodeId, NodeKind, canvas::coord_limit};
use vectorcraft_engine::*;
use vectorcraft_engine_test_support::{
    adding_fonts, expand as tests_expand, menucmds as tests_menucmds, persp_select as tests_persp_select, tooling,
};

mod cmd;
mod font_audit;
mod font_export;
mod font_feature_io;
mod font_specimen;
mod tests;
