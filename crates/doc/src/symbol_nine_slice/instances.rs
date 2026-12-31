//! Where [`NineSliceMap::place`] and [`NineSliceMap::place_unclipped`] put the symbol instances and the
//! live shapes with cut corners in symbol art, found without building the placed art.

use craft_geom::{Affine, Point, Rect};

use super::{MAX_SLICE_DEPTH, Nesting, NineSliceMap, finite, plain_paint};
use crate::pattern::MaskScope;
use crate::{LiveShape, Node, NodeKind, SymbolBoxes};

/// A cell of 9-slice guides, as its column and row from the top left: 0 to 2 each.
pub type SliceCell = (usize, usize);

/// The symbol instances in symbol art, and the objects that hold them, each measured once. Every
/// 9-slice map of the symbol places them from here ([`NineSliceMap::instance_transforms`]).
pub struct InstancePieces {
    /// `None` when the art holds no instance.
    art: Option<Piece>,
    len: usize,
}

/// The live shapes with cut corners in symbol art ([`LiveShape::cuts_corners`]), and the objects that
/// hold them, as [`InstancePieces`] has the instances ([`NineSliceMap::shape_cells`]).
pub struct CornerPieces(InstancePieces);

/// What a [`Piece`] tree collects.
#[derive(Clone, Copy, PartialEq)]
enum Collected {
    Instances,
    CutShapes,
}

impl Collected {
    /// The transform of `n` when it is collected. A shape has its place in its own path.
    fn transform(self, n: &Node) -> Option<Affine> {
        match (self, &n.kind) {
            (Self::Instances, NodeKind::SymbolInstance { xf, .. }) => Some(*xf),
            (Self::CutShapes, _) => n.live_shape().is_some_and(LiveShape::cuts_corners).then_some(Affine::IDENTITY),
            _ => None,
        }
    }
}

/// An object of symbol art that holds instances (or shapes, [`Collected`]), as [`NineSliceMap::place`]
/// and [`NineSliceMap::place_unclipped`] place it. The boxes are those that choose the cells
/// ([`SymbolBoxes::slicing_box`]), in symbol space.
enum Piece {
    /// The path of a shape itself, which the guides cut when it crosses one.
    Shape,
    /// The art of an opacity mask that stays where it is ([`MaskScope::moves`]).
    Kept(Vec<Affine>),
    /// An object placed as one piece, with its instances and whether each moves with it: one in an
    /// opacity mask that stays does not. With `cell_copies`, a map that clips draws the object in
    /// every cell it reaches, each copy placed by its cell.
    Whole { bounds: Option<Rect>, instances: Vec<(Affine, bool)>, cell_copies: bool },
    /// An object whose opacity mask and members are placed one by one when it crosses a guide,
    /// unless the map clips and `whole_when_clipped` is set.
    Split { bounds: Option<Rect>, parts: Vec<Piece>, whole_when_clipped: bool },
}

impl InstancePieces {
    /// The instances in symbol art `art`, measured by `boxes` as [`NineSliceMap::place_with`]
    /// measures them.
    pub fn of(art: &Node, boxes: &SymbolBoxes) -> Self {
        Self::collect(art, boxes, Collected::Instances)
    }

    fn collect(art: &Node, boxes: &SymbolBoxes, what: Collected) -> Self {
        let art = Piece::of(art, MaskScope::default(), boxes, Nesting::default(), what);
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

impl CornerPieces {
    /// The live shapes with cut corners in symbol art `art`, measured by `boxes` as
    /// [`InstancePieces::of`] measures the instances.
    pub fn of(art: &Node, boxes: &SymbolBoxes) -> Self {
        Self(InstancePieces::collect(art, boxes, Collected::CutShapes))
    }

    /// The objects gone through to place the shapes ([`InstancePieces::len`]): up to two for each object
    /// of the art.
    pub fn len(&self) -> usize {
        self.0.len
    }

    /// Whether the art holds no live shape with cut corners.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Piece {
    /// `n`, whose masks move as `outer` says, nested as `at` says, following
    /// [`NineSliceMap::place_at`]; `None` when it holds nothing of `what`.
    fn of(n: &Node, outer: MaskScope, boxes: &SymbolBoxes, at: Nesting, what: Collected) -> Option<Self> {
        let shapes = what == Collected::CutShapes;
        let path = matches!(n.kind, NodeKind::Compound { .. } | NodeKind::Path { .. });
        let splits = at.depth < MAX_SLICE_DEPTH && (path || matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }));
        if !splits {
            let mut instances = vec![];
            collect(n, outer, true, what, &mut instances);
            return (!instances.is_empty()).then(|| {
                let cell_copies = shapes && !at.clips && !boxes.draws_symbol_art(n);
                Self::Whole { bounds: boxes.slicing_box(n), instances, cell_copies }
            });
        }
        let scope = outer.at(n);
        let mut parts = vec![];
        if shapes && what.transform(n).is_some() {
            parts.push(Self::Shape);
        }
        if let Some(mask) = n.extras().mask.as_deref() {
            if scope.moves(mask) {
                parts.extend(Self::of(&mask.art, scope.mask_art(), boxes, at.mask_art(), what));
            } else {
                let mut kept = vec![];
                collect(&mask.art, scope.mask_art(), false, what, &mut kept);
                if !kept.is_empty() {
                    parts.push(Self::Kept(kept.into_iter().map(|(xf, _)| xf).collect()));
                }
            }
        }
        let clip_at = n.clipping_path_index();
        let members = n.children().into_iter().flatten().enumerate();
        parts.extend(members.filter_map(|(k, c)| Self::of(c, scope, boxes, at.member(clip_at == Some(k)), what)));
        // Without symbol art, a map that clips draws the object in the cells it reaches, so a shape in one
        // cell shows as that cell places it.
        let whole_when_clipped = path && !at.clips && !plain_paint(n) && !parts.is_empty() && (!shapes || boxes.draws_symbol_art(n));
        (!parts.is_empty()).then(|| Self::Split { bounds: boxes.slicing_box(n), parts, whole_when_clipped })
    }

