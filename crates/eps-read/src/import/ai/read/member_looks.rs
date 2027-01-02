//! The drawn looks that live members of a group took the place of, kept until the group's own style
//! is read. Twist, Transform and Free Distort are read on a group only where everything in it moves
//! with them ([`super::ops::moves_with`]). A live stroke, gradient or effect doesn't, but the
//! outlines a member's drawn look holds do: with the look in the member's place, the group is read
//! with its effect where it draws as its own drawn look.

use super::ops::{draws_as_shown, moves_alike, outlines_only, stand_for, strokes};
use super::types::MAX_DEPTH;
use super::{Appearance, AppearanceItem, Arc, BlendMode, HashMap, HashSet, Node, NodeId, NodeKind, Paint};
use crate::import::ai::envelope::{WeighedStroke, show_members};

/// The most work one reading of a file's editing data does to put looks back in groups, all its
/// groups together: one for each object, subpath and point that is looked at, and [`CHECK_WORK`] for
/// each group drawn. Past it a group with a live stroke, gradient or effect in it keeps its drawn
/// look.
pub(crate) const MAX_WORK: usize = 1 << 18;

/// The most work one reading of a file's editing data does to check groups whose own fills and
/// strokes paint live blends, live envelopes or objects with opacity masks against their drawn looks
/// ([`MemberLooks::can_compare`]): [`CHECK_WORK`] for each group, and what [`work`] counts. A group
/// that takes more than what is left keeps its drawn look.
pub(crate) const MAX_PAINT_WORK: usize = 1 << 18;

/// What drawing one group to check it against its drawn look takes from [`MAX_WORK`] or
/// [`MAX_PAINT_WORK`], apart from the objects, subpaths and points of both.
const CHECK_WORK: usize = 1 << 10;

/// See the [module](self).
#[derive(Debug)]
pub(super) struct MemberLooks {
    /// The looks, by the id of the object each was the look of.
    looks: HashMap<NodeId, Arc<Node>>,
    /// The looks that were put back in a group.
    put: HashSet<NodeId>,
    /// How much of [`MAX_WORK`] is left.
    pub(super) left: usize,
    /// How much of [`MAX_PAINT_WORK`] is left.
    pub(super) paint_left: usize,
}

/// What a group's effects, which move its outline, are read over.
#[derive(Clone, Copy, Debug)]
pub(super) struct Moves {
    /// A live stroke: a member that keeps the group from being read by its stroke alone stays live.
    pub(super) strokes: bool,
    /// The outlines of what a stroke draws, in the stroke's place: not a Free Distort that does
    /// more than shift the box, nor a Transform that leaves a stroke's width as it is or scales one
    /// way more than the other.
    pub(super) stroke_outlines: bool,
}

/// A group with drawn looks back in place of members read live.
#[derive(Debug)]
pub(super) struct PutBack {
    pub(super) group: Node,
    /// The same with nothing in those looks painted, when any of them shows.
    bare: Option<Node>,
    /// Those looks.
    put: HashSet<NodeId>,
}

impl PutBack {
    /// What the differences of the group with `appearance` from its drawn look are weighed against:
    /// the pixels where the looks put back show, so that the group's other members don't hide a
    /// look that the effect draws unlike the file. The looks are at half their opacity here, so that
    /// ones too faint for their edges to be compared don't show. `None` when all of the looks are
    /// hidden. `hidden`: is the group hidden, so that it is compared with everything in it shown?
    pub(super) fn weighed(&self, appearance: &Appearance, hidden: bool) -> Option<WeighedStroke> {
        let shown = |n: &Node| {
            let mut n = n.clone();
            n.appearance = appearance.clone().into();
            (n.visible, n.opacity, n.blend) = (true, 1.0, BlendMode::Normal);
            if hidden {
                show_members(&mut n);
            }
            n
        };
        // An outline has no width to be told apart in the comparison.
        self.bare.as_ref().map(|bare| {
            let mut with = shown(&self.group);
            fade(&mut with, &self.put);
            WeighedStroke { with, without: shown(bare), least: f64::INFINITY }
        })
    }
}

