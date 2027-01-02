//! Live blends, envelope distortions and gradient meshes: their data and pure evaluation.
//!
//! These are *live* objects. The document stores the source objects plus parameters; the
//! renderer and the exporters evaluate them on demand ([`expand_live`], [`expand_deep`]).
//! Everything here is pure geometry so the SVG/PDF exporters (which only depend on this crate)
//! can export the expanded form.
//!
//! - **Blend**: key objects are matched anchor-by-anchor (subpaths resampled to equal anchor
//!   counts), paints/strokes/opacity interpolated; optional spine (keys spread along it by arc
//!   length, optionally rotated to its tangent).
//! - **Envelope**: all descendant geometry of the content is pushed through a point map from the
//!   content's bounding box to a warp style, a Catmull-Rom point mesh or a top object (Coons
//!   patch built from the top path's outline split at its corners).
//! - **Gradient mesh**: a grid of points with colours and tangent handles; each patch is a Coons
//!   patch coloured by bilinear interpolation of its four corners.

use std::f64::consts::PI;
use std::sync::Arc;

use craft_geom::{Affine, Anchor, BezPath, CubicBez, ParamCurve, PathData, Point, Rect, Shape, SubPath, Vec2};
use serde::{Deserialize, Serialize};
use vectorcraft_color::{Color, Paint};

use crate::appearance::{Appearance, AppearanceItem, FillLayer};
use crate::node::{ImageObject, Node, NodeId, NodeKind};

/// Whether each node in a chain from the outermost ancestor down can be shown while hidden.
pub fn hidden_member_states<'a>(chain: impl IntoIterator<Item = &'a Node>) -> impl Iterator<Item = bool> {
    chain.into_iter().scan(false, |in_blend, n| {
        let inherited = *in_blend;
        *in_blend = shows_hidden_members(n, inherited);
        Some(inherited)
    })
}

/// Whether the steps of a blend can show object `id` of `doc` while it is hidden ([`shows_hidden_members`]).
/// `false` for an object that is not in the layers of `doc`.
pub fn is_in_blend(doc: &crate::Document, id: NodeId) -> bool {
    hidden_member_states(doc.ancestry(id).into_iter().flatten().filter_map(|id| doc.node(id))).last().unwrap_or(false)
}

fn yes() -> bool {
    true
}
fn one() -> f32 {
    1.0
}
fn fifty() -> f64 {
    50.0
}

// =====================================================================================
// Blends (evaluation in `crate::blend`)
// =====================================================================================

pub use crate::blend::{
    Spine, blend_expand, blend_layout_line, blend_spine, blend_step_count, lerp_appearance, lerp_color, lerp_node, lerp_paint, lerp_path, pin_spine,
    steps_knockout_shows,
};

mod blend_spec;
mod envelope;
pub(crate) use envelope::{
    envelope_bounds_with, envelope_content_geometry, envelope_drawn_bounds, envelope_part_box, geometric_with_drawn_envelopes,
    holds_enveloped_instances,
};
mod copies;
pub use copies::copy_room_limited;
pub(crate) use copies::take_copy;
pub use copies::{
    CopiesMade, CopyRoom, EffectCopies, copies_left_out, drawn_anchors, dropping_unused_copies, effect_copies_fit, gradient_lines, own_anchors,
    paint_lines, path_gradient_boxes, replaces_instance, type_size, unpainted_lines, with_copy_room, with_copy_room_of, without_copies,
    without_copy_room,
};
mod expand;
mod mesh;
mod outline;
mod warp;

