//! Keeps the painting order of overlapping art of several layers. A PDF paints its optional content in
//! the order of the page's content, in as many turns as it likes (ISO 32000-1, 8.11), and a layer holds
//! all of its art in one place. Where the layers as the pages mark them would draw overlapping art in
//! another order than a page does, they are stacked so that they don't, or the import warns.
//!
//! The import first compares the boxes of all the objects that a page paints in one turn. Where they allow
//! no order, each object counts on its own, and paths are compared by the areas they paint.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use super::apart::Areas;
use super::entry::{Nesting, Slot, UNSORTED};
use super::state::Builder;
use super::{Arc, HashMap, HashSet, Node, NodeId, NodeKind, Ocgs, Rect};

/// Start of the warning that overlapping art of several layers may be in another order than in the
/// file. The names of the layers follow.
const PAINTED_IN_TURNS: &str =
    "the file paints some layers in turns: where their art overlaps, it may be stacked in another order than in the file. The layers are";

/// Is `note` the warning that overlapping art of several layers may be in another order than in the file?
/// It doesn't hold for a document whose layers were read from an editor's private data.
pub fn is_layer_order_note(note: &str) -> bool {
    note.starts_with(PAINTED_IN_TURNS)
}

/// The most comparisons of two boxes in one import, for bounded work on a large or hostile file. Past it
/// the layers stay as they are and the import warns.
const MAX_COMPARISONS: usize = 1 << 26;

/// How many comparisons a pair of overlapping boxes counts as, for the memory and time it takes: the first
/// of two turns, and each other one of the same turns, which takes no memory.
const PAIR_COST: usize = 32;
const REPEAT_COST: usize = 4;

/// How far boxes reach into each other to overlap, in points: art that only touches doesn't, also when
/// its coordinates are rounded.
const TOUCH: f64 = 0.001;

/// The most layers the warning names, and the most characters of each name.
const MAX_NAMED: usize = 4;
const MAX_NAME: usize = 40;

/// [`MAX_COMPARISONS`], lowered by tests that need an import past it.
#[cfg(not(test))]
fn max_comparisons() -> usize {
    MAX_COMPARISONS
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_COMPARISONS) };
}

#[cfg(test)]
fn max_comparisons() -> usize {
    TEST_MAX_COMPARISONS.with(std::cell::Cell::get)
}

/// The art of each group in the runs that its layer holds it in, bottom first.
pub(super) type GroupArt = HashMap<usize, VecDeque<Vec<Arc<Node>>>>;

/// The art that one layer holds itself, without its sublayers.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Leaf {
    /// The layer of a page's art outside the groups.
    Page(NodeId),
    Group(usize),
}

/// Objects that a page paints one after another on one layer.
struct Turn {
    page: usize,
    leaf: Leaf,
    len: usize,
}

/// What the document or a layer holds.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Item {
    /// The layer of a page.
    Page(NodeId),
    /// The layer of a group.
    Group(usize),
    /// The art of the layer itself, all of it.
    Own,
    /// The art of the layer itself in the turn with this number.
    Run(usize),
}

/// What holds the art of a turn in the innermost layer round two turns, and the number of the turn.
type End = (Item, usize);

/// Where the art of a layer is in the document.
struct Place {
    /// Its place in the drawing order.
    rank: usize,
    /// The layers round it from the outermost, then itself.
    path: Vec<Item>,
    shown: bool,
}

/// What an object paints: a box round it, its layer and its turn.
#[derive(Clone, Copy)]
struct Piece {
    rect: Rect,
    leaf: Leaf,
    turn: usize,
    /// Its index among the objects compared by their areas.
    object: usize,
}

/// How art is compared, and what that may still take.
struct Look {
    /// How many comparisons of boxes the import may still make ([`MAX_COMPARISONS`]).
    left: usize,
    /// Compares the objects whose boxes overlap by the areas they paint. `None`: only their boxes count.
    areas: Option<Areas>,
}

