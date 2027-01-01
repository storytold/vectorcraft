//! Shaper compositions are groups of generated fills/strokes with transparent, editable source
//! art retained underneath. Recipes select topology regions; source edits re-evaluate them in
//! the same undo transaction. Rendering and exporters only see ordinary groups and paths.
use super::pathops::Beside;
use super::textwrap_results::{warn_dropped, with_dropped};
use super::{
    CommandSpec, EngineError, Result, Session, bad, checked_ids_param, cmd, has_doc, id_param, number_or, object_param, point_param,
    recorded_switch_or, switch_or,
};
use craft_geom::{FillRule, PathData, Point, Rect, Shape as _};
use craft_pathops as po;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use vectorcraft_doc::hit::{AncestorClips, HitOptions};
use vectorcraft_doc::path_outline::control_points;
use vectorcraft_doc::shaper::{EdgeEdit, FILL_PREFIX, FaceEdit, FaceSelector, SOURCES, STROKE_PREFIX, ShaperSpec};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeId, NodeKind, changed_nodes};
use vectorcraft_tools::builder::{self as b, BuilderMap};

mod drawn;
mod masks;
use drawn::{Drawn, Undrawn};
use masks::{Gesture, MasksAround};

const MAX_SOURCES: usize = 64;
const MAX_POINTS: usize = 4096;
const MAX_EDITS: usize = 8192;
const SOURCE_REACH: f64 = 6.0;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "shaper.scribble",
            "Shaper",
            [],
            None,
            "{points: [[x,y]…], ids?: [id…] (default: two or more selected objects as-is, even outside isolation, else nearby art within isolation), tolerance?: pt (4), outline?: bool (false; true: the view is in outline, where clipping masks hide nothing)} clipping masks hide art; visible strokes within tolerance can be reached across the mask edge; a scribble that takes too many tests against masked outlines is refused; interior scribbles remove fills; scribbles through several regions merge with the origin fill; ending outside removes fills and boundary strokes; outside scribbles erase stroke pieces. Originals remain editable; in Construction mode or with an original source isolated, the enclosing Shaper Group is replaced and source isolation ends; isolated compound members are refused, isolate the whole compound first → {id, regions, strokes}",
            has_doc,
            scribble
        ),
        cmd!(
            "shaper.select",
            "Select Shaper Face",
            [],
            None,
            "{point: [x,y], source?: bool, tolerance?: pt (3; a source pick always reaches less than 6), outline?: bool (false; true: the view is in outline, where clipping masks hide nothing)} clipping masks hide art; a source pick, or a click with the group or one of its faces selected, can reach a visible outline across the mask edge, and any other click needs a point that the masks show; click selects a group, then a face; with the group or one of its faces selected, a click within tolerance of an original shape's outline enters construction isolation and selects that original; source enters construction isolation and selects an original (while an opacity mask or a pattern is edited, it selects the original and the editing layer stays isolated); while a group's originals are isolated, it selects one of that group's originals; in any other isolation mode, only groups in the isolated object are selected → {id}",
            has_doc,
            select
        ),
        cmd!(
            "shaper.release",
            "Release Shaper Group",
            ["Object", "Shaper"],
            None,
            "{id? (default: selection; a group that is hidden, locked or on a locked artboard is refused)} restore the original paths, which take the text wrap options of the group when it has some → {ids}",
            has_doc,
            release
        ),
        cmd!(
            "shaper.expand",
            "Expand Shaper Group",
            ["Object", "Shaper"],
            None,
            "{id? (default: selection; a group that is hidden, locked or on a locked artboard is refused)} keep the visible result as ordinary paths → {id}",
            has_doc,
            expand
        ),
        cmd!(
            "shaper.releaseSource",
            "Remove from Shaper Group",
            [],
            None,
            "{source: id, group?: id (default: the Shaper Group that holds `source`)} take one original shape out of its Shaper Group: it becomes a path just above the group, keeps its look, takes the text wrap options of the group when it has some and is selected, and Construction mode ends; the group's result is computed again from the shapes left, and a group left with none is removed. Removing a group that serves as a clipping path also releases the clipping mask. In Construction mode, a Selection-tool move that ends with an original shape wholly outside the bounds the group's original shapes had does the same in the move's undo step (object.transform's `releaseOutside`) → {id, warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
            has_doc,
            release_source
        ),
    ]
}

/// The Shaper group's child that keeps its original art.
pub(super) fn source_group(n: &Node) -> Option<&Node> {
    n.extras().shaper.as_ref()?;
    n.children()?.first().map(AsRef::as_ref).filter(|g| g.name.as_deref() == Some(SOURCES))
}
fn sources(n: &Node) -> Vec<Arc<Node>> {
    source_group(n).and_then(Node::children).cloned().unwrap_or_default()
}
fn finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.x.abs() <= 1e9 && p.y.abs() <= 1e9
}

/// Closes open subpaths whose fill encloses an area, each with a straight line as the fill does.
fn close_filled_subpaths(n: &Node, path: &mut PathData) {
    if n.appearance.fill_paint().is_none() {
        return;
    }
    for sub in path.subpaths.iter_mut().filter(|s| !s.closed) {
        if po::encloses_area(sub) {
            *sub = sub.closed_for_fill();
        }
    }
}

/// Counts the source's segments against Shaper's budget and checks its coordinates.
fn source_fits(path: &PathData, count: &mut usize) -> bool {
    *count = count.saturating_add(path.subpaths.iter().map(|s| s.segment_count()).sum::<usize>());
    *count <= 4096 && path.subpaths.iter().flat_map(control_points).all(finite)
}

/// The planar map of the source shapes `src`, and the pieces of the lines that only close the fills of
/// open paths. Those lines bound faces, but they are not among the map's edges, which are drawn.
fn map_of(src: &[Arc<Node>]) -> Result<(BuilderMap, Vec<Undrawn>)> {
    if src.is_empty() || src.len() > MAX_SOURCES {
        return Err(bad("shaper.scribble", "Shaper needs 1–64 source paths"));
    }
    let mut count = 0usize;
    let mut shapes = vec![];
    let mut drawn = Drawn::default();
    for (i, n) in src.iter().enumerate() {
        // test-lint: allow uncut-outline the planar map uses whole source paths
        let (mut path, rule) = b::node_outline(n).ok_or_else(|| bad("shaper.scribble", "use paths or compound paths"))?;
        if !source_fits(&path, &mut count) {
            return Err(bad("shaper.scribble", "source paths are too large for Shaper"));
        }
        if !n.visible {
            path = PathData::default();
        }
        let outline = path.clone();
        close_filled_subpaths(n, &mut path);
        drawn.push(outline, &path);
        shapes.push(po::Shape::new(path, rule, i as u64));
    }
    let arrangement = po::shape_builder(&shapes, true);
    let bounded = |pieces: Vec<po::Shape>| pieces.into_iter().filter_map(|p| p.path.bounds().map(|b| (p, b))).collect();
    // A Shaper Group's faces are what its shapes fill and what its open paths enclose: the gaps
    // closed paths enclose are the Shape Builder's only.
    let open = po::has_open_path(&shapes);
    let regions = arrangement
        .regions
        .into_iter()
        .filter(|r| open || !r.sources.is_empty())
        .filter_map(|r| {
            let bounds = r.path.bounds()?;
            let path = r.path.to_bezpath();
            Some((r, path, bounds))
        })
        .collect();
    let (edges, undrawn) = drawn.divide(&arrangement.edges, &arrangement.lines);
    let map = BuilderMap { shapes, regions, edges: bounded(edges), lines: bounded(arrangement.lines), ..Default::default() };
    if map.regions.is_empty() && map.lines.is_empty() && map.edges.is_empty() {
        return Err(bad("shaper.scribble", "these paths are too degenerate for Shaper"));
    }
    Ok((map, undrawn))
}