    fn len(&self) -> usize {
        match self {
            Self::Shape => 1,
            Self::Kept(instances) => instances.len(),
            Self::Whole { instances, .. } => instances.len(),
            Self::Split { parts, .. } => 1 + parts.iter().map(Self::len).sum::<usize>(),
        }
    }

    /// Add its instances to `out`, each with the cell that places it: `cell`, which moves the object as
    /// a whole, or `None` for one that stays.
    fn moved(&self, cell: Option<SliceCell>, out: &mut Vec<(Affine, Option<SliceCell>)>) {
        match self {
            Self::Shape => out.push((Affine::IDENTITY, cell)),
            Self::Kept(instances) => out.extend(instances.iter().map(|xf| (*xf, None))),
            Self::Whole { instances, .. } => out.extend(instances.iter().map(|(xf, moves)| (*xf, cell.filter(|_| *moves)))),
            Self::Split { parts, .. } => parts.iter().for_each(|p| p.moved(cell, out)),
        }
    }
}

/// Add what `what` collects in `n`, in the scope `outer`, to `out`, each with whether it moves with the
/// object: `moves`, unless it is in an opacity mask that stays ([`MaskScope::moves`]).
fn collect(n: &Node, outer: MaskScope, moves: bool, what: Collected, out: &mut Vec<(Affine, bool)>) {
    let scope = outer.at(n);
    if let Some(xf) = what.transform(n) {
        out.push((xf, moves));
    }
    if let Some(mask) = n.extras().mask.as_deref() {
        collect(&mask.art, scope.mask_art(), moves && scope.moves(mask), what, out);
    }
    for c in n.children().into_iter().flatten() {
        collect(c, scope, moves, what, out);
    }
}

impl NineSliceMap {
    /// The transforms of the instances in the art of `pieces` once [`Self::place`] or
    /// [`Self::place_unclipped`] places it, in order: an object before the art of its opacity mask,
    /// and that before its members.
    pub fn instance_transforms(&self, pieces: &InstancePieces) -> Vec<Affine> {
        self.placed_pieces(pieces).into_iter().map(|(xf, cell)| cell.map_or(xf, |cell| self.slice_cell_xf(cell) * xf)).collect()
    }

    /// The cell whose map places each instance in the art of `pieces`, in the order of
    /// [`Self::instance_transforms`]; `None` for one in an opacity mask that stays where it is. The cells
    /// are the same for every instance transform of the symbol.
    pub fn instance_cells(&self, pieces: &InstancePieces) -> Vec<Option<SliceCell>> {
        self.placed_pieces(pieces).into_iter().map(|(_, cell)| cell).collect()
    }

    /// The cell whose map places each live shape of `pieces` whole, in the same order. `None` for one in
    /// an opacity mask that stays where it is, and for one that crosses a guide, which has no single
    /// cell. The cells are the same for every instance transform of the symbol.
    pub fn shape_cells(&self, pieces: &CornerPieces) -> Vec<Option<SliceCell>> {
        self.instance_cells(&pieces.0)
    }

    /// The cell that box `b`, in symbol space, lies in; `None` when it crosses a guide or is not finite.
    pub fn box_cell(&self, b: Rect) -> Option<SliceCell> {
        let b = self.natural.transform_rect_bbox(b);
        let (cols, rows) = (self.x.cells(b.x0, b.x1), self.y.cells(b.y0, b.y1));
        (finite(b) && cols[0] == cols[1] && rows[0] == rows[1]).then_some((cols[0], rows[0]))
    }

    /// The affine map of `cell`: symbol space → document space.
    pub fn slice_cell_xf(&self, (column, row): SliceCell) -> Affine {
        self.cell_xf(column, row)
    }

    fn placed_pieces(&self, pieces: &InstancePieces) -> Vec<(Affine, Option<SliceCell>)> {
        let mut out = vec![];
        if let Some(art) = &pieces.art {
            self.place_piece(art, &mut out);
        }
        out
    }

