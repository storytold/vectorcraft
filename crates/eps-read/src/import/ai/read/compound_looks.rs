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

use super::ops::{holds_row_copies, look_alike, path_rule, take_checks, varied_stroke};
use super::{Appearance, AppearanceItem, Arc, BlendMode, Node, NodeId, NodeKind, Paint, Reader, Rect, StrokeLayer};
use crate::import::ai::envelope::{Shared, Spent, aligns_dashes, copies_rows, take_place};
use crate::import::ai::transform_copies;

/// The drawn look of a part of a compound path on the layers, kept until that compound path ends.
#[derive(Debug)]
pub(super) struct PartLook {
    /// The look, as it can take the part's place.
    pub(super) look: Node,
    /// Its boxes in [`Reader::restyled`].
    pub(super) boxes: Vec<Rect>,
}

/// The drawn look of a compound path: those of all its parts.
#[derive(Debug)]
pub(super) struct WholeLook {
    looks: Vec<Arc<Node>>,
    /// The parts' boxes in [`Reader::restyled`].
    boxes: Vec<Rect>,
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
}

impl Reader<'_> {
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
        // The page draws this look, so its comparison counts what is there. The boxes were added last.
        for b in boxes {
            if let Some(at) = self.restyled.iter().rposition(|(_, r)| *r == b) {
                self.restyled.remove(at);
            }
        }
        self.drawn_looks += 1;
        self.replaced_compound = self.in_mask().then_some(Replaced { group: look.id, kind: n.kind, appearance: n.appearance });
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
            self.drawn_looks = self.drawn_looks.saturating_sub(1);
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
                reader.part_looks.insert(part.id, PartLook { look, boxes: vec![area] });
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
