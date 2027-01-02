use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};

use craft_geom::SubPath;
use vectorcraft_doc::handles::{handle_factor, scale_handles, scaled_by};
use vectorcraft_doc::live::{BlendPairMatches, BlendSpineMode};
use vectorcraft_doc::open_fills::{joins_members, settle_blend_art};
use vectorcraft_doc::{Effect, Knockout};
use vectorcraft_render::effects::{draws_without_knockout, settle_object_pieces, take_group_effects};

use super::super::expand::{
    LEFT_AS_THEY_ARE, PaintScope, before_expanding, before_steps, discard_own_paint, drop_unused_paint, paints_around_effects, paints_effects_under,
    refuse_painted, report_left_because,
};
use super::super::flatten::in_clipping_path;
use super::super::intertwine::{fit_expanded_wraps, fit_freed_wraps, marks_around};
use super::super::path::SegmentBend;
use super::super::textwrap_results::{warn_dropped, with_dropped};
use super::common::{
    DEFAULT_DISTANCE, DEFAULT_STEPS, ease_param, fix_ids, ids_json, is_blend, orientation_param, percent_param, selected_of, spacing_param,
    starts_param, whole_roots_param, wrap,
};
use super::mesh::index_param;
use super::{
    Affine, Anchor, Appearance, Arc, Beside, BlendDefaults, BlendOrientation, BlendSpacing, BlendSpec, Document, EngineError, Node, NodeId, NodeKind,
    Paint, PathData, Point, Result, Selection, Session, Spine, Value, Vec2, bad, f64_req, json, live, number_or, ok, str_param, switch_or,
};

/// The first blend among `roots`.
fn first_blend(d: &Document, roots: &[NodeId]) -> Option<Node> {
    roots.iter().filter_map(|r| d.node(*r)).find(|n| is_blend(n)).cloned()
}

/// Key objects of a blend made of `nodes` (paint order), their start points and the matches of
/// their closed contours: a blend among them gives its keys (with theirs, and the matches of its
/// pairs of keys), the other objects are keys themselves. The keys of a blend other than `base`, the
/// one that takes the others, take its text wrap options ([`Node::parts_with_text_wrap`]).
fn merge_keys(nodes: Vec<Arc<Node>>, starts: &[(NodeId, u32)], base: Option<NodeId>) -> (Vec<Arc<Node>>, Vec<Option<u32>>, Vec<BlendPairMatches>) {
    let (mut keys, mut st, mut matches) = (vec![], vec![], vec![]);
    for n in nodes {
        match &n.kind {
            NodeKind::Blend { children, spec } => {
                st.extend((0..children.len()).map(|i| spec.starts.get(i).copied().flatten()));
                matches.extend(vectorcraft_doc::blend::blend_matches(children, spec));
                let own = children.clone();
                keys.extend(if Some(n.id) == base { own } else { n.parts_with_text_wrap(own) });
            }
            _ => {
                st.push(starts.iter().find(|(id, _)| *id == n.id).map(|(_, a)| *a));
                keys.push(n);
            }
        }
    }
    if st.iter().all(Option::is_none) {
        st.clear();
    }
    (keys, st, matches)
}

/// The spine of a blend of `keys` made by giving blend `old` (spec `old_spec`) more keys: its
/// spine pinned, with a straight segment to each new key before or after its own (a closed spine
/// gives way to the straight lines between the keys).
fn extend_spine(spec: &mut BlendSpec, old: &[Arc<Node>], old_spec: &BlendSpec, keys: &[Arc<Node>]) {
    if old_spec.spine.is_none() {
        return;
    }
    let Some((mut path, anchors)) = live::pin_spine(old, old_spec) else { return };
    let Some(first) = old.first().and_then(|f| keys.iter().position(|k| k.id == f.id)) else { return };
    let Some(sp) = path.subpaths.first_mut().filter(|sp| !sp.closed) else { return };
    let center = |k: &Arc<Node>| craft_geom::Anchor::corner(k.geometric_bounds().map(|b| b.center()).unwrap_or_default());
    let before: Vec<_> = keys.iter().take(first).map(center).collect();
    let after: Vec<_> = keys.iter().skip(first + old.len()).map(center).collect();
    let shift = before.len();
    sp.anchors.splice(0..0, before);
    let n = sp.anchors.len();
    sp.anchors.extend(after);
    let mut ka: Vec<usize> = (0..shift).collect();
    ka.extend(anchors.iter().map(|a| a + shift));
    ka.extend(n..sp.anchors.len());
    spec.key_anchors = ka.iter().map(|a| u32::try_from(*a).unwrap_or(u32::MAX)).collect();
    spec.spine = Some(path);
}

/// Does `p` set easing (`easingType` or `ramp`)? Easing needs a spine.
fn gives_easing(p: &Value) -> bool {
    ["easingType", "ramp"].iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null()))
}

/// The Create Spine mode `p` gives as `key`, or `current` when it is omitted or null.
fn spine_mode_param(p: &Value, cmd: &str, key: &str, current: BlendSpineMode) -> Result<BlendSpineMode> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(current),
        Some(v) => v.as_str().and_then(BlendSpineMode::from_id).ok_or_else(|| bad(cmd, format!("`{key}` must be one of auto, always, never"))),
    }
}

pub(super) fn blend_make(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.blend.make";
    let roots = whole_roots_param(s, p, C)?;
    if roots.len() < 2 {
        return Err(bad(C, "select at least two objects"));
    }
    let doc = &s.doc()?.doc;
    let starts = starts_param(doc, p, &roots)?;
    // A start names one of the object's anchors, counted through its paths and subpaths.
    if let Some((id, i)) = starts.iter().find(|(id, i)| doc.node(*id).is_some_and(|n| *i as usize >= vectorcraft_doc::blend::start_anchor_count(n))) {
        return Err(bad(C, format!("start {i} is past the last anchor of object {}", id.0)));
    }
    if starts.iter().any(|(id, i)| doc.node(*id).is_some_and(|n| !vectorcraft_doc::blend::usable_start(n, *i as usize))) {
        return Err(bad(C, "an open path start must be an endpoint"));
    }
    let base = first_blend(doc, &roots);
    let defaults = s.prefs.blend_options.unwrap_or_default();
    // Create Spine applies to a new blend; one taking more keys keeps whether it has a spine.
    let create_spine = spine_mode_param(p, C, "createSpine", defaults.create_spine)?;
    let cur = match base.as_ref().map(|n| &n.kind) {
        Some(NodeKind::Blend { spec, .. }) => BlendDefaults { spacing: spec.spacing, orientation: spec.orientation, ..defaults },
        _ => defaults,
    };
    let spacing = spacing_param(p, C, cur.spacing)?;
    let orientation = orientation_param(p, C, cur.orientation)?;
    let (ease0, color0, no_spine) = match base.as_ref().map(|n| &n.kind) {
        Some(NodeKind::Blend { spec, .. }) => (spec.ease, spec.color_shift, spec.no_spine),
        _ => (Default::default(), 0.0, !create_spine.creates_spine()),
    };
    if no_spine && gives_easing(p) {
        return Err(bad(C, "the blend has no spine"));
    }
    let ease = ease_param(p, C, ease0)?;
    let color_shift = percent_param(p, C, "colorShift", color0, -100.0)?;
    let (rings0, edges0) = match base.as_ref().map(|n| &n.kind) {
        Some(NodeKind::Blend { spec, .. }) => (spec.rings, spec.stroke_edges),
        _ => (defaults.rings, defaults.stroke_edges),
    };
    let rings = switch_or(p, "rings", rings0, C)?;
    let stroke_edges = switch_or(p, "strokeEdges", edges0, C)?;
    let id = s.edit("Make Blend", |d, sel| {
        wrap(d, sel, &roots, C, |id, nodes| {
            // The blend among `nodes` has the text wrap options it takes along from a live object it left.
            let base = base.map(|b| nodes.iter().find(|n| n.id == b.id).map_or(b, |n| (**n).clone()));
            let (children, starts, matches) = merge_keys(nodes, &starts, base.as_ref().map(|b| b.id));
            // A blend taking more keys keeps its name, transparency, text wrap and spine; a new one is
            // a knockout group, so translucent steps don't show through each other, with the text wrap
            // options its keys share.
            let new = base.is_none();
            let mut n = base.unwrap_or_else(|| {
                let mut n = Node::new(id, NodeKind::Group { children: vec![], clip: false });
                n.knockout = vectorcraft_doc::Knockout::On;
                n
            });
            // Pairs of keys that were neighbors in a blend taken in keep their matches.
            let mut spec =
                BlendSpec { spacing, orientation, ease, color_shift, starts, no_spine, rings, stroke_edges, matches, ..Default::default() };
            if let NodeKind::Blend { children: old, spec: old_spec } = &n.kind {
                extend_spine(&mut spec, old, old_spec, &children);
            }
            spec.renumber_spine();
            spec.matches = vectorcraft_doc::blend::blend_matches(&children, &spec);
            n.id = id;
            n.kind = NodeKind::Blend { children, spec: Box::new(spec) };
            if new {
                n.gather_text_wrap();
            }
            n
        })
    })?;
    Ok(json!({ "id": id.0 }))
}

