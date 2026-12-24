//! Where [`NineSliceMap::place`] and [`NineSliceMap::place_unclipped`] put the symbol instances
//! in symbol art, found without building the placed art.

use craft_geom::{Affine, Point, Rect};

use super::{MAX_SLICE_DEPTH, Nesting, NineSliceMap, finite, plain_paint};
use crate::pattern::MaskScope;
use crate::{Node, NodeKind, SymbolBoxes};

/// The symbol instances in symbol art, and the objects that hold them, each measured once. Every
/// 9-slice map of the symbol places them from here ([`NineSliceMap::instance_transforms`]).
pub struct InstancePieces {
    /// `None` when the art holds no instance.
    art: Option<Piece>,
    len: usize,
}

/// An object of symbol art that holds instances, as [`NineSliceMap::place`] and
/// [`NineSliceMap::place_unclipped`] place it. The boxes are geometric, in symbol space.
enum Piece {
    /// The art of an opacity mask that stays where it is ([`MaskScope::moves`]).
    Kept(Vec<Affine>),
    /// An object placed as one piece, with its instances and whether each moves with it: one in an
    /// opacity mask that stays does not.
    Whole { bounds: Option<Rect>, instances: Vec<(Affine, bool)> },
    /// An object whose opacity mask and members are placed one by one when it crosses a guide,
    /// unless the map clips and `whole_when_clipped` is set.
    Split { bounds: Option<Rect>, parts: Vec<Piece>, whole_when_clipped: bool },
}

impl InstancePieces {
    /// The instances in symbol art `art`, measured by `boxes` as [`NineSliceMap::place_with`]
    /// measures them.
    pub fn of(art: &Node, boxes: &SymbolBoxes) -> Self {
        let art = Piece::of(art, MaskScope::default(), boxes, Nesting::default());
        let len = art.as_ref().map_or(0, Piece::len);
        Self { art, len }
    }

    /// The objects gone through to place the instances: the instances and the groups, layers and
    /// paths split around them. Never more than the art has.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the art holds no instance.
    pub fn is_empty(&self) -> bool {
        self.art.is_none()
    }
}

impl Piece {
    /// `n`, whose masks move as `outer` says, nested as `at` says, following
    /// [`NineSliceMap::place_at`]; `None` when it holds no instance.
    fn of(n: &Node, outer: MaskScope, boxes: &SymbolBoxes, at: Nesting) -> Option<Self> {
        let path = matches!(n.kind, NodeKind::Compound { .. } | NodeKind::Path { .. });
        let splits = at.depth < MAX_SLICE_DEPTH && (path || matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }));
        if !splits {
            let mut instances = vec![];
            collect(n, outer, true, &mut instances);
            return (!instances.is_empty()).then(|| Self::Whole { bounds: n.geometric(Some(boxes)), instances });
        }
        let scope = outer.at(n);
        let mut parts = vec![];
        if let Some(mask) = n.extras().mask.as_deref() {
            if scope.moves(mask) {
                parts.extend(Self::of(&mask.art, scope.mask_art(), boxes, at.mask_art()));
            } else {
                let mut kept = vec![];
                collect(&mask.art, scope.mask_art(), false, &mut kept);
                if !kept.is_empty() {
                    parts.push(Self::Kept(kept.into_iter().map(|(xf, _)| xf).collect()));
                }
            }
        }
        let clip_at = n.clipping_path_index();
        let members = n.children().into_iter().flatten().enumerate();
        parts.extend(members.filter_map(|(k, c)| Self::of(c, scope, boxes, at.member(clip_at == Some(k)))));
        let whole_when_clipped = path && !at.clips && !plain_paint(n);
        (!parts.is_empty()).then(|| Self::Split { bounds: n.geometric(Some(boxes)), parts, whole_when_clipped })
    }

    fn len(&self) -> usize {
        match self {
            Self::Kept(instances) => instances.len(),
            Self::Whole { instances, .. } => instances.len(),
            Self::Split { parts, .. } => 1 + parts.iter().map(Self::len).sum::<usize>(),
        }
    }

    /// Add its instances to `out`, the object moved as a whole by `a`.
    fn moved(&self, a: Affine, out: &mut Vec<Affine>) {
        match self {
            Self::Kept(instances) => out.extend(instances),
            Self::Whole { instances, .. } => out.extend(instances.iter().map(|(xf, moves)| if *moves { a * *xf } else { *xf })),
            Self::Split { parts, .. } => parts.iter().for_each(|p| p.moved(a, out)),
        }
    }
}

