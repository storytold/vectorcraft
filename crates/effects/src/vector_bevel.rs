//! Live, non-destructive 2D **Vector Bevel** effect (`stylize.vectorBevel`).
//!
//! Generates crisp, top-down shaded vector bevel facets from paths, compound paths, and groups of
//! paths using 15 built-in bevel cross-section profiles, `inside`/`outside` direction, and
//! `miter`/`round`/`bevel` corner joins. Expands cleanly to editable vector paths via **Expand
//! Appearance**.

use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::sync::Arc;

use craft_geom::{BezPath, FillRule, PathData, Point, Vec2};
use craft_pathops::{BoolOp, Join};
use serde_json::{Value, json};
use vectorcraft_doc::color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Knockout, Node, NodeId, NodeKind};

use crate::reshape::ArtOf;
use crate::util::{num, text};

/// Stable catalog id for the live Vector Bevel effect.
pub const VECTOR_BEVEL: &str = "stylize.vectorBevel";

/// Maximum flattened segments processed per contour so pathologically dense artwork stays fast.
const MAX_SEGMENTS: usize = 512;

/// Built-in bevel profiles: `(id, label)`.
pub const PROFILES: &[(&str, &str)] = &[
    ("flat", "Flat"),
    ("rounded", "Rounded"),
    ("rounded2", "Rounded 2"),
    ("chiseled", "Chiseled"),
    ("chiseled2", "Chiseled 2"),
    ("roundFrame", "Round Frame"),
    ("roundFrame2", "Round Frame 2"),
    ("flatTopFrame", "Flat Top Frame"),
    ("pointFrame1", "Point Frame 1"),
    ("pointFrame2", "Point Frame 2"),
    ("pointFrame3", "Point Frame 3"),
    ("ruffleFrame1", "Ruffle Frame 1"),
    ("ruffleFrame2", "Ruffle Frame 2"),
    ("ruffleFrame3", "Ruffle Frame 3"),
    ("ruffleFrame4", "Ruffle Frame 4"),
];

/// Built-in bevel direction ids.
pub const DIRECTIONS: &[&str] = &["inside", "outside"];

/// Built-in bevel corner join ids.
pub const JOINS: &[&str] = &["miter", "round", "bevel"];

/// Canonical profile id if `s` names a built-in profile (case-insensitive), else `None`.
pub fn profile_id(s: &str) -> Option<&'static str> {
    PROFILES.iter().find(|(id, _)| id.eq_ignore_ascii_case(s)).map(|(id, _)| *id)
}

/// Built-in profile ids joined by `sep`, for error messages.
pub fn profile_ids(sep: &str) -> String {
    PROFILES.iter().map(|(id, _)| *id).collect::<Vec<_>>().join(sep)
}

/// Canonical direction id if `s` names a built-in direction (case-insensitive), else `None`.
pub fn direction_id(s: &str) -> Option<&'static str> {
    DIRECTIONS.iter().find(|id| id.eq_ignore_ascii_case(s)).copied()
}

/// Canonical corner join id if `s` names a built-in join (case-insensitive), else `None`.
pub fn join_id(s: &str) -> Option<&'static str> {
    JOINS.iter().find(|id| id.eq_ignore_ascii_case(s)).copied()
}

/// Parameter documentation for `stylize.vectorBevel`.
pub fn params_doc() -> &'static str {
    "{profile: \"flat\"|\"rounded\"|\"rounded2\"|\"chiseled\"|\"chiseled2\"|\"roundFrame\"|\"roundFrame2\"|\"flatTopFrame\"|\"pointFrame1\"|\"pointFrame2\"|\"pointFrame3\"|\"ruffleFrame1\"|\"ruffleFrame2\"|\"ruffleFrame3\"|\"ruffleFrame4\" (\"flat\"), direction: \"inside\"|\"outside\" (\"inside\"), join: \"miter\"|\"round\"|\"bevel\" (\"miter\"), size: pt 0.1..500 (12), depth: % 1..100 (100), lightAngle: deg -180..180 (135; 0 right, counter-clockwise), lightElevation: deg 0..90 (35), contrast: % 0..100 (70), highlight: % 0..100 (55), steps: 1..32 (8)} generates top-down 2D shaded vector bevel facets that expand to editable vector paths; strokes are drawn over the bevel, flat faces keep the object's fill color, sloped facets are shaded in RGB, gradient fills use their first stop color, and pattern or unpainted fills use neutral gray"
}

/// Default parameters for `stylize.vectorBevel`.
pub fn defaults() -> Value {
    json!({
        "profile": "flat",
        "direction": "inside",
        "join": "miter",
        "size": 12.0,
        "depth": 100.0,
        "lightAngle": 135.0,
        "lightElevation": 35.0,
        "contrast": 70.0,
        "highlight": 55.0,
        "steps": 8,
    })
}

/// Parsed Vector Bevel settings.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorBevel {
    pub profile: &'static str,
    pub outside: bool,
    pub join: Join,
    pub size: f64,
    pub depth: f64,
    pub light_angle_deg: f64,
    pub light_elevation_deg: f64,
    pub contrast: f64,
    pub highlight: f64,
    pub steps: usize,
}

impl VectorBevel {
    pub fn from_params(p: &Value) -> Self {
        let profile = profile_id(text(p, "profile", "flat")).unwrap_or("flat");
        let outside = direction_id(text(p, "direction", "inside")) == Some("outside");
        let join = match join_id(text(p, "join", "miter")) {
            Some("round") => Join::Round,
            Some("bevel") => Join::Bevel,
            _ => Join::Miter,
        };
        Self {
            profile,
            outside,
            join,
            size: num(p, "size", 12.0).clamp(0.1, 500.0),
            depth: num(p, "depth", 100.0).clamp(1.0, 100.0),
            light_angle_deg: num(p, "lightAngle", 135.0).clamp(-180.0, 180.0),
            light_elevation_deg: num(p, "lightElevation", 35.0).clamp(0.0, 90.0),
            contrast: num(p, "contrast", 70.0).clamp(0.0, 100.0),
            highlight: num(p, "highlight", 55.0).clamp(0.0, 100.0),
            steps: (num(p, "steps", 8.0).round() as isize).clamp(1, 32) as usize,
        }
    }

    pub fn of(n: &Node) -> Option<Self> {
        let fx = n.appearance.effects.iter().rev().find(|e| e.visible && e.id == VECTOR_BEVEL)?;
        Some(Self::from_params(&fx.params))
    }
}

/// Does `n` have a visible `stylize.vectorBevel` effect?
pub fn has_vector_bevel(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && e.id == VECTOR_BEVEL)
}

/// Extra reach past `n`'s bounds required by `stylize.vectorBevel` (`size * 4.0` for outside miter
/// joins to account for the miter limit, `size` for outside round/bevel joins, else `0`).
pub fn reach(n: &Node) -> f64 {
    VectorBevel::of(n).map_or(0.0, |b| {
        if !b.outside {
            0.0
        } else if matches!(b.join, Join::Miter) {
            b.size * 4.0
        } else {
            b.size
        }
    })
}

/// Return `n` without its `stylize.vectorBevel` effect(s), and the last visible one if any.
pub fn split(n: &Node) -> (Node, Option<Effect>) {
    let mut out = n.clone();
    let fx = out.appearance.effects.iter().rev().find(|e| e.visible && e.id == VECTOR_BEVEL).cloned();
    out.appearance.effects.retain(|e| e.id != VECTOR_BEVEL);
    (out, fx)
}

/// Sampled `(t, height)` cross-section curve for `profile` with `t ∈ [0.0, 1.0]` running from
/// the outer boundary (`0.0`) inward toward the flat interior (`1.0`).
pub fn profile_points(profile: &str, steps: usize) -> Vec<(f64, f64)> {
    let n = steps.clamp(1, 32);
    let sample = |count: usize, f: &dyn Fn(f64) -> f64| -> Vec<(f64, f64)> {
        (0..=count)
            .map(|i| {
                let t = i as f64 / count as f64;
                (t, f(t))
            })
            .collect()
    };
    match profile {
        "rounded" => sample(n.max(2), &|t| (t * FRAC_PI_2).sin()),
        "rounded2" => sample(n.max(2), &|t| 1.0 - (1.0 - t).powf(2.4)),
        "chiseled" => vec![(0.0, 0.0), (0.18, 0.08), (0.36, 0.65), (0.56, 0.86), (1.0, 1.0)],
        "chiseled2" => vec![(0.0, 0.0), (0.45, 0.32), (0.58, 0.50), (1.0, 1.0)],
        "roundFrame" => sample((n * 2).max(4), &|t| (t * PI).sin()),
        "roundFrame2" => sample((n * 2).max(4), &|t| 0.15 * t + 0.85 * (t * PI).sin().powf(0.7)),
        "flatTopFrame" => vec![(0.0, 0.0), (0.28, 1.0), (0.70, 1.0), (1.0, 0.15)],
        "pointFrame1" => vec![(0.0, 0.0), (0.50, 1.0), (1.0, 0.0)],
        "pointFrame2" => vec![(0.0, 0.0), (0.32, 1.0), (1.0, 0.0)],
        "pointFrame3" => vec![(0.0, 0.0), (0.68, 1.0), (1.0, 0.0)],
        "ruffleFrame1" => vec![(0.0, 0.0), (0.25, 1.0), (0.50, 0.22), (0.75, 1.0), (1.0, 0.0)],
        "ruffleFrame2" => sample((n * 3).max(8), &|t| 0.5 - 0.5 * (t * 2.0 * TAU).cos()),
        "ruffleFrame3" => vec![(0.0, 0.0), (0.17, 1.0), (0.33, 0.18), (0.50, 1.0), (0.67, 0.18), (0.83, 1.0), (1.0, 0.0)],
        "ruffleFrame4" => sample((n * 4).max(12), &|t| 0.25 + 0.35 * (1.0 - (t * 3.0 * TAU).cos())),
        _ => vec![(0.0, 0.0), (1.0, 1.0)],
    }
}

/// Evaluate the live Vector Bevel effect on `n`, returning a `Group` of pure-vector shaded facet
/// paths (or `None` when `n` has no visible `stylize.vectorBevel` effect). The visible Pathfinder
/// effects of type combine its letters before the bevel, wherever the list has them
/// ([`Node::combines_letters`]). Those of a group or layer that are listed before the bevel combine its
/// members first, and those listed after it stay on the facets. The own fills of a group or layer get
/// facets like its members, and its own strokes stay strokes. The facets of an object that is no group
/// or layer do not carry its Pathfinder effects, except with a 3D effect. The clipping path, the hidden
/// members and the guides of a group or layer get no facets. A 3D effect listed after the bevel stays on the
/// facets, with the geometry effects listed after it, which act on its solid.
pub fn vector_bevel_art(d: &Document, n: &Node) -> Option<Node> {
    // A path without a fill gets facets too, so the fill and stroke of a letter stay on one path.
    let _shapes = crate::TypeOnOnePath::enter();
    beveled(d, n, None, ArtOf::MEMBERS)
}