/// The layers as they are stacked now.
struct Stacks<'a> {
    slots: &'a mut Vec<Slot>,
    nesting: &'a mut Nesting,
    /// How many objects each run of a group's own art has, where it has several.
    runs: HashMap<usize, Vec<usize>>,
}

/// The turns that the pages paint their layers in, in painting order.
#[derive(Default)]
pub(super) struct Turns(Vec<Turn>);

/// The turns of a page: the group of each and how many objects of `parts`, the page's art by group, it
/// paints. `drawn`: the objects of the page in painting order, with some that `parts` no longer holds.
/// Empty when the page paints one group.
pub(super) fn paint_turns(drawn: &[(Option<usize>, NodeId)], parts: &[(Option<usize>, Vec<Arc<Node>>)]) -> Vec<(Option<usize>, usize)> {
    if drawn.is_empty() {
        return parts.iter().map(|(g, art)| (*g, art.len())).collect();
    }
    let mut left: HashMap<Option<usize>, _> = parts.iter().map(|(g, art)| (*g, art.iter().map(|n| n.id).peekable())).collect();
    let mut turns: Vec<(Option<usize>, usize)> = vec![];
    for (g, id) in drawn {
        if left.get_mut(g).and_then(|ids| ids.next_if_eq(id)).is_none() {
            continue;
        }
        match turns.last_mut() {
            Some((last, len)) if last == g => *len += 1,
            _ => turns.push((*g, 1)),
        }
    }
    turns
}

impl Turns {
    /// Takes the turns of the next page ([`paint_turns`]). `page_layers`: the layers of its art outside
    /// the groups.
    pub(super) fn add_page(&mut self, page: usize, turns: Vec<(Option<usize>, usize)>, page_layers: &[(Option<usize>, NodeId)]) {
        self.0.extend(turns.into_iter().filter_map(|(group, len)| {
            let leaf = match group {
                Some(g) if g != UNSORTED => Leaf::Group(g),
                _ => Leaf::Page(page_layers.iter().find(|(key, _)| *key == group)?.1),
            };
            Some(Turn { page, leaf, len })
        }));
    }

    /// Stacks the layers (`slots`, and `nesting` in them) so that overlapping art is drawn in the order the
    /// pages paint it, and gives the art of each group for its layer. A layer whose sublayers go between
    /// its own art holds it in several runs. Where no order of the layers does it, they stay as they are
    /// and the import warns. Only shown layers make the layers restack or the import warn. The art of
    /// hidden ones then keeps its order too, where some order does that for all art.
    pub(super) fn restack(
        &self,
        b: &mut Builder<'_>,
        ocgs: &Ocgs,
        slots: &mut Vec<Slot>,
        nesting: &mut Nesting,
        art: HashMap<usize, Vec<Arc<Node>>>,
    ) -> GroupArt {
        let places = places(slots, nesting, ocgs);
        let mut stacks = Stacks { slots, nesting, runs: HashMap::new() };
        // The layers in the warning, by their rank.
        let mut told = self.painted_out_of_order(&places);
        let mut look = Look { left: max_comparisons(), areas: None };
        if !told.is_empty()
            && let Some(pairs) = self.all_overlapping(b, stacks.slots, &art, &places, &mut look)
        {
            told.clear();
            let stuck = self.stack(&pairs, &places, None, &mut stacks, &mut told);
            if !stuck.is_empty() {
                let objects = self.by_object();
                let mut look = Look { left: max_comparisons(), areas: Some(Areas::default()) };
                if let Some(pairs) = objects.all_overlapping(b, stacks.slots, &art, &places, &mut look) {
                    told.clear();
                    objects.stack(&pairs, &places, Some(&stuck), &mut stacks, &mut told);
                }
            }
        }
        let Stacks { slots, runs, .. } = stacks;
        if !told.is_empty() {
            b.warn(&turns_warning(&told, slots, ocgs));
        }
        art.into_iter().map(|(g, art)| (g, in_runs(art, runs.get(&g).map_or(&[], Vec::as_slice)))).collect()
    }

