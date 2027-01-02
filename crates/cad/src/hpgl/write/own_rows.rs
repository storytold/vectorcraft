//! The fills and strokes of a group or layer. Applying them makes a piece of art for each one, along the
//! outlines of the members, and a plot draws those outlines once, as it does those of a path with
//! several fills and strokes.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use craft_geom::SubPath;
use vectorcraft_brush::BrushLookup;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::{skips_plot_paint, top_fill, top_stroke};

/// The most different pieces of one group or layer that the others are compared with, and the most
/// outlines of one piece that an outline is compared with. Those left after that are drawn each.
const MAX_OUTLINES: usize = 100;

/// How a plot draws a path of a piece that shares its outline with another piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    /// Another piece draws this outline.
    Covered,
    /// This path draws its outline for a fill as well, which closes it.
    Closed,
}

/// The paths of the pieces that share their outlines, by their address.
pub(super) type Rows = HashMap<*const Node, Row>;

/// The paths that share their outlines among the pieces in `members`, the objects of one group or layer.
/// A piece is the art of one of its fills and strokes ([`vectorcraft_doc::NodeExtras::paint_row_of`]).
/// For each outline the path of the topmost stroke that paints it draws for the others, or that of the
/// topmost fill when no stroke does. An outline that only one piece has, as when an effect of that fill
/// or stroke changed it, is not among them. The flag indicates that a limit leaves outlines without
/// comparing them to each other.
pub(super) fn shared_outlines(doc: &Document, brushes: &BrushLookup, members: &[&Node]) -> (Rows, bool) {
    let mut found = Rows::new();
    let mut objects: HashMap<NodeId, Vec<&Node>> = HashMap::new();
    for n in members {
        if let Some(id) = n.extras().paint_row_of {
            objects.entry(id).or_default().push(n);
        }
    }
    let mut limited = false;
    for rows in objects.into_values().filter(|rows| rows.len() > 1) {
        let mut subpaths = Subpaths::default();
        let mut pieces = Vec::with_capacity(rows.len());
        for n in rows {
            let mut piece = Vec::new();
            add_outlines(doc, brushes, n, &mut subpaths, &mut piece);
            pieces.push(piece);
        }
        limited |= share(pieces, &mut found);
    }
    (found, limited)
}

/// One path of a piece.
struct Outline {
    path: *const Node,
    /// The numbers of its subpaths ([`Subpaths`]).
    subpaths: Vec<usize>,
    stroke: bool,
    /// Is one of its subpaths open? A fill closes it with a line that a stroke doesn't draw.
    open: bool,
}

/// Numbers subpaths: equal ones have the same number.
#[derive(Default)]
struct Subpaths<'n> {
    by_hash: HashMap<u64, Vec<(&'n SubPath, usize)>>,
    count: usize,
}

impl<'n> Subpaths<'n> {
    fn number(&mut self, s: &'n SubPath) -> usize {
        let mut hash = DefaultHasher::new();
        (s.closed, s.anchors.len()).hash(&mut hash);
        for a in s.anchors.iter() {
            for p in [a.p, a.h_in, a.h_out] {
                (p.x.to_bits(), p.y.to_bits()).hash(&mut hash);
            }
        }
        let same = self.by_hash.entry(hash.finish()).or_default();
        if let Some((_, number)) = same.iter().find(|(other, _)| *other == s) {
            return *number;
        }
        let number = self.count;
        self.count += 1;
        same.push((s, number));
        number
    }
}

/// Add the paths of `n`, a piece or a part of one, that a fill or stroke paints to `out`: a path or
/// compound path, or those in a group, which holds a path for each member or the art an effect made.
fn add_outlines<'n>(doc: &Document, brushes: &BrushLookup, n: &'n Node, subpaths: &mut Subpaths<'n>, out: &mut Vec<Outline>) {
    if skips_plot_paint(n, false) {
        return;
    }
    let parts: Vec<&SubPath> = match &n.kind {
        NodeKind::Group { children, clip: false } if n.appearance.items.is_empty() => {
            for c in children {
                add_outlines(doc, brushes, c, subpaths, out);
            }
            return;
        }
        NodeKind::Path { path, guide: false, .. } => path.subpaths.iter().collect(),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).flat_map(|p| &p.subpaths).collect(),
        _ => return,
    };
    let stroke = top_stroke(doc, brushes, n).is_some();
    if !parts.is_empty() && (stroke || top_fill(n).is_some()) {
        let open = parts.iter().any(|s| !s.closed);
        out.push(Outline { path: n, subpaths: parts.into_iter().map(|s| subpaths.number(s)).collect(), stroke, open });
    }
}