/// What `n` draws with its visible Vector Bevel, as an object of its own: the facets, with the raster effects
/// and the color adjustments of `n` around them, and without its Vector Halftone. A group or layer without a
/// bevel has its beveled members replaced, after its geometry effects reshaped them, beside the art of its own
/// fills and strokes ([`with_beveled_members`]). `None` when no bevel makes facets, when a 3D effect listed after the bevel
/// builds a solid from them, and for an object with crop marks around it.
pub fn beveled_object(d: &Document, n: &Node) -> Option<Node> {
    if crate::has_outer_crop_marks(n) {
        return None;
    }
    if !has_vector_bevel(n) {
        return with_beveled_members(d, n);
    }
    let mut art = drawn_bevel_art(d, n).filter(|art| !crate::exports_three_d(art))?;
    art.appearance.effects = crate::raster::on_art(&n.appearance.effects, n.id.0);
    art.appearance.effects.retain(|e| crate::is_raster(&e.id) || crate::is_adjustment(&e.id));
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        // The facets and strokes of one object do not knock each other out.
        art.knockout = Knockout::Off;
    }
    Some(art)
}

/// [`vector_bevel_art`] of `n`, with the 3D effect listed after the bevel on it only when that effect builds a
/// solid from the facets, and else as [`flat_bevel_art`] gives it.
pub fn drawn_bevel_art(d: &Document, n: &Node) -> Option<Node> {
    let art = vector_bevel_art(d, n)?;
    if crate::exports_three_d(&art) {
        let source = solid_facets_for_measurement(d, n, art.clone());
        if !crate::bake::builds_three_d_art(Some(d), &source) {
            return flat_bevel_art(d, n);
        }
    }
    Some(art)
}

/// `facets`, the [`vector_bevel_art`] of `n`, with the color adjustments of `n` applied when a 3D effect builds a
/// solid from them, as the canvas builds it. For measurement only: images keep their own pixels.
pub fn solid_facets_for_measurement(d: &Document, n: &Node, mut facets: Node) -> Node {
    if !crate::exports_three_d(&facets) {
        return facets;
    }
    facets.appearance.effects.retain(|e| !crate::is_adjustment(&e.id));
    let swatches = |name: &str| crate::addons::duotone::swatch_kind(d, name);
    crate::adjust::adjust(&facets, &n.appearance.effects, &swatches, &mut |_, _, _| None, &|key| d.images.contains_key(key)).unwrap_or(facets)
}

/// Group or layer `n` with the facets of its beveled members in their place ([`beveled_object`]), at any
/// depth. The color adjustments of `n` stay on it and recolor the facets. A member with a Vector Halftone
/// stays, and so do the clipping path, hidden members, guides and template layers. When `n` has geometry effects
/// or fills and strokes of its own, the members are those of the art that these make of it
/// ([`art_around_bevels`]). `None` when nothing is replaced, and when `n` combines its members.
fn with_beveled_members(d: &Document, n: &Node) -> Option<Node> {
    let keeps_shapes = |e: &Effect| !e.visible || crate::is_raster(&e.id) || crate::is_adjustment(&e.id);
    let holds_members = |n: &Node| crate::holds_or_clips_members(n) && n.appearance.effects.iter().all(keeps_shapes);
    let art;
    let n = if holds_members(n) {
        n
    } else {
        art = art_around_bevels(d, n).filter(holds_members)?;
        &art
    };
    let clip = n.clipping_path_index();
    let mut out: Option<Node> = None;
    for (i, c) in n.children()?.iter().enumerate() {
        if Some(i) == clip || !c.visible || c.is_guide() || c.is_template() || crate::addons::halftone::has_halftone(c) {
            continue;
        }
        if let Some(facets) = beveled_object(d, c)
            && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = Arc::new(facets);
        }
    }
    out
}

/// The art that the geometry effects and the own fills and strokes of group or layer `n` make of it, as the
/// canvas draws it ([`crate::drawn_container`]): its members are reshaped and keep their Vector Bevel. The raster
/// effects and the color adjustments of `n` are on the art. `None` when no member has a bevel, and when `n` has
/// another effect that makes art of it, or is a compound shape or a Shaper group.
fn art_around_bevels(d: &Document, n: &Node) -> Option<Node> {
    fn holds_bevel(n: &Node) -> bool {
        n.children().into_iter().flatten().any(|c| c.visible && (has_vector_bevel(c) || holds_bevel(c)))
    }
    let reshapes = |e: &Effect| !e.visible || crate::is_raster(&e.id) || crate::is_adjustment(&e.id) || crate::is_geometry(&e.id);
    let combines = n.is_compound_shape() || n.extras().shaper.is_some();
    if combines || !n.appearance.effects.iter().all(reshapes) || !holds_bevel(n) {
        return None;
    }
    crate::drawn_container(Some(d), n).map(|art| crate::adjust::with_adjustments_of(n, art))
}

/// [`vector_bevel_art`] of `n` without its 3D effects: what it draws when the 3D effect listed after the
/// bevel builds no solid from the facets.
pub fn flat_bevel_art(d: &Document, n: &Node) -> Option<Node> {
    let mut flat = n.clone();
    flat.appearance.effects.retain(|e| !crate::is_three_d(&e.id));
    vector_bevel_art(d, &flat)
}

/// Does an effect of `n` listed after its Vector Bevel move or reshape the facets, or build a solid from them?
pub fn reshapes_facets(n: &Node) -> bool {
    let effects = &n.appearance.effects;
    let Some(at) = effects.iter().rposition(|e| e.visible && e.id == VECTOR_BEVEL) else { return false };
    effects[at + 1..].iter().any(|e| e.visible && (crate::is_geometry(&e.id) || crate::is_three_d(&e.id)))
}

/// The index in `after`, the effects listed after a Vector Bevel, of the one that builds a solid from the
/// facets: the first visible Revolve, or else the first other visible 3D effect.
fn solid_index(after: &[Effect]) -> Option<usize> {
    let revolve = after.iter().position(|e| e.visible && crate::is_revolve(&e.id));
    revolve.or_else(|| after.iter().position(|e| e.visible && crate::is_three_d(&e.id)))
}

/// The group or layer `n` as the effects listed before the bevel at `at` leave it, when Pathfinder
/// effects, the operation of a compound shape or its own fills and strokes make art of it. The raster
/// effects before the bevel that the art does not hold are left on it. `None` for the members as they
/// are.
fn art_before_bevel(d: &Document, n: &Node, at: usize) -> Option<Node> {
    let mut before = n.clone();
    before.appearance.effects.truncate(at);
    let drawn = |e: &Effect| crate::is_geometry(&e.id) || crate::is_pathfinder(&e.id) || crate::is_raster(&e.id);
    before.appearance.effects.retain(|e| e.visible && drawn(e));
    let made = crate::has_pathfinder(&before) || crate::group::has_own_paint(&before);
    let mut art = made.then(|| crate::evaluate_container(Some(d), &before)).flatten()?;
    art.appearance.effects.retain(|e| e.visible && crate::is_raster(&e.id));
    Some(art)
}

/// Does no fill paint in `n`, at any depth of its groups?
fn only_strokes(n: &Node) -> bool {
    !crate::reshape::paints_a_fill(&n.appearance.items) && n.children().into_iter().flatten().all(|c| only_strokes(c))
}

/// Make `art`, that of an own fill of a group, the shapes that the geometry effects of the fill give, for
/// a bevel, which takes only the paint of a fill. The opacity, blend mode and raster effects of the fill
/// go on each shape.
fn shape_own_fill(d: &Document, art: &mut Node) {
    crate::reshape::for_each_leaf(art, &mut |leaf| {
        if let Some(pieces) = crate::reshape::item_pieces(Some(d), leaf) {
            *leaf = pieces;
        }
    });
    crate::reshape::for_each_leaf(art, &mut |leaf| {
        *leaf = crate::group::shaped_by_paint(Some(d), leaf.clone());
        let top_fill = leaf.appearance.items.iter().rfind(|i| i.is_fill() && crate::paints(i));
        let Some(fill) = top_fill.cloned() else { return };
        leaf.opacity *= fill.opacity();
        if fill.blend() != BlendMode::Normal {
            leaf.blend = fill.blend();
        }
        let raster = fill.effects().iter().filter(|e| e.visible && crate::is_raster(&e.id));
        leaf.appearance.effects.extend(raster.cloned());
        // What the shape has now is no longer the fill's, whose paint is all that a bevel takes.
        leaf.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(fill.paint().clone()))];
    });
}

/// The members of `base`, a group or layer, each with the bevel `fx`. The clipping path, hidden members
/// and guides stay as they are, and so does the art of the own strokes of the group `own`. The art of
/// its own fills takes their geometry effects before it gets facets. The facets of a template layer or a layer
/// that does not print are in a layer with its options ([`with_layer_options`]).
fn beveled_members(d: &Document, base: &Node, fx: &Effect, own: Option<NodeId>) -> Vec<Arc<Node>> {
    let clipping = base.clipping_path_index();
    let bevel = |(idx, kid): (usize, &Arc<Node>)| {
        if Some(idx) == clipping || !kid.visible || kid.is_guide() {
            return Arc::clone(kid);
        }
        let own_paint = own.is_some_and(|id| crate::group::is_own_paint_art(kid, id));
        if own_paint && only_strokes(kid) {
            return Arc::clone(kid);
        }
        let mut sub = (**kid).clone();
        if own_paint {
            shape_own_fill(d, &mut sub);
        }
        sub.appearance.effects.push(fx.clone());
        // The facets have the member's paints, which its color adjustments then recolor.
        let recolored = |art| Arc::new(with_layer_options(kid, crate::adjust::with_adjustments_of(kid, art)));
        beveled(d, &sub, own, ArtOf::MEMBERS).map_or_else(|| Arc::clone(kid), recolored)
    };
    base.children().into_iter().flatten().enumerate().map(bevel).collect()
}

/// `art`, the group of facets made of the member `kid`, as a layer with the options of `kid` when that is a
/// template layer or a layer that does not print. What leaves such layers out then leaves out their facets.
fn with_layer_options(kid: &Node, mut art: Node) -> Node {
    if let NodeKind::Layer { template, printable, .. } = kid.kind
        && (template || !printable)
        && let NodeKind::Group { children, clip } = &mut art.kind
    {
        let (facets, clips) = (std::mem::take(children), *clip);
        art.kind = kid.kind.clone();
        if let NodeKind::Layer { children, clip, .. } = &mut art.kind {
            (*children, *clip) = (facets, clips);
        }
    }
    art
}