    /// The same art with each object as a turn of its own.
    fn by_object(&self) -> Self {
        Self(self.0.iter().flat_map(|t| (0..t.len).map(|_| Turn { page: t.page, leaf: t.leaf, len: 1 })).collect())
    }

    /// The pairs of [`Self::overlapping`] of the shown layers, and those of the hidden ones too unless that
    /// takes more comparisons than are left. `None` when those left don't suffice for the shown ones.
    fn all_overlapping(
        &self,
        b: &Builder<'_>,
        slots: &[Slot],
        art: &HashMap<usize, Vec<Arc<Node>>>,
        places: &HashMap<Leaf, Place>,
        look: &mut Look,
    ) -> Option<HashSet<(usize, usize)>> {
        let shown = |turn: usize| self.is_shown(turn, places);
        let mut pairs = self.overlapping(b, slots, art, &shown, false, look)?;
        // Two shown turns count as the first comparison tells, which can take more steps than are left now.
        let with_hidden = self.overlapping(b, slots, art, &shown, true, look).unwrap_or_default();
        pairs.extend(with_hidden.into_iter().filter(|(under, over)| !shown(*under) || !shown(*over)));
        Some(pairs)
    }

    /// Stacks the layers so that the art of each of `pairs` is drawn in painting order: what the document
    /// holds (`None`) and what each layer holds, or only that of `only`. Gives those that no order does it
    /// for, which stay as they are, and adds the layers drawn the wrong way round there to `told`.
    fn stack(
        &self,
        pairs: &HashSet<(usize, usize)>,
        places: &HashMap<Leaf, Place>,
        only: Option<&HashSet<Option<usize>>>,
        stacks: &mut Stacks<'_>,
        told: &mut BTreeMap<usize, Leaf>,
    ) -> HashSet<Option<usize>> {
        let own = self.of_groups();
        let mut stuck = HashSet::new();
        for (layer, ends) in self.parted(pairs, places) {
            let shown = |turn: usize| self.is_shown(turn, places);
            let needed: Vec<(End, End)> = ends.iter().copied().filter(|((_, under), (_, over))| shown(*under) && shown(*over)).collect();
            if needed.is_empty() || only.is_some_and(|only| !only.contains(&layer)) {
                continue;
            }
            let mut stack = |ends: &[(End, End)]| match layer {
                None => restack_slots(stacks.slots, ends),
                Some(g) => self.restack_layer(g, own.get(&g).map_or(&[], Vec::as_slice), stacks.nesting, ends, &mut stacks.runs),
            };
            if !stack(&ends) && !stack(&needed) {
                self.tell_out_of_order(&needed, places, told);
                stuck.insert(layer);
            }
        }
        stuck
    }

    fn is_shown(&self, turn: usize, places: &HashMap<Leaf, Place>) -> bool {
        self.leaf(turn).and_then(|leaf| places.get(&leaf)).is_some_and(|p| p.shown)
    }

    fn leaf(&self, turn: usize) -> Option<Leaf> {
        self.0.get(turn).map(|t| t.leaf)
    }

    /// The turns of each group, in painting order.
    fn of_groups(&self) -> HashMap<usize, Vec<Item>> {
        let mut out: HashMap<usize, Vec<Item>> = HashMap::new();
        for (turn, t) in self.0.iter().enumerate() {
            if let Leaf::Group(g) = t.leaf {
                out.entry(g).or_default().push(Item::Run(turn));
            }
        }
        out
    }

    /// The shown layers that a page paints after one above them, and those above, by rank.
    fn painted_out_of_order(&self, places: &HashMap<Leaf, Place>) -> BTreeMap<usize, Leaf> {
        let mut out = BTreeMap::new();
        for page in self.0.chunk_by(|a, b| a.page == b.page) {
            let mut top: Option<(usize, Leaf)> = None;
            for t in page {
                let Some(p) = places.get(&t.leaf).filter(|p| p.shown) else { continue };
                match top {
                    Some((rank, leaf)) if p.rank < rank => {
                        out.insert(rank, leaf);
                        out.insert(p.rank, t.leaf);
                    }
                    _ => top = Some((p.rank, t.leaf)),
                }
            }
        }
        out
    }

