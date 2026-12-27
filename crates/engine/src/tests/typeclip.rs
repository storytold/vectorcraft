//! Type that clips a group or layer keeps its clipping region and paint when outlined.

use std::sync::Arc;

use craft_geom::{Affine, Rect};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, Node, NodeKind, TextObject};
use vectorcraft_render::{Rendered, Renderer};

use crate::*;

include!("support/typeclip.rs");