/// The looks [`MemberLooks::put_back`] has put back, and whether one of them shows.
#[derive(Default)]
struct Found {
    put: HashSet<NodeId>,
    shows: bool,
}

impl MemberLooks {
    pub(super) fn new(left: usize) -> Self {
        Self { looks: HashMap::new(), put: HashSet::new(), left, paint_left: MAX_PAINT_WORK }
    }

    /// `object` came in in place of `look`: keep the look when `object` has a stroke, gradient,
    /// pattern or effect that would keep a group around it from being read with an effect that
    /// moves its outline.
    pub(super) fn keep(&mut self, object: &Node, look: Node) {
        let holds_back = |i: &AppearanceItem| {
            (!i.is_fill() && !i.paint().is_none()) || !i.effects().is_empty() || matches!(i.paint(), Paint::Gradient(_) | Paint::Pattern { .. })
        };
        if self.left > 0 && outlines_only(object) && (!object.appearance.effects.is_empty() || object.appearance.items.iter().any(holds_back)) {
            self.looks.insert(object.id, Arc::new(look));
        }
    }

    /// The object around the members whose looks are kept has been read: the looks go, and the room
    /// they took, which clearing the maps would go over again for each later object.
    pub(super) fn clear(&mut self) {
        if !self.looks.is_empty() {
            (self.looks, self.put) = (HashMap::new(), HashSet::new());
        }
    }

    /// How many objects in `n` are looks put back in the place of members read live.
    pub(super) fn put_in(&self, n: &Node) -> usize {
        if self.put.is_empty() {
            return 0;
        }
        n.children().into_iter().flatten().map(|c| usize::from(self.put.contains(&c.id)) + self.put_in(c)).sum()
    }

    /// Is a look kept, and work left to put it back?
    pub(super) fn can_put_back(&self) -> bool {
        !self.looks.is_empty() && self.left > 0
    }

    /// `group`, whose effects move its outline as `moves` says, with the look of each member in it
    /// that keeps it from being read back in the member's place. `hidden`: is the group hidden, so
    /// that nothing tells which of its members show? `None` when there is no such member with a look
    /// kept, when a look isn't outlines that move with the group (it is an image, it has a gradient,
    /// it draws nothing), and once no work is left.
    pub(super) fn put_back(&mut self, group: &Node, moves: Moves, hidden: bool) -> Option<PutBack> {
        if !self.can_put_back() {
            return None;
        }
        let mut found = Found { put: HashSet::new(), shows: hidden };
        let (group, bare) = self.members(group, 0, moves, true, &mut found)?;
        (!found.put.is_empty() && self.measure(&group, 0)).then(|| PutBack { group, bare: found.shows.then_some(bare), put: found.put })
    }

    /// Is there work left to draw a group that was put back against `look`, its drawn look, which
    /// has outlines and strokes in solid colors only?
    pub(super) fn can_check(&mut self, look: &Node) -> bool {
        self.spend(CHECK_WORK) && self.measure(look, 0) && moves_alike(look, 0)
    }

    /// Take from [`MAX_PAINT_WORK`] what drawing `group`, whose own fills and strokes paint blends,
    /// envelopes or objects with opacity masks, against `look`, its drawn look, takes. False, with
    /// nothing taken, when less is left.
    pub(super) fn can_compare(&mut self, group: &Node, look: &Node) -> bool {
        let most = self.paint_left;
        let work = work(group, 0, most).saturating_add(work(look, 0, most)).saturating_add(CHECK_WORK);
        let left = most.checked_sub(work);
        self.paint_left = left.unwrap_or(most);
        left.is_some()
    }

