//! `joinEnds` of Trim at Crossings: weld the new ends a trim leaves to other open ends lying on
//! them. The open ends are gathered once per trim into a grid of cells [`JOIN_REACH`] wide, so
//! finding the ends at a place reads nine cells, not the document; the grid is brought up to date
//! for the paths each join changes. The work is bounded: at most [`MAX_PLACES`] places,
//! [`MAX_JOINS`] joins, [`MAX_PAIRS`] pairs of ends compared and [`MAX_REINDEXED`] ends put back
//! into the grid. Each join is whole before the next starts, so a trim that reaches a limit stops
//! joining with the drawing as consistent as after any join, the rest of its ends left open.

use std::collections::{HashMap, HashSet};

use craft_geom::Point;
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
type End = (NodeId, usize, bool);
type Cell = (i64, i64);

fn cell(p: Point) -> Cell {
    ((p.x / JOIN_REACH).floor() as i64, (p.y / JOIN_REACH).floor() as i64)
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
    cells: HashMap<Cell, Vec<(End, Point)>>,
    /// The cells each path has ends in.
    by_path: HashMap<NodeId, Vec<Cell>>,
    order: HashMap<NodeId, usize>,
    /// Ends put back after joins.
    reindexed: usize,
    /// Ends looked at by lookups.
    scanned: usize,
}

impl Ends {
    /// One walk of `d`: in isolation mode (`scope`) only paths inside the isolated object. The
    /// clipping path of a clip group or a clipped layer is left out whole, the members of a
    /// compound clipping path included, as the trim leaves them out.
    fn new(d: &Document, scope: Option<NodeId>) -> Ends {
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
        let mut ids = vec![];
        d.walk(|n| {
            let NodeKind::Path { guide: false, clipping: false, .. } = &n.kind else { return };
            if masks.contains(&n.id) {
                return;
            }
            if editable(n.id) && scope.is_none_or(|s| n.id == s || d.ancestry(n.id).is_some_and(|a| a.contains(&s))) {
                ids.push(n.id);
            }
        });
        let mut ends = Ends { cells: HashMap::new(), by_path: HashMap::new(), order: HashMap::new(), reindexed: 0, scanned: 0 };
        for (i, id) in ids.into_iter().enumerate() {
            ends.order.insert(id, i);
            ends.add(d, id);
        }
        ends
    }

    /// Puts the ends of path `id` (one in scope) into the grid; returns how many.
    fn add(&mut self, d: &Document, id: NodeId) -> usize {
        let Some(path) = d.node(id).and_then(|n| n.path_data()) else { return 0 };
        let mut n = 0;
        for (si, sp) in path.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed && sp.anchors.len() >= 2) {
            for (first, a) in [(true, sp.anchors.first()), (false, sp.anchors.last())] {
                let Some(a) = a else { continue };
                let c = cell(a.p);
                self.cells.entry(c).or_default().push(((id, si, first), a.p));
                self.by_path.entry(id).or_default().push(c);
                n += 1;
            }
        }
        n
    }

    fn remove(&mut self, id: NodeId) {
        for c in self.by_path.remove(&id).unwrap_or_default() {
            if let Some(v) = self.cells.get_mut(&c) {
                v.retain(|(e, _)| e.0 != id);
            }
        }
    }

    /// The ends within [`JOIN_REACH`] of `p`, in paint order. Each end is in one cell, so the nine
    /// cells give each once; the ends looked at count in `scanned`.
    fn at(&mut self, p: Point) -> Vec<End> {
        let (cx, cy) = cell(p);
        let mut out: Vec<End> = vec![];
        for x in cx - 1..=cx + 1 {
            for y in cy - 1..=cy + 1 {
                let here = self.cells.get(&(x, y)).map_or(&[][..], Vec::as_slice);
                self.scanned += here.len();
                out.extend(here.iter().filter(|(_, q)| q.distance(p) <= JOIN_REACH).map(|(e, _)| *e));
            }
        }
        out.sort_by_key(|e| (self.order.get(&e.0).copied().unwrap_or(usize::MAX), e.1, !e.2));
        out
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
        let (Some(x), Some(y)) = (d.node(a), d.node(b)) else { return false };
        if *x.appearance != *y.appearance || x.opacity != y.opacity || x.blend != y.blend {
            return false;
        }
    }
    true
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

/// The ends a cut made among the ends of the open subpaths of the paths `ids`: every end but one
/// at an end the trimmed paths had before (`old`), which a subpath the trim left whole keeps.
fn ends_of(d: &Document, ids: &[NodeId], old: &HashSet<(u64, u64)>) -> HashSet<End> {
    let mut out = HashSet::new();
    for &id in ids {
        let Some(path) = d.node(id).and_then(|n| n.path_data()) else { continue };
        for (si, sp) in path.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed) {
            for (first, a) in [(true, sp.anchors.first()), (false, sp.anchors.last())] {
                if a.is_some_and(|a| !old.contains(&key(a.p))) {
                    out.insert((id, si, first));
                }
            }
        }
    }
    out
}