    /// The turns of different layers whose art may overlap, each pair in painting order: the `shown` ones of
    /// every page, or all those of the pages with a hidden one (`hidden_too`). `None` when the comparisons
    /// left don't suffice. Art that paints nothing overlaps none.
    fn overlapping(
        &self,
        b: &Builder<'_>,
        slots: &[Slot],
        art: &HashMap<usize, Vec<Arc<Node>>>,
        shown: &dyn Fn(usize) -> bool,
        hidden_too: bool,
        look: &mut Look,
    ) -> Option<HashSet<(usize, usize)>> {
        let mut nodes: HashMap<Leaf, &[Arc<Node>]> = art.iter().map(|(g, art)| (Leaf::Group(*g), art.as_slice())).collect();
        for slot in slots {
            if let Slot::Page(l) = slot {
                nodes.insert(Leaf::Page(l.id), l.children().map_or(&[], |c| c.as_slice()));
            }
        }
        let (mut pairs, mut first) = (HashSet::new(), 0);
        for page in self.0.chunk_by(|a, b| a.page == b.page) {
            let (mut pieces, mut objects) = (vec![], vec![]);
            let several_layers = page.windows(2).any(|t| t[0].leaf != t[1].leaf);
            let all = hidden_too && (first..).zip(page).any(|(turn, _)| !shown(turn));
            for (turn, t) in (first..).zip(page) {
                let rest = nodes.get(&t.leaf).copied().unwrap_or_default();
                let (painted, rest) = rest.split_at(t.len.min(rest.len()));
                nodes.insert(t.leaf, rest);
                if several_layers && (all || (!hidden_too && shown(turn))) {
                    b.painted_objects(painted, None, 0, &mut |n, rect| {
                        if rect.width() > 0.0 && rect.height() > 0.0 && paints(n) {
                            pieces.push(Piece { rect, leaf: t.leaf, turn, object: objects.len() });
                            objects.extend(look.areas.is_some().then(|| Arc::clone(n)));
                        }
                    });
                }
            }
            first += page.len();
            let areas = &mut look.areas;
            let mut may_overlap = |a: &Piece, z: &Piece| {
                let (Some(areas), Some(a), Some(z)) = (areas.as_mut(), objects.get(a.object), objects.get(z.object)) else { return true };
                areas.may_overlap(a, z)
            };
            if !sweep(pieces, &mut look.left, &mut pairs, &mut may_overlap) {
                return None;
            }
        }
        Some(pairs)
    }

    /// The pairs of turns by the innermost layer that holds both (`None`: the document), each turn with
    /// what holds it there.
    fn parted(&self, pairs: &HashSet<(usize, usize)>, places: &HashMap<Leaf, Place>) -> HashMap<Option<usize>, Vec<(End, End)>> {
        let mut out: HashMap<_, Vec<_>> = HashMap::new();
        let path = |turn: usize| Some(places.get(&self.leaf(turn)?)?.path.as_slice());
        for &(under, over) in pairs {
            let (Some(a), Some(z)) = (path(under), path(over)) else { continue };
            let Some(at) = a.iter().zip(z).position(|(x, y)| x != y) else { continue };
            let layer = at.checked_sub(1).and_then(|i| a.get(i)).and_then(|i| if let Item::Group(g) = i { Some(*g) } else { None });
            if let (Some(a), Some(z)) = (a.get(at), z.get(at)) {
                out.entry(layer).or_default().push(((*a, under), (*z, over)));
            }
        }
        out
    }

