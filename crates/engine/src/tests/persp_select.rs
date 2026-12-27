//! Perspective Selection tool: scaling in perspective, Alt-drag copies, moving perpendicular to the
//! plane (5), Transform Again and arrow nudges in perspective.

use craft_geom::{Point, Rect};
use serde_json::json;
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};

use crate::*;

include!("support/shared/persp_select.rs");
include!("support/persp_select.rs");
