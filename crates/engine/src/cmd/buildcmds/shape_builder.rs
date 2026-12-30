use std::collections::HashSet;

use vectorcraft_tools::SwatchPlace;

use super::super::edit::outermost_in_paint_order;
use super::super::gradient::{new_art_paint_on, new_stroke_bounds};
use super::super::intertwine::fit_freed_wraps;
use super::super::pathops::Style;
use super::super::textwrap_results::{warn_then_dropped, with_dropped};
use super::{
    Arc, Beside, BuilderMap, Document, EngineError, FillRule, Node, NodeId, NodeKind, Paint, PathData, Point, Rect, Result, Selection, Session,
    Touched, Value, as_one_key, b, bad, builder_root_ids, check_numbers, fill_param, finite, gap_param, ids_json, is_blend_key, json, marquee_param,
    named_ids, number_or, paint_param, po, point_param, points_param, remnant, replace_leaves, replace_with_pieces, replaced_unit, sb_gaps_too_many,
    shape_node, switch_or, without_protected_members,
};

/// Give `n` the fill (`fill`) or stroke `paint`, fitted to the box it paints when it is a current
/// gradient with the shape of its swatch (`shaped`).
fn give_paint(n: &mut Node, fill: bool, paint: &Paint, shaped: bool) {
    let paint = if shaped {
        let bounds = if fill { n.geometric_bounds() } else { new_stroke_bounds(n, paint) };
        new_art_paint_on(paint, bounds)
    } else {
        paint.clone()
    };
    n.appearance.set_paint_at(None, fill, paint);
}

/// The merged shape `union` with the look of `src`, one of the objects it is made from. From a clip
/// group that is one input ([`b::is_clip_input`]), the shape is a copy of the group clipped to
/// `union` when `covered` (the group covers all of it) and not `painted` (the caller gives it a
/// paint). Otherwise it takes the look of `look`, a filled path in the group with the opacity of the
/// groups around it there ([`b::MergeParts::clip_look`]). A group without one gives an
/// unpainted path with `painted`, else an error: a copy of it would show more of its images or type.
fn merged_shape(d: &mut Document, src: &Node, union: PathData, covered: bool, painted: bool, look: Option<(NodeId, f32)>) -> Result<Node> {
    if !b::is_clip_input(d, src) {
        return Ok(shape_node(d, union, Some(src)));
    }
    if covered && !painted {
        return Ok(remnant(d, src, union, Some(FillRule::NonZero)));
    }
    let mut filled = None;
    if let Some((id, _)) = look {
        src.walk(&mut |n| filled = filled.or((n.id == id).then_some(n)));
    }
    let look = match filled.zip(look) {
        Some((leaf, (_, around))) => Style { opacity: leaf.opacity * around, ..Style::of(leaf) },
        None if painted => Style {
            appearance: vectorcraft_doc::Appearance::basic(Paint::None, Paint::None, 0.0),
            opacity: 1.0,
            blend: vectorcraft_color::BlendMode::Normal,
        },
        None => return Err(EngineError::Other(CLIP_WITHOUT_LOOK.into())),
    };
    let mut n = shape_node(d, union, None);
    look.within(src).apply(&mut n);
    Ok(n)
}

/// Why a merge that goes past clipped images or type, and gives no fill, is refused.
const CLIP_WITHOUT_LOOK: &str = "Shape Builder: clipped images and type have no fill for the merged shape; pick a color from the swatches";