/// Add the instances in `n`, in the scope `outer`, to `out`, each with whether it moves with the
/// object: `moves`, unless it is in an opacity mask that stays ([`MaskScope::moves`]).
fn collect(n: &Node, outer: MaskScope, moves: bool, out: &mut Vec<(Affine, bool)>) {
    let scope = outer.at(n);
    if let NodeKind::SymbolInstance { xf, .. } = &n.kind {
        out.push((*xf, moves));
    }
    if let Some(mask) = n.extras().mask.as_deref() {
        collect(&mask.art, scope.mask_art(), moves && scope.moves(mask), out);
    }
    for c in n.children().into_iter().flatten() {
        collect(c, scope, moves, out);
    }
}

impl NineSliceMap {
    /// The transforms of the instances in the art of `pieces` once [`Self::place`] or
    /// [`Self::place_unclipped`] places it, in order: an object before the art of its opacity mask,
    /// and that before its members.
    pub fn instance_transforms(&self, pieces: &InstancePieces) -> Vec<Affine> {
        let mut out = vec![];
        if let Some(art) = &pieces.art {
            self.place_piece(art, &mut out);
        }
        out
    }

    /// Add the instances in `piece` to `out`, placed as [`Self::place_at`] places the object.
    fn place_piece(&self, piece: &Piece, out: &mut Vec<Affine>) {
        let (Piece::Whole { bounds, .. } | Piece::Split { bounds, .. }) = piece else {
            piece.moved(Affine::IDENTITY, out);
            return;
        };
        let Some(b) = bounds.map(|b| self.natural.transform_rect_bbox(b)).filter(|b| finite(*b)) else {
            piece.moved(self.cell_at(Point::ZERO), out);
            return;
        };
        let (cols, rows) = (self.x.cells(b.x0, b.x1), self.y.cells(b.y0, b.y1));
        if cols[0] == cols[1] && rows[0] == rows[1] {
            piece.moved(self.cell_xf(cols[0], rows[0]), out);
            return;
        }
        if let Piece::Split { parts, whole_when_clipped, .. } = piece
            && !(self.clips && *whole_when_clipped)
        {
            parts.iter().for_each(|p| self.place_piece(p, out));
        } else {
            piece.moved(self.cell_xf(self.x.cell(b.center().x), self.y.cell(b.center().y)), out);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{FillRule, PathData, shapes};
    use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};

    use super::*;
    use crate::{Appearance, Document, OpacityMask, Symbol, SymbolNineSlice};

    fn path(d: &mut Document, r: Rect, paint: Paint) -> Node {
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
    }

    fn dot(d: &mut Document, x: f64, y: f64) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::translate((x, y)) })
    }

    fn group(d: &mut Document, members: Vec<Node>) -> Node {
        Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect())
    }

    fn masked(mut n: Node, art: Node, linked: bool) -> Node {
        let mut mask = OpacityMask::new(art, true);
        mask.linked = linked;
        n.extras_mut().mask = Some(Box::new(mask));
        n
    }

    /// The transforms of the instances in placed art, in the order of
    /// [`NineSliceMap::instance_transforms`].
    fn placed_instances(n: &Node) -> Vec<Affine> {
        let mut out = vec![];
        collect(n, MaskScope::default(), true, &mut out);
        out.into_iter().map(|(xf, _)| xf).collect()
    }

    /// The transforms match clipped and unclipped placement, for instances in one cell and across
    /// the guides, in groups, compound paths, live objects, graphs, linked and unlinked masks, and
    /// art past the slicing depth.
    #[test]
    fn instances_are_placed_as_in_the_placed_art() {
        let mut d = Document::new(400.0, 400.0);
        let square = path(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), Paint::solid(Color::BLACK));
        d.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(square) });
        let across = Rect::new(0.0, 40.0, 100.0, 60.0);
        let plain = Paint::solid(Color::BLACK);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let pair = |d: &mut Document| {
            let (a, b) = (dot(d, 2.0, 3.0), dot(d, 85.0, 80.0));
            group(d, vec![a, b])
        };
        let mut members = vec![path(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::None)];
        members.extend([dot(&mut d, 1.0, 1.0), dot(&mut d, 20.0, 45.0), pair(&mut d)]);
        for paint in [plain.clone(), gradient.clone()] {
            for linked in [true, false] {
                let (bar, mask) = (path(&mut d, across, paint.clone()), pair(&mut d));
                members.push(masked(bar, mask, linked));
            }
        }
        let (bar, mask) = (path(&mut d, across, plain.clone()), dot(&mut d, 2.0, 3.0));
        let other = path(&mut d, Rect::new(40.0, 70.0, 60.0, 80.0), plain);
        let children = vec![Arc::new(masked(bar, mask, true)), Arc::new(other)];
        let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero });
        compound.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
        members.push(compound.clone());
        // A clip group whose clipping path, painted with a gradient, lies above the art it clips.
        let mut clip_path = path(&mut d, across, compound.appearance.fill().unwrap().paint.clone());
        clip_path.set_clipping_path(true);
        let (clip_path, clipped) = (masked(clip_path, pair(&mut d), true), dot(&mut d, 20.0, 45.0));
        let mut clip = group(&mut d, vec![clipped, clip_path]);
        clip.set_clips(true);
        members.push(clip);
        for linked in [true, false] {
            let (shown, mask) = (pair(&mut d), pair(&mut d));
            members.push(masked(shown, mask, linked));
            // An instance that crosses a guide moves its linked mask along.
            let (shown, mask) = (dot(&mut d, 20.0, 70.0), pair(&mut d));
            members.push(masked(shown, mask, linked));
        }
        // A graph's design copies move their unlinked masks along, in one cell and across the guides.
        let mut copies = vec![];
        for (r, design) in [(across, true), (across, false), (Rect::new(2.0, 2.0, 12.0, 12.0), true)] {
            let (bar, mask) = (path(&mut d, r, Paint::solid(Color::BLACK)), pair(&mut d));
            let mut copy = masked(bar, mask, false);
            copy.extras_mut().graph_design_art = design;
            copies.push(copy);
        }
        let mut graph = group(&mut d, copies);
        graph.extras_mut().graph = Some(Box::default());
        members.push(graph);
        let live = pair(&mut d);
        members.push(Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(live)] }));
        // An instance in an object without a box takes the map of the cell at the origin.
        let (empty, mask) = (Node::path(d.alloc_id(), PathData::default(), Appearance::default()), pair(&mut d));
        members.push(masked(empty, mask, true));
        let mut deep = pair(&mut d);
        for _ in 0..=MAX_SLICE_DEPTH {
            deep = group(&mut d, vec![deep]);
        }
        members.push(deep);
        let art = Arc::new(group(&mut d, members));
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: art.clone() });
        d.set_symbol_nine_slice("S", Some(SymbolNineSlice::default()));

        let boxes = d.symbol_boxes().quick();
        let pieces = InstancePieces::of(&art, &boxes);
        let own = placed_instances(&art);
        assert!(!pieces.is_empty() && pieces.len() >= own.len() && pieces.len() <= art.count_with_masks());
        for xf in [Affine::scale_non_uniform(2.0, 1.5), Affine::rotate(0.5) * Affine::scale(3.0), Affine::scale(0.3)] {
            let map = boxes.slice_map("S", xf).unwrap();
            for map in [map, map.unclipped()] {
                let got = map.instance_transforms(&pieces);
                assert_eq!(got, placed_instances(&map.place_with(&art, &boxes)), "{xf:?}, clips={}", map.clips);
                assert_ne!(got, own);
            }
        }
        let square = InstancePieces::of(&d.symbols[0].art, &boxes);
        assert_eq!((square.is_empty(), square.len()), (true, 0));
    }
}
