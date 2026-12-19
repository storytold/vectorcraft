//! `joinEnds` of Trim at Crossings: weld the new ends a trim leaves to other open ends lying on
//! them. The open ends are gathered once per trim into a grid of cells [`CELL`] wide, so
//! finding the ends at a place reads nine cells, not the document; the grid is brought up to date
//! for the paths each join changes. The work is bounded: at most [`MAX_PLACES`] places,
//! [`MAX_JOINS`] joins, [`MAX_PAIRS`] pairs of ends compared and [`MAX_REINDEXED`] ends put back
//! into the grid. Each join is whole before the next starts, so a trim that reaches a limit stops
//! joining with the drawing as consistent as after any join, the rest of its ends left open.

use std::collections::{HashMap, HashSet};

use craft_geom::Point;
use craft_geom::path::{Anchor, AnchorKind};
use serde_json::Value;
use vectorcraft_doc::{Document, NodeId, NodeKind};

use super::super::super::super::bad;
use super::super::super::super::path::{join_subpaths_in_node, join_two, path_mut};
use crate::Result;

/// How near two ends lie to count as one place for joining (pt): the same nearness at which a
/// path ending on another marks a place on it.
pub(super) const JOIN_REACH: f64 = 1e-3;
/// Most places one trim joins ends at.
pub(super) const MAX_PLACES: usize = 4_000;
/// Most joins one trim makes.
pub(super) const MAX_JOINS: usize = 1_000;
/// Most pairs of ends one trim compares.
pub(super) const MAX_PAIRS: usize = 100_000;
/// Most ends one trim puts back into the grid after joins.
pub(super) const MAX_REINDEXED: usize = 1_000_000;
/// Most ends one trim's lookups look at.
pub(super) const MAX_SCANNED: usize = 1_000_000;

/// How much work one trim's joining may do: [`Limits::TRIM`], or less in tests.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    pub joins: usize,
    pub pairs: usize,
    pub reindexed: usize,
    pub scanned: usize,
}

impl Limits {
    pub const TRIM: Limits = Limits { joins: MAX_JOINS, pairs: MAX_PAIRS, reindexed: MAX_REINDEXED, scanned: MAX_SCANNED };
}

/// When the new ends a trim leaves are welded to other open ends that lie on them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct JoinRule {
    /// Only ends of paths on the same top-level layer.
    pub same_layer: bool,
    /// Only ends of paths that look the same (appearance, opacity and blending mode).
    pub same_style: bool,
}

/// `joinEnds`: absent or false is no joining; true joins with the default conditions (same layer,
/// any style); an object sets `sameLayer` and `sameStyle`.
pub(super) fn join_rule(p: &Value) -> Result<Option<JoinRule>> {
    const C: &str = "addon.pathtools.trim";
    match p.get("joinEnds") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(None),
        Some(Value::Bool(true)) => Ok(Some(JoinRule { same_layer: true, same_style: false })),
        Some(Value::Object(o)) => {
            let flag = |key: &str, default: bool| match o.get(key) {
                None | Some(Value::Null) => Ok(default),
                Some(Value::Bool(b)) => Ok(*b),
                Some(_) => Err(bad(C, format!("`joinEnds.{key}` must be true or false"))),
            };
            Ok(Some(JoinRule { same_layer: flag("sameLayer", true)?, same_style: flag("sameStyle", false)? }))
        }
        Some(_) => Err(bad(C, "`joinEnds` must be true, false or {sameLayer?, sameStyle?}")),
    }
}

/// An open end of a path: the path, the subpath and whether it is the subpath's first anchor.
pub(super) type End = (NodeId, usize, bool);
type Cell = (i64, i64);

/// How wide a cell of the grid is (pt): twice [`JOIN_REACH`], so two ends within reach of each other,
/// however their distance rounds, are in the same cell or neighboring ones.
const CELL: f64 = 2.0 * JOIN_REACH;

fn cell(p: Point) -> Cell {
    ((p.x / CELL).floor() as i64, (p.y / CELL).floor() as i64)
}

/// A point as a key: the same key only for the very same point.
fn key(p: Point) -> (u64, u64) {
    (p.x.to_bits(), p.y.to_bits())
}

/// The places a trim's removed stretches ended, each once (only the very same point counts as
/// one: a lookup at one point does not reach every end near another), at most [`MAX_PLACES`] of
/// them; true when there were more.
pub(super) fn places(ends: impl IntoIterator<Item = Point>) -> (Vec<Point>, bool) {
    let mut seen = HashSet::new();
    let mut out = vec![];
    for p in ends {
        if seen.insert(key(p)) {
            if out.len() == MAX_PLACES {
                return (out, true);
            }
            out.push(p);
        }
    }
    (out, false)
}