pub use blend_spec::{
    BlendDefaults, BlendEase, BlendEaseType, BlendFold, BlendMatch, BlendOrientation, BlendPairMatches, BlendSpacing, BlendSpec, BlendSpineMode,
    BlendSplit, SpineNumbering,
};
#[cfg(test)]
use blend_spec::{blend_color_shift, blend_ramp};
pub(crate) use envelope::type_ink_inputs;
pub use envelope::{
    CornerAxes, EnvelopeKind, EnvelopeMap, EnvelopeOptions, EnvelopeSource, H_DOWN, H_LEFT, H_RIGHT, H_UP, PreserveShape, TypeInk, envelope_bounds,
    envelope_content_bounds, envelope_content_boxes, envelope_content_boxes_with, envelope_expand, envelope_frame, envelope_grid, envelope_mapper,
    envelope_margin_lengths, envelope_of, envelope_overlay, envelope_source, envelope_stroke_margin, keep_envelope_source, set_type_ink,
    smooth_handles, stroke_margin, valid_envelope_grid_size, warp_grid,
};
pub use expand::affine_in_front;
pub use expand::blend_as_group;
pub use expand::max_generated;
#[cfg(feature = "generated-limit")]
pub use expand::with_max_generated;
pub use expand::{
    DepthOutliner, Hooks, MAX_GENERATED, MAX_HOOK_DEPTH, Outliner, PatternTiles, TileArt, affine_near, charge_generated, charging_unreserved,
    counting_left_out, counts_work, draws_as_one_element, dress_pieces, expand_deep, expand_deep_hooks, expand_deep_mounted_hooks, expand_live,
    expand_live_hooks, expand_live_with, expanded_clip_group, expanded_group, expanded_group_bounded, expanded_group_charged, expanded_group_hooks,
    expanded_group_with_children, expanded_repeat_group_charged, expanded_repeat_group_drawing, fits_copied_path, forget_generation_refusals,
    generation_left, generation_refusals, group_knockout, has_work_room, is_drawn_live, is_live, is_warp_cell, mesh_piece_nodes, mesh_quad_nodes,
    mesh_warp_cost, mesh_warp_image, move_warp_piece, note_generation_refusal, reserve_copy_work, reserve_placement_work, restore_generation,
    subtree_has_live, undoing_failed_work, warp_piece_corners, with_generation_budget, with_inner_generation_budget, with_inner_placement_work,
    with_placement_size, with_placement_work, with_placement_work_limiting_copies, within_placement_room, without_second_charge, work_left,
};
pub use expand::{
    MAX_CORNER_REACH, PlacementCharges, RepeaterCharges, RepeatersInMask, cut_outline, grown_cell, grown_cell_overlap, shows_hidden_members,
    with_distorted_repeater_work,
};
pub(crate) use expand::{
    TileWork, blend_as_group_to_compare, budget_running, expanded_for_measuring, expanded_with_placed_frames, max_char_reach, max_outset,
    max_outset_enveloped, max_outset_turned, placement_counts_anchors, placement_left, placement_size, warp_image_pieces,
};
pub(crate) use expand::{blend_step_room, budget_refused, cuts_off_members, max_outset_reshaped, painted_past_clip};
pub use expand::{charge_generated_only, fits_generation, fits_placement_work, placement_unspent, set_placement_left};
#[cfg(test)]
use mesh::grid_eval;
pub use mesh::{
    Coons, GradientMesh, MeshAppearance, MeshPiece, MeshPoint, MeshQuad, default_fidelity, grid_points, nodes_bounds, nodes_bounds_alike,
    nodes_bounds_with, top_object_orientation, top_object_subpath,
};
pub use outline::{
    MIN_OUTLINE_ANCHORS, envelope_outline, outline_anchor, outline_anchor_pairs, outline_handles, remove_outline_anchors, reshape_outline,
    set_outline_handle,
};
pub use warp::{
    MAX_PIECES as MAX_WARP_PIECES, WARP_NET, WarpNet, WarpStyle, fit_piece, map_handles_within, map_nonlinear, map_nonlinear_within,
    map_smooth_within, nonlinear_anchors, pieces, uses_net, warp_point, warp_version,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The steps of a blend can show its keys, and the members of a group that is a key. They do not show what
    /// is hidden in an envelope that is a key. A blend with one key makes no steps.
    #[test]
    fn an_object_is_in_a_blend_below_its_keys_and_their_groups() {
        let square = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let warped = |id, n: Node| {
            let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
            let kind = NodeKind::Envelope {
                content: vec![Arc::new(n)],
                kind: Box::new(warp),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 0.0,
                editing: false,
            };
            Node::new(NodeId(id), kind)
        };
        let document = |keys: Vec<Node>| {
            let children = keys.into_iter().map(Arc::new).collect();
            let blend = Node::new(NodeId(50), NodeKind::Blend { children, spec: Box::default() });
            let mut doc = crate::Document::new(100.0, 100.0);
            doc.raise_next_id(1_000);
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, blend).unwrap();
            doc
        };
        let key = || Node::group(NodeId(51), vec![Arc::new(square(52))]);

        let steps = document(vec![key(), warped(53, square(54))]);
        assert_eq!([50, 51, 52, 53, 54, 99].map(|id| is_in_blend(&steps, NodeId(id))), [false, true, true, true, false, false]);
        let alone = document(vec![key()]);
        assert_eq!([50, 51, 52].map(|id| is_in_blend(&alone, NodeId(id))), [false; 3]);
    }

    /// A bad Ramp or Shift in a file clamps (non-finite values take the default) instead of
    /// failing the whole document.
    #[test]
    fn blend_easing_numbers_clamp_when_read() {
        use serde::de::value::{Error, F64Deserializer};
        let spec: BlendSpec = serde_json::from_str(r#"{"ease":{"kind":"out","ramp":7.5},"colorShift":-900}"#).unwrap();
        assert_eq!((spec.ease.ramp, spec.color_shift), (1.0, -100.0));
        let spec: BlendSpec = serde_json::from_str(r#"{"ease":{"ramp":-3},"colorShift":250}"#).unwrap();
        assert_eq!((spec.ease.ramp, spec.color_shift), (0.0, 100.0));
        let spec: BlendSpec = serde_json::from_str(r#"{"ease":{"ramp":null},"colorShift":"NaN"}"#).unwrap();
        assert_eq!((spec.ease.ramp, spec.color_shift), (0.0, 0.0));
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(blend_ramp(F64Deserializer::<Error>::new(bad)).unwrap(), 0.0);
            assert_eq!(blend_color_shift(F64Deserializer::<Error>::new(bad)).unwrap(), 0.0);
        }
    }

    /// The smooth map takes each handle along the map's derivative, also far from the origin,
    /// where a fixed sampling step would round away (#7069): the identity map keeps a curve's
    /// handles there.
    #[test]
    fn map_smooth_within_keeps_handles_far_from_the_origin() {
        for at in [0.0, 1e13] {
            let o = Point::new(at, at);
            let curve = PathData::single(craft_geom::SubPath::new(
                vec![
                    craft_geom::Anchor::with_handles(o, o, o + craft_geom::Vec2::new(0.2, 0.0)),
                    craft_geom::Anchor::with_handles(
                        o + craft_geom::Vec2::new(1.0, 0.5),
                        o + craft_geom::Vec2::new(0.8, 0.5),
                        o + craft_geom::Vec2::new(1.0, 0.5),
                    ),
                ],
                false,
            ));
            let out = map_smooth_within(&curve, 10.0, usize::MAX, |p| p);
            let (a, b) = (&curve.subpaths[0].anchors, &out.subpaths[0].anchors);
            assert!(a[0].h_out.distance(b[0].h_out) < 0.01 && a[1].h_in.distance(b[1].h_in) < 0.01, "at {at}: {:?} {:?}", b[0].h_out, b[1].h_in);
        }
    }

    /// #3578: a non-linear map within an anchor budget splits its segments into longer pieces,
    /// down to one a segment, and matches the plain map where the budget leaves room.
    #[test]
    fn map_nonlinear_within_keeps_to_its_anchor_budget() {
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let f = |p: Point| Point::new(p.x + (p.y / 10.0).sin(), p.y);
        let full = map_nonlinear(&square, 1.0, f);
        assert_eq!(full.anchor_count(), 4 * 64);
        assert_eq!(map_nonlinear_within(&square, 1.0, 4 * 64, f), full);
        // Every side takes the same pieces: of 400 / (max - 4) pt, so 12 a side for 50 anchors.
        for (max, want) in [(0, 4), (4, 4), (5, 4), (50, 4 * 12), (255, 4 * 63)] {
            assert_eq!(map_nonlinear_within(&square, 1.0, max, f).anchor_count(), want, "{max}");
        }
        // Lengths that are not numbers stay one piece; with no room every segment is one piece.
        assert_eq!(fit_piece(&[f64::NAN, 10.0], 1.0, 64, 5), 2.0);
        assert_eq!(fit_piece(&[f64::INFINITY, 10.0], 1.0, 64, 0), f64::INFINITY);
        assert_eq!(pieces(f64::INFINITY, f64::INFINITY, 64), 1);
        assert_eq!(pieces(10.0, 1.0, 0), 1);
    }

    /// #1578: Arc bends in the box's real proportions. In half-width units (y scaled by the
    /// aspect), the top and bottom edges are concentric circles about the bend's centre, at their
    /// real distance from the centre line; an inner edge that would pass the centre stops there.
    #[test]
    fn arc_warp_is_round_in_real_proportions() {
        for (aspect, b) in [(0.25, 0.1), (0.25, 0.5), (0.25, 1.0), (1.0, 0.5), (2.0, 0.3)] {
            let r0 = 2.0 / (b * PI);
            for (y, r) in [(-1.0, r0 + aspect), (1.0, (r0 - aspect).max(0.0))] {
                for i in 0..=10 {
                    let x = -1.0 + 0.2 * f64::from(i);
                    let (nx, ny) = warp_point(WarpStyle::Arc, b, 0.0, 0.0, aspect, x, y);
                    let d = nx.hypot(ny * aspect - r0);
                    assert!((d - r).abs() < 1e-9, "aspect {aspect}, bend {b}, y {y}, x {x}: {d} vs {r}");
                }
            }
        }
        // At 100 % on a square the inner edge meets at the centre instead of folding over.
        let (nx, _) = warp_point(WarpStyle::Arc, 1.0, 0.0, 0.0, 1.0, 0.8, 1.0);
        assert!(nx.abs() < 1e-12);
        // A square bent less than that is what it always was.
        let (nx, ny) = warp_point(WarpStyle::Arc, 0.5, 0.0, 0.0, 1.0, 0.5, 0.25);
        let (r0, a) = (4.0 / PI, 0.5 / (4.0 / PI));
        assert!((nx - (r0 - 0.25) * a.sin()).abs() < 1e-12 && (ny - (r0 - (r0 - 0.25) * a.cos())).abs() < 1e-12);
    }

    /// Each warp style's Bézier net, at points worked out by a separate implementation of the same
    /// nets: (style, bend %, horizontal and vertical distortion %, vertical, box w × h, (u, v)) →
    /// the point in the box (origin at its top left, y down).
    #[test]
    fn warp_nets_bend_each_style_as_its_own_patch() {
        #[rustfmt::skip]
        let samples = [
            ("arc", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, -31.1605665, 30.1243045),
            ("arc", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 170.241998, 58.8743443),
            ("arc", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 50.6087118, 47.6275948),
            ("arcLower", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 18.8784581, 35.5028749),
            ("arcLower", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 164.486168, 119.348666),
            ("arcLower", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 38.1073767, 36.0911629),
            ("arcUpper", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 17.3830689, 17.1599587),
            ("arcUpper", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 160.498463, 86.7390371),
            ("arcUpper", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 46.1081993, 36.0252855),
            ("arch", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 16.261527, 11.6570838),
            ("arch", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 164.984631, 57.3903712),
            ("arch", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 49.2508226, 36.2064484),
            ("bulge", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 16.261527, 22.6628335),
            ("bulge", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 164.984631, 116.087703),
            ("bulge", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 42.965576, 36.2064484),
            ("shellLower", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 10.6489723, 25.9914004),
            ("shellLower", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 208.565464, 99.4817585),
            ("shellLower", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 41.043987, 36.1302767),
            ("shellUpper", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, -21.8346746, 41.6042708),
            ("shellUpper", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 160.791499, 90.3680631),
            ("shellUpper", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 42.9282896, 36.1475509),
            ("flag", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 20.0, 55.92),
            ("flag", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 160.0, 55.44),
            ("flag", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 58.098, 35.91),
            ("wave", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 20.0, 40.8864),
            ("wave", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 160.0, 83.7792),
            ("wave", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 42.33, 35.91),
            ("fish", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 20.0, 19.632),
            ("fish", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 160.0, 62.352),
            ("fish", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 44.994, 35.91),
            ("rise", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 20.0, 146.64),
            ("rise", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 160.0, 102.48),
            ("rise", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 118.686, 35.91),
            ("fisheye", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 9.1136, 27.2784),
            ("fisheye", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 166.2208, 94.1472),
            ("fisheye", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 47.514, 35.7048),
            ("inflate", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, -0.16, 27.84),
            ("inflate", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 166.48, 97.68),
            ("inflate", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 45.75, 36.54),
            ("squeeze", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 40.16, 27.84),
            ("squeeze", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 153.52, 97.68),
            ("squeeze", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 45.75, 36.0),
            ("twist", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.1, 0.3, 32.2472, 27.9588),
            ("twist", 60.0, 0.0, 0.0, false, 200.0, 100.0, 0.8, 0.9, 149.1136, 89.2224),
            ("twist", -40.0, 30.0, -50.0, true, 150.0, 60.0, 0.25, 0.6, 45.56325, 33.8769),
        ];
        for (style, bend, dh, dv, vertical, w, h, u, v, x, y) in samples {
            let Some(st) = WarpStyle::from_id(style) else { panic!("{style}") };
            let p = WarpNet::new(st, bend / 100.0, dh / 100.0, dv / 100.0, w, h, vertical).at(u, v);
            assert!(p.distance(Point::new(x, y)) < 1e-6, "{style} {bend} {dh} {dv} {vertical} ({u}, {v}): {p:?} vs ({x}, {y})");
        }
    }

    /// Arc's edges are concentric circles: at 100 % on a 200 × 100 box the bottom edge is the half
    /// circle through the bottom corners about the bottom's middle, and the top edge the one 100
    /// further out. One cubic for a half circle strays up to 1.84 % of the radius from the circle.
    #[test]
    fn warp_net_arc_edges_are_concentric_circles() {
        let net = WarpNet::new(WarpStyle::Arc, 1.0, 0.0, 0.0, 200.0, 100.0, false);
        let center = Point::new(100.0, 100.0);
        for i in 0..=20 {
            let u = f64::from(i) / 20.0;
            for (v, r) in [(0.0, 200.0), (1.0, 100.0)] {
                let d = net.at(u, v).distance(center);
                assert!((d - r).abs() < 0.0184 * r, "u {u}, v {v}: {d} from the center, not {r}");
                // Its ends and middle lie on the circle.
                if i % 10 == 0 {
                    assert!((d - r).abs() < 1e-9, "u {u}, v {v}: {d} from the center, not {r}");
                }
            }
        }
        // Bend 0 leaves the box as it is.
        for st in [WarpStyle::Arc, WarpStyle::ShellLower, WarpStyle::Bulge, WarpStyle::Twist] {
            let flat = WarpNet::new(st, 0.0, 0.0, 0.0, 200.0, 100.0, false);
            assert!(flat.at(0.3, 0.7).distance(Point::new(60.0, 70.0)) < 1e-9, "{st:?}");
        }
    }

    /// The horizontal distortion scales each column of the net about its middle (narrowing the left
    /// side for a positive value), then the vertical one each row (narrowing the top).
    #[test]
    fn warp_net_distortion_scales_the_columns_then_the_rows() {
        let corners = |dh: f64, dv: f64| {
            let net = WarpNet::new(WarpStyle::Arc, 0.0, dh, dv, 200.0, 100.0, false);
            [net.at(0.0, 0.0), net.at(1.0, 0.0), net.at(0.0, 1.0), net.at(1.0, 1.0)]
        };
        let near = |got: [Point; 4], want: [(f64, f64); 4]| got.iter().zip(want).all(|(p, (x, y))| p.distance(Point::new(x, y)) < 1e-9);
        assert!(near(corners(0.5, 0.0), [(0.0, 25.0), (200.0, -25.0), (0.0, 75.0), (200.0, 125.0)]), "{:?}", corners(0.5, 0.0));
        assert!(near(corners(0.0, 0.5), [(50.0, 0.0), (150.0, 0.0), (-50.0, 100.0), (250.0, 100.0)]), "{:?}", corners(0.0, 0.5));
        // Both coordinates scale: after the columns the top row runs from (0, 15) to (200, -15), and
        // it then scales by 1.4 about its middle, (100, 0).
        assert!(near(corners(0.3, -0.4), [(-40.0, 21.0), (240.0, -21.0), (40.0, 91.0), (160.0, 109.0)]), "{:?}", corners(0.3, -0.4));
    }

    /// Numbers no warp can take still give a finite net: a bend or distortion that isn't a number
    /// counts as 0, and out of range as its limit; a size that isn't a number as 0.
    #[test]
    fn warp_net_takes_any_numbers() {
        for st in [WarpStyle::Arc, WarpStyle::ShellUpper, WarpStyle::Wave, WarpStyle::Inflate, WarpStyle::Twist] {
            for (b, dh, w, h) in
                [(f64::NAN, 0.2, 10.0, 10.0), (5.0, f64::INFINITY, 10.0, 0.0), (-1e300, -3.0, f64::NAN, 1e-300), (1e-300, 0.0, 0.0, 0.0)]
            {
                for vertical in [false, true] {
                    let p = WarpNet::new(st, b, dh, dh, w, h, vertical).at(0.3, 0.6);
                    assert!(p.x.is_finite() && p.y.is_finite(), "{st:?} {b} {dh} {w} {h}: {p:?}");
                }
            }
        }
        let clamped = WarpNet::new(WarpStyle::Flag, 7.0, 0.0, 0.0, 200.0, 100.0, false);
        assert_eq!(clamped, WarpNet::new(WarpStyle::Flag, 1.0, 0.0, 0.0, 200.0, 100.0, false));
    }

    /// A box near the largest finite size still warps: Flag on a 1e308 × 100 box moves points only
    /// up and down, as on a 1 × 1e-306 one scaled up, and on a 1e308 × 1e-300 box keeps the box's
    /// height. Fisheye at 100 % on a 1.7e308 square, whose net goes past the largest finite number,
    /// gives finite points inside the box and past it, and the unit square's points scaled up where
    /// those are finite. Fisheye moves y by the height alone, so on boxes of the largest finite
    /// width and a height of 1e-300 or 100 every y is the unit square's times the height, also
    /// where x goes past the largest finite number.
    #[test]
    fn warp_net_bends_a_huge_box_without_overflowing() {
        let w = 1e308;
        let flag = WarpNet::new(WarpStyle::Flag, 0.5, 0.0, 0.0, w, 100.0, false);
        let small = WarpNet::new(WarpStyle::Flag, 0.5, 0.0, 0.0, 1.0, 100.0 / w, false);
        for (u, v) in [(0.0, 0.0), (0.3, 0.6), (0.9, 1.0), (1.0, 0.5)] {
            let (p, q) = (flag.at(u, v), small.at(u, v));
            assert!(p.is_finite(), "({u}, {v}): {p:?}");
            assert!((p.x - u * w).abs() <= 1e-12 * w, "({u}, {v}): {p:?}");
            assert!((p.y - q.y * w).abs() <= 1e-9 * p.y.abs().max(1.0), "({u}, {v}): {p:?} against {q:?}");
        }
        let thin = WarpNet::new(WarpStyle::Flag, 0.5, 0.0, 0.0, w, 1e-300, false);
        assert_eq!(thin.at(0.0, 1.0), Point::new(0.0, 1e-300));
        let fisheye = WarpNet::new(WarpStyle::Fisheye, 1.0, 0.0, 0.0, 1.7e308, 1.7e308, false);
        for (u, v) in [(0.1, 0.1), (0.8, 0.3), (1.5, 0.5), (3.0, 3.0)] {
            let p = fisheye.at(u, v);
            assert!(p.is_finite(), "({u}, {v}): {p:?}");
        }
        let unit = WarpNet::new(WarpStyle::Fisheye, 1.0, 0.0, 0.0, 1.0, 1.0, false);
        let near = |a: f64, b: f64| (a - b).abs() <= 1e-12 * b.abs().max(f64::MIN_POSITIVE);
        let (p, q) = (fisheye.at(0.1, 0.1), unit.at(0.1, 0.1));
        assert!(near(p.x, q.x * 1.7e308) && near(p.y, q.y * 1.7e308), "{p:?} against {q:?}");
        // The bottom of a box with a subnormal height stays exactly at that height: the net is
        // built on the box halved, and the height's lowest bit but one is set.
        let low = f64::MIN_POSITIVE / 4.0 + f64::from_bits(2);
        let sub = WarpNet::new(WarpStyle::Fisheye, 1.0, 0.0, 0.0, f64::MAX, low, false).at(0.0, 1.0);
        assert_eq!(sub.y, low, "{sub:?}");
        for h in [1e-300, 100.0] {
            let tall = WarpNet::new(WarpStyle::Fisheye, 1.0, 0.0, 0.0, f64::MAX, h, false);
            for (u, v) in [(0.1, 0.1), (0.9, 0.4), (0.5, 0.8)] {
                let (p, q) = (tall.at(u, v), unit.at(u, v));
                assert!(p.is_finite() && near(p.y, q.y * h), "h {h}, ({u}, {v}): {p:?} against {q:?}");
            }
        }
    }

    /// Content with no width or no height takes the middle of a warp envelope's patch along that
    /// side: under Arc a vertical line stays vertical, under Bulge a horizontal line stays straight.
    #[test]
    fn warp_envelopes_bend_flat_content_as_the_middle_of_the_patch() {
        let warp = |style: &str| EnvelopeKind::Warp { style: style.into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
        let arc = warp("arc");
        let map = envelope_mapper(&arc, Rect::new(100.0, 0.0, 100.0, 100.0));
        for y in [0.0, 30.0, 100.0] {
            let p = map(Point::new(100.0, y));
            assert!((p.x - 100.0).abs() <= 1e-9, "{y}: {p:?}");
        }
        let bulge = warp("bulge");
        let map = envelope_mapper(&bulge, Rect::new(0.0, 50.0, 200.0, 50.0));
        for x in [0.0, 70.0, 200.0] {
            let p = map(Point::new(x, 50.0));
            assert!((p.y - 50.0).abs() <= 1e-9, "{x}: {p:?}");
        }
    }

    /// A warp envelope's map version: none in a file reads as 0 (the earlier map), 0 is written
    /// as none, so files keep their bytes, and the nets' version is written.
    #[test]
    fn warp_envelopes_write_their_map_version_only_when_it_has_one() {
        let old: EnvelopeKind = serde_json::from_str(r#"{"type":"warp","style":"arc","bend":20}"#).unwrap();
        assert!(matches!(old, EnvelopeKind::Warp { version: 0, .. }), "{old:?}");
        assert!(!serde_json::to_string(&old).unwrap().contains("version"));
        let new = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
        let text = serde_json::to_string(&new).unwrap();
        assert!(text.contains(r#""version":1"#), "{text}");
        assert_eq!(serde_json::from_str::<EnvelopeKind>(&text).unwrap(), new);
    }
    use craft_geom::shapes;

    fn rect_node(x: f64, y: f64, w: f64, h: f64, c: Color) -> Arc<Node> {
        Arc::new(Node::path(NodeId(1), shapes::rectangle(Rect::new(x, y, x + w, y + h)), Appearance::basic(Paint::solid(c), Paint::None, 0.0)))
    }

    #[test]
    fn lerp_path_equalises_anchor_counts() {
        let a = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let b = shapes::ellipse(Rect::new(0.0, 0.0, 10.0, 10.0));
        let t = lerp_path(&a, &shapes::polygon(Point::new(5.0, 5.0), 5.0, 7, 0.0), 0.5);
        assert_eq!(t.subpaths[0].anchors.len(), 7);
        let m = lerp_path(&a, &b, 0.0);
        assert_eq!(m.subpaths[0].anchors.len(), 4);
    }

    #[test]
    fn blend_steps_and_colours() {
        let keys = vec![rect_node(0.0, 0.0, 10.0, 10.0, Color::BLACK), rect_node(100.0, 0.0, 10.0, 10.0, Color::WHITE)];
        let out = blend_expand(&keys, &BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        assert_eq!(out.len(), 5);
        let mid = out[2].appearance.fill_paint().color().unwrap().to_rgb()[0];
        assert!((mid - 0.5).abs() < 1e-3);
    }

    #[test]
    fn coons_rect_is_identity() {
        let c = Coons::from_path(&shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0))).unwrap();
        let p = c.eval(0.25, 0.5);
        assert!((p.x - 25.0).abs() < 1e-6 && (p.y - 25.0).abs() < 1e-6, "{p:?}");
    }

    #[test]
    fn coons_places_are_where_the_patch_bends() {
        // A rectangle's sides have 65 evenly spaced points.
        let [u, v] = Coons::rect(Rect::new(0.0, 0.0, 100.0, 50.0)).places();
        assert_eq!((u.len(), v.len()), (65, 65));
        assert!(u.iter().enumerate().all(|(i, x)| (x - i as f64 / 64.0).abs() < 1e-12), "{u:?}");
        // A top object with a curved top: between two places next to each other the patch is
        // straight, in `u` and in `v`.
        let mut path = kurbo::BezPath::new();
        path.move_to((0.0, 0.0));
        path.curve_to((30.0, -20.0), (70.0, 10.0), (100.0, 0.0));
        path.line_to((100.0, 50.0));
        path.line_to((40.0, 50.0));
        path.line_to((0.0, 50.0));
        path.close_path();
        let c = Coons::from_top_object(&PathData::from_bezpath(&path), Some([0, 1, 2, 4])).unwrap();
        let [u, v] = c.places();
        assert!(u.len() > 1 && v.len() > 1, "{u:?} {v:?}");
        assert!(u.first() == Some(&0.0) && u.last() == Some(&1.0) && u.windows(2).all(|w| w[0] < w[1]), "{u:?}");
        assert!(v.first() == Some(&0.0) && v.last() == Some(&1.0) && v.windows(2).all(|w| w[0] < w[1]), "{v:?}");
        for w in u.windows(2) {
            for y in [0.0, 0.3, 1.0] {
                let mid = c.eval((w[0] + w[1]) / 2.0, y);
                let half = c.eval(w[0], y).midpoint(c.eval(w[1], y));
                assert!(mid.distance(half) < 1e-9, "{w:?} {y}: {mid:?} {half:?}");
            }
        }
    }

    #[test]
    fn maps_go_on_past_the_content_box() {
        // A stroke outline reaches past the box: a flat mesh and a rectangle stay the identity there.
        let r = Rect::new(0.0, 0.0, 100.0, 100.0);
        let p = grid_eval(2, 2, &grid_points(r, 2, 2), -0.05, 1.1);
        assert!((p.x + 5.0).abs() < 1e-6 && (p.y - 110.0).abs() < 1e-6, "{p:?}");
        let c = Coons::from_path(&shapes::rectangle(r)).unwrap().eval(1.05, -0.1);
        assert!((c.x - 105.0).abs() < 1e-6 && (c.y + 10.0).abs() < 1e-6, "{c:?}");
    }

    /// A 100 × 50 outline whose top side runs (0,0) → (30,0) → (100,0) as two straight segments.
    fn top_split_at_30() -> PathData {
        let a = |x: f64, y: f64| Anchor::corner(Point::new(x, y));
        PathData::single(SubPath::new(vec![a(0.0, 0.0), a(30.0, 0.0), a(100.0, 0.0), a(100.0, 50.0), a(0.0, 50.0)], true))
    }

    /// The length of `c`'s control polygon.
    fn polygon(c: CubicBez) -> f64 {
        c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3)
    }

    /// An anchor and its incoming and outgoing handles.
    type Knot = ((f64, f64), (f64, f64), (f64, f64));

    /// A closed path through `pts`.
    fn outline(pts: &[Knot]) -> PathData {
        let a = |&(p, i, o): &Knot| Anchor { p: p.into(), h_in: i.into(), h_out: o.into(), ..Anchor::corner(p.into()) };
        PathData::single(SubPath::new(pts.iter().map(a).collect(), true))
    }

    #[test]
    fn a_top_object_side_of_straight_segments_spreads_by_length() {
        // The top side runs (0,0) → (30,0) → (100,0): each straight piece takes its length's share.
        let kind = EnvelopeKind::TopObject { path: top_split_at_30(), corners: None, axes: None };
        let map = envelope_mapper(&kind, Rect::new(0.0, 0.0, 100.0, 50.0));
        for (q, want) in [((50.0, 0.0), (50.0, 0.0)), ((15.0, 0.0), (15.0, 0.0)), ((80.0, 0.0), (80.0, 0.0)), ((50.0, 25.0), (50.0, 25.0))] {
            let p = map(Point::new(q.0, q.1));
            assert!(p.distance(Point::new(want.0, want.1)) < 1e-6, "{q:?} → {p:?}, want {want:?}");
        }
    }

    #[test]
    fn a_top_object_shares_a_side_by_control_polygon_length() {
        // Two curves of unequal polygons make the top side; the anchor between them lands at the
        // first one's share, and inside each curve the content follows its parameter.
        let first = CubicBez::new((0.0, 0.0), (10.0, -20.0), (30.0, -20.0), (40.0, 0.0));
        let second = CubicBez::new((40.0, 0.0), (60.0, 10.0), (90.0, 10.0), (100.0, 0.0));
        let path = outline(&[
            ((0.0, 0.0), (0.0, 0.0), (10.0, -20.0)),
            ((40.0, 0.0), (30.0, -20.0), (60.0, 10.0)),
            ((100.0, 0.0), (90.0, 10.0), (100.0, 0.0)),
            ((100.0, 80.0), (100.0, 80.0), (100.0, 80.0)),
            ((0.0, 80.0), (0.0, 80.0), (0.0, 80.0)),
        ]);
        let c = Coons::from_top_object(&path, None).unwrap();
        let share = polygon(first) / (polygon(first) + polygon(second));
        assert!(c.eval(share, 0.0).distance(Point::new(40.0, 0.0)) < 1e-9, "{:?}", c.eval(share, 0.0));
        for f in [0.25, 0.5, 0.75] {
            let p = c.eval(share * f, 0.0);
            assert!(p.distance(first.eval(f)) < 1e-9, "first curve at {f}: {p:?}");
            let p = c.eval(share + (1.0 - share) * f, 0.0);
            assert!(p.distance(second.eval(f)) < 1e-9, "second curve at {f}: {p:?}");
        }
    }

    #[test]
    fn a_rounded_rectangle_top_object_stays_close_to_the_identity() {
        // The corners fall at the middle of each corner arc. Each half arc takes the share of its
        // control polygon, so the straight edges stay close to where the content was.
        let r = Rect::new(0.0, 0.0, 200.0, 100.0);
        let path = shapes::rounded_rectangle(r, 10.0);
        let c = Coons::from_top_object(&path, None).unwrap();
        let [tl, tr, br, bl] = c.corners();
        let k = 10.0 * (1.0 - std::f64::consts::FRAC_1_SQRT_2);
        for (p, want) in [(tl, (k, k)), (tr, (200.0 - k, k)), (br, (200.0 - k, 100.0 - k)), (bl, (k, 100.0 - k))] {
            assert!(p.distance(Point::from(want)) < 0.01, "corner {p:?}, want {want:?}");
        }
        for (u, v) in [(0.25, 0.0), (0.5, 0.0), (0.8, 1.0), (0.0, 0.5), (0.5, 0.5), (1.0, 0.3)] {
            let p = c.eval(u, v);
            assert!(p.distance(Point::new(200.0 * u, 100.0 * v)) < 3.0, "({u}, {v}) → {p:?}");
        }
        // The top edge starts after the first half arc's share.
        let sp = &path.subpaths[0];
        let edge = Point::new(10.0, 0.0);
        let arc = (0..sp.segment_count())
            .filter(|i| !sp.segment_is_line(*i))
            .map(|i| sp.segment(i))
            .find(|s| s.p0.distance(edge) < 1e-9 || s.p3.distance(edge) < 1e-9)
            .unwrap();
        let half = polygon(if arc.p3.distance(edge) < 1e-9 { arc.subsegment(0.5..1.0) } else { arc.subsegment(0.0..0.5) });
        let p = c.eval(half / (2.0 * half + 180.0), 0.0);
        assert!(p.distance(Point::new(10.0, 0.0)) < 1e-6, "{p:?}");
    }

    #[test]
    fn a_top_object_corner_inside_a_bulging_curve_is_the_nearest_outline_point() {
        // The top left anchor's handle bulges out past the corner, so the anchor turns inward
        // there and the corner falls inside the curve.
        // The outline's bounding box starts at (-7.957, -22.222); the top curve's point nearest
        // that corner, found by sampling the curve 2,000,000 times, is (-5.072093, -18.127254).
        let path = outline(&[
            ((0.0, 0.0), (0.0, 0.0), (-50.0, -50.0)),
            ((200.0, 0.0), (150.0, 0.0), (200.0, 0.0)),
            ((200.0, 100.0), (200.0, 100.0), (200.0, 100.0)),
            ((0.0, 100.0), (0.0, 100.0), (0.0, 100.0)),
        ]);
        let want = Point::new(-5.072093, -18.127254);
        let tl = Coons::from_top_object(&path, None).unwrap().corners()[0];
        assert!(tl.distance(want) < 1e-5, "{tl:?}, want {want:?}");
        assert!(tl.distance(Point::ZERO) > 1.0, "{tl:?}");
    }

    #[test]
    fn a_top_object_corner_takes_an_anchor_only_near_its_box_corner() {
        // A chamfered top left corner of a 200 × 100 outline. With both chamfer anchors within
        // 47.5% of the box from its corner, the nearer anchor is the corner.
        let chamfer = |a: (f64, f64), b: (f64, f64)| {
            let c = |p: (f64, f64)| (p, p, p);
            outline(&[c(a), c(b), c((200.0, 0.0)), c((200.0, 100.0)), c((0.0, 100.0))])
        };
        let tl = Coons::from_top_object(&chamfer((0.0, 46.0), (94.0, 0.0)), None).unwrap().corners()[0];
        assert!(tl.distance(Point::new(0.0, 46.0)) < 1e-9, "{tl:?}");
        // Farther out, neither anchor counts: the corner is the chamfer's point nearest the box corner.
        let tl = Coons::from_top_object(&chamfer((0.0, 50.0), (100.0, 0.0)), None).unwrap().corners()[0];
        assert!(tl.distance(Point::new(20.0, 40.0)) < 1e-6, "{tl:?}");
    }

    #[test]
    fn a_top_object_corner_skips_smooth_and_inward_anchors() {
        // A top left anchor whose outgoing handle turns from its incoming one by `deg` degrees
        // (positive turns out of the outline). The top side bulges up past it.
        let shape = |deg: f64| {
            let a = deg.to_radians();
            let (hx, hy) = (50.0 * a.cos() + 40.0 * a.sin(), 40.0 * a.cos() - 50.0 * a.sin());
            outline(&[
                ((50.0, -300.0), (25.0, -280.0), (50.0 + hx, -300.0 - hy)),
                ((250.0, -300.0), (200.0, -340.0), (250.0, -300.0)),
                ((250.0, -200.0), (250.0, -200.0), (250.0, -200.0)),
                ((50.0, -200.0), (50.0, -200.0), (50.0, -230.0)),
            ])
        };
        let corner = |deg: f64| Coons::from_top_object(&shape(deg), None).unwrap().corners()[0];
        let anchor = Point::new(50.0, -300.0);
        for deg in [0.0, 0.4, 0.6, -1.5] {
            assert!(corner(deg).distance(anchor) > 1.0, "{deg}°: {:?}", corner(deg));
        }
        for deg in [0.9, 1.5, 10.0] {
            assert!(corner(deg).distance(anchor) < 1e-9, "{deg}°: {:?}", corner(deg));
        }
    }

    #[test]
    fn a_top_object_corner_skips_an_inward_anchor_between_straight_segments() {
        // A 200 × 100 outline of straight segments with a notch at its top left: (40,40) is the
        // anchor nearest the box corner, but it turns into the outline, so (60,0) is the corner.
        let c = |p: (f64, f64)| (p, p, p);
        let path = outline(&[c((60.0, 0.0)), c((200.0, 0.0)), c((200.0, 100.0)), c((0.0, 100.0)), c((0.0, 60.0)), c((40.0, 40.0))]);
        let tl = Coons::from_top_object(&path, None).unwrap().corners()[0];
        assert!(tl.distance(Point::new(60.0, 0.0)) < 1e-9, "{tl:?}");
    }

    #[test]
    fn a_top_object_corner_tie_goes_to_the_first_anchor() {
        // Both chamfer anchors lie 30 from the box corner: the first one along the outline, in
        // the order it was drawn, wins.
        let c = |p: (f64, f64)| (p, p, p);
        let tl = |pts: &[Knot]| Coons::from_top_object(&outline(pts), None).unwrap().corners()[0];
        let from_left = tl(&[c((0.0, 30.0)), c((30.0, 0.0)), c((100.0, 0.0)), c((100.0, 100.0)), c((0.0, 100.0))]);
        assert!(from_left.distance(Point::new(0.0, 30.0)) < 1e-9, "{from_left:?}");
        let from_top = tl(&[c((30.0, 0.0)), c((100.0, 0.0)), c((100.0, 100.0)), c((0.0, 100.0)), c((0.0, 30.0))]);
        assert!(from_top.distance(Point::new(30.0, 0.0)) < 1e-9, "{from_top:?}");
        // Drawn counter-clockwise, the anchor met first in that order wins.
        let back = tl(&[c((0.0, 100.0)), c((100.0, 100.0)), c((100.0, 0.0)), c((30.0, 0.0)), c((0.0, 30.0))]);
        assert!(back.distance(Point::new(30.0, 0.0)) < 1e-9, "{back:?}");
        let back = tl(&[c((0.0, 30.0)), c((0.0, 100.0)), c((100.0, 100.0)), c((100.0, 0.0)), c((30.0, 0.0))]);
        assert!(back.distance(Point::new(0.0, 30.0)) < 1e-9, "{back:?}");
    }

    #[test]
    fn a_reflected_top_object_keeps_the_corners_a_file_gives() {
        // Reflecting the outline across x = 0 keeps its anchors in the same order, now running
        // counter-clockwise: the corners stay on the same anchors, so the content is reflected too.
        let mut path = top_split_at_30();
        path.transform(Affine::FLIP_X);
        let c = Coons::from_top_object(&path, Some([1, 2, 3, 4])).unwrap();
        let want = [(-30.0, 0.0), (-100.0, 0.0), (-100.0, 50.0), (0.0, 50.0)].map(Point::from);
        // test-lint: allow all-unguarded corners gives [Point; 4]
        assert!(c.corners().iter().zip(want).all(|(p, q)| p.distance(q) < 1e-9), "{:?}", c.corners());
        let p = c.eval(0.5, 0.5);
        assert!(p.distance(Point::new(-50.0, 17.5)) < 1e-9, "{p:?}");
    }

    #[test]
    fn a_top_object_keeps_the_corners_a_file_gives() {
        let same = |a: [Point; 4], b: [Point; 4]| a.iter().zip(b).all(|(p, q)| p.distance(q) < 1e-9);
        let want = [(30.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)].map(Point::from);
        let c = Coons::from_top_object(&top_split_at_30(), Some([1, 2, 3, 4])).unwrap();
        assert!(same(c.corners(), want), "{:?}", c.corners());
        // Drawn the other way round, with the corners counted along that order.
        let mut back = top_split_at_30();
        back.subpaths[0].reverse();
        let c = Coons::from_top_object(&back, Some([3, 2, 1, 0])).unwrap();
        assert!(same(c.corners(), want), "{:?}", c.corners());
        // Corners that repeat, run out of order or go past the outline are found from it instead.
        let found = [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)].map(Point::from);
        for bad in [[0, 0, 3, 4], [2, 1, 3, 4], [1, 2, 3, 9]] {
            let c = Coons::from_top_object(&top_split_at_30(), Some(bad)).unwrap();
            assert!(same(c.corners(), found), "{bad:?}: {:?}", c.corners());
        }
    }

    /// The outline of a 200 × 100 box whose top side is `pieces`, end to end from (0, 0) to
    /// (200, 0), and whose other sides are straight.
    fn top_of_pieces(pieces: &[CubicBez]) -> PathData {
        let pt = |p: Point| (p.x, p.y);
        let mut knots: Vec<Knot> = vec![];
        for (k, c) in pieces.iter().enumerate() {
            let h_in = if k == 0 { pt(c.p0) } else { pt(pieces[k - 1].p2) };
            knots.push((pt(c.p0), h_in, pt(c.p1)));
        }
        let last = pieces.last().unwrap();
        knots.push(((200.0, 0.0), pt(last.p2), (200.0, 0.0)));
        knots.extend([((200.0, 100.0), (200.0, 100.0), (200.0, 100.0)), ((0.0, 100.0), (0.0, 100.0), (0.0, 100.0))]);
        outline(&knots)
    }

    /// A top curve whose parameter runs fast at its start and slow at its end.
    const UNEVEN_TOP: CubicBez =
        CubicBez { p0: Point::new(0.0, 0.0), p1: Point::new(120.0, -60.0), p2: Point::new(190.0, -30.0), p3: Point::new(200.0, 0.0) };

    #[test]
    fn a_split_curve_keeps_the_top_object_patch() {
        // Splitting the top curve at t = 0.3, or into thirds, keeps its shape, and the patch stays
        // the unsplit curve's: the new anchors land at u = 0.3, 1/3 and 2/3 (to within how finely
        // the side is sampled), where the pieces' control polygons would have put them several
        // points away.
        let whole = Coons::from_top_object(&top_of_pieces(&[UNEVEN_TOP]), None).unwrap();
        for cuts in [vec![0.3], vec![1.0 / 3.0, 2.0 / 3.0]] {
            let ends: Vec<f64> = std::iter::once(0.0).chain(cuts.iter().copied()).chain([1.0]).collect();
            let pieces: Vec<CubicBez> = ends.windows(2).map(|w| UNEVEN_TOP.subsegment(w[0]..w[1])).collect();
            let c = Coons::from_top_object(&top_of_pieces(&pieces), None).unwrap();
            let total: f64 = pieces.iter().map(|p| polygon(*p)).sum();
            for (k, t) in cuts.iter().enumerate() {
                let anchor = pieces[k].p3;
                assert!(c.eval(*t, 0.0).distance(anchor) < 0.02, "{cuts:?}: u {t} → {:?}, want {anchor:?}", c.eval(*t, 0.0));
                let share: f64 = pieces[..=k].iter().map(|p| polygon(*p)).sum::<f64>() / total;
                assert!(c.eval(share, 0.0).distance(anchor) > 2.0, "{cuts:?}: the polygon share {share} lands on the anchor");
            }
            for (u, v) in [(0.1, 0.0), (0.3, 0.2), (0.5, 0.5), (0.62, 0.0), (0.9, 0.7), (0.97, 1.0)] {
                let (p, q) = (c.eval(u, v), whole.eval(u, v));
                assert!(p.distance(q) < 1e-9, "{cuts:?}: ({u}, {v}) → {p:?}, unsplit {q:?}");
            }
        }
    }

    #[test]
    fn a_split_curve_keeps_the_top_object_patch_when_split_at_a_cusp() {
        // The top curve stops at t = 0.25 (a cusp), and an anchor splits it there: both handles at
        // the split lie on the anchor, and the patch with the corners given stays the unsplit
        // curve's.
        let cusp = CubicBez::new((0.0, 0.0), (30.0, -40.0), (-58.0, 24.0), (200.0, 0.0));
        let pieces = [cusp.subsegment(0.0..0.25), cusp.subsegment(0.25..1.0)];
        assert!(pieces[0].p2.distance(pieces[0].p3) < 1e-9 && pieces[1].p1.distance(pieces[1].p0) < 1e-9);
        let whole = Coons::from_top_object(&top_of_pieces(&[cusp]), Some([0, 1, 2, 3])).unwrap();
        let c = Coons::from_top_object(&top_of_pieces(&pieces), Some([0, 2, 3, 4])).unwrap();
        for (u, v) in [(0.1, 0.0), (0.25, 0.0), (0.3, 0.2), (0.5, 0.5), (0.62, 0.0), (0.9, 0.7), (0.97, 1.0)] {
            let (p, q) = (c.eval(u, v), whole.eval(u, v));
            assert!(p.distance(q) < 1e-6, "({u}, {v}) → {p:?}, unsplit {q:?}");
        }
    }

    #[test]
    fn a_split_curve_keeps_the_top_object_patch_where_it_barely_moves_and_runs_straight() {
        // A straight top curve that barely moves at t = 0.25 and doesn't bend there: split there,
        // the handles at the split are a few thousandths of a point long and the pieces don't bend
        // at all, and the patch with the corners given stays the unsplit curve's.
        let slow = CubicBez::new((0.0, 0.0), (28.578125, 0.0), (-57.109375, 0.0), (200.0, 0.0));
        let pieces = [slow.subsegment(0.0..0.25), slow.subsegment(0.25..1.0)];
        let (into, out) = (pieces[0].p3.distance(pieces[0].p2), pieces[1].p0.distance(pieces[1].p1));
        assert!(into > 0.0 && out > 0.0 && into.max(out) < 0.01, "{into} {out}");
        let whole = Coons::from_top_object(&top_of_pieces(&[slow]), Some([0, 1, 2, 3])).unwrap();
        let c = Coons::from_top_object(&top_of_pieces(&pieces), Some([0, 2, 3, 4])).unwrap();
        for (u, v) in [(0.1, 0.0), (0.25, 0.0), (0.3, 0.2), (0.5, 0.5), (0.62, 0.0), (0.9, 0.7), (0.97, 1.0)] {
            let (p, q) = (c.eval(u, v), whole.eval(u, v));
            assert!(p.distance(q) < 1e-6, "({u}, {v}) → {p:?}, unsplit {q:?}");
        }
    }

    #[test]
    fn a_top_object_joins_a_split_curve_saved_with_rounded_coordinates() {
        // A file saves the pieces of a curve split into thirds, or into tenths, with its
        // coordinates rounded to 0.001 pt, on an outline 5, 200 or 5,000 pt wide: the side is
        // still that curve, to within 0.02 pt.
        let round = |p: Point| Point::new((p.x * 1000.0).round() / 1000.0, (p.y * 1000.0).round() / 1000.0);
        for cuts in [3u32, 10] {
            let pieces: Vec<CubicBez> =
                (0..cuts).map(|k| UNEVEN_TOP.subsegment(f64::from(k) / f64::from(cuts)..f64::from(k + 1) / f64::from(cuts))).collect();
            for scale in [0.025, 1.0, 25.0] {
                let mut split = top_of_pieces(&pieces);
                split.transform(Affine::scale(scale));
                for a in split.subpaths.iter_mut().flat_map(|sp| sp.anchors.iter_mut()) {
                    (a.p, a.h_in, a.h_out) = (round(a.p), round(a.h_in), round(a.h_out));
                }
                let mut whole = top_of_pieces(&[UNEVEN_TOP]);
                whole.transform(Affine::scale(scale));
                let (c, whole) = (Coons::from_top_object(&split, None).unwrap(), Coons::from_top_object(&whole, None).unwrap());
                for (u, v) in [(1.0 / 6.0, 0.0), (1.0 / 3.0, 0.0), (0.45, 0.0), (0.5, 0.5), (2.0 / 3.0, 0.0), (0.9, 0.3)] {
                    let (p, q) = (c.eval(u, v), whole.eval(u, v));
                    assert!(p.distance(q) < 0.02, "{cuts} pieces at {scale}x: ({u}, {v}) → {p:?}, unsplit {q:?}");
                }
            }
        }
    }

    #[test]
    fn a_top_object_keeps_smoothly_joined_curves_apart() {
        // The top side's second piece leaves the split anchor in line with the first piece's
        // handle, but its far handle is 1 pt off the split curve's: the pieces are two curves, and
        // each takes the share of its control polygon.
        let (a, b) = (UNEVEN_TOP.subsegment(0.0..0.3), UNEVEN_TOP.subsegment(0.3..1.0));
        let b = CubicBez::new(b.p0, b.p1, b.p2 + Vec2::new(0.0, 1.0), b.p3);
        let c = Coons::from_top_object(&top_of_pieces(&[a, b]), None).unwrap();
        let share = polygon(a) / (polygon(a) + polygon(b));
        assert!(c.eval(share, 0.0).distance(a.p3) < 1e-9, "{:?}", c.eval(share, 0.0));
        assert!((share - 0.3).abs() > 0.02, "{share}");
    }

    #[test]
    fn a_top_object_side_partly_of_one_curve_keeps_the_polygon_shares() {
        // The top side is a curve split at t = 0.3, then a straight segment: not all of it is one
        // curve, so each piece keeps the share of its control polygon.
        let curve = CubicBez::new((0.0, 0.0), (90.0, -45.0), (142.5, -22.5), (150.0, 0.0));
        let (a, b) = (curve.subsegment(0.0..0.3), curve.subsegment(0.3..1.0));
        let line = CubicBez::new((150.0, 0.0), (150.0 + 50.0 / 3.0, 0.0), (200.0 - 50.0 / 3.0, 0.0), (200.0, 0.0));
        let c = Coons::from_top_object(&top_of_pieces(&[a, b, line]), None).unwrap();
        let share = polygon(a) / (polygon(a) + polygon(b) + polygon(line));
        assert!(c.eval(share, 0.0).distance(a.p3) < 1e-9, "{:?}", c.eval(share, 0.0));
        // Joined into their curve, the two pieces would have put the anchor 0.3 of the way along
        // their part of the side.
        let joined = 0.3 * (polygon(a) + polygon(b)) / (polygon(a) + polygon(b) + polygon(line));
        assert!(c.eval(joined, 0.0).distance(a.p3) > 1.0, "{share} vs {joined}");
    }

    #[test]
    fn a_top_object_side_of_many_arcs_stays_on_them() {
        // A 120° arc of radius 500 drawn as `n` circular arcs, each close to a piece of one cubic
        // while the whole arc is not one: the side stays on the circle, and the content's middle
        // stays on the middle anchor, as the arcs' polygon shares put it.
        let centre = Point::new(300.0, 600.0);
        for n in [64u32, 128, 256] {
            let step = 120f64.to_radians() / f64::from(n);
            let reach = 500.0 * 4.0 / 3.0 * (step / 4.0).tan();
            let on = |a: f64| centre + Vec2::new(a.cos(), a.sin()) * 500.0;
            let tangent = |a: f64| Vec2::new(-a.sin(), a.cos()) * reach;
            let mut anchors: Vec<Anchor> = (0..=n)
                .map(|i| {
                    let a = (-150f64).to_radians() + step * f64::from(i);
                    let p = on(a);
                    let h_in = if i == 0 { p } else { p - tangent(a) };
                    let h_out = if i == n { p } else { p + tangent(a) };
                    Anchor { p, h_in, h_out, ..Anchor::corner(p) }
                })
                .collect();
            let (start, end) = (on((-150f64).to_radians()), on((-30f64).to_radians()));
            anchors.extend([Anchor::corner(Point::new(end.x, 800.0)), Anchor::corner(Point::new(start.x, 800.0))]);
            let path = PathData::single(SubPath::new(anchors, true));
            let c = Coons::from_top_object(&path, Some([0, n, n + 1, n + 2])).unwrap();
            let off = (0..=4000).map(|k| (c.eval(f64::from(k) / 4000.0, 0.0).distance(centre) - 500.0).abs()).fold(0.0, f64::max);
            assert!(off < 0.001, "{n} arcs: the side lies {off} pt off the circle");
            let mid = c.eval(0.5, 0.0);
            assert!(mid.distance(Point::new(300.0, 100.0)) < 0.001, "{n} arcs: the middle lands at {mid:?}");
        }
    }

    #[test]
    fn a_rectangle_top_object_is_the_identity() {
        let r = Rect::new(10.0, 20.0, 110.0, 70.0);
        let c = Coons::from_top_object(&shapes::rectangle(r), None).unwrap();
        for (u, v) in [(0.125, 0.3), (0.9, 0.05), (0.37, 0.81)] {
            let p = c.eval(u, v);
            assert!(p.distance(Point::new(10.0 + 100.0 * u, 20.0 + 50.0 * v)) < 1e-9, "({u}, {v}) → {p:?}");
        }
    }

    #[test]
    fn a_straight_line_top_object_maps_onto_its_bounding_box() {
        let line = PathData::single(SubPath::new(vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(100.0, 40.0))], false));
        let p = Coons::from_top_object(&line, None).unwrap().eval(0.25, 0.75);
        assert!(p.distance(Point::new(25.0, 30.0)) < 1e-9, "{p:?}");
    }

    #[test]
    fn a_top_object_spreads_a_segment_by_its_parameter() {
        // The top side is one straight segment whose handles sit at 60 and 80: its parameter
        // reaches the middle at x = 63.75, not at 45.
        let mut top = vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(90.0, 0.0))];
        top[0].h_out = Point::new(60.0, 0.0);
        top[1].h_in = Point::new(80.0, 0.0);
        top.extend([Anchor::corner(Point::new(90.0, 40.0)), Anchor::corner(Point::new(0.0, 40.0))]);
        let kind = EnvelopeKind::TopObject { path: PathData::single(SubPath::new(top, true)), corners: None, axes: None };
        let map = envelope_mapper(&kind, Rect::new(0.0, 0.0, 10.0, 10.0));
        let p = map(Point::new(5.0, 0.0));
        assert!(p.distance(Point::new(63.75, 0.0)) < 1e-6, "{p:?}");
        let p = map(Point::new(5.0, 10.0));
        assert!(p.distance(Point::new(45.0, 40.0)) < 1e-6, "{p:?}");
    }

    #[test]
    fn a_top_object_follows_a_curved_side_by_its_parameter() {
        // The top side bends down from (0,0) to (100,0) through handles at (20,30) and (90,30):
        // halfway along its parameter it passes (53.75, 22.5).
        let mut top = vec![Anchor::corner(Point::new(0.0, 0.0)), Anchor::corner(Point::new(100.0, 0.0))];
        top[0].h_out = Point::new(20.0, 30.0);
        top[1].h_in = Point::new(90.0, 30.0);
        top.extend([Anchor::corner(Point::new(100.0, 80.0)), Anchor::corner(Point::new(0.0, 80.0))]);
        let path = PathData::single(SubPath::new(top, true));
        let c = Coons::from_top_object(&path, None).unwrap();
        for (u, t) in [(0.5, 0.5), (0.25, 0.25), (0.8125, 0.8125)] {
            let want = CubicBez::new((0.0, 0.0), (20.0, 30.0), (90.0, 30.0), (100.0, 0.0)).eval(t);
            let p = c.eval(u, 0.0);
            assert!(p.distance(want) < 1e-6, "u {u}: {p:?} vs {want:?}");
        }
        // Drawn the other way round, the outline gives the same patch.
        let mut back = path.clone();
        back.subpaths[0].reverse();
        let p = Coons::from_top_object(&back, None).unwrap().eval(0.5, 0.0);
        assert!(p.distance(Point::new(53.75, 22.5)) < 1e-6, "{p:?}");
    }

    #[test]
    fn a_top_object_side_of_many_segments_keeps_each_corner() {
        // The top side zigzags through `n` straight segments, between y = 0 and y = 2.
        for n in [3, 100] {
            let w = f64::from(n);
            let zig = |i: i32| Point::new(f64::from(i) * 100.0 / w, if i % 2 == 1 { 2.0 } else { 0.0 });
            let mut pts: Vec<Anchor> = (0..=n).map(|i| Anchor::corner(zig(i))).collect();
            pts.extend([Anchor::corner(Point::new(100.0, 50.0)), Anchor::corner(Point::new(0.0, 50.0))]);
            let c = Coons::from_top_object(&PathData::single(SubPath::new(pts, true)), None).unwrap();
            for i in (1..n).filter(|i| n < 10 || [1, 37, 38, 99].contains(i)) {
                let p = c.eval(f64::from(i) / w, 0.0);
                assert!(p.distance(zig(i)) < 1e-9, "{n} segments, anchor {i}: {p:?}");
            }
        }
    }

    #[test]
    fn a_gradient_mesh_outline_keeps_its_sides_measured_by_length() {
        let c = Coons::from_path(&top_split_at_30()).unwrap();
        let p = c.eval(0.5, 0.0);
        assert!(p.distance(Point::new(50.0, 0.0)) < 1e-6, "{p:?}");
    }

    #[test]
    fn grid_identity() {
        let r = Rect::new(0.0, 0.0, 100.0, 100.0);
        let pts = grid_points(r, 3, 4);
        let p = grid_eval(3, 4, &pts, 0.37, 0.81);
        assert!((p.x - 37.0).abs() < 1e-6 && (p.y - 81.0).abs() < 1e-6, "{p:?}");
    }

    /// #3592: a mesh read from a file can have any number of patches, and the view any zoom, so the
    /// quads one tessellation makes are budgeted: the subdivision per patch gives way before memory
    /// does, and each patch stays at least one quad.
    #[test]
    fn a_large_mesh_tessellates_within_the_quad_budget() {
        let mesh = |n: u32| GradientMesh::from_surface(n, n, &|u, v| Point::new(u * 300.0, v * 300.0), &|u, v| Color::rgb(u as f32, v as f32, 0.5));
        // 3,600 patches at 32 x 32 would be 3.7 million quads.
        let m = mesh(60);
        let quads = m.quads(32);
        assert!(quads.len() <= GradientMesh::MAX_QUADS, "{} quads", quads.len());
        assert!(quads.len() >= 3600 * 4, "still finer than a quad per patch: {}", quads.len());
        // A small mesh keeps the subdivision asked for.
        assert_eq!(mesh(3).quads(8).len(), 9 * 64);
        // The finest the view asks for, on a mesh of 22,500 patches, is a few quads per patch.
        let big = mesh(150).quads(64);
        assert!(big.len() <= GradientMesh::MAX_QUADS && big.len() >= 22_500, "{} quads", big.len());
        // More patches than the budget has quads is malformed, as a point count that doesn't fit is.
        let point = MeshPoint::new(Point::ZERO, Color::rgb(0.0, 0.0, 0.0), 1.0, [Vec2::ZERO; 4]);
        let huge = GradientMesh { rows: 2000, cols: 2000, points: vec![point; 2001 * 2001] };
        assert!(!huge.is_valid());
        assert!(huge.quads(1).is_empty());
    }

    /// Flat pieces of a mesh over the quad budget follow the coarser subdivision [`GradientMesh::quads`]
    /// gives way to: each patch's pieces are its own quads', so together they cover the mesh once.
    #[test]
    fn a_large_meshs_pieces_follow_the_quad_budget() {
        let m = GradientMesh::from_surface(60, 60, &|u, v| Point::new(u * 300.0, v * 300.0), &|u, v| Color::rgb(u as f32, v as f32, 0.5));
        let area = |pts: &[Point]| {
            let n = pts.len();
            (0..n).map(|i| pts[i].x * pts[(i + 1) % n].y - pts[(i + 1) % n].x * pts[i].y).sum::<f64>().abs() / 2.0
        };
        let pieces = m.pieces(32);
        assert!(pieces.len() >= 3600, "{} pieces", pieces.len());
        let total: f64 = pieces.iter().map(|p| area(&p.pts)).sum();
        assert!((total - 90_000.0).abs() < 90.0, "covered {total}");
    }

    /// A file's rows and columns can be anything: a point count too large to compute is no match
    /// for the points (u32::MAX × u32::MAX wrapped to 0 and passed for a grid without points).
    #[test]
    fn a_grid_too_large_to_count_is_malformed() {
        let m = GradientMesh { rows: u32::MAX, cols: u32::MAX, points: vec![] };
        assert!(!m.is_valid());
        assert_eq!((m.lines(), m.outline(), m.quads(8).len()), (PathData::default(), PathData::default(), 0));
        assert!(envelope_grid(u32::MAX, u32::MAX, &[], &[]).is_none());
        // A mesh envelope without handles maps through its points: malformed, it leaves art as it is.
        let kind = EnvelopeKind::Mesh { rows: u32::MAX, cols: u32::MAX, points: vec![], handles: vec![] };
        let p = Point::new(25.0, 50.0);
        assert_eq!(envelope_mapper(&kind, Rect::new(0.0, 0.0, 100.0, 100.0))(p), p);
    }

    /// `bounds_margin` grows the box an envelope maps from, only while Distort Appearance is on. It
    /// holds shares of the box, and an envelope with an uneven frame maps from the same box in that
    /// frame. A native file writes it only when it isn't zero.
    #[test]
    fn an_envelope_maps_from_its_box_with_its_margins() {
        let rect = Node::path(NodeId(2), craft_geom::shapes::rectangle(Rect::new(10.0, 20.0, 110.0, 70.0)), crate::Appearance::default_art());
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let content = [Arc::new(rect)];
        let src = |content: &[Arc<Node>], frame: Affine, options: EnvelopeOptions| EnvelopeMap::new(content, &kind, frame, options).unwrap().src();
        // Top, bottom, left and right.
        let on = EnvelopeOptions { bounds_margin: [0.125, 0.25, 0.0625, 0.5], ..EnvelopeOptions::NEW };
        let geometric = Rect::new(10.0, 20.0, 110.0, 70.0);
        let grown = Rect::new(3.75, 13.75, 160.0, 82.5);
        assert_eq!(src(&content, Affine::IDENTITY, EnvelopeOptions::default()), geometric);
        assert_eq!(src(&content, Affine::IDENTITY, on), grown);
        assert_eq!(src(&content, Affine::IDENTITY, EnvelopeOptions { distort_appearance: false, ..on }), geometric);
        for bad in [f32::NAN, f32::INFINITY, -0.05] {
            assert_eq!(src(&content, Affine::IDENTITY, EnvelopeOptions { bounds_margin: [bad, 0.25, 0.0625, 0.5], ..on }), geometric);
        }
        // A finite share of a box too wide to grow leaves the box as it is.
        let wide = Node::path(NodeId(3), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 1e308, 10.0)), crate::Appearance::default_art());
        let wide = [Arc::new(wide)];
        let huge = EnvelopeOptions { bounds_margin: [0.0, 0.0, f32::MAX, 0.0], ..on };
        assert_eq!(src(&wide, Affine::IDENTITY, huge), src(&wide, Affine::IDENTITY, EnvelopeOptions::NEW));
        // Bounds follow the box: a warp that doesn't bend covers it.
        let b = envelope_bounds(&content, &kind, Affine::IDENTITY, on).unwrap();
        assert!((b.x0 - 3.75).abs() < 1e-6 && (b.y1 - 82.5).abs() < 1e-6, "{b:?}");
        // Art taken through an uneven frame maps from the same box in that frame.
        let frame = Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale_non_uniform(2.0, 0.5);
        let mut placed = (*content[0]).clone();
        placed.transform(frame, true);
        let framed = src(&[Arc::new(placed)], frame, on);
        assert!((framed.x0 - 3.75).abs() + (framed.y0 - 13.75).abs() + (framed.x1 - 160.0).abs() + (framed.y1 - 82.5).abs() < 1e-6, "{framed:?}");

        // A frame that turns and scales gives the same margins as the art had before it took them.
        let mut stroked = (*content[0]).clone();
        if let Some(s) = stroked.appearance.stroke_mut() {
            s.width = 10.0;
        }
        let margin = |n: &Node, frame: Affine| {
            let (with, plain) = envelope_content_boxes(&[Arc::new(n.clone())], frame).unwrap();
            envelope_stroke_margin(with, plain).unwrap()
        };
        let before = margin(&stroked, Affine::IDENTITY);
        assert_eq!(before.map(|m| (m * 1000.0).round()), [100.0, 100.0, 50.0, 50.0]);
        let frame = Affine::rotate(std::f64::consts::FRAC_PI_2) * Affine::scale(2.0);
        let mut turned = stroked.clone();
        turned.transform(frame, true);
        assert_eq!(margin(&turned, frame).map(|m| (m * 1000.0).round()), before.map(|m| (m * 1000.0).round()));
        // Margins an `f32` can't hold are none.
        assert_eq!(envelope_stroke_margin(Rect::new(-5e41, 0.0, 100.0, 100.0), Rect::new(0.0, 0.0, 100.0, 100.0)), None);
        // A straight line along an axis has margins across it, as shares of its length, and maps
        // from its box with them; a point has none.
        let line = Node::path(NodeId(4), craft_geom::shapes::line(Point::new(10.0, 20.0), Point::new(110.0, 20.0)), crate::Appearance::default_art());
        let line = [Arc::new(line)];
        let stroked_line = Rect::new(10.0, 15.0, 110.0, 25.0);
        let across = envelope_stroke_margin(stroked_line, Rect::new(10.0, 20.0, 110.0, 20.0)).unwrap();
        assert!(across[0] > 0.0 && across[1] > 0.0 && across[2] == 0.0 && across[3] == 0.0, "{across:?}");
        let from = src(&line, Affine::IDENTITY, EnvelopeOptions { bounds_margin: across, ..on });
        assert!((from.y0 - 15.0).abs() + (from.y1 - 25.0).abs() + (from.x0 - 10.0).abs() + (from.x1 - 110.0).abs() < 1e-4, "{from:?}");
        assert_eq!(envelope_stroke_margin(stroked_line, Rect::new(60.0, 20.0, 60.0, 20.0)), None);

        assert!(serde_json::to_value(EnvelopeOptions::default()).unwrap().get("boundsMargin").is_none());
        let saved = serde_json::to_value(on).unwrap();
        assert_eq!(saved["boundsMargin"], serde_json::json!([0.125, 0.25, 0.0625, 0.5]));
        assert_eq!(serde_json::from_value::<EnvelopeOptions>(saved).unwrap(), on);
    }

    /// Envelope `id` with a flat warp and the frame `frame` around `content`.
    fn flat_envelope(id: u64, content: Node, frame: Affine, options: EnvelopeOptions) -> Node {
        let kind = Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 });
        let content = vec![Arc::new(content)];
        Node::new(NodeId(id), NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options, frame: Box::new(frame) })
    }

    /// The largest distance between a side of `a` and that side of `b`.
    fn side_distance(a: Rect, b: Rect) -> f64 {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().fold(0.0, |most, side| most.max(side.abs()))
    }

    /// The box that envelope `n` maps from, without the margins.
    fn source_bounds(n: &Node) -> Rect {
        envelope_source(n).unwrap().bounds
    }

    /// An envelope whose contents were replaced maps from the box it mapped from before, with margins, in
    /// a turned frame and without Distort Appearance too. A native file holds the shift only when there is one.
    #[test]
    fn an_envelope_with_replaced_contents_maps_from_the_box_it_had() {
        let path = |r: Rect| Node::path(NodeId(2), craft_geom::shapes::rectangle(r), crate::Appearance::default_art());
        let before = Rect::new(10.0, 20.0, 110.0, 70.0);
        let margins = EnvelopeOptions { bounds_margin: [0.125, 0.25, 0.0625, 0.5], ..EnvelopeOptions::NEW };
        let turned = craft_geom::rotate_deg(90.0) * Affine::scale_non_uniform(2.0, 0.5);
        for (what, frame, options) in [
            ("plain", Affine::IDENTITY, EnvelopeOptions::NEW),
            ("margins", Affine::IDENTITY, margins),
            ("no Distort Appearance", Affine::IDENTITY, EnvelopeOptions { distort_appearance: false, ..margins }),
            ("a turned frame", turned, margins),
        ] {
            let placed = |r: Rect| {
                let mut n = path(r);
                n.transform(frame, true);
                n
            };
            for (size, after) in [
                ("smaller", Rect::new(40.0, 30.0, 60.0, 45.0)),
                ("larger", Rect::new(-50.0, 0.0, 300.0, 90.0)),
                ("beside it", Rect::new(200.0, 200.0, 210.0, 230.0)),
                ("without a height", Rect::new(20.0, 30.0, 60.0, 30.0)),
                ("a point", Rect::new(50.0, 65.0, 50.0, 65.0)),
            ] {
                let mut n = flat_envelope(3, placed(before), frame, options);
                let source = envelope_source(&n).unwrap();
                n.children_mut().unwrap()[0] = Arc::new(placed(after));
                assert!(side_distance(source_bounds(&n), source.bounds) > 5.0, "{what}, {size}: the content has another box");
                keep_envelope_source(&mut n, Some(source));
                let kept = n.clone();
                keep_envelope_source(&mut n, envelope_source(&kept));
                assert!(n == kept, "{what}, {size}: an envelope that maps from the box stays as it is");
                // The margins go around the same box, also once Distort Appearance is switched.
                let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
                for distort_appearance in [true, false] {
                    let mapped = |r: Rect, options: EnvelopeOptions| {
                        let options = EnvelopeOptions { distort_appearance, ..options };
                        EnvelopeMap::new(&[Arc::new(placed(r))], &warp, frame, options).unwrap().src()
                    };
                    let NodeKind::Envelope { options: shifted, .. } = &n.kind else { panic!("an envelope") };
                    let (kept, had) = (mapped(after, *shifted), mapped(before, options));
                    assert!(side_distance(kept, had) < 1e-6, "{what}, {size}, {distort_appearance}: {had:?} became {kept:?}");
                }

                let NodeKind::Envelope { options: shifted, .. } = &n.kind else { panic!("an envelope") };
                let saved = serde_json::to_value(shifted).unwrap();
                assert_eq!(saved["boundsShift"], serde_json::json!(shifted.bounds_shift), "{what}, {size}");
                assert_eq!(serde_json::from_value::<EnvelopeOptions>(saved).unwrap(), *shifted, "{what}, {size}");

                // The earlier content maps from its own box again, without a shift.
                n.children_mut().unwrap()[0] = Arc::new(placed(before));
                keep_envelope_source(&mut n, Some(source));
                let NodeKind::Envelope { options: back, .. } = &n.kind else { panic!("an envelope") };
                assert_eq!(*back, options, "{what}, {size}");
            }
        }
        assert!(serde_json::to_value(margins).unwrap().get("boundsShift").is_none());
    }

    /// The outline of a straight line is mapped with its thickness, which the line's own box does not have, and
    /// keeps the length of that box. Margins give the line's box a height of its own.
    #[test]
    fn the_outline_of_a_straight_line_has_a_height_in_an_envelope() {
        let path = |r: Rect| Node::path(NodeId(2), craft_geom::shapes::rectangle(r), crate::Appearance::default_art());
        let (line, outline) = (Rect::new(0.0, 50.0, 100.0, 50.0), Rect::new(-5.0, 45.0, 105.0, 55.0));
        let margins = EnvelopeOptions { bounds_margin: [0.0625, 0.0625, 0.0, 0.0], ..EnvelopeOptions::NEW };
        for (options, want) in [(EnvelopeOptions::NEW, Rect::new(0.0, 45.0, 100.0, 55.0)), (margins, line)] {
            let mut n = flat_envelope(3, path(line), Affine::IDENTITY, options);
            let source = envelope_source(&n).unwrap();
            n.children_mut().unwrap()[0] = Arc::new(path(outline));
            keep_envelope_source(&mut n, Some(source));
            let got = source_bounds(&n);
            assert!(side_distance(got, want) < 1e-6, "{options:?}: {got:?}");
        }
    }

    /// Shifts that give a box inside out or one that isn't finite count as none.
    #[test]
    fn an_envelope_ignores_a_shift_that_leaves_no_box() {
        let path = Node::path(NodeId(2), craft_geom::shapes::rectangle(Rect::new(10.0, 20.0, 110.0, 70.0)), crate::Appearance::default_art());
        let source = |bounds_shift| {
            let options = EnvelopeOptions { bounds_shift, ..EnvelopeOptions::NEW };
            source_bounds(&flat_envelope(3, path.clone(), Affine::IDENTITY, options))
        };
        assert_eq!(source([25.0, 0.0, 0.0, -0.25]), Rect::new(10.0, -5.0, 85.0, 70.0));
        for bad in [[-0.6, -0.6, 0.0, 0.0], [0.0, 0.0, -2.0, 0.0], [f64::NAN, 0.0, 0.0, 0.0], [0.0, f64::INFINITY, 0.0, 0.0]] {
            assert_eq!(source(bad), Rect::new(10.0, 20.0, 110.0, 70.0), "{bad:?}");
        }
    }

    /// After its content is resized, the box an envelope kept is as far past the content as before on the sides
    /// past it, and has the same share of the content on the sides inside it.
    #[test]
    fn a_kept_box_follows_later_edits_of_the_content() {
        let path = |r: Rect| Node::path(NodeId(2), craft_geom::shapes::rectangle(r), crate::Appearance::default_art());
        let mut n = flat_envelope(3, path(Rect::new(0.0, 0.0, 60.0, 10.0)), Affine::IDENTITY, EnvelopeOptions::NEW);
        keep_envelope_source(&mut n, Some(EnvelopeSource { bounds: Rect::new(15.0, -5.0, 45.0, 15.0), edit_margin: false }));
        for (content, want) in [
            (Rect::new(0.0, 0.0, 60.0, 10.0), Rect::new(15.0, -5.0, 45.0, 15.0)),
            (Rect::new(0.0, 0.0, 20.0, 40.0), Rect::new(5.0, -5.0, 15.0, 45.0)),
        ] {
            n.children_mut().unwrap()[0] = Arc::new(path(content));
            let got = source_bounds(&n);
            assert!(side_distance(got, want) < 1e-9, "{content:?}: {got:?}");
        }
    }

    /// The box an envelope kept follows a transform of the envelope: moved, scaled along the page's axes, which
    /// keeps no frame, and turned, scaled and turned back, which does.
    #[test]
    fn a_kept_box_is_transformed_with_its_envelope() {
        let path = Node::path(NodeId(2), craft_geom::shapes::rectangle(Rect::new(40.0, 30.0, 60.0, 45.0)), crate::Appearance::default_art());
        let mut n = flat_envelope(3, path, Affine::IDENTITY, EnvelopeOptions::NEW);
        // The box is past the content on three sides and inside it on the right.
        let source = EnvelopeSource { bounds: Rect::new(10.0, 20.0, 55.0, 80.0), edit_margin: false };
        keep_envelope_source(&mut n, Some(source));
        n.transform(Affine::translate((5.0, -5.0)) * Affine::scale_non_uniform(2.0, 3.0), true);
        let scaled = source_bounds(&n);
        assert!(side_distance(scaled, Rect::new(25.0, 55.0, 115.0, 235.0)) < 1e-6, "{scaled:?}");
        n.transform(craft_geom::rotate_deg(90.0), true);
        let in_frame = source_bounds(&n);
        assert!(side_distance(in_frame, scaled) < 1e-6, "{in_frame:?}");
        n.transform(Affine::scale(0.5) * craft_geom::rotate_deg(-90.0), true);
        let back = source_bounds(&n);
        assert!(side_distance(back, Rect::new(12.5, 27.5, 57.5, 117.5)) < 1e-6, "{back:?}");

        // Content without a width or height, beside its box.
        for (what, content) in [
            ("a point", Rect::new(50.0, 65.0, 50.0, 65.0)),
            ("a line across", Rect::new(50.0, 10.0, 150.0, 10.0)),
            ("a line down", Rect::new(50.0, 10.0, 50.0, 90.0)),
        ] {
            let content = Node::path(NodeId(2), craft_geom::shapes::rectangle(content), crate::Appearance::default_art());
            let mut n = flat_envelope(3, content, Affine::IDENTITY, EnvelopeOptions::NEW);
            keep_envelope_source(&mut n, Some(EnvelopeSource { bounds: Rect::new(200.0, 60.0, 210.0, 70.0), edit_margin: false }));
            n.transform(Affine::scale_non_uniform(2.0, 3.0), true);
            let scaled = source_bounds(&n);
            assert!(side_distance(scaled, Rect::new(400.0, 180.0, 420.0, 210.0)) < 1e-6, "{what}: {scaled:?}");
        }
    }

    /// Replacing an object keeps the box of every envelope around it: the outer one is measured by the
    /// inner one, which has its box again by then.
    #[test]
    fn replacing_an_object_keeps_the_boxes_of_the_envelopes_around_it() {
        let path = |r: Rect| Node::path(NodeId(12), craft_geom::shapes::rectangle(r), crate::Appearance::default_art());
        let mut doc = crate::Document::new(200.0, 200.0);
        let inner = flat_envelope(11, path(Rect::new(10.0, 20.0, 110.0, 70.0)), Affine::IDENTITY, EnvelopeOptions::NEW);
        let outer = flat_envelope(10, inner, Affine::IDENTITY, EnvelopeOptions::NEW);
        doc.insert(Some(doc.layers[0].id), 0, outer).unwrap();
        let sources = |doc: &crate::Document| [10, 11].map(|id| source_bounds(doc.node(NodeId(id)).unwrap()));
        let before = sources(&doc);
        doc.keep_envelope_sources(&[NodeId(12)], |doc| *doc.node_mut(NodeId(12)).unwrap() = path(Rect::new(40.0, 30.0, 60.0, 45.0)));
        for (kept, had) in sources(&doc).into_iter().zip(before) {
            assert!(side_distance(kept, had) < 1e-6, "{had:?} became {kept:?}");
        }
        let NodeKind::Envelope { options, .. } = &doc.node(NodeId(10)).unwrap().kind else { panic!("an envelope") };
        assert_eq!(*options, EnvelopeOptions::NEW, "the inner envelope covers what it did");
    }

    /// An envelope whose object is replaced by art without a box keeps no shift, so new art in it is mapped
    /// from its own box.
    #[test]
    fn an_envelope_left_without_a_box_keeps_no_shift() {
        let path = |r: Rect| Node::path(NodeId(2), craft_geom::shapes::rectangle(r), crate::Appearance::default_art());
        let mut n = flat_envelope(3, path(Rect::new(40.0, 30.0, 60.0, 45.0)), Affine::IDENTITY, EnvelopeOptions::NEW);
        let source = EnvelopeSource { bounds: Rect::new(10.0, 20.0, 110.0, 70.0), edit_margin: false };
        keep_envelope_source(&mut n, Some(source));
        let shift = |n: &Node| {
            let NodeKind::Envelope { options, .. } = &n.kind else { panic!("an envelope") };
            options.bounds_shift
        };
        assert_eq!(shift(&n), [10.0, 25.0, 30.0, 50.0]);
        let source = envelope_source(&n);
        n.children_mut().unwrap()[0] = Arc::new(Node::group(NodeId(2), vec![]));
        keep_envelope_source(&mut n, source);
        assert_eq!(shift(&n), [0.0; 4]);
    }

    /// Replacing objects in the art of opacity masks, symbols, graph designs and patterns keeps the boxes of
    /// the envelopes around them there. An envelope around the object that has the mask stays as it is, and the
    /// art of a symbol variant with the ids of its base symbol's art is not measured for them.
    #[test]
    fn replacing_objects_in_stored_art_keeps_the_boxes_of_the_envelopes_around_them() {
        let path = |id, r: Rect| Node::path(NodeId(id), craft_geom::shapes::rectangle(r), crate::Appearance::default_art());
        let (had, art) = (Rect::new(10.0, 20.0, 110.0, 70.0), Rect::new(40.0, 30.0, 60.0, 45.0));
        // Each object is in two envelopes, whose ids follow its own.
        let nested_of = |id: u64, r: Rect| {
            let inner = flat_envelope(id + 1, path(id, r), Affine::IDENTITY, EnvelopeOptions::NEW);
            Arc::new(flat_envelope(id + 2, inner, Affine::IDENTITY, EnvelopeOptions::NEW))
        };
        let nested = |id: u64| nested_of(id, had);
        let mut doc = crate::Document::new(200.0, 200.0);
        let mask = Box::new(crate::OpacityMask::new(Node::clone(&nested(20)), true));
        let masked = path(11, Rect::new(0.0, 0.0, 30.0, 30.0)).with_mask(Some(mask));
        let owner = flat_envelope(10, masked, Affine::IDENTITY, EnvelopeOptions::NEW);
        doc.insert(Some(doc.layers[0].id), 0, owner).unwrap();
        doc.symbols.push(crate::Symbol { name: "Variant".into(), art: nested_of(30, Rect::new(0.0, 0.0, 300.0, 300.0)), dynamic: false });
        doc.symbols.push(crate::Symbol { name: "S".into(), art: nested(30), dynamic: false });
        doc.set_symbol_variant("Variant", Some(&crate::SymbolVariant { of: "S".into(), swaps: vec![] }));
        doc.graph_designs.push(crate::GraphDesign { name: "G".into(), art: nested(40) });
        doc.patterns.push(crate::PatternDef::new("P", vec![nested(50)]));
        let options = |doc: &crate::Document, id| match &doc.stored_node(NodeId(id)).unwrap().0.kind {
            NodeKind::Envelope { options, .. } => *options,
            kind => panic!("{kind:?}"),
        };
        let measured = doc.stored_envelopes_around([NodeId(20)].into());
        let mut measured: Vec<u64> = measured.into_iter().map(|(_, n)| n.id.0).collect();
        measured.sort_unstable();
        assert_eq!(measured, [21, 22], "the envelopes in the mask, and not the one around the masked object");
        let ids = [20, 30, 40, 50].map(NodeId);
        let replace = |doc: &mut crate::Document| ids.iter().for_each(|id| *doc.stored_node_mut(*id).unwrap() = path(id.0, art));
        for batch in [true, false] {
            let mut doc = doc.clone();
            if batch {
                doc.keep_envelope_sources(&ids, replace);
            } else {
                ids.iter().for_each(|id| doc.keep_envelope_sources(&[*id], |doc| *doc.stored_node_mut(*id).unwrap() = path(id.0, art)));
            }
            for id in ids {
                for envelope in [id.0 + 1, id.0 + 2] {
                    let got = source_bounds(doc.stored_node(NodeId(envelope)).unwrap().0);
                    assert!(side_distance(got, had) < 1e-6, "envelope {envelope}, all at once {batch}: {got:?}");
                }
                assert_ne!(options(&doc, id.0 + 1).bounds_shift, [0.0; 4], "the art of object {} is smaller", id.0);
            }
            assert_eq!(options(&doc, 10), EnvelopeOptions::NEW, "the envelope around the masked object");
        }
    }

    /// An envelope in a replaced object goes where the edit puts it, with what it holds.
    #[test]
    fn replacing_an_object_leaves_the_envelopes_in_it_to_the_edit() {
        let path = Node::path(NodeId(12), craft_geom::shapes::rectangle(Rect::new(10.0, 20.0, 110.0, 70.0)), crate::Appearance::default_art());
        let envelope = flat_envelope(11, path, Affine::IDENTITY, EnvelopeOptions::NEW);
        let mut doc = crate::Document::new(200.0, 200.0);
        doc.insert(Some(doc.layers[0].id), 0, Node::group(NodeId(10), vec![Arc::new(envelope)])).unwrap();
        let to = Affine::translate((60.0, 5.0));
        doc.keep_envelope_sources(&[NodeId(10), NodeId(12)], |doc| doc.node_mut(NodeId(10)).unwrap().transform(to, true));
        let source = source_bounds(doc.node(NodeId(11)).unwrap());
        assert!(side_distance(source, Rect::new(70.0, 25.0, 170.0, 75.0)) < 1e-6, "{source:?}");
    }

    /// Replacing siblings in one envelope, and an object in an envelope that is itself in a replaced group,
    /// one after the other keeps the box of each envelope.
    #[test]
    fn replacing_objects_one_by_one_keeps_the_boxes_of_their_envelopes() {
        let path = |id, r: Rect| Node::path(NodeId(id), craft_geom::shapes::rectangle(r), crate::Appearance::default_art());
        let inner = flat_envelope(11, path(12, Rect::new(10.0, 20.0, 110.0, 70.0)), Affine::IDENTITY, EnvelopeOptions::NEW);
        let members = [
            path(13, Rect::new(0.0, 0.0, 20.0, 20.0)),
            path(14, Rect::new(180.0, 150.0, 200.0, 190.0)),
            Node::group(NodeId(15), vec![Arc::new(inner)]),
        ];
        let outer = flat_envelope(10, Node::group(NodeId(16), members.map(Arc::new).to_vec()), Affine::IDENTITY, EnvelopeOptions::NEW);
        let mut doc = crate::Document::new(200.0, 200.0);
        doc.insert(Some(doc.layers[0].id), 0, outer).unwrap();
        let sources = |doc: &crate::Document| [10, 11].map(|id| source_bounds(doc.node(NodeId(id)).unwrap()));
        let before = sources(&doc);
        let done = doc.keep_envelope_sources_each(&[12, 13, 14, 15].map(NodeId), |doc, id| {
            // The group stays as it is.
            if id != NodeId(15) {
                let b = doc.node(id).ok_or(id)?.geometric_bounds().ok_or(id)?;
                *doc.node_mut(id).ok_or(id)? = path(id.0, b.inflate(5.0, 5.0));
            }
            Ok::<(), NodeId>(())
        });
        assert_eq!(done, Ok(()));
        for (kept, had) in sources(&doc).into_iter().zip(before) {
            assert!(side_distance(kept, had) < 1e-6, "{had:?} became {kept:?}");
        }
        let shifts = [10, 11].map(|id| match &doc.node(NodeId(id)).unwrap().kind {
            NodeKind::Envelope { options, .. } => options.bounds_shift[0],
            kind => panic!("{kind:?}"),
        });
        assert!(shifts[0] < 0.0 && shifts[1] < 0.0, "the art is larger than what it replaced: {shifts:?}");
        assert_eq!(doc.keep_envelope_sources_each(&[NodeId(13)], |_, id| Err(id)), Err(NodeId(13)));
    }

    /// How far the border of `m` strays from the ellipse in `r`, in points (measured across the
    /// ellipse's short radius), checked at 20 places along every border edge.
    fn mesh_border_off_ellipse(m: &GradientMesh, r: Rect) -> f64 {
        let (rows, cols) = (m.rows as usize, m.cols as usize);
        let edges = (0..cols).flat_map(|c| [m.edge_u(0, c), m.edge_u(rows, c)]).chain((0..rows).flat_map(|k| [m.edge_v(k, 0), m.edge_v(k, cols)]));
        let (c, a, b) = (r.center(), r.width() / 2.0, r.height() / 2.0);
        edges
            .flat_map(|e| (0..=20).map(move |i| e.eval(f64::from(i) / 20.0)))
            .map(|p| ((p.x - c.x) / a).hypot((p.y - c.y) / b) - 1.0)
            .fold(0.0f64, |w, d| w.max(d.abs() * a.min(b)))
    }

    /// #3187: a gradient mesh made from an ellipse keeps the ellipse's shape: a Mesh tool click
    /// (a 1×1 mesh with lines through the point) and Create Gradient Mesh's 4×4 grid both lay
    /// their border on the outline, within about twice the 0.35 pt the outline is flattened to.
    /// The 1×1 mesh was up to 7 pt off this 400 × 300 pt ellipse.
    #[test]
    fn a_mesh_from_an_ellipse_keeps_its_outline() {
        const OFF: f64 = 0.75;
        let r = Rect::new(100.0, 100.0, 500.0, 400.0);
        let e = shapes::ellipse(r);
        for (rows, cols) in [(1, 1), (4, 4), (2, 5)] {
            let m = GradientMesh::for_path(&e, rows, cols, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
            let off = mesh_border_off_ellipse(&m, r);
            assert!(off < OFF, "{rows}×{cols} mesh: border {off} pt off the ellipse");
        }
        let made = GradientMesh::for_path(&e, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        let mut m = made.clone();
        // Off centre, so each line splits its edges unevenly.
        let i = m.add_lines_at(Point::new(200.0, 330.0), 0.0).unwrap();
        let off = mesh_border_off_ellipse(&m, r);
        assert!(off < OFF, "after a Mesh tool click: {off} pt");
        // Deleting the lines again (Alt-click) gives the border back as it was.
        assert!(m.remove_point_lines(i));
        assert_eq!((m.rows, m.cols), (1, 1));
        for (k, (now, was)) in m.points.iter().zip(&made.points).enumerate() {
            let moved = now.handles.iter().zip(&was.handles).map(|(a, b)| (*a - *b).hypot()).fold(0.0, f64::max);
            assert!(now.p.distance(was.p) < 1e-6 && moved < 1e-3, "point {k}: {now:?}, made as {was:?}");
        }
        // With a handle at the new border point shortened since, the two edges no longer make one
        // curve: the merged edge is straight rather than grown past its ends.
        let mut m = made.clone();
        let i = m.add_lines_at(Point::new(200.0, 330.0), 0.0).unwrap();
        let top = m.idx(0, 1);
        m.points[top].handles[H_LEFT] *= 1e-4;
        assert!(m.remove_point_lines(i));
        let (a, b) = (m.points[0].p, m.points[1].p);
        assert!((m.points[0].handles[H_RIGHT] - (b - a) / 3.0).hypot() < 1e-9, "{:?}", m.points[0].handles);
        // A rectangle's mesh keeps straight edges with handles a third of the way along.
        let m = GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 60.0)), 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        let e = m.edge_u(0, 0);
        assert!(e.p1.distance(Point::new(30.0, 0.0)) < 1e-6 && e.p2.distance(Point::new(60.0, 0.0)) < 1e-6, "{e:?}");
    }

    /// The polylines of `bp` flattened to 0.01 pt.
    fn flattened(bp: &BezPath) -> Vec<Vec<Point>> {
        let mut out: Vec<Vec<Point>> = vec![];
        craft_geom::kurbo::flatten(bp.iter(), 0.01, |el| match el {
            craft_geom::PathEl::MoveTo(p) => out.push(vec![p]),
            craft_geom::PathEl::LineTo(p) => out.last_mut().into_iter().for_each(|v| v.push(p)),
            craft_geom::PathEl::ClosePath => out.last_mut().into_iter().for_each(|v| v.push(v[0])),
            _ => {}
        });
        out
    }

    /// The distance from `p` to the nearest of `lines`.
    fn off_lines(lines: &[Vec<Point>], p: Point) -> f64 {
        lines
            .iter()
            .flat_map(|v| v.windows(2))
            .map(|w| {
                let d = w[1] - w[0];
                let t = if d.hypot2() > 0.0 { ((p - w[0]).dot(d) / d.hypot2()).clamp(0.0, 1.0) } else { 0.0 };
                p.distance(w[0] + d * t)
            })
            .fold(f64::INFINITY, f64::min)
    }

    /// How far apart the border of `m` and the outline of `path` are, in points: the larger of the
    /// farthest a point of either lies from the other.
    fn mesh_border_off_path(m: &GradientMesh, path: &PathData) -> f64 {
        let (border, outline) = (flattened(&m.outline().to_bezpath()), flattened(&path.to_bezpath()));
        let one = border.iter().flatten().map(|p| off_lines(&outline, *p)).fold(0.0, f64::max);
        let other = outline.iter().flatten().map(|p| off_lines(&border, *p)).fold(0.0, f64::max);
        one.max(other)
    }

    /// #2752: a gradient mesh keeps the exact outline of the path it is made from, sharp corners
    /// included, whether made by Create Gradient Mesh (1×1 and 4×4) or by a Mesh tool click at a
    /// point inside. Before, the border of each mesh was one cubic per edge between four corners
    /// near the bounding box's: up to 49 pt off a five-point star, 54 pt off a notched rectangle.
    #[test]
    fn a_mesh_keeps_the_outline_of_every_shape() {
        const OFF: f64 = 0.1;
        let poly = |pts: &[(f64, f64)]| PathData::single(SubPath::polyline(&pts.iter().map(|&(x, y)| Point::new(x, y)).collect::<Vec<_>>(), true));
        let curves = |start: (f64, f64), cubics: &[[(f64, f64); 3]]| {
            let mut bp = BezPath::new();
            bp.move_to(start);
            for [a, b, c] in cubics {
                bp.curve_to(*a, *b, *c);
            }
            bp.close_path();
            PathData::from_bezpath(&bp)
        };
        let box_ = Rect::new(100.0, 100.0, 500.0, 400.0);
        let heart = curves(
            (300.0, 400.0),
            &[
                [(200.0, 320.0), (100.0, 250.0), (100.0, 170.0)],
                [(100.0, 100.0), (180.0, 70.0), (230.0, 90.0)],
                [(270.0, 105.0), (290.0, 130.0), (300.0, 150.0)],
                [(310.0, 130.0), (330.0, 105.0), (370.0, 90.0)],
                [(420.0, 70.0), (500.0, 100.0), (500.0, 170.0)],
                [(500.0, 250.0), (400.0, 320.0), (300.0, 400.0)],
            ],
        );
        let teardrop = curves(
            (300.0, 100.0),
            &[
                [(350.0, 200.0), (420.0, 250.0), (420.0, 320.0)],
                [(420.0, 386.0), (366.0, 440.0), (300.0, 440.0)],
                [(234.0, 440.0), (180.0, 386.0), (180.0, 320.0)],
                [(180.0, 250.0), (250.0, 200.0), (300.0, 100.0)],
            ],
        );
        let shapes: [(&str, PathData, Point); 14] = [
            ("rectangle", shapes::rectangle(box_), Point::new(260.0, 230.0)),
            ("rotated rectangle", shapes::rectangle(box_).transformed(Affine::rotate_about(0.5, box_.center())), Point::new(280.0, 240.0)),
            ("triangle", poly(&[(300.0, 100.0), (500.0, 400.0), (100.0, 400.0)]), Point::new(300.0, 320.0)),
            ("five-point star", shapes::star(Point::new(300.0, 300.0), 200.0, 80.0, 5, 0.0), Point::new(300.0, 300.0)),
            ("twelve-point star", shapes::star(Point::new(300.0, 300.0), 200.0, 140.0, 12, 0.0), Point::new(300.0, 300.0)),
            (
                "L-shape",
                poly(&[(100.0, 100.0), (200.0, 100.0), (200.0, 300.0), (400.0, 300.0), (400.0, 400.0), (100.0, 400.0)]),
                Point::new(150.0, 350.0),
            ),
            ("rounded rectangle", shapes::rounded_rectangle(box_, 40.0), Point::new(260.0, 230.0)),
            ("heart", heart, Point::new(300.0, 250.0)),
            ("teardrop", teardrop, Point::new(300.0, 330.0)),
            ("ellipse", shapes::ellipse(box_), Point::new(200.0, 330.0)),
            ("thin rectangle", shapes::rectangle(Rect::new(100.0, 100.0, 500.0, 110.0)), Point::new(260.0, 104.0)),
            (
                "notched rectangle",
                poly(&[(100.0, 100.0), (250.0, 100.0), (300.0, 200.0), (350.0, 100.0), (500.0, 100.0), (500.0, 400.0), (100.0, 400.0)]),
                Point::new(260.0, 300.0),
            ),
            // A notch shorter than the steps along the outline an edge is checked at, and deeper
            // than the tolerance.
            (
                "rectangle with a tiny notch",
                poly(&[(100.0, 100.0), (301.1, 100.0), (301.2, 100.3), (301.3, 100.0), (500.0, 100.0), (500.0, 400.0), (100.0, 400.0)]),
                Point::new(260.0, 300.0),
            ),
            // An outline that crosses itself, whose two lobes' areas cancel.
            ("bow tie", poly(&[(100.0, 100.0), (500.0, 400.0), (500.0, 100.0), (100.0, 400.0)]), Point::new(150.0, 250.0)),
        ];
        // Every shape and way of making the mesh is checked, and all that stray are named.
        let mut strays = vec![];
        for (name, path, click) in shapes {
            for (rows, cols) in [(1, 1), (4, 4)] {
                let m = GradientMesh::for_path(&path, rows, cols, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
                let off = mesh_border_off_path(&m, &path);
                if off >= OFF {
                    strays.push(format!("{name}, {rows}×{cols}: border {off:.2} pt off the outline"));
                }
            }
            let mut m = GradientMesh::for_path(&path, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
            assert!(m.add_lines_at(click, 0.0).is_some(), "{name}: the click at {click:?} is outside the mesh");
            let off = mesh_border_off_path(&m, &path);
            if off >= OFF {
                strays.push(format!("{name}, Mesh tool click: border {off:.2} pt off the outline"));
            }
        }
        assert!(strays.is_empty(), "{strays:#?}");
    }

    /// The lines a mesh takes to keep a path's outline are as few as do it: a rectangle's and an
    /// ellipse's meshes keep the rows and columns asked for, and a star's 1×1 mesh takes lines
    /// through its points, at most one each way per anchor. Paths without an outline to follow
    /// still give a mesh (an open path closes straight; a line there and back maps onto its box),
    /// and a point that isn't finite gives none.
    #[test]
    fn a_mesh_takes_lines_only_where_the_outline_needs_them() {
        let box_ = Rect::new(100.0, 100.0, 500.0, 400.0);
        for path in [shapes::rectangle(box_), shapes::ellipse(box_)] {
            for (rows, cols) in [(1, 1), (4, 4), (2, 5)] {
                let m = GradientMesh::for_path(&path, rows, cols, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
                assert_eq!((m.rows, m.cols), (rows, cols));
            }
        }
        let star = shapes::star(Point::new(300.0, 300.0), 200.0, 80.0, 5, 0.0);
        let m = GradientMesh::for_path(&star, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        assert!(m.rows > 1 && m.cols > 1 && m.rows <= 10 && m.cols <= 10 && m.is_valid(), "{}×{}", m.rows, m.cols);
        // Every anchor of the star is a point of the mesh.
        for a in &star.subpaths[0].anchors {
            assert!(m.points.iter().any(|q| q.p.distance(a.p) < 1e-6), "{:?} is not a mesh point", a.p);
        }
        // An open path closes with a straight segment.
        let open = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 80.0)], false));
        let m = GradientMesh::for_path(&open, 2, 2, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        let closed = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 80.0)], true));
        assert!(mesh_border_off_path(&m, &closed) < 0.1);
        // A line there and back.
        let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(100.0, 50.0)], true));
        let m = GradientMesh::for_path(&line, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        assert!(m.is_valid() && m.points.iter().all(|q| q.p.is_finite()));
        let mut nan = shapes::rectangle(box_);
        nan.subpaths[0].anchors[1].p.x = f64::NAN;
        assert!(GradientMesh::for_path(&nan, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).is_none());
        // A path of many anchors stays within the line limit and keeps its outline.
        let many = shapes::star(Point::new(300.0, 300.0), 200.0, 190.0, 400, 0.0);
        let m = GradientMesh::for_path(&many, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        assert!(m.is_valid() && m.rows as usize <= mesh::MAX_BORDER_LINES && m.cols as usize <= mesh::MAX_BORDER_LINES, "{}×{}", m.rows, m.cols);
    }

    #[test]
    fn mesh_insert_and_remove_lines() {
        let mut m =
            GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        let i = m.add_lines_at(Point::new(30.0, 60.0), 0.0).unwrap();
        assert_eq!((m.rows, m.cols), (2, 2));
        assert!(m.points[i].p.distance(Point::new(30.0, 60.0)) < 0.5, "{:?}", m.points[i].p);
        assert!(m.remove_point_lines(i));
        assert_eq!((m.rows, m.cols), (1, 1));
    }

    /// The lines through several points go together, next to each other or not, and the curves they
    /// crossed come back as they were before the lines. A corner has no line, an edge point one.
    #[test]
    fn mesh_lines_through_several_points_are_removed_together() {
        use std::collections::BTreeSet;
        let e = shapes::ellipse(Rect::new(100.0, 100.0, 500.0, 400.0));
        let made = GradientMesh::for_path(&e, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        let mut lined = made.clone();
        for p in [Point::new(200.0, 330.0), Point::new(260.0, 250.0), Point::new(380.0, 180.0)] {
            lined.add_lines_at(p, 0.0).unwrap();
        }
        assert_eq!((lined.rows, lined.cols), (4, 4));
        let mut m = lined.clone();
        let all = [m.idx(0, 0), m.idx(1, 1), m.idx(2, 2), m.idx(3, 3)];
        assert!(m.remove_lines_through(&BTreeSet::from(all)));
        assert_eq!((m.rows, m.cols, m.points.len()), (1, 1, 4));
        for (k, (now, was)) in m.points.iter().zip(&made.points).enumerate() {
            let moved = now.handles.iter().zip(&was.handles).map(|(a, b)| (*a - *b).hypot()).fold(0.0, f64::max);
            assert!(now.p.distance(was.p) < 1e-6 && moved < 1e-2, "point {k}: {now:?}, made as {was:?}");
        }
        // Columns 1 and 3 by points of the top and bottom edges: every row stays.
        let mut m = lined.clone();
        assert!(m.remove_lines_through(&BTreeSet::from([m.idx(0, 1), m.idx(4, 3)])));
        assert_eq!((m.rows, m.cols), (4, 2));
        assert_eq!(m.points[m.idx(2, 1)].p, lined.points[lined.idx(2, 2)].p);
        for points in [vec![], vec![lined.idx(0, 0), lined.idx(4, 4)], vec![lined.idx(1, 1), lined.points.len()]] {
            let mut m = lined.clone();
            assert!(!m.remove_lines_through(&points.iter().copied().collect()), "{points:?}");
            assert_eq!(m, lined);
        }
    }

    #[test]
    fn removing_adjacent_mesh_lines_preserves_unevenly_split_edges() {
        use std::collections::BTreeSet;

        let rect = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        for horizontal in [true, false] {
            let mut mesh = GradientMesh::for_path(&rect, 1, 1, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
            let (end, ahead, back, handle) = if horizontal {
                (mesh.idx(0, 1), H_RIGHT, H_LEFT, Vec2::new(0.0, 100.0))
            } else {
                (mesh.idx(1, 0), H_DOWN, H_UP, Vec2::new(100.0, 0.0))
            };
            mesh.points[0].handles[ahead] = handle;
            mesh.points[end].handles[back] = handle;
            let removed = if horizontal {
                mesh.insert_col(0, 0.7);
                mesh.insert_col(1, 0.97);
                [mesh.idx(0, 1), mesh.idx(0, 2)]
            } else {
                mesh.insert_row(0, 0.7);
                mesh.insert_row(1, 0.97);
                [mesh.idx(1, 0), mesh.idx(2, 0)]
            };
            let mut edited = mesh.clone();
            edited.points[removed[0]].handles[back] += Vec2::new(11.0, -9.0);
            let removed = BTreeSet::from(removed);
            assert!(mesh.remove_lines_through(&removed));
            assert_eq!((mesh.rows, mesh.cols), (1, 1));
            assert!((mesh.points[0].handles[ahead] - handle).hypot() < 1e-6);
            assert!((mesh.points[end].handles[back] - handle).hypot() < 1e-6);
            assert!(edited.remove_lines_through(&removed));
            let chord = (edited.points[end].p - edited.points[0].p) / 3.0;
            assert_eq!(edited.points[0].handles[ahead], chord);
            assert_eq!(edited.points[end].handles[back], -chord);
        }
    }

    /// A point outside the mesh within the tolerance locates the nearest point of its edge.
    #[test]
    fn mesh_locate_within_reaches_the_edge() {
        let m = GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), 2, 2, Color::BLACK, MeshAppearance::Flat, 0.0).unwrap();
        let p = Point::new(102.0, 30.0);
        assert_eq!(m.locate(p), None);
        assert_eq!(m.locate_within(p, 1.0), None);
        let (r, c, u, v) = m.locate_within(p, 3.0).unwrap();
        assert_eq!((r, c), (0, 1));
        assert_eq!(u, 1.0, "on the right edge");
        let q = m.eval(r, c, u, v);
        assert!(q.distance(Point::new(100.0, 30.0)) < 1e-6, "{q:?}");
        assert_eq!(m.locate_within(Point::new(30.0, 60.0), 3.0), m.locate(Point::new(30.0, 60.0)));
    }

    /// A point on a mesh's outline locates on the edge it lies on, on all four sides alike, with no
    /// tolerance; a point just outside does not, and a tolerance reaches only as far as it says.
    /// A point that isn't finite locates nowhere.
    #[test]
    fn mesh_locate_takes_a_point_on_any_side_of_the_outline() {
        for (rows, cols) in [(1, 1), (2, 3)] {
            let m =
                GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), rows, cols, Color::BLACK, MeshAppearance::Flat, 0.0)
                    .unwrap();
            let sides = [
                ("top", Point::new(30.0, 0.0), Vec2::new(0.0, -0.01)),
                ("bottom", Point::new(30.0, 100.0), Vec2::new(0.0, 0.01)),
                ("left", Point::new(0.0, 70.0), Vec2::new(-0.01, 0.0)),
                ("right", Point::new(100.0, 70.0), Vec2::new(0.01, 0.0)),
            ];
            for (side, p, out) in sides {
                let (r, c, u, v) = m.locate(p).unwrap_or_else(|| panic!("{rows}×{cols} {side}: {p:?} is not located"));
                assert!(r < m.rows as usize && c < m.cols as usize && (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v), "{side}");
                assert!(m.eval(r, c, u, v).distance(p) < 1e-3, "{rows}×{cols} {side}: {:?}", m.eval(r, c, u, v));
                let mut e = m.clone();
                assert!(e.add_lines_at(p, 0.0).is_some(), "{rows}×{cols} {side}: no line at {p:?}");
                assert_eq!(m.locate(p + out), None, "{rows}×{cols} {side}: just outside");
                assert_eq!(m.locate_within(p + out * 100.0, 0.5), None, "{rows}×{cols} {side}: past the tolerance");
                assert!(m.locate_within(p + out * 100.0, 1.5).is_some(), "{rows}×{cols} {side}: within the tolerance");
            }
            for p in [Point::new(f64::NAN, 0.0), Point::new(30.0, f64::INFINITY)] {
                assert_eq!(m.locate_within(p, f64::INFINITY), None, "{p:?}");
            }
        }
    }

    /// Corners all in CMYK mix in CMYK (the inks halfway), not in RGB.
    #[test]
    fn a_cmyk_mesh_mixes_its_inks() {
        let cyan = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
        let mut m = GradientMesh::for_path(&shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), 1, 1, cyan, MeshAppearance::Flat, 0.0).unwrap();
        m.points[0].color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 };
        let (c, op) = m.color_at(0, 0, 0.0, 0.0);
        assert_eq!((c, op), (Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 }, 1.0));
        let Color::Cmyk { c, k, .. } = m.color_at(0, 0, 0.5, 0.5).0 else { panic!("mixed out of CMYK") };
        assert!((c - 0.75).abs() < 1e-6 && (k - 0.25).abs() < 1e-6, "{c} {k}");
        // A corner in another space mixes them all in RGB.
        m.points[1].color = Color::rgb(1.0, 0.0, 0.0);
        assert!(matches!(m.color_at(0, 0, 0.5, 0.5).0, Color::Rgb { .. }));
    }

    /// Under a working RGB space other than sRGB, a mesh that mixes in display RGB shows the mix of
    /// the colors its corners show, and corners of one color keep that color, one the display can't
    /// show too.
    #[test]
    fn an_rgb_mesh_shows_the_mix_of_its_corners_under_a_wide_working_space() {
        use vectorcraft_color::cms;
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let (a, b) = (Color::rgb(0.5, 0.3, 0.4), Color::lab(70.0, -20.0, 30.0));
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
            let mut m = GradientMesh::for_path(&square, 1, 1, a, MeshAppearance::Flat, 0.0).unwrap();
            m.points[0].color = b;
            let (shown, other) = (a.to_rgb(), b.to_rgb());
            let want = [0, 1, 2].map(|i| shown[i] * 0.75 + other[i] * 0.25);
            let got = m.color_at(0, 0, 0.5, 0.5).0.to_rgb();
            assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1.0 / 255.0), "{got:?}, not {want:?}");
            let green = Color::rgb(0.0, 1.0, 0.0);
            let mut flat = GradientMesh::for_path(&square, 1, 1, green, MeshAppearance::Flat, 0.0).unwrap();
            assert_eq!(flat.color_at(0, 0, 0.3, 0.6).0, green);
            // At a corner the others don't count.
            flat.points[3].color = a;
            assert_eq!(flat.color_at(0, 0, 0.0, 0.0).0, green);
        });
    }

    /// #3232: the Appearance highlight lightens each point towards white in its own model, so a
    /// CMYK mesh stays CMYK (K shrinks with the other inks) and a grey one stays grey.
    #[test]
    fn mesh_highlight_keeps_each_points_model() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let ink = Color::Cmyk { c: 0.0, m: 0.4, y: 0.6, k: 0.1 };
        let m = GradientMesh::for_path(&square, 2, 2, ink, MeshAppearance::ToCenter, 50.0).unwrap();
        assert_eq!(m.points[0].color, ink, "corners stay");
        let centre = m.points[m.idx(1, 1)].color;
        let Color::Cmyk { c, m: mg, y, k } = centre else { panic!("{centre:?}") };
        assert!(c.abs() < 1e-6 && (mg - 0.2).abs() < 1e-6 && (y - 0.3).abs() < 1e-6 && (k - 0.05).abs() < 1e-6, "{c} {mg} {y} {k}");
        assert!(matches!(m.color_at(0, 0, 0.5, 0.5).0, Color::Cmyk { .. }), "patches mix in CMYK");
        let m = GradientMesh::for_path(&square, 2, 2, Color::gray(0.8), MeshAppearance::ToEdge, 100.0).unwrap();
        assert_eq!((m.points[0].color, m.points[m.idx(1, 1)].color), (Color::gray(0.0), Color::gray(0.8)));
        // RGB lightens in RGB as before.
        let m = GradientMesh::for_path(&square, 2, 2, Color::rgb(1.0, 0.0, 0.0), MeshAppearance::ToCenter, 100.0).unwrap();
        assert_eq!(m.points[m.idx(1, 1)].color.to_hex(), "#ffffff");
    }

    /// A mesh of a swatch's tint keeps the link: the highlight lightens it to a lighter tint, a new
    /// line's points and the flat pieces take the tint between their corners, and a corner linked
    /// to another swatch (unlike a paper white one) leaves them unlinked.
    #[test]
    fn a_mesh_of_a_swatch_tint_keeps_its_link() {
        let ink = Color::cmyk(0.0, 0.5, 1.0, 0.0);
        let linked = |name: &str, tint: f32| Paint::Solid { color: ink.tinted(tint), swatch: Some(name.into()), tint };
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mesh = |n, app| GradientMesh::for_path_painted(&square, n, n, &linked("Spot", 0.4), app, 50.0).unwrap();
        let m = mesh(2, MeshAppearance::ToCenter);
        assert_eq!(m.points[0].paint(), linked("Spot", 0.4));
        let centre = &m.points[m.idx(1, 1)];
        assert_eq!(centre.swatch.as_deref(), Some("Spot"));
        assert!((centre.tint - 0.2).abs() < 1e-6, "{}", centre.tint);

        let mut m = mesh(1, MeshAppearance::Flat);
        m.points[1].set_paint(&linked("Spot", 0.8));
        m.points[3].set_paint(&Paint::solid(Color::WHITE));
        let halfway = |m: &GradientMesh| match m.paint_at(0, 0, 0.5, 0.5).0 {
            Paint::Solid { swatch, tint, .. } => (swatch, tint),
            p => panic!("{p:?}"),
        };
        let (swatch, tint) = halfway(&m);
        assert_eq!(swatch.as_deref(), Some("Spot"));
        assert!((tint - 0.4).abs() < 1e-6, "{tint}");
        let mut split = m.clone();
        let i = split.add_lines_at(Point::new(50.0, 50.0), 0.0).unwrap();
        assert_eq!(split.points[i].swatch.as_deref(), Some("Spot"));
        assert!((split.points[i].tint - 0.4).abs() < 1e-6, "{}", split.points[i].tint);
        for n in [1, 4] {
            assert!(m.pieces(n).iter().all(|q| matches!(&q.paint, Paint::Solid { swatch: Some(s), .. } if s == "Spot")), "{n}");
        }

        // A Lab swatch's tints mix in Lab.
        let lab = Color::Lab { l: 60.0, a: 40.0, b: -20.0 };
        let mut l = mesh(1, MeshAppearance::Flat);
        for (q, tint) in l.points.iter_mut().zip([1.0, 0.0, 0.5, 0.5]) {
            q.set_paint(&Paint::Solid { color: lab.tinted(tint), swatch: Some("Lab".into()), tint });
        }
        let (color, _) = l.color_at(0, 0, 0.5, 0.5);
        let Paint::Solid { color: mixed @ Color::Lab { l, a, b }, tint, .. } = l.paint_at(0, 0, 0.5, 0.5).0 else { panic!("mixed out of Lab") };
        assert_eq!(color, mixed);
        assert!((l - 80.0).abs() < 1e-3 && (a - 20.0).abs() < 1e-3 && (b + 10.0).abs() < 1e-3 && (tint - 0.5).abs() < 1e-6, "{l} {a} {b} {tint}");

        m.points[2].set_paint(&linked("Other", 1.0));
        assert_eq!(halfway(&m), (None, 1.0));
    }

    /// White ink still has a printable tint ramp, even though its preview is uniform.
    #[test]
    fn mesh_pieces_keep_a_white_inks_tint_ramp() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let linked = |tint| Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 0.0), swatch: Some("White ink".into()), tint };
        let mut m = GradientMesh::for_path_painted(&square, 1, 1, &linked(0.5), MeshAppearance::Flat, 0.0).unwrap();
        assert_eq!(m.pieces(8).len(), 1, "uniform ink can join");
        for (p, tint) in m.points.iter_mut().zip([0.0, 1.0, 0.0, 1.0]) {
            p.set_paint(&linked(tint));
        }
        let pieces = m.pieces(8);
        let tints: Vec<_> = pieces
            .iter()
            .map(|p| match &p.paint {
                Paint::Solid { swatch: Some(name), tint, .. } if name == "White ink" => *tint,
                p => panic!("lost ink: {p:?}"),
            })
            .collect();
        assert!(tints.iter().any(|t| *t < 0.2) && tints.iter().any(|t| *t > 0.8), "{tints:?}");
        m.points.pop();
        assert!(m.pieces(8).is_empty(), "invalid meshes produce no pieces");
    }

    /// A limit that the pieces fit gives them all, and one below their number, or below the number
    /// of patches, gives none.
    #[test]
    fn mesh_pieces_within_a_limit_are_all_of_them_or_none() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut m = GradientMesh::for_path(&square, 1, 2, Color::rgb(1.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
        m.points[0].color = Color::rgb(0.0, 0.0, 1.0);
        let all = m.pieces(8);
        assert!(all.len() > 2, "one patch keeps its quads");
        assert_eq!(m.pieces_within(8, all.len()), Some(all.clone()));
        for most in [all.len() - 1, 2, 1, 0] {
            assert_eq!(m.pieces_within(8, most), None, "{most}");
        }
        m.points.pop();
        assert_eq!(m.pieces_within(8, 0), Some(vec![]), "a damaged mesh has no pieces");
    }

    #[test]
    fn opaque_mesh_pieces_overlap_across_patches_without_changing_paint() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut m = GradientMesh::for_path(&square, 1, 2, Color::rgb(1.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
        for row in 0..=1 {
            let i = m.idx(row, 0);
            m.points[i].color = Color::rgb(0.0, 0.0, 1.0);
        }
        let plain = m.pieces(8);
        let overlapping = m.overlapping_pieces(8);
        assert_eq!(plain.len(), overlapping.len());
        for (a, b) in plain.iter().zip(&overlapping) {
            assert_eq!((a.patch, &a.paint, a.opacity), (b.patch, &b.paint, b.opacity));
        }
        let bounds = |p: &MeshPiece| p.pts.iter().copied().fold(Rect::from_points(p.pts[0], p.pts[0]), |r, pt| r.union_pt(pt));
        let (first, extended) = (bounds(&plain[0]), bounds(&overlapping[0]));
        assert!(extended.x1 > first.x1 && extended.y1 > first.y1);
        let patch_end = plain.iter().position(|p| p.patch == (0, 1)).unwrap() - 1;
        assert!(bounds(&overlapping[patch_end]).x1 > bounds(&plain[patch_end]).x1);
        let mesh = m.bounds().unwrap().inflate(1e-9, 1e-9);
        assert!(overlapping.iter().flat_map(|p| &p.pts).all(|p| mesh.contains(*p)));
    }

    /// A fold between two patches: the piece on its near side does not reach across it.
    #[test]
    fn an_opaque_mesh_piece_keeps_its_outline_at_a_fold() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut m = GradientMesh::for_path(&square, 1, 2, Color::rgb(1.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
        let (flat, flat_reach) = (m.pieces(8), m.overlapping_pieces(8));
        assert_ne!(flat[0].pts, flat_reach[0].pts, "without a fold the first patch reaches under the second");
        // The right side of the second patch moves left of its first, so that patch turns the other way.
        for row in 0..=1 {
            let i = m.idx(row, 2);
            m.points[i].p.x -= 80.0;
            for h in &mut m.points[i].handles {
                h.x = -h.x;
            }
            let i = m.idx(row, 1);
            for h in &mut m.points[i].handles {
                h.x = -h.x.abs();
            }
        }
        let (plain, reach) = (m.pieces(8), m.overlapping_pieces(8));
        let first = plain.iter().position(|p| p.patch == (0, 1)).unwrap() - 1;
        assert_eq!(plain[first].pts, reach[first].pts);
    }

    /// One quad per patch, the second crossing itself with more area on the first one's side.
    #[test]
    fn an_opaque_mesh_piece_does_not_reach_over_a_quad_that_crosses_itself() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0));
        let mut m = GradientMesh::for_path(&square, 1, 2, Color::rgb(1.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
        assert_ne!(m.pieces(1)[0].pts, m.overlapping_pieces(1)[0].pts);
        let (middle, corner) = (m.points[m.idx(1, 1)].p, m.idx(1, 2));
        m.points[corner].p.x = middle.x - 30.0;
        assert_eq!(m.pieces(1)[0].pts, m.overlapping_pieces(1)[0].pts);
    }

    #[test]
    fn a_see_through_mesh_point_keeps_the_plain_piece_outlines() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut m = GradientMesh::for_path(&square, 1, 2, Color::rgb(1.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
        m.points[0].opacity = 0.5;
        let plain = m.pieces(8);
        assert!(plain.len() > 2);
        assert_eq!(m.overlapping_pieces(8), plain);
    }

    /// Ink-loss provenance belongs to each patch, follows geometry, and is never saved.
    #[test]
    fn mesh_piece_ink_sources_follow_their_patch_only_during_export() {
        let ink = Color::cmyk(0.0, 0.5, 1.0, 0.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 100.0));
        let mut m = GradientMesh::for_path(&square, 1, 3, Color::cmyk(1.0, 0.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
        for r in 0..=1 {
            let i = m.idx(r, 3);
            m.points[i].set_paint(&Paint::Solid { color: ink, swatch: Some("Ink".into()), tint: 1.0 });
        }
        let plain = mesh_quad_nodes(&m, 8);
        assert!(!plain.is_empty());
        assert!(plain.iter().all(|n| n.extras().mesh_ink_sources.is_none()));
        let inks_only = crate::symbol_overrides::with_source_inks(|| mesh_quad_nodes(&m, 8));
        assert!(!inks_only.is_empty());
        assert!(inks_only.iter().all(|n| n.appearance.fill().unwrap().mesh_source.is_none()));
        let tracked = crate::with_mesh_sources(|| crate::symbol_overrides::with_source_inks(|| mesh_quad_nodes(&m, 8)));
        // Each piece names the mesh, and the mesh the colors of its pieces, until a piece is recolored.
        let source = |n: &Node, recolor: Option<Paint>| match n.appearance.items.as_slice() {
            [AppearanceItem::Fill(f)] => f.mesh_source.as_ref()?.of(recolor.as_ref().unwrap_or(&f.paint)).cloned(),
            items => panic!("one fill: {items:?}"),
        };
        let cut = source(&tracked[0], None).unwrap();
        assert_eq!(cut.mesh, m);
        for n in &tracked {
            assert!(source(n, None).is_some_and(|other| Arc::ptr_eq(&other, &cut)), "one mesh for all pieces");
            let color = n.appearance.fill().unwrap().paint.color().unwrap();
            assert!(cut.colors().iter().any(|(own, _)| *own == color), "{color:?}");
            assert!(source(n, Some(Paint::solid(Color::BLACK))).is_none());
        }
        assert!(source(&plain[0], None).is_none());
        let uses_ink = |n: &Node| n.extras().mesh_ink_sources.as_ref().is_some_and(|s| s.iter().any(|(_, name)| name.as_deref() == Some("Ink")));
        assert!(tracked.iter().any(uses_ink));
        let process: Vec<_> = tracked.iter().filter(|n| n.geometric_bounds().unwrap().x1 <= 200.0).collect();
        assert!(!process.is_empty());
        assert!(process.iter().all(|n| n.extras().mesh_ink_sources.is_none()), "unlinked patches have no other patch's ink");
        let mut piece = tracked.iter().find(|n| uses_ink(n)).unwrap().clone();
        piece.transform(Affine::translate((50.0, 0.0)), false);
        assert!(uses_ink(&piece), "geometry keeps the diagnostic source");
        let saved = serde_json::to_value(&piece).unwrap();
        assert!(saved.get("mesh_ink_sources").is_none(), "diagnostic sources are not written");
        let back: Node = serde_json::from_value(saved).unwrap();
        assert!(!uses_ink(&back), "saved art has no export diagnostics");
        for p in &mut m.points {
            p.tint = 0.0;
        }
        let zero = crate::symbol_overrides::with_source_inks(|| mesh_quad_nodes(&m, 8));
        assert!(!zero.is_empty());
        assert!(zero.iter().all(|n| n.extras().mesh_ink_sources.is_none()), "zero tint loses no ink");
        m.points.pop();
        assert!(crate::symbol_overrides::with_source_inks(|| mesh_quad_nodes(&m, 8)).is_empty(), "malformed meshes have no sources");
    }

    /// Pieces recolored with their mesh name it in its new colors. One that had another color before does not.
    #[test]
    fn recolored_mesh_pieces_name_their_mesh_in_its_new_colors() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut m = GradientMesh::for_path(&square, 1, 2, Color::WHITE, MeshAppearance::Flat, 0.0).unwrap();
        m.points[0].color = Color::BLACK;
        let mut pieces = crate::with_mesh_sources(|| mesh_quad_nodes(&m, 8));
        assert!(pieces.len() > 2);
        pieces[0].appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let mut art = Node::group(NodeId(0), pieces.into_iter().map(Arc::new).collect());
        crate::recolor_with_mesh_sources(&mut art, |n| {
            crate::inks::visit_node_colors(n, &mut |c, _, _, _| {
                let Color::Rgb { r, .. } = *c else { panic!("{c:?} is no RGB color") };
                *c = Color::gray(1.0 - r);
            });
        });
        let source = |n: &Node| {
            let fill = n.appearance.fill().unwrap();
            fill.mesh_source.as_ref().and_then(|s| s.of(&fill.paint)).cloned()
        };
        let (first, others) = art.children().unwrap().split_first().unwrap();
        assert!(source(first).is_none());
        let cut = source(&others[0]).unwrap();
        let colors: Vec<Color> = cut.mesh.points.iter().map(|p| p.color).collect();
        assert_eq!((colors[0], &colors[1..]), (Color::gray(1.0), &[Color::gray(0.0); 5][..]));
        for n in others {
            assert!(source(n).is_some_and(|other| Arc::ptr_eq(&other, &cut)), "one mesh for all pieces");
            let color = n.appearance.fill().unwrap().paint.color().unwrap();
            assert!(cut.colors().iter().any(|(own, _)| *own == color), "{color:?}");
        }
    }

    /// The pieces of a patch keep its corners and how much of each they show, during a separation and
    /// for swatches with a plate only. Two inks of one color are told apart, and nothing is saved.
    #[test]
    fn mesh_pieces_keep_the_inks_they_mix_during_a_separation() {
        let ink = Color::cmyk(0.0, 0.5, 1.0, 0.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let mut m = GradientMesh::for_path(&square, 1, 1, ink, MeshAppearance::Flat, 0.0).unwrap();
        for (c, name) in ["Gold", "Rust"].into_iter().enumerate() {
            for r in 0..=1 {
                let i = m.idx(r, c);
                m.points[i].set_paint(&Paint::Solid { color: ink, swatch: Some(name.into()), tint: 1.0 });
            }
        }
        let fill = |n: &Node| match n.appearance.items.as_slice() {
            [AppearanceItem::Fill(f)] => f.clone(),
            items => panic!("one fill: {items:?}"),
        };
        let plain = mesh_quad_nodes(&m, 8);
        assert_eq!(plain.len(), 1, "one color, one piece");
        assert!(fill(&plain[0]).mesh_inks.is_none());
        let converted = crate::with_mesh_inks(|_| false, || mesh_quad_nodes(&m, 8));
        assert!(converted.len() == 1 && fill(&converted[0]).mesh_inks.is_none(), "no swatch has a plate");

        let kept = crate::with_mesh_inks(|name| name == "Gold", || mesh_quad_nodes(&m, 8));
        assert_eq!(kept.len(), 64, "the tint of Gold changes over the patch");
        let gold: Vec<f32> = kept
            .iter()
            .map(|n| {
                let f = fill(n);
                let inks = f.mesh_inks.as_ref().unwrap();
                let (corners, weights) = inks.of(&f.paint).unwrap();
                assert!((weights.iter().sum::<f32>() - 1.0).abs() < 1e-6, "{weights:?}");
                assert!(inks.of(&Paint::solid(Color::BLACK)).is_none(), "a recolored piece has other inks");
                corners.iter().zip(weights).filter(|((_, name, _), _)| name.as_deref() == Some("Gold")).map(|(_, w)| w).sum()
            })
            .collect();
        for (i, share) in gold.iter().enumerate() {
            let want = 1.0 - ((i % 8) as f32 + 0.5) / 8.0;
            assert!((share - want).abs() < 1e-6, "piece {i}: {share}, not {want}");
        }
        let saved = serde_json::to_string(&kept[0]).unwrap();
        assert!(!saved.contains("Gold"), "{saved}");
        assert_eq!(mesh_quad_nodes(&m, 8), plain, "nothing is kept after the separation");
    }

    /// Alt-clicking a point of a mesh from a file with fewer points than its rows and columns need
    /// deletes nothing (it indexed past the points, a panic).
    #[test]
    fn mesh_lines_of_a_malformed_mesh_stay() {
        let point = |i: u32| MeshPoint::new(Point::new(f64::from(i), 0.0), Color::BLACK, 1.0, [Vec2::ZERO; 4]);
        // An interior row's point and an interior column's point, each with 3 of the 6 points.
        for (rows, cols, index) in [(2, 1, 2), (1, 2, 1)] {
            let mut m = GradientMesh { rows, cols, points: (0..3).map(point).collect() };
            let before = m.clone();
            assert!(!m.remove_point_lines(index), "{rows}×{cols}, point {index}");
            assert_eq!(m, before);
        }
    }

    /// The pieces of a mesh-warped image make a knockout group, each knocking out its triangle
    /// (clipping path or opacity mask art); the group keeps the image's transparency.
    #[test]
    fn mesh_warp_image_pieces_knock_out_by_their_triangles() {
        let im = crate::ImageObject {
            key: "pic".into(),
            width: 4,
            height: 4,
            xf: Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
        n.opacity = 0.5;
        n.blend = crate::color::BlendMode::Multiply;
        let same = |p: Point| p;
        for masked in [false, true] {
            let g = mesh_warp_image(&n, &im, &same, 2, false, masked);
            assert_eq!((g.knockout, g.opacity, g.blend, g.isolate), (crate::Knockout::On, 0.5, crate::color::BlendMode::Multiply, false));
            let NodeKind::Group { children, clip: false } = &g.kind else { panic!("a group") };
            assert_eq!(children.len(), 8);
            for c in children {
                assert!(c.extras().warp_piece);
                let outline = c.knockout_outline().unwrap_or_else(|| panic!("masked {masked}: an outline"));
                let NodeKind::Path { path, .. } = &outline.kind else { panic!("a path") };
                assert_eq!(path.anchor_count(), 3);
                assert!(c.knocked_out_outline().is_some_and(|o| Arc::ptr_eq(o, outline)), "masked {masked}");
                // A piece whose opacity and mask define its knockout shape knocks out by its own alpha.
                let mut shaped = (**c).clone();
                shaped.knockout_shape = true;
                assert!(shaped.knockout_outline().is_some() && shaped.knocked_out_outline().is_none(), "masked {masked}");
            }
        }
        // A clip group or masked image that is not a piece knocks out by what it paints.
        let mut plain = mesh_warp_image(&n, &im, &same, 1, false, false);
        let NodeKind::Group { children, .. } = &mut plain.kind else { panic!("a group") };
        let piece = Arc::make_mut(&mut children[0]);
        piece.extras_mut().warp_piece = false;
        assert!(piece.knockout_outline().is_none());
    }

    /// The group of a mesh-warped image's pieces leaves out the image's visible Pathfinder effect,
    /// which does nothing on an image, and keeps the hidden one.
    #[test]
    fn mesh_warp_image_leaves_out_the_images_pathfinder_effect() {
        let im = crate::ImageObject {
            key: "pic".into(),
            width: 4,
            height: 4,
            xf: Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let effect = |id: &str, visible| crate::Effect { id: id.into(), params: serde_json::json!({}), visible };
        let kept = [effect("pathfinder.divide", false), effect("stylize.dropShadow", true)];
        let mut n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
        n.appearance.effects = vec![effect("pathfinder.add", true)];
        n.appearance.effects.extend(kept.clone());
        for masked in [false, true] {
            assert_eq!(mesh_warp_image(&n, &im, &|p| p, 2, false, masked).appearance.effects, kept, "masked {masked}");
        }
    }

    /// A bending map moves the pieces of a mesh-warped image with the pixels at their corners, so that
    /// the pieces still meet. The overlap of a thin, sheared piece reaches across several cells.
    #[test]
    fn moved_warp_pieces_keep_their_corners_where_the_map_takes_them() {
        let next = |p: Point| Point::new(p.x + p.x * p.x / 900.0, p.y + p.x * p.x / 300.0);
        // A Warp effect cuts 10 cells along each side, and an envelope 4 to 16. With 40, the overlap
        // makes a piece about as large as one of 39 cells. With 100, some pieces also have the center
        // of a cell of 97 or 103 cells, and with 128 that of a cell of 131.
        let counts = [4_usize, 10, 11, 16, 40, 100];
        // On the page the image is as large as its pixels, thin and sheared, and so large that the
        // overlap of a piece is half a point. The last two are cut into equilateral pieces, not bent.
        for (xf, bent, counts) in [
            (Affine::IDENTITY, 400.0, &counts[..]),
            (Affine::new([1.0, 0.0, -0.5, 0.001, 0.0, 0.0]), 400.0, &counts[..]),
            (Affine::scale(20.0), 400.0, &counts[..]),
            (Affine::new([20.0, 0.0, -10.0, 10.0 * 3.0_f64.sqrt(), 0.0, 0.0]), f64::INFINITY, &[128][..]),
            (Affine::new([60.0, 0.0, -30.0, 30.0 * 3.0_f64.sqrt(), 0.0, 0.0]), f64::INFINITY, &[100][..]),
        ] {
            let bend = |p: Point| Point::new(p.x, p.y + p.x * p.x / bent);
            let im = crate::ImageObject { key: "pic".into(), width: 400, height: 400, xf, link: None, placement: Default::default(), pixels: None };
            let n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
            // The pieces as they were cut, and scaled out of proportion and in proportion since.
            for since in [Affine::IDENTITY, Affine::scale_non_uniform(3.0, 0.5), Affine::scale(0.1)] {
                for &cells in counts {
                    let mut g = mesh_warp_image(&n, &im, &bend, cells, false, false);
                    g.transform(since, true);
                    let pieces = g.children().unwrap();
                    assert_eq!(pieces.len(), 2 * cells * cells);
                    for (at, piece) in pieces.iter().enumerate() {
                        let mut piece = (**piece).clone();
                        move_warp_piece(&mut piece, &next);
                        let NodeKind::Image(moved) = &piece.children().unwrap()[1].kind else { panic!("an image") };
                        // Two pieces a cell, by rows.
                        let side = 400.0 / cells as f64;
                        let (x, y) = (side * (at / 2 % cells) as f64, side * (at / (2 * cells)) as f64);
                        let corner = if at % 2 == 0 { (side, 0.0) } else { (0.0, side) };
                        for (dx, dy) in [(0.0, 0.0), (side, side), corner] {
                            let p = Point::new(x + dx, y + dy);
                            let want = next(since * bend(xf * p));
                            let got = moved.xf * p;
                            assert!(got.distance(want) < 1e-6, "{cells} cells, {xf:?} {since:?} piece {at}: {got:?} {want:?}");
                        }
                    }
                }
            }
        }
    }

    /// The pieces of a distorted image reach past their triangles by a distance of their own. A bending
    /// map takes the corners they are clipped by, so that they keep it.
    #[test]
    fn moved_pieces_of_a_distorted_image_keep_their_overlap() {
        let next = |p: Point| Point::new(p.x + p.x * p.x / 900.0, p.y + p.x * p.x / 300.0);
        let im = crate::ImageObject {
            key: "pic".into(),
            width: 100,
            height: 100,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
        n.set_image_corners([(0.0, 0.0), (400.0, 30.0), (380.0, 300.0), (20.0, 200.0)].map(Point::from)).unwrap();
        // With 4 cells the overlap is less than 2% of a side.
        for cells in [4_usize, 8, 32] {
            let g = warp_image_pieces(&n, &im, &|p| p, (cells, None), (false, false), Some(0.5), None);
            let pieces = g.children().unwrap();
            assert_eq!(pieces.len(), 2 * cells * cells);
            for (at, piece) in pieces.iter().enumerate() {
                let want = warp_piece_corners(piece).unwrap().map(next);
                let mut piece = (**piece).clone();
                move_warp_piece(&mut piece, &next);
                let got = warp_piece_corners(&piece).unwrap();
                let off = [0, 1, 2].map(|i| got[i].distance(want[i])).into_iter().fold(0.0, f64::max);
                assert!(off < 1e-6, "{cells} cells, piece {at}: {got:?} {want:?}");
            }
        }
    }

    /// The triangle a piece was cut with stays its clip while the piece is scaled out of proportion or
    /// moved through a point map, for a warped image and for a distorted one. It follows an image that is
    /// moved inside the piece.
    #[test]
    fn pieces_hold_the_triangle_they_were_cut_with() {
        let im = crate::ImageObject {
            key: "pic".into(),
            width: 100,
            height: 50,
            xf: Affine::scale(4.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
        let bend = |p: Point| Point::new(p.x, p.y + p.x * p.x / 300.0);
        let off = |piece: &Node| {
            let clipped = warp_piece_corners(piece).unwrap();
            let NodeKind::Image(own) = &piece.children().unwrap()[1].kind else { panic!("an image") };
            let cut = cut_outline(piece, own).unwrap();
            [0, 1, 2].map(|i| cut[i].distance(clipped[i])).into_iter().fold(0.0, f64::max)
        };
        for overlap in [None, Some(0.5)] {
            let mut g = warp_image_pieces(&n, &im, &|p| p, (4, None), (false, false), overlap, None);
            g.transform(Affine::scale_non_uniform(5.0, 0.5), true);
            let pieces = g.children().unwrap();
            assert_eq!(pieces.len(), 32);
            for (at, piece) in pieces.iter().enumerate() {
                assert!(off(piece) < 1e-2, "{overlap:?}, piece {at}, scaled: {}", off(piece));
                let mut moved = (**piece).clone();
                move_warp_piece(&mut moved, &bend);
                assert!(off(&moved) < 1e-2, "{overlap:?}, piece {at}, bent: {}", off(&moved));
                let image = Arc::make_mut(&mut moved.children_mut().unwrap()[1]);
                let NodeKind::Image(own) = &mut image.kind else { panic!("an image") };
                own.xf = Affine::translate((30.0, 0.0)) * own.xf;
                assert!((off(&moved) - 30.0).abs() < 1e-2, "{overlap:?}, piece {at}, image moved: {}", off(&moved));
            }
        }
    }

    /// A piece matches a cell, including when the whole group scales. Moving the image can leave a cell
    /// under the clip, while shrinking the image about the clip's incenter makes the outline too large
    /// to match.
    #[test]
    fn a_warp_cell_is_told_from_a_piece_whose_image_moved() {
        let im = crate::ImageObject {
            key: "pic".into(),
            width: 400,
            height: 400,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
        let cells = 4;
        for since in [Affine::IDENTITY, Affine::scale(0.1), Affine::scale(20.0)] {
            let mut g = warp_image_pieces(&n, &im, &|p| p, (cells, None), (false, false), None, None);
            g.transform(since, true);
            let pieces = g.children().unwrap();
            assert_eq!(pieces.len(), 2 * cells * cells);
            for (at, piece) in pieces.iter().enumerate() {
                let clipped = warp_piece_corners(piece).unwrap();
                let NodeKind::Image(own) = &piece.children().unwrap()[1].kind else { panic!("an image") };
                assert!(is_warp_cell(own, clipped), "{since:?}, piece {at}: {clipped:?}");
                // Two cells to the right, the image is still under the two right columns.
                let mut moved = own.clone();
                moved.xf = own.xf * Affine::translate((200.0, 0.0));
                let covered = at / 2 % cells >= 2;
                assert_eq!(is_warp_cell(&moved, clipped), covered, "{since:?}, piece {at}: {clipped:?}");
                let mut shrunk = own.clone();
                shrunk.xf = shrink_about_incenter(clipped) * own.xf;
                assert!(!is_warp_cell(&shrunk, clipped), "{since:?}, piece {at}: {clipped:?}");
            }
        }
    }

    /// Scales by 0.6 about the incenter of triangle `t`.
    fn shrink_about_incenter(t: [Point; 3]) -> Affine {
        let sides = [0, 1, 2].map(|i| t[(i + 1) % 3].distance(t[(i + 2) % 3]));
        let perimeter: f64 = sides.iter().sum();
        let center = t.iter().zip(sides).fold(Vec2::ZERO, |sum, (p, side)| sum + p.to_vec2() * (side / perimeter));
        Affine::translate(center) * Affine::scale(0.6) * Affine::translate(-center)
    }

    /// Every piece of a distorted image's mesh gives the overlap the mesh was cut with, times the
    /// scale of the group, for small cells and for thin ones whose growth is limited. A piece whose
    /// image was shrunk about the incenter gives a larger overlap, and one whose image was moved by half a
    /// cell gives none.
    #[test]
    fn pieces_grown_about_their_incenters_share_one_overlap() {
        let cells = 8;
        for height in [1.0, 0.01] {
            let im = crate::ImageObject {
                key: "pic".into(),
                width: 100,
                height: 100,
                xf: Affine::scale_non_uniform(1.0, height),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
            for scale in [0.1, 1.0, 2.0, 20.0] {
                let mut g = warp_image_pieces(&n, &im, &|p| p, (cells, None), (false, false), Some(0.5), None);
                g.transform(Affine::scale(scale), true);
                let pieces = g.children().unwrap();
                assert_eq!(pieces.len(), 2 * cells * cells);
                for (at, piece) in pieces.iter().enumerate() {
                    let case = format!("height {height}, scale {scale}, piece {at}");
                    let clipped = warp_piece_corners(piece).unwrap();
                    let NodeKind::Image(own) = &piece.children().unwrap()[1].kind else { panic!("an image") };
                    let overlap = grown_cell_overlap(own, clipped).unwrap();
                    assert!((overlap / scale - 0.5).abs() < 1e-6, "{case}: {overlap}");
                    let mut shrunk = own.clone();
                    shrunk.xf = shrink_about_incenter(clipped) * own.xf;
                    let overlap = grown_cell_overlap(&shrunk, clipped).unwrap();
                    assert!(overlap / scale > 0.75, "{case}, shrunk: {overlap}");
                    let mut moved = own.clone();
                    moved.xf = own.xf * Affine::translate((6.25, 0.0));
                    assert_eq!(grown_cell_overlap(&moved, clipped), None, "{case}, moved");
                }
            }
        }
    }

    /// Each piece of a mesh-warped colorized image keeps its color and whether it overprints.
    #[test]
    fn mesh_warp_image_pieces_keep_an_overprinting_color() {
        let im = crate::ImageObject {
            key: "pic".into(),
            width: 4,
            height: 4,
            xf: Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
        n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::BLACK)));
        n.extras_mut().colorize_overprint = true;
        for masked in [false, true] {
            let g = mesh_warp_image(&n, &im, &|p| p, 2, false, masked);
            let mut pieces = vec![];
            g.walk(&mut |c| {
                if matches!(c.kind, NodeKind::Image(_)) {
                    pieces.push(c.colorize_overprints());
                }
            });
            assert_eq!(pieces, [true; 8], "masked {masked}");
        }
    }

    /// A blend above the art it clips still clips it once expanded, and one that isn't a clipping
    /// path takes no mark.
    #[test]
    fn an_expanded_blend_stays_the_clipping_path() {
        let path = |id: u64, x: f64| {
            let r = craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0);
            Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(r), crate::Appearance::default()))
        };
        for marked in [true, false] {
            let mut blend = Node::new(NodeId(2), NodeKind::Blend { children: vec![path(3, 0.0), path(4, 50.0)], spec: Default::default() });
            blend.set_clipping_path(marked);
            let clip = Node::new(NodeId(5), NodeKind::Group { children: vec![path(1, 0.0), Arc::new(blend)], clip: true });
            let out = expand_deep(&clip, None);
            let members = out.children().unwrap();
            assert!(matches!(members[1].kind, NodeKind::Group { .. }), "{marked}: the blend is expanded");
            assert_eq!(members[1].is_clipping_path(), marked);
            assert_eq!(out.clipping_path().map(|n| n.id), Some(NodeId(if marked { 2 } else { 1 })));
        }
    }

    /// More cells than the objects live art may make cut no pieces (the count overflowed).
    #[test]
    fn mesh_warp_image_past_the_budget_makes_an_empty_group() {
        let im = crate::ImageObject {
            key: "pic".into(),
            width: 4,
            height: 4,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let n = Node::new(NodeId(3), NodeKind::Image(Box::new(im.clone())));
        for cells in [usize::MAX, 1000] {
            let g = mesh_warp_image(&n, &im, &|p| p, cells, false, false);
            assert!(matches!(&g.kind, NodeKind::Group { children, .. } if children.is_empty()), "{cells}");
        }
    }
}