pub(super) fn blend_release(s: &mut Session, _: &Value) -> Result<Value> {
    let blends = selected_of(s, is_blend);
    let release = |d: &mut Document, sel: &mut Selection| {
        let before = d.clone();
        let (mut keys, mut spines, mut groups) = (vec![], vec![], vec![]);
        let mut released = Beside::replacing(d, &blends);
        for b in &blends {
            let Some(n) = d.node(*b).cloned() else { continue };
            let NodeKind::Blend { children, spec } = &n.kind else { continue };
            // The spine stays behind as a path that paints nothing, below the keys.
            let mut nodes = vec![];
            if let Some((path, _)) = live::blend_spine(children, spec) {
                let id = d.alloc_id();
                spines.push(id);
                nodes.push(Node::path(id, path, Appearance::basic(Paint::None, Paint::None, 0.0)));
            }
            keys.extend(children.iter().map(|c| c.id));
            // The keys take the blend's text wrap options, and the spine does not.
            nodes.extend(n.parts_with_text_wrap(children.clone()).into_iter().map(Arc::unwrap_or_clone));
            // What the blend itself carries stays on a group around what it gave back, but for the
            // text wrap options, which the keys take unless they are too large together, and the
            // visible Pathfinder effects, which would combine the keys. These stay where a 3D effect
            // builds faces from the keys (`take_group_effects`).
            if n.name.is_some()
                || n.opacity < 1.0
                || n.blend != vectorcraft_color::BlendMode::Normal
                || n.isolate
                || n.extras().mask.is_some()
                || !n.appearance.items.is_empty()
                || !n.effects_as_group().is_empty()
            {
                let mut g = n.clone();
                g.kind = NodeKind::Group { children: nodes.into_iter().map(Arc::new).collect(), clip: false };
                g.extras_mut().wrap = None;
                take_group_effects(d, &mut g, &n, || in_clipping_path(d, *b));
                if draws_without_knockout(d, &n, &g) {
                    g.knockout = Knockout::Off;
                }
                groups.push(g.id);
                nodes = vec![g];
            }
            released.put(d, *b, nodes)?;
        }
        released.finish(d)?;
        fit_freed_wraps(&before, d, keys.iter().copied())?;
        if groups.is_empty() {
            sel.set(spines.iter().chain(&keys).copied());
        } else {
            sel.set(groups.iter().copied());
        }
        Ok((keys, spines, groups))
    };
    let ((ids, spines, groups), wrap_dropped) = with_dropped(|| s.edit("Release Blend", release))?;
    let mut r = ids_json(&ids);
    r["spines"] = json!(spines.iter().map(|i| i.0).collect::<Vec<_>>());
    r["groups"] = json!(groups.iter().map(|i| i.0).collect::<Vec<_>>());
    warn_dropped(&mut r, wrap_dropped);
    Ok(r)
}