fn relative(src: &[Arc<Node>], i: usize, p: Point) -> Point {
    let b = src.get(i).and_then(|n| n.geometric_bounds()).unwrap_or(Rect::ZERO);
    Point::new((p.x - b.x0) / b.width().max(1e-9), (p.y - b.y0) / b.height().max(1e-9))
}
fn absolute(src: &[Arc<Node>], i: usize, p: Point) -> Point {
    let b = src.get(i).and_then(|n| n.geometric_bounds()).unwrap_or(Rect::ZERO);
    Point::new(b.x0 + p.x * b.width(), b.y0 + p.y * b.height())
}
fn face_selector(map: &BuilderMap, src: &[Arc<Node>], i: usize) -> Option<FaceSelector> {
    let (r, _, bounds) = map.regions.get(i)?;
    let source = *r.sources.first()?;
    let point = po::interior_point(&r.path).unwrap_or(bounds.center());
    Some(FaceSelector { sources: r.sources.clone(), anchor: relative(src, source, point) })
}
fn selected_face(map: &BuilderMap, src: &[Arc<Node>], selector: &FaceSelector) -> Option<usize> {
    let point = absolute(src, *selector.sources.first()?, selector.anchor);
    map.regions
        .iter()
        .enumerate()
        .filter(|(_, (r, _, _))| r.sources == selector.sources)
        .min_by(|(_, a), (_, b)| {
            let distance = |r: &b::Face| if r.1.winding(point) != 0 { 0.0 } else { r.2.center().distance(point) };
            distance(a).total_cmp(&distance(b))
        })
        .map(|(i, _)| i)
}
/// Give the face `i` the look `paint`. `shown` is the index of the edit the face shows, which is
/// changed in place when its anchor lies in the face. Otherwise that edit applies to the face only as
/// the nearest one with its sources, and it stays for the face it was made for, which can reappear:
/// the face gets an edit of its own with the same paint source and merge.
fn paint_face(spec: &mut ShaperSpec, map: &BuilderMap, src: &[Arc<Node>], i: usize, shown: Option<usize>, paint: Appearance) {
    let Some(selector) = face_selector(map, src, i) else { return };
    let shown_edit = shown.and_then(|k| spec.faces.get(k));
    let merge = shown_edit.and_then(|e| e.merge);
    // The edits of one merge share its paint source. Files can hold an edit of a merged face
    // without it, after an earlier edit that has it.
    let paint_source = shown_edit
        .and_then(|e| e.paint_source)
        .or_else(|| merge.and_then(|m| spec.faces.iter().filter(|e| e.merge == Some(m)).find_map(|e| e.paint_source)));
    let in_face = |e: &FaceSelector| {
        let point = e.sources.first().map(|source| absolute(src, *source, e.anchor));
        *e == selector || map.regions.get(i).zip(point).is_some_and(|((_, path, _), point)| path.winding(point) != 0)
    };
    if let Some(e) = shown.and_then(|k| spec.faces.get_mut(k)).filter(|e| in_face(&e.selector)) {
        e.paint_source = paint_source;
        e.paint = Some(paint);
    } else {
        spec.faces.push(FaceEdit { selector, erase: false, erase_edges: false, paint_source, merge, paint: Some(paint) });
    }
}
fn piece_point(path: &PathData) -> Option<Point> {
    use craft_geom::ParamCurve as _;
    let sub = path.subpaths.first()?;
    (sub.segment_count() > 0).then(|| sub.segment(sub.segment_count() / 2).eval(0.5))
}
fn pieces(map: &BuilderMap) -> Vec<&po::Shape> {
    map.edges.iter().chain(&map.lines).map(|(p, _)| p).collect()
}
fn side_sources(map: &BuilderMap, p: &po::Shape) -> [Vec<usize>; 2] {
    let mut sides = map.sides(p).map(|i| i.and_then(|i| map.regions.get(i)).map_or(vec![], |r| r.0.sources.clone()));
    sides.sort();
    sides
}
fn edge_selector(map: &BuilderMap, src: &[Arc<Node>], piece: &po::Shape) -> Option<EdgeEdit> {
    let source = usize::try_from(piece.key).ok()?;
    Some(EdgeEdit { source, sides: side_sources(map, piece), anchor: relative(src, source, piece_point(&piece.path)?), erase: true, paint: None })
}
/// Add `edit` of the edge `piece` to the recipe in place of the earlier edits whose anchors lie on
/// that edge. An edit whose anchor lies elsewhere stays, also when `piece` is the nearest edge to it:
/// the edge it was made for can reappear.
fn push_edge(spec: &mut ShaperSpec, src: &[Arc<Node>], piece: &po::Shape, edit: EdgeEdit) {
    let bounds = src.get(edit.source).and_then(|n| n.geometric_bounds()).unwrap_or(Rect::ZERO);
    let on_piece = |p: Point| {
        let point = Point::new(bounds.x0 + p.x * bounds.width(), bounds.y0 + p.y * bounds.height());
        piece.path.nearest(point).is_some_and(|(_, _, _, _, distance)| distance < 1e-5)
    };
    spec.edges.retain(|e| e.source != edit.source || e.sides != edit.sides || !on_piece(e.anchor));
    spec.edges.push(edit);
}
/// The indices of the pieces `edit` applies to: the one nearest its anchor. Files can hold an edit made
/// on an edge with a part that only closes a fill. It applies to the parts of that edge where its source
/// is drawn, if any.
fn selected_edges(map: &BuilderMap, undrawn: &[Undrawn], src: &[Arc<Node>], edit: &EdgeEdit) -> Vec<usize> {
    let point = absolute(src, edit.source, edit.anchor);
    let drawn = pieces(map);
    let nearest = drawn
        .iter()
        .copied()
        .chain(undrawn.iter().map(|u| &u.piece))
        .enumerate()
        .filter(|(_, p)| p.key == edit.source as u64 && side_sources(map, p) == edit.sides)
        .filter_map(|(i, p)| p.path.nearest(point).map(|(_, _, _, _, distance)| (i, distance)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    match nearest {
        Some((i, _)) if i < drawn.len() => vec![i],
        Some((i, _)) => undrawn.get(i - drawn.len()).map_or_else(Vec::new, |u| u.rest.clone()),
        None => vec![],
    }
}
/// The index of the edit each face shows: the last one that applies to it.
fn shown_edits(map: &BuilderMap, src: &[Arc<Node>], spec: &ShaperSpec) -> BTreeMap<usize, usize> {
    spec.faces.iter().enumerate().filter_map(|(k, e)| selected_face(map, src, &e.selector).map(|i| (i, k))).collect()
}
fn edits_at<'a>(spec: &'a ShaperSpec, shown: &BTreeMap<usize, usize>) -> BTreeMap<usize, &'a FaceEdit> {
    shown.iter().filter_map(|(i, k)| spec.faces.get(*k).map(|e| (*i, e))).collect()
}
fn face_edits<'a>(map: &BuilderMap, src: &[Arc<Node>], spec: &'a ShaperSpec) -> BTreeMap<usize, &'a FaceEdit> {
    edits_at(spec, &shown_edits(map, src, spec))
}
fn fill_source(src: &[Arc<Node>], r: &po::Region) -> Option<usize> {
    r.sources.iter().rev().copied().find(|i| src.get(*i).is_some_and(|s| s.visible && !s.appearance.fill_paint().is_none()))
}
/// Regions separated only by covered strokes are one visible face. The closing line of an open path
/// also joins regions with the same fill owner and style. A visible line through a circle still
/// separates two faces, even though their fills have the same source.
fn visible_components(map: &BuilderMap, undrawn: &[Undrawn], src: &[Arc<Node>], edits: &BTreeMap<usize, &FaceEdit>) -> Vec<usize> {
    fn root(parents: &[usize], mut i: usize) -> usize {
        for _ in 0..parents.len() {
            let Some(&next) = parents.get(i) else { return i };
            if next == i {
                return i;
            }
            i = next;
        }
        i
    }
    let owner = |i: usize| {
        let edit = edits.get(&i);
        if edit.is_some_and(|e| e.erase || e.paint.as_ref().is_some_and(|a| a.fill_paint().is_none())) {
            return None;
        }
        edit.and_then(|e| e.paint_source).or_else(|| map.regions.get(i).and_then(|r| fill_source(src, &r.0)))
    };
    let fill = |i: usize, source: usize| {
        edits.get(&i).and_then(|e| e.paint.as_ref()).or_else(|| src.get(source).map(|n| &*n.appearance)).cloned().map(fill_style)
    };
    let mut parents: Vec<usize> = (0..map.regions.len()).collect();
    let closings = undrawn.iter().filter(|u| !u.covers_stroke).map(|u| (&u.piece, false));
    for (piece, drawn) in pieces(map).into_iter().map(|p| (p, true)).chain(closings) {
        let [Some(a), Some(b)] = map.sides(piece) else { continue };
        let (Some(left), Some(right)) = (owner(a), owner(b)) else { continue };
        let merge = |i| edits.get(&i).and_then(|e| e.merge);
        let merged = merge(a).is_some() && merge(a) == merge(b);
        let joined = merged
            || if drawn {
                let covered = left as u64 > piece.key && right as u64 > piece.key;
                let unstroked = src.get(piece.key as usize).is_none_or(|n| !n.visible || n.appearance.stroke_paint().is_none());
                left == right && (covered || unstroked)
            } else {
                left == right && fill(a, left) == fill(b, right)
            };
        if joined {
            let (a, b) = (root(&parents, a), root(&parents, b));
            if let Some(parent) = parents.get_mut(a) {
                *parent = b;
            }
        }
    }
    (0..parents.len()).map(|i| root(&parents, i)).collect()
}