/// [`vector_bevel_art`] of `n`, itself or in the art of the group `own`, which made art of its own
/// strokes ([`art_before_bevel`]). A group or layer `n` holds the art `made_of` an object.
fn beveled(d: &Document, n: &Node, own: Option<NodeId>, made_of: ArtOf) -> Option<Node> {
    let at = n.appearance.effects.iter().rposition(|e| e.visible && e.id == VECTOR_BEVEL)?;
    let fx = &n.appearance.effects[at];
    let opts = VectorBevel::from_params(&fx.params);
    let before_refs: Vec<&Effect> = n.appearance.effects[..at].iter().filter(|e| e.visible && crate::is_geometry(&e.id)).collect();
    let after = &n.appearance.effects[at + 1..];
    let solid = solid_index(after).unwrap_or(after.len());
    let after_refs: Vec<&Effect> = after[..solid].iter().filter(|e| e.visible && crate::is_geometry(&e.id)).collect();
    let combines_facets = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || n.has_faces();
    let on_facets = |e: &Effect| e.visible && e.id != VECTOR_BEVEL && !crate::is_geometry(&e.id) && (combines_facets || e.goes_on_art());
    let on_solid = |i: usize, e: &Effect| i > solid && e.visible && crate::is_geometry(&e.id);
    let after_non_geom: Vec<Effect> = after.iter().enumerate().filter(|(i, e)| on_facets(e) || on_solid(*i, e)).map(|(_, e)| e.clone()).collect();
    let mut before_raster: Vec<Effect> = n.appearance.effects[..at].iter().filter(|e| e.visible && crate::is_raster(&e.id)).cloned().collect();
    let combines_letters = n.combines_letters();
    let mut base_node = crate::adjust::rows_recolored(d, n).unwrap_or_else(|| n.clone());
    base_node.appearance.effects.retain(|e| combines_letters && !e.goes_on_art());

    let mut is_clip = false;
    let children;
    if matches!(base_node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        let mut own = own;
        if let Some(art) = art_before_bevel(d, n, at) {
            before_raster.clone_from(&art.appearance.effects);
            (base_node, own) = (art, Some(n.id));
        } else {
            // The original shapes of a Shaper group are not drawn.
            crate::group::drop_shaper_sources(&mut base_node);
            if !before_refs.is_empty() {
                crate::reshape::reshape_leaves(&mut base_node, &before_refs, &n.appearance.effects, made_of, Some(d));
            }
        }
        is_clip = base_node.clips();
        children = beveled_members(d, &base_node, fx, own);
    } else {
        let before_geom: Vec<Effect> = before_refs.iter().map(|e| (*e).clone()).collect();
        match &base_node.kind {
            NodeKind::Path { path, rule, .. } => {
                let (flat_paint, color) = base_fill_paint(d, &base_node);
                let geom = if before_geom.is_empty() {
                    path.clone()
                } else {
                    let bounds = path.bounds().unwrap_or_default();
                    let ctx = source_geom_ctx(&base_node, *rule);
                    crate::apply_geometry_with(&before_geom, path, bounds, &ctx)
                };
                let mut cap_source = base_node.clone();
                if let NodeKind::Path { path: cp, .. } = &mut cap_source.kind {
                    *cp = geom.clone();
                }
                children = build_bevel_nodes(&cap_source, &geom, *rule, &flat_paint, color, &opts);
            }
            NodeKind::Compound { children: kids, rule, .. } => {
                let mut merged = PathData::new(vec![]);
                for kid in kids {
                    if let NodeKind::Path { path, .. } = &kid.kind {
                        merged.subpaths.extend(path.subpaths.clone());
                    }
                }
                let (flat_paint, color) = base_fill_paint(d, &base_node);
                let geom = if before_geom.is_empty() {
                    merged
                } else {
                    let bounds = merged.bounds().unwrap_or_default();
                    let ctx = source_geom_ctx(&base_node, *rule);
                    crate::apply_geometry_with(&before_geom, &merged, bounds, &ctx)
                };
                let mut cap_source = solid_paint_node(NodeId(0), geom.clone(), *rule, flat_paint.clone());
                cap_source.appearance = base_node.appearance.clone();
                children = build_bevel_nodes(&cap_source, &geom, *rule, &flat_paint, color, &opts);
            }
            _ => {
                if let Some(outlined) = crate::outline_art(Some(d), &base_node, None) {
                    let mut sub = outlined;
                    sub.appearance.effects.extend(before_geom);
                    sub.appearance.effects.push(fx.clone());
                    sub.appearance.effects.extend(after_refs.iter().map(|e| (*e).clone()));
                    // The effects before the bevel measure the outlines of type with their inline graphics.
                    let made_of = match ArtOf::object(&base_node) {
                        ArtOf::Type => ArtOf::Object,
                        of => of,
                    };
                    if let Some(mut art) = beveled(d, &sub, own, made_of) {
                        art.id = n.id;
                        art.opacity = n.opacity;
                        art.blend = n.blend;
                        art.visible = n.visible;
                        art.locked = n.locked;
                        art.isolate = n.isolate;
                        art.knockout = n.knockout;
                        art.knockout_shape = n.knockout_shape;
                        art.name = n.name.clone();
                        art.extras_mut().mask = n.extras().mask.clone();
                        art.appearance.effects = before_raster.into_iter().chain(after_non_geom).collect();
                        return Some(art);
                    }
                }
                return None;
            }
        }
    }
    if children.is_empty() {
        return None;
    }
    let mut g = Node::new(n.id, NodeKind::Group { children, clip: is_clip });
    g.opacity = n.opacity;
    g.blend = n.blend;
    g.visible = n.visible;
    g.locked = n.locked;
    g.isolate = n.isolate;
    g.knockout = n.knockout;
    g.knockout_shape = n.knockout_shape;
    g.name = n.name.clone();
    g.extras_mut().mask = n.extras().mask.clone();
    if !after_refs.is_empty() {
        // The strokes over the facets are not measured, whatever the id of `n` is: they have the id 0. Of the
        // outlines of type (`made_of` an object), a type path that the bevel leaves as it is counts with its
        // stroke, so those are measured one group deeper.
        let of = if made_of == ArtOf::Object { ArtOf::Members(1) } else { ArtOf::MEMBERS };
        crate::reshape::reshape_leaves(&mut g, &after_refs, &n.appearance.effects, of, Some(d));
    }
    g.appearance.effects = before_raster.into_iter().chain(after_non_geom).collect();
    Some(g)
}

fn source_geom_ctx(n: &Node, rule: FillRule) -> crate::GeomContext<'_> {
    let stroke = n.appearance.items.iter().rev().find_map(|item| match item {
        vectorcraft_doc::AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() => Some(s),
        _ => None,
    });
    crate::GeomContext { stroke, rule, seed: n.id.0, appearance: Some(&n.appearance), ..crate::GeomContext::default() }
}

/// Extract the flat-face `Paint` (preserving CMYK, Spot, linked swatches, tint, and overprint)
/// and the base `Color` used to shade sloped facets from `n`'s topmost visible fill. Gradient fills
/// use their first stop color; pattern or unpainted fills fall back to neutral gray.
fn base_fill_paint(d: &Document, n: &Node) -> (Paint, Color) {
    let paint = n
        .appearance
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            vectorcraft_doc::AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() => Some(f.paint.clone()),
            _ => None,
        })
        .unwrap_or(Paint::None);
    match paint {
        Paint::Solid { color, ref swatch, tint, .. } => {
            let shade_base = if let Some(name) = swatch.as_deref()
                && let Some(w) = d.swatch(name)
                && let Paint::Solid { color: sc, .. } = w.paint
            {
                let c = d.linked_color(sc, w.spot);
                let [r, g, b] = c.to_rgb();
                let t = tint.clamp(0.0, 1.0);
                Color::from_display_rgb([1.0 - (1.0 - r) * t, 1.0 - (1.0 - g) * t, 1.0 - (1.0 - b) * t])
            } else {
                color
            };
            (paint, shade_base)
        }
        Paint::Gradient(g) => {
            let c = g.gradient.stops.first().map_or(Color::rgb8(160, 160, 160), |s| s.color);
            (Paint::solid(c), c)
        }
        _ => {
            let c = Color::rgb8(160, 160, 160);
            (Paint::solid(c), c)
        }
    }
}

/// The part of `outer` around `inner`, a path inset from it, and the rule that fills it. Outlines that
/// cannot be combined are both kept in one even-odd path, which leaves the inside of `inner` empty.
/// Empty for two equal outlines, as an outline too complex to inset gives.
fn band_between(outer: &PathData, inner: &PathData) -> (PathData, FillRule) {
    if outer == inner {
        return (PathData::default(), FillRule::NonZero);
    }
    let band = craft_pathops::try_boolean(outer, FillRule::NonZero, inner, FillRule::NonZero, BoolOp::Difference, craft_pathops::DEFAULT_PRECISION);
    band.map_or_else(
        |_| (PathData::new(outer.subpaths.iter().chain(&inner.subpaths).cloned().collect()), FillRule::EvenOdd),
        |band| (band, FillRule::NonZero),
    )
}

/// Build the shaded bevel nodes (clipped facet rings + flat cap + stroke overlay) for `path`.
fn build_bevel_nodes(source: &Node, path: &PathData, rule: FillRule, flat_paint: &Paint, base_color: Color, opts: &VectorBevel) -> Vec<Arc<Node>> {
    let profile = profile_points(opts.profile, opts.steps);
    if profile.len() < 2 {
        return vec![];
    }
    // Derive a NonZero-consistent region using the source fill rule first so EvenOdd holes with
    // same-winding nested contours survive `offset_path` (which treats closed subpaths as NonZero).
    let region = if rule == FillRule::EvenOdd {
        let empty = PathData::new(vec![]);
        // A path that crosses itself too often to resolve is beveled as it is.
        match craft_pathops::try_boolean(path, FillRule::EvenOdd, &empty, FillRule::NonZero, BoolOp::Union, craft_pathops::DEFAULT_PRECISION) {
            Ok(r) if !r.subpaths.is_empty() => r,
            _ => path.clone(),
        }
    } else {
        path.clone()
    };
    let normalized = craft_pathops::offset_path(&region, 0.0, Join::Miter, 4.0);
    let outline = if normalized.subpaths.is_empty() { &region } else { &normalized };
    let tol = (opts.size / 24.0).clamp(0.35, 1.5);
    let max_depth = (!opts.outside).then_some(opts.size);
    let polys = flatten_closed_subpaths(outline, rule, tol, max_depth);
    if polys.is_empty() {
        return vec![];
    }

    let az = opts.light_angle_deg.to_radians();
    let el = opts.light_elevation_deg.to_radians();
    // Screen Y points downward, so positive azimuth (e.g. 135° top-left) has negative Y.
    let light = Vec3::new(el.cos() * az.cos(), -el.cos() * az.sin(), el.sin()).normalized();
    let view = Vec3::new(0.0, 0.0, 1.0);
    let half = (light + view).normalized();

    let mut out: Vec<Arc<Node>> = Vec::new();

    // Build profile band rings from outer to inner (or inner to outer for `outside`).
    for seg in profile.windows(2) {
        let (t0, h0) = seg[0];
        let (t1, h1) = seg[1];
        let dt = t1 - t0;
        if dt <= 1e-6 {
            continue;
        }
        let (d0, d1) = if opts.outside { (t0 * opts.size, t1 * opts.size) } else { (-t0 * opts.size, -t1 * opts.size) };
        let r0 = craft_pathops::offset_path(outline, d0, opts.join, 4.0);
        let r1 = craft_pathops::offset_path(outline, d1, opts.join, 4.0);
        let (band, band_rule) = if opts.outside { band_between(&r1, &r0) } else { band_between(&r0, &r1) };
        if band.subpaths.is_empty() {
            continue;
        }

        // Height slope relative to horizontal distance: positive slope tilts normal outward.
        let slope = ((h1 - h0) / dt) * (opts.depth / 100.0) * if opts.outside { -1.0 } else { 1.0 };
        if slope.abs() < 1e-9 {
            // Flat plateau band: keep the object's original fill paint verbatim (CMYK/spot safe).
            out.push(Arc::new(solid_paint_node(NodeId(0), band, band_rule, flat_paint.clone())));
            continue;
        }
        let band_lo = t0 * opts.size;
        let band_hi = t1 * opts.size;
        let mut facets = Vec::new();

        // Fill the band with the flat paint as a safety backdrop against hairline anti-aliasing gaps.
        facets.push(Arc::new(solid_paint_node(NodeId(0), band.clone(), band_rule, flat_paint.clone())));

        for poly in &polys {
            let m = poly.verts.len();
            if m < 3 {
                continue;
            }
            for i in 0..m {
                let next = (i + 1) % m;
                let n_xy = poly.normals[i];
                let normal = Vec3::new(n_xy.x * slope, n_xy.y * slope, 1.0).normalized();
                let color = shade_color(base_color, normal, light, half, opts);

                let (lo_i, hi_i, lo_n, hi_n) = if opts.outside {
                    (band_lo, band_hi, band_lo, band_hi)
                } else {
                    (band_lo.min(poly.max_in[i]), band_hi.min(poly.max_in[i]), band_lo.min(poly.max_in[next]), band_hi.min(poly.max_in[next]))
                };
                if hi_i <= lo_i + 1e-6 && hi_n <= lo_n + 1e-6 {
                    continue;
                }
                let sign = if opts.outside { 1.0 } else { -1.0 };
                let p0 = poly.verts[i] + poly.bisectors[i] * (sign * lo_i);
                let p1 = poly.verts[next] + poly.bisectors[next] * (sign * lo_n);
                let p2 = poly.verts[next] + poly.bisectors[next] * (sign * hi_n);
                let p3 = poly.verts[i] + poly.bisectors[i] * (sign * hi_i);
                let quad = quad_path(p0, p1, p2, p3);
                facets.push(Arc::new(solid_node(NodeId(0), quad, FillRule::NonZero, color)));
                // Fill convex outer corners on `outside` bevels with smooth/bevelled corner wedges.
                if opts.outside {
                    push_corner_wedge(poly, next, band_lo, band_hi, slope, opts, base_color, light, half, &mut facets);
                }
            }
        }

        let mut clip_node = Node::new(NodeId(0), NodeKind::Path { path: band, rule: band_rule, live: None, clipping: true, guide: false });
        clip_node.appearance = Appearance::default().into();
        let mut group_children = Vec::with_capacity(facets.len() + 1);
        group_children.push(Arc::new(clip_node));
        group_children.extend(facets);
        out.push(Arc::new(Node::new(NodeId(0), NodeKind::Group { children: group_children, clip: true })));
    }

    // Flat top cap (inside: innermost offset ring; outside: original shape on top).
    let cap_path = if opts.outside { outline.clone() } else { craft_pathops::offset_path(outline, -opts.size, opts.join, 4.0) };
    if !cap_path.subpaths.is_empty() {
        let cap_node = if opts.outside {
            let mut c = source.clone();
            c.id = NodeId(0);
            c.appearance.effects.clear();
            c.opacity = 1.0;
            c.blend = vectorcraft_doc::color::BlendMode::Normal;
            c.isolate = false;
            c.knockout = Default::default();
            c.knockout_shape = false;
            c.extras_mut().mask = None;
            c
        } else {
            solid_paint_node(NodeId(0), cap_path, FillRule::NonZero, flat_paint.clone())
        };
        out.push(Arc::new(cap_node));
    }
    // For inside bevels, preserve the object's visible strokes on top of the bevel.
    // (Outside bevels already keep `source` with its strokes on top.)
    if !opts.outside
        && let Some(stroke_node) = stroke_overlay_node(source)
    {
        out.push(Arc::new(stroke_node));
    }
    out
}