fn line_fraction(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn line_parameter(fraction: f64) -> f64 {
    0.5 - ((1.0 - 2.0 * fraction.clamp(0.0, 1.0)).asin() / 3.0).sin()
}

/// The piece and local curve parameter of a displayed segment after pinning splits it.
fn pinned_segment(mut seg: usize, mut t: f64, splits: &[(usize, f64, bool)]) -> (usize, f64, bool) {
    let mut divided = false;
    for &(inserted, at, line) in splits {
        if seg >= inserted {
            seg = seg.saturating_add(1);
        } else if seg == inserted - 1 {
            divided = true;
            // Splitting a straight segment resets its handles to its endpoints. Map the
            // distance fraction along the line, then invert that parameterization.
            let fraction = |u: f64| if line { line_fraction(u) } else { u };
            let (p, cut) = (fraction(t), fraction(at));
            let local = if t < at {
                p / cut
            } else {
                seg = inserted;
                (p - cut) / (1.0 - cut)
            };
            t = if line { line_parameter(local) } else { local };
        }
    }
    (seg, t, divided)
}

/// The blend `id` (default: the first selected), its spine pinned to its keys (see
/// [`vectorcraft_doc::blend::pin_spine_for_edit`]) and given to `f` with the key anchors, the keys,
/// the splits that pinned it and the outline displayed before them; the result is stored as the
/// blend's spine, one undo step. An edit that takes the blend past the canvas is refused, whether or
/// not the blend is selected.
fn edit_spine<T>(
    s: &mut Session,
    p: &Value,
    cmd: &str,
    label: &str,
    f: impl FnOnce(&mut SubPath, &mut Vec<usize>, &mut [Arc<Node>], &[(usize, f64, bool)], &SubPath) -> Result<T>,
) -> Result<T> {
    let id = match crate::cmd::object_param(p, "id", cmd)? {
        Some(id) => id,
        None => *selected_of(s, is_blend).first().ok_or_else(|| bad(cmd, "select a blend or give `id`"))?,
    };
    let c = cmd.to_string();
    // Every edit measures the selected objects already.
    let selected = s.doc()?.selection.contains(id);
    s.edit_with_unselected_geometry(
        label,
        move |d, _| {
            let Some(NodeKind::Blend { children, spec }) = d.node_mut(id).map(|n| &mut n.kind) else { return Err(bad(&c, "not a blend")) };
            let vectorcraft_doc::blend::EditableSpine { mut path, mut anchors, splits, displayed } =
                vectorcraft_doc::blend::pin_spine_for_edit(children, spec).ok_or_else(|| bad(&c, "the blend has no spine"))?;
            let sp = path.subpaths.first_mut().ok_or_else(|| bad(&c, "the blend has no spine"))?;
            let count = sp.anchors.len();
            let out = f(sp, &mut anchors, children, &splits, &displayed)?;
            if sp.anchors.len() != count {
                spec.renumber_spine();
            }
            spec.key_anchors = anchors.iter().map(|a| u32::try_from(*a).unwrap_or(u32::MAX)).collect();
            spec.spine = Some(path);
            Ok(out)
        },
        |_| (!selected).then_some(id),
    )
}

/// A point parameter that must be finite.
fn finite_point(p: &Value, cmd: &str) -> Result<Point> {
    let q = Point::new(f64_req(p, "x", cmd)?, f64_req(p, "y", cmd)?);
    if q.x.is_finite() && q.y.is_finite() && q.x.abs() < 1e9 && q.y.abs() < 1e9 { Ok(q) } else { Err(bad(cmd, "x and y must be finite")) }
}

/// Most spine points `with` names.
const MAX_SPINE_POINTS: usize = 10_000;

/// The optional `with` list of spine point indexes (empty when absent).
fn spine_points_param(p: &Value, cmd: &str) -> Result<Vec<usize>> {
    let Some(v) = p.get("with").filter(|v| !v.is_null()) else { return Ok(vec![]) };
    let wrong = || bad(cmd, "`with` must be a list of at most 10000 spine point indexes");
    let list = v.as_array().filter(|l| l.len() <= MAX_SPINE_POINTS).ok_or_else(wrong)?;
    list.iter().map(|i| i.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(wrong)).collect()
}

/// Check whether the edit leaves the displayed point as it is. Let the edit report missing points.
fn spine_point_unchanged(s: &Session, p: &Value, cmd: &str, index: usize, edit: impl Fn(&SubPath, Anchor) -> Option<Anchor>) -> Result<bool> {
    let id = match crate::cmd::object_param(p, "id", cmd)? {
        Some(id) => Some(id),
        None => selected_of(s, is_blend).first().copied(),
    };
    let d = &s.doc()?.doc;
    let Some(NodeKind::Blend { children, spec }) = id.and_then(|id| d.node(id)).map(|n| &n.kind) else { return Ok(false) };
    let Some((path, _)) = live::blend_spine(children, spec) else { return Ok(false) };
    let Some(spine) = path.subpaths.first() else { return Ok(false) };
    Ok(spine.anchors.get(index).is_some_and(|a| edit(spine, *a) == Some(*a)))
}

const MOVE_SPINE_ANCHOR: &str = "object.blend.spine.moveAnchor";

fn check_spine_handle_flags(handle: Option<bool>, independent: bool, symmetric: bool, link: bool) -> Result<()> {
    const C: &str = MOVE_SPINE_ANCHOR;
    if symmetric && independent {
        return Err(bad(C, "`independent` and `symmetric` cannot both be true"));
    }
    if symmetric && handle.is_none() {
        return Err(bad(C, "`symmetric` places a handle: give `handle`"));
    }
    if link && symmetric {
        return Err(bad(C, "`link` and `symmetric` cannot both be true"));
    }
    if link && independent {
        return Err(bad(C, "`link` and `independent` cannot both be true"));
    }
    if link && handle.is_none() {
        return Err(bad(C, "`link` places a handle: give `handle`"));
    }
    Ok(())
}

pub(super) fn spine_move_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = MOVE_SPINE_ANCHOR;
    let index = index_param(p, "anchor", C)?;
    let q = finite_point(p, C)?;
    let handle = match crate::cmd::recorded_text(p, "handle", C)? {
        None => None,
        Some("out") => Some(true),
        Some("in") => Some(false),
        Some(_) => return Err(bad(C, "handle must be in or out")),
    };
    let independent = switch_or(p, "independent", false, C)?;
    let symmetric = switch_or(p, "symmetric", false, C)?;
    let link = switch_or(p, "link", false, C)?;
    let with = spine_points_param(p, C)?;
    // Any `with`, even an empty list, asks to move points, which a handle drag doesn't.
    if handle.is_some() && p.get("with").is_some_and(|v| !v.is_null()) {
        return Err(bad(C, "`with` moves points, not a handle"));
    }
    check_spine_handle_flags(handle, independent, symmetric, link)?;
    let proportional = crate::cmd::path::is_proportional(p, q, C)?;
    if proportional && handle.is_none() {
        return Err(bad(C, "`proportional` places a handle: give `handle`"));
    }
    let at = crate::cmd::path::anchor_at_param(p, C)?;
    if at.is_some() && handle.is_none() {
        return Err(bad(C, "`at` moves the point of a handle: give `handle`"));
    }
    if (link || proportional)
        && let Some(out) = handle
    {
        // A spine point whose linked or scaled handles would be as they are records no undo step.
        let unchanged = spine_point_unchanged(s, p, C, index, |sp, mut a| {
            if at.is_some_and(|to| to != a.p) {
                return None;
            }
            if proportional {
                return scale_handles(a, out, q);
            }
            a.link_handle(out, q, sp.has_segment(index, !out));
            Some(a)
        })?;
        if unchanged {
            return ok();
        }
    }
    // Points moved to where they are leave the spine as it is, without points of its own for the keys.
    let stays = handle.is_none()
        && spine_point_unchanged(s, p, C, index, |sp, mut a| {
            a.translate(q - a.p);
            with.iter().all(|&i| i < sp.anchors.len()).then_some(a)
        })?;
    if stays {
        return ok();
    }
    edit_spine(s, p, C, "Reshape Spine", |sp, anchors, keys, splits, displayed| {
        let mut shown = *displayed.anchors.get(index).ok_or_else(|| bad(C, "no such spine point"))?;
        if with.iter().any(|&i| i >= displayed.anchors.len()) {
            return Err(bad(C, "no such spine point"));
        }
        let pull_out = handle.is_some_and(|out| displayed.has_segment(index, !out));
        let copied = has_copy(index, sp, displayed);
        let picked: BTreeSet<usize> = with.iter().copied().chain([index]).collect();
        let index = vectorcraft_doc::blend::pinned_anchor(index, splits);
        // At an open end of the spine the handle moves as it would without `symmetric`.
        let symmetric = symmetric && pull_out;
        if let Some(to) = at {
            crate::cmd::path::place_anchor(&mut shown, to);
            place_spine_point(sp, anchors, keys, index, to).ok_or_else(|| bad(C, "no such spine point"))?;
        }
        let a = sp.anchors.get_mut(index).ok_or_else(|| bad(C, "no such spine point"))?;
        if let Some(out) = handle {
            if proportional {
                // (x, y) is about the handle as displayed. Pinning can have shortened it by splitting
                // its segment, so the factor comes from the displayed handle.
                let scaled = handle_factor(shown, out, q).and_then(|factor| scaled_by(*a, factor));
                *a = scaled.ok_or_else(|| crate::cmd::path::no_handle_to_scale(C))?;
            } else if link {
                a.link_handle(out, q, pull_out);
            } else {
                a.set_handle(out, q, independent);
            }
            if symmetric {
                let opposite = a.p - (q - a.p);
                if out { a.h_in = opposite } else { a.h_out = opposite }
            }
            let edited = *a;
            if copied {
                shape_copy(sp, edited, at.is_some() && !out);
            }
            // The other handle can go much farther than the point given.
            if proportional && !PathData::single(sp.clone()).bounds().is_none_or(crate::sanity::rect_in_range) {
                return Err(crate::cmd::path::out_of_range(C));
            }
            return Ok(());
        }
        let delta = q - a.p;
        // The other points selected with it (#5285) move as far.
        let moved = vectorcraft_doc::blend::pinned_anchors(&picked, splits, displayed, sp.anchors.len());
        for &i in &moved {
            sp.anchors.get_mut(i).ok_or_else(|| bad(C, "no such spine point"))?.translate(delta);
        }
        move_keys_on(anchors, keys, &moved, delta);
        Ok(())
    })?;
    ok()
}

/// Whether the displayed spine point `index` has a copy at the end of the pinned spine `sp`:
/// pinning a closed spine opens it at its first point and puts a copy of that point at the end,
/// whose incoming handle shapes the closing segment.
fn has_copy(index: usize, sp: &SubPath, displayed: &SubPath) -> bool {
    index == 0 && displayed.closed && !sp.closed
}

/// Move the key objects on the spine points `moved` by `delta`. `anchors` holds each key's point.
fn move_keys_on(anchors: &[usize], keys: &mut [Arc<Node>], moved: &BTreeSet<usize>, delta: Vec2) {
    for (key, _) in keys.iter_mut().zip(anchors).filter(|(_, a)| moved.contains(*a)) {
        Arc::make_mut(key).transform(Affine::translate(delta), false);
    }
}

/// Put point `index` of the pinned spine `sp` at `to`, with its handles and the key objects on it,
/// before its handles are shaped. As in a move of the point alone, its copy at the end ([`has_copy`])
/// stays where it is. None when there is no such point.
fn place_spine_point(sp: &mut SubPath, anchors: &[usize], keys: &mut [Arc<Node>], index: usize, to: Point) -> Option<()> {
    let a = sp.anchors.get_mut(index)?;
    let delta = to - a.p;
    if delta != Vec2::ZERO {
        crate::cmd::path::place_anchor(a, to);
        move_keys_on(anchors, keys, &BTreeSet::from([index]), delta);
    }
    Some(())
}