fn fill_style(mut a: Appearance) -> Appearance {
    a.items.retain(AppearanceItem::is_fill);
    a
}
fn stroke_style(mut a: Appearance) -> Appearance {
    a.items.retain(|i| !i.is_fill());
    a
}

/// Join compatible strokes at two-way junctions. Branches stay separate; a line
/// crossing a circle must not turn into the circle's outline at the intersection.
fn join_strokes(nodes: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    const TOL: f64 = 1e-5;
    type End = (usize, bool);
    let mut buckets: BTreeMap<(i64, i64), Vec<(End, Point)>> = BTreeMap::new();
    let key = |p: Point| finite(p).then(|| ((p.x / TOL).floor() as i64, (p.y / TOL).floor() as i64));
    for (i, n) in nodes.iter().enumerate() {
        let Some(sp) = n.path_data().filter(|p| p.subpaths.len() == 1).and_then(|p| p.subpaths.first()).filter(|p| !p.closed) else { continue };
        for (last, a) in [(false, sp.anchors.first()), (true, sp.anchors.last())] {
            if let Some(a) = a
                && let Some(key) = key(a.p)
            {
                buckets.entry(key).or_default().push(((i, last), a.p));
            }
        }
    }
    let mut connections: BTreeMap<End, End> = BTreeMap::new();
    for entries in buckets.values() {
        for &(end, p) in entries {
            let Some((x, y)) = key(p) else { continue };
            let mut near = vec![];
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(entries) = buckets.get(&(x + dx, y + dy)) {
                        near.extend(entries.iter().filter(|(_, q)| p.distance(*q) <= TOL).map(|(end, _)| *end));
                    }
                }
            }
            if near.len() != 2 {
                continue;
            }
            let Some(other) = near.into_iter().find(|e| *e != end) else { continue };
            let Some((a, b)) = nodes.get(end.0).zip(nodes.get(other.0)) else { continue };
            if a.appearance == b.appearance && a.opacity == b.opacity && a.blend == b.blend {
                connections.insert(end, other);
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut out = vec![];
    // Open chains first, then closed loops. This avoids beginning in a chain's middle.
    let starts = nodes
        .iter()
        .enumerate()
        .flat_map(|(i, _)| [(i, false), (i, true)])
        .filter(|e| !connections.contains_key(e))
        .chain(nodes.iter().enumerate().map(|(i, _)| (i, false)));
    for start in starts {
        if seen.contains(&start.0) {
            continue;
        }
        if let Some(node) = nodes.get(start.0).filter(|n| n.path_data().is_none_or(|p| p.subpaths.len() != 1)) {
            seen.insert(start.0);
            out.push(node.clone());
            continue;
        }
        let mut end = start;
        let mut prototype = start.0;
        let mut path = craft_geom::SubPath::default();
        loop {
            if !seen.insert(end.0) {
                break;
            }
            prototype = prototype.min(end.0);
            let Some(mut next) = nodes.get(end.0).and_then(|n| n.path_data()).and_then(|p| p.subpaths.first()).cloned() else { break };
            if end.1 {
                next.reverse();
            }
            if path.anchors.is_empty() {
                path = next;
            } else {
                if let Some((a, b)) = path.anchors.last_mut().zip(next.anchors.first()) {
                    *a = craft_geom::Anchor::with_handles(a.p, a.h_in, b.h_out);
                }
                path.anchors.extend(next.anchors.into_iter().skip(1));
            }
            let Some(&next) = connections.get(&(end.0, !end.1)) else { break };
            if next == start {
                if let Some(last) = path.anchors.pop()
                    && let Some(first) = path.anchors.first_mut()
                {
                    *first = craft_geom::Anchor::with_handles(first.p, last.h_in, first.h_out);
                }
                path.closed = true;
                break;
            }
            end = next;
        }
        if let Some(mut node) = nodes.get(prototype).cloned() {
            if let Some(p) = Arc::make_mut(&mut node).path_data_mut() {
                *p = PathData::new(vec![path]);
            }
            out.push(node);
        }
    }
    out
}

/// The faces and strokes of a Shaper Group, each with an id from `fresh`.
fn generated(
    fresh: &mut dyn FnMut() -> NodeId,
    src: &[Arc<Node>],
    spec: &ShaperSpec,
    map: &BuilderMap,
    undrawn: &[Undrawn],
) -> Result<Vec<Arc<Node>>> {
    if spec.faces.len() + spec.edges.len() > MAX_EDITS {
        return Err(bad("shaper.scribble", "too many Shaper edits"));
    }
    let edits = face_edits(map, src, spec);
    let mut fills: BTreeMap<(Option<u64>, usize), Vec<usize>> = BTreeMap::new();
    for (i, (r, _, _)) in map.regions.iter().enumerate() {
        let edit = edits.get(&i);
        if edit.is_some_and(|e| e.erase) {
            continue;
        }
        if edit.and_then(|e| e.paint_source).or_else(|| fill_source(src, r)).is_none() {
            continue;
        }
        let merge = edit.and_then(|e| e.merge);
        fills.entry((merge, if merge.is_some() { 0 } else { i })).or_default().push(i);
    }
    let mut out = vec![];
    for indices in fills.values() {
        let Some(&i) = indices.first() else { continue };
        let Some((region, _, _)) = map.regions.get(i) else { continue };
        let edit = edits.get(&i);
        let Some(source) = edit.and_then(|e| e.paint_source).or_else(|| fill_source(src, region)).and_then(|i| src.get(i)) else { continue };
        let path = po::unite_all(&indices.iter().filter_map(|i| map.regions.get(*i).map(|r| (&r.0.path, FillRule::NonZero))).collect::<Vec<_>>());
        let style = edit.and_then(|e| e.paint.clone()).unwrap_or_else(|| (*source.appearance).clone());
        let mut n = Node::path(fresh(), path, fill_style(style));
        n.opacity = source.opacity;
        n.blend = source.blend;
        n.name = Some(format!("{FILL_PREFIX}{i}"));
        out.push(Arc::new(n));
    }
    let edge_edits: BTreeMap<usize, &EdgeEdit> =
        spec.edges.iter().flat_map(|e| selected_edges(map, undrawn, src, e).into_iter().map(move |i| (i, e))).collect();
    let mut strokes = vec![];
    for (i, piece) in pieces(map).into_iter().enumerate() {
        let sides = map.sides(piece);
        let merge = |r: Option<usize>| r.and_then(|r| edits.get(&r)).and_then(|e| e.merge);
        let merged_inside = merge(sides[0]).is_some() && merge(sides[0]) == merge(sides[1]);
        // An exiting scribble removes the exposed stroke around the deleted area.
        // Its shared boundary with surviving art still closes that art's contour.
        let erased_boundary =
            sides.iter().any(Option::is_some) && sides.iter().all(|r| r.is_none_or(|r| edits.get(&r).is_some_and(|e| e.erase && e.erase_edges)));
        let occluded = sides
            .iter()
            .all(|r| r.and_then(|r| map.regions.get(r)).and_then(|r| fill_source(src, &r.0)).is_some_and(|source| source as u64 > piece.key));
        if merged_inside || erased_boundary || occluded || edge_edits.get(&i).is_some_and(|e| e.erase) {
            continue;
        }
        let Some(source) = src.get(piece.key as usize) else { continue };
        let style = edge_edits.get(&i).and_then(|e| e.paint.clone()).unwrap_or_else(|| (*source.appearance).clone());
        if style.stroke_paint().is_none() {
            continue;
        }
        let mut n = Node::path(fresh(), piece.path.clone(), stroke_style(style));
        n.opacity = source.opacity;
        n.blend = source.blend;
        n.name = Some(format!("{STROKE_PREFIX}{i}"));
        strokes.push(Arc::new(n));
    }
    out.extend(join_strokes(strokes));
    Ok(out)
}

/// The children of the Shaper Group `group` with the faces and strokes `made` in place of its own. One with the
/// name of an earlier one keeps that one's id.
fn with_generated(group: &Node, made: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    let mut children = group.children().and_then(|c| c.first()).cloned().into_iter().collect::<Vec<_>>();
    let old_ids: BTreeMap<&str, NodeId> =
        group.children().into_iter().flatten().skip(1).filter_map(|n| n.name.as_deref().map(|name| (name, n.id))).collect();
    for mut n in made {
        if let Some(id) = n.name.as_deref().and_then(|name| old_ids.get(name)) {
            Arc::make_mut(&mut n).id = *id;
        }
        children.push(n);
    }
    children
}

/// Makes the result of `group`, a Shaper Group in stored art, again when its originals changed since `before`,
/// with ids from `fresh` for faces and strokes that it did not have. It keeps the result it has when its
/// originals no longer make one.
pub(super) fn follow_originals(before: &Node, group: &mut Node, fresh: &mut dyn FnMut() -> NodeId) {
    if source_group(group).is_none() {
        return;
    }
    let src = sources(group);
    if sources(before) == src {
        return;
    }
    let spec = group.extras().shaper.as_deref().cloned().unwrap_or_default();
    let Ok(made) = map_of(&src).and_then(|(map, undrawn)| generated(fresh, &src, &spec, &map, &undrawn)) else { return };
    let children = with_generated(group, made);
    if let Some(own) = group.children_mut() {
        *own = children;
    }
}

fn changed_shaper_groups(before: &[Arc<Node>], after: &[Arc<Node>], out: &mut Vec<NodeId>) {
    for (_, a, b) in changed_nodes(before, after) {
        if a.extras().shaper.is_some() {
            out.push(a.id);
        }
        if let Some(children) = a.children() {
            changed_shaper_groups(b.and_then(|b| b.children()).map_or(&[], Vec::as_slice), children, out);
        }
    }
}

/// Re-evaluate only groups whose original art changed. Errors reach Session::edit's rollback.
/// Returns whether any Shaper group's artwork was rebuilt or modified.
pub(crate) fn refresh(before: &Document, d: &mut Document) -> Result<bool> {
    let mut ids = vec![];
    changed_shaper_groups(&before.layers, &d.layers, &mut ids);
    if ids.is_empty() {
        return Ok(false);
    }
    // Groups whose source art is all gone are removed through `emptied`, which is made when the
    // first one is found.
    let mut emptied: Option<Beside> = None;
    let mut before_mask_removal = None;
    let mut rebuilt_any = false;
    for &id in &ids {
        let Some(current) = d.node(id).cloned() else { continue };
        let Some(old) = before.node(id) else { continue };
        let src = sources(&current);
        let source_changed = sources(old) != src;
        let output_changed = current.children().is_some_and(|children| {
            children
                .iter()
                .skip(1)
                .any(|n| old.children().and_then(|c| c.iter().find(|o| o.id == n.id)).is_some_and(|o| o.appearance != n.appearance))
        });
        if !source_changed && !output_changed {
            continue;
        }
        if src.is_empty() {
            if before_mask_removal.is_none()
                && d.parent_of(id).and_then(|p| d.node(p)).and_then(Node::clipping_path).is_some_and(|mask| mask.id == id)
            {
                before_mask_removal = Some(d.clone());
            }
            emptied.get_or_insert_with(|| Beside::replacing(d, &ids)).put(d, id, vec![])?;
            rebuilt_any = true;
            continue;
        }
        let (map, undrawn) = map_of(&src)?;
        let mut spec = current.extras().shaper.as_deref().cloned().unwrap_or_default();
        let previous = sources(old);
        if previous.iter().map(|s| s.id).ne(src.iter().map(|s| s.id)) {
            // Source insertion, deletion or reordering updates the index-based recipes.
            let index = |i: usize| previous.get(i).and_then(|old| src.iter().position(|n| n.id == old.id));
            spec.faces.retain_mut(|e| {
                let Some(indices) = e.selector.sources.iter().map(|i| index(*i)).collect::<Option<Vec<_>>>() else { return false };
                let paint_source = match e.paint_source {
                    Some(i) => {
                        let Some(i) = index(i) else { return false };
                        Some(i)
                    }
                    None => None,
                };
                e.selector.sources = indices;
                e.selector.sources.sort();
                e.paint_source = paint_source;
                true
            });
            spec.edges.retain_mut(|e| {
                let Some(source) = index(e.source) else { return false };
                for side in &mut e.sides {
                    let Some(indices) = side.iter().map(|i| index(*i)).collect::<Option<Vec<_>>>() else { return false };
                    *side = indices;
                    side.sort();
                }
                e.sides.sort();
                e.source = source;
                true
            });
        }
        if output_changed {
            for n in current.children().into_iter().flatten().skip(1) {
                let Some(o) = old.children().and_then(|c| c.iter().find(|o| o.id == n.id)) else { continue };
                if o.appearance == n.appearance {
                    continue;
                }
                if let Some(i) = n.name.as_deref().and_then(|s| s.strip_prefix(FILL_PREFIX)).and_then(|s| s.parse::<usize>().ok()) {
                    let shown = shown_edits(&map, &src, &spec);
                    let existing = edits_at(&spec, &shown);
                    let merge = existing.get(&i).and_then(|e| e.merge);
                    let components = visible_components(&map, &undrawn, &src, &existing);
                    let related: Vec<usize> = if let Some(m) = merge {
                        existing.iter().filter(|(_, e)| e.merge == Some(m)).map(|(i, _)| *i).collect()
                    } else {
                        components.iter().enumerate().filter(|(_, c)| Some(*c) == components.get(i)).map(|(i, _)| i).collect()
                    };
                    for i in related {
                        paint_face(&mut spec, &map, &src, i, shown.get(&i).copied(), (*n.appearance).clone());
                    }
                } else if n.name.as_deref().is_some_and(|s| s.starts_with(STROKE_PREFIX)) {
                    // One joined output may contain pieces from several original paths.
                    for piece in pieces(&map) {
                        let contained = piece
                            .path
                            .subpaths
                            .iter()
                            .flat_map(|s| &s.anchors)
                            .all(|a| n.path_data().and_then(|p| p.nearest(a.p)).is_some_and(|p| p.4 < 1e-5))
                            && piece_point(&piece.path).is_some_and(|point| n.path_data().and_then(|p| p.nearest(point)).is_some_and(|p| p.4 < 1e-5));
                        if contained && let Some(mut e) = edge_selector(&map, &src, piece) {
                            e.erase = false;
                            e.paint = Some((*n.appearance).clone());
                            push_edge(&mut spec, &src, piece, e);
                        }
                    }
                }
            }
        }
        let made = generated(&mut || d.alloc_id(), &src, &spec, &map, &undrawn)?;
        let children = with_generated(&current, made);
        let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
        n.extras_mut().shaper = Some(Box::new(spec));
        if let Some(ch) = n.children_mut() {
            *ch = children;
        }
        rebuilt_any = true;
    }
    emptied.map_or(Ok(()), |e| e.finish(d))?;
    if let Some(before_mask_removal) = before_mask_removal {
        super::refresh_clips(&before_mask_removal, d)?;
    }
    Ok(rebuilt_any)
}

/// The Shaper Group in Construction mode: the one whose source shapes are isolated.
fn constructed(st: &crate::DocState) -> Option<NodeId> {
    let isolated = st.isolation?;
    st.doc.parent_of(isolated).filter(|g| st.doc.node(*g).and_then(source_group).is_some_and(|s| s.id == isolated))
}

/// The owning Shaper Group of an original source path.
fn source_owner(doc: &Document, id: NodeId) -> Option<NodeId> {
    let source = doc.parent_of(id)?;
    doc.parent_of(source).filter(|g| doc.node(*g).and_then(source_group).is_some_and(|s| s.id == source))
}

/// Whether `id` is a Shaper Group's sources group, the row that holds its original shapes.
pub(super) fn is_source_group(doc: &Document, id: NodeId) -> bool {
    doc.parent_of(id).and_then(|g| doc.node(g)).and_then(source_group).is_some_and(|s| s.id == id)
}

/// The lowest index that art can take in `parent`: above the sources group of a Shaper Group, which is found
/// by its place at the bottom ([`source_group`]).
pub(super) fn lowest_index(doc: &Document, parent: Option<NodeId>) -> usize {
    usize::from(parent.and_then(|p| doc.node(p)).and_then(source_group).is_some())
}

/// Fails when one of `rows` is a Shaper Group's sources group ([`is_source_group`]): without it
/// the group has nothing to draw and is removed ([`refresh`]), and the shapes moved out are transparent.
pub(super) fn keep_source_groups(doc: &Document, rows: &[NodeId]) -> Result<()> {
    if rows.iter().any(|id| is_source_group(doc, *id)) {
        return Err(EngineError::Other("a Shaper Group's sources group stays in the group: move the shapes in it instead".into()));
    }
    Ok(())
}

/// The objects a scribble may take: everything the Selection tool reaches, or in isolation mode the
/// objects in the isolated layer or plain group, else the isolated object itself (a Shaper Group in
/// Construction mode or with an original source isolated).
fn scribble_art(st: &crate::DocState) -> Vec<NodeId> {
    if let Some(group) = constructed(st).or_else(|| source_owner(&st.doc, st.isolation?)) {
        return vec![group];
    }
    match st.isolation {
        Some(isolated)
            if st.doc.node(isolated).is_some_and(|n| {
                let e = n.extras();
                !n.is_layer()
                    && (!matches!(n.kind, NodeKind::Group { .. })
                        || n.is_compound_shape()
                        || b::is_live_paint(n)
                        || e.shaper.is_some()
                        || e.graph.is_some()
                        || e.trace.is_some()
                        || e.dimension.is_some()
                        || e.flare.is_some()
                        || e.objects_on_path.is_some())
            }) =>
        {
            vec![isolated]
        }
        isolation => super::select::selectable(&st.doc, isolation),
    }
}

/// The objects that `gesture` takes, back to front: those near it in each container where it reaches
/// something that the clipping masks, read with `opt`, show. The shapes they overlap come with them,
/// hidden or not.
fn candidates(s: &Session, p: &Value, gesture: &Gesture<'_>, opt: HitOptions) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    let tolerance = gesture.tolerance;
    let area = gesture.area;
    let supplied = p.get("ids").map(|_| checked_ids_param(s, p, "ids", "shaper.scribble")).transpose()?;
    let expand = supplied.is_none() && st.selection.objects.len() < 2;
    let ids = supplied.unwrap_or_else(|| if st.selection.objects.len() > 1 { st.selection.objects.clone() } else { scribble_art(st) });
    let editable = st.doc.editable();
    let eligible: Vec<NodeId> = ids
        .into_iter()
        .filter(|id| {
            editable(*id)
                && st.doc.node(*id).is_some_and(|n| {
                    !matches!(n.kind, NodeKind::Path { guide: true, .. } | NodeKind::Path { clipping: true, .. })
                        // test-lint: allow uncut-outline this only asks whether the object is a path
                        && (n.extras().shaper.is_some() || b::node_outline(n).is_some())
                })
        })
        .collect();
    let bounds = |id| st.doc.node(id).and_then(Node::geometric_bounds).map(|b| b.inflate(tolerance, tolerance));
    let overlaps = |a: Rect, b: Rect| a.intersect(b).area() > 0.0;
    let near = eligible.iter().filter_map(|id| bounds(*id).filter(|b| overlaps(*b, area)).map(|b| (*id, b.intersect(area)))).collect();
    let mut ids = MasksAround::new(&st.doc, opt).reached(near, gesture)?;
    if expand {
        // A protruding line must still be split at the shape it passes through, even when
        // the scribble itself never enters that shape. Include the connected neighbourhood.
        loop {
            let next: Vec<NodeId> = eligible
                .iter()
                .copied()
                .filter(|id| {
                    !ids.contains(id)
                        && bounds(*id).is_some_and(|bb| {
                            ids.iter()
                                .any(|other| st.doc.parent_of(*other) == st.doc.parent_of(*id) && bounds(*other).is_some_and(|b| overlaps(bb, b)))
                        })
                })
                .collect();
            if next.is_empty() {
                break;
            }
            ids.extend(next);
            if ids.len() > MAX_SOURCES {
                return Err(bad("shaper.scribble", "too many overlapping paths for Shaper"));
            }
        }
    }
    let ids = b::sorted_roots(&st.doc, &ids);
    let parent = ids.first().and_then(|id| st.doc.position(*id)).map(|p| p.0);
    if ids.iter().any(|id| st.doc.position(*id).map(|p| p.0) != parent) {
        return Err(bad("shaper.scribble", "overlapping Shaper paths must be in the same layer or group"));
    }
    if ids.iter().any(|id| st.doc.parent_of(*id).and_then(|p| st.doc.node(p)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }))) {
        return Err(bad("shaper.scribble", "isolate the whole compound path before scribbling"));
    }
    if ids.iter().any(|id| source_owner(&st.doc, *id).is_some()) {
        return Err(bad("shaper.scribble", "scribble the enclosing Shaper Group instead of its source paths"));
    }
    Ok(ids)
}