/// The open ends of the editable paths (not guides or clipping paths) in scope, by grid cell, and
/// each such path's place in paint order.
struct Ends {
    cells: HashMap<Cell, HashMap<End, Point>>,
    /// Each path's ends and their cells: removing a path visits only its own ends.
    by_path: HashMap<NodeId, Vec<(Cell, End)>>,
    order: HashMap<NodeId, usize>,
    /// Ends put back after joins.
    reindexed: usize,
    /// Ends looked at by lookups.
    scanned: usize,
    /// The cells lookups read (those around the cut places): only ends in them are indexed.
    near: HashSet<Cell>,
    /// Each indexed path's layer object (the object below its innermost layer, which a locked artboard
    /// is measured against), taken before any join.
    top: HashMap<NodeId, NodeId>,
}

impl Ends {
    /// One walk of `d`: in isolation mode (`scope`) only paths inside the isolated object. The
    /// clipping path of a clip group or a clipped layer is left out whole, the members of a
    /// compound clipping path included, as the trim leaves them out.
    /// Its ends near the cut places count as looked at: `None` once they pass `budget`, before indexing
    /// any further. Editability is asked only of paths with an end near a cut place.
    fn new(d: &Document, scope: Option<NodeId>, near: HashSet<Cell>, budget: usize) -> Option<Ends> {
        let editable = d.editable();
        let mut masks = HashSet::new();
        d.walk(|n| {
            if n.clips()
                && let Some(first) = n.children().and_then(|c| c.first())
            {
                first.walk(&mut |m| {
                    masks.insert(m.id);
                });
            }
        });
        // The ends near a cut place count as looked at as they are found: past `budget` the walk
        // stages nothing more and the index is not built.
        let mut ids = vec![];
        let mut found = 0usize;
        d.walk(|n| {
            if found > budget {
                return;
            }
            let NodeKind::Path { path, guide: false, clipping: false, .. } = &n.kind else { return };
            if masks.contains(&n.id) || scope.is_some_and(|s| n.id != s && !d.ancestry(n.id).is_some_and(|a| a.contains(&s))) {
                return;
            }
            // Paint order among the paths in scope, for those with an end near a cut place.
            let mut near_ends = 0usize;
            for sp in path.subpaths.iter().filter(|sp| !sp.closed && sp.anchors.len() >= 2) {
                for a in [sp.anchors.first(), sp.anchors.last()].into_iter().flatten() {
                    if near.contains(&cell(a.p)) {
                        near_ends += 1;
                        if found + near_ends > budget {
                            found = budget + 1;
                            return;
                        }
                    }
                }
            }
            if near_ends > 0 {
                found += near_ends;
                ids.push((ids.len(), n.id));
            }
        });
        if found > budget {
            return None;
        }
        // Every end found counts, a locked path's too: lookups share what is left of the limit.
        let mut ends =
            Ends { cells: HashMap::new(), by_path: HashMap::new(), order: HashMap::new(), reindexed: 0, scanned: found, near, top: HashMap::new() };
        for (i, id) in ids {
            if !editable(id) {
                continue;
            }
            ends.order.insert(id, i);
            ends.top.insert(id, d.layer_object(id).map_or(id, |n| n.id));
            ends.add(d, id);
        }
        Some(ends)
    }

    /// Puts the ends of path `id` (one in scope) near a cut place into the grid; returns how many.
    fn add(&mut self, d: &Document, id: NodeId) -> usize {
        let Some(path) = d.node(id).and_then(|n| n.path_data()) else { return 0 };
        let mut n = 0;
        for (si, sp) in path.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed && sp.anchors.len() >= 2) {
            for (first, a) in [(true, sp.anchors.first()), (false, sp.anchors.last())] {
                let Some(a) = a else { continue };
                let (c, e) = (cell(a.p), (id, si, first));
                // Far from every cut place no lookup reads it.
                if !self.near.contains(&c) {
                    continue;
                }
                self.cells.entry(c).or_default().insert(e, a.p);
                self.by_path.entry(id).or_default().push((c, e));
                n += 1;
            }
        }
        n
    }

    fn remove(&mut self, id: NodeId) {
        for (c, e) in self.by_path.remove(&id).unwrap_or_default() {
            if let Some(v) = self.cells.get_mut(&c) {
                v.remove(&e);
                if v.is_empty() {
                    self.cells.remove(&c);
                }
            }
        }
    }

    /// The ends within [`JOIN_REACH`] of `p`, with where they are, in paint order. Each end is in
    /// one cell, so the nine cells give each once. The ends looked at count in `scanned`; `None` once
    /// that passes `budget`, without looking further.
    fn at(&mut self, p: Point, budget: usize) -> Option<Vec<(End, Point)>> {
        let (cx, cy) = cell(p);
        let mut out: Vec<(End, Point)> = vec![];
        for x in cx - 1..=cx + 1 {
            for y in cy - 1..=cy + 1 {
                let Some(here) = self.cells.get(&(x, y)) else { continue };
                if self.scanned.saturating_add(here.len()) > budget {
                    return None;
                }
                self.scanned += here.len();
                out.extend(here.iter().filter(|(_, q)| q.distance(p) <= JOIN_REACH).map(|(e, q)| (*e, *q)));
            }
        }
        out.sort_by_key(|(e, _)| (self.order.get(&e.0).copied().unwrap_or(usize::MAX), e.1, !e.2));
        Some(out)
    }
}