/// Copy the handle offsets to the end. Keep a dragged incoming handle at its absolute position.
fn shape_copy(sp: &mut SubPath, edited: Anchor, keep_in_position: bool) {
    if let Some(end) = sp.anchors.last_mut() {
        let at = end.p;
        *end = edited;
        crate::cmd::path::place_anchor(end, at);
        if keep_in_position {
            end.h_in = if edited.has_in() { edited.h_in } else { at };
        }
    }
}

pub(super) fn spine_convert_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.blend.spine.convertAnchor";
    let index = index_param(p, "anchor", C)?;
    let smooth = match str_param(p, "to") {
        Some("smooth") => true,
        Some("corner") => false,
        _ => return Err(bad(C, "to must be smooth or corner")),
    };
    let target = match (p.get("x"), p.get("y")) {
        (None, None) => None,
        (Some(_), Some(_)) => Some(finite_point(p, C)?),
        _ => return Err(bad(C, "x and y must be given together")),
    };
    let at = crate::cmd::path::anchor_at_param(p, C)?;
    edit_spine(s, p, C, "Convert Anchor Point", |sp, anchors, keys, splits, displayed| {
        if index >= displayed.anchors.len() {
            return Err(bad(C, "no such spine point"));
        }
        let copied = has_copy(index, sp, displayed);
        let index = vectorcraft_doc::blend::pinned_anchor(index, splits);
        if let Some(to) = at {
            place_spine_point(sp, anchors, keys, index, to).ok_or_else(|| bad(C, "no such spine point"))?;
        }
        if smooth && target.is_none() {
            if index >= sp.anchors.len() {
                return Err(bad(C, "no such spine point"));
            }
            if !copied {
                vectorcraft_tools::draw2::curvature_smooth(sp, index);
                return Ok(());
            }
            // The point still curves between its neighbors on both sides, the last one across the seam.
            let mut ring = sp.clone();
            ring.anchors.pop();
            ring.closed = true;
            if vectorcraft_tools::draw2::curvature_smooth(&mut ring, index)
                && let (Some(edited), Some(start)) = (ring.anchors.get(index).copied(), sp.anchors.get_mut(index))
            {
                *start = edited;
                shape_copy(sp, edited, false);
            } else {
                // A fold has no direction, as with only one other point. Each end curves into its own segment
                // when the point beside it has a handle.
                vectorcraft_tools::draw2::curvature_smooth(sp, index);
                let end = sp.anchors.len() - 1;
                vectorcraft_tools::draw2::curvature_smooth(sp, end);
            }
            return Ok(());
        }
        let a = sp.anchors.get_mut(index).ok_or_else(|| bad(C, "no such spine point"))?;
        match target {
            Some(q) if smooth && q.distance(a.p) > 1e-9 => *a = Anchor::smooth(a.p, q),
            _ => a.retract(),
        }
        let edited = *a;
        if copied {
            shape_copy(sp, edited, false);
        }
        Ok(())
    })?;
    ok()
}

pub(super) fn spine_reshape_segment(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.blend.spine.reshapeSegment";
    let seg = index_param(p, "segment", C)?;
    // A point too near an end of the segment can't bend it, so the bend is at 0.05 to 0.95.
    let t = crate::cmd::number_in(p, "t", 0.5, (0.0, 1.0), C)?.clamp(0.05, 0.95);
    let dv = Vec2::new(number_or(p, "dx", 0.0, C)?, number_or(p, "dy", 0.0, C)?);
    if !(t.is_finite() && dv.x.is_finite() && dv.y.is_finite() && dv.hypot() < 1e9) {
        return Err(bad(C, "t, dx and dy must be finite"));
    }
    let bend = SegmentBend::from_params(s, p, C)?;
    edit_spine(s, p, C, "Reshape Spine", |sp, _, _, splits, displayed| {
        if seg >= displayed.segment_count() {
            return Err(bad(C, "no such spine segment"));
        }
        let (seg, t, divided) = pinned_segment(seg, t, splits);
        // When bending a line, bend_segment uses distance fraction after straightening
        // its handles. Bound that fraction as well as the cubic parameter near a pin.
        let t = if !divided {
            t
        } else if bend != SegmentBend::Perpendicular && sp.segment_is_line(seg) {
            line_parameter(line_fraction(t).clamp(0.01, 0.99))
        } else {
            t.clamp(0.01, 0.99)
        };
        if bend.apply(sp, seg, t, dv) { Ok(()) } else { Err(bad(C, "no such spine segment")) }
    })?;
    ok()
}

pub(super) fn spine_add_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.blend.spine.addAnchor";
    let q = finite_point(p, C)?;
    let index = edit_spine(s, p, C, "Add Spine Point", |sp, anchors, _, _, _| {
        let (_, seg, t, _, _) = PathData::single(sp.clone()).nearest(q).ok_or_else(|| bad(C, "the spine has no segments"))?;
        let i = sp.insert_anchor(seg, t.clamp(1e-3, 1.0 - 1e-3));
        for a in anchors.iter_mut().filter(|a| **a >= i) {
            *a += 1;
        }
        Ok(i)
    })?;
    Ok(json!({ "anchor": index }))
}

pub(super) fn spine_remove_anchor(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.blend.spine.removeAnchor";
    let index = index_param(p, "anchor", C)?;
    edit_spine(s, p, C, "Delete Spine Point", |sp, anchors, _, splits, displayed| {
        if index >= displayed.anchors.len() {
            return Err(bad(C, "no such spine point"));
        }
        let index = vectorcraft_doc::blend::pinned_anchor(index, splits);
        if anchors.contains(&index) {
            return Err(bad(C, "a key object sits on that point"));
        }
        // A closed spine pinned open keeps a copy of its first point at its end (#6809), so the
        // points left must be two apart, not only two in number.
        let mut rest = sp.anchors.iter().enumerate().filter(|(i, _)| *i != index).map(|(_, a)| a.p);
        let first = rest.next();
        if sp.anchors.len() <= 2 || first.is_none_or(|f| rest.all(|q| q.distance(f) < 0.01)) {
            return Err(bad(C, "a spine keeps at least two points"));
        }
        sp.anchors.remove(index);
        for a in anchors.iter_mut().filter(|a| **a > index) {
            *a -= 1;
        }
        Ok(())
    })?;
    ok()
}

fn edit_blends(s: &mut Session, label: &str, f: impl Fn(&mut Vec<Arc<Node>>, &mut BlendSpec)) -> Result<Value> {
    let blends = selected_of(s, is_blend);
    s.edit(label, |d, _| {
        for b in &blends {
            if let Some(NodeKind::Blend { children, spec }) = d.node_mut(*b).map(|n| &mut n.kind) {
                f(children, spec);
            }
        }
        Ok(())
    })?;
    ok()
}

impl Session {
    /// Whether Blend Options would operate on selected artwork rather than new-blend defaults.
    pub fn has_selected_blend(&self) -> bool {
        super::common::selection_has(self, crate::cmd::ObjectKinds::BLEND)
    }

    /// The blends Blend Options edits, in ID order regardless of their selection order.
    pub fn selected_blend_ids(&self) -> Vec<NodeId> {
        let mut ids = selected_of(self, is_blend);
        ids.sort_unstable();
        ids
    }
}

/// The first selected blend: its id, spec and key ids.
fn selected_spec(s: &Session) -> Option<(NodeId, BlendSpec, Vec<NodeId>)> {
    let b = *selected_of(s, is_blend).first()?;
    match &s.doc().ok()?.doc.node(b)?.kind {
        NodeKind::Blend { spec, children } => Some((b, (**spec).clone(), children.iter().map(|c| c.id).collect())),
        _ => None,
    }
}