    /// Group `n` with looks put back in it, and the same with nothing in them painted. `shown`: do
    /// the containers around its members show?
    fn members(&mut self, n: &Node, depth: usize, moves: Moves, shown: bool, found: &mut Found) -> Option<(Node, Node)> {
        let (mut painted, mut bare) = (vec![], vec![]);
        for c in n.children().into_iter().flatten() {
            let (p, b) = self.member(c, depth + 1, moves, shown && c.visible, found)?;
            painted.push(p);
            bare.push(b);
        }
        let with = |children: Vec<Arc<Node>>| {
            let mut n = n.clone();
            *n.children_mut()? = children;
            Some(n)
        };
        Some((with(painted)?, with(bare)?))
    }

    /// [`Self::members`] for one of the members: its look when that is kept and the member doesn't
    /// move with the group, else itself, with the looks of its own members put back when it is a
    /// group.
    fn member(&mut self, n: &Arc<Node>, depth: usize, moves: Moves, shown: bool, found: &mut Found) -> Option<(Arc<Node>, Arc<Node>)> {
        if depth > MAX_DEPTH || !self.spend(1) {
            return None;
        }
        if let Some(look) = self.looks.get(&n.id).cloned() {
            if !self.measure(n, depth) {
                return None;
            }
            let stroked = strokes(n, depth);
            if moves_alike(n, depth) && (moves.strokes || !stroked) {
                return Some((n.clone(), n.clone()));
            }
            if (!moves.stroke_outlines && draws_stroke(n))
                || !self.measure(&look, depth)
                || !moves_alike(&look, depth)
                || (!moves.strokes && strokes(&look, depth))
                || !draws_as_shown(&look, &HashSet::new())
            {
                return None;
            }
            found.put.insert(look.id);
            found.shows |= shown;
            let mut look = Node::clone(&look);
            if !look.visible {
                show_members(&mut look);
            }
            (look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape) =
                (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape);
            stand_for(&mut look, n);
            self.put.insert(look.id);
            let mut bare = look.clone();
            unpaint(&mut bare);
            return Some((Arc::new(look), Arc::new(bare)));
        }
        let before = found.put.len();
        if matches!(n.kind, NodeKind::Group { .. }) {
            let (painted, bare) = self.members(n, depth, moves, shown, found)?;
            if found.put.len() > before {
                return Some((Arc::new(painted), Arc::new(bare)));
            }
        }
        Some((n.clone(), n.clone()))
    }

    /// Take `n` and everything in it, `depth` deep already, from the work left: one for each object,
    /// subpath and point. False when there is less left (none is, then) or it is nested past
    /// [`MAX_DEPTH`].
    fn measure(&mut self, n: &Node, depth: usize) -> bool {
        let points = match &n.kind {
            NodeKind::Path { path, .. } => path.subpaths.iter().map(|s| s.anchors.len().saturating_add(1)).sum(),
            _ => 0,
        };
        depth <= MAX_DEPTH && self.spend(points + 1) && n.children().into_iter().flatten().all(|c| self.measure(c, depth + 1))
    }

    /// Take `work` from what is left; when there is less, none is left.
    fn spend(&mut self, work: usize) -> bool {
        let left = self.left.checked_sub(work);
        self.left = left.unwrap_or(0);
        left.is_some()
    }
}

/// The work of drawing `n` and everything in it, `depth` deep already: one for each object, subpath
/// and point, the art of opacity masks included; for a live blend, its key objects once more for each
/// step it makes, and for a live envelope its contents [`BENT`] times. It stops counting past `most`,
/// and is `usize::MAX` for one nested past [`MAX_DEPTH`].
fn work(n: &Node, depth: usize, most: usize) -> usize {
    if depth > MAX_DEPTH {
        return usize::MAX;
    }
    let mut total: usize = match &n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().map(|s| s.anchors.len().saturating_add(1)).sum::<usize>().saturating_add(1),
        _ => 1,
    };
    let mask = n.extras().mask.as_ref().map(|m| &m.art);
    for c in n.children().into_iter().flatten().chain(mask) {
        if total > most {
            return total;
        }
        total = total.saturating_add(work(c, depth + 1, most));
    }
    match n.kind {
        NodeKind::Blend { .. } if total <= most => total.saturating_mul(vectorcraft_doc::blend::blend_steps_made(n).saturating_add(1)),
        NodeKind::Envelope { .. } => total.saturating_mul(BENT),
        _ => total,
    }
}

