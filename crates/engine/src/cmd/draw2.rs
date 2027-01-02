//! Commands backing the drawing tools (pencil, curvature, anchor tools, scissors, knife, eraser,
//! blob brush, smooth, path eraser, join).

use std::collections::BTreeSet;
use std::sync::Arc;

use craft_geom::hit::fill_contains;
use craft_geom::{Anchor, AnchorKind, BezPath, FillRule, PathData, Point, Rect, SubPath, Vec2};
use craft_pathops as po;
use craft_pathops::{BoolOp, Cap, Join, SimplifyOptions};
use kurbo::{CubicBez, ParamCurve, ParamCurveNearest};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AngleProfile, Appearance, Document, Node, NodeId, NodeKind, PressureProfile, Selection};
use vectorcraft_tools::draw2::{eraser_area, eraser_tip};

use super::create::{add_look, insert_look};
use super::newart::NewArt;
use super::pathops::{Beside, remove_each};
use super::{
    CommandSpec, Result, Session, bad, check_numbers, cmd, f64_or, has_anchors, has_doc, has_selection, index, number_or, object_param, ok,
    str_param, switch_or,
};
use crate::EngineError;

mod anchors;
mod commands;
mod common;
mod cut;
mod freehand;
mod quickpen;
mod smooth;
mod tip;

pub(super) use anchors::{listed_segments, remove_anchors_following};
pub use commands::specs;
pub(super) use common::{
    center_strokes, clipping_targets, ids_json, keeps_pieces_in_one_path, pieces_in_place, replace_cut_pieces, replace_with_pieces, usize_opt,
    with_anchor_path,
};
pub(super) use cut::{components, erase_outline, erase_outline_within, filled_areas, running_like, same_segments};
pub(super) use freehand::freehand_brushed;
