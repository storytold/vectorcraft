//! Compound paths whose parts each came in with an appearance in place of a drawn look. The compound
//! path paints all its parts with one appearance ([`Reader::compound`]), so it is compared with the
//! parts' looks together, as an object with a look of its own is.
//!
//! That a compound path has one paint and one style for all its paths, and holes where they overlap, is
//! public documentation
//! (<https://web.archive.org/web/20220911143322/https://helpx.adobe.com/pdf/cs6/illustrator_reference.pdf>,
//! About compound paths). Which parts' looks count as the look of the whole ([`draw_together`]) is
//! VectorCraft's own rule.

use vectorcraft_doc::StrokeAlign;

use super::containers::{NO_TRANSPARENCY, look_of, take_transparency};
use super::ops::{holds_row_copies, look_alike, path_rule, take_checks, varied_stroke};
use super::types::{GState, PartState};
use super::{Appearance, AppearanceItem, Arc, BlendMode, HashSet, Knockout, Node, NodeId, NodeKind, Paint, Reader, Rect, StrokeLayer};
use crate::import::ai::envelope::{Shared, Spent, aligns_dashes, copies_rows, take_place};
use crate::import::ai::transform_copies;

/// The most paths in the drawn look of one part that are compared in pairs ([`paths_by_paint`]).
const MAX_PATHS_COMPARED: usize = 256;

/// The drawn look of a part of a compound path on the layers, kept until that compound path ends.
#[derive(Debug)]
pub(super) struct PartLook {
    /// The look, as it can take the part's place.
    pub(super) look: Node,
    /// Its entries in [`Reader::restyled`], and those of the parts whose looks it holds.
    pub(super) boxes: Vec<(NodeId, Rect)>,
}

/// The drawn look of a compound path: those of all its parts.
#[derive(Debug)]
pub(super) struct WholeLook {
    looks: Vec<Arc<Node>>,
    /// The parts' entries in [`Reader::restyled`].
    boxes: Vec<(NodeId, Rect)>,
    /// Do no two of the looks reach into each other's box?
    apart: bool,
}

/// A compound path in an opacity mask that its parts' looks took the place of: those looks' group, and what
/// the compound path has that the group doesn't.
#[derive(Debug)]
pub(super) struct Replaced {
    group: NodeId,
    kind: NodeKind,
    appearance: vectorcraft_doc::Shared<Appearance>,
    transparency: PartState,
    visible: bool,
    locked: bool,
    knockout: Knockout,
    /// How many of [`Reader::drawn_looks`] go when the compound path is back.
    counted: usize,
}

impl Replaced {
    fn new(group: NodeId, n: Node, counted: usize) -> Self {
        let transparency = look_of(&n);
        Self { group, kind: n.kind, appearance: n.appearance, transparency, visible: n.visible, locked: n.locked, knockout: n.knockout, counted }
    }
}

/// What a compound path with the drawn look of a part in that part's place comes in as.
#[derive(Debug)]
pub(super) struct DrawnParts {
    /// The compound path or group in the original compound path's place.
    pub(super) node: Node,
    /// How many live parts are their drawn looks in it.
    looks: usize,
}