    /// Stacks what the layer of group `g` holds so that the first of each pair of `ends` is below the
    /// second, its own art (`own`, its turns) in several runs where it takes that: `runs` then gets how
    /// many objects each has. `false`: no order does it.
    fn restack_layer(&self, g: usize, own: &[Item], nesting: &mut Nesting, ends: &[(End, End)], runs: &mut HashMap<usize, Vec<usize>>) -> bool {
        let Some(held) = nesting.get_mut(&g) else { return false };
        let items: Vec<Item> = held.iter().map(|c| if *c == g { Item::Own } else { Item::Group(*c) }).collect();
        if let Some(order) = stacked(&items, ends.iter().map(|((a, _), (z, _))| (*a, *z))) {
            *held = order.into_iter().filter_map(|i| held.get(i).copied()).collect();
            return true;
        }
        let items: Vec<Item> = items.iter().flat_map(|i| if *i == Item::Own { own.to_vec() } else { vec![*i] }).collect();
        let run = |(item, turn): End| if item == Item::Own { Item::Run(turn) } else { item };
        // The layer's own art stays in painting order.
        let own_order = own.iter().copied().zip(own.iter().skip(1).copied());
        let Some(order) = stacked(&items, ends.iter().map(|(a, z)| (run(*a), run(*z))).chain(own_order)) else { return false };
        let mut lens: Vec<usize> = vec![];
        held.clear();
        for item in order.into_iter().filter_map(|i| items.get(i)) {
            match item {
                Item::Run(turn) => {
                    let len = self.0.get(*turn).map_or(0, |t| t.len);
                    match lens.last_mut() {
                        Some(last) if held.last() == Some(&g) => *last += len,
                        _ => {
                            held.push(g);
                            lens.push(len);
                        }
                    }
                }
                Item::Group(c) => held.push(*c),
                Item::Page(_) | Item::Own => {}
            }
        }
        runs.insert(g, lens);
        true
    }

    /// Adds the layers of the pairs of `ends` that are drawn the other way round to `told`.
    fn tell_out_of_order(&self, ends: &[(End, End)], places: &HashMap<Leaf, Place>, told: &mut BTreeMap<usize, Leaf>) {
        let ranked = |turn: usize| self.leaf(turn).and_then(|leaf| Some((places.get(&leaf)?.rank, leaf)));
        for ((_, under), (_, over)) in ends {
            if let (Some(under), Some(over)) = (ranked(*under), ranked(*over))
                && under.0 > over.0
            {
                told.extend([under, over]);
            }
        }
    }
}

/// Does `n` paint something? Hidden art doesn't, nor do a path and type without a fill or stroke that
/// draws, such as the invisible text over a scan, nor a group of nothing else.
fn paints(n: &Node) -> bool {
    if n.draws_nothing() {
        return false;
    }
    let own = n.appearance.paints_members();
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => own,
        NodeKind::Text(t) => own || t.runs.iter().any(|r| r.inline.is_some() || !r.style.fill.is_none() || r.style.has_stroke()),
        NodeKind::Group { children, .. } => own || children.iter().any(|c| paints(c)),
        _ => true,
    }
}

/// Where the art of each layer is.
fn places(slots: &[Slot], nesting: &Nesting, ocgs: &Ocgs) -> HashMap<Leaf, Place> {
    fn enter(g: usize, nesting: &Nesting, ocgs: &Ocgs, path: &mut Vec<Item>, shown: bool, out: &mut HashMap<Leaf, Place>) {
        let shown = shown && ocgs.list.get(g).is_some_and(|o| o.on);
        path.push(Item::Group(g));
        for &c in nesting.get(&g).into_iter().flatten() {
            if c == g {
                let own = path.iter().copied().chain([Item::Own]).collect();
                out.insert(Leaf::Group(g), Place { rank: out.len(), path: own, shown });
            } else {
                enter(c, nesting, ocgs, path, shown, out);
            }
        }
        path.pop();
    }
    let mut out = HashMap::new();
    for slot in slots {
        match slot {
            Slot::Page(l) => {
                out.insert(Leaf::Page(l.id), Place { rank: out.len(), path: vec![Item::Page(l.id)], shown: l.visible });
            }
            Slot::Group(g) => enter(*g, nesting, ocgs, &mut vec![], true, &mut out),
        }
    }
    out
}