/// Build a stroke-only overlay node carrying `source`'s visible strokes on top of an inside bevel.
fn stroke_overlay_node(source: &Node) -> Option<Node> {
    let strokes: Vec<_> = source
        .appearance
        .items
        .iter()
        .filter(|item| matches!(item, vectorcraft_doc::AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none()))
        .cloned()
        .collect();
    if strokes.is_empty() {
        return None;
    }
    let mut s = source.clone();
    s.id = NodeId(0);
    s.appearance.effects.clear();
    s.appearance.items = strokes;
    s.opacity = 1.0;
    s.blend = vectorcraft_doc::color::BlendMode::Normal;
    s.isolate = false;
    s.knockout = Default::default();
    s.knockout_shape = false;
    s.extras_mut().mask = None;
    Some(s)
}

/// Add a shaded wedge bridging the gap between two consecutive normals at a convex outside corner.
#[allow(clippy::too_many_arguments)]
fn push_corner_wedge(
    poly: &Poly,
    idx: usize,
    band_lo: f64,
    band_hi: f64,
    slope: f64,
    opts: &VectorBevel,
    base_color: Color,
    light: Vec3,
    half: Vec3,
    out: &mut Vec<Arc<Node>>,
) {
    let prev = (idx + poly.verts.len() - 1) % poly.verts.len();
    let n0 = poly.normals[prev];
    let n1 = poly.normals[idx];
    let cross = n0.x * n1.y - n0.y * n1.x;
    let dot = n0.dot(n1).clamp(-1.0, 1.0);
    // Only fill where the two outward normals fan apart noticeably.
    if dot > 0.999 || cross.abs() < 1e-4 {
        return;
    }
    let a0 = n0.y.atan2(n0.x);
    let da = (n1.y.atan2(n1.x) - a0 + PI).rem_euclid(TAU) - PI;
    let v = poly.verts[idx];
    let segs = match opts.join {
        Join::Round => ((da.abs() / (PI / 12.0)).ceil() as usize).clamp(2, 12),
        Join::Bevel => 1,
        Join::Miter => return,
    };
    for s in 0..segs {
        let ang0 = a0 + da * (s as f64 / segs as f64);
        let ang1 = a0 + da * ((s + 1) as f64 / segs as f64);
        let mid_ang = 0.5 * (ang0 + ang1);
        let d0 = Vec2::new(ang0.cos(), ang0.sin());
        let d1 = Vec2::new(ang1.cos(), ang1.sin());
        let nm = Vec2::new(mid_ang.cos(), mid_ang.sin());
        let normal = Vec3::new(nm.x * slope, nm.y * slope, 1.0).normalized();
        let color = shade_color(base_color, normal, light, half, opts);
        let quad = quad_path(v + d0 * band_lo, v + d1 * band_lo, v + d1 * band_hi, v + d0 * band_hi);
        out.push(Arc::new(solid_node(NodeId(0), quad, FillRule::NonZero, color)));
    }
}

fn solid_node(id: NodeId, path: PathData, rule: FillRule, color: Color) -> Node {
    solid_paint_node(id, path, rule, Paint::solid(color))
}

fn solid_paint_node(id: NodeId, path: PathData, rule: FillRule, paint: Paint) -> Node {
    let mut n = Node::path(id, path, Appearance::basic(paint, Paint::None, 0.0));
    if let NodeKind::Path { rule: r, .. } = &mut n.kind {
        *r = rule;
    }
    n
}

fn quad_path(p0: Point, p1: Point, p2: Point, p3: Point) -> PathData {
    let mut bp = BezPath::new();
    bp.move_to(p0);
    bp.line_to(p1);
    bp.line_to(p2);
    bp.line_to(p3);
    bp.close_path();
    PathData::from_bezpath(&bp)
}

struct Poly {
    verts: Vec<Point>,
    normals: Vec<Vec2>,
    bisectors: Vec<Vec2>,
    max_in: Vec<f64>,
}

/// Uniform 2D grid indexing contour segments for bounded DDA inward ray queries.
struct SegmentGrid {
    min_x: f64,
    min_y: f64,
    cell: f64,
    cols: usize,
    rows: usize,
    segs: Vec<(usize, usize, usize, Point, Point)>,
    cells: Vec<Vec<usize>>,
    visited: Vec<u32>,
    stamp: u32,
}

impl SegmentGrid {
    fn build(raw_polys: &[Vec<Point>]) -> Self {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut total_segs = 0usize;
        for verts in raw_polys {
            total_segs += verts.len();
            for p in verts {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
        }
        if total_segs == 0 || !min_x.is_finite() {
            return Self {
                min_x: 0.0,
                min_y: 0.0,
                cell: 1.0,
                cols: 1,
                rows: 1,
                segs: Vec::new(),
                cells: vec![Vec::new()],
                visited: Vec::new(),
                stamp: 0,
            };
        }
        let span = (max_x - min_x).max(max_y - min_y).max(1e-3);
        let target = ((total_segs as f64).sqrt().ceil() as usize).clamp(1, 64);
        let cell = (span / target as f64).max(1e-3);
        let cols = (((max_x - min_x) / cell).ceil() as usize).clamp(1, 64);
        let rows = (((max_y - min_y) / cell).ceil() as usize).clamp(1, 64);
        let mut segs = Vec::with_capacity(total_segs);
        let mut cells = vec![Vec::new(); cols * rows];
        for (pj, verts) in raw_polys.iter().enumerate() {
            let om = verts.len();
            for j in 0..om {
                let a = verts[j];
                let b = verts[(j + 1) % om];
                let seg_idx = segs.len();
                segs.push((pj, om, j, a, b));
                let c0 = (((a.x.min(b.x) - min_x) / cell).floor() as isize).clamp(0, cols as isize - 1) as usize;
                let c1 = (((a.x.max(b.x) - min_x) / cell).floor() as isize).clamp(0, cols as isize - 1) as usize;
                let r0 = (((a.y.min(b.y) - min_y) / cell).floor() as isize).clamp(0, rows as isize - 1) as usize;
                let r1 = (((a.y.max(b.y) - min_y) / cell).floor() as isize).clamp(0, rows as isize - 1) as usize;
                for r in r0..=r1 {
                    let row_base = r * cols;
                    for c in c0..=c1 {
                        cells[row_base + c].push(seg_idx);
                    }
                }
            }
        }
        let visited = vec![0u32; segs.len()];
        Self { min_x, min_y, cell, cols, rows, segs, cells, visited, stamp: 0 }
    }

    fn nearest_half_dist(&mut self, (pi, i): (usize, usize), origin: Point, dir_in: Vec2, max_depth: f64) -> f64 {
        let dir_len = dir_in.hypot();
        if dir_len < 1e-9 {
            return 0.0;
        }
        let unit_in = dir_in / dir_len;
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.visited.fill(0);
            self.stamp = 1;
        }
        let stamp = self.stamp;
        let max_ray = max_depth * 2.0 * dir_len;
        let mut best_hit = max_ray;
        let mut cx = (((origin.x - self.min_x) / self.cell).floor() as isize).clamp(0, self.cols as isize - 1);
        let mut cy = (((origin.y - self.min_y) / self.cell).floor() as isize).clamp(0, self.rows as isize - 1);
        let step_x: isize = if unit_in.x > 1e-12 {
            1
        } else if unit_in.x < -1e-12 {
            -1
        } else {
            0
        };
        let step_y: isize = if unit_in.y > 1e-12 {
            1
        } else if unit_in.y < -1e-12 {
            -1
        } else {
            0
        };
        let t_delta_x = if step_x != 0 { (self.cell / unit_in.x).abs() } else { f64::INFINITY };
        let t_delta_y = if step_y != 0 { (self.cell / unit_in.y).abs() } else { f64::INFINITY };
        let mut t_max_x = if step_x > 0 {
            ((self.min_x + (cx + 1) as f64 * self.cell - origin.x) / unit_in.x).max(0.0)
        } else if step_x < 0 {
            ((self.min_x + cx as f64 * self.cell - origin.x) / unit_in.x).max(0.0)
        } else {
            f64::INFINITY
        };
        let mut t_max_y = if step_y > 0 {
            ((self.min_y + (cy + 1) as f64 * self.cell - origin.y) / unit_in.y).max(0.0)
        } else if step_y < 0 {
            ((self.min_y + cy as f64 * self.cell - origin.y) / unit_in.y).max(0.0)
        } else {
            f64::INFINITY
        };
        let max_steps = self.cols + self.rows + 2;
        for _ in 0..max_steps {
            let cell_idx = cy as usize * self.cols + cx as usize;
            for &seg_idx in &self.cells[cell_idx] {
                if self.visited[seg_idx] == stamp {
                    continue;
                }
                self.visited[seg_idx] = stamp;
                let (pj, om, j, c, d) = self.segs[seg_idx];
                if pi == pj && (j == i || (j + 1) % om == i || j == (i + 1) % om) {
                    continue;
                }
                if let Some(hit_t) = ray_segment_dist(origin, unit_in, c, d)
                    && hit_t < best_hit
                {
                    let half_t = (hit_t * 0.5) / dir_len;
                    if half_t > 1e-4 {
                        best_hit = hit_t;
                    }
                }
            }
            if t_max_x < t_max_y {
                if t_max_x > best_hit {
                    break;
                }
                cx += step_x;
                t_max_x += t_delta_x;
            } else {
                if t_max_y > best_hit {
                    break;
                }
                cy += step_y;
                t_max_y += t_delta_y;
            }
            if cx < 0 || cx >= self.cols as isize || cy < 0 || cy >= self.rows as isize {
                break;
            }
        }
        if best_hit < max_ray { (best_hit * 0.5) / dir_len } else { f64::MAX }
    }
}

