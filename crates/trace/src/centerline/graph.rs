//! The skeleton as a graph: nodes (line ends, junctions) and branches (pixel runs between them),
//! with spur pruning and junction merging.
//!
//! Pruning follows the usual significance test for medial-axis branches (Blum 1967; see also
//! Shaked & Bruckstein 1998, "Pruning medial axes", CVIU 69(2)): a terminal branch that reaches
//! less than a threshold beyond the maximal disc of the junction it hangs from adds almost
//! nothing to the shape the skeleton reconstructs, so it is a boundary artifact (a spur). For a
//! branch to be a spur, its run must be shorter than `r + max(spur_min, spur_k · min(2 r, stroke_width))`.
//! A short branch can still be kept if its tip radius is at least half the fork radius and at
//! least `spur_min`, and its run along the skeleton is at least as long as its tip radius. Its
//! tip disc must reach `max(spur_min, spur_k · r_tip)` past the junction's disc, using the
//! straight distance between disc centers. The branch must also hold its width near the tip,
//! and its tip radius may exceed the fork radius by at most 0.5 px.
//! Junctions can merge when their discs overlap or their outer arms form a split crossing. Two
//! degree-three junctions stay separate when they form parallel stems joined by a transverse
//! bridge, as in an H.

use std::collections::BTreeSet;

use craft_geom::Point;
use kurbo::Vec2;

use super::Grid;

const MAX_BRANCHES: usize = 200_000;
const MAX_NODES: usize = 200_000;

/// A limit that a skeleton went past.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Exceeded {
    Nodes,
    Branches,
}

/// The most nodes and branches a graph may have, and which of the two stopped its construction.
pub(super) struct Limits {
    nodes: usize,
    branches: usize,
    pub exceeded: Option<Exceeded>,
}