/// Split the stroke run under a click and keep the roots selected.
fn split_stroke(
    d: &mut Document,
    roots: &[NodeId],
    (leaves, outlines): (&[Node], &[PathData]),
    map: &BuilderMap,
    click: Option<(Point, f64)>,
    open_filled_as_closed: bool,
    (fill, shaped): (Option<&Paint>, bool),
) -> Result<Option<(Vec<NodeId>, NodeId, Touched)>> {
    let Some((q, tol)) = click else { return Ok(None) };
    let Some((i, run)) = map.stroke_at(outlines, q, tol) else { return Ok(None) };
    let (Some(leaf), Some(drawn)) = (leaves.get(i), outlines.get(i)) else { return Ok(None) };
    let snap = b::outline_snap(drawn);
    let Some(rest) = po::cut_out(drawn, &run, open_filled_as_closed && b::fill_closes(d, leaf), snap).filter(|r| r.length() > snap) else {
        return Ok(None);
    };
    // Keep gradients fitted to the original path. A blend key stays one object.
    if let Some(n) = d.node_mut(leaf.id) {
        n.pin_gradients();
    }
    let pieces: Vec<PathData> = [rest, PathData::single(run)].into_iter().filter(|pd| !pd.is_empty()).collect();
    let mut replaced = Beside::replacing(d, &[leaf.id]);
    let paint = d.node(leaf.id).map(|n| n.appearance.stroke_paint());
    let own_paint = fill.is_some() && fill != paint.as_ref();
    let (new_ids, split) = if own_paint && is_blend_key(d, leaf.id) {
        let mut nodes: Vec<Node> = pieces.into_iter().map(|pd| remnant(d, leaf, pd, None)).collect();
        if let Some(rest) = nodes.first_mut() {
            rest.id = leaf.id;
        }
        if let (Some(f), Some(run)) = (fill, nodes.last_mut()) {
            give_paint(run, false, f, shaped);
        }
        let nodes = as_one_key(d, leaf.id, nodes);
        let ids: Vec<NodeId> = nodes.iter().map(|n| n.id).collect();
        let split = nodes.last().map(|n| n.children().and_then(|c| c.last()).map_or(n.id, |c| c.id));
        replaced.put(d, leaf.id, nodes)?;
        (ids, split)
    } else {
        let ids = replace_with_pieces(d, &mut replaced, leaf.id, pieces)?;
        let split = ids.last().copied();
        (ids, split)
    };
    replaced.finish(d)?;
    let split = split.ok_or(EngineError::NoNode(leaf.id))?;
    // Pick Color From Color Swatches (or `fill`): the stroke takes that paint.
    if let Some(f) = fill
        && let Some(n) = d.node_mut(split)
    {
        give_paint(n, false, f, shaped);
    }
    // The roots stay selected, with the two paths in place of the path when it was one.
    let ids: Vec<NodeId> = roots.iter().flat_map(|r| if *r == leaf.id { new_ids.clone() } else { vec![*r] }).collect();
    let mut touched = Touched::default();
    touched.add(map.hit(q, Some(tol)));
    Ok(Some((ids, split, touched)))
}

/// Give `n`, a shape with the look of `from`, what the groups and layers around `from` add to that
/// look and those around `to`, the object it goes beside, do not: their opacity and blending mode. The
/// groups it goes into lower its opacity again, so its own is raised by theirs, up to 100%.
fn keep_look_of_groups(d: &Document, n: &mut Node, from: NodeId, to: NodeId) {
    // From the layer down to the object itself, which is left out.
    let around = |id: NodeId| {
        let mut line = d.ancestry(id).unwrap_or_default();
        line.pop();
        line
    };
    let (left, entered) = (around(from), around(to));
    let mut look = Style::of(n);
    for group in left.iter().rev().filter(|a| !entered.contains(a)).filter_map(|a| d.node(*a)) {
        look = look.within(group);
    }
    let lowered: f32 = entered.iter().filter(|a| !left.contains(a)).filter_map(|a| d.node(*a)).map(|g| g.opacity).product();
    if lowered > 0.0 {
        look.opacity = (look.opacity / lowered).min(1.0);
    }
    n.opacity = look.opacity;
    n.blend = look.blend;
}

