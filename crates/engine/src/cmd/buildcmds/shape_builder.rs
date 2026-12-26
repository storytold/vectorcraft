use vectorcraft_tools::SwatchPlace;

use super::super::gradient::{new_art_paint_on, new_stroke_bounds};
use super::{
    Arc, Beside, BuilderMap, EngineError, FillRule, Node, NodeId, Paint, PathData, Point, Rect, Result, Session, Touched, Value, as_one_key, b, bad,
    check_numbers, f64_or, fill_param, finite, gap_param, ids_json, is_blend_key, json, marquee_param, named_ids, number_or, outermost, paint_param,
    po, point_param, points_param, remnant, replace_leaves, replace_with_pieces, root_ids, sb_gaps_too_many, shape_node, switch_or,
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
    check_numbers(p, &["tolerance", "gap"], C)?;
    // Line pieces and edges are only deleted (erase mode), never merged.
    let piece_tol = erase.then(|| f64_or(p, "tolerance", 2.0).clamp(0.0, 1000.0));
    // In Merge Mode, Clicking Stroke Splits the Path: a click (one point) on a stroke splits it; a
    // marquee does not.
    let split_tol = (switch_or(p, "splitStroke", false, C)? && !erase && pts.len() == 1 && marquee.is_none())
        .then(|| f64_or(p, "tolerance", 2.0).clamp(0.0, 1000.0));
    let open_filled_as_closed = switch_or(p, "openFilledAsClosed", true, C)?;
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
    let roots = root_ids(s, p)?;
    let gap = gap_param(p);
    // The map the Shape Builder tool already has, which a click or drag of it is made over.
    let shared = s.tool.shape_builder_map().filter(|(_, g)| *g == gap);
    let prepared = s.tool.shape_builder_merge();
    let label = if erase { "Shape Builder Delete" } else { "Shape Builder" };
    let (ids, merged, touched, split, winding_limited) = s.edit(label, |d, sel| {
        let (shapes, leaves) = b::shape_builder_shapes(d, &roots, open_filled_as_closed);
        let built;
        let map = match &shared {
            // The tool's map has the outline edges, which erasing and splitting need.
            Some((m, _)) if m.shapes == shapes => m.as_ref(),
            _ => {
                built = BuilderMap::checked(shapes, erase || split_tol.is_some(), gap);
                &built
            }
        };
        let outlines = b::drawn_outlines(d, &leaves);
        let leaves: Vec<Node> = leaves.into_iter().cloned().collect();
        if map.shapes.is_empty() {
            return Err(EngineError::Other("Shape Builder: select paths or compound paths".into()));
        }
        // The tool's map keeps the answer once it has one, so later commands over it do not search
        // again.
        if map.gaps_limited() {
            return Err(sb_gaps_too_many());
        }
        if let Some(tol) = split_tol
            && let Some(&q) = pts.first()
            && let Some((i, run)) = map.stroke_at(&outlines, q, tol)
            && let (Some(leaf), Some(drawn)) = (leaves.get(i), outlines.get(i))
            && let Some(rest) = po::cut_out(drawn, &run, open_filled_as_closed && leaf.appearance.has_drawn_fill(), b::outline_snap(drawn))
            && rest.length() > b::outline_snap(drawn)
        {
            // The path keeps the rest of it, and a copy of it with the run under the click goes
            // directly above it; the other objects stay as they are. Gradients fitted to the
            // path's bounds keep that fit on both. A key of a blend stays one object: a path
            // with both, or a group of them when the run takes paint of its own.
            if let Some(n) = d.node_mut(leaf.id) {
                n.pin_gradients();
            }
            let pieces: Vec<PathData> = [rest, PathData::single(run)].into_iter().filter(|pd| !pd.is_empty()).collect();
            let mut replaced = Beside::replacing(d, &[leaf.id]);
            let paint = d.node(leaf.id).map(|n| n.appearance.stroke_paint());
            let own_paint = fill.is_some() && fill != paint;
            let (new_ids, split) = if own_paint && is_blend_key(d, leaf.id) {
                let mut nodes: Vec<Node> = pieces.into_iter().map(|pd| remnant(d, leaf, pd, None)).collect();
                if let Some(rest) = nodes.first_mut() {
                    rest.id = leaf.id;
                }
                if let (Some(f), Some(run)) = (&fill, nodes.last_mut()) {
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
            if let Some(f) = &fill
                && let Some(n) = d.node_mut(split)
            {
                give_paint(n, false, f, shaped);
            }
            // The roots stay selected, with the two paths in place of the path when it was one.
            let ids: Vec<NodeId> = roots.iter().flat_map(|r| if *r == leaf.id { new_ids.clone() } else { vec![*r] }).collect();
            sel.set(ids.iter().copied());
            let mut touched = Touched::default();
            touched.add(map.hit(q, Some(tol)));
            return Ok((ids, None, touched, Some(split), false));
        }
        let touched = map.merge_touched(&pts, marquee, piece_tol);
        if touched.is_empty() {
            return Err(EngineError::Other("Shape Builder: no region under the pointer".into()));
        }
        let inputs = b::merge_inputs(&leaves.iter().collect::<Vec<_>>(), open_filled_as_closed);
        // The tool computed this merge on another thread when it would come out the same.
        let ready = prepared.as_ref().filter(|m| {
            shared.as_ref().is_some_and(|(s, _)| Arc::ptr_eq(s, &m.map) && std::ptr::eq(s.as_ref(), map))
                && m.gap == gap
                && m.touched == touched
                && m.inputs == inputs
        });
        let computed;
        let geometry = match ready {
            Some(m) => &m.geometry,
            None => {
                computed = b::merge_geometry(map, &touched, gap, &inputs);
                &computed
            }
        };
        let picked: Vec<&po::Region> = touched.regions.iter().filter_map(|&i| map.regions.get(i).map(|r| &r.0)).collect();
        let union = &geometry.union;
        // Pick Color From Artwork: the merged shape takes the look of the front-most object under the
        // drag's first point, else under its last point, else of the front-most object. Color
        // Swatches: the current fill, with the rest of the look of the front-most object over the
        // first region the drag touched that an object covers, else of the front-most object. A
        // marquee's drag starts at its first corner and ends at the opposite one.
        let top_at = |q: &Point| map.region_at(*q).and_then(|k| map.regions.get(k)).and_then(|(r, ..)| r.top());
        let (first, last) = match marquee {
            Some((a, b)) => (Some(a), Some(b)),
            None => (pts.first().copied(), pts.last().copied()),
        };
        let covered =
            if swatches { picked.iter().find_map(|r| r.top()) } else { first.as_ref().and_then(top_at).or_else(|| last.as_ref().and_then(top_at)) };
        let style_src = covered.or(map.shapes.len().checked_sub(1));
        // What goes in place of each object the map was made from (none: it stays as it is).
        let mut outs: Vec<Option<Vec<Node>>> = vec![];
        let mut merged_id = None;
        for (i, leaf) in leaves.iter().take(map.shapes.len()).enumerate() {
            let mut out = None;
            let pieces: Vec<usize> = map.lines.iter().enumerate().filter(|(_, (l, _))| l.key == i as u64).map(|(k, _)| k).collect();
            let rest = geometry.rests.get(i).and_then(Option::as_ref);
            let keep: Vec<usize> = pieces.iter().copied().filter(|k| !touched.lines.contains(k) && !map.line_between(*k, &touched.regions)).collect();
            if rest.is_some() || keep.len() != pieces.len() {
                let mut kept = Vec::new();
                if let Some(rest) = rest {
                    if !rest.path.is_empty() {
                        kept.push(remnant(d, leaf, rest.path.clone(), rest.united.then_some(FillRule::NonZero)));
                    }
                    if !rest.fallback_open.is_empty() {
                        kept.push(remnant(d, leaf, rest.fallback_open.clone(), None));
                    }
                } else if !pieces.is_empty() {
                    // The regions are unchanged, but some open pieces were removed.
                    if let Some(input) = inputs.get(i) {
                        let outline = input.outline.as_ref().unwrap_or(&map.shapes[i].path);
                        let retained: Vec<_> =
                            outline.subpaths.iter().filter(|sp| sp.closed || input.fill_closes && po::encloses_area(sp)).cloned().collect();
                        if !retained.is_empty() {
                            kept.push(remnant(d, leaf, PathData::new(retained), None));
                        }
                    }
                }
                for k in keep {
                    if let Some((line, _)) = map.lines.get(k) {
                        kept.push(remnant(d, leaf, line.path.clone(), None));
                    }
                }
                out = Some(kept);
            }
            // The merged shape goes in place of the object it takes its look from, so it stays in
            // that object's group (a clip group too).
            if !erase && !union.is_empty() && Some(i) == style_src {
                let mut m = shape_node(d, union.clone(), Some(leaf));
                if let Some(f) = &fill {
                    give_paint(&mut m, true, f, shaped);
                }
                merged_id = Some(m.id);
                out.get_or_insert_with(|| vec![leaf.clone()]).push(m);
            }
            outs.push(out);
        }
        let new_ids = replace_leaves(d, &roots, &leaves, outs)?;
        // A key of a blend that stays whole takes the merged shape in as part of it.
        let merged_id = merged_id.map(|m| match style_src.and_then(|i| leaves.get(i)) {
            Some(leaf) if d.node(m).is_none() => leaf.id,
            _ => m,
        });
        sel.set(new_ids.iter().copied());
        Ok((new_ids, merged_id, touched, None, geometry.winding_limited))
    })?;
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
    if winding_limited {
        out["warning"] = json!(WINDING_WARNING);
    }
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
                // An object listed with a layer or group that holds it counts once.
                Some(outermost(d, ids))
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

pub(super) fn sb_regions(s: &mut Session, p: &Value) -> Result<Value> {
    let open_filled_as_closed = switch_or(p, "openFilledAsClosed", true, "shapeBuilder.regions")?;
    check_numbers(p, &["gap"], "shapeBuilder.regions")?;
    let roots = root_ids(s, p)?;
    let d = &s.doc()?.doc;
    let (shapes, leaves) = b::shape_builder_shapes(d, &roots, open_filled_as_closed);
    let map = BuilderMap::checked(shapes, true, gap_param(p));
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
                "area": po::area(&r.path, FillRule::NonZero),
                "sources": r.sources.iter().filter_map(|&i| id_of(i)).collect::<Vec<_>>(),
            })
        })
        .collect();
    let pieces = |list: &[(po::Shape, Rect)]| -> Vec<Value> {
        list.iter().map(|(l, bb)| json!({ "bounds": [bb.x0, bb.y0, bb.x1, bb.y1], "source": id_of(l.key as usize) })).collect()
    };
    Ok(json!({ "regions": regions, "lines": pieces(&map.lines), "edges": pieces(&map.edges) }))
}