fn scribble(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "shaper.scribble";
    let input = p
        .get("points")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty() && a.len() <= MAX_POINTS)
        .ok_or_else(|| bad(C, "points must contain 1–4096 coordinates"))?;
    let pts = input
        .iter()
        .map(|v| point_param(&json!({"p": v}), "p").filter(|p| finite(*p)).ok_or_else(|| bad(C, "invalid point")))
        .collect::<Result<Vec<_>>>()?;
    let tolerance = number_or(p, "tolerance", 4.0, C)?;
    if !tolerance.is_finite() || !(0.01..=1000.0).contains(&tolerance) {
        return Err(bad(C, "invalid tolerance"));
    }
    let step = (tolerance / 2.0).max(0.5);
    let sample_count = pts.windows(2).map(|w| (w[0].distance(w[1]) / step).ceil()).sum::<f64>();
    if sample_count > 65_536.0 {
        return Err(bad(C, "scribble is too long"));
    }
    let points = b::sample_polyline(&pts, step);
    let opt = masks::options(s.doc()?.isolation, switch_or(p, "outline", false, C)?);
    let area = points.iter().fold(Rect::new(f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| b.union_pt(*p)).inflate(tolerance, tolerance);
    let gesture = Gesture { points: &pts, samples: &points, tolerance, area };
    let roots = candidates(s, p, &gesture, opt)?;
    if roots.is_empty() {
        return Ok(json!({"id": null, "regions": 0, "strokes": 0}));
    }
    let mut src = vec![];
    // The object that each of `src` comes from.
    let mut owners = vec![];
    let mut spec = ShaperSpec::default();
    let mut next_merge = 1u64;
    for id in &roots {
        let n = s.doc()?.doc.node(*id).ok_or(EngineError::NoNode(*id))?;
        if let Some(previous) = n.extras().shaper.as_deref() {
            let offset = src.len();
            let merge_offset = next_merge;
            for mut e in previous.faces.clone() {
                for i in &mut e.selector.sources {
                    *i = i.saturating_add(offset);
                }
                e.paint_source = e.paint_source.map(|i| i.saturating_add(offset));
                e.merge = e.merge.map(|i| i.saturating_add(merge_offset));
                next_merge = next_merge.max(e.merge.unwrap_or(0).saturating_add(1));
                spec.faces.push(e);
            }
            for mut e in previous.edges.clone() {
                e.source = e.source.saturating_add(offset);
                for side in &mut e.sides {
                    for i in side {
                        *i = i.saturating_add(offset);
                    }
                }
                spec.edges.push(e);
            }
            src.extend(sources(n));
        } else {
            src.push(Arc::new(n.clone()));
        }
        owners.resize(src.len(), *id);
    }
    let (map, undrawn) = map_of(&src)?;
    let shown = MasksAround::new(&s.doc()?.doc, opt).of_sources(&owners);
    let edits = face_edits(&map, &src, &spec);
    let filled = |i: usize| edits.get(&i).is_none_or(|e| !e.erase) && map.regions.get(i).and_then(|r| fill_source(&src, &r.0)).is_some();
    let components = visible_components(&map, &undrawn, &src, &edits);
    // Every face the scribble crosses, however narrow.
    let faces: std::collections::BTreeSet<usize> =
        shown.regions_along(&map, &pts)?.into_iter().filter(|i| filled(*i)).filter_map(|i| components.get(i).copied()).collect();
    let touched: Vec<usize> = components.iter().enumerate().filter(|(_, c)| faces.contains(c)).map(|(i, _)| i).collect();
    let first = points.first().copied().unwrap_or(Point::ZERO);
    let last = points.last().copied().unwrap_or(first);
    let origin = shown.region_at(&map, first).filter(|i| filled(*i));
    let exits = shown.region_at(&map, last).is_none();
    let merge = origin.is_some() && faces.len() > 1 && !exits;
    let paint_source =
        origin.and_then(|i| edits.get(&i).and_then(|e| e.paint_source).or_else(|| map.regions.get(i).and_then(|r| fill_source(&src, &r.0))));
    let origin_paint = origin.and_then(|i| edits.get(&i).and_then(|e| e.paint.clone()));
    for &i in &touched {
        if let Some(selector) = face_selector(&map, &src, i) {
            spec.faces.push(FaceEdit {
                selector,
                erase: !merge,
                erase_edges: exits,
                paint_source,
                merge: merge.then_some(next_merge),
                paint: origin_paint.clone(),
            });
        }
    }
    let mut strokes = 0;
    if touched.is_empty() {
        // Every stroke the scribble crosses or passes within `tolerance` of, however small that is.
        let hits = shown.strokes_along(&map, &gesture)?;
        let piece_ids = hits.edges.iter().copied().chain(hits.lines.iter().map(|i| map.edges.len() + i));
        for i in piece_ids {
            if let Some((piece, e)) = pieces(&map).get(i).and_then(|p| Some((*p, edge_selector(&map, &src, p)?))) {
                push_edge(&mut spec, &src, piece, e);
                strokes += 1;
            }
        }
    }
    if touched.is_empty() && strokes == 0 {
        return Ok(json!({"id": null, "regions": 0, "strokes": 0}));
    }
    let id = s.edit("Shaper", |d, sel| {
        let top = *roots.last().ok_or_else(|| bad(C, "no source art"))?;
        let (parent, index, _) = d.position(top).ok_or(EngineError::NoNode(top))?;
        let earlier = roots.iter().filter(|id| **id != top && d.position(**id).is_some_and(|p| p.1 < index)).count();
        let source_id = d.alloc_id();
        let mut source = Node::group(source_id, src.clone());
        source.name = Some(SOURCES.into());
        source.opacity = 0.0;
        let mut children = vec![Arc::new(source)];
        children.extend(generated(&mut || d.alloc_id(), &src, &spec, &map, &undrawn)?);
        let id = d.alloc_id();
        let mut group = Node::group(id, children);
        group.name = Some("Shaper Group".into());
        group.extras_mut().shaper = Some(Box::new(spec));
        // Made of a clipping path alone, the group clips in its place.
        if let [root] = roots.as_slice() {
            super::object::mark_replacement(d, &[*root], &mut group);
        }
        d.keep_template_sources(&roots, |d| {
            d.remove_many(&roots)?;
            d.insert(parent, index.saturating_sub(earlier), group)
        })?;
        sel.set([id]);
        Ok(id)
    })?;
    // Isolation mode goes on when the Shaper Group was made inside the isolated object.
    let st = s.doc()?;
    if !vectorcraft_tools::in_isolation(&st.doc, st.isolation, id) {
        end_isolation(s)?;
    }
    Ok(json!({"id": id.0, "regions": touched.len(), "strokes": strokes}))
}

