//! Which art lies on which artboards: each object is measured once for all the artboards asked about.

use std::cell::OnceCell;
use std::sync::Arc;

use craft_geom::Rect;

use super::{Boxes, Document, Node, NodeId, NodeKind, SymbolBoxes, split_clipping_path};

/// Whether the brush art of a node, in its clipping role or not, lies on an area, and whether the answer must be exact.
pub type BrushOn<'a> = &'a dyn Fn(&Node, bool, Rect, bool) -> bool;

#[cfg(test)]
thread_local! {
    /// How many objects were measured to find the artboards they go with ([`Document::arts_with_artboards`]).
    static OBJECTS_PLACED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The boxes meet, or touch.
fn meets(b: Rect, r: Rect) -> bool {
    b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1
}

/// A box that holds the visual bounds of a path, or of a compound path of paths, found without measuring along its
/// shape: its control points' box grown by the farthest its strokes reach ([`crate::Appearance::outset`], as in
/// [`Node::reach_bounds`]), with a margin for rounding. None for other objects, and when the reach is not finite.
fn quick_box(c: &Node) -> Option<Rect> {
    let b = match &c.kind {
        NodeKind::Path { path, .. } => path.control_bounds()?,
        NodeKind::Compound { children, .. } => children.iter().try_fold(None, |acc, m| {
            let NodeKind::Path { path, .. } = &m.kind else { return None };
            Some(craft_geom::union_opt(acc, path.control_bounds()))
        })??,
        _ => return None,
    };
    let o = c.appearance.outset();
    let o = o * (1.0 + 1e-9) + 1e-6;
    o.is_finite().then(|| b.inflate(o, o))
}

/// Areas that art is looked for on. An area that holds some is not looked at again.
struct Areas {
    boxes: Boxes<usize>,
    rects: Vec<Rect>,
    found: Vec<bool>,
    /// How many areas have no art found on them.
    left: usize,
}

impl Areas {
    fn new(rects: Vec<Rect>) -> Self {
        let boxes = Boxes::new(rects.iter().copied().zip(0..).collect());
        Self { boxes, found: vec![false; rects.len()], left: rects.len(), rects }
    }

    fn find(&mut self, i: usize) {
        if let Some(found) = self.found.get_mut(i)
            && !std::mem::replace(found, true)
        {
            self.left -= 1;
        }
    }

    /// The areas without art so far that `b` meets or touches.
    fn open_at(&self, b: Rect) -> Vec<usize> {
        self.boxes.meeting(b).map(|(_, i)| *i).filter(|i| !self.found[*i]).collect()
    }

    fn find_at(&mut self, b: Option<Rect>) {
        for i in b.map(|b| self.open_at(b)).unwrap_or_default() {
            self.find(i);
        }
    }

    /// Finds the areas that the visual box of `c` meets. Without `exact`, its quick box stands for it.
    fn find_box(&mut self, c: &Node, symbols: &SymbolBoxes, exact: bool) {
        match quick_box(c) {
            Some(b) if !exact => self.find_at(Some(b)),
            Some(b) if self.open_at(b).is_empty() => {}
            _ => self.find_at(c.visual_bounds_with(symbols)),
        }
    }

    /// Finds the areas that the brush art of `c` lies on.
    fn find_brush(&mut self, c: &Node, as_clip: bool, exact: bool, brush: BrushOn) {
        // Most objects draw no brush art anywhere: one question settles all the areas.
        const EVERYWHERE: Rect = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
        if self.left == 0 || !brush(c, as_clip, EVERYWHERE, false) {
            return;
        }
        for i in 0..self.rects.len() {
            if !self.found[i] && brush(c, as_clip, self.rects[i], exact) {
                self.find(i);
            }
        }
    }

    /// [`Self::look`] at each of `nodes`, until every area has art on it.
    fn look_at_each<'n>(&mut self, nodes: impl IntoIterator<Item = &'n Arc<Node>>, symbols: &SymbolBoxes, exact: bool, brush: BrushOn) {
        for c in nodes {
            if self.left == 0 {
                return;
            }
            self.look(c, symbols, exact, brush);
        }
    }

    /// Finds the areas that `c` or the art in it lies on.
    fn look(&mut self, c: &Node, symbols: &SymbolBoxes, exact: bool, brush: BrushOn) {
        if self.left == 0 {
            return;
        }
        match &c.kind {
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
                let Some((clip, rest)) = split_clipping_path(children) else { return };
                let paint = clip.clip_paint();
                if paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some() {
                    self.find_box(clip, symbols, exact);
                }
                self.find_brush(clip, true, exact, brush);
                self.find_brush(c, false, exact, brush);
                if !exact {
                    // The part of an area inside the clip's box lies inside the area.
                    self.look_at_each(rest, symbols, false, brush);
                    return;
                }
                // The members show only inside the clip's box.
                let Some(b) = clip.clip_box(Some(symbols)).filter(|_| self.left > 0) else { return };
                let open: Vec<usize> = self.open_at(b).into_iter().filter(|i| b.overlaps(self.rects[*i])).collect();
                let mut inside = Self::new(open.iter().map(|i| b.intersect(self.rects[*i])).collect());
                inside.look_at_each(rest, symbols, true, brush);
                for (i, found) in open.into_iter().zip(inside.found) {
                    if found {
                        self.find(i);
                    }
                }
            }
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                self.find_brush(c, false, exact, brush);
                self.look_at_each(children, symbols, exact, brush);
            }
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => {}
            _ => {
                self.find_box(c, symbols, exact);
                self.find_brush(c, false, exact, brush);
            }
        }
    }
}