/// Adds the pairs of turns of different layers whose `pieces` overlap to `pairs`, each in painting order.
/// `left`: how many comparisons may still be made. `false` when they don't suffice. `may_overlap` tells of
/// two pieces whose boxes overlap whether they count.
fn sweep(mut pieces: Vec<Piece>, left: &mut usize, pairs: &mut HashSet<(usize, usize)>, may_overlap: &mut dyn FnMut(&Piece, &Piece) -> bool) -> bool {
    pieces.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
    // The pieces that reach as far right as the one looked at.
    let mut open: Vec<Piece> = vec![];
    for p in pieces {
        let Some(rest) = left.checked_sub(open.len() + 1) else { return false };
        let mut cost = 0;
        open.retain(|o| {
            let ahead = p.rect.x0 + TOUCH < o.rect.x1;
            let over = o.rect.x0 + TOUCH < p.rect.x1 && o.rect.y0 + TOUCH < p.rect.y1 && p.rect.y0 + TOUCH < o.rect.y1;
            if ahead && over && o.leaf != p.leaf {
                let pair = (o.turn.min(p.turn), o.turn.max(p.turn));
                let new = !pairs.contains(&pair) && may_overlap(o, &p) && pairs.insert(pair);
                cost += if new { PAIR_COST } else { REPEAT_COST };
            }
            ahead
        });
        let Some(rest) = rest.checked_sub(cost) else { return false };
        *left = rest;
        open.push(p);
    }
    true
}

/// The order of `items`, by their index, with the first of each pair of `ends` before the second, and
/// otherwise as they are. `None` when there is none.
fn stacked(items: &[Item], ends: impl Iterator<Item = (Item, Item)>) -> Option<Vec<usize>> {
    let at: HashMap<Item, usize> = items.iter().enumerate().map(|(i, item)| (*item, i)).collect();
    let pairs: HashSet<(usize, usize)> = ends.filter_map(|(a, z)| at.get(&a).copied().zip(at.get(&z).copied())).collect();
    let mut above: Vec<Vec<usize>> = vec![vec![]; items.len()];
    let mut below = vec![0_usize; items.len()];
    for (a, z) in pairs {
        if let (Some(above), Some(below)) = (above.get_mut(a), below.get_mut(z)) {
            above.push(z);
            *below += 1;
        }
    }
    let mut free: BinaryHeap<Reverse<usize>> = below.iter().enumerate().filter(|(_, n)| **n == 0).map(|(i, _)| Reverse(i)).collect();
    let mut order = Vec::with_capacity(items.len());
    while let Some(Reverse(i)) = free.pop() {
        order.push(i);
        for &z in above.get(i).into_iter().flatten() {
            if let Some(n) = below.get_mut(z) {
                *n -= 1;
                if *n == 0 {
                    free.push(Reverse(z));
                }
            }
        }
    }
    (order.len() == items.len()).then_some(order)
}

/// Stacks the document's layers so that the first of each pair of `ends` is below the second. `false`: no
/// order does it.
fn restack_slots(slots: &mut Vec<Slot>, ends: &[(End, End)]) -> bool {
    let item = |s: &Slot| match s {
        Slot::Page(l) => Item::Page(l.id),
        Slot::Group(g) => Item::Group(*g),
    };
    let items: Vec<Item> = slots.iter().map(item).collect();
    let Some(order) = stacked(&items, ends.iter().map(|((a, _), (z, _))| (*a, *z))) else { return false };
    let mut old: Vec<Option<Slot>> = std::mem::take(slots).into_iter().map(Some).collect();
    *slots = order.into_iter().filter_map(|i| old.get_mut(i).and_then(Option::take)).collect();
    true
}

/// `art` in runs of `lens` objects. Without lengths, and past them, it is one run.
fn in_runs(art: Vec<Arc<Node>>, lens: &[usize]) -> VecDeque<Vec<Arc<Node>>> {
    let Some((_, lens)) = lens.split_last() else { return VecDeque::from([art]) };
    let mut art = art.into_iter();
    let mut runs: VecDeque<Vec<Arc<Node>>> = lens.iter().map(|len| art.by_ref().take(*len).collect()).collect();
    runs.push_back(art.collect());
    runs
}