/// The topmost editable Shaper Group at `point` and the object picked in it.
/// When `within` is given, only that group is considered, and when `scope` is, only the groups in it.
/// A source pick can reach a visible outline across a mask edge.
fn group_at(
    d: &Document,
    point: Point,
    construction: bool,
    within: Option<NodeId>,
    scope: Option<NodeId>,
    opt: HitOptions,
) -> Result<Option<(NodeId, NodeId)>> {
    let mut groups = vec![];
    let editable = d.editable();
    d.walk(|n| {
        if n.extras().shaper.is_some()
            && within.is_none_or(|g| g == n.id)
            && editable(n.id)
            && vectorcraft_tools::in_isolation(d, scope, n.id)
            && (if construction { source_group(n).and_then(Node::geometric_bounds) } else { n.geometric_bounds() })
                .is_some_and(|b| b.inflate(SOURCE_REACH, SOURCE_REACH).contains(point))
        {
            groups.push(n);
        }
    });
    let mut around = MasksAround::new(d, opt);
    let all = AncestorClips::default();
    for n in groups.into_iter().rev() {
        let masks = around.of(n.id).unwrap_or(&all);
        let shown = masks.contains_inclusive(point);
        if construction && let Some(source) = source_at(n, point, masks, shown)? {
            return Ok(Some((n.id, source)));
        }
        if shown {
            return Ok(Some((n.id, n.id)));
        }
    }
    Ok(None)
}