impl Reader<'_> {
    /// `kids`, the members of a compound path that ends, as they are drawn, or `None` when none of them is a
    /// drawn look in the place of a part ([`Reader::drawn_parts`]), itself or in plain groups. The compound path's
    /// one appearance is that of a live part, whose effects would reshape the drawn parts again, so each live part
    /// with a look kept is that look here. Paths that paint alike are one compound path, and where each part has the
    /// same paints in turn there is one for each paint ([`paths_by_paint`]). Other parts stay apart, in a group.
    /// `hidden`: the compound path is on `%_` lines, as in an opacity mask.
    pub(super) fn parts_beside_drawn(&mut self, kids: &[Node], gs: &GState, hidden: bool) -> Option<DrawnParts> {
        if !kids.iter().any(|k| self.holds_drawn_part(k)) {
            return None;
        }
        let mut count = 0;
        let looks: Vec<Node> = kids.iter().map(|k| self.with_kept_looks(k.clone(), &mut count)).collect();
        self.drawn_looks += count;
        let mut made = match paths_by_paint(&self.parts_in(&looks), &self.drawn_parts, !gs.hidden) {
            Some(paints) => self.merge_painted_parts(&looks, paints, gs, hidden),
            None => self.grouped_parts(looks, gs, hidden),
        };
        let one = if made.len() == 1 { made.pop() } else { None };
        let node = if let Some(mut one) = one {
            one.visible &= !gs.hidden;
            one.locked |= gs.locked;
            one
        } else {
            let children = made.into_iter().map(Arc::new).collect();
            self.new_node(NodeKind::Group { children, clip: false }, gs)
        };
        self.keep_part_states(&node);
        if self.in_compound() {
            self.drawn_parts.insert(node.id);
        }
        Some(DrawnParts { node, looks: count })
    }

    /// Keep the drawn looks and the plain groups that hold them. At each level, the other members that can be one
    /// compound path for each paint go in the place of the last such member.
    fn grouped_parts(&mut self, mut looks: Vec<Node>, gs: &GState, hidden: bool) -> Vec<Node> {
        for look in &mut looks {
            if !self.drawn_parts.contains(&look.id)
                && let NodeKind::Group { children, clip: false } = &mut look.kind
                && children.iter().any(|c| self.holds_drawn_part(c))
            {
                let members = std::mem::take(children).into_iter().map(Arc::unwrap_or_clone).collect();
                *children = self.grouped_parts(members, gs, hidden).into_iter().map(Arc::new).collect();
            }
        }
        let (positions, parts): (Vec<_>, Vec<_>) =
            looks.iter().enumerate().filter(|(_, n)| !self.holds_drawn_part(n)).map(|(i, n)| (i, n.clone())).unzip();
        if parts.len() < 2 {
            return looks;
        }
        let Some(paints) = paths_by_paint(&parts, &self.drawn_parts, !gs.hidden) else { return looks };
        let mut compounds = self.merge_painted_parts(&parts, paints, gs, hidden);
        let mut positions = positions.into_iter().peekable();
        let mut members = Vec::new();
        for (i, look) in looks.into_iter().enumerate() {
            if positions.next_if_eq(&i).is_none() {
                members.push(look);
            } else if positions.peek().is_none() {
                members.append(&mut compounds);
            }
        }
        members
    }

    /// The compound paths of the parts, one for each paint. A path taken out of a nested compound path keeps the
    /// source of the paint it gets from that compound path.
    fn merge_painted_parts(&mut self, parts: &[Node], paints: Vec<Vec<Node>>, gs: &GState, hidden: bool) -> Vec<Node> {
        fn note_nested(reader: &mut Reader<'_>, n: &Node) {
            match &n.kind {
                NodeKind::Group { children, clip: false } => children.iter().for_each(|c| note_nested(reader, c)),
                NodeKind::Compound { children, .. } => children.iter().for_each(|c| reader.note_nested_paint(n, c)),
                _ => {}
            }
        }
        self.note_ungrouped(parts);
        for part in parts {
            note_nested(self, part);
        }
        paints.into_iter().filter_map(|paths| self.compound(paths, gs, hidden)).collect()
    }

    /// `looks`, or the members of the one plain group of paths that holds them all, with that group's transparency and
    /// state. A drawn look in the place of one part stays as it is.
    fn parts_in(&self, looks: &[Node]) -> Vec<Node> {
        let mut parts = looks.to_vec();
        while let [only] = parts.as_slice()
            && !self.drawn_parts.contains(&only.id)
            && let NodeKind::Group { children, clip: false } = &only.kind
            && plain_paths(only, &self.drawn_parts).is_some()
        {
            let member = |c: &Arc<Node>| {
                let mut c = (**c).clone();
                take_transparency(&mut c, look_of(only));
                c.visible &= only.visible;
                c
            };
            parts = children.iter().map(member).collect();
        }
        parts
    }

    /// Is `n` a drawn look in the place of a part of a compound path, or does it hold one in plain groups?
    fn holds_drawn_part(&self, n: &Node) -> bool {
        let held = || match &n.kind {
            NodeKind::Group { children, clip: false } => children.iter().any(|c| self.holds_drawn_part(c)),
            _ => false,
        };
        self.drawn_parts.contains(&n.id) || held()
    }

    /// `n` with the drawn looks kept for it, or for the objects in it where it is a plain group, in their places. Adds
    /// each look to the count in `taken` and drops the replaced part from the page comparison.
    fn with_kept_looks(&mut self, mut n: Node, taken: &mut usize) -> Node {
        let masked = self.masked_looks.remove(&n.id).map(|look| PartLook { look, boxes: vec![] });
        if let Some(PartLook { mut look, boxes }) = masked.or_else(|| self.part_looks.remove(&n.id)) {
            take_place(&mut look, &n, &self.alpha_masked);
            self.drawn_parts.insert(look.id);
            self.forget_restyled(&boxes);
            self.restyled.retain(|(id, _)| *id != n.id);
            *taken += 1;
            return look;
        }
        if let NodeKind::Group { children, clip: false } = &mut n.kind {
            let held = std::mem::take(children);
            *children = held.into_iter().map(|c| Arc::new(self.with_kept_looks(Arc::unwrap_or_clone(c), taken))).collect();
        }
        n
    }

    /// `drawn` in the place of compound path `n` in an opacity mask, until a marker says that the compound path has a
    /// drawn look of its own ([`Self::put_compound_back`]).
    pub(super) fn drawn_for_now(&mut self, drawn: DrawnParts, n: Node) -> Node {
        let DrawnParts { node, looks } = drawn;
        self.replaced_compound = Some(Replaced::new(node.id, n, looks));
        node
    }

    /// The page draws the looks with these entries, `boxes`, so its comparison counts what is there. Other objects can have
    /// the same boxes.
    fn forget_restyled(&mut self, boxes: &[(NodeId, Rect)]) {
        for entry in boxes {
            if let Some(at) = self.restyled.iter().rposition(|e| e == entry) {
                self.restyled.remove(at);
            }
        }
    }

    /// Take the drawn looks kept for `parts`, the parts of a compound path that ends, in opacity masks
    /// ([`Reader::masked_looks`]) or on the layers ([`Reader::part_looks`]): the compound path paints them,
    /// so none has a look of its own any more. Returns the compound path's look, or `None` when a part has
    /// none kept or the looks together aren't what one path draws ([`draw_together`]). Each look kept took a
    /// check, so there are few enough to compare their boxes in pairs.
    pub(super) fn take_parts_look(&mut self, parts: &[&Node]) -> Option<WholeLook> {
        let (mut looks, mut boxes) = (vec![], vec![]);
        for part in parts {
            if let Some(look) = self.masked_looks.remove(&part.id) {
                looks.push(look);
            } else if let Some(kept) = self.part_looks.remove(&part.id) {
                looks.push(kept.look);
                boxes.extend(kept.boxes);
            }
        }
        if looks.len() != parts.len() {
            return None;
        }
        let apart = boxes_apart(&looks);
        if !draw_together(parts, apart) {
            return None;
        }
        for (look, part) in looks.iter_mut().zip(parts) {
            // It is the part's object, with the part's name and attributes.
            take_place(look, part, &self.alpha_masked);
            (look.visible, look.locked, look.opacity, look.blend, look.knockout_shape) = (true, false, 1.0, BlendMode::Normal, false);
        }
        Some(WholeLook { looks: looks.into_iter().map(Arc::new).collect(), boxes, apart })
    }

    /// Compound path `n`, whose drawn look is `whole`, or that look in its place where the two don't draw
    /// alike or no check is left to tell, as for other objects. One that clips (`clipping`) stays. In an
    /// opacity mask its look is kept, for the comparison with the page
    /// ([`crate::import::ai::envelope::WarpedType::settle_masked`]). A part of another compound path isn't
    /// compared before that one ends.
    pub(super) fn compound_or_look(&mut self, n: Node, whole: WholeLook, clipping: bool) -> Node {
        let WholeLook { looks, boxes, apart } = whole;
        let mut look = Node::group(self.doc.alloc_id(), looks);
        let part = self.in_compound();
        if part || clipping || self.draws_as_parts(&n, &look, apart) {
            if self.subreader_depth == 0 && self.in_mask() {
                self.masked_looks.insert(n.id, look);
            } else if part {
                self.part_looks.insert(n.id, PartLook { look, boxes });
            }
            return n;
        }
        take_place(&mut look, &n, &self.alpha_masked);
        self.forget_restyled(&boxes);
        self.drawn_looks += 1;
        self.replaced_compound = self.in_mask().then(|| Replaced::new(look.id, n, 1));
        look
    }

    /// Where a marker says that the last object has a drawn look of its own before it (`marked`) and the looks
    /// of its parts took its place, the object is the compound path again: in an opacity mask only that marker
    /// tells which objects have one, and it comes after the compound path. With type beside its paths, the
    /// object is the group that holds both ([`Reader::compound_groups`]).
    pub(super) fn put_compound_back(&mut self, marked: bool) {
        let Some(group) = self.replaced_compound.as_ref().map(|r| r.group).filter(|_| marked) else { return };
        let Some([.., _, object]) = self.frames.last_mut().map(|f| f.children.as_mut_slice()) else { return };
        let paths = if object.id == group {
            Some(object)
        } else if self.compound_groups.contains(&object.id) {
            object.children_mut().and_then(|c| c.iter_mut().find(|c| c.id == group)).map(Arc::make_mut)
        } else {
            None
        };
        if let Some(paths) = paths
            && let Some(replaced) = self.replaced_compound.take()
        {
            (paths.kind, paths.appearance) = (replaced.kind, replaced.appearance);
            (paths.opacity, paths.blend, paths.isolate, paths.knockout_shape) = replaced.transparency;
            (paths.visible, paths.locked, paths.knockout) = (replaced.visible, replaced.locked, replaced.knockout);
            // It is no drawn look for a compound path around it.
            self.drawn_parts.remove(&group);
            self.drawn_looks = self.drawn_looks.saturating_sub(replaced.counted);
        }
    }

    /// Does compound path `n` draw as `look`, the drawn looks of its parts, which don't reach into each other's
    /// boxes when `apart`? Each part that `n` paints in another way than the part was compared with is compared
    /// by itself, so that a large part's paint doesn't hide what a small one differs by, and its look has to
    /// hold the copies of the Transforms on the fills and strokes. All are then compared
    /// together, unless `n` paints each part as it paints the part alone ([`by_part`]).
    fn draws_as_parts(&mut self, n: &Node, look: &Node, apart: bool) -> bool {
        let (Some(parts), Some(looks)) = (n.children(), look.children()) else { return false };
        for (part, look) in parts.iter().zip(looks) {
            let compared = matches!(part.kind, NodeKind::Path { .. }) && part.appearance == n.appearance && path_rule(part) == path_rule(n);
            if compared {
                continue;
            }
            let part = painted_by(part, n);
            let copies = ((&self.hidden_ids, &self.kept_type), (&self.own_states, &self.joined_hidden));
            if !holds_row_copies(&part, &part.appearance, (look, true), copies) || !self.painted_as_look(&part, look, true) {
                return false;
            }
        }
        parts.len() == 1 || by_part(&n.appearance, apart) || self.painted_as_look(n, look, false)
    }

    /// Does `n` draw as `look`, with its variable-width stroke, if it has one, wide enough to tell when `widths`?
    /// Takes the checks that an object with its appearance takes ([`take_checks`]), and what geometry effects make
    /// for the comparison, and doesn't when they aren't left.
    fn painted_as_look(&mut self, n: &Node, look: &Node, widths: bool) -> bool {
        let varied = varied_stroke(n, &n.appearance);
        let shows_widths = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.profile.is_some());
        if widths && varied.is_none() && n.appearance.items.iter().any(shows_widths) {
            return false;
        }
        let copied = transform_copies(&n.appearance) > 0 || copies_rows(&n.appearance);
        let stroked = varied.is_some() || aligns_dashes(&n.appearance) || !copied;
        if !take_checks(n, &n.appearance, stroked, &mut self.dash_checks, &mut self.copy_checks) {
            return false;
        }
        let layer = self.doc.alloc_id();
        let shared = Shared { patterns: &self.doc.patterns, images: &self.doc.images, brushes: &[], ppi: self.styles_ppi };
        // Its copies on `%_` lines are out of the look already.
        let (ids, states) = ((&self.hidden_ids, &self.kept_type), (&self.own_states, &self.joined_hidden));
        let mut spent = Spent::with_work(self.envelope_spent.work);
        let alike = look_alike(n, &n.appearance, look, varied.as_ref(), ids, states, true, layer, &shared, &[], &mut spent);
        self.envelope_spent.work = spent.work;
        alike
    }
}