/// Put the merged shape with its source's look into the chosen replacement list. `covered`: the source
/// covers all of the shape.
fn build_merged(
    d: &mut Document,
    (roots, leaves): (&[NodeId], &[Node]),
    parts: &b::MergeParts,
    covered: bool,
    (fill, shaped): (Option<&Paint>, bool),
    outs: &mut [Option<Vec<Node>>],
) -> Result<(Option<usize>, Option<NodeId>)> {
    let Some(style) = parts.style else { return Ok((None, None)) };
    let hidden = || EngineError::Other("Shape Builder: no clipping path here shows the whole merged shape".into());
    let place = parts.place.ok_or_else(hidden)?;
    let mut merged = merged_shape(d, &leaves[style], parts.geometry.union.clone(), covered, fill.is_some(), parts.clip_look)?;
    if let Some(f) = fill {
        give_paint(&mut merged, true, f, shaped);
    }
    if place != style {
        // A Live Paint or Shaper group is replaced as a whole, so the shape goes beside it.
        let listed: HashSet<NodeId> = roots.iter().copied().collect();
        let to = leaves[place].id;
        let beside = d.ancestry(to).and_then(|line| replaced_unit(d, &listed, &line)).map_or(to, |unit| unit.0);
        keep_look_of_groups(d, &mut merged, leaves[style].id, beside);
    }
    let id = merged.id;
    outs[place].get_or_insert_with(|| vec![leaves[place].clone()]).push(merged);
    Ok((Some(place), Some(id)))
}

/// The map a merge of `roots` is made over, and the objects its inputs come from. It is the tool's
/// (`shared`, with the art it was read from) when that is of the same inputs; when the art itself is
/// the same, it is not read again. Another map has the outline edges only `with_edges`.
fn merge_map(
    d: &Document,
    roots: &[NodeId],
    how: &b::MergeHow,
    with_edges: bool,
    shared: Option<&(Arc<BuilderMap>, b::ReadArt)>,
) -> (Arc<BuilderMap>, Vec<Node>) {
    let owned = |leaves: Vec<&Node>| leaves.into_iter().cloned().collect();
    if let Some((map, leaves)) = shared.and_then(|(map, art)| Some((map, art.leaves_in_with(d, roots, how.open_filled_as_closed, how.live_blends)?)))
    {
        return (Arc::clone(map), owned(leaves));
    }
    let (shapes, leaves) = b::shape_builder_shapes_with(d, roots, how.open_filled_as_closed, how.live_blends);
    let clip_inputs = b::clip_inputs(d, &leaves);
    let map = match shared {
        // The tool's map has the outline edges, which erasing and splitting need.
        Some((map, _)) if map.shapes == shapes && map.clip_inputs == clip_inputs => Arc::clone(map),
        _ => Arc::new(BuilderMap::checked(shapes, with_edges, how.gap).without_clip_edges(clip_inputs)),
    };
    (map, owned(leaves))
}

/// What replaces each input after its touched regions and line pieces are removed.
/// A closed stroked path cut by a mask uses its own outline for the remainder.
fn merge_rests(d: &mut Document, leaves: &[Node], map: &BuilderMap, parts: &b::MergeParts, touched: &Touched) -> Vec<Option<Vec<Node>>> {
    let (inputs, rests) = (&parts.inputs, &parts.geometry.rests);
    // What goes in place of each object the map was made from (none: it stays as it is).
    let mut outs: Vec<Option<Vec<Node>>> = vec![];
    for (i, leaf) in leaves.iter().take(map.shapes.len()).enumerate() {
        let mut out = None;
        let pieces: Vec<usize> = map.lines.iter().enumerate().filter(|(_, (l, _))| l.key == i as u64).map(|(k, _)| k).collect();
        let rest = rests.get(i).and_then(Option::as_ref);
        let keep: Vec<usize> = pieces.iter().copied().filter(|k| !touched.lines.contains(k) && !map.line_between(*k, &touched.regions)).collect();
        if rest.is_some() || keep.len() != pieces.len() {
            let mut kept = Vec::new();
            if let Some(rest) = rest {
                let path = parts.stroke_rests.get(i).and_then(Option::as_ref).unwrap_or(&rest.path).clone();
                if !path.is_empty() {
                    kept.push(remnant(d, leaf, path, rest.united.then_some(FillRule::NonZero)));
                }
                if !rest.fallback_open.is_empty() {
                    kept.push(remnant(d, leaf, rest.fallback_open.clone(), None));
                }
            } else if let Some(input) = inputs.get(i).filter(|_| !pieces.is_empty()) {
                // The regions are unchanged, but some open pieces were removed.
                let outline = input.outline.as_ref().unwrap_or(&map.shapes[i].path);
                let retained: Vec<_> =
                    outline.subpaths.iter().filter(|sp| sp.closed || input.fill_closes && po::encloses_area(sp)).cloned().collect();
                if !retained.is_empty() {
                    kept.push(remnant(d, leaf, PathData::new(retained), None));
                }
            }
            kept.extend(keep.into_iter().filter_map(|k| map.lines.get(k)).map(|(line, _)| remnant(d, leaf, line.path.clone(), None)));
            out = Some(kept);
        }
        outs.push(out);
    }
    outs
}