/// The visible, unlocked original shapes of Shaper Group `n`, topmost first.
fn editable_sources(n: &Node) -> impl Iterator<Item = &Node> {
    source_group(n).and_then(Node::children).into_iter().flatten().rev().filter(|s| s.visible && !s.locked).map(AsRef::as_ref)
}

/// The topmost editable Shaper Group that is selected, or has a face selected, with a visible,
/// unlocked original shape whose outline lies within `tolerance` of `point`, and the topmost such
/// shape in it; `None` when a Shaper Group that [`group_at`] finds at `point` lies above it. When
/// `scope` is given, only the groups in it count. The parts of an outline that the clipping masks
/// around the group, read with `opt`, hide are passed over.
fn outline_at(
    d: &Document,
    selection: &vectorcraft_doc::Selection,
    point: Point,
    tolerance: f64,
    scope: Option<NodeId>,
    opt: HitOptions,
) -> Result<Option<(NodeId, NodeId)>> {
    let mut hit = Ok(None);
    let editable = d.editable();
    let mut around = MasksAround::new(d, opt);
    let all = AncestorClips::default();
    d.walk(|n| {
        let Ok(previous) = hit else { return };
        if n.extras().shaper.is_none() || !editable(n.id) || !vectorcraft_tools::in_isolation(d, scope, n.id) {
            return;
        }
        let picked = selection.contains(n.id) || selection.objects.iter().any(|id| d.parent_of(*id) == Some(n.id));
        let covers = n.geometric_bounds().is_some_and(|b| b.inflate(6.0, 6.0).contains(point));
        if !picked && !covers {
            return;
        }
        let masks = around.of(n.id).unwrap_or(&all);
        let source = if picked { source_outline_at(n, point, masks, tolerance) } else { Ok(None) };
        hit = source.map(|source| source.map(|source| (n.id, source)).or_else(|| previous.filter(|_| !(covers && masks.contains_inclusive(point)))));
    });
    hit
}