/// The paths that `parts`, the members of a compound path, draw, by the compound path that paints them: one for all where
/// those that paint do it alike, with one fill rule. Where several parts each have the same
/// paints in turn, such as a fill and a stroke, there is one for each paint. `None` when the paints differ in another way,
/// or when one compound path can't take the place of all the paths: not all are as `visible` as it, or something else is
/// among them ([`plain_paths`]). `drawn`: the parts that are drawn looks ([`Reader::drawn_parts`]).
fn paths_by_paint(parts: &[Node], drawn: &HashSet<NodeId>, visible: bool) -> Option<Vec<Vec<Node>>> {
    let parts: Vec<Vec<Node>> = parts.iter().map(|p| plain_paths(p, drawn)).collect::<Option<_>>()?;
    // One compound path has one fill rule too.
    let alike = |a: &Node, b: &Node| a.appearance == b.appearance && look_of(a) == look_of(b) && path_rule(a) == path_rule(b);
    let paints = |p: &&Node| !p.appearance.items.is_empty();
    if parts.iter().flatten().any(|p| p.visible != visible) {
        return None;
    }
    let first = parts.iter().flatten().find(paints)?;
    if parts.iter().flatten().filter(paints).all(|p| alike(p, first)) {
        // Paths that one part draws over each other, such as copies, can cut holes in each other as one path.
        let apart = |part: &Vec<Node>| part.len() < 2 || (part.len() <= MAX_PATHS_COMPARED && boxes_apart(part));
        return parts.iter().all(apart).then(|| vec![parts.into_iter().flatten().flat_map(subpaths).collect()]);
    }
    let [in_turn, others @ ..] = parts.as_slice() else { return None };
    let same = |part: &Vec<Node>| part.len() == in_turn.len() && part.iter().zip(in_turn).all(|(a, b)| alike(a, b));
    // A transparency over a fill and a stroke together isn't that of each.
    if others.is_empty() || !others.iter().all(same) || in_turn.iter().any(|p| look_of(p) != NO_TRANSPARENCY) {
        return None;
    }
    let mut paints = vec![vec![]; in_turn.len()];
    for part in parts {
        paints.iter_mut().zip(part).for_each(|(paths, p)| paths.extend(subpaths(p)));
    }
    Some(paints)
}