pub(super) fn blend_options(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.blend.options";
    let id = crate::cmd::object_param(p, "id", C)?;
    let defaults = switch_or(p, "defaults", false, C)?;
    if defaults && id.is_some() {
        return Err(bad(C, "`defaults` sets the options new blends start with and takes no `id`"));
    }
    let target = match id {
        _ if defaults => None,
        Some(id) => {
            let doc = &s.doc()?.doc;
            match doc.node(id).map(|n| &n.kind) {
                Some(NodeKind::Blend { .. }) if !doc.is_editable(id) => return Err(bad(C, "the object is hidden or locked")),
                Some(NodeKind::Blend { spec, children }) => Some((id, (**spec).clone(), children.iter().map(|c| c.id).collect())),
                _ => return Err(bad(C, "not a blend")),
            }
        }
        None => selected_spec(s),
    };
    let starts = key_starts_param(s, p, id)?;
    // The key objects of the blend `starts` picks anchors on.
    let keys: Vec<Arc<Node>> = match id.filter(|_| !starts.is_empty()).and_then(|id| s.doc().ok()?.doc.node(id)).map(|n| &n.kind) {
        Some(NodeKind::Blend { children, .. }) => children.clone(),
        _ => vec![],
    };
    let Some((_, cur, _)) = target else {
        if ["easingType", "ramp", "colorShift"].iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null())) {
            return Err(bad(C, "select a blend to set easing or color shift"));
        }
        // Nothing to set them on: the options new blends start with (easing is per blend).
        let d = s.prefs.blend_options.unwrap_or_default();
        // Keep the stored spacing when the command edits other defaults.
        let spacing = if ["spacing", "value", "steps", "distance", "smooth"].iter().any(|key| p.get(*key).is_some()) {
            spacing_param(p, C, d.spacing)?
        } else {
            d.spacing
        };
        let orientation = orientation_param(p, C, d.orientation)?;
        let rings = switch_or(p, "rings", d.rings, C)?;
        let stroke_edges = switch_or(p, "strokeEdges", d.stroke_edges, C)?;
        s.prefs.blend_options = Some(BlendDefaults { spacing, orientation, rings, stroke_edges, ..d });
        return Ok(json!({ "defaults": true }));
    };
    let no_spine = if id.is_some() { cur.no_spine } else { any_without_spine(s) };
    if gives_easing(p) && no_spine {
        return Err(bad(C, "the blend has no spine"));
    }
    // Every value is checked before anything changes. Each blend then takes only the values that
    // were given and keeps its own for the rest, so editing several blends does not copy the first
    // one's options onto the others.
    let given = |key: &str| p.get(key).is_some_and(|v| !v.is_null());
    let has_count = given("value") || given("steps") || given("distance");
    let has_spacing = given("spacing") || has_count || p.get("smooth").and_then(Value::as_bool) == Some(true);
    let spacing = spacing_param(p, C, cur.spacing)?;
    let orientation = orientation_param(p, C, cur.orientation)?;
    let ease = ease_param(p, C, cur.ease)?;
    let color_shift = percent_param(p, C, "colorShift", cur.color_shift, -100.0)?;
    let rings = switch_or(p, "rings", cur.rings, C)?;
    let stroke_edges = switch_or(p, "strokeEdges", cur.stroke_edges, C)?;
    let (has_orientation, has_kind, has_ramp, has_shift) = (given("orientation"), given("easingType"), given("ramp"), given("colorShift"));
    let (has_rings, has_edges) = (given("rings"), given("strokeEdges"));
    let set = |spec: &mut BlendSpec| {
        // A spacing mode without a count keeps the count of a blend already in that mode.
        let same_mode = std::mem::discriminant(&spacing) == std::mem::discriminant(&spec.spacing);
        if has_spacing && (has_count || !same_mode) {
            spec.spacing = spacing;
        }
        if has_orientation {
            spec.orientation = orientation;
        }
        if has_kind {
            spec.ease.kind = ease.kind;
        }
        if has_ramp {
            spec.ease.ramp = ease.ramp;
        }
        if has_shift {
            spec.color_shift = color_shift;
        }
        if has_rings {
            spec.rings = rings;
        }
        if has_edges {
            spec.stroke_edges = stroke_edges;
        }
        let picked: Vec<(usize, u32)> =
            starts.iter().enumerate().filter_map(|(i, a)| a.filter(|&a| spec.start(i) != Some(a as usize)).map(|a| (i, a))).collect();
        if picked.is_empty() {
            return;
        }
        // The pairs on either side of a key with a new start match their contours anew; the
        // others keep their matches.
        let mut matches = vectorcraft_doc::blend::blend_matches(&keys, spec);
        for &(i, a) in &picked {
            spec.starts.resize(spec.starts.len().max(i + 1), None);
            spec.starts[i] = Some(a);
            for pair in [i.checked_sub(1), Some(i)].into_iter().flatten() {
                if let Some(m) = matches.get_mut(pair) {
                    m.contours.clear();
                }
            }
        }
        spec.matches = matches;
        spec.matches = vectorcraft_doc::blend::blend_matches(&keys, spec);
    };
    let targets = match id {
        Some(id) => vec![id],
        None => selected_of(s, is_blend),
    };
    let doc = &s.doc()?.doc;
    let changes = |b: &NodeId| match doc.node(*b).map(|n| &n.kind) {
        Some(NodeKind::Blend { spec, .. }) => {
            let mut next = (**spec).clone();
            set(&mut next);
            next != **spec
        }
        _ => false,
    };
    if !targets.iter().any(changes) {
        return ok();
    }
    match id {
        Some(id) => {
            s.edit("Blend Options", |d, _| {
                if let Some(NodeKind::Blend { spec, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
                    set(spec);
                }
                Ok(())
            })?;
            ok()
        }
        None => edit_blends(s, "Blend Options", |_, spec| set(spec)),
    }
}

/// `object.blend.options`'s `starts`: per key object of the blend `id`, the anchor the blend
/// starts from on it (counted as `object.blend.make`'s `starts` counts), or null to keep its own.
fn key_starts_param(s: &Session, p: &Value, id: Option<NodeId>) -> Result<Vec<Option<u32>>> {
    const C: &str = "object.blend.options";
    let Some(v) = p.get("starts") else { return Ok(vec![]) };
    let Some(id) = id else { return Err(bad(C, "`starts` needs the blend's `id`")) };
    let list = v.as_array().ok_or_else(|| bad(C, "`starts` must be an array of anchor indices (or nulls)"))?;
    let Some(NodeKind::Blend { children, .. }) = s.doc()?.doc.node(id).map(|n| &n.kind) else { return Err(bad(C, "not a blend")) };
    if list.len() > children.len() {
        return Err(bad(C, format!("`starts` has {} entries and the blend has {} key objects", list.len(), children.len())));
    }
    list.iter()
        .zip(children)
        .map(|(a, key)| {
            if a.is_null() {
                return Ok(None);
            }
            let i = a.as_u64().and_then(|i| u32::try_from(i).ok()).ok_or_else(|| bad(C, "a start must be an anchor index ≥ 0 or null"))?;
            if i as usize >= vectorcraft_doc::blend::start_anchor_count(key) {
                return Err(bad(C, format!("start {i} is past the last anchor of object {}", key.id.0)));
            }
            if !vectorcraft_doc::blend::usable_start(key, i as usize) {
                return Err(bad(C, "an open path start must be an endpoint"));
            }
            Ok(Some(i))
        })
        .collect()
}