/// The topmost visible, unlocked original shape of Shaper Group `node` whose outline shows within
/// `tolerance` of `point` inside `masks`, the masks around the group.
fn source_outline_at(node: &Node, point: Point, masks: &AncestorClips, tolerance: f64) -> Result<Option<NodeId>> {
    for source in editable_sources(node) {
        if masks::outline_distance(masks, source, point, tolerance)? <= tolerance {
            return Ok(Some(source.id));
        }
    }
    Ok(None)
}

/// The topmost editable original whose visible outline is within reach or whose area covers the point inside the masks.
fn source_at(node: &Node, point: Point, masks: &AncestorClips, shown: bool) -> Result<Option<NodeId>> {
    for source in editable_sources(node) {
        if (shown && masks::covers(source, point)) || masks::outline_distance(masks, source, point, SOURCE_REACH)? < SOURCE_REACH {
            return Ok(Some(source.id));
        }
    }
    Ok(None)
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    let point = point_param(p, "point").filter(|p| finite(*p)).ok_or_else(|| bad("shaper.select", "missing point"))?;
    let st = s.doc()?;
    let source = recorded_switch_or(p, "source", false, "shaper.select")?;
    let tolerance = number_or(p, "tolerance", 3.0, "shaper.select")?;
    if !tolerance.is_finite() || !(0.0..=1000.0).contains(&tolerance) {
        return Err(bad("shaper.select", "invalid tolerance"));
    }
    // In Construction mode a source pick stays in the group whose source shapes are isolated.
    let isolated = constructed(st);
    // In any other isolation mode a pick stays in the isolated object.
    let scope = if isolated.is_some() { None } else { st.isolation };
    // With a group or one of its faces selected, a click on one of its original shapes' outlines
    // enters Construction mode with the topmost such shape selected, wherever the outline lies.
    let opt = masks::options(st.isolation, switch_or(p, "outline", false, "shaper.select")?);
    let outline = if source { None } else { outline_at(&st.doc, &st.selection, point, tolerance, scope, opt)? };
    let picked = match outline {
        Some(hit) => Some(hit),
        None => group_at(&st.doc, point, source, isolated.filter(|_| source), scope, opt)?,
    };
    let Some((group, picked)) = picked else {
        return Ok(json!({"id": null}));
    };
    let node = st.doc.node(group).ok_or(EngineError::NoNode(group))?;
    let source = source || outline.is_some();
    let target = if source {
        picked
    } else if st.selection.contains(group) {
        node.children()
            .into_iter()
            .flatten()
            .skip(1)
            .find(|n| {
                n.name.as_deref().is_some_and(|n| n.starts_with(FILL_PREFIX)) && n.path_data().is_some_and(|p| p.to_bezpath().winding(point) != 0)
            })
            .map_or(group, |n| n.id)
    } else {
        group
    };
    // While an opacity mask or a pattern is edited, the source pick leaves its editing layer isolated.
    let isolation = source.then(|| source_group(node).map(|n| n.id)).flatten().filter(|_| editing_layer(&st.doc).is_none());
    s.select(|_, sel| sel.set([target]))?;
    if let Some(id) = isolation {
        s.doc_mut()?.choose_isolation(Some(id));
    }
    Ok(json!({"id": target.0}))
}

pub(super) use vectorcraft_flatten::intertwine::editing_layer;
/// Leave ordinary isolation, Construction mode included. While an opacity mask, pattern or symbol
/// is edited, its editing layer stays isolated.
fn end_isolation(s: &mut Session) -> Result<()> {
    s.doc_mut()?.end_edit_isolation();
    Ok(())
}
fn target(s: &Session, p: &Value, cmd: &str) -> Result<NodeId> {
    let id = object_param(p, "id", cmd)?
        .or_else(|| s.active().and_then(|d| d.selection.objects.first().copied()))
        .ok_or_else(|| bad(cmd, "select a Shaper group"))?;
    s.doc()?.doc.node(id).filter(|n| n.extras().shaper.is_some()).ok_or_else(|| bad(cmd, "select a Shaper group"))?;
    super::edit::check_named_editable(s, p, &[id], cmd)?;
    Ok(id)
}
fn release(s: &mut Session, p: &Value) -> Result<Value> {
    let id = target(s, p, "shaper.release")?;
    let ids = s.edit_keeping_template_sources("Release Shaper Group", &[id], |d, sel| {
        let group = d.node(id).ok_or(EngineError::NoNode(id))?;
        let mut original: Vec<Node> = sources(group).into_iter().map(Arc::unwrap_or_clone).collect();
        group.give_text_wrap(&mut original);
        let (parent, index, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
        // One shape takes the group's place in a clip.
        if let [only] = &mut original[..] {
            super::object::mark_replacement(d, &[id], only);
        }
        d.remove(id)?;
        let mut ids = vec![];
        for (i, n) in original.into_iter().enumerate() {
            ids.push(d.insert(parent, index + i, n)?);
        }
        sel.set(ids.iter().copied());
        Ok(ids)
    })?;
    end_isolation(s)?;
    Ok(json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}))
}
fn expand(s: &mut Session, p: &Value) -> Result<Value> {
    let id = target(s, p, "shaper.expand")?;
    // test-lint: allow kept-box the box of a Shaper Group does not hold the original shapes, which are removed
    s.edit_keeping_template_sources("Expand Shaper Group", &[id], |d, sel| {
        let n = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
        n.extras_mut().shaper = None;
        n.name = None;
        if let Some(children) = n.children_mut()
            && children.first().is_some_and(|c| c.name.as_deref() == Some(SOURCES))
        {
            children.remove(0);
        }
        sel.set([id]);
        Ok(())
    })?;
    end_isolation(s)?;
    Ok(json!({"id": id.0}))
}