/// The paths and compound paths in `n`, one of these or a plain group of them at any depth, with the transparency and
/// state of the groups. A drawn look among `drawn` paints nothing with a path without paint, so it has none here. `None`
/// when `n` holds anything else, or has effects, an opacity mask, a perspective plane or a knockout setting, which one
/// compound path of several members doesn't keep apart. An isolated group whose paths blend holds that too: outside it
/// they would blend with what is under the group.
fn plain_paths(n: &Node, drawn: &HashSet<NodeId>) -> Option<Vec<Node>> {
    let plain = |n: &Node| {
        n.appearance.effects.is_empty()
            && n.appearance.items.iter().all(|i| i.effects().is_empty())
            && n.extras().mask.is_none()
            && n.extras().perspective.is_none()
    };
    if !plain(n) {
        return None;
    }
    let mut paths = match &n.kind {
        NodeKind::Path { .. } => vec![n.clone()],
        NodeKind::Compound { children, .. } if children.iter().all(|c| matches!(c.kind, NodeKind::Path { .. }) && plain(c)) => {
            vec![n.clone()]
        }
        NodeKind::Group { children, clip: false } if n.appearance.items.is_empty() && n.knockout == Knockout::Neutral => {
            let held: Vec<Vec<Node>> = children.iter().map(|c| plain_paths(c, drawn)).collect::<Option<_>>()?;
            let mut paths: Vec<Node> = held.into_iter().flatten().collect();
            if n.isolate && paths.iter().any(blends) {
                return None;
            }
            for p in &mut paths {
                take_transparency(p, look_of(n));
                p.visible &= n.visible;
            }
            paths
        }
        _ => return None,
    };
    if drawn.contains(&n.id) {
        paths.retain(|p| !p.appearance.items.is_empty());
    }
    Some(paths)
}

/// Does `n`, or a fill or stroke of it, blend with what is under it?
fn blends(n: &Node) -> bool {
    n.blend != BlendMode::Normal || n.appearance.items.iter().any(|i| i.blend() != BlendMode::Normal)
}

/// Path `n`, or the paths of compound path `n`, each painted as that paints them all.
fn subpaths(mut n: Node) -> Vec<Node> {
    let children = match &mut n.kind {
        NodeKind::Compound { children, .. } => std::mem::take(children),
        _ => return vec![n],
    };
    let mut paths: Vec<Node> = children.iter().map(|c| painted_by(c, &n)).collect();
    for p in &mut paths {
        (p.opacity, p.blend, p.isolate, p.knockout_shape) = look_of(&n);
        p.visible = n.visible;
    }
    paths
}

/// `part` with the appearance and fill rule of compound path `n`, which it is in.
fn painted_by(part: &Node, n: &Node) -> Node {
    let mut alone = part.clone();
    alone.appearance = n.appearance.clone();
    if let NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } = &mut alone.kind {
        *rule = path_rule(n);
    }
    alone
}

/// Can the looks of `parts`, which don't reach into each other's boxes when `apart`, together be what one path
/// of all the parts draws? The parts have the same transparency and no opacity masks, which the compound path
/// has only one of, and there is one part, or the looks are apart, or each part is opaque and only strokes its
/// outline: fills that overlap would cut holes in each other, and one path paints a crossing only once.
fn draw_together(parts: &[&Node], apart: bool) -> bool {
    let [first, others @ ..] = parts else { return false };
    let state = |n: &Node| (n.opacity, n.blend, n.knockout_shape);
    let opaque = first.opacity == 1.0 && first.blend == BlendMode::Normal;
    parts.iter().all(|p| p.extras().mask.is_none())
        && others.iter().all(|p| state(p) == state(first))
        && (others.is_empty() || apart || (opaque && parts.iter().all(|p| only_strokes(p))))
}

/// Do no two of `looks` reach into each other's box? Quadratic in their number
/// ([`Reader::take_parts_look`]).
fn boxes_apart(looks: &[Node]) -> bool {
    let boxes: Vec<Rect> = looks.iter().filter_map(Node::visual_bounds).collect();
    let apart = |a: &Rect, b: &Rect| a.x1 <= b.x0 || b.x1 <= a.x0 || a.y1 <= b.y0 || b.y1 <= a.y0;
    boxes.iter().enumerate().all(|(i, a)| boxes.iter().skip(i + 1).all(|b| apart(a, b)))
}

/// Does `n` paint one stroke and nothing else, with no effects but Transforms?
fn only_strokes(n: &Node) -> bool {
    let mut shown = n.appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none());
    let one = matches!((shown.next(), shown.next()), (Some(AppearanceItem::Stroke(_)), None));
    one && n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects())).all(|e| !e.visible || e.id == "distort.transform")
}

/// Does `appearance` paint each subpath of a path as it paints the subpath alone: with solid colors and no
/// effects, and strokes centered on the path without a width profile, brush or arrowheads? Where the subpaths
/// aren't `apart` it is opaque too, as one path paints what two of its subpaths cover only once.
fn by_part(appearance: &Appearance, apart: bool) -> bool {
    let of_whole = |s: &StrokeLayer| {
        s.align != StrokeAlign::Center || s.profile.is_some() || s.brush.is_some() || s.start_arrow.is_some() || s.end_arrow.is_some()
    };
    let plain = |i: &AppearanceItem| {
        matches!(i.paint(), Paint::None | Paint::Solid { .. })
            && i.effects().is_empty()
            && (apart || (i.opacity() == 1.0 && i.blend() == BlendMode::Normal))
            && !matches!(i, AppearanceItem::Stroke(s) if of_whole(s))
    };
    appearance.effects.is_empty() && appearance.items.iter().all(plain)
}

#[cfg(test)]
mod tests {
    use super::super::profile::Foreign;
    use super::super::types::Kind;
    use super::super::{FillRule, PathData};
    use super::*;
    use vectorcraft_color::Color;
    use vectorcraft_doc::FillLayer;

    /// A black line across the page at height `y`, `width` points wide.
    fn line(reader: &mut Reader, y: f64, width: f64) -> Node {
        let mut path = kurbo::BezPath::new();
        path.move_to((10.0, y));
        path.line_to((90.0, y));
        let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
        let look = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
        Node::path(reader.doc.alloc_id(), PathData::from_bezpath(&path), look)
    }

    /// The box of a line of [`line`], and what the line draws: that box, filled.
    fn drawn_line(reader: &mut Reader, y: f64, width: f64) -> (Rect, Node) {
        let area = Rect::new(10.0, y - width / 2.0, 90.0, y + width / 2.0);
        let black = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        let look = Appearance { items: vec![black], ..Appearance::default() };
        (area, Node::path(reader.doc.alloc_id(), craft_geom::shapes::rectangle(area), look))
    }