/// Whether paths `a` and `b` may be joined under `rule`.
fn may_join(d: &Document, a: NodeId, b: NodeId, rule: JoinRule) -> bool {
    if a == b {
        return true;
    }
    if rule.same_layer && d.layer_of(a) != d.layer_of(b) {
        return false;
    }
    if rule.same_style {
        let (Some(x), Some(y)) = (look_of(d, a), look_of(d, b)) else { return false };
        if *x.appearance != *y.appearance || x.opacity != y.opacity || x.blend != y.blend {
            return false;
        }
    }
    true
}

/// The node whose appearance, opacity and blending draw path `id`: its compound path when it is a
/// member of one (the compound path's own look is the one drawn), else the path itself.
fn look_of(d: &Document, id: NodeId) -> Option<&vectorcraft_doc::Node> {
    let parent = d.parent_of(id).and_then(|p| d.node(p)).filter(|n| matches!(n.kind, NodeKind::Compound { .. }));
    parent.or_else(|| d.node(id))
}

/// Move end `e` of a path onto `to`, with its handles.
fn snap_end(d: &mut Document, (id, si, first): End, to: Point) -> Result<()> {
    let path = path_mut(d, id)?;
    if let Some(sp) = path.subpaths.get_mut(si) {
        let a = if first { sp.anchors.first_mut() } else { sp.anchors.last_mut() };
        if let Some(a) = a {
            let dv = to - a.p;
            a.p = to;
            a.h_in += dv;
            a.h_out += dv;
        }
    }
    Ok(())
}

/// The anchor where a join met keeps both handles: it stays smooth only while they still line up,
/// so its kind agrees with them.
fn settle_kind(d: &mut Document, id: NodeId, (si, ai): (usize, usize)) -> Result<()> {
    let path = path_mut(d, id)?;
    if let Some(a) = path.subpaths.get_mut(si).and_then(|sp| sp.anchors.get_mut(ai))
        && a.kind == AnchorKind::Smooth
        && a.has_in()
        && a.has_out()
    {
        a.kind = Anchor::with_handles(a.p, a.h_in, a.h_out).kind;
    }
    Ok(())
}

/// `new` after end `keep` was joined by end `other` (`keep`'s subpath taking the result, its far end
/// first and `other`'s far end last): the joined subpath's ends are new when the far ends were, and
/// the subpaths after one a join removed move down one.
fn after_join(new: &mut HashSet<End>, keep: End, other: End) {
    let (far_keep, far_other) = (new.contains(&(keep.0, keep.1, !keep.2)), new.contains(&(other.0, other.1, !other.2)));
    new.retain(|e| !((e.0 == keep.0 && e.1 == keep.1) || (e.0 == other.0 && e.1 == other.1)));
    if keep.0 == other.0 && keep.1 == other.1 {
        // The subpath closed: it has no ends.
        return;
    }
    // Joined within one path, the result takes the lower index once the other subpath is gone.
    let at = if keep.0 == other.0 && keep.1 > other.1 { keep.1 - 1 } else { keep.1 };
    *new = new.drain().map(|(id, si, first)| if id == other.0 && si > other.1 { (id, si - 1, first) } else { (id, si, first) }).collect();
    // The joined subpath runs as `keep`'s did: its far end stays on the side it was.
    if far_keep {
        new.insert((keep.0, at, !keep.2));
    }
    if far_other {
        new.insert((keep.0, at, keep.2));
    }
}