pub(super) fn sb_merge(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "shapeBuilder.merge";
    const WINDING_WARNING: &str = "Some lines inside what is left of a path were removed: the path overlaps itself more than 256 times.";
    let marquee = marquee_param(p, C)?;
    let pts = match points_param(p, "points") {
        Some(pts) => pts,
        // A marquee needs no drag path.
        None if marquee.is_some() && p.get("points").is_none_or(Value::is_null) => vec![],
        None => return Err(bad(C, "missing points [[x,y]…]")),
    };
    if (pts.is_empty() && marquee.is_none()) || !pts.iter().all(|q| finite(*q)) {
        return Err(bad(C, "points must be a non-empty list of finite [x,y]"));
    }
    let erase = switch_or(p, "erase", false, C)?;
    check_numbers(p, &["gap"], C)?;
    let tolerance = crate::cmd::number_in(p, "tolerance", 2.0, (0.0, 1000.0), C)?;
    // Line pieces and edges are only deleted (erase mode), never merged.
    let piece_tol = erase.then_some(tolerance);
    // In Merge Mode, Clicking Stroke Splits the Path: a click (one point) on a stroke splits it; a
    // marquee does not.
    let split_tol = (switch_or(p, "splitStroke", false, C)? && !erase && pts.len() == 1 && marquee.is_none()).then_some(tolerance);
    let open_filled_as_closed = switch_or(p, "openFilledAsClosed", true, C)?;
    let live_blends = switch_or(p, "liveBlendsAsSteps", false, C)?;
    let swatches = match p.get("pickColorFrom") {
        None | Some(Value::Null) => false,
        Some(v) => match v.as_str() {
            Some("artwork") => false,
            Some("swatches") => true,
            _ => return Err(bad(C, format!("pickColorFrom is \"artwork\" or \"swatches\", not {v}"))),
        },
    };
    // The current fill fits the box of what it paints with the shape its swatch gives it.
    let (fill, shaped) = match fill_param(s, p, C)? {
        None if swatches => (Some(s.paint.shown(true)), matches!(s.paint.swatch_place(true), Some(SwatchPlace::Gradient { .. }))),
        f => (f, false),
    };
    let roots = builder_root_ids(s, p)?;
    let gap = gap_param(p);
    // The map the Shape Builder tool already has, which a click or drag of it is made over.
    let shared = s.tool.shape_builder_map().filter(|(_, g)| *g == gap).map(|(map, _)| map).zip(s.tool.shape_builder_art());
    let prepared = s.tool.shape_builder_merge();
    // A marquee's drag starts at its first corner and ends at the opposite one.
    let ends = marquee.map_or_else(|| [pts.first().copied(), pts.last().copied()], |(a, b)| [Some(a), Some(b)]);
    let how = b::MergeHow { gap, open_filled_as_closed, erase, swatches, painted: fill.is_some(), ends, live_blends };
    let label = if erase { "Shape Builder Delete" } else { "Shape Builder" };
    type Built = (Vec<NodeId>, Option<NodeId>, Touched, Option<NodeId>, bool);
    let build = |d: &mut Document, sel: &mut Selection| -> Result<Built> {
        let before = d.clone();
        let (mut map, mut leaves) = merge_map(d, &roots, &how, erase || split_tol.is_some(), shared.as_ref());
        if map.shapes.is_empty() {
            return Err(EngineError::Other("Shape Builder: select paths or compound paths".into()));
        }
        // The tool's map keeps the answer once it has one, so later commands over it do not search
        // again.
        if map.gaps_limited() {
            return Err(sb_gaps_too_many());
        }
        let mut touched = map.merge_touched(&pts, marquee, piece_tol);
        // A click on a stroke splits it before any Blend it touches is expanded, so the Blend
        // stays live; a refused split falls through to the merge below.
        if let Some(tol) = split_tol {
            let outlines = b::drawn_outlines(d, &leaves.iter().collect::<Vec<_>>());
            if let Some((ids, split, touched)) = split_stroke(
                d,
                &roots,
                (&leaves, &outlines),
                &map,
                pts.first().copied().zip(Some(tol)),
                open_filled_as_closed,
                (fill.as_ref(), shaped),
            )? {
                fit_freed_wraps(&before, d, ids.iter().copied())?;
                sel.set(ids.iter().copied());
                return Ok((ids, None, touched, Some(split), false));
            }
        }
        if touched.is_empty() {
            return Err(EngineError::Other("Shape Builder: no region under the pointer".into()));
        }
        // A live Blend touched by the merge is expanded, only that Blend, in this same edit, so the
        // merge below works on real steps and one undo restores the Blend. Untouched Blends stay live.
        let mut expanded = false;
        let blend_ids: Vec<NodeId> = if !how.live_blends {
            vec![]
        } else {
            let mut ids: Vec<NodeId> = vec![];
            let mut seen: HashSet<NodeId> = HashSet::new();
            for &r in &touched.regions {
                if let Some((region, ..)) = map.regions.get(r) {
                    for &src in &region.sources {
                        if let Some(leaf) = leaves.get(src)
                            && matches!(leaf.kind, NodeKind::Blend { .. })
                            && seen.insert(leaf.id)
                        {
                            ids.push(leaf.id);
                        }
                    }
                }
            }
            for (list, pieces) in [(&touched.lines, &map.lines), (&touched.edges, &map.edges)] {
                for &k in list {
                    if let Some(key) = pieces.get(k).map(|(l, _)| l.key)
                        && let Some(leaf) = leaves.get(key as usize)
                        && matches!(leaf.kind, NodeKind::Blend { .. })
                        && seen.insert(leaf.id)
                    {
                        ids.push(leaf.id);
                    }
                }
            }
            // A line piece between two touched regions is removed by the merge even when no
            // piece was touched, so a Blend owning one is expanded as well.
            for (k, (l, _)) in map.lines.iter().enumerate() {
                if map.line_between(k, &touched.regions)
                    && let Some(leaf) = leaves.get(l.key as usize)
                    && matches!(leaf.kind, NodeKind::Blend { .. })
                    && seen.insert(leaf.id)
                {
                    ids.push(leaf.id);
                }
            }
            ids
        };
        if !blend_ids.is_empty() {
            let mut left = vectorcraft_doc::live::max_generated();
            super::super::live::expand_blends(d, &roots, &mut left, None, |n| blend_ids.contains(&n.id))?;
            (map, leaves) = merge_map(d, &roots, &how, erase || split_tol.is_some(), None);
            if map.gaps_limited() {
                return Err(sb_gaps_too_many());
            }
            touched = map.merge_touched(&pts, marquee, piece_tol);
            if touched.is_empty() {
                return Err(EngineError::Other("Shape Builder: no region under the pointer".into()));
            }
            expanded = true;
        }
        let map = &*map;
        // The tool computed this merge on another thread when it would come out the same.
        let ready = prepared.as_ref().filter(|m| {
            std::ptr::eq(m.map.as_ref(), map)
                && !expanded
                && m.how == how
                && m.touched == touched
                && m.art.leaves_in_with(d, &roots, open_filled_as_closed, how.live_blends).is_some()
        });
        let computed;
        let parts = match ready {
            Some(m) => &m.parts,
            None => {
                computed = b::merge_parts(d, &leaves.iter().collect::<Vec<_>>(), map, &touched, &how);
                &computed
            }
        };
        let mut outs = merge_rests(d, &leaves, map, parts, &touched);
        let covered = parts.style.is_some_and(|i| touched.regions.iter().filter_map(|&k| map.regions.get(k)).all(|(r, ..)| r.sources.contains(&i)));
        let (placement, merged_id) = build_merged(d, (&roots, &leaves), parts, covered, (fill.as_ref(), shaped), &mut outs)?;
        let new_ids = replace_leaves(d, &roots, &leaves, outs)?;
        // A key of a blend that stays whole takes the merged shape in as part of it.
        let merged_id = merged_id.map(|m| match placement.and_then(|i| leaves.get(i)) {
            Some(leaf) if d.node(m).is_none() => leaf.id,
            _ => m,
        });
        // What is left of a path has its text wrap options and can have more corners than the path had.
        fit_freed_wraps(&before, d, new_ids.iter().copied())?;
        sel.set(new_ids.iter().copied());
        Ok((new_ids, merged_id, touched, None, parts.geometry.winding_limited))
    };
    let ((ids, merged, touched, split, winding_limited), wrap_dropped) = with_dropped(|| s.edit(label, build))?;
    let mut out = json!({
        "ids": ids_json(&ids),
        "merged": merged.map(|m| m.0),
        "regions": touched.regions.len(),
        "lines": touched.lines.len(),
        "edges": touched.edges.len(),
    });
    if let Some(e) = split {
        out["split"] = json!(e.0);
    }
    warn_then_dropped(&mut out, winding_limited.then_some(WINDING_WARNING), wrap_dropped);
    Ok(out)
}

