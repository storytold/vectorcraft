//! Running a command, and reading what it changed.

use serde_json::Value;
use vectorcraft_doc::{Node, NodeId};
use vectorcraft_engine::Session;

include!("../../engine/src/tests/support/shared/calls.rs");