impl Limits {
    pub(super) fn new(nodes: usize, branches: usize) -> Self {
        Self { nodes: nodes.min(MAX_NODES), branches: branches.min(MAX_BRANCHES), exceeded: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Node {
    /// Position (pixel centre of its deepest pixel, or a merged junction's middle).
    pub pos: Point,
    /// Radius of the node's maximal disc (distance to the ink's edge), px.
    pub r: f64,
    /// A junction (thinning met three or more runs here) rather than a line end.
    pub junction: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Branch {
    /// Points from one node to the other (end points are the nodes' positions).
    pub pts: Vec<Point>,
    /// Distance transform at each point (px, centre to nearest paper centre).
    pub d: Vec<f64>,
    /// End nodes; both `None` for a ring.
    pub ends: [Option<usize>; 2],
    pub closed: bool,
}

impl Branch {
    pub(super) fn length(&self) -> f64 {
        self.pts.windows(2).map(|w| w[0].distance(w[1])).sum::<f64>()
            + if self.closed { self.pts.first().zip(self.pts.last()).map_or(0.0, |(a, b)| a.distance(*b)) } else { 0.0 }
    }

    /// Look for a drop in radius within four pixels along the run from the tip. Count only
    /// samples whose straight-line distance from the fork center plus their radius exceeds
    /// the fork radius.
    fn narrows_at_tip(&self, tip: usize, fork_pos: Point, fork_r: f64) -> bool {
        let samples = self.pts.iter().zip(&self.d);
        if self.ends.first() == Some(&Some(tip)) {
            Self::terminal_taper(samples, fork_pos, fork_r)
        } else {
            Self::terminal_taper(samples.rev(), fork_pos, fork_r)
        }
    }

    fn terminal_taper<'a>(mut samples: impl ExactSizeIterator<Item = (&'a Point, &'a f64)>, fork_pos: Point, fork_r: f64) -> bool {
        let Some((&tip, &tip_d)) = samples.next() else { return false };
        let mut previous = tip;
        let mut from_tip = 0.0;
        // Allow a pixel of sampling variation, or ten percent on wider arms.
        let variation = 1.0_f64.max(0.1 * tip_d);
        // Skip the fork sample itself, which may come from a junction pixel off this run.
        let interior = samples.len().saturating_sub(1);
        for (&point, &d) in samples.take(interior) {
            from_tip += previous.distance(point);
            if from_tip > 4.0 {
                break;
            }
            if fork_pos.distance(point) + (d - 0.5).max(0.5) > fork_r && d > tip_d + variation {
                return true;
            }
            previous = point;
        }
        false
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Graph {
    pub nodes: Vec<Node>,
    pub branches: Vec<Branch>,
}

/// Build one paper-bordered crop. Distances use this same crop and are squared.
/// Refuse an over-budget graph in full so the caller can retain the blob as a fill.
pub(super) fn build(g: &Grid, dist: &[f32]) -> Option<Graph> {
    build_with_limits(g, dist, MAX_NODES, MAX_BRANCHES)
}

fn build_with_limits(g: &Grid, dist: &[f32], max_nodes: usize, max_branches: usize) -> Option<Graph> {
    build_watched(g, dist, &mut Limits::new(max_nodes, max_branches), &mut || false)
}

/// [`build`] within `limits`, which tell afterwards whether one of them was exceeded.
pub(super) fn build_watched(g: &Grid, dist: &[f32], limits: &mut Limits, cancelled: &mut impl FnMut() -> bool) -> Option<Graph> {
    let n = super::crop_size(g.w, g.h)?;
    if g.on.len() != n
        || dist.len() != n
        || dist.iter().any(|d| !d.is_finite() || *d < 0.0)
        || g.on.iter().enumerate().any(|(i, &on)| on && !g.is_interior(i))
    {
        return None;
    }
    let degree: Vec<u8> = (0..n).map(|i| if g.on.get(i) == Some(&true) { g.degree(i) as u8 } else { 0 }).collect();
    let (node_of, mut graph) = build_nodes(g, dist, &degree, limits, cancelled)?;
    let mut visited = vec![false; n];
    add_node_branches(g, dist, &node_of, &mut graph, &mut visited, limits, cancelled)?;
    add_ring_branches(g, dist, &degree, &node_of, &mut graph, &mut visited, (limits, cancelled))?;
    Some(graph)
}

fn build_nodes(g: &Grid, dist: &[f32], degree: &[u8], limits: &mut Limits, cancelled: &mut impl FnMut() -> bool) -> Option<(Vec<usize>, Graph)> {
    let dval = |i: usize| f64::from(dist.get(i).copied().unwrap_or(0.0)).sqrt();
    let mut node_of = vec![usize::MAX; g.on.len()];
    let mut graph = Graph::default();
    // Ends on their own; touching junction pixels together, deepest pixel first on ties.
    for i in g.interior() {
        if i % g.w == 1 && cancelled() {
            return None;
        }
        let pixel_degree = *degree.get(i)?;
        if g.on.get(i) != Some(&true) || pixel_degree == 2 || *node_of.get(i)? != usize::MAX {
            continue;
        }
        // Isolated pixels cannot form a stroke; leave them to the existing fill path.
        if pixel_degree == 0 {
            continue;
        }
        if graph.nodes.len() >= limits.nodes {
            limits.exceeded = Some(Exceeded::Nodes);
            return None;
        }
        let id = graph.nodes.len();
        *node_of.get_mut(i)? = id;
        let mut members = vec![i];
        if pixel_degree > 2 {
            let mut cursor = 0;
            while let Some(&pixel) = members.get(cursor) {
                if cursor % 256 == 0 && cancelled() {
                    return None;
                }
                cursor += 1;
                for neighbour in g.neighbours(pixel) {
                    if *node_of.get(neighbour)? == usize::MAX && *degree.get(neighbour)? > 2 {
                        *node_of.get_mut(neighbour)? = id;
                        members.push(neighbour);
                    }
                }
            }
        }
        let best = members.into_iter().max_by(|&a, &b| dval(a).total_cmp(&dval(b)).then(b.cmp(&a)))?;
        graph.nodes.push(Node { pos: g.centre(best), r: (dval(best) - 0.5).max(0.5), junction: pixel_degree > 2 });
    }
    Some((node_of, graph))
}

fn add_node_branches(
    g: &Grid,
    dist: &[f32],
    node_of: &[usize],
    graph: &mut Graph,
    visited: &mut [bool],
    limits: &mut Limits,
    cancelled: &mut impl FnMut() -> bool,
) -> Option<()> {
    let dval = |i: usize| f64::from(dist.get(i).copied().unwrap_or(0.0)).sqrt();
    let mut seen_edge = BTreeSet::new();
    let n = visited.len();
    for pixel in g.interior() {
        if pixel % g.w == 1 && cancelled() {
            return None;
        }
        let node = *node_of.get(pixel)?;
        if node == usize::MAX {
            continue;
        }
        for neighbour in g.neighbours(pixel) {
            let next_node = *node_of.get(neighbour)?;
            if next_node == node {
                continue;
            }
            if next_node != usize::MAX {
                if seen_edge.insert((pixel.min(neighbour), pixel.max(neighbour))) {
                    graph.push_branch(
                        Branch {
                            pts: vec![graph.nodes.get(node)?.pos, graph.nodes.get(next_node)?.pos],
                            d: vec![dval(pixel), dval(neighbour)],
                            ends: [Some(node), Some(next_node)],
                            closed: false,
                        },
                        limits,
                    )?;
                }
                continue;
            }
            if *visited.get(neighbour)? {
                continue;
            }
            let mut pixels = vec![pixel];
            let (mut previous, mut current) = (pixel, neighbour);
            let mut guard = n;
            while *node_of.get(current)? == usize::MAX && guard > 0 {
                if guard.is_multiple_of(256) && cancelled() {
                    return None;
                }
                guard -= 1;
                *visited.get_mut(current)? = true;
                pixels.push(current);
                let Some(next) = g.neighbours(current).find(|&candidate| {
                    candidate != previous && (visited.get(candidate) == Some(&false) || node_of.get(candidate) != Some(&usize::MAX))
                }) else {
                    break;
                };
                (previous, current) = (current, next);
            }
            if guard == 0 {
                return None;
            }
            let end = (*node_of.get(current)? != usize::MAX).then_some(*node_of.get(current)?);
            if end.is_some() {
                pixels.push(current);
            }
            let mut points: Vec<Point> = pixels.iter().map(|&i| g.centre(i)).collect();
            let distances = pixels.into_iter().map(dval).collect();
            *points.first_mut()? = graph.nodes.get(node)?.pos;
            if let Some(end) = end {
                *points.last_mut()? = graph.nodes.get(end)?.pos;
            }
            graph.push_branch(Branch { pts: points, d: distances, ends: [Some(node), end], closed: false }, limits)?;
        }
    }
    Some(())
}

fn add_ring_branches(
    g: &Grid,
    dist: &[f32],
    degree: &[u8],
    node_of: &[usize],
    graph: &mut Graph,
    visited: &mut [bool],
    watched: (&mut Limits, &mut impl FnMut() -> bool),
) -> Option<()> {
    let (limits, cancelled) = watched;
    let dval = |i: usize| f64::from(dist.get(i).copied().unwrap_or(0.0)).sqrt();
    let n = visited.len();
    for start in g.interior() {
        if start % g.w == 1 && cancelled() {
            return None;
        }
        if g.on.get(start) != Some(&true) || degree.get(start) != Some(&2) || *visited.get(start)? || *node_of.get(start)? != usize::MAX {
            continue;
        }
        let mut pixels = vec![];
        let (mut previous, mut current) = (usize::MAX, start);
        let mut closed = false;
        let mut guard = n;
        while guard > 0 {
            if guard.is_multiple_of(256) && cancelled() {
                return None;
            }
            guard -= 1;
            *visited.get_mut(current)? = true;
            pixels.push(current);
            let Some(next) = g.neighbours(current).find(|&candidate| candidate != previous && visited.get(candidate) == Some(&false)) else {
                closed = g.neighbours(current).any(|neighbour| neighbour == start) && pixels.len() > 2;
                break;
            };
            (previous, current) = (current, next);
        }
        if guard == 0 {
            return None;
        }
        graph.push_branch(
            Branch { pts: pixels.iter().map(|&i| g.centre(i)).collect(), d: pixels.into_iter().map(dval).collect(), ends: [None, None], closed },
            limits,
        )?;
    }
    Some(())
}

impl Graph {
    fn push_branch(&mut self, branch: Branch, limits: &mut Limits) -> Option<()> {
        if self.branches.len() >= limits.branches {
            limits.exceeded = Some(Exceeded::Branches);
            return None;
        }
        self.branches.push(branch);
        Some(())
    }
    pub(super) fn degrees(&self) -> Option<Vec<usize>> {
        let mut deg = vec![0usize; self.nodes.len()];
        for b in &self.branches {
            for e in b.ends.iter().flatten() {
                *deg.get_mut(*e)? += 1;
            }
        }
        Some(deg)
    }

    /// Removes spurs, drops tiny self-loops, merges split junctions and joins runs
    /// through nodes left with two of them; repeated until nothing changes (at most 32 rounds).
    pub(super) fn simplify(&mut self, stroke_width: f64) -> Option<()> {
        self.simplify_watched(stroke_width, &mut || false)
    }

    pub(super) fn simplify_watched(&mut self, stroke_width: f64, cancelled: &mut impl FnMut() -> bool) -> Option<()> {
        if !stroke_width.is_finite() || stroke_width <= 0.0 || self.nodes.len() > MAX_NODES || self.branches.len() > MAX_BRANCHES {
            return None;
        }
        let (spur_min, spur_k) = (2.0, 0.5);
        for _ in 0..32 {
            if cancelled() {
                return None;
            }
            let mut changed = self.prune(spur_min, spur_k, stroke_width)?;
            changed |= self.merge_junctions()?;
            changed |= self.join_through(None)?;
            if !changed {
                break;
            }
        }
        // Nodes with a single branch end are line ends now.
        let deg = self.degrees()?;
        for (node, d) in self.nodes.iter_mut().zip(deg) {
            if d <= 1 {
                node.junction = false;
            }
        }
        Some(())
    }

    /// Prune the shortest runs at original line ends, joining the remaining runs after each removal.
    pub(super) fn drop_short_terminals(&mut self, minimum: f64, cancelled: &mut impl FnMut() -> bool) -> Option<()> {
        if minimum == 0.0 {
            return Some(());
        }
        let original_degrees = self.degrees()?;
        let has_tip = |branch: &Branch| !branch.closed && branch.ends.iter().flatten().any(|&node| original_degrees.get(node) == Some(&1));
        let mut lengths = Vec::with_capacity(self.branches.len());
        for branch in &self.branches {
            if cancelled() {
                return None;
            }
            // An infinite length protects a run the original filter would have kept, even after a join.
            lengths.push(if has_tip(branch) { branch.length() } else { f64::INFINITY });
        }
        loop {
            if cancelled() {
                return None;
            }
            let Some((index, _)) = lengths
                .iter()
                .enumerate()
                .filter(|&(i, &length)| length < minimum && self.branches.get(i).is_some_and(has_tip))
                .min_by(|(_, a), (_, b)| a.total_cmp(b))
            else {
                return Some(());
            };
            self.branches.remove(index);
            lengths.remove(index);
            self.join_through(Some(&mut lengths))?;
        }
    }

    fn prune(&mut self, spur_min: f64, spur_k: f64, stroke_width: f64) -> Option<bool> {
        let mut deg = self.degrees()?;
        let mut order: Vec<usize> = (0..self.branches.len()).collect();
        let lens: Vec<f64> = self.branches.iter().map(Branch::length).collect();
        order.sort_by(|&a, &b| {
            lens.get(a).copied().unwrap_or(f64::INFINITY).total_cmp(&lens.get(b).copied().unwrap_or(f64::INFINITY)).then(a.cmp(&b))
        });
        let mut keep = vec![true; self.branches.len()];
        for i in order {
            let b = self.branches.get(i)?;
            match b.ends {
                [Some(a), Some(c)] if a == c => {
                    // A loop on one node: a real hole unless it lies inside the node's disc.
                    let r = self.nodes.get(a).map_or(0.0, |n| n.r);
                    if *lens.get(i)? < 2.0 * r + 2.0 {
                        *keep.get_mut(i)? = false;
                        let degree = deg.get_mut(a)?;
                        *degree = degree.saturating_sub(2);
                    }
                }
                [Some(a), Some(c)] => {
                    let (tip, fork) = if *deg.get(a)? == 1 { (a, c) } else { (c, a) };
                    if *deg.get(tip)? != 1 || *deg.get(fork)? < 3 {
                        continue;
                    }
                    let (fork_node, tip_node) = (self.nodes.get(fork)?, self.nodes.get(tip)?);
                    let (r, tip_r) = (fork_node.r, tip_node.r);
                    let tau = spur_min.max(spur_k * (2.0 * r).min(stroke_width));
                    // Only short runs can be spurs. A short arm with a wide enough tip can stay
                    // if its run is at least as long as its tip radius, its disc extends far enough
                    // past the fork, it holds its width near the tip, and its tip radius exceeds
                    // the fork radius by at most half a pixel.
                    let length = *lens.get(i)?;
                    let short = length < r + tau;
                    let spur = if tip_r < 0.5 * r || tip_r < spur_min || length < tip_r {
                        short
                    } else {
                        let overhang = fork_node.pos.distance(tip_node.pos) + tip_r - r;
                        short && (overhang < spur_min.max(spur_k * tip_r) || tip_r > r + 0.5 || b.narrows_at_tip(tip, fork_node.pos, r))
                    };
                    if spur {
                        *keep.get_mut(i)? = false;
                        *deg.get_mut(tip)? = deg.get(tip)?.saturating_sub(1);
                        *deg.get_mut(fork)? = deg.get(fork)?.saturating_sub(1);
                    }
                }
                _ => {}
            }
        }
        let before = self.branches.len();
        let mut k = keep.into_iter();
        self.branches.retain(|_| k.next().unwrap_or(true));
        Some(self.branches.len() != before)
    }

    /// Unit direction from the first point to the first sample at least `reach` px along the run,
    /// or to its last point if the run is shorter.
    fn leaving(mut pts: impl Iterator<Item = Point>, reach: f64) -> Option<Vec2> {
        let first = pts.next()?;
        let mut acc = 0.0;
        let mut far = first;
        for point in pts {
            acc += far.distance(point);
            far = point;
            if acc >= reach {
                break;
            }
        }
        let v = far - first;
        let len = v.hypot();
        (len > 1e-12 && len.is_finite()).then(|| v / len)
    }

    /// For each node, the (branch, end) pairs that end there.
    fn ends_index(&self) -> Option<Vec<Vec<(usize, usize)>>> {
        let mut idx = vec![vec![]; self.nodes.len()];
        for (i, b) in self.branches.iter().enumerate() {
            for k in 0..2 {
                if let Some(n) = b.ends.get(k).copied().flatten() {
                    idx.get_mut(n)?.push((i, k));
                }
            }
        }
        Some(idx)
    }

    /// Two forks to merge into one junction: joined by a bridge shorter than their discs'
    /// radii plus 2 px (pixel quantisation), or the crossing of two lines that thinning split in
    /// two (degree 3 each, the bridge no longer than `8 r + 6`, and the two other runs at one fork
    /// continuing the two at the other, each pair within 25° of straight on). Neither kind merges
    /// when both degree-three forks have straight-through stems (within 25°), the stems are
    /// parallel within 25°, and the bridge leaves each stem at more than 45°.
    /// All non-conflicting pairs are merged in one pass, shortest bridges first.
    fn merge_junctions(&mut self) -> Option<bool> {
        let idx = self.ends_index()?;
        let deg: Vec<usize> = idx.iter().map(Vec::len).collect();
        let mut cand: Vec<(f64, usize)> = vec![];
        for (i, b) in self.branches.iter().enumerate() {
            let [Some(a), Some(c)] = b.ends else { continue };
            if a != c && *deg.get(a)? >= 3 && *deg.get(c)? >= 3 {
                cand.push((b.length(), i));
            }
        }
        cand.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        let mut used = vec![false; self.nodes.len()];
        let mut merges = vec![];
        for (l, i) in cand {
            let b = self.branches.get(i)?;
            let [Some(a), Some(c)] = b.ends else { continue };
            if *used.get(a)? || *used.get(c)? {
                continue;
            }
            let (ra, rc) = (self.nodes.get(a)?.r, self.nodes.get(c)?.r);
            let overlap = l < ra + rc + 2.0;
            let split = *deg.get(a)? == 3 && *deg.get(c)? == 3 && l <= 8.0 * ra.max(rc) + 6.0;
            if !overlap && !split {
                continue;
            }
            let reach = 3.0 * ra.max(rc) + 4.0;
            let arms = |n: usize| -> Option<(Vec2, Vec2)> {
                let at = idx.get(n)?;
                if at.len() != 3 {
                    return None;
                }
                let mut runs = at.iter().filter(|&&(j, _)| j != i);
                let direction = |&(j, end): &(usize, usize)| {
                    let run = self.branches.get(j)?;
                    if run.ends.first() == run.ends.last() {
                        return None;
                    }
                    if end == 0 { Self::leaving(run.pts.iter().copied(), reach) } else { Self::leaving(run.pts.iter().rev().copied(), reach) }
                };
                Some((direction(runs.next()?)?, direction(runs.next()?)?))
            };
            let (aa, cc) = (arms(a), arms(c));
            let alignment = 25f64.to_radians().cos();
            let straight = |u: Vec2, v: Vec2| u.dot(v) < -alignment;
            // An H has two parallel stems joined across their axes. Inside a shallow crossing,
            // thinning can leave runs at both forks that continue each other, but they are not
            // parallel stems crossed by the bridge, so that crossing still merges.
            let stem = |pair: Option<(Vec2, Vec2)>| pair.filter(|&(u, v)| straight(u, v)).map(|(u, v)| (u - v).normalize());
            if let (Some(stem_a), Some(stem_c)) = (stem(aa), stem(cc)) {
                let across = |stem: Vec2, dir: Vec2| stem.dot(dir).abs() < std::f64::consts::FRAC_1_SQRT_2;
                if stem_a.dot(stem_c).abs() > alignment
                    && Self::leaving(b.pts.iter().copied(), reach).is_some_and(|dir| across(stem_a, dir))
                    && Self::leaving(b.pts.iter().rev().copied(), reach).is_some_and(|dir| across(stem_c, dir))
                {
                    continue;
                }
            }
            let merge = overlap
                || matches!((aa, cc), (Some((a1, a2)), Some((c1, c2)))
                    if (straight(a1, c1) && straight(a2, c2)) || (straight(a1, c2) && straight(a2, c1)));
            if merge {
                *used.get_mut(a)? = true;
                *used.get_mut(c)? = true;
                merges.push((i, a, c));
            }
        }
        if merges.is_empty() {
            return Some(false);
        }
        let mut remove = vec![false; self.branches.len()];
        for &(i, a, c) in &merges {
            *remove.get_mut(i)? = true;
            let mid = self.branches.get(i)?.pts.get(self.branches.get(i)?.pts.len() / 2).copied().unwrap_or(self.nodes.get(a)?.pos);
            let r = self.nodes.get(a)?.r.max(self.nodes.get(c)?.r);
            self.nodes.get_mut(a)?.pos = mid;
            self.nodes.get_mut(a)?.r = r;
            for &(j, k) in idx.get(a)?.iter().chain(idx.get(c)?) {
                if j == i {
                    continue;
                }
                let Some(br) = self.branches.get_mut(j) else {
                    continue;
                };
                *br.ends.get_mut(k)? = Some(a);
                let last = br.pts.len().saturating_sub(1);
                if let Some(p) = br.pts.get_mut(if k == 0 { 0 } else { last }) {
                    *p = mid;
                }
            }
        }
        let mut k = remove.into_iter();
        self.branches.retain(|_| !k.next().unwrap_or(false));
        Some(true)
    }

    fn join_through(&mut self, mut lengths: Option<&mut Vec<f64>>) -> Option<bool> {
        let mut idx = self.ends_index()?;
        let mut slots: Vec<Option<Branch>> = std::mem::take(&mut self.branches).into_iter().map(Some).collect();
        let mut changed = false;
        for node in 0..self.nodes.len() {
            let at: Vec<(usize, usize)> = idx
                .get(node)?
                .iter()
                .copied()
                .filter(|&(i, k)| slots.get(i).and_then(Option::as_ref).is_some_and(|b| b.ends.get(k) == Some(&Some(node))))
                .collect();
            let &[(i, ki), (j, kj)] = at.as_slice() else {
                continue;
            };
            changed = true;
            if i == j {
                if let Some(b) = slots.get_mut(i).and_then(Option::as_mut) {
                    b.pts.pop();
                    b.d.pop();
                    b.ends = [None, None];
                    b.closed = b.pts.len() >= 3;
                }
                continue;
            }
            let (Some(mut a), Some(mut other)) = (slots.get_mut(i)?.take(), slots.get_mut(j)?.take()) else {
                continue;
            };
            // Orient: a ends at the node, other starts at it.
            if ki == 0 {
                a.pts.reverse();
                a.d.reverse();
                a.ends.reverse();
            }
            if kj == 1 {
                other.pts.reverse();
                other.d.reverse();
                other.ends.reverse();
            }
            a.pts.extend(other.pts.into_iter().skip(1));
            a.d.extend(other.d.into_iter().skip(1));
            a.ends[1] = other.ends[1];
            // One copy of the shared endpoint was dropped, so the run lengths add.
            if let Some(lengths) = &mut lengths {
                let other = *lengths.get(j)?;
                *lengths.get_mut(i)? += other;
            }
            // The joined branch is slot i: re-point both far ends' index entries.
            for e in a.ends {
                if let Some(v) = e.and_then(|n| idx.get_mut(n)) {
                    v.retain(|&(b, _)| b != i && b != j);
                }
            }
            for (k, e) in a.ends.iter().enumerate() {
                if let Some(v) = e.and_then(|n| idx.get_mut(n)) {
                    v.push((i, k));
                }
            }
            *slots.get_mut(i)? = Some(a);
        }
        if let Some(lengths) = lengths {
            let mut slots = slots.iter();
            lengths.retain(|_| slots.next().is_some_and(Option::is_some));
        }
        self.branches = slots.into_iter().flatten().collect();
        Some(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::centerline::{distance, thin};

    fn raw_graph(arms: &[(Point, Point)], width: f64) -> (Grid, Vec<f32>) {
        let (w, h) = (180, 180);
        let mask: Vec<_> = (0..w * h)
            .map(|i| {
                let p = Point::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
                arms.iter().any(|&(a, b)| {
                    let v = b - a;
                    let t = ((p - a).dot(v) / v.hypot2()).clamp(0.0, 1.0);
                    p.distance(a + v * t) <= width / 2.0
                })
            })
            .collect();
        let mut grid = Grid::from_mask(&mask, w, h).unwrap();
        let dist = distance::squared(&grid.on, grid.w, grid.h).unwrap();
        thin::thin(&mut grid);
        (grid, dist)
    }

    fn graph(arms: &[(Point, Point)], width: f64) -> Graph {
        let (g, dist) = raw_graph(arms, width);
        let mut graph = build(&g, &dist).unwrap();
        graph.simplify(13.0).unwrap();
        graph
    }

    fn arms(degrees: &[f64]) -> Vec<(Point, Point)> {
        let c = Point::new(90.27, 90.41);
        degrees
            .iter()
            .map(|a| {
                let a = a.to_radians();
                (c, c + Vec2::new(a.cos(), a.sin()) * 65.0)
            })
            .collect()
    }

    fn assert_degrees(g: &Graph, expected: &[usize]) {
        let mut degrees: Vec<_> = g.degrees().unwrap().into_iter().filter(|&d| d > 0).collect();
        degrees.sort_unstable();
        assert_eq!(degrees, expected, "{g:?}");
    }

    fn straight_runs(points: &[Point], ends: &[(usize, usize)]) -> Graph {
        Graph {
            nodes: points.iter().map(|&pos| Node { pos, r: 1.0, junction: false }).collect(),
            branches: ends
                .iter()
                .map(|&(a, b)| Branch { pts: vec![points[a], points[b]], d: vec![1.5; 2], ends: [Some(a), Some(b)], closed: false })
                .collect(),
        }
    }

    #[test]
    fn dropping_a_short_terminal_rejoins_the_two_long_arms() {
        let points = [Point::ORIGIN, Point::new(0.0, -20.0), Point::new(0.0, 20.0), Point::new(2.0, 0.0)];
        let mut g = straight_runs(&points, &[(0, 1), (0, 2), (0, 3)]);
        g.drop_short_terminals(10.0, &mut || false).unwrap();
        assert_eq!(g.branches.len(), 1);
        assert_eq!(g.branches[0].pts, [points[1], points[0], points[2]]);
    }

    #[test]
    fn dropping_the_last_tail_of_a_loop_closes_the_ring() {
        let junction = Point::ORIGIN;
        let mut g = straight_runs(&[junction, Point::new(-4.0, 0.0)], &[(0, 0), (0, 1)]);
        g.nodes[0].r = 0.5;
        g.nodes[0].junction = true;
        let ring = [junction, Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0), junction];
        g.branches[0].pts = ring.to_vec();
        g.branches[0].d = vec![1.0; ring.len()];

        g.drop_short_terminals(5.0, &mut || false).unwrap();
        assert_eq!(g.branches.len(), 1);
        let run = &g.branches[0];
        assert!(run.closed);
        assert_eq!(run.ends, [None, None]);
        assert_eq!(run.pts, ring[..4]);
    }

    #[test]
    fn dropping_short_terminals_preserves_a_short_interior_run() {
        let a = Point::ORIGIN;
        let b = Point::new(3.0, 0.0);
        let points = [a, b, Point::new(-1.0, 0.0), Point::new(0.0, 2.0), Point::new(3.0, -20.0), Point::new(3.0, 20.0)];
        for (extra_arm, expected_tip) in [(false, a), (true, points[3])] {
            let mut ends = vec![(0, 1), (0, 2), (1, 4), (1, 5)];
            if extra_arm {
                ends.push((0, 3));
            }
            let mut g = straight_runs(&points, &ends);
            g.drop_short_terminals(10.0, &mut || false).unwrap();
            assert_eq!(g.branches.len(), 3);
            assert!(g.branches.iter().any(|branch| {
                let ends = branch.pts.first().zip(branch.pts.last());
                branch.length() < 10.0 && (ends == Some((&b, &expected_tip)) || ends == Some((&expected_tip, &b)))
            }));
        }
    }

    #[test]
    fn t_y_x_oblique_t_and_narrow_y_have_their_junction_degrees() {
        for width in [2.0, 4.0, 8.0] {
            for (name, angles) in [
                ("T", vec![0.0, 90.0, 180.0]),
                ("Y", vec![90.0, 210.0, 330.0]),
                ("X", vec![45.0, 135.0, 225.0, 315.0]),
                ("oblique T", vec![17.0, 107.0, 197.0]),
                ("narrow Y", vec![90.0, 255.0, 285.0]),
            ] {
                let g = graph(&arms(&angles), width);
                let mut want = vec![1; angles.len()];
                want.push(angles.len());
                eprintln!("{name}, width {width}");
                assert_degrees(&g, &want);
            }
        }
    }

    #[test]
    fn crossings_twenty_to_ninety_degrees_merge_into_one_four_way_junction() {
        for width in [2.0, 4.0, 8.0] {
            for angle in (20..=90).step_by(10) {
                let g = graph(&arms(&[0.0, 180.0, angle as f64, angle as f64 + 180.0]), width);
                eprintln!("crossing {angle}, width {width}");
                assert_degrees(&g, &[1, 1, 1, 1, 4]);
            }
        }
    }

    /// The simplified graph of a mask drawn by `inside` (pixel centres) on the test grid.
    fn graph_of(inside: impl Fn(Point) -> bool) -> Graph {
        let (w, h) = (180, 180);
        let mask: Vec<_> = (0..w * h).map(|i| inside(Point::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5))).collect();
        let mut grid = Grid::from_mask(&mask, w, h).unwrap();
        let dist = distance::squared(&grid.on, grid.w, grid.h).unwrap();
        thin::thin(&mut grid);
        let mut graph = build(&grid, &dist).unwrap();
        graph.simplify(1000.0).unwrap();
        graph
    }

    #[test]
    fn crossings_of_unequal_widths_merge_into_one_four_way_junction() {
        let center = Point::new(90.27, 90.41);
        for (c, length, angle, other, first_width, second_width) in [
            (center, 130.0, 13.0, 63.0, 19.0, 15.0),
            (center, 130.0, 0.0, 70.0, 16.0, 9.0),
            (center, 130.0, 30.0, 110.0, 14.0, 10.0),
            (center, 115.0, 28.0, 50.0, 4.0, 8.0),
            // Thinning leaves a self-loop beside the crossing.
            (Point::new(45.27, 45.41), 64.0, 5.0, 65.0, 6.0, 18.0),
        ] {
            let bar = |p: Point, degrees: f64, width: f64| {
                let u = Vec2::new(degrees.to_radians().cos(), degrees.to_radians().sin());
                let d = p - c;
                d.dot(u).abs() <= length / 2.0 && d.cross(u).abs() <= width / 2.0
            };
            let g = graph_of(|p| bar(p, angle, first_width) || bar(p, other, second_width));
            eprintln!("crossing {angle} and {other}, widths {first_width} and {second_width}");
            assert_degrees(&g, &[1, 1, 1, 1, 4]);
        }
    }

    #[test]
    fn rotated_square_ended_bars_have_no_corner_spurs() {
        let center = Point::new(36.27, 36.41);
        for (c, length, width) in [(center, 28.0, 8.0), (center, 18.0, 4.0), (center, 40.0, 16.0), (Point::new(12.01, 12.76), 18.0, 6.0)] {
            for degrees in 0..180 {
                let u = Vec2::new(f64::from(degrees).to_radians().cos(), f64::from(degrees).to_radians().sin());
                let g = graph_of(|p| (p - c).dot(u).abs() <= length / 2.0 && (p - c).cross(u).abs() <= width / 2.0);
                assert_eq!(g.branches.len(), 1, "{length} x {width} bar at {degrees} degrees: {g:?}");
            }
        }
    }

    #[test]
    fn lines_at_twenty_four_angles_have_no_spurs() {
        let c = Point::new(90.27, 90.41);
        for width in [1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0] {
            for angle in 0..24 {
                let a = (angle as f64 * 15.0).to_radians();
                let v = Vec2::new(a.cos(), a.sin()) * 65.0;
                let g = graph(&[(c - v, c + v)], width);
                assert_eq!(g.branches.len(), 1, "width {width}, angle {angle}");
                assert_degrees(&g, &[1, 1]);
                assert!(g.branches[0].length() > 110.0);
                assert!(!g.branches[0].closed);
            }
        }
    }

    #[test]
    fn random_blobs_never_panic_and_build_the_same_graph_twice() {
        let mut seed = 73u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize
        };
        for case in 0..200 {
            let (w, h) = (3 + rnd() % 45, 3 + rnd() % 45);
            let blobs: Vec<_> = (0..1 + rnd() % 8).map(|_| (rnd() % w, rnd() % h, 1 + rnd() % 12)).collect();
            let mask: Vec<_> =
                (0..w * h).map(|i| blobs.iter().any(|&(x, y, r)| (i % w).abs_diff(x).pow(2) + (i / w).abs_diff(y).pow(2) <= r * r)).collect();
            let mut g = Grid::from_mask(&mask, w, h).unwrap();
            let dist = distance::squared(&g.on, g.w, g.h).unwrap();
            thin::thin(&mut g);
            let mut a = build(&g, &dist).unwrap();
            let mut b = build(&g, &dist).unwrap();
            assert_eq!(a, b, "raw graph, case {case}");
            a.simplify(13.0).unwrap();
            b.simplify(13.0).unwrap();
            assert_eq!(a, b, "simplified graph, case {case}");
        }
    }

    #[test]
    fn split_crossings_merge_only_when_outer_arms_continue_in_pairs() {
        let a = Point::new(20.0, 30.0);
        let b = Point::new(34.0, 30.0);
        let points = [a, b, a + Vec2::new(-20.0, -6.0), a + Vec2::new(-20.0, 6.0), b + Vec2::new(20.0, -6.0), b + Vec2::new(20.0, 6.0)];
        let mut g = Graph {
            nodes: points.iter().enumerate().map(|(i, &pos)| Node { pos, r: 1.0, junction: i < 2 }).collect(),
            branches: [(0, 1), (0, 2), (0, 3), (1, 4), (1, 5)]
                .into_iter()
                .map(|(a, b)| Branch {
                    pts: vec![points[a], points[a].lerp(points[b], 0.5), points[b]],
                    d: vec![1.5; 3],
                    ends: [Some(a), Some(b)],
                    closed: false,
                })
                .collect(),
        };
        // The bridge is 14 px: too long for the 4 px disc-overlap threshold.
        let mut bent = g.clone();
        bent.branches[4].pts = vec![b, b + Vec2::new(-20.0, 20.0)];
        assert_eq!(bent.merge_junctions(), Some(false));
        // An H: the arms at each fork run square to the bridge, and its two halves stay apart.
        let mut h = g.clone();
        for (k, end) in [(1, a + Vec2::new(0.0, -20.0)), (2, a + Vec2::new(0.0, 20.0)), (3, b + Vec2::new(0.0, -20.0)), (4, b + Vec2::new(0.0, 20.0))]
        {
            h.nodes[k + 1].pos = end;
            let from = h.branches[k].pts[0];
            h.branches[k].pts = vec![from, from.lerp(end, 0.5), end];
        }
        assert_eq!(h.merge_junctions(), Some(false));
        assert_degrees(&h, &[1, 1, 1, 1, 3, 3]);
        assert_eq!(g.merge_junctions(), Some(true));
        assert_degrees(&g, &[1, 1, 1, 1, 4]);
        assert_eq!(g.nodes[0].pos, Point::new(27.0, 30.0));
    }

    #[test]
    fn pruning_keeps_significant_arms_and_real_holes() {
        let centre = Point::new(20.0, 20.0);
        let mut g = Graph { nodes: vec![Node { pos: centre, r: 3.0, junction: true }], branches: vec![] };
        for (n, length) in [2.0, 8.0, 9.0].into_iter().enumerate() {
            let end = centre + Vec2::new(length, 0.0);
            g.nodes.push(Node { pos: end, r: 1.0, junction: false });
            g.branches.push(Branch { pts: vec![centre, end], d: vec![3.5, 1.5], ends: [Some(0), Some(n + 1)], closed: false });
        }
        // The arms narrow to their tips: each must be r + max(2, 0.5 * min(6, 13)) = 6 long, and
        // only the 2 px arm is a spur.
        assert_eq!(g.prune(2.0, 0.5, 13.0), Some(true));
        assert_eq!(g.branches.len(), 2);
        // At a crossing the fork's disc is wider than either line. An arm that keeps its width
        // (tip radius 6 of 10) needs its ink to reach only half its own radius past that disc,
        // and a branch that narrows into a corner still needs to be r + 10 = 20 long.
        let mut crossing = Graph { nodes: vec![Node { pos: centre, r: 10.0, junction: true }], branches: vec![] };
        for (n, (length, tip_r)) in [(9.0, 6.0), (12.0, 1.0), (30.0, 6.0)].into_iter().enumerate() {
            let end = centre + Vec2::new(0.0, length);
            crossing.nodes.push(Node { pos: end, r: tip_r, junction: false });
            crossing.branches.push(Branch { pts: vec![centre, end], d: vec![10.5, tip_r + 0.5], ends: [Some(0), Some(n + 1)], closed: false });
        }
        // The bent run is about 8 px long, below the 20 px cutoff, and its tip disc is inside the fork's disc.
        let end = centre + Vec2::new(3.0, 0.0);
        let bent_tip = crossing.nodes.len();
        crossing.nodes.push(Node { pos: end, r: 6.0, junction: false });
        crossing.branches.push(Branch {
            pts: vec![centre, centre + Vec2::new(0.0, -3.0), centre + Vec2::new(3.0, -2.0), end],
            d: vec![10.5, 6.5, 6.5, 6.5],
            ends: [Some(0), Some(bent_tip)],
            closed: false,
        });
        // The hook reaches 24 px from the fork before curling back to end 6 px away.
        let end = centre + Vec2::new(6.0, 0.0);
        let hooked_tip = crossing.nodes.len();
        crossing.nodes.push(Node { pos: end, r: 6.0, junction: false });
        crossing.branches.push(Branch {
            pts: vec![centre, centre + Vec2::new(0.0, -24.0), centre + Vec2::new(6.0, -24.0), end],
            d: vec![10.5, 6.5, 6.5, 6.5],
            ends: [Some(0), Some(hooked_tip)],
            closed: false,
        });
        // The curved arm holds its width outside the fork disc. Its wider sample is 3.75 px
        // along the run from the tip, but reaches only 3.75 + 6.125 px from the fork center.
        let end = centre + Vec2::new(7.5, 0.0);
        let curved_tip = crossing.nodes.len();
        crossing.nodes.push(Node { pos: end, r: 5.0, junction: false });
        crossing.branches.push(Branch {
            pts: vec![centre, centre + Vec2::new(0.0, -2.0), centre + Vec2::new(3.75, 0.0), centre + Vec2::new(5.75, 0.0), end],
            d: vec![10.5, 7.5, 6.625, 5.5, 5.5],
            ends: [Some(0), Some(curved_tip)],
            closed: false,
        });
        // A straight 9 px arm with a 6 px tip radius would stay, except that the sample 2 px
        // before the tip is wider and its disc reaches beyond the fork disc.
        let end = centre + Vec2::new(-9.0, 0.0);
        let tapered_tip = crossing.nodes.len();
        crossing.nodes.push(Node { pos: end, r: 6.0, junction: false });
        let tapered = Branch {
            pts: vec![centre, centre + Vec2::new(-7.0, 0.0), end],
            d: vec![10.5, 8.0, 6.5],
            ends: [Some(0), Some(tapered_tip)],
            closed: false,
        };
        for reverse in [false, true] {
            let mut g = crossing.clone();
            let mut arm = tapered.clone();
            if reverse {
                arm.pts.reverse();
                arm.d.reverse();
                arm.ends.reverse();
            }
            g.branches.push(arm);
            assert_eq!(g.prune(2.0, 0.5, 1000.0), Some(true));
            let kept: Vec<_> = g.branches.iter().map(|b| b.ends.into_iter().flatten().find(|&node| node != 0)).collect();
            assert_eq!(kept, [Some(1), Some(3), Some(hooked_tip), Some(curved_tip)], "kept tips with the tapered arm reversed: {reverse}");
        }
        let mut loop_graph = Graph { nodes: vec![g.nodes[0].clone()], branches: vec![] };
        for side in [1.0, 5.0] {
            loop_graph.branches.push(Branch {
                pts: vec![centre, centre + Vec2::new(side, 0.0), centre + Vec2::new(side, side), centre],
                d: vec![3.5; 4],
                ends: [Some(0), Some(0)],
                closed: false,
            });
        }
        assert_eq!(loop_graph.prune(2.0, 0.5, 13.0), Some(true));
        assert_eq!(loop_graph.branches.len(), 1);
        assert!(loop_graph.branches[0].length() > 8.0);
        loop_graph.join_through(None).unwrap();
        assert!(loop_graph.branches[0].closed);
        assert_eq!(loop_graph.branches[0].ends, [None, None]);
    }

    #[test]
    fn node_and_branch_limits_refuse_the_whole_graph() {
        let (g, dist) = raw_graph(&arms(&[0.0, 90.0, 180.0]), 4.0);
        assert!(build_with_limits(&g, &dist, 1, MAX_BRANCHES).is_none());
        assert!(build_with_limits(&g, &dist, MAX_NODES, 1).is_none());
        assert!(build(&g, &[]).is_none());
        let mut invalid = dist.clone();
        invalid[0] = f32::NAN;
        assert!(build(&g, &invalid).is_none());
        invalid[0] = -1.0;
        assert!(build(&g, &invalid).is_none());
    }
}