fn flatten_closed_subpaths(path: &PathData, rule: FillRule, tol: f64, max_depth: Option<f64>) -> Vec<Poly> {
    let mut raw_polys: Vec<Vec<Point>> = Vec::new();
    for sp in &path.subpaths {
        if !sp.closed || sp.anchors.len() < 2 {
            continue;
        }
        let mut pts = Vec::new();
        let mut bp = BezPath::new();
        sp.to_bezpath_into(&mut bp);
        craft_geom::kurbo::flatten(bp.iter(), tol, |el| match el {
            craft_geom::kurbo::PathEl::MoveTo(p) | craft_geom::kurbo::PathEl::LineTo(p)
                if pts.last().is_none_or(|prev: &Point| prev.distance(p) > 1e-4) =>
            {
                pts.push(p);
            }
            _ => {}
        });
        if pts.len() >= 3 && pts.first().is_some_and(|f| pts.last().is_some_and(|l| f.distance(*l) < 1e-4)) {
            pts.pop();
        }
        if pts.len() > MAX_SEGMENTS {
            let step = pts.len() as f64 / MAX_SEGMENTS as f64;
            pts = (0..MAX_SEGMENTS).map(|i| pts[(i as f64 * step) as usize]).collect();
        }
        if pts.len() >= 3 {
            raw_polys.push(pts);
        }
    }

    let poly_aabbs: Vec<(f64, f64, f64, f64)> = raw_polys
        .iter()
        .map(|verts| {
            let mut x0 = f64::INFINITY;
            let mut y0 = f64::INFINITY;
            let mut x1 = f64::NEG_INFINITY;
            let mut y1 = f64::NEG_INFINITY;
            for p in verts {
                x0 = x0.min(p.x);
                y0 = y0.min(p.y);
                x1 = x1.max(p.x);
                y1 = y1.max(p.y);
            }
            (x0, y0, x1, y1)
        })
        .collect();

    let mut grid = max_depth.map(|_| SegmentGrid::build(&raw_polys));

    let mut out = Vec::with_capacity(raw_polys.len());
    for (pi, verts) in raw_polys.iter().enumerate() {
        let m = verts.len();
        // Determine outward orientation by probing the longest edge's midpoint.
        let mut best_i = 0;
        let mut best_len = 0.0;
        for i in 0..m {
            let len = verts[i].distance(verts[(i + 1) % m]);
            if len > best_len {
                best_len = len;
                best_i = i;
            }
        }
        let a = verts[best_i];
        let b = verts[(best_i + 1) % m];
        let edge = b - a;
        let left_n = Vec2::new(-edge.y, edge.x).normalize();
        let mid = Point::new(0.5 * (a.x + b.x), 0.5 * (a.y + b.y));
        let probe = mid + left_n * 1e-2;
        let sign = if point_inside(&raw_polys, &poly_aabbs, probe, rule) { -1.0 } else { 1.0 };

        let normals: Vec<Vec2> = (0..m)
            .map(|i| {
                let e = verts[(i + 1) % m] - verts[i];
                let len = e.hypot();
                if len < 1e-9 { Vec2::new(0.0, -1.0) } else { Vec2::new(-e.y / len, e.x / len) * sign }
            })
            .collect();

        let bisectors: Vec<Vec2> = (0..m)
            .map(|i| {
                let n0 = normals[(i + m - 1) % m];
                let n1 = normals[i];
                let sum = n0 + n1;
                let sl = sum.hypot();
                if sl < 1e-6 {
                    n1
                } else {
                    let u = sum / sl;
                    let denom = u.dot(n1);
                    let scale = if denom.abs() > 0.2 { (1.0 / denom).clamp(1.0, 4.0) } else { 4.0 };
                    u * scale
                }
            })
            .collect();

        // Approximate ridge collision distance for each vertex moving inward along `-bisector`
        // using the spatial grid, bounded by the bevel size (`max_depth`).
        let max_in: Vec<f64> = match (max_depth, grid.as_mut()) {
            (Some(depth), Some(g)) => (0..m).map(|i| g.nearest_half_dist((pi, i), verts[i], -bisectors[i], depth)).collect(),
            _ => Vec::new(),
        };

        out.push(Poly { verts: verts.clone(), normals, bisectors, max_in });
    }
    out
}

fn ray_segment_dist(origin: Point, dir: Vec2, a: Point, b: Point) -> Option<f64> {
    let seg = b - a;
    let denom = dir.x * seg.y - dir.y * seg.x;
    if denom.abs() < 1e-9 {
        return None;
    }
    let ao = a - origin;
    let t = (ao.x * seg.y - ao.y * seg.x) / denom;
    let u = (ao.x * dir.y - ao.y * dir.x) / denom;
    (t > 1e-4 && (0.0..=1.0).contains(&u)).then_some(t)
}

fn point_inside(polys: &[Vec<Point>], aabbs: &[(f64, f64, f64, f64)], p: Point, rule: FillRule) -> bool {
    match rule {
        FillRule::EvenOdd => {
            let mut inside = false;
            for (verts, &(x0, y0, x1, y1)) in polys.iter().zip(aabbs) {
                if p.y < y0 || p.y > y1 || p.x > x1 {
                    continue;
                }
                let _ = x0;
                let m = verts.len();
                for i in 0..m {
                    let a = verts[i];
                    let b = verts[(i + 1) % m];
                    if (a.y > p.y) != (b.y > p.y) {
                        let x_int = a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
                        if p.x < x_int {
                            inside = !inside;
                        }
                    }
                }
            }
            inside
        }
        FillRule::NonZero => {
            let mut winding = 0i32;
            for (verts, &(x0, y0, x1, y1)) in polys.iter().zip(aabbs) {
                if p.x < x0 || p.x > x1 || p.y < y0 || p.y > y1 {
                    continue;
                }
                let m = verts.len();
                for i in 0..m {
                    let a = verts[i];
                    let b = verts[(i + 1) % m];
                    let cross = (b.x - a.x) * (p.y - a.y) - (p.x - a.x) * (b.y - a.y);
                    if a.y <= p.y {
                        if b.y > p.y && cross > 0.0 {
                            winding += 1;
                        }
                    } else if b.y <= p.y && cross < 0.0 {
                        winding -= 1;
                    }
                }
            }
            winding != 0
        }
    }
}

#[derive(Clone, Copy)]
struct Vec3 {
    x: f64,
    y: f64,
    z: f64,
}

impl Vec3 {
    fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
    fn dot(self, o: Self) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn normalized(self) -> Self {
        let l = (self.x * self.x + self.y * self.y + self.z * self.z).sqrt();
        if l < 1e-12 { Self::new(0.0, 0.0, 1.0) } else { Self::new(self.x / l, self.y / l, self.z / l) }
    }
}

impl std::ops::Add for Vec3 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