/// Whether the end index around the places `at` can be built within `budget` ends looked at.
#[cfg(test)]
pub(super) fn index_fits(d: &Document, at: &[Point], budget: usize) -> bool {
    let near: HashSet<Cell> = at
        .iter()
        .flat_map(|p| {
            let (cx, cy) = cell(*p);
            (cx - 1..=cx + 1).flat_map(move |x| (cy - 1..=cy + 1).map(move |y| (x, y)))
        })
        .collect();
    Ends::new(d, None, near, budget).is_some()
}

/// What [`weld`] did.
#[derive(Debug, Default)]
pub(super) struct Welded {
    /// The paths left that took part in a join.
    pub kept: Vec<NodeId>,
    /// Each join in turn, by the ends it joined: (`keep`, `other`). `keep`'s subpath takes the result
    /// (one lower when `other` was a lower subpath of the same path); `other`'s subpath goes, the
    /// subpaths after it on its path moving down one; the two ends of one subpath close it.
    pub merged: Vec<(End, End)>,
    /// How many joins.
    pub count: usize,
    /// A limit stopped the joining; the ends not reached stay open.
    pub limited: bool,
    /// Every path a join changed that is still there: its anchors are numbered anew.
    pub changed: Vec<NodeId>,
    /// How many ends the lookups looked at.
    pub scanned: usize,
}