/// The ends of the open subpaths of `paths` (the paths a trim cuts, before it cuts them), as
/// [`ends_of`] and [`cut_places`] take them.
pub(super) fn old_ends<'a>(paths: impl IntoIterator<Item = &'a craft_geom::PathData>) -> HashSet<(u64, u64)> {
    let mut out = HashSet::new();
    for pd in paths {
        for sp in pd.subpaths.iter().filter(|sp| !sp.closed) {
            out.extend([sp.anchors.first(), sp.anchors.last()].into_iter().flatten().map(|a| key(a.p)));
        }
    }
    out
}

/// The ends of the removed stretches `removed` that are cuts: not ends their paths had before
/// (`old`), where a stretch ran to an open end and no new end is left.
pub(super) fn cut_places<'a>(removed: impl IntoIterator<Item = &'a craft_geom::SubPath>, old: &HashSet<(u64, u64)>) -> Vec<Point> {
    removed.into_iter().flat_map(|sp| [sp.anchors.first(), sp.anchors.last()]).flatten().map(|a| a.p).filter(|p| !old.contains(&key(*p))).collect()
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
    if far_keep {
        new.insert((keep.0, at, true));
    }
    if far_other {
        new.insert((keep.0, at, false));
    }
}

/// What [`weld`] did.
#[derive(Debug, Default)]
pub(super) struct Welded {
    /// The paths left that took part in a join.
    pub kept: Vec<NodeId>,
    /// Each join of two paths: (the path kept, the path joined into it).
    pub merged: Vec<(NodeId, NodeId)>,
    /// How many joins.
    pub count: usize,
    /// A limit stopped the joining; the ends not reached stay open.
    pub limited: bool,
    /// Every path a join changed that is still there: its anchors are numbered anew.
    pub changed: Vec<NodeId>,
}

/// Weld the new ends a trim left at the places `at` to other open ends lying on them, as Join does,
/// with the anchor where they meet keeping both handles (a corner unless they line up). `fresh`
/// holds the paths the trim left; the ends of their open subpaths are new, and stay new when a join
/// carries them onto another path. A new end joins an end that was there before when there is one
/// (that path keeps its look, layer and place), and otherwise another new end, the lower path in
/// paint order keeping its look. The two ends of one subpath close it.
#[allow(clippy::too_many_arguments)]
pub(super) fn weld(
    d: &mut Document,
    scope: Option<NodeId>,
    at: &[Point],
    fresh: &[NodeId],
    old: &HashSet<(u64, u64)>,
    rule: JoinRule,
    limits: Limits,
) -> Result<Welded> {
    let mut out = Welded::default();
    let mut ends = Ends::new(d, scope);
    let mut new = ends_of(d, fresh, old);
    let mut pairs = 0usize;
    'places: for &p in at {
        // Each join takes two ends away from this place, so the loop ends.
        loop {
            let here = ends.at(p);
            if ends.scanned > limits.scanned {
                out.limited = true;
                break 'places;
            }
            let is_new = |e: &End| new.contains(e);
            let mut pair = None;
            'find: for a in here.iter().filter(|e| is_new(e)) {
                // Ends that were already there first, then new ones; each in paint order.
                let mut others: Vec<&End> = here.iter().filter(|b| *b != a).collect();
                others.sort_by_key(|b| is_new(b));
                for b in others {
                    pairs += 1;
                    if pairs > limits.pairs {
                        out.limited = true;
                        break 'places;
                    }
                    if may_join(d, a.0, b.0, rule) {
                        pair = Some((*a, *b));
                        break 'find;
                    }
                }
            }
            let Some((a, b)) = pair else { break };
            if out.count == limits.joins || ends.reindexed > limits.reindexed {
                out.limited = true;
                break 'places;
            }
            // `keep` is the path whose look and place the joined path keeps; `other` joins it.
            let (keep, other) = if !is_new(&b) { (b, a) } else { (a, b) };
            let at_keep = {
                let sp = d.node(keep.0).and_then(|n| n.path_data()).and_then(|pd| pd.subpaths.get(keep.1));
                sp.and_then(|sp| if keep.2 { sp.anchors.first() } else { sp.anchors.last() }).map(|a| a.p).unwrap_or(p)
            };
            snap_end(d, other, at_keep)?;
            // Join takes the first subpath's end last and the second's first.
            let r = (keep.2, !other.2);
            if keep.0 == other.0 {
                join_subpaths_in_node(d, keep.0, (keep.1, other.1), r, None)?;
            } else {
                join_two(d, keep.0, other.0, (keep.1, other.1), r, None)?;
                out.kept.retain(|k| *k != other.0);
                out.merged.push((keep.0, other.0));
            }
            ends.remove(keep.0);
            ends.remove(other.0);
            ends.reindexed += ends.add(d, keep.0);
            // A path joined by one of its several subpaths keeps the others.
            if other.0 != keep.0 && d.node(other.0).is_some() {
                ends.reindexed += ends.add(d, other.0);
            }
            for id in [keep.0, other.0] {
                if !out.changed.contains(&id) {
                    out.changed.push(id);
                }
            }
            after_join(&mut new, keep, other);
            out.count += 1;
            if !out.kept.contains(&keep.0) {
                out.kept.push(keep.0);
            }
        }
    }
    out.kept.retain(|k| d.node(*k).is_some());
    out.changed.retain(|k| d.node(*k).is_some());
    Ok(out)
}
