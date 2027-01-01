//! Running a command, and reading what it changed.

use serde_json::Value;
use vectorcraft_doc::{Node, NodeId};

use crate::Session;

include!("support/shared/calls.rs");