impl Document {
    /// Does any artwork lie on `rect` (an artboard)? Artwork is any object under the layers,
    /// hidden and locked ones and those on template layers included, whose visual bounds (symbol
    /// instances measured by their art) meet `rect`; touching its edge counts. A group (not a clip
    /// group) counts by its members, so one whose members sit on two other artboards leaves the one
    /// between them empty. A clip group or clipping layer counts by its members inside its clip (and
    /// by its clipping path where that paints). Guides (paths made into guides too) aren't artwork
    /// (Delete Empty Artboards).
    pub fn artboard_has_art(&self, rect: Rect) -> bool {
        self.artboards_have_art(&self.symbol_boxes(), &[rect], &|_, _, _, _| false) == [true]
    }

    /// [`Self::artboard_has_art`] of each of `rects`, with a brush occupancy check taking the node, its
    /// clipping role, the area to check, and whether the answer must be exact. Each object is
    /// measured at most once for all of them.
    pub fn artboards_have_art(&self, symbols: &SymbolBoxes, rects: &[Rect], brush: BrushOn) -> Vec<bool> {
        self.areas_with_art(symbols, rects, true, brush)
    }

    /// Is there a rect in `rects` (artboards) with no artwork on it, by [`Document::artboard_has_art`]?
    /// The symbols are measured once for all of them. A first pass rules art out by a quick box
    /// (paths and compound paths: their control points grown by the farthest their strokes reach),
    /// so a rect away from every path is found without measuring along any; only when every rect
    /// may hold art is each one measured.
    pub fn any_artboard_without_art(&self, rects: impl IntoIterator<Item = Rect>) -> bool {
        self.any_artboard_without_art_with(&self.symbol_boxes(), rects, &|_, _, _, _| false)
    }

    /// As [`Self::any_artboard_without_art`], including the brush bounds supplied by the caller.
    pub fn any_artboard_without_art_with(&self, symbols: &SymbolBoxes, rects: impl IntoIterator<Item = Rect>, brush: BrushOn) -> bool {
        let rects: Vec<Rect> = rects.into_iter().collect();
        [false, true].iter().any(|exact| self.areas_with_art(symbols, &rects, *exact, brush).contains(&false))
    }

    /// [`Document::artboard_has_art`] of each of `rects` when `exact`. Otherwise whether art may lie on
    /// it: paths and compound paths count when their quick box meets it, so a false answer is exact
    /// and a true one may not be.
    fn areas_with_art(&self, symbols: &SymbolBoxes, rects: &[Rect], exact: bool, brush: BrushOn) -> Vec<bool> {
        // As in `art_on_artboard`: a millionth of a point covers rounding at the edges.
        let mut areas = Areas::new(rects.iter().map(|r| r.inflate(1e-6, 1e-6)).collect());
        areas.look_at_each(&self.layers, symbols, exact, brush);
        areas.found
    }

    /// Does artboard `index` take an object with geometric bounds `b` along when it moves, is
    /// copied, cut or scaled? It does when the object lies wholly inside it (edges included, with
    /// a millionth of a point for rounding), when it lies within the artboard's bleed and no other
    /// artboard owns it, and when it overlaps the artboard and the artboard owns it by its center
    /// or its largest overlap ([`Document::artboard_for_bounds`], #4479). A clip group is measured
    /// by its clipping path. False for an index with no artboard.
    pub fn artboard_takes(&self, index: usize, b: Rect) -> bool {
        self.takes(index, b, || self.artboard_for_bounds(b))
    }