pub(super) fn blend_set_easing(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.blend.setEasing";
    let id = match crate::cmd::object_param(p, "id", C)? {
        Some(id) => id,
        None => *selected_of(s, is_blend).first().ok_or_else(|| bad(C, "select a blend or give `id`"))?,
    };
    let doc = &s.doc()?.doc;
    let Some(NodeKind::Blend { children, spec }) = doc.node(id).map(|n| &n.kind) else { return Err(bad(C, "not a blend")) };
    if !doc.is_editable(id) {
        return Err(bad(C, "the object is hidden or locked"));
    }
    let ease = ease_param(p, C, spec.ease)?;
    let color_shift = percent_param(p, C, "colorShift", spec.color_shift, -100.0)?;
    // Easing moves the steps along a spine, so it needs one with a length to run along.
    let easing = ["easingType", "ramp"].iter().any(|key| p.get(*key).is_some_and(|v| !v.is_null()));
    let spined = spec.eases_along_spine()
        && live::blend_spine(children, spec).and_then(|(path, _)| Spine::new(&path)).is_some_and(|sp| sp.length().is_finite() && sp.length() > 0.0);
    if easing && !spined {
        return Err(bad(C, "the blend has no spine"));
    }
    let changed = ease != spec.ease || color_shift != spec.color_shift;
    if changed {
        s.edit("Blend Options", |d, _| {
            if let Some(NodeKind::Blend { spec, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
                spec.ease = ease;
                spec.color_shift = color_shift;
            }
            Ok(())
        })?;
    }
    Ok(json!({ "id": id.0, "easingType": ease.kind.id(), "ramp": ease.ramp * 100.0, "colorShift": color_shift, "changed": changed }))
}

/// Spacing and orientation as `object.blend.options` takes them; the step count and distance
/// not in use show their defaults.
fn blend_options_json(spacing: BlendSpacing, orientation: BlendOrientation) -> Value {
    let (mode, steps, distance) = match spacing {
        BlendSpacing::SmoothColor => ("smooth", DEFAULT_STEPS, DEFAULT_DISTANCE),
        BlendSpacing::Steps(n) => ("steps", n, DEFAULT_DISTANCE),
        BlendSpacing::Distance(d) => ("distance", DEFAULT_STEPS, d),
    };
    let orientation = if orientation == BlendOrientation::AlignToPath { "path" } else { "page" };
    json!({ "spacing": mode, "steps": steps, "distance": distance, "orientation": orientation })
}

pub(super) fn blend_info(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(match selected_spec(s) {
        Some((id, spec, keys)) => {
            let mut v = blend_options_json(spec.spacing, spec.orientation);
            v["target"] = json!("blend");
            v["id"] = json!(id.0);
            v["easingType"] = json!(spec.ease.kind.id());
            v["ramp"] = json!(spec.ease.ramp * 100.0);
            v["colorShift"] = json!(spec.color_shift);
            v["starts"] = json!((0..keys.len()).map(|i| spec.start(i)).collect::<Vec<_>>());
            v["keys"] = json!(keys.iter().map(|k| k.0).collect::<Vec<_>>());
            v["hasSpine"] = json!(!spec.no_spine);
            v["rings"] = json!(spec.rings);
            v["strokeEdges"] = json!(spec.stroke_edges);
            if let Some(NodeKind::Blend { children, .. }) = s.doc()?.doc.node(id).map(|n| &n.kind)
                && let Some((path, anchors)) = live::blend_spine(children, &spec)
                && let Some(sp) = path.subpaths.first()
            {
                let pt = |p: Point| json!([p.x, p.y]);
                let points: Vec<Value> = sp.anchors.iter().map(|a| json!({"x": a.p.x, "y": a.p.y, "in": pt(a.h_in), "out": pt(a.h_out)})).collect();
                v["spine"] = json!({"anchors": points, "closed": sp.closed, "keyAnchors": anchors, "explicit": spec.spine.is_some()});
            }
            v
        }
        None => {
            let d = s.prefs.blend_options.unwrap_or_default();
            let mut v = blend_options_json(d.spacing, d.orientation);
            v["target"] = json!("defaults");
            v["rings"] = json!(d.rings);
            v["strokeEdges"] = json!(d.stroke_edges);
            v
        }
    })
}

/// The Blend panel's Create Spine: with `mode`, sets whether new blends get a spine; without, reads
/// it. A tool setting kept with the preferences, not an undo step; blends already made keep theirs.
pub(super) fn blend_create_spine(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.blend.createSpine";
    let mut d = s.prefs.blend_options.unwrap_or_default();
    let mode = spine_mode_param(p, C, "mode", d.create_spine)?;
    if mode != d.create_spine {
        d.create_spine = mode;
        s.prefs.blend_options = Some(d);
    }
    Ok(json!({ "mode": mode.id() }))
}

pub(super) fn blend_expand(s: &mut Session, _: &Value) -> Result<Value> {
    let blends = selected_of(s, is_blend);
    let expand = |d: &mut Document, sel: &mut Selection| -> Result<(Vec<NodeId>, Vec<NodeId>)> {
        let before = d.clone();
        let (ids, left) = before_expanding(d, &blends)?;
        d.keep_envelope_sources_each(&ids, expand_blend)?;
        fit_expanded_wraps(&before, d, &ids)?;
        sel.set(ids.iter().copied());
        Ok((ids, left))
    };
    let ((ids, left), wrap_dropped) = with_dropped(|| s.edit("Expand Blend", expand))?;
    let mut reply = ids_json(&ids);
    report_left_because(&mut reply, &left, LEFT_AS_THEY_ARE);
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// Replace blend `id` by a group of its keys and steps in place, keeping its id, name, visibility, lock,
/// transparency (isolation included), opacity mask and effects. The visible Pathfinder effects, which would
/// combine its steps, stay only where its 3D effect builds faces from them ([`settle_object_pieces`]). Its
/// own fills and strokes stay only where the faces of a 3D effect follow them ([`drop_unused_paint`]). The
/// knockout is kept unless a visible 3D effect builds a solid ([`blend_group`]).
fn expand_blend(d: &mut Document, id: NodeId) -> Result<()> {
    if !d.node(id).is_some_and(is_blend) {
        return Ok(());
    }
    let (n, kept) = drawn_blend(d, id).ok_or(EngineError::NoNode(id))?;
    let _marks = marks_around(d, id);
    let mut g = blend_group(d, &n, true);
    if let Some(kept) = &kept {
        // Fill restoration uses the stored copy's zero IDs to recognize steps.
        settle_blend_art(&mut g, Some(&blend_group(d, kept, false)));
    }
    fix_ids(d, &mut g);
    settle_object_pieces(d, &mut g, in_clipping_path(d, id));
    d.release_moved_connector_ends(&mut g);
    *d.node_mut(id).ok_or(EngineError::NoNode(id))? = g;
    Ok(())
}

/// Blend `id` as it is drawn, and as the document has it when that is another one: Don't Fill Open
/// Paths takes fills from its keys, and a step has the colors that are drawn.
fn drawn_blend(d: &Document, id: NodeId) -> Option<(Node, Option<Node>)> {
    let kept = d.node(id)?;
    // A Pathfinder effect around the blend fills its open paths.
    if !d.hides_open_fill_of(id) {
        return Some((kept.clone(), None));
    }
    Some(match d.with_open_fills_hidden_in(kept) {
        Cow::Borrowed(_) => (kept.clone(), None),
        Cow::Owned(drawn) => (drawn, Some(kept.clone())),
    })
}

/// Blend `n` as a group of its keys and steps with its effects, for the caller to settle
/// ([`Node::take_effects_as_group`]), and without the fills and strokes of its own that it does not draw
/// and a group would ([`drop_unused_paint`]). Where a 3D effect builds solids from the group, its
/// Knockout Group is Off, so they draw as the blend's do ([`draws_without_knockout`]). The steps are new
/// objects, so each clip in them has its clipping path on top; the keys keep theirs where it is. When
/// `restore_links` is set for a blend with connectors, its steps get fresh IDs and their connectors
/// follow those IDs.
fn blend_group(d: &mut Document, n: &Node, restore_links: bool) -> Node {
    let mut art = vectorcraft_render::expand_live(n);
    let sources = if restore_links { blend_step_sources(n, &art) } else { None };
    let mut sources = sources.into_iter().flatten();
    for step in &mut art {
        let source = sources.next();
        if step.id != NodeId(0) {
            continue;
        }
        if let Some(source) = source {
            fix_ids(d, step);
            d.restore_drawn_connectors(source, step);
        }
        step.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    }
    let children = art.into_iter().map(Arc::new).collect();
    let mut g = n.clone();
    drop_unused_paint(d, &mut g);
    g.kind = NodeKind::Group { children, clip: false };
    g.take_effects_as_group(n);
    if draws_without_knockout(d, n, &g) {
        g.knockout = Knockout::Off;
    }
    g
}

/// Lays out the same steps with the IDs of the objects their connectors refer to.
fn blend_step_sources(n: &Node, art: &[Node]) -> Option<Vec<Node>> {
    let NodeKind::Blend { children, spec } = &n.kind else { return None };
    let holds_connector = n.try_walk(&mut |node| {
        if node.extras().connector.is_some() { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
    });
    if holds_connector.is_continue() {
        return None;
    }
    let mut budget = live::max_generated();
    let (sources, counts) = live::without_copy_room(|| vectorcraft_doc::blend::blend_expand_within(children, spec, &mut budget, true))?;
    if sources.len() != art.len() || !blend_steps_line_up(children, &counts, art, &sources) {
        return None;
    }
    Some(sources)
}

/// Checks that both layouts have each key in the same place, with the expected steps after it.
fn blend_steps_line_up(keys: &[Arc<Node>], counts: &[usize], art: &[Node], sources: &[Node]) -> bool {
    let mut at = 0;
    for (i, key) in keys.iter().enumerate() {
        if key.id == NodeId(0) || art.get(at).map(|node| node.id) != Some(key.id) || sources.get(at).map(|node| node.id) != Some(key.id) {
            return false;
        }
        at += 1;
        let end = at + counts.get(i).copied().unwrap_or_default();
        if !art.get(at..end).is_some_and(|steps| steps.iter().all(|step| step.id == NodeId(0))) {
            return false;
        }
        at = end;
    }
    at == art.len()
}

/// Object › Expand's error when the art of the blends would be more than [`live::MAX_GENERATED`] objects.
pub(crate) const TOO_MANY_BLEND_OBJECTS: &str = "Expand: the blends would make too many objects";

/// Object › Expand evaluates each outer blend first, then the blends in the art it makes.
/// Only the outer blends that `pick` holds for are expanded, and their ids, which their groups keep, are returned.
/// The paint of the keys is available for interpolation.
/// Those in `kept` stay blends. In the art of the others, a group's own paint becomes art where it would
/// lose the effects of a live object in it, and what has to stay live does ([`before_steps`]).
/// Without `kept`, both are errors for a blend that shows: when the faces of a 3D effect can follow its own
/// paint, and when a group's own paint would lose the effects of what a blend in it holds
/// ([`paints_around_effects`]).
/// All of them share the generation budget `left`, which the objects they make are taken from. Building the solids
/// of their 3D effects, to settle their groups ([`settle_object_pieces`]), takes nothing from it.
pub(crate) fn expand_blends(
    d: &mut Document,
    roots: &[NodeId],
    left: &mut usize,
    kept: Option<&HashSet<NodeId>>,
    pick: impl Fn(&Node) -> bool,
) -> Result<Vec<NodeId>> {
    fn blend_roots(n: &Node, out: &mut Vec<NodeId>) {
        if is_blend(n) {
            out.push(n.id);
        } else {
            for child in n.children().into_iter().flatten() {
                blend_roots(child, out);
            }
        }
    }

    let mut blends = vec![];
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        blend_roots(n, &mut blends);
    }
    blends.retain(|id| !kept.is_some_and(|kept| kept.contains(id)) && d.node(*id).is_some_and(&pick));
    refuse_painted(kept.is_none() && !blends.is_empty() && paints_effects_under(d, roots))?;
    let expand = |d: &mut Document| -> Result<()> {
        live::with_generation_budget(*left, || {
            for &id in &blends {
                let (mut n, mut stored) = drawn_blend(d, id).ok_or(EngineError::NoNode(id))?;
                let _marks = marks_around(d, id);
                let scope = PaintScope::of(d, id);
                expand_blend_tree(d, &mut n, left, (kept, stored.as_mut()), scope)?;
                if let Some(stored) = &stored {
                    settle_blend_art(&mut n, Some(stored));
                }
                fix_ids(d, &mut n);
                settle_object_pieces(d, &mut n, in_clipping_path(d, id));
                d.release_moved_connector_ends(&mut n);
                *d.node_mut(id).ok_or(EngineError::NoNode(id))? = n;
            }
            Ok(())
        })
    };
    // The box of a blend holds its spine, which its steps need not reach.
    d.keep_envelope_sources(&blends, expand)?;
    Ok(blends)
}

/// `n`, an object of `d` or art of one of its symbols, with each blend that Expand Appearance bakes an
/// effect into (`bakes`: one of its own, or `around` it) as the group of what it draws, whose open paths
/// keep fills. A blend that `left` lists stays one, unless an effect around it is baked. `None` when
/// Don't Fill Open Paths changes none of them. The blends in `n` share one limit on the objects they
/// make; one that would pass it stays a blend.
pub(crate) fn with_baked_blends(d: &mut Document, n: &Node, around: bool, bakes: &dyn Fn(&Effect) -> bool, left: &HashSet<NodeId>) -> Option<Node> {
    let mut room = live::max_generated();
    let scope = PaintScope::of(d, n.id);
    bake_blends(d, n, (around, scope), bakes, left, &mut room)
}

/// [`with_baked_blends`], whose objects are taken from `room`. `scope`: what the groups around `n` do
/// to it.
fn bake_blends(
    d: &mut Document,
    n: &Node,
    (around, scope): (bool, PaintScope),
    bakes: &dyn Fn(&Effect) -> bool,
    left: &HashSet<NodeId>,
    room: &mut usize,
) -> Option<Node> {
    if joins_members(Some(&*d), n) || (!around && left.contains(&n.id)) {
        return None;
    }
    let baked = around || n.appearance.effects.iter().any(bakes);
    if is_blend(n) {
        let Cow::Owned(mut drawn) = d.with_open_fills_hidden_in(n) else { return None };
        if !baked {
            return None;
        }
        let mut stored = n.clone();
        // No blend in it has to stay one.
        let kept = HashSet::new();
        live::with_generation_budget(*room, || expand_blend_tree(d, &mut drawn, room, (Some(&kept), Some(&mut stored)), scope)).ok()?;
        settle_blend_art(&mut drawn, Some(&stored));
        fix_ids(d, &mut drawn);
        return Some(drawn);
    }
    let clip_at = n.clipping_path_index();
    let members = n.children()?.iter().enumerate();
    let made: Vec<Option<Node>> = members.map(|(i, c)| bake_blends(d, c, (baked, scope.member(n, clip_at == Some(i))), bakes, left, room)).collect();
    if made.iter().all(Option::is_none) {
        return None;
    }
    let mut out = n.clone();
    for (c, new) in out.children_mut().into_iter().flatten().zip(made) {
        if let Some(new) = new {
            *c = Arc::new(new);
        }
    }
    Some(out)
}

/// Replace `n` and the blends in it, but those in `kept`, by groups of their steps, whose objects are
/// taken from `left`. `stored`: the same art with the fills the document has, expanded in step with
/// `n`. `scope`: what the groups around `n` do to it.
fn expand_blend_tree(
    d: &mut Document,
    n: &mut Node,
    left: &mut usize,
    (mut kept, mut stored): (Option<&HashSet<NodeId>>, Option<&mut Node>),
    scope: PaintScope,
) -> Result<()> {
    let in_steps;
    if is_blend(n) {
        if kept.is_none() {
            discard_own_paint(n, scope)?;
        }
        *n = blend_group(d, n, true);
        // The live objects in the steps become groups too, some before a group around them can paint.
        refuse_painted(kept.is_none() && scope.shows(n) && paints_around_effects(n, false))?;
        if kept.is_some() {
            in_steps = before_steps(d, n, scope);
            kept = Some(&in_steps);
        }
        let made = n.count_with_masks();
        if !live::charge_generated(made) {
            return Err(EngineError::Other(TOO_MANY_BLEND_OBJECTS.into()));
        }
        *left = left.saturating_sub(made);
        if let Some(stored) = stored.as_deref_mut() {
            *stored = blend_group(d, stored, false);
        }
    }
    let _marks = vectorcraft_render::effects::holds_pathfinder(n).then(vectorcraft_doc::intertwine::MarkRaised::enter);
    let clip_at = n.clipping_path_index();
    let (clip, rest) = (scope.member(n, true), scope.member(n, false));
    let source = live::envelope_source(n);
    let Some(children) = n.children_mut() else { return Ok(()) };
    let mut stored = stored.and_then(Node::children_mut).filter(|s| s.len() == children.len());
    for (i, child) in children.iter_mut().enumerate() {
        if !kept.is_some_and(|kept| kept.contains(&child.id)) {
            let stored = stored.as_mut().and_then(|s| s.get_mut(i)).map(Arc::make_mut);
            expand_blend_tree(d, Arc::make_mut(child), left, (kept, stored), if clip_at == Some(i) { clip } else { rest })?;
        }
    }
    live::keep_envelope_source(n, source);
    Ok(())
}

/// Move the keys onto their spine positions (so what's stored matches what's drawn): onto their
/// anchors, or spread evenly by arc length along a spine from Replace Spine.
fn keys_to_spine(children: &mut [Arc<Node>], spec: &BlendSpec) {
    let Some(path) = &spec.spine else { return };
    let k = children.len();
    let pinned = spec.key_anchors.len() == k;
    let sp = Spine::new(path);
    for (i, c) in children.iter_mut().enumerate() {
        let pt = if pinned {
            spec.key_anchors.get(i).and_then(|a| path.subpaths.first()?.anchors.get(*a as usize)).map(|a| a.p)
        } else {
            sp.as_ref().map(|sp| sp.at(if k > 1 { i as f64 / (k - 1) as f64 } else { 0.0 }).0)
        };
        if let (Some(pt), Some(b)) = (pt, c.geometric_bounds()) {
            Arc::make_mut(c).transform(Affine::translate(pt - b.center()), false);
        }
    }
}

/// Store the blend's spine pinned to its keys (see [`live::pin_spine`]); false when it has none.
fn pin(children: &[Arc<Node>], spec: &mut BlendSpec) -> bool {
    match live::pin_spine(children, spec) {
        Some((path, anchors)) => {
            spec.spine = Some(path);
            spec.key_anchors = anchors.iter().map(|a| u32::try_from(*a).unwrap_or(u32::MAX)).collect();
            true
        }
        None => false,
    }
}

/// `spec`'s spine reversed: the key anchors count from the other end.
fn reverse_spine(spec: &mut BlendSpec) {
    if let Some(sp) = &mut spec.spine {
        sp.reverse();
        let n = sp.subpaths.first().map_or(0, |s| s.anchors.len() as u32);
        for a in &mut spec.key_anchors {
            *a = n.saturating_sub(1).saturating_sub(*a);
        }
    }
    // The straight lines between the keys are reversed with the order of the keys.
    spec.renumber_spine();
}

const REPLACE_SPINE_SELECTION: &str = "Replace Spine: select a blend and a path";

const REPLACE_SPINE_NO_LENGTH: &str = "Replace Spine: the selected path has no length";

/// The blend and separate path that Replace Spine will use, the first of each in the selection, or
/// why it cannot run. That path is refused when it has no length for the keys to spread along, as
/// one of a single anchor has none; a later selected path does not take its place.
fn replace_spine_targets(s: &Session) -> std::result::Result<(NodeId, NodeId), &'static str> {
    if !super::common::selection_has(s, crate::cmd::ObjectKinds::BLEND) {
        return Err(REPLACE_SPINE_SELECTION);
    }
    let blends = selected_of(s, is_blend);
    let (Some(&blend), Some(st)) = (blends.first(), s.active()) else { return Err(REPLACE_SPINE_SELECTION) };
    let (id, path) = st
        .selection
        .objects
        .iter()
        .filter(|id| !blends.contains(id))
        .filter_map(|id| Some((*id, st.doc.node(*id)?.path_data()?)))
        .find(|(id, _)| !blends.iter().any(|b| st.doc.ancestry(*id).unwrap_or_default().contains(b)))
        .ok_or(REPLACE_SPINE_SELECTION)?;
    if Spine::has_length(path) { Ok((blend, id)) } else { Err(REPLACE_SPINE_NO_LENGTH) }
}

pub(super) fn can_replace_spine(s: &Session) -> std::result::Result<(), String> {
    crate::cmd::has_selection(s)?;
    crate::cmd::edit::no_symbol_part(s)?;
    replace_spine_targets(s)?;
    Ok(())
}

pub(super) fn blend_replace_spine(s: &mut Session, _: &Value) -> Result<Value> {
    s.doc()?;
    let (b, path) = replace_spine_targets(s).map_err(|why| EngineError::Other(why.into()))?;
    s.edit("Replace Spine", |d, sel| {
        let spine = d.node(path).and_then(|n| n.path_data().cloned()).ok_or(EngineError::NoNode(path))?;
        d.remove(path)?;
        if let Some(NodeKind::Blend { children, spec }) = d.node_mut(b).map(|n| &mut n.kind) {
            // A blend made without a spine gets this one.
            spec.no_spine = false;
            spec.spine = Some(spine);
            spec.key_anchors.clear();
            spec.renumber_spine();
            spec.even_along_curves = false;
            keys_to_spine(children, spec);
        }
        sel.set([b]);
        Ok(())
    })?;
    ok()
}

/// Is any selected blend one made without a spine?
pub(super) fn any_without_spine(s: &Session) -> bool {
    let no_spine = |n: &Node| matches!(&n.kind, NodeKind::Blend { spec, .. } if spec.no_spine);
    super::common::selection_has(s, crate::cmd::ObjectKinds::BLEND) && super::common::any_selected_of(s, is_blend, no_spine)
}

const NO_BLEND_SPINE: &str = "the blend has no spine";

pub(super) fn can_reverse_spine(s: &Session) -> std::result::Result<(), String> {
    super::common::has_blend(s)?;
    if any_without_spine(s) { Err(NO_BLEND_SPINE.into()) } else { Ok(()) }
}

pub(super) fn blend_reverse_spine(s: &mut Session, _: &Value) -> Result<Value> {
    if any_without_spine(s) {
        return Err(bad("object.blend.reverseSpine", NO_BLEND_SPINE));
    }
    edit_blends(s, "Reverse Spine", |children, spec| {
        if spec.spine.is_some() && pin(children, spec) {
            // The keys keep their anchors, which now count from the other end.
            if let Some(sp) = &mut spec.spine {
                sp.reverse();
            }
            keys_to_spine(children, spec);
        } else {
            let centers: Vec<Point> = children.iter().map(|k| k.geometric_bounds().map(|b| b.center()).unwrap_or_default()).collect();
            let n = children.len();
            for (i, k) in children.iter_mut().enumerate() {
                Arc::make_mut(k).transform(Affine::translate(centers[n - 1 - i] - centers[i]), false);
            }
        }
        spec.renumber_spine();
    })
}

pub(super) fn blend_reverse_stack(s: &mut Session, _: &Value) -> Result<Value> {
    edit_blends(s, "Reverse Front to Back", |children, spec| {
        children.reverse();
        // Each key keeps its start point.
        if !spec.starts.is_empty() {
            spec.starts.resize(children.len(), None);
            spec.starts.reverse();
        }
        // Each key keeps its place: on its anchor, or (spread evenly) with the spine reversed.
        spec.key_anchors.reverse();
        reverse_spine(spec);
        // Each pair now blends the other way, so its contours are matched again.
        spec.matches.clear();
        spec.matches = vectorcraft_doc::blend::blend_matches(children, spec);
    })
}