pub(super) fn sb_copy_region(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "shapeBuilder.copyRegion";
    super::super::pathops::with_trim_param(s, p, C, |s| copy_region(s, p, C))
}

/// Copy the area under the point with the current trimming setting.
fn copy_region(s: &mut Session, p: &Value, c: &str) -> Result<Value> {
    let pt = point_param(p, "point").filter(|q| finite(*q)).ok_or_else(|| bad(c, "missing point [x,y]"))?;
    let open_filled_as_closed = switch_or(p, "openFilledAsClosed", true, c)?;
    let gap = number_or(p, "gap", 0.0, c)?;
    if !(0.0..=po::SHAPE_BUILDER_MAX_GAP).contains(&gap) {
        return Err(bad(c, format!("gap must be 0 to {} pt, not {gap}", po::SHAPE_BUILDER_MAX_GAP)));
    }
    let fill = paint_param(s, p, "fill", c)?;
    let stroke = paint_param(s, p, "stroke", c)?;
    let mut look = s.new_art_look(
        fill.clone().unwrap_or_else(|| s.paint.fill.clone()),
        stroke.clone().unwrap_or_else(|| s.paint.stroke.clone()),
        s.paint.stroke_width,
    );
    for (fill, paint) in [(true, fill), (false, stroke)] {
        if let Some(paint) = paint {
            look.keep_explicit_paint(fill, paint);
        }
    }
    let area = {
        let st = s.doc()?;
        let d = &st.doc;
        let named = match named_ids(p)? {
            Some(ids) => {
                if let Some(bad_id) = ids.iter().find(|i| d.node(**i).is_none()) {
                    return Err(EngineError::NoNode(*bad_id));
                }
                // An object listed with a layer or group that holds it counts once, and a path of a
                // compound path stands for the compound path.
                Some(outermost_in_paint_order(d, &without_protected_members(d, ids)))
            }
            None => None,
        };
        // In isolation mode only the isolated layer or group's paths bound areas, and the new path
        // goes inside it.
        let found = b::fill_area_roots(d, st.isolation, named.as_deref()).map(|(roots, scope)| {
            let mut finder = b::AreaFinder::new(d, &roots, scope, gap, open_filled_as_closed).one_shot();
            let area = finder.find(pt);
            (area, finder.gaps_limited())
        });
        // Past the gap search's work limit the area found, or missed, may run past a gap.
        if found.as_ref().is_some_and(|(_, limited)| *limited) {
            return Err(sb_gaps_too_many());
        }
        found.and_then(|(area, _)| area)
    };
    let Some(area) = area else { return Err(EngineError::Other("Fill Area: no enclosed area under the pointer".into())) };
    let id = s.edit("Fill Area", |d, sel| {
        let mut n = shape_node(d, area.path.clone(), None);
        look.apply(d, &mut n);
        let id = n.id;
        let mut above = Beside::above(d, &[area.above]);
        above.put(d, area.above, vec![n])?;
        above.finish(d)?;
        sel.set([id]);
        Ok(id)
    })?;
    Ok(json!({ "id": id.0, "above": area.above.0 }))
}