fn shade_color(base: Color, normal: Vec3, light: Vec3, half: Vec3, opts: &VectorBevel) -> Color {
    let [r, g, b] = base.to_rgb();
    let ndotl = normal.dot(light).clamp(0.0, 1.0);
    let contrast = (opts.contrast / 100.0).clamp(0.0, 1.0);
    let flat_ndotl = light.z.clamp(0.0, 1.0);
    // Relative diffuse delta so the flat top face keeps the base color exactly.
    let diff = (ndotl - flat_ndotl) * contrast;
    let spec = normal.dot(half).clamp(0.0, 1.0).powf(24.0) * (opts.highlight / 100.0);
    let flat_spec = half.z.clamp(0.0, 1.0).powf(24.0) * (opts.highlight / 100.0);
    let hl = (spec - flat_spec).max(0.0);

    let apply = |c: f32| -> f32 {
        let shaded = if diff < 0.0 { c * (1.0 + diff as f32).clamp(0.0, 1.0) } else { c + (1.0 - c) * (diff as f32 * 0.65).clamp(0.0, 1.0) };
        (shaded + (1.0 - shaded) * (hl as f32).clamp(0.0, 1.0)).clamp(0.0, 1.0)
    };
    Color::from_display_rgb([apply(r), apply(g), apply(b)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Rect, shapes};

    fn rect_node(color: Color, params: Value) -> Node {
        let mut n =
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        n.appearance.effects.push(Effect { id: VECTOR_BEVEL.into(), params, visible: true });
        n
    }

    /// A band whose two outlines cross too often to combine keeps both of them, filled even-odd.
    #[test]
    fn a_band_between_outlines_too_complex_to_combine_keeps_both() {
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
        let bars = |across: bool| {
            let bar = |i: u32| {
                let at = f64::from(i) * 0.5;
                shapes::rectangle(if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) }).subpaths
            };
            PathData::new((0..1100).flat_map(bar).collect())
        };
        let (across, down) = (bars(true), bars(false));
        let (band, rule) = band_between(&across, &down);
        assert_eq!((band.subpaths.len(), rule), (across.subpaths.len() + down.subpaths.len(), FillRule::EvenOdd));
        assert!(band_between(&band, &band).0.is_empty(), "nothing lies between equal outlines");

        let square = |by: f64| shapes::rectangle(Rect::new(by, by, 100.0 - by, 100.0 - by));
        let (band, rule) = band_between(&square(0.0), &square(10.0));
        assert_eq!(rule, FillRule::NonZero);
        assert!((craft_pathops::area(&band, rule) - 3600.0).abs() < 1e-6, "100 x 100 without 80 x 80");
    }

    #[test]
    fn all_15_profiles_sample_in_unit_range() {
        assert_eq!(PROFILES.len(), 15);
        for (id, _) in PROFILES {
            let pts = profile_points(id, 8);
            assert!(pts.len() >= 2, "{id}");
            assert!((pts.first().unwrap().0 - 0.0).abs() < 1e-9, "{id} starts at 0");
            assert!((pts.last().unwrap().0 - 1.0).abs() < 1e-9, "{id} ends at 1");
            for w in pts.windows(2) {
                assert!(w[1].0 > w[0].0, "{id} strictly increasing t: {pts:?}");
            }
            for &(_, h) in &pts {
                assert!((-0.01..=1.01).contains(&h), "{id} height out of range: {h}");
            }
        }
    }

    #[test]
    fn flat_inside_bevel_builds_lit_facets_and_cap() {
        let doc = Document::new(200.0, 200.0);
        let base = Color::rgb8(110, 120, 230);
        let n = rect_node(base, json!({"profile": "flat", "direction": "inside", "size": 16.0}));
        let art = vector_bevel_art(&doc, &n).expect("vector bevel art");
        let children = art.children().expect("group children");
        assert_eq!(children.len(), 2, "one bevel band clip group plus flat top cap");
        // The top-left lit facet must differ from the bottom-right shadowed facet.
        let band = children[0].children().expect("band children");
        let colors: Vec<[f32; 3]> = band
            .iter()
            .skip(2)
            .filter_map(|c| match c.appearance.fill_paint() {
                Paint::Solid { color, .. } => Some(color.to_rgb()),
                _ => None,
            })
            .collect();
        assert!(colors.len() >= 4, "four facets for a rectangle: {colors:?}");
        let max_r = colors.iter().map(|c| c[0]).fold(0.0f32, f32::max);
        let min_r = colors.iter().map(|c| c[0]).fold(1.0f32, f32::min);
        assert!(max_r - min_r > 0.15, "lit and shadowed facets should contrast clearly: {colors:?}");
    }

    #[test]
    fn outside_bevel_expands_bounds_and_sets_reach() {
        let doc = Document::new(200.0, 200.0);
        let n = rect_node(Color::rgb8(240, 140, 40), json!({"profile": "rounded", "direction": "outside", "join": "round", "size": 10.0}));
        assert!((reach(&n) - 10.0).abs() < 1e-9);
        let art = vector_bevel_art(&doc, &n).expect("outside bevel art");
        let b = art.visual_bounds().expect("bounds");
        assert!(b.x0 <= -9.5 && b.y0 <= -9.5 && b.x1 >= 109.5 && b.y1 >= 109.5, "outside bevel expands bounds: {b:?}");
    }

    #[test]
    fn full_size_bevel_on_circle_builds_without_error() {
        let doc = Document::new(200.0, 200.0);
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 80.0, 80.0));
        let mut n = Node::path(NodeId(2), circle, Appearance::basic(Paint::solid(Color::rgb8(200, 110, 170)), Paint::None, 0.0));
        n.appearance.effects.push(Effect {
            id: VECTOR_BEVEL.into(),
            params: json!({"profile": "rounded", "direction": "inside", "size": 50.0, "steps": 6}),
            visible: true,
        });
        let art = vector_bevel_art(&doc, &n).expect("sphere-like bevel");
        assert!(!art.children().unwrap().is_empty());
    }

    #[test]
    fn every_profile_and_join_produces_vector_art() {
        let doc = Document::new(200.0, 200.0);
        for (id, _) in PROFILES {
            for join in ["miter", "round", "bevel"] {
                let n = rect_node(Color::rgb8(90, 200, 160), json!({"profile": id, "join": join, "size": 14.0, "steps": 4}));
                let art = vector_bevel_art(&doc, &n).unwrap_or_else(|| panic!("{id}/{join} produced no art"));
                assert!(!art.children().unwrap().is_empty(), "{id}/{join} empty");
            }
        }
    }

    #[test]
    fn outside_miter_reach_includes_miter_limit() {
        let miter = rect_node(Color::rgb8(240, 140, 40), json!({"direction": "outside", "join": "miter", "size": 10.0}));
        let round = rect_node(Color::rgb8(240, 140, 40), json!({"direction": "outside", "join": "round", "size": 10.0}));
        let inside = rect_node(Color::rgb8(240, 140, 40), json!({"direction": "inside", "join": "miter", "size": 10.0}));
        assert!((reach(&miter) - 40.0).abs() < 1e-9);
        assert!((reach(&round) - 10.0).abs() < 1e-9);
        assert!((reach(&inside) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn hidden_top_fill_is_skipped_and_visible_fill_used() {
        let doc = Document::new(200.0, 200.0);
        let mut n = rect_node(Color::rgb8(220, 40, 40), json!({"profile": "flat", "size": 10.0}));
        let mut hidden = vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb8(20, 20, 240)));
        hidden.visible = false;
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(hidden));
        let art = vector_bevel_art(&doc, &n).expect("bevel art");
        let cap = art.children().unwrap().last().unwrap();
        let Paint::Solid { color, .. } = cap.appearance.fill_paint() else { panic!("solid cap") };
        let [r, _, b] = color.to_rgb();
        assert!(r > b, "visible red fill should win over hidden blue fill: {:?}", [r, b]);
    }

    #[test]
    fn outside_bevel_cap_neutralizes_object_compositing_and_keeps_mask() {
        let doc = Document::new(200.0, 200.0);
        let mut n = rect_node(Color::rgb8(100, 180, 220), json!({"profile": "flat", "direction": "outside", "size": 8.0}));
        n.opacity = 0.5;
        n.isolate = true;
        n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({"x": 4.0, "y": 4.0}), visible: true });
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask {
            art: Arc::new(Node::path(NodeId(99), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default())),
            clip: true,
            invert: false,
            disabled: false,
            linked: true,
        }));
        let art = vector_bevel_art(&doc, &n).expect("outside bevel art");
        assert!((art.opacity - 0.5).abs() < 1e-6);
        assert!(art.isolate);
        assert!(art.extras().mask.is_some(), "wrapper keeps opacity mask");
        assert!(art.appearance.effects.iter().any(|e| e.id == "stylize.dropShadow"), "wrapper keeps raster effect");
        let cap = art.children().unwrap().last().unwrap();
        assert!((cap.opacity - 1.0).abs() < 1e-6, "cap must not double-apply opacity");
        assert!(!cap.isolate);
        assert!(cap.extras().mask.is_none());
    }

    #[test]
    fn even_odd_same_winding_hole_survives_inside_bevel() {
        let doc = Document::new(200.0, 200.0);
        let mut outer = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
        let inner = shapes::rectangle(Rect::new(30.0, 30.0, 70.0, 70.0));
        outer.subpaths.extend(inner.subpaths);
        let mut n = Node::path(NodeId(3), outer, Appearance::basic(Paint::solid(Color::rgb8(80, 160, 240)), Paint::None, 0.0));
        if let NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = FillRule::EvenOdd;
        }
        n.appearance.effects.push(Effect { id: VECTOR_BEVEL.into(), params: json!({"profile": "flat", "size": 8.0}), visible: true });
        let art = vector_bevel_art(&doc, &n).expect("even-odd bevel");
        let cap = art.children().unwrap().last().unwrap();
        let NodeKind::Path { path, .. } = &cap.kind else { panic!("cap path") };
        assert!(path.subpaths.len() >= 2, "inner hole contour must survive: {} subpath(s)", path.subpaths.len());
    }

    #[test]
    fn clipping_group_stays_clipping_when_beveled() {
        let doc = Document::new(200.0, 200.0);
        let clip_child = Arc::new(Node::new(
            NodeId(10),
            NodeKind::Path {
                path: shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)),
                rule: FillRule::NonZero,
                live: None,
                clipping: true,
                guide: false,
            },
        ));
        let rect = Arc::new(Node::path(
            NodeId(11),
            shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)),
            Appearance::basic(Paint::solid(Color::rgb8(200, 100, 50)), Paint::None, 0.0),
        ));
        let mut group = Node::new(NodeId(12), NodeKind::Group { children: vec![clip_child, rect], clip: true });
        group.appearance.effects.push(Effect { id: VECTOR_BEVEL.into(), params: json!({"profile": "flat", "size": 8.0}), visible: true });
        let art = vector_bevel_art(&doc, &group).expect("clip group bevel");
        assert!(matches!(art.kind, NodeKind::Group { clip: true, .. }));
        assert_eq!(art.children().unwrap()[0].id, NodeId(10), "clipping path stays first and un-beveled");
    }

    #[test]
    fn hidden_clipping_child_stays_at_index_zero() {
        let doc = Document::new(200.0, 200.0);
        let mut clip_node = Node::new(
            NodeId(20),
            NodeKind::Path {
                path: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)),
                rule: FillRule::NonZero,
                live: None,
                clipping: true,
                guide: false,
            },
        );
        clip_node.visible = false;
        let rect = Arc::new(Node::path(
            NodeId(21),
            shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)),
            Appearance::basic(Paint::solid(Color::rgb8(200, 100, 50)), Paint::None, 0.0),
        ));
        let mut group = Node::new(NodeId(22), NodeKind::Group { children: vec![Arc::new(clip_node), rect], clip: true });
        group.appearance.effects.push(Effect { id: VECTOR_BEVEL.into(), params: json!({"profile": "flat", "size": 8.0}), visible: true });
        let art = vector_bevel_art(&doc, &group).expect("hidden clip group bevel");
        let kids = art.children().unwrap();
        assert!(matches!(art.kind, NodeKind::Group { clip: true, .. }));
        assert_eq!(kids.len(), 2);
        assert_eq!(kids[0].id, NodeId(20), "hidden clipping path stays first and un-beveled");
        assert!(!kids[0].visible);
    }

    #[test]
    fn group_before_geom_applies_to_children_before_bevel() {
        let doc = Document::new(200.0, 200.0);
        let rect = Arc::new(Node::path(
            NodeId(30),
            shapes::rectangle(Rect::new(40.0, 40.0, 100.0, 100.0)),
            Appearance::basic(Paint::solid(Color::rgb8(80, 160, 240)), Paint::None, 0.0),
        ));
        let mut group = Node::new(NodeId(31), NodeKind::Group { children: vec![rect], clip: false });
        group.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 12.0}), visible: true });
        group.appearance.effects.push(Effect { id: VECTOR_BEVEL.into(), params: json!({"profile": "flat", "size": 6.0}), visible: true });
        let art = vector_bevel_art(&doc, &group).expect("offset+bevel group");
        let b = art.visual_bounds().expect("bounds");
        assert!(b.x0 <= 29.0 && b.y0 <= 29.0 && b.x1 >= 111.0 && b.y1 >= 111.0, "expected offset path expansion, got {b:?}");
    }

    /// A Warp after the bevel is measured without the strokes over the facets, for a path and for a
    /// group, with ids and with the id 0 that the steps of a blend have.
    #[test]
    fn an_effect_after_the_bevel_measures_a_blend_step_as_its_source() {
        let doc = Document::new(400.0, 400.0);
        let effects = |measured: bool| {
            let warp = json!({"bend": 50, "version": 1, "strokeBounds": measured});
            vec![
                Effect { id: VECTOR_BEVEL.into(), params: json!({"profile": "flat", "direction": "inside", "size": 12.0}), visible: true },
                Effect { id: "warp.arc".into(), params: warp, visible: true },
            ]
        };
        let path = |id: u64| {
            let paint = Appearance::basic(Paint::solid(Color::rgb8(60, 120, 200)), Paint::solid(Color::BLACK), 20.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), paint)
        };
        let group = |id: u64, member: u64| Node::group(NodeId(id), vec![Arc::new(path(member))]);
        let bent = |mut n: Node, measured: bool| {
            n.appearance.effects = effects(measured);
            vector_bevel_art(&doc, &n).expect("a warped bevel").geometric_bounds().expect("bounds")
        };
        for (what, source, step) in [("path", path(1), path(0)), ("group", group(1, 2), group(0, 0))] {
            let plain = bent(source.clone(), false);
            assert_eq!([bent(source, true), bent(step, true)], [plain, plain], "{what}");
        }
    }

    /// A Warp after the bevel measures the stroke of an open type path, which the bevel leaves as it is, for
    /// type with an id and for type with the id 0 that the steps of a blend have.
    #[test]
    fn an_effect_after_the_bevel_measures_the_stroke_of_an_open_type_path() {
        let doc = Document::new(400.0, 400.0);
        // The outlines of type are pieces with its id.
        let bent = |id: u64, measured: bool| {
            let fill = Appearance::basic(Paint::solid(Color::rgb8(60, 120, 200)), Paint::None, 0.0);
            let letter = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), fill);
            let line = PathData::single(craft_geom::SubPath::polyline(&[Point::new(0.0, 120.0), Point::new(100.0, 120.0)], false));
            let line = Node::path(NodeId(id), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0));
            let mut outlines = Node::group(NodeId(id), vec![Arc::new(line), Arc::new(letter)]);
            let bevel = json!({"profile": "flat", "direction": "inside", "size": 12.0});
            let warp = json!({"bend": 50, "version": 1, "strokeBounds": measured});
            outlines.appearance.effects.push(Effect { id: VECTOR_BEVEL.into(), params: bevel, visible: true });
            outlines.appearance.effects.push(Effect { id: "warp.arc".into(), params: warp, visible: true });
            let art = beveled(&doc, &outlines, None, ArtOf::Object).expect("a warped bevel");
            art.geometric_bounds().expect("bounds")
        };
        assert_eq!(bent(20, true), bent(0, true));
        assert_ne!(bent(20, true), bent(20, false), "the stroke of the path counts");
    }

    #[test]
    fn clipped_group_before_geom_transforms_clip_and_keeps_hidden_child() {
        let doc = Document::new(400.0, 400.0);
        let clip_child = Arc::new(Node::new(
            NodeId(40),
            NodeKind::Path {
                path: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)),
                rule: FillRule::NonZero,
                live: None,
                clipping: true,
                guide: false,
            },
        ));
        let vis_child = Arc::new(Node::path(
            NodeId(41),
            shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 50.0)),
            Appearance::basic(Paint::solid(Color::rgb8(80, 160, 240)), Paint::None, 0.0),
        ));
        let mut hidden_child = Node::path(
            NodeId(42),
            shapes::rectangle(Rect::new(15.0, 15.0, 45.0, 45.0)),
            Appearance::basic(Paint::solid(Color::rgb8(240, 80, 80)), Paint::None, 0.0),
        );
        hidden_child.visible = false;
        let mut group = Node::new(NodeId(43), NodeKind::Group { children: vec![clip_child, vis_child, Arc::new(hidden_child)], clip: true });
        group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 100.0}), visible: true });
        group.appearance.effects.push(Effect { id: VECTOR_BEVEL.into(), params: json!({"profile": "flat", "size": 6.0}), visible: true });
        let art = vector_bevel_art(&doc, &group).expect("clipped transform+bevel group");
        let kids = art.children().unwrap();
        assert_eq!(kids.len(), 3, "hidden child must be preserved");
        assert!(!kids[2].visible, "hidden child remains hidden");
        assert_eq!(kids[0].id, NodeId(40));
        let clip_b = kids[0].visual_bounds().expect("clip bounds");
        assert!(clip_b.x0 >= 99.0 && clip_b.x1 >= 159.0, "clipping child must move with group, got {clip_b:?}");
    }

    #[test]
    fn non_beveled_children_stay_in_a_beveled_group() {
        let doc = Document::new(200.0, 200.0);
        let rect = Arc::new(Node::path(
            NodeId(50),
            shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)),
            Appearance::basic(Paint::solid(Color::rgb8(80, 140, 220)), Paint::None, 0.0),
        ));
        let line = Arc::new(Node::path(
            NodeId(51),
            PathData::single(craft_geom::SubPath::polyline(&[Point::new(0.0, 120.0), Point::new(100.0, 120.0)], false)),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0),
        ));
        let img = Arc::new(Node::new(
            NodeId(52),
            NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
                key: "img".into(),
                width: 20,
                height: 20,
                xf: craft_geom::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        ));
        let mut group = Node::new(NodeId(53), NodeKind::Group { children: vec![rect, line, img], clip: false });
        group.appearance.effects.push(Effect { id: VECTOR_BEVEL.into(), params: json!({"profile": "flat", "size": 8.0}), visible: true });
        let art = vector_bevel_art(&doc, &group).expect("beveled group");
        let kids = art.children().expect("group children");
        assert_eq!(kids.len(), 3, "open path and image must stay in the beveled group");
        assert_eq!(kids[1].id, NodeId(51), "open line stays unchanged");
        assert_eq!(kids[2].id, NodeId(52), "image stays unchanged");
        assert!(matches!(kids[2].kind, NodeKind::Image(_)));
    }

    /// A Pathfinder effect listed after the bevel stays on the facets of a group and off those of a path.
    #[test]
    fn the_facets_of_a_path_do_not_carry_its_pathfinder_effect() {
        let doc = Document::new(200.0, 200.0);
        let add = Effect { id: "pathfinder.add".into(), params: json!({}), visible: true };
        let mut path = rect_node(Color::rgb8(110, 120, 230), json!({"size": 16.0}));
        let mut group = Node::group(NodeId(2), vec![Arc::new(path.clone())]);
        group.appearance.effects = path.appearance.effects.clone();
        path.appearance.effects.push(add.clone());
        group.appearance.effects.push(add.clone());
        assert!(vector_bevel_art(&doc, &path).expect("beveled path").appearance.effects.is_empty());
        assert_eq!(vector_bevel_art(&doc, &group).expect("beveled group").appearance.effects, [add]);
    }

    /// The group `id` with `effects`, of two squares of 100 pt whose left edges are at `x`.
    fn squares(id: u64, x: [f64; 2], effects: Vec<Effect>) -> Node {
        let square = |(i, x): (u64, f64)| {
            let paint = Appearance::basic(Paint::solid(Color::rgb8(110, 120, 230)), Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id + i), shapes::rectangle(Rect::new(x, 0.0, x + 100.0, 100.0)), paint))
        };
        let mut group = Node::group(NodeId(id), vec![square((1, x[0])), square((2, x[1]))]);
        group.appearance.effects = effects;
        group
    }

    fn fx(id: &str, params: Value) -> Effect {
        Effect { id: id.into(), params, visible: true }
    }

    /// The left and right edges of the bevel of `n`.
    fn beveled_span(n: &Node) -> [i64; 2] {
        let bounds = vector_bevel_art(&Document::new(400.0, 200.0), n).expect("a bevel").visual_bounds().expect("bounds");
        [bounds.x0.round() as i64, bounds.x1.round() as i64]
    }

    /// A Pathfinder effect listed before the bevel combines the members of the group before they get
    /// facets, in a group inside the beveled one too, and one listed after it stays on the facets.
    #[test]
    fn a_pathfinder_effect_before_the_bevel_combines_the_members_first() {
        let bevel = || fx(VECTOR_BEVEL, json!({"size": 8.0}));
        let intersect = || fx("pathfinder.intersect", json!({}));
        let overlap = [0.0, 60.0];
        assert_eq!(beveled_span(&squares(10, overlap, vec![bevel()])), [0, 160]);
        assert_eq!(beveled_span(&squares(10, overlap, vec![intersect(), bevel()])), [60, 100]);
        let moved = fx("distort.transform", json!({"moveH": 100.0}));
        assert_eq!(beveled_span(&squares(10, overlap, vec![intersect(), moved, bevel()])), [160, 200]);

        let mut outer = Node::group(NodeId(20), vec![Arc::new(squares(10, overlap, vec![intersect()]))]);
        outer.appearance.effects.push(bevel());
        assert_eq!(beveled_span(&outer), [60, 100]);

        let after = squares(10, overlap, vec![bevel(), intersect()]);
        assert_eq!(beveled_span(&after), [0, 160]);
        assert_eq!(vector_bevel_art(&Document::new(400.0, 200.0), &after).expect("a bevel").appearance.effects, [intersect()]);
    }

    /// The shape modes of a compound shape combine its members before they get facets.
    #[test]
    fn the_members_of_a_compound_shape_combine_before_the_bevel() {
        let mut shape = squares(10, [0.0, 60.0], vec![fx(VECTOR_BEVEL, json!({"size": 8.0}))]);
        shape.appearance.items = Appearance::basic(Paint::solid(Color::rgb8(210, 30, 30)), Paint::None, 0.0).items;
        shape.extras_mut().compound_shape = true;
        assert_eq!(beveled_span(&shape), [0, 160]);
        Arc::make_mut(&mut shape.children_mut().unwrap()[1]).extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        assert_eq!(beveled_span(&shape), [0, 60]);
    }

    /// The own stroke of a beveled group keeps its geometry and raster effects on each of its paths.
    #[test]
    fn the_own_stroke_of_a_beveled_group_keeps_its_effects() {
        let mut group = squares(10, [0.0, 120.0], vec![fx(VECTOR_BEVEL, json!({"size": 8.0}))]);
        let black = Paint::solid(Color::BLACK);
        let effects = vec![fx("path.offsetPath", json!({"offset": 10.0})), fx("blur.gaussian", json!({"radius": 3.0}))];
        group.appearance.items = Appearance::basic(Paint::None, black.clone(), 4.0).items;
        for item in group.appearance.items.iter_mut().filter(|i| !i.is_fill()) {
            item.effects_mut().clone_from(&effects);
        }
        let art = vector_bevel_art(&Document::new(400.0, 200.0), &group).expect("a bevel");
        let mut kept = vec![];
        art.walk(&mut |n| {
            if n.path_data().is_some() {
                kept.extend(n.appearance.items.iter().filter(|i| !i.is_fill() && *i.paint() == black).map(|i| i.effects().clone()));
            }
        });
        assert_eq!(kept, [effects.clone(), effects]);
    }

    /// The own fill of a beveled group gets facets, and its own stroke stays a stroke over them.
    #[test]
    fn the_own_fill_and_stroke_of_a_beveled_group_are_drawn() {
        let mut group = squares(10, [0.0, 120.0], vec![fx(VECTOR_BEVEL, json!({"profile": "flatTopFrame", "size": 8.0}))]);
        let (red, black) = (Paint::solid(Color::rgb8(210, 30, 30)), Paint::solid(Color::BLACK));
        group.appearance.items = Appearance::basic(red.clone(), black.clone(), 4.0).items;
        let art = vector_bevel_art(&Document::new(400.0, 200.0), &group).expect("a bevel");
        let (mut fills, mut strokes) = (vec![], vec![]);
        art.walk(&mut |n| {
            if n.path_data().is_some() {
                fills.push(n.appearance.fill_paint());
                let width = n.geometric_bounds().map(|b| b.width().round());
                let stroke = n.appearance.stroke().filter(|s| !s.paint.is_none());
                strokes.extend(stroke.map(|s| (s.paint.clone(), n.appearance.fill_paint(), width)));
            }
        });
        assert!(fills.contains(&red), "flat faces in the fill of the group");
        let square = (black, Paint::None, Some(100.0));
        assert_eq!(strokes, [square.clone(), square]);

        group.appearance.items[0].effects_mut().push(fx("path.offsetPath", json!({"offset": 10.0})));
        assert_eq!(beveled_span(&group), [-10, 230], "the facets of the fill go by its own effect");
        // Copies that a Transform effect of the fill makes with its strokes and effects are paths of their own.
        *group.appearance.items[0].effects_mut() = vec![fx("distort.transform", json!({"moveH": 300.0, "copies": 1, "strokes": true}))];
        assert_eq!(beveled_span(&group)[1], 520, "the facets reach the right edge of the fill copy");
    }

    /// The opacity, blend mode and raster effects of the own fill of a group go on its facets.
    #[test]
    fn the_facets_of_an_own_fill_keep_its_transparency() {
        let mut group = squares(10, [0.0, 120.0], vec![fx(VECTOR_BEVEL, json!({"size": 8.0}))]);
        group.children_mut().unwrap().truncate(1);
        let blur = fx("blur.gaussian", json!({"radius": 3.0}));
        let mut fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(210, 30, 30))));
        fill.effects_mut().push(blur.clone());
        if let AppearanceItem::Fill(f) = &mut fill {
            (f.opacity, f.blend) = (0.5, BlendMode::Multiply);
        }
        group.appearance.items = vec![fill];
        let art = vector_bevel_art(&Document::new(400.0, 200.0), &group).expect("a bevel");
        let facets = art.children().and_then(|kids| kids.last()).expect("the facets of the fill");
        assert_eq!((facets.opacity, facets.blend), (0.5, BlendMode::Multiply));
        assert_eq!(facets.appearance.effects, [blur]);
    }

    #[test]
    fn each_blurred_transform_copy_keeps_its_member_strokes_after_beveling() {
        let mut group = squares(
            10,
            [0.0, 120.0],
            vec![
                fx("blur.gaussian", json!({"radius": 3.0})),
                fx("distort.transform", json!({"moveH": 240.0, "copies": 1})),
                fx(VECTOR_BEVEL, json!({"size": 8.0})),
            ],
        );
        group.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(210, 30, 30))))];
        let stroke = Paint::solid(Color::BLACK);
        let members = group.children_mut().unwrap();
        let member_count = members.len();
        for member in members {
            let fill = member.appearance.fill_paint();
            Arc::make_mut(member).appearance = Appearance::basic(fill, stroke.clone(), 4.0).into();
        }
        let art = vector_bevel_art(&Document::new(500.0, 200.0), &group).expect("a bevel");
        let copies = art.children().expect("the original and its copy");
        assert_eq!(copies.len(), 2);
        for copy in copies {
            let mut strokes = 0;
            copy.walk(&mut |n| {
                if n.path_data().is_some() && n.appearance.stroke().is_some_and(|s| s.visible && s.paint == stroke) {
                    strokes += 1;
                }
            });
            assert_eq!(strokes, member_count);
        }
    }

    /// The original shapes of a Shaper group, its first member, get no facets.
    #[test]
    fn the_original_shapes_of_a_shaper_group_get_no_facets() {
        let mut group = squares(10, [300.0, 0.0], vec![fx(VECTOR_BEVEL, json!({"size": 8.0}))]);
        group.extras_mut().shaper = Some(Box::default());
        assert_eq!(beveled_span(&group), [0, 100]);
    }

    /// The fill and the stroke of a letter that another one crosses are beveled from one path.
    #[test]
    fn stroked_type_is_beveled_from_one_path() {
        let style = vectorcraft_doc::CharStyle {
            size: 100.0,
            fill: Paint::solid(Color::BLACK),
            stroke: Paint::solid(Color::rgb8(210, 30, 30)),
            stroke_width: 4.0,
            ..Default::default()
        };
        let text = vectorcraft_text::test_fonts::crossed_type(Point::ZERO, false, style).unwrap();
        let mut n = Node::new(NodeId(30), NodeKind::Text(Box::new(text)));
        n.appearance.effects.push(fx(VECTOR_BEVEL, json!({"size": 2.0})));
        let doc = Document::new(200.0, 200.0);
        assert_eq!(vector_bevel_art(&doc, &n).expect("a bevel").children().map(Vec::len), Some(1));
        let bevel = n.appearance.effects.clone();
        n.appearance.effects.clear();
        let mut group = Node::group(NodeId(31), vec![Arc::new(n)]);
        group.appearance.effects = bevel;
        let art = vector_bevel_art(&doc, &group).expect("a bevel");
        assert_eq!(art.children().and_then(|kids| kids[0].children()).map(Vec::len), Some(1));
    }

    #[test]
    fn inside_bevel_preserves_strokes_on_top() {
        let doc = Document::new(200.0, 200.0);
        let stroke_color = Color::rgb8(210, 30, 30);
        let mut n = Node::path(
            NodeId(60),
            shapes::rectangle(Rect::new(10.0, 10.0, 110.0, 110.0)),
            Appearance::basic(Paint::solid(Color::rgb8(60, 120, 200)), Paint::solid(stroke_color), 4.0),
        );
        n.appearance.effects.push(Effect {
            id: VECTOR_BEVEL.into(),
            params: json!({"profile": "flat", "direction": "inside", "size": 12.0}),
            visible: true,
        });
        let art = vector_bevel_art(&doc, &n).expect("stroked bevel");
        let kids = art.children().expect("children");
        let top = kids.last().expect("stroke overlay on top");
        let stroke = top.appearance.stroke().expect("stroke preserved on top");
        assert!((stroke.width - 4.0).abs() < 1e-6);
        assert_eq!(stroke.paint, Paint::solid(stroke_color));
    }

    #[test]
    fn flat_faces_preserve_cmyk_and_spot_fill_color() {
        let doc = Document::new(200.0, 200.0);
        let cmyk = Color::Cmyk { c: 0.8, m: 0.2, y: 0.0, k: 0.1 };
        let n = rect_node(cmyk, json!({"profile": "flatTopFrame", "direction": "inside", "size": 10.0}));
        let art = vector_bevel_art(&doc, &n).expect("cmyk bevel");
        let cap = art.children().unwrap().last().expect("cap");
        assert_eq!(cap.appearance.fill_paint(), Paint::solid(cmyk), "flat cap must preserve original CMYK fill");
    }

    #[test]
    fn a_guide_in_a_beveled_group_stays_a_guide() {
        let doc = Document::new(200.0, 200.0);
        let mut square = rect_node(Color::BLACK, json!({"size": 10.0}));
        let effects = std::mem::take(&mut square.appearance.effects);
        let mut guide = Node::path(NodeId(2), shapes::rectangle(Rect::new(120.0, 0.0, 180.0, 60.0)), Appearance::default());
        let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("a path") };
        *is_guide = true;
        let mut group = Node::group(NodeId(3), vec![Arc::new(square), Arc::new(guide)]);
        group.appearance.effects = effects;
        let art = vector_bevel_art(&doc, &group).expect("beveled group");
        let members = art.children().unwrap();
        assert_eq!(members.iter().map(|c| c.children().is_some()).collect::<Vec<_>>(), [true, false], "only the square has facets");
        assert!(members[1].is_guide());
    }

    /// A layer that holds a sublayer with these options, which holds `square`.
    fn layer_around(square: Node, is_template: bool, prints: bool) -> Node {
        let layer = |id, name| Node::layer(NodeId(id), name, vectorcraft_doc::LayerColor::Preset(1));
        let (mut outer, mut sublayer) = (layer(3, "Art"), layer(2, "Notes"));
        if let NodeKind::Layer { template, printable, children, .. } = &mut sublayer.kind {
            (*template, *printable, *children) = (is_template, prints, vec![Arc::new(square)]);
        }
        outer.children_mut().expect("a layer").push(Arc::new(sublayer));
        outer
    }

    #[test]
    fn the_facets_of_a_sublayer_that_is_left_out_of_exports_keep_its_options() {
        let doc = Document::new(200.0, 200.0);
        for (is_template, prints) in [(true, true), (true, false), (false, false), (false, true)] {
            let mut square = rect_node(Color::BLACK, json!({"size": 10.0}));
            let effects = std::mem::take(&mut square.appearance.effects);
            let mut layer = layer_around(square, is_template, prints);
            layer.appearance.effects = effects;
            let art = vector_bevel_art(&doc, &layer).expect("a beveled layer");
            let members = art.children().expect("its members");
            assert_eq!(members.len(), 1);
            let options = match members[0].kind {
                NodeKind::Layer { template, printable, .. } => (template, printable),
                _ => (false, true),
            };
            assert_eq!(options, (is_template, prints));
            let squares = members[0].children().expect("the sublayer's art");
            assert_eq!(squares.iter().map(|c| c.children().is_some()).collect::<Vec<_>>(), [true], "the square has facets");
        }
    }

    /// The object that a Vector Halftone samples has facets for the beveled art of a sublayer, except for that of
    /// a template layer, which makes no dots.
    #[test]
    fn a_beveled_template_sublayer_is_not_replaced_by_its_facets() {
        let doc = Document::new(200.0, 200.0);
        for is_template in [true, false] {
            let layer = layer_around(rect_node(Color::BLACK, json!({"size": 10.0})), is_template, true);
            assert_eq!(beveled_object(&doc, &layer).is_none(), is_template, "bevel on the square");
            let mut layer = layer_around(rect_node(Color::BLACK, json!({"size": 10.0})), is_template, true);
            let sublayer = Arc::make_mut(&mut layer.children_mut().expect("a layer")[0]);
            let square = Arc::make_mut(&mut sublayer.children_mut().expect("a sublayer")[0]);
            let effects = std::mem::take(&mut square.appearance.effects);
            sublayer.appearance.effects = effects;
            assert_eq!(beveled_object(&doc, &layer).is_none(), is_template, "bevel on the sublayer");
        }
    }

    #[test]
    fn spatial_grid_handles_many_contours() {
        let doc = Document::new(1000.0, 1000.0);
        let base_ap = Appearance::basic(Paint::solid(Color::rgb8(90, 150, 210)), Paint::None, 0.0);
        let effect = Effect { id: VECTOR_BEVEL.into(), params: json!({"profile": "chiseled", "size": 10.0}), visible: true };
        let count_subpaths = |art: &Node| -> usize {
            art.children()
                .unwrap()
                .iter()
                .map(|c| match &c.kind {
                    NodeKind::Path { path, .. } => path.subpaths.len(),
                    _ => 0,
                })
                .sum()
        };
        let mut single_node = Node::path(NodeId(69), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), base_ap.clone());
        single_node.appearance.effects.push(effect.clone());
        let single_art = vector_bevel_art(&doc, &single_node).expect("1-contour bevel");
        let single_subpaths = count_subpaths(&single_art);
        assert!(single_subpaths > 0);

        let mut subpaths = Vec::new();
        for gx in 0..10 {
            for gy in 0..10 {
                let x = gx as f64 * 80.0;
                let y = gy as f64 * 80.0;
                subpaths.extend(shapes::rectangle(Rect::new(x, y, x + 60.0, y + 60.0)).subpaths);
            }
        }
        let mut n = Node::path(NodeId(70), PathData::new(subpaths), base_ap);
        n.appearance.effects.push(effect);
        let art = vector_bevel_art(&doc, &n).expect("100-contour bevel");
        assert_eq!(art.children().unwrap().len(), single_art.children().unwrap().len());
        assert_eq!(count_subpaths(&art), single_subpaths * 100);
    }
}