    /// Lines at heights 20 and 70, as wide as `widths`, and the compound path of them, which paints both as
    /// the second.
    fn two_lines(reader: &mut Reader, widths: [f64; 2]) -> ([Node; 2], Node) {
        let parts = [line(reader, 20.0, widths[0]), line(reader, 70.0, widths[1])];
        let children = parts.iter().map(|p| Arc::new(p.clone())).collect();
        let mut whole = Node::new(reader.doc.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero });
        whole.appearance = parts[1].appearance.clone();
        (parts, whole)
    }

    /// A compound path on the layers that draws one of its parts wider than the part's look comes in as the
    /// parts' looks, whose boxes the comparison with the page then counts. One that draws them as their looks
    /// stays, and so do the boxes. Only a compound path that paints its parts in another way than they did
    /// takes a check.
    #[test]
    fn a_compound_path_that_draws_apart_from_its_parts_looks_is_those_looks() {
        let other = Rect::new(1.0, 2.0, 3.0, 4.0);
        for (widths, stays) in [([8.0, 8.0], true), ([2.0, 8.0], false)] {
            let mut reader = Reader::new(&[]);
            let (mut parts, whole) = two_lines(&mut reader, widths);
            parts[0].name = Some("Upper".into());
            reader.restyled.push((NodeId(900), other));
            for ((part, y), width) in parts.iter().zip([20.0, 70.0]).zip(widths) {
                let (area, look) = drawn_line(&mut reader, y, width);
                reader.restyled.push((part.id, area));
                reader.part_looks.insert(part.id, PartLook { look, boxes: vec![(part.id, area)] });
            }
            let (id, checks) = (whole.id, reader.dash_checks);
            let looks = reader.take_parts_look(&parts.iter().collect::<Vec<_>>()).expect("a look for each part");
            assert!(reader.part_looks.is_empty());
            let made = reader.compound_or_look(whole, looks, false);
            assert_eq!((made.id == id, matches!(made.kind, NodeKind::Compound { .. })), (stays, stays), "{made:#?}");
            let names: Vec<_> = made.children().unwrap().iter().map(|n| n.name.as_deref()).collect();
            // The compound path has the parts as they were before the name; the looks take it.
            assert_eq!(names, [if stays { None } else { Some("Upper") }, None], "{made:#?}");
            assert_eq!((reader.restyled.len(), reader.restyled[0]), (if stays { 3 } else { 1 }, (NodeId(900), other)));
            assert_eq!((checks - reader.dash_checks, reader.drawn_looks), if stays { (0, 0) } else { (1, 1) });
        }
    }

    /// A small part that the compound path draws apart from its look is seen beside a large part that it draws as
    /// its look: a square whose own fill rule leaves a hole in it, which the compound path's rule fills.
    #[test]
    fn a_large_part_does_not_hide_a_small_one_that_draws_apart() {
        use kurbo::Shape;
        for (rule, stays) in [(FillRule::NonZero, true), (FillRule::EvenOdd, false)] {
            let mut reader = Reader::new(&[]);
            let large = drawn_line(&mut reader, 60.0, 60.0).1;
            let mut small = large.clone();
            small.id = reader.doc.alloc_id();
            let mut path = kurbo::Rect::new(10.0, 5.0, 20.0, 15.0).to_path(0.1);
            path.extend(kurbo::Rect::new(13.0, 8.0, 17.0, 12.0).to_path(0.1));
            small.kind = NodeKind::Path { path: PathData::from_bezpath(&path), rule, live: None, clipping: false, guide: false };
            let children = vec![Arc::new(small.clone()), Arc::new(large.clone())];
            let mut whole = Node::new(reader.doc.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero });
            whole.appearance = large.appearance.clone();
            for part in [&small, &large] {
                reader.part_looks.insert(part.id, PartLook { look: part.clone(), boxes: vec![] });
            }
            let checks = reader.dash_checks;
            let looks = reader.take_parts_look(&[&small, &large]).expect("a look for each part");
            let made = reader.compound_or_look(whole, looks, false);
            assert_eq!(matches!(made.kind, NodeKind::Compound { .. }), stays, "{made:#?}");
            assert_eq!(checks - reader.dash_checks, usize::from(!stays));
        }
    }

    /// A compound path that clips stays however it draws. In an opacity mask its parts' looks are kept as its
    /// own, for the comparison with the page; on the layers nothing is.
    #[test]
    fn a_compound_path_that_clips_keeps_the_looks_of_its_parts_in_a_mask() {
        for in_mask in [true, false] {
            let mut reader = Reader::new(&[]);
            if in_mask {
                reader.open(Kind::Mask, true).unwrap();
            }
            let (parts, whole) = two_lines(&mut reader, [2.0, 8.0]);
            for ((part, y), width) in parts.iter().zip([20.0, 70.0]).zip([2.0, 8.0]) {
                let look = drawn_line(&mut reader, y, width).1;
                if in_mask {
                    reader.masked_looks.insert(part.id, look);
                } else {
                    reader.part_looks.insert(part.id, PartLook { look, boxes: vec![] });
                }
            }
            let id = whole.id;
            let looks = reader.take_parts_look(&parts.iter().collect::<Vec<_>>()).expect("a look for each part");
            let made = reader.compound_or_look(whole, looks, true);
            assert_eq!((made.id, reader.drawn_looks), (id, 0), "{made:#?}");
            let kept: Vec<_> = reader.masked_looks.iter().map(|(id, look)| (*id, look.children().map(Vec::len))).collect();
            assert_eq!(kept, if in_mask { vec![(id, Some(2))] } else { vec![] });
            assert!(reader.part_looks.is_empty());
        }
    }

    /// A group of one square for each of `paints`, all with the corners (`from`, `from`) and (`to`, `to`).
    fn drawn_part(reader: &mut Reader, [from, to]: [f64; 2], paints: &[&AppearanceItem]) -> Node {
        let path = |id, item: &AppearanceItem| {
            let look = Appearance { items: vec![item.clone()], ..Appearance::default() };
            Arc::new(Node::path(id, craft_geom::shapes::rectangle(Rect::new(from, from, to, to)), look))
        };
        let paths = paints.iter().map(|item| path(reader.doc.alloc_id(), item)).collect();
        Node::group(reader.doc.alloc_id(), paths)
    }

    /// Beside a part that is its drawn look, the parts that paint alike are one compound path, so that a square in
    /// another stays a hole, with one compound path for the fills and one for the strokes where each part has both.
    /// Parts that paint in other ways, and copies in one part that would cut holes in each other, stay in a group.
    #[test]
    fn drawn_parts_are_one_compound_path_for_each_paint() {
        let fill = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        let red = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
        let stroke = AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0));
        type Paints<'a> = &'a [&'a AppearanceItem];
        let cases: [(&str, [Paints<'_>; 2], &[usize]); _] = [
            ("one paint", [&[&fill], &[&fill]], &[2]),
            ("a fill and a stroke", [&[&fill, &stroke], &[&fill, &stroke]], &[2, 2]),
            ("two colors", [&[&fill], &[&red]], &[]),
            ("a stroke on one part", [&[&fill, &stroke], &[&fill]], &[]),
            ("copies over each other", [&[&fill, &fill], &[&fill]], &[]),
        ];
        for (what, [outer, inner], paths) in cases {
            for wrapped in [false, true] {
                let mut reader = Reader::new(&[]);
                let mut kids = vec![drawn_part(&mut reader, [0.0, 60.0], outer), drawn_part(&mut reader, [20.0, 40.0], inner)];
                reader.drawn_parts.insert(kids[0].id);
                if wrapped {
                    kids = vec![Node::group(reader.doc.alloc_id(), kids.into_iter().map(Arc::new).collect())];
                }
                let made = reader.parts_beside_drawn(&kids, &GState::default(), false).expect("a part is its drawn look").node;
                let compounds: Vec<&Node> = match &made.kind {
                    NodeKind::Compound { .. } => vec![&made],
                    _ => made.children().unwrap().iter().map(|c| &**c).filter(|c| matches!(c.kind, NodeKind::Compound { .. })).collect(),
                };
                let held: Vec<_> = compounds.iter().map(|c| c.children().map_or(0, Vec::len)).collect();
                assert_eq!(held, paths, "{what}, wrapped {wrapped}: {made:#?}");
            }
        }
        let mut reader = Reader::new(&[]);
        let parts = [drawn_part(&mut reader, [0.0, 60.0], &[&fill])];
        assert!(reader.parts_beside_drawn(&parts, &GState::default(), false).is_none(), "no part is its drawn look");
    }

    /// A clipping group that is a drawn look stays beside one compound path of the other members. That path goes
    /// where the last of its members was, also inside a plain group.
    #[test]
    fn paths_stay_compound_beside_a_drawn_clipping_group() {
        for wrapped in [false, true] {
            let mut reader = Reader::new(&[]);
            let [mut unpainted, clipped, painted] = [20.0, 40.0, 60.0].map(|y| drawn_line(&mut reader, y, 8.0).1);
            unpainted.appearance = Appearance::default().into();
            let drawn = Node::new(reader.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clipped)], clip: true });
            let drawn_id = drawn.id;
            reader.drawn_parts.insert(drawn_id);
            let paths = [unpainted.id, painted.id];
            let mut kids = vec![unpainted, drawn, painted];
            let wrapper_id = if wrapped {
                let wrapper = Node::group(reader.doc.alloc_id(), kids.into_iter().map(Arc::new).collect());
                let id = wrapper.id;
                kids = vec![wrapper];
                Some(id)
            } else {
                None
            };
            let made = reader.parts_beside_drawn(&kids, &GState::default(), false).expect("a part is its drawn look").node;
            if let Some(id) = wrapper_id {
                assert_eq!(made.id, id);
            }
            let NodeKind::Group { children, clip: false } = &made.kind else { panic!("{made:#?}") };
            let [drawn, compound] = children.as_slice() else { panic!("{made:#?}") };
            assert_eq!(drawn.id, drawn_id);
            assert!(matches!(drawn.kind, NodeKind::Group { clip: true, .. }));
            let NodeKind::Compound { children, .. } = &compound.kind else { panic!("{compound:#?}") };
            assert_eq!(children.iter().map(|c| c.id).collect::<Vec<_>>(), paths);
        }
    }

    /// A compound path inside plain groups gives its paint to the paths taken out of it, also when the drawn
    /// look stays beside their new compound path.
    #[test]
    fn a_nested_compound_path_gives_its_paint_to_the_merged_path() {
        for foreign in [Foreign::Whole(None), Foreign::Paint(None)] {
            for clipped in [false, true] {
                let mut reader = Reader::new(&[]);
                let (_, nested) = two_lines(&mut reader, [8.0, 8.0]);
                reader.foreign_groups.insert(nested.id, foreign.clone());
                let inner = Node::group(reader.doc.alloc_id(), vec![Arc::new(nested)]);
                let outer = Node::group(reader.doc.alloc_id(), vec![Arc::new(inner)]);
                let drawn = line(&mut reader, 40.0, 8.0);
                let drawn =
                    if clipped { Node::new(reader.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(drawn)], clip: true }) } else { drawn };
                reader.drawn_parts.insert(drawn.id);
                let other = line(&mut reader, 90.0, 8.0);
                let made = reader.parts_beside_drawn(&[drawn, other, outer], &GState::default(), false).expect("a part is its drawn look").node;
                let compound = if clipped { &**made.children().unwrap().last().unwrap() } else { &made };
                assert!(matches!(compound.kind, NodeKind::Compound { .. }), "{made:#?}");
                assert!(matches!(reader.foreign_groups.get(&compound.id), Some(Foreign::Paint(None))), "{made:#?}");
            }
        }
    }

    /// A drawn look that is the only member takes the visibility and lock of the compound path.
    #[test]
    fn a_single_drawn_look_takes_the_compound_paths_state() {
        let mut reader = Reader::new(&[]);
        let clipped = line(&mut reader, 40.0, 8.0);
        let drawn = Node::new(reader.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(clipped)], clip: true });
        let id = drawn.id;
        reader.drawn_parts.insert(id);
        let gs = GState { hidden: true, locked: true, ..GState::default() };
        let made = reader.parts_beside_drawn(&[drawn], &gs, false).expect("a part is its drawn look").node;
        assert_eq!(made.id, id);
        assert!(!made.visible);
        assert!(made.locked);
    }

    /// A path without paint goes with the others only where those paint alike, and paths with two fill rules, or some of
    /// them hidden, stay apart.
    #[test]
    fn drawn_paths_with_other_rules_or_states_are_not_one_compound_path() {
        let mut reader = Reader::new(&[]);
        let [black, other] = [20.0, 70.0].map(|y| drawn_line(&mut reader, y, 8.0).1);
        let unpainted = Node { appearance: Appearance::default().into(), ..other.clone() };
        let mut red = other.clone();
        red.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let mut even_odd = other.clone();
        if let NodeKind::Path { rule, .. } = &mut even_odd.kind {
            *rule = if *rule == FillRule::EvenOdd { FillRule::NonZero } else { FillRule::EvenOdd };
        }
        let hidden = Node { visible: false, ..other.clone() };
        let group = |id, held: &[&Node]| Node::group(NodeId(id), held.iter().map(|n| Arc::new((*n).clone())).collect());
        let mut knockout = group(900, &[&other]);
        knockout.knockout = Knockout::On;
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50}), visible: true };
        let [fill_effect, other_fill_effect] = [70.0, 90.0].map(|y| {
            let mut n = drawn_line(&mut reader, y, 8.0).1;
            n.appearance.items[0].effects_mut().push(effect.clone());
            n
        });
        let [stroke_effect, other_stroke_effect] = [70.0, 90.0].map(|y| {
            let mut n = line(&mut reader, y, 8.0);
            n.appearance.items[0].effects_mut().push(effect.clone());
            n
        });
        // One of two paths, whose own paint doesn't count.
        let mut nested = Node::new(
            NodeId(901),
            NodeKind::Compound { children: vec![Arc::new(red.clone()), Arc::new(unpainted.clone())], rule: path_rule(&other) },
        );
        nested.appearance = other.appearance.clone();
        // Isolated groups, in which paths blend or not.
        let isolated = |id, held: &Node| Node { isolate: true, ..group(id, &[held]) };
        let multiplied = Node { blend: BlendMode::Multiply, ..other.clone() };
        let mut multiplied_fill = other.clone();
        multiplied_fill.appearance.items =
            vec![AppearanceItem::Fill(FillLayer { blend: BlendMode::Multiply, ..FillLayer::new(Paint::solid(Color::BLACK)) })];
        let (isolated_plain, isolated_blend) = (isolated(903, &other), isolated(904, &multiplied));
        let (isolated_fill, isolated_nested) = (isolated(905, &multiplied_fill), isolated(906, &group(907, &[&multiplied])));
        // The drawn look of a part, with a path that it doesn't paint.
        let look = group(902, &[&other, &unpainted]);
        let drawn = HashSet::from([look.id]);
        for (what, parts, paths) in [
            ("alike", vec![&black, &other], Some(2)),
            ("a compound path painted alike", vec![&black, &nested], Some(3)),
            ("a drawn look with a path that it does not paint", vec![&black, &look], Some(2)),
            ("a knockout group", vec![&black, &knockout], None),
            ("an isolated group", vec![&isolated_plain, &isolated_plain], Some(2)),
            ("a path that blends in an isolated group", vec![&isolated_blend, &isolated_blend], None),
            ("a fill that blends in an isolated group", vec![&isolated_fill, &isolated_fill], None),
            ("a path that blends in a group in an isolated group", vec![&isolated_nested, &isolated_nested], None),
            ("paths that blend alike", vec![&multiplied, &multiplied], Some(2)),
            ("fills with the same effect", vec![&fill_effect, &other_fill_effect], None),
            ("strokes with the same effect", vec![&stroke_effect, &other_stroke_effect], None),
            ("one without paint", vec![&black, &other, &unpainted], Some(3)),
            ("two colors and one without paint", vec![&black, &red, &unpainted], None),
            ("two fill rules", vec![&black, &even_odd], None),
            ("one hidden", vec![&black, &hidden], None),
        ] {
            let parts: Vec<Node> = parts.into_iter().cloned().collect();
            let made = paths_by_paint(&parts, &drawn, true).map(|paints| paints.iter().map(Vec::len).sum::<usize>());
            assert_eq!(made, paths, "{what}");
        }
    }

    /// A drawn part can join another part only if there are few enough paths to check for overlap in its look.
    #[test]
    fn a_drawn_part_past_the_pair_comparison_limit_stays_apart() {
        let mut reader = Reader::new(&[]);
        let black = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)));
        let appearance = Appearance { items: vec![black], ..Appearance::default() };
        let square = |reader: &mut Reader, x: f64| {
            Node::path(reader.doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 1.0, 1.0)), appearance.clone())
        };
        for count in [MAX_PATHS_COMPARED, MAX_PATHS_COMPARED + 1] {
            let copies = (0..count).map(|i| Arc::new(square(&mut reader, 2.0 * i as f64))).collect();
            let look = Node::group(reader.doc.alloc_id(), copies);
            let drawn = HashSet::from([look.id]);
            let other = square(&mut reader, -2.0);
            let merged = paths_by_paint(&[look, other], &drawn, true);
            if count == MAX_PATHS_COMPARED {
                let paints = merged.expect("the paths can be compared");
                let [paths] = paints.as_slice() else { panic!("a compound path for the one paint") };
                assert_eq!(paths.len(), count + 1);
            } else {
                assert!(merged.is_none(), "the drawn part stays apart");
            }
        }
    }

    /// In an opacity mask, a marker for the compound path's own look brings back the path and its state.
    /// The note no longer counts the live part whose look was taken.
    #[test]
    fn a_compound_path_with_a_look_of_its_own_comes_back_for_its_drawn_parts() {
        let mut reader = Reader::new(&[]);
        reader.open(Kind::Mask, true).unwrap();
        let ([drawn, live], mut whole) = two_lines(&mut reader, [2.0, 8.0]);
        whole.opacity = 0.5;
        (whole.visible, whole.locked, whole.knockout) = (false, true, Knockout::On);
        reader.drawn_parts.insert(drawn.id);
        let look = drawn_line(&mut reader, 70.0, 8.0).1;
        let look_id = look.id;
        reader.masked_looks.insert(live.id, look);
        let parts = reader.parts_beside_drawn(&[drawn.clone(), live], &GState::default(), true).expect("a part is its drawn look");
        let ids: Vec<_> = parts.node.children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!((ids, reader.drawn_looks), (vec![drawn.id, look_id], 1));
        let node = reader.drawn_for_now(parts, whole);
        let own_look = line(&mut reader, 40.0, 2.0);
        reader.frames.last_mut().unwrap().children.extend([own_look, node]);
        reader.put_compound_back(true);
        let object = reader.frames.last().unwrap().children.last().unwrap();
        assert!(matches!(object.kind, NodeKind::Compound { .. }), "{object:#?}");
        assert_eq!(object.opacity, 0.5);
        assert_eq!((object.visible, object.locked, object.knockout), (false, true, Knockout::On));
        assert_eq!(reader.drawn_looks, 0);
    }

    /// Taking a part's look drops the boxes of that part even when an object read later has the same box.
    #[test]
    fn only_the_part_whose_look_is_taken_leaves_the_page_comparison() {
        let mut reader = Reader::new(&[]);
        let live = line(&mut reader, 20.0, 8.0);
        let (area, look) = drawn_line(&mut reader, 20.0, 8.0);
        let drawn = drawn_line(&mut reader, 70.0, 8.0).1;
        let later = reader.doc.alloc_id();
        let live_id = live.id;
        reader.drawn_parts.insert(drawn.id);
        // As a compound path in this one, whose own look is that of one of its paths.
        let path = reader.doc.alloc_id();
        reader.part_looks.insert(live_id, PartLook { look, boxes: vec![(path, area)] });
        reader.restyled.extend([(path, area), (live_id, area), (later, area)]);

        let parts = reader.parts_beside_drawn(&[live, drawn], &GState::default(), false).expect("a part is its drawn look");
        assert_eq!(parts.looks, 1);
        assert_eq!(reader.restyled, [(later, area)]);
    }

    /// The transparency written after a compound path whose parts stay apart beside a drawn look takes the place of that of
    /// the parts, also in a plain group and in a compound path in it. What is in a drawn look keeps its own.
    #[test]
    fn transparency_after_parts_beside_a_drawn_look_replaces_theirs() {
        let mut reader = Reader::new(&[]);
        reader.open(Kind::Group, false).expect("open");
        let mut faint = |y, color| {
            let mut n = drawn_line(&mut reader, y, 8.0).1;
            n.appearance.set_fill(Paint::solid(color));
            n.opacity = 0.5;
            n
        };
        let red = Color::rgb(1.0, 0.0, 0.0);
        let [inner, black, colored, nested_black, nested_red] =
            [(10.0, Color::BLACK), (30.0, Color::BLACK), (50.0, red), (70.0, Color::BLACK), (90.0, red)].map(|(y, color)| faint(y, color));
        let ids = [&inner, &black, &colored, &nested_black, &nested_red].map(|n| n.id);
        let mut look = Node::new(reader.doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(inner)], clip: true });
        look.opacity = 0.5;
        let look_id = look.id;
        reader.drawn_parts.extend([look.id, nested_black.id]);
        reader.open(Kind::Compound, false).expect("open");
        let nested = reader.parts_beside_drawn(&[nested_black, nested_red], &GState::default(), false).expect("a part is its drawn look").node;
        reader.frames.pop();
        let grouped = Node::group(reader.doc.alloc_id(), vec![Arc::new(colored)]);
        let made = reader.parts_beside_drawn(&[look, black, grouped, nested], &GState::default(), false).expect("a part is its drawn look").node;
        let id = made.id;
        reader.frames[0].children.push(made);
        reader.replace_paths_transparency(id);
        let mut opacities = std::collections::BTreeMap::new();
        reader.frames[0].children[0].walk(&mut |n| {
            opacities.insert(n.id, n.opacity);
        });
        assert_eq!(ids.map(|id| opacities.get(&id).copied()), [Some(0.5), Some(1.0), Some(1.0), Some(1.0), Some(1.0)]);
        assert_eq!(opacities.get(&look_id), Some(&1.0));
    }

    /// The transparency written after a compound path takes the place of that of its parts also where the group that stands
    /// for it has one of its own, here an isolated group.
    #[test]
    fn transparency_after_parts_in_an_isolated_group_replaces_theirs() {
        let mut reader = Reader::new(&[]);
        reader.open(Kind::Group, false).expect("open");
        let parts = [10.0, 30.0].map(|y| {
            let mut n = drawn_line(&mut reader, y, 8.0).1;
            (n.opacity, n.blend) = (0.5, BlendMode::Multiply);
            Arc::new(n)
        });
        let mut made = Node::group(reader.doc.alloc_id(), parts.into());
        made.isolate = true;
        let id = made.id;
        reader.keep_part_states(&made);
        reader.frames[0].children.push(made);
        reader.replace_paths_transparency(id);
        let looks: Vec<_> = reader.frames[0].children[0].children().into_iter().flatten().map(|n| (n.opacity, n.blend)).collect();
        assert_eq!(looks, [(1.0, BlendMode::Normal); 2]);
    }

    /// The parts' looks are the compound path's only where one path draws them all: fills that overlap would
    /// cut holes, and the path has one transparency and one opacity mask. A part without a look leaves the
    /// compound path without one.
    #[test]
    fn looks_that_one_path_does_not_draw_are_not_its_look() {
        let mut reader = Reader::new(&[]);
        let filled = |reader: &mut Reader, y| drawn_line(reader, y, 8.0).1;
        let (upper, crossing, lower) = (filled(&mut reader, 20.0), filled(&mut reader, 22.0), filled(&mut reader, 70.0));
        let (stroked, over) = (line(&mut reader, 20.0, 8.0), line(&mut reader, 22.0, 8.0));
        let faint = Node { opacity: 0.5, ..lower.clone() };
        let (faint_stroke, faint_over) = (Node { opacity: 0.5, ..stroked.clone() }, Node { opacity: 0.5, ..over.clone() });
        let mut masked = lower.clone();
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(upper.clone(), true)));
        for (what, parts, together) in [
            ("one fill", vec![&upper], true),
            ("fills apart", vec![&upper, &lower], true),
            ("fills that overlap", vec![&upper, &crossing], false),
            ("strokes that overlap", vec![&stroked, &over], true),
            ("faint strokes that overlap", vec![&faint_stroke, &faint_over], false),
            ("a part half as opaque", vec![&upper, &faint], false),
            ("a part with a mask", vec![&upper, &masked], false),
        ] {
            let looks: Vec<Node> = parts.iter().copied().cloned().collect();
            assert_eq!(draw_together(&parts, boxes_apart(&looks)), together, "{what}");
        }
        reader.masked_looks.insert(upper.id, crossing);
        assert!(reader.take_parts_look(&[&upper, &lower]).is_none());
        assert!(reader.masked_looks.is_empty());
    }
}
