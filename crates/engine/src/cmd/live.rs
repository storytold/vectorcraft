//! Live Blends (Object → Blend), Envelope Distort (Object → Envelope Distort) and Gradient Mesh
//! (Object → Create Gradient Mesh, Mesh tool edits).
//!
//! The objects are live document nodes (`NodeKind::Blend`, `NodeKind::Envelope`,
//! `NodeKind::Mesh`); evaluation lives in `vectorcraft_doc::live` and the renderer. **Expand**
//! replaces a live object by its evaluated geometry (`vectorcraft_render::expand_live`).

use std::sync::Arc;

use craft_geom::{Affine, Anchor, PathData, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::live::{
    self, BlendDefaults, BlendEase, BlendEaseType, BlendOrientation, BlendSpacing, BlendSpec, EnvelopeKind, EnvelopeMap, EnvelopeOptions,
    GradientMesh, MeshAppearance, PreserveShape, Spine,
};
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Selection};

use super::edit::selected_roots;
use super::expand::gradient_sampler;
use super::pathops::Beside;
use super::{
    CommandSpec, EngineError, Result, Session, always, bad, check_numbers, cmd, color_param, f64_or, f64_req, finite_numbers, has_doc, has_multi,
    has_selection, named_ids, number_or, object_param, ok, str_param, switch_or, text_param,
};

mod blend;
mod commands;
mod common;
mod envelope;
mod mesh;
#[cfg(test)]
mod selected_tests;

pub(crate) use blend::{TOO_MANY_BLEND_OBJECTS, expand_blends, with_baked_blends};
pub use commands::specs;
pub(super) use common::{fix_ids, in_knockout_group};
pub(super) use envelope::{
    ENVELOPE_EFFECT_INCOMPLETE, ENVELOPE_STROKE_TOO_COMPLEX, carry_look, envelopes_under, expand_envelopes, reshaped_envelopes_under,
};
pub(crate) use mesh::{ExpandedMeshes, MeshCreate, MeshExpansion, check_mesh_document_budget, expand_mesh, overlap_unwrapped_pieces, set_mesh};
pub(super) use mesh::{is_top_object, listed_points, move_points, point_items as mesh_point_items, remove_points as remove_mesh_points};