/// Add the paths of `pieces`, in paint order, that share their outlines to `found`. Returns whether a
/// limit leaves some without comparing them to each other.
fn share(mut pieces: Vec<Vec<Outline>>, found: &mut Rows) -> bool {
    pieces.retain(|piece| !piece.is_empty());
    let mut limited = false;
    // Each round takes the topmost piece left and the outlines below that it draws.
    for _ in 0..MAX_OUTLINES {
        let stroke = pieces.iter().rposition(|piece| piece.iter().any(|o| o.stroke));
        let Some(at) = stroke.or_else(|| pieces.len().checked_sub(1)) else { return limited };
        let top = pieces.remove(at);
        let mut with: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, o) in top.iter().enumerate() {
            for s in &o.subpaths {
                let places = with.entry(*s).or_default();
                if places.last() != Some(&i) {
                    places.push(i);
                }
            }
        }
        for piece in &mut pieces {
            limited |= cover(piece, &top, &with, found);
        }
        pieces.retain(|piece| !piece.is_empty());
    }
    limited || pieces.len() > 1
}

/// Take the paths out of `piece` whose outlines `top` draws, and add them to `found`. Each path of `top`
/// draws for one path of `piece`, so that members with equal outlines keep one each. `with` has the
/// places in `top` of the paths with each subpath. Returns whether a limit leaves a path of `piece`
/// without comparing it to all of those.
fn cover(piece: &mut Vec<Outline>, top: &[Outline], with: &HashMap<usize, Vec<usize>>, found: &mut Rows) -> bool {
    let mut used = vec![false; top.len()];
    // How many of the first places in each list of `with` are used.
    let mut passed: HashMap<usize, usize> = HashMap::new();
    let mut limited = false;
    piece.retain(|o| {
        let lists: Option<Vec<(usize, &Vec<usize>)>> = o.subpaths.iter().map(|s| Some((*s, with.get(s)?))).collect();
        let Some((subpath, places)) = lists.and_then(|lists| lists.into_iter().min_by_key(|(_, places)| places.len())) else { return true };
        let is_used = |i: &usize| used.get(*i).copied().unwrap_or(true);
        let passed = passed.entry(subpath).or_default();
        *passed += places.iter().skip(*passed).take_while(|i| is_used(i)).count();
        let left = || places.iter().skip(*passed).take(MAX_OUTLINES).filter(|i| !is_used(i)).filter_map(|i| Some((*i, top.get(*i)?)));
        let equal = left().find(|(_, t)| t.subpaths == o.subpaths);
        // A fill of some of the subpaths that a stroke has draws the lines that close them itself.
        let closes = |t: &Outline| t.stroke && !o.stroke && o.open;
        let Some((i, t)) = equal.or_else(|| left().find(|(_, t)| !closes(t) && holds(&t.subpaths, &o.subpaths))) else {
            limited |= places.len().saturating_sub(*passed) > MAX_OUTLINES;
            return true;
        };
        if let Some(used) = used.get_mut(i) {
            *used = true;
        }
        found.insert(o.path, Row::Covered);
        // A fill closes the outlines of a stroke only when it has them all.
        if !o.stroke && t.subpaths == o.subpaths {
            found.insert(t.path, Row::Closed);
        }
        false
    });
    limited
}

/// Whether `drawn` has all of `subpaths` in their order, as when a fill keeps only the closed subpaths of
/// a member.
fn holds(drawn: &[usize], subpaths: &[usize]) -> bool {
    let mut drawn = drawn.iter();
    subpaths.iter().all(|s| drawn.any(|d| d == s))
}