    /// [`Self::artboard_takes`], given the artboard that owns bounds `b`.
    fn takes(&self, index: usize, b: Rect, owner: impl FnOnce() -> Option<usize>) -> bool {
        let Some(rect) = self.artboards.get(index).map(|a| a.rect) else { return false };
        // 1. Wholly inside the artboard.
        if Self::artboard_contains_bounds(rect, b) {
            return true;
        }
        // 2. Within the artboard's bleed rectangle, when the document has a bleed.
        if self.artboard_bleed_contains_bounds(rect, b) {
            return owner().is_none_or(|owner| owner == index);
        }
        // 3. Overlapping the artboard, which owns it.
        meets(b, rect.inflate(1e-6, 1e-6)) && owner() == Some(index)
    }

    /// The art that goes with artboard `index` when it is duplicated or copied: the top-level
    /// objects (children of layers and sublayers) it takes ([`Document::artboard_takes`]), with
    /// symbol instances measured by their art. Locked and hidden objects and layers stay unless
    /// `locked_and_hidden`.
    pub fn art_with_artboard(&self, index: usize, locked_and_hidden: bool) -> Vec<NodeId> {
        self.arts_with_artboards(&[index], locked_and_hidden).pop().unwrap_or_default()
    }

    /// [`Self::art_with_artboard`] of each of `indices`. Each object is measured once for all of them.
    pub fn arts_with_artboards(&self, indices: &[usize], locked_and_hidden: bool) -> Vec<Vec<NodeId>> {
        let mut arts: Vec<Option<Vec<NodeId>>> = vec![None; self.artboards.len()];
        for i in indices {
            if let Some(art) = arts.get_mut(*i) {
                *art = Some(vec![]);
            }
        }
        if arts.iter().all(Option::is_none) {
            return vec![vec![]; indices.len()];
        }
        // What can take an object: an artboard with its bleed, and a margin for rounding.
        let area = |rect: Rect| {
            let rect = if self.setup.has_bleed() { rect.union(self.setup.bleed_rect(rect)) } else { rect };
            rect.inflate(2e-6, 2e-6)
        };
        let areas = || self.artboards.iter().zip(0..);
        let asked = Boxes::new(areas().zip(&arts).filter(|(_, art)| art.is_some()).map(|((a, i), _)| (area(a.rect), i)).collect());
        let all = arts.iter().all(Option::is_some);
        // Only an object on an artboard of `indices` is looked for on the other ones, which can own it.
        let boards = OnceCell::new();
        let symbols = self.symbol_boxes();
        let mut place = |c: &Node| {
            #[cfg(test)]
            OBJECTS_PLACED.set(OBJECTS_PLACED.get() + 1);
            let Some(b) = c.geometric_bounds_with(&symbols) else { return };
            let on: Vec<usize> = asked.meeting(b).map(|(_, i)| *i).collect();
            let found = OnceCell::new();
            let owner = || {
                *found.get_or_init(|| {
                    let every = || Boxes::new(areas().map(|(a, i)| (area(a.rect), i)).collect());
                    let mut near: Vec<usize> = if all { on.clone() } else { boards.get_or_init(every).meeting(b).map(|(_, i)| *i).collect() };
                    // Of equal overlaps, the first artboard's counts.
                    near.sort_unstable();
                    self.owner_among(near.iter().copied(), b)
                })
            };
            for &i in &on {
                if let Some(Some(art)) = arts.get_mut(i)
                    && self.takes(i, b, owner)
                {
                    art.push(c.id);
                }
            }
        };
        let riding = self.layers.iter().filter(|l| l.rides_with_artboard(locked_and_hidden));
        riding.for_each(|l| each_riding(l, locked_and_hidden, &mut place));
        indices.iter().map(|i| arts.get(*i).cloned().flatten().unwrap_or_default()).collect()
    }

    /// The art that moves, scales or is cut with artboard `index`: [`Document::art_with_artboard`],
    /// the art partly on it included, without the objects on another locked artboard, which stay
    /// unless `locked_and_hidden`, as locked art does.
    pub fn art_moving_with(&self, index: usize, locked_and_hidden: bool) -> Vec<NodeId> {
        self.arts_moving_with(&[index], locked_and_hidden).pop().unwrap_or_default()
    }

    /// [`Self::art_moving_with`] of each of `indices`. Each object is measured once for all of them that
    /// are not locked.
    pub fn arts_moving_with(&self, indices: &[usize], locked_and_hidden: bool) -> Vec<Vec<NodeId>> {
        let mut arts = self.arts_with_artboards(indices, locked_and_hidden);
        if locked_and_hidden || !self.artboards.iter().any(|a| a.locked) {
            return arts;
        }
        // The other locked artboards are all of them for an artboard that is not locked.
        let all = self.locked_artboards();
        for (&i, art) in indices.iter().zip(&mut arts).filter(|(_, art)| !art.is_empty()) {
            let own = self.artboards.get(i).is_some_and(|a| a.locked).then(|| self.locked_artboards_except(i));
            let locks = own.as_ref().unwrap_or(&all);
            art.retain(|id| !self.node(*id).is_some_and(|n| locks.holds(n)));
        }
        arts
    }
}

