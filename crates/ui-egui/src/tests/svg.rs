//! SVGZ in the app: Place takes it, and a .svgz name (Export As SVG, Save As) writes it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use craft::host::{Host, Picked, ScriptedFiles};
use serde_json::json;
use vectorcraft_engine::Session;

use super::picks::poll;
use crate::{Services, VectorcraftApp};

include!("../tests/support/tests/svg.rs");