/// The faces that Shape Builder makes of the objects, with their bounds, areas ([`region_area`]) and sources, and
/// the open paths and edges between them.
pub(super) fn sb_regions(s: &mut Session, p: &Value) -> Result<Value> {
    let open_filled_as_closed = switch_or(p, "openFilledAsClosed", true, "shapeBuilder.regions")?;
    let live_blends = switch_or(p, "liveBlendsAsSteps", false, "shapeBuilder.regions")?;
    check_numbers(p, &["gap"], "shapeBuilder.regions")?;
    let roots = builder_root_ids(s, p)?;
    let d = &s.doc()?.doc;
    let (shapes, leaves) = b::shape_builder_shapes_with(d, &roots, open_filled_as_closed, live_blends);
    let map = BuilderMap::checked(shapes, true, gap_param(p)).without_clip_edges(b::clip_inputs(d, &leaves));
    if map.gaps_limited() {
        return Err(sb_gaps_too_many());
    }
    let id_of = |i: usize| leaves.get(i).map(|n| n.id.0);
    let regions: Vec<Value> = map
        .regions
        .iter()
        .map(|(r, _, bb)| {
            json!({
                "bounds": [bb.x0, bb.y0, bb.x1, bb.y1],
                "area": region_area(&r.path),
                "sources": r.sources.iter().filter_map(|&i| id_of(i)).collect::<Vec<_>>(),
            })
        })
        .collect();
    let pieces = |list: &[(po::Shape, Rect)]| -> Vec<Value> {
        list.iter().map(|(l, bb)| json!({ "bounds": [bb.x0, bb.y0, bb.x1, bb.y1], "source": id_of(l.key as usize) })).collect()
    };
    Ok(json!({ "regions": regions, "lines": pieces(&map.lines), "edges": pieces(&map.edges) }))
}

/// The area of a region's outline for the reply, or `null` when it cannot be measured, as when the outline is
/// too complex.
fn region_area(path: &PathData) -> Value {
    json!(po::try_area(path, FillRule::NonZero).ok())
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes::rectangle;

    use super::*;

    #[test]
    fn the_area_of_a_region_too_complex_to_measure_is_null() {
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
        let bars = |i: u32| {
            let at = f64::from(i) * 0.5;
            [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)]
        };
        let grid = PathData::new((0..1100).flat_map(bars).flat_map(|bar| rectangle(bar).subpaths).collect());
        assert_eq!(region_area(&grid), Value::Null);
        assert_eq!(region_area(&rectangle(Rect::new(0.0, 0.0, 10.0, 20.0))), json!(200.0));
    }
}