/// Gives `place` each object of layer `n` and of its sublayers that can go with an artboard, in paint order.
fn each_riding(n: &Node, locked_and_hidden: bool, place: &mut dyn FnMut(&Node)) {
    for c in n.children().into_iter().flatten().filter(|c| c.rides_with_artboard(locked_and_hidden)) {
        if c.is_layer() { each_riding(c, locked_and_hidden, place) } else { place(c) }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use craft_geom::shapes;

    use super::*;
    use crate::{Appearance, Artboard, locked_artboard_measures, visual_boxes_measured};

    fn add(d: &mut Document, r: Rect) -> NodeId {
        let n = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default_art());
        insert(d, n)
    }

    fn insert(d: &mut Document, n: Node) -> NodeId {
        let (id, layer) = (n.id, d.layers[0].id);
        d.insert(Some(layer), usize::MAX, n).unwrap();
        id
    }

    fn board(i: u32) -> Rect {
        let (x, y) = (f64::from(i % 5) * 150.0, f64::from(i / 5) * 150.0);
        Rect::new(x, y, x + 100.0, y + 100.0)
    }

    /// 20 artboards in rows of five. Each but every seventh holds two squares.
    fn grid() -> Document {
        let mut d = Document::new(100.0, 100.0);
        let first = d.artboards[0].clone();
        d.artboards = (0..20).map(|i| Artboard { id: i + 1, rect: board(i), ..first.clone() }).collect();
        for i in (0..20).filter(|i| i % 7 != 3) {
            let o = board(i).origin().to_vec2();
            add(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0) + o);
            add(&mut d, Rect::new(60.0, 60.0, 90.0, 80.0) + o);
        }
        d
    }

    /// The art of several artboards is that of each one asked for alone by [`Document::artboard_takes`], with each
    /// object measured once: art on two artboards, art that only touches an edge, art in the bleed, locked and
    /// hidden art, and art that also lies on a locked artboard.
    #[test]
    fn the_art_of_many_artboards_is_measured_once() {
        let mut d = grid();
        add(&mut d, Rect::new(80.0, 20.0, 170.0, 40.0)); // as much of it on the first artboard as on the second
        add(&mut d, Rect::new(90.0, 20.0, 230.0, 40.0)); // most of it on the second one
        add(&mut d, Rect::new(100.0, 20.0, 120.0, 40.0)); // touches the right edge
        add(&mut d, Rect::new(-4.0, 20.0, -1.0, 40.0)); // within the bleed
        let (locked, hidden) = (add(&mut d, Rect::new(30.0, 30.0, 40.0, 40.0)), add(&mut d, Rect::new(40.0, 30.0, 50.0, 40.0)));
        d.node_mut(locked).unwrap().locked = true;
        d.node_mut(hidden).unwrap().visible = false;
        for (bleed, lock) in [(0.0, None), (5.0, None), (5.0, Some(1))] {
            d.setup.bleed = [bleed; 4];
            d.artboards.iter_mut().enumerate().for_each(|(i, a)| a.locked = Some(i) == lock);
            // An index given twice, and one with no artboard.
            let indices: Vec<usize> = (0..20).rev().chain([1, 99]).collect();
            for all in [false, true] {
                let objects: Vec<&Node> = d.layers[0].children().unwrap().iter().map(|n| &**n).filter(|n| n.rides_with_artboard(all)).collect();
                let taken = |i: usize| -> Vec<NodeId> {
                    objects.iter().filter(|n| d.artboard_takes(i, n.geometric_bounds().unwrap())).map(|n| n.id).collect()
                };
                OBJECTS_PLACED.set(0);
                let arts = d.arts_with_artboards(&indices, all);
                assert_eq!(OBJECTS_PLACED.get(), objects.len(), "each object is measured once");
                assert_eq!(arts, indices.iter().map(|i| taken(*i)).collect::<Vec<_>>(), "bleed {bleed}, all {all}");
                assert!(arts[19].len() > 2 && arts[16].is_empty(), "artboard 1 has art and artboard 4 has none: {arts:?}");
                assert_eq!(arts[19].contains(&locked), all);

                let before = locked_artboard_measures();
                let moving = d.arts_moving_with(&indices, all);
                let measured = locked_artboard_measures() - before;
                let stays = |i: usize, id: &NodeId| !all && lock.is_some_and(|l| l != i) && d.locked_artboards_except(i).holds(d.node(*id).unwrap());
                let left = |i: &usize| -> Vec<NodeId> { taken(*i).into_iter().filter(|id| !stays(*i, id)).collect() };
                assert_eq!(moving, indices.iter().map(left).collect::<Vec<_>>(), "bleed {bleed}, all {all}, locked {lock:?}");
                assert!(measured <= objects.len(), "{measured} measured against the locked artboards");
                assert_eq!(measured > 0, lock.is_some() && !all);
            }
        }
    }

    /// In a column of artboards, the art of one is found without a comparison of each object with every artboard. Only
    /// the object that lies partly on it is compared with the others, one of which owns it.
    #[test]
    fn the_art_of_one_artboard_in_a_column_is_not_looked_for_on_the_others() {
        let mut d = Document::new(100.0, 100.0);
        let first = d.artboards[0].clone();
        let top = |i: u32| f64::from(i) * 120.0;
        d.artboards = (0..50).map(|i| Artboard { id: i + 1, rect: Rect::new(0.0, top(i), 100.0, top(i) + 100.0), ..first.clone() }).collect();
        let ids: Vec<NodeId> = (0..50).map(|i| add(&mut d, Rect::new(10.0, top(i) + 10.0, 30.0, top(i) + 30.0))).collect();
        // Most of it lies on the artboard at index 8.
        add(&mut d, Rect::new(40.0, top(7) + 90.0, 50.0, top(8) + 60.0));
        crate::boxes::BOXES_READ.set(0);
        assert_eq!(d.art_with_artboard(7, false), [ids[7]]);
        let read = crate::boxes::BOXES_READ.get();
        assert!(read > 0 && read <= ids.len() + 1 + d.artboards.len(), "{read} boxes read");

        // With all of them asked about, each object is compared with each artboard at most once.
        crate::boxes::BOXES_READ.set(0);
        let every: Vec<usize> = (0..50).collect();
        assert_eq!(d.arts_with_artboards(&every, false)[7], [ids[7]]);
        let read = crate::boxes::BOXES_READ.get();
        assert!(read > 0 && read <= (ids.len() + 1) * d.artboards.len(), "{read} boxes read");
    }

    /// Whether art lies on each of several artboards is what each one answers alone, and every object is measured at
    /// most once for all of them. Brush art is asked about once for an object that draws none.
    #[test]
    fn artboards_with_art_are_found_in_one_walk() {
        let mut d = grid();
        // The stroke ends half a point left of the artboard at index 3.
        add(&mut d, Rect::new(410.0, 20.0, 449.0, 40.0));
        // A clip group whose clip lies over the artboards at indices 10 and 11, with a member on the second one.
        let (clip, wide) = (Rect::new(20.0, 310.0, 240.0, 390.0), Rect::new(160.0, 320.0, 900.0, 340.0));
        let members = [clip, wide].map(|r| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default())));
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: members.to_vec(), clip: true });
        insert(&mut d, group);
        // An object whose brush art lies on the artboard at index 17, far from its path.
        let brushed = add(&mut d, Rect::new(-500.0, -500.0, -490.0, -490.0));
        let asked = Cell::new(0);
        let brush = |n: &Node, _: bool, area: Rect, _: bool| {
            asked.set(asked.get() + 1);
            n.id == brushed && Rect::new(310.0, 460.0, 320.0, 470.0).overlaps(area)
        };
        let rects: Vec<Rect> = d.artboards.iter().map(|a| a.rect).collect();
        let symbols = d.symbol_boxes();
        let alone: Vec<bool> = rects.iter().map(|r| d.artboards_have_art(&symbols, &[*r], &brush) == [true]).collect();
        let empty: Vec<usize> = (0..20).filter(|i| !alone[*i]).collect();
        assert_eq!(empty, [3, 10], "index 17 has brush art only");

        asked.set(0);
        let before = visual_boxes_measured();
        assert_eq!(d.artboards_have_art(&symbols, &rects, &brush), alone);
        let objects = d.layers[0].children().unwrap().len();
        assert!(visual_boxes_measured() - before <= objects + 2, "each object and member once");
        assert!(asked.get() <= objects + 4 + rects.len(), "{} questions about brush art", asked.get());

        let full = rects.iter().zip(&alone).filter(|(_, has)| **has).map(|(r, _)| *r);
        assert!(!d.any_artboard_without_art_with(&symbols, full, &brush));
        assert!(d.any_artboard_without_art_with(&symbols, rects.iter().copied(), &brush));
    }
}