/// Weld the new ends a trim left at the places `at` to other open ends lying on them, as Join does,
/// with the anchor where they meet keeping both handles (smooth only while they line up). `fresh`
/// holds the paths the trim left; the ends of their open subpaths are new, and stay new when a join
/// carries them onto another path. A new end joins an end that was there before when there is one
/// (that path keeps its look, layer and place), and otherwise another new end, the lower path in
/// paint order keeping its look. The two ends of one subpath close it.
#[allow(clippy::too_many_arguments)]
pub(super) fn weld(
    d: &mut Document,
    scope: Option<NodeId>,
    at: &[Point],
    new: HashSet<End>,
    divided: HashSet<End>,
    rule: JoinRule,
    limits: Limits,
) -> Result<Welded> {
    let mut out = Welded::default();
    // Lookups read the cells around each place: only ends there are indexed.
    let near: HashSet<Cell> = at
        .iter()
        .flat_map(|p| {
            let (cx, cy) = cell(*p);
            (cx - 1..=cx + 1).flat_map(move |x| (cy - 1..=cy + 1).map(move |y| (x, y)))
        })
        .collect();
    let Some(mut ends) = Ends::new(d, scope, near, limits.scanned) else {
        out.limited = true;
        return Ok(out);
    };
    let mut new = new;
    let mut divided = divided;
    // Only a locked artboard makes a path's editability depend on where it is, and only a join moves
    // art: the live check below is for objects a join of this trim changed, when there is one.
    let locks = !d.locked_artboards().is_empty();
    let mut touched: HashSet<NodeId> = HashSet::new();
    // Each touched object's editability as measured since its last join: measured again only after
    // a join changes it, so at most twice per join.
    let mut live: HashMap<NodeId, bool> = HashMap::new();
    let mut pairs = 0usize;
    // First every new end that can join an end that was there before, at every place; then new ends
    // to each other. So a pair of new ends never takes an end that an old one could have joined.
    'passes: for to_old in [true, false] {
        for &p in at {
            // Each join takes two ends away from this place, so the loop ends.
            loop {
                // With every new end joined there is nothing left to look for.
                if new.is_empty() {
                    break 'passes;
                }
                let Some(here) = ends.at(p, limits.scanned) else {
                    out.limited = true;
                    break 'passes;
                };
                // Ends where the trim only divided a path take part in no join.
                let here: Vec<(End, Point)> = here.into_iter().filter(|(e, _)| !divided.contains(e)).collect();
                let is_new = |e: &End| new.contains(e);
                let mut pair = None;
                'find: for (a, pa) in here.iter().filter(|(e, _)| is_new(e)) {
                    // Ends that were already there first, then new ones; each in paint order. Both near the
                    // place is not enough: the two ends must lie within reach of each other.
                    // Every pair looked at counts against the limit, those too far apart included.
                    let mut others: Vec<&End> = vec![];
                    for (b, pb) in here.iter().filter(|(b, _)| b != a) {
                        pairs += 1;
                        if pairs > limits.pairs {
                            out.limited = true;
                            break 'passes;
                        }
                        if pb.distance(*pa) <= JOIN_REACH && !(to_old && is_new(b)) {
                            others.push(b);
                        }
                    }
                    others.sort_by_key(|b| is_new(b));
                    for b in others {
                        if may_join(d, a.0, b.0, rule) {
                            pair = Some((*a, *b));
                            break 'find;
                        }
                    }
                }
                let Some((a, b)) = pair else { break };
                // A join can move a path onto a locked artboard: a path in an object a join changed must still
                // be editable now.
                let mut locked = None;
                for id in [a.0, b.0] {
                    let Some(&t) = ends.top.get(&id).filter(|t| locks && touched.contains(*t)) else { continue };
                    if !*live.entry(t).or_insert_with(|| d.is_editable(id)) {
                        locked = Some(id);
                        break;
                    }
                }
                if let Some(locked) = locked {
                    ends.remove(locked);
                    continue;
                }
                // `keep` is the path whose look and place the joined path keeps; `other` joins it.
                let (keep, other) = if !is_new(&b) { (b, a) } else { (a, b) };
                // Putting the joined path's ends back walks each subpath of both paths: two ends each, counted
                // before the join is made, far subpaths included.
                let walked = |id: NodeId| d.node(id).and_then(|n| n.path_data()).map_or(0, |p| 2 * p.subpaths.len());
                let back = walked(keep.0) + if other.0 == keep.0 { 0 } else { walked(other.0) };
                if out.count == limits.joins || ends.reindexed.saturating_add(back) > limits.reindexed {
                    out.limited = true;
                    break 'passes;
                }
                let at_keep = {
                    let sp = d.node(keep.0).and_then(|n| n.path_data()).and_then(|pd| pd.subpaths.get(keep.1));
                    sp.and_then(|sp| if keep.2 { sp.anchors.first() } else { sp.anchors.last() }).map(|a| a.p).unwrap_or(p)
                };
                snap_end(d, other, at_keep)?;
                let keep_len = d.node(keep.0).and_then(|n| n.path_data()).and_then(|pd| pd.subpaths.get(keep.1)).map_or(0, |sp| sp.anchors.len());
                // Join takes the first subpath's end last and the second's first.
                let r = (keep.2, !other.2);
                if keep.0 == other.0 {
                    join_subpaths_in_node(d, keep.0, (keep.1, other.1), r, None)?;
                } else {
                    join_two(d, keep.0, other.0, (keep.1, other.1), r, None)?;
                    // A path that gave one of several subpaths is still there, and took part.
                    if d.node(other.0).is_none() {
                        out.kept.retain(|k| *k != other.0);
                    } else if !out.kept.contains(&other.0) {
                        out.kept.push(other.0);
                    }
                }
                out.merged.push((keep, other));
                // Where the ends met: the first anchor of a subpath that closed, else the last anchor
                // `keep`'s subpath had, in the subpath that took the result.
                let junction = match (keep.0 == other.0, keep.1.cmp(&other.1)) {
                    (true, std::cmp::Ordering::Equal) => (keep.1, 0),
                    (true, std::cmp::Ordering::Greater) => (keep.1 - 1, keep_len.saturating_sub(1)),
                    _ => (keep.1, keep_len.saturating_sub(1)),
                };
                // Join turned `keep`'s subpath round to meet at its first anchor: turned back, it runs as
                // before, so its untouched end (and an arrowhead there) stays where it was.
                let junction = if keep.2 && (keep.0, keep.1) != (other.0, other.1) {
                    let sp = path_mut(d, keep.0)?.subpaths.get_mut(junction.0);
                    sp.map_or(junction, |sp| {
                        sp.reverse();
                        (junction.0, sp.anchors.len().saturating_sub(keep_len))
                    })
                } else {
                    junction
                };
                settle_kind(d, keep.0, junction)?;
                ends.remove(keep.0);
                ends.remove(other.0);
                for id in [keep.0, other.0] {
                    if let Some(&t) = ends.top.get(&id) {
                        touched.insert(t);
                        live.remove(&t);
                    }
                }
                ends.reindexed += back;
                ends.add(d, keep.0);
                // A path joined by one of its several subpaths keeps the others.
                if other.0 != keep.0 && d.node(other.0).is_some() {
                    ends.add(d, other.0);
                }
                for id in [keep.0, other.0] {
                    if !out.changed.contains(&id) {
                        out.changed.push(id);
                    }
                }
                after_join(&mut new, keep, other);
                after_join(&mut divided, keep, other);
                out.count += 1;
                if !out.kept.contains(&keep.0) {
                    out.kept.push(keep.0);
                }
            }
        }
    }
    out.kept.retain(|k| d.node(*k).is_some());
    out.changed.retain(|k| d.node(*k).is_some());
    out.scanned = ends.scanned;
    Ok(out)
}