/// The editable Shaper Group whose original shapes include `source`.
fn holder(d: &Document, source: NodeId) -> Option<NodeId> {
    let sources = d.parent_of(source)?;
    let group = d.parent_of(sources)?;
    (d.node(group).and_then(source_group).is_some_and(|g| g.id == sources) && d.is_editable(source)).then_some(group)
}

/// Take each of `shapes` (group, original shape) out of its Shaper Group and put it just above that
/// group; the shapes taken out are selected, alone when `only`, else along with what was
/// selected. A shape has the text wrap options of its group when the group has some for it
/// ([`Node::text_wrap_to_give`], [`Node::gives_text_wrap_to`]). [`refresh`] then computes each group's result again, or removes a
/// group that holds no shape any more. Construction mode ends when one of those groups was in it.
fn take_out(s: &mut Session, shapes: &[(NodeId, NodeId)], only: bool) -> Result<()> {
    let sources: Vec<NodeId> = {
        let d = &s.doc()?.doc;
        shapes.iter().filter_map(|(group, _)| d.node(*group).and_then(source_group).map(|n| n.id)).collect()
    };
    s.edit("Remove from Shaper Group", |d, sel| {
        // The topmost shape goes first, so each one put just above its group goes below the ones
        // that were above it.
        let mut order = shapes.to_vec();
        order.sort_by_key(|(_, source)| std::cmp::Reverse(d.position(*source).map_or(0, |p| p.1)));
        let taken: Vec<NodeId> = order.iter().map(|(_, source)| *source).collect();
        let before = d.clone();
        d.keep_template_sources(&taken, |d| -> Result<()> {
            for (group, source) in order {
                let takes = |g: &&Node| d.node(source).is_some_and(|n| g.gives_text_wrap_to(n));
                let wrap = d.node(group).filter(takes).and_then(|g| g.text_wrap_to_give(d.node(source)));
                let node = Node::with_text_wrap(&d.remove(source)?, wrap);
                let (parent, index, _) = d.position(group).ok_or(EngineError::NoNode(group))?;
                d.insert(parent, index + 1, Arc::unwrap_or_clone(node))?;
            }
            super::intertwine::fit_freed_wraps(&before, d, taken.iter().copied())
        })?;
        if only {
            sel.set(shapes.iter().map(|(_, source)| *source));
        }
        for &(_, source) in shapes {
            if !sel.contains(source) {
                sel.direction_handles = false;
                sel.objects.push(source);
            }
        }
        Ok(())
    })?;
    let st = s.doc_mut()?;
    if st.isolation.is_some_and(|i| sources.contains(&i)) {
        st.isolation = None;
    }
    Ok(())
}

fn release_source(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "shaper.releaseSource";
    let source = id_param(p, "source").ok_or_else(|| bad(C, "source must be the id of a Shaper Group's original shape"))?;
    let held = holder(&s.doc()?.doc, source);
    let group = match p.get("group") {
        None | Some(Value::Null) => held,
        Some(_) => Some(id_param(p, "group").ok_or_else(|| bad(C, "group must be the id of a Shaper Group"))?),
    };
    let group = group.filter(|g| held == Some(*g)).ok_or_else(|| bad(C, "the shape is not an editable original shape of that Shaper Group"))?;
    let ((), wrap_dropped) = with_dropped(|| take_out(s, &[(group, source)], true))?;
    let mut reply = json!({"id": source.0});
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// What `object.transform`'s `releaseOutside` checks once the move is made: each of `ids` that is
/// an original shape of an editable Shaper Group, with that group and the bounds the group's
/// original shapes have before the move.
pub(crate) fn moving_sources(s: &Session, ids: &[NodeId]) -> Result<Vec<(NodeId, NodeId, Rect)>> {
    let d = &s.doc()?.doc;
    Ok(ids
        .iter()
        .filter_map(|&id| {
            let group = holder(d, id)?;
            Some((group, id, d.node(group).and_then(source_group).and_then(Node::geometric_bounds)?))
        })
        .collect())
}

/// Do bounds `b` lie wholly outside `bounds`? Bounds that touch an edge, and flat bounds (a
/// horizontal or vertical line's) on the same line as flat `bounds`, are not outside.
pub(crate) fn wholly_outside(b: Rect, bounds: Rect) -> bool {
    b.x0 > bounds.x1 || b.x1 < bounds.x0 || b.y0 > bounds.y1 || b.y1 < bounds.y0
}

/// What [`release_outside`] did.
pub(crate) enum Released {
    /// No shape lies outside.
    None,
    /// The shapes outside were taken out of their groups. `wrap_dropped`: objects lost text wrap options.
    Taken { wrap_dropped: bool },
    /// The shapes outside stayed in their groups, for this reason.
    Refused(EngineError),
}

/// Take out of their Shaper Groups the `moved` shapes ([`moving_sources`]) that now lie wholly
/// outside the bounds their group's original shapes had before the move. Inside a drag the step
/// is named for that.
pub(crate) fn release_outside(s: &mut Session, moved: &[(NodeId, NodeId, Rect)]) -> Result<Released> {
    let outside: Vec<(NodeId, NodeId)> = {
        let d = &s.doc()?.doc;
        moved
            .iter()
            .filter(|(_, id, before)| d.node(*id).and_then(Node::geometric_bounds).is_some_and(|b| wholly_outside(b, *before)))
            .map(|(group, id, _)| (*group, *id))
            .collect()
    };
    if outside.is_empty() {
        return Ok(Released::None);
    }
    // Shapes the group can't be computed from without the ones taken out keep it as it is, and so
    // does a group that is the last source of a Template Repeater: the edit is rolled back, and the
    // move stays a plain move, with no text wrap options lost.
    let wrap_dropped = match with_dropped(|| take_out(s, &outside, false)) {
        Ok(((), dropped)) => dropped,
        Err(e) => return Ok(Released::Refused(e)),
    };
    if let Some(it) = &mut s.doc_mut()?.interaction {
        it.label = "Remove from Shaper Group".into();
    }
    Ok(Released::Taken { wrap_dropped })
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::SubPath;

    #[test]
    fn source_limits_check_only_the_drawn_coordinates() {
        let mut open = SubPath::polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(Point::from), false);
        open.anchors[0].h_in = Point::new(-2e9, 0.0);
        open.anchors[2].h_out = Point::new(2e9, 0.0);
        assert!(source_fits(&PathData::single(open.clone()), &mut 0));
        open.closed = true;
        assert!(!source_fits(&PathData::single(open), &mut 0));
    }
}