/// How many times as much work as its contents a live envelope takes to draw, about: VectorCraft's
/// own number.
const BENT: usize = 16;

/// Does `n` or anything in it have a stroke that paints and isn't turned off, so that its drawn look
/// can hold the stroke's outlines?
fn draws_stroke(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| !i.is_fill() && i.visible() && !i.paint().is_none())
        || n.children().into_iter().flatten().any(|c| draws_stroke(c))
}

/// Halve the opacity of the objects `put` in `n`, at any depth.
fn fade(n: &mut Node, put: &HashSet<NodeId>) {
    for c in n.children_mut().into_iter().flatten() {
        let c = Arc::make_mut(c);
        if put.contains(&c.id) {
            c.opacity /= 2.0;
        } else {
            fade(c, put);
        }
    }
}

/// Nothing in `n` paints any more; its outlines stay.
fn unpaint(n: &mut Node) {
    n.appearance = Appearance::default().into();
    for c in n.children_mut().into_iter().flatten() {
        unpaint(Arc::make_mut(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{FillLayer, StrokeLayer};

    /// Twist, or a Transform that scales strokes as it scales the rest.
    const OUTLINES: Moves = Moves { strokes: false, stroke_outlines: true };

    /// A square with `id`, painted by `item`.
    fn square(id: u64, item: AppearanceItem) -> Node {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        Node::path(NodeId(id), path, Appearance { items: vec![item], ..Appearance::default() })
    }

    fn filled(id: u64) -> Node {
        square(id, AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))))
    }

    fn stroked(id: u64) -> Node {
        square(id, AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)))
    }

    /// The look of an object: a group of one filled square.
    fn look(id: u64) -> Node {
        Node::group(NodeId(id), vec![Arc::new(filled(id + 1))])
    }

    fn ids(n: &Node) -> Vec<u64> {
        n.children().into_iter().flatten().map(|c| c.id.0).collect()
    }

    #[test]
    fn a_look_goes_back_in_its_members_place_at_any_depth() {
        let mut looks = MemberLooks::new(MAX_WORK);
        let mut member = stroked(1);
        (member.name, member.locked, member.opacity) = (Some("Line".into()), true, 0.5);
        looks.keep(&member, look(10));
        // A filled square moves with the group as it is: its look isn't kept.
        looks.keep(&filled(2), look(20));
        let inner = Node::group(NodeId(3), vec![Arc::new(member)]);
        let group = Node::group(NodeId(4), vec![Arc::new(filled(2)), Arc::new(inner)]);
        let put_back = looks.put_back(&group, OUTLINES, false).expect("a group");
        assert_eq!((put_back.group.id, ids(&put_back.group)), (NodeId(4), vec![2, 3]));
        assert_eq!((looks.put_in(&put_back.group), looks.put_in(&group)), (1, 0));
        let line = &put_back.group.children().unwrap()[1].children().unwrap()[0];
        assert_eq!((line.id, line.name.as_deref(), line.locked, line.opacity), (NodeId(10), Some("Line"), true, 0.5));
        assert!(!strokes(&put_back.group, 0));
        // The differences are weighed against it at half its opacity, the other member as it is.
        let weighed = put_back.weighed(&Appearance::default(), false).expect("the look shows");
        let [other, inner] = weighed.with.children().unwrap().as_slice() else { panic!("{:#?}", weighed.with) };
        assert_eq!((other.opacity, inner.opacity, inner.children().unwrap()[0].opacity), (1.0, 1.0, 0.25));
        // Without its paint, the look keeps its outline.
        let bare = put_back.bare.expect("the look shows");
        let line = &bare.children().unwrap()[1].children().unwrap()[0];
        assert!(!draws_as_shown(line, &HashSet::new()));
        assert_eq!(line.geometric_bounds(), look(10).geometric_bounds());
        assert_eq!(ids(&group), [2, 3], "the group itself is as it was");
        assert!(strokes(&group, 0));
    }

    #[test]
    fn a_look_that_does_not_move_with_the_group_is_not_put_back() {
        let group = Node::group(NodeId(4), vec![Arc::new(stroked(1))]);
        // A look with a stroke in it, and one that draws nothing.
        for look in [Node::group(NodeId(10), vec![Arc::new(stroked(11))]), Node::group(NodeId(10), vec![])] {
            let mut looks = MemberLooks::new(MAX_WORK);
            looks.keep(&stroked(1), look.clone());
            assert!(looks.put_back(&group, OUTLINES, false).is_none(), "{look:?}");
        }
        // No look is kept for anything in the group.
        let mut looks = MemberLooks::new(MAX_WORK);
        looks.keep(&stroked(1), look(10));
        assert!(looks.put_back(&Node::group(NodeId(4), vec![Arc::new(stroked(2))]), OUTLINES, false).is_none());
        // The effect leaves a stroke's width as it is.
        assert!(looks.put_back(&group, Moves { stroke_outlines: false, ..OUTLINES }, false).is_none());
        assert!(looks.put_back(&group, OUTLINES, false).is_some());
        // A stroke that is turned off has no outlines in the look.
        let AppearanceItem::Stroke(line) = stroked(1).appearance.items[0].clone() else { panic!("a stroke") };
        let off = square(1, AppearanceItem::Stroke(StrokeLayer { visible: false, ..line }));
        let unstroked = Node::group(NodeId(4), vec![Arc::new(off)]);
        assert!(looks.put_back(&unstroked, Moves { stroke_outlines: false, ..OUTLINES }, false).is_some());
        // The object around them was read.
        looks.clear();
        assert!(looks.put_back(&group, OUTLINES, false).is_none());
    }

    /// Under an effect read over live strokes, only the member that keeps the group from being read
    /// for another reason goes.
    #[test]
    fn a_member_that_moves_with_the_group_stays_live() {
        let mut glowing = stroked(1);
        let params = serde_json::json!({"radius": 2.0});
        glowing.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.outerGlow".into(), params, visible: true });
        let mut looks = MemberLooks::new(MAX_WORK);
        looks.keep(&glowing, look(10));
        looks.keep(&stroked(2), Node::group(NodeId(20), vec![Arc::new(stroked(21))]));
        let group = Node::group(NodeId(4), vec![Arc::new(glowing), Arc::new(stroked(2))]);
        let put_back = looks.put_back(&group, Moves { strokes: true, stroke_outlines: true }, false).expect("a group");
        assert_eq!(ids(&put_back.group), [10, 2]);
        assert!(strokes(&put_back.group.children().unwrap()[1], 0));
    }

    #[test]
    fn all_groups_take_their_work_from_one_total() {
        // GUARDS: a limit for each group let a file with many groups do as much work as it likes.
        let group = Node::group(NodeId(4), vec![Arc::new(stroked(1))]);
        let all = |looks: &mut MemberLooks| {
            looks.keep(&stroked(1), look(10));
            looks.put_back(&group, OUTLINES, false).is_some() && looks.can_check(&look(30))
        };
        let mut looks = MemberLooks::new(MAX_WORK);
        assert!(all(&mut looks));
        let one = MAX_WORK - looks.left;
        // The member (once found, then an object, a subpath and four points), its look (an object
        // more), the group with the look in it (two more), the check and the group's own look.
        assert_eq!(one, 1 + 6 + 7 + 8 + CHECK_WORK + 7);
        let mut looks = MemberLooks::new(3 * one + one / 2);
        let read: Vec<bool> = (0..6).map(|_| all(&mut looks)).collect();
        assert_eq!(read, [true, true, true, false, false, false]);
        assert_eq!(looks.left, 0, "what is too large for the rest takes the rest");
    }
}