/// The warning that names the layers `told`, from the bottom. Both the names and how many there are come from
/// the file, so the list is cut short.
fn turns_warning(told: &BTreeMap<usize, Leaf>, slots: &[Slot], ocgs: &Ocgs) -> String {
    let pages: HashMap<NodeId, &str> =
        slots.iter().filter_map(|s| if let Slot::Page(l) = s { Some((l.id, l.name.as_deref()?)) } else { None }).collect();
    let name = |leaf: &Leaf| match leaf {
        Leaf::Page(id) => pages.get(id).copied(),
        Leaf::Group(g) => ocgs.list.get(*g).map(|o| o.name.as_str()),
    };
    let all: Vec<&str> = told.values().filter_map(name).collect();
    let n = all.len().saturating_sub(MAX_NAMED);
    // test-lint: allow silent-cut the text ends with how many more names there are
    let shown: Vec<String> = all.iter().take(MAX_NAMED).map(|n| format!("`{}`", n.chars().take(MAX_NAME).collect::<String>())).collect();
    let names = shown.join(", ");
    if n > 0 { format!("{PAINTED_IN_TURNS} {names} and {n} more") } else { format!("{PAINTED_IN_TURNS} {names}") }
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, CharStyle, TextObject};

    use super::*;
    use crate::import_scan::Ocg;

    fn piece(x: f64, width: f64, leaf: usize, turn: usize) -> Piece {
        Piece { rect: Rect::new(x, 0.0, x + width, 10.0), leaf: Leaf::Group(leaf), turn, object: turn }
    }

    /// [`super::sweep`] by boxes alone.
    fn sweep(pieces: Vec<Piece>, left: &mut usize, pairs: &mut HashSet<(usize, usize)>) -> bool {
        super::sweep(pieces, left, pairs, &mut |_, _| true)
    }

    /// The sweep finds the pairs of different layers that overlap, in painting order, and not those
    /// that only touch, also when rounding puts them less than [`TOUCH`] into each other.
    #[test]
    fn the_sweep_pairs_overlapping_art_of_different_layers() {
        let pieces = vec![
            piece(20.0, 10.0, 0, 0),
            piece(0.0, 10.0, 1, 1),
            piece(10.0, 11.0, 2, 2),
            piece(25.0, 10.0, 0, 3),
            piece(35.0 - TOUCH / 2.0, 10.0, 1, 4),
        ];
        let (mut left, mut pairs) = (100, HashSet::new());
        assert!(sweep(pieces, &mut left, &mut pairs));
        assert_eq!(pairs, HashSet::from([(0, 2)]));
    }

    /// A path and type paint with a fill or stroke that draws, and a group with what it holds.
    #[test]
    fn art_without_a_fill_or_stroke_paints_nothing() {
        let black = || Paint::solid(Color::BLACK);
        let path = |look: Appearance| Node::path(NodeId(1), Default::default(), look);
        let text = |fill: Paint, stroke: Paint| {
            let style = CharStyle { fill, stroke, stroke_width: 1.0, ..CharStyle::default() };
            Node::new(NodeId(2), NodeKind::Text(Box::new(TextObject::point(kurbo::Point::ZERO, "a", style))))
        };
        let group = |n: Node| Node::group(NodeId(3), vec![Arc::new(n)]);
        let hidden = |mut n: Node| {
            n.visible = false;
            n
        };
        for (n, want, what) in [
            (path(Appearance::default()), false, "a bare path"),
            (path(Appearance::basic(Paint::None, black(), 0.0)), false, "a stroke without width"),
            (path(Appearance::basic(Paint::None, black(), 1.0)), true, "a stroke"),
            (path(Appearance::basic(black(), Paint::None, 1.0)), true, "a fill"),
            (hidden(path(Appearance::basic(black(), Paint::None, 1.0))), false, "a hidden fill"),
            (text(Paint::None, Paint::None), false, "invisible text"),
            (text(black(), Paint::None), true, "filled text"),
            (text(Paint::None, black()), true, "stroked text"),
            (group(text(Paint::None, Paint::None)), false, "a group of invisible text"),
            (group(text(black(), Paint::None)), true, "a group of filled text"),
        ] {
            assert_eq!(paints(&n), want, "{what}");
        }
    }

    /// The warning cuts long names and names the first layers only, with how many more there are.
    #[test]
    fn the_warning_names_a_few_layers_and_cuts_long_names() {
        let long = "é".repeat(MAX_NAME + 1);
        let mut ocgs = Ocgs::default();
        let ocg = |name: &str| Ocg { name: name.into(), on: true, print: true, locked: false, parent: None };
        ocgs.list.extend([long.as_str(), "B", "C", "D", "E", "F"].map(ocg));
        let told = |n: usize| (0..n).map(|g| (g, Leaf::Group(g))).collect::<BTreeMap<_, _>>();
        let cut = "é".repeat(40);
        assert_eq!(turns_warning(&told(4), &[], &ocgs), format!("{PAINTED_IN_TURNS} `{cut}`, `B`, `C`, `D`"));
        assert_eq!(turns_warning(&told(6), &[], &ocgs), format!("{PAINTED_IN_TURNS} `{cut}`, `B`, `C`, `D` and 2 more"));
    }

    /// Objects next to each other take two comparisons each at most, however many there are, and a limit
    /// stops the sweep of objects that all overlap.
    #[test]
    fn the_sweep_is_bounded() {
        let row: Vec<Piece> = (0..1000).map(|i| piece(i as f64 * 10.0, 10.0, i % 2, i)).collect();
        let (mut left, mut pairs) = (2000, HashSet::new());
        assert!(sweep(row, &mut left, &mut pairs), "a row");
        assert_eq!(pairs.len(), 0);
        let pile: Vec<Piece> = (0..1000).map(|i| piece(0.0, 10.0, i % 2, i)).collect();
        let mut left = 2000;
        assert!(!sweep(pile, &mut left, &mut pairs), "a pile");
        assert!(pairs.len() < 1000, "{}", pairs.len());
    }

    /// The pairs of the last object count too: three comparisons and the cost of the pair.
    #[test]
    fn a_last_pair_past_the_limit_stops_the_sweep() {
        for (limit, suffices) in [(3, false), (2 + PAIR_COST, false), (3 + PAIR_COST, true)] {
            let (mut left, mut pairs) = (limit, HashSet::new());
            let pieces = vec![piece(0.0, 10.0, 0, 0), piece(5.0, 10.0, 1, 1)];
            assert_eq!(sweep(pieces, &mut left, &mut pairs), suffices, "{limit}");
        }
    }

    /// Many overlaps of the same two turns take less of the limit than as many turns do.
    #[test]
    fn overlaps_of_the_same_turns_cost_less() {
        let same: Vec<Piece> = (0..100).map(|i| piece(0.0, 10.0, i % 2, i % 2)).collect();
        let (mut left, mut pairs) = (20_000, HashSet::new());
        assert!(sweep(same, &mut left, &mut pairs));
        assert_eq!(pairs, HashSet::from([(0, 1)]));
        let apart: Vec<Piece> = (0..100).map(|i| piece(0.0, 10.0, i % 2, i)).collect();
        let mut left = 20_000;
        assert!(!sweep(apart, &mut left, &mut pairs));
    }

    /// What has no pairs keeps its order, and pairs that go in a circle have none.
    #[test]
    fn a_stack_keeps_its_order_as_far_as_the_pairs_allow() {
        let items = [0, 1, 2, 3].map(Item::Group);
        let order = |pairs: &[(usize, usize)]| stacked(&items, pairs.iter().map(|(a, z)| (Item::Group(*a), Item::Group(*z))));
        assert_eq!(order(&[]), Some(vec![0, 1, 2, 3]));
        assert_eq!(order(&[(2, 1), (0, 3)]), Some(vec![0, 2, 1, 3]));
        assert_eq!(order(&[(0, 1), (1, 2), (2, 0)]), None);
    }
}