    /// Add the instances in `piece` to `out`, placed as [`Self::place_at`] places the object.
    fn place_piece(&self, piece: &Piece, out: &mut Vec<(Affine, Option<SliceCell>)>) {
        let (Piece::Whole { bounds, .. } | Piece::Split { bounds, .. }) = piece else {
            piece.moved(None, out);
            return;
        };
        let cell_of = |p: Point| (self.x.cell(p.x), self.y.cell(p.y));
        let Some(b) = bounds.map(|b| self.natural.transform_rect_bbox(b)).filter(|b| finite(*b)) else {
            piece.moved(Some(cell_of(self.natural * Point::ZERO)), out);
            return;
        };
        let (cols, rows) = (self.x.cells(b.x0, b.x1), self.y.cells(b.y0, b.y1));
        if cols[0] == cols[1] && rows[0] == rows[1] {
            piece.moved(Some((cols[0], rows[0])), out);
            return;
        }
        match piece {
            Piece::Split { parts, whole_when_clipped, .. } if !(self.clips && *whole_when_clipped) => {
                parts.iter().for_each(|p| self.place_piece(p, out));
            }
            Piece::Whole { cell_copies: true, .. } if self.clips => piece.moved(None, out),
            _ => piece.moved(Some(cell_of(b.center())), out),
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
        collect(n, MaskScope::default(), true, Collected::Instances, &mut out);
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

    /// A live shape with cut corners is placed by the cell its box lies in, also in a mask and in an
    /// object that is drawn once for each cell it reaches. One that crosses a guide has no cell, nor has
    /// one in a mask that stays where it is.
    #[test]
    fn live_shapes_with_cut_corners_have_the_cell_that_places_them() {
        let mut d = Document::new(400.0, 400.0);
        let plain = Paint::solid(Color::BLACK);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let card = |d: &mut Document, x: f64, y: f64, side: f64, paint: &Paint| {
            let mut n = path(d, Rect::new(0.0, 0.0, side, side), paint.clone());
            let xf = Affine::translate((x, y));
            let shape = LiveShape::Rectangle { w: side, h: side, radii: [2.0; 4], kinds: Default::default(), radii_relative: false, xf };
            let NodeKind::Path { path, live, .. } = &mut n.kind else { panic!("not a path") };
            (*path, *live) = (shape.to_path(), Some(Box::new(shape)));
            n
        };
        let mut members = vec![path(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::None)];
        members.extend([card(&mut d, 5.0, 5.0, 10.0, &plain), card(&mut d, 45.0, 5.0, 10.0, &plain), card(&mut d, 45.0, 45.0, 10.0, &gradient)]);
        members.extend([card(&mut d, 15.0, 45.0, 20.0, &plain), card(&mut d, 15.0, 45.0, 20.0, &gradient)]);
        for linked in [true, false] {
            let (bar, mask) = (path(&mut d, Rect::new(0.0, 40.0, 100.0, 60.0), plain.clone()), card(&mut d, 80.0, 45.0, 10.0, &plain));
            members.push(masked(bar, mask, linked));
        }
        let children = [(5.0, 80.0), (45.0, 80.0)].map(|(x, y)| Arc::new(card(&mut d, x, y, 10.0, &plain))).into();
        let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero });
        compound.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
        members.push(compound);
        let art = Arc::new(group(&mut d, members));
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: art.clone() });
        d.set_symbol_nine_slice("S", Some(SymbolNineSlice::default()));

        let boxes = d.symbol_boxes().quick();
        let pieces = CornerPieces::of(&art, &boxes);
        let want = [Some((0, 0)), Some((1, 0)), Some((1, 1)), None, None, Some((2, 1)), None, Some((0, 2)), Some((1, 2))];
        for xf in [Affine::scale_non_uniform(2.0, 1.5), Affine::scale(0.3)] {
            let map = boxes.slice_map("S", xf).unwrap();
            assert_eq!(map.shape_cells(&pieces), want, "{xf:?}");
        }
        assert!(!pieces.is_empty() && pieces.len() <= 2 * art.count_with_masks());

        // The box that chooses the cells can be larger than what shows: one across the guides, of an object
        // in the first cell, places the object and its mask apart.
        let (mut bar, mask) = (path(&mut d, Rect::new(5.0, 45.0, 15.0, 55.0), plain.clone()), card(&mut d, 80.0, 45.0, 10.0, &plain));
        bar.extras_mut().slicing_box = Some(Rect::new(5.0, 45.0, 95.0, 55.0));
        let frame = path(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Paint::None);
        let bar = masked(bar, mask, true);
        let art = Arc::new(group(&mut d, vec![frame, bar]));
        d.symbols.push(Symbol { dynamic: false, name: "Framed".into(), art: art.clone() });
        d.set_symbol_nine_slice("Framed", Some(SymbolNineSlice::default()));
        let boxes = d.symbol_boxes().quick();
        let map = boxes.slice_map("Framed", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        assert_eq!(map.shape_cells(&CornerPieces::of(&art, &boxes)), [Some((2, 1))], "the cell of the mask");
        assert!(CornerPieces::of(&path(&mut Document::new(10.0, 10.0), Rect::new(0.0, 0.0, 5.0, 5.0), Paint::None), &boxes).is_empty());
    }
}
