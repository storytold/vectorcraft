//! Symbol Options › Enable Guides for 9-Slice Scaling: two horizontal and two vertical guides cut
//! a symbol into nine sections, and when an instance is scaled the parts of the symbol outside the
//! guides are not scaled
//! ([helpx: maintain proportions while scaling symbols](https://helpx.adobe.com/illustrator/desktop/manage-objects/traces-mockups-symbols/maintain-proportions-while-scaling-symbols.html)).
//! New guides sit a quarter of the symbol's width and height in from each edge.
//!
//! VectorCraft's own rules: the corners keep their size, the top and bottom edges stretch only in
//! width, the left and right edges only in height, and the center in both. When the instance is
//! smaller than its two outer cells on an axis, both shrink in proportion and the center is empty.
//! The cells are sized along the symbol's own axes, and the instance's rotation, shear, reflection
//! and position then apply to them.
//!
//! A guide may lie outside the art, and the instance still scales, by the slices the art falls in
//! ([the help page](https://help.adobe.com/archive/en/illustrator/cs6/illustrator_reference.pdf),
//! Use 9-slice scaling section). VectorCraft's own rules for that: a guide past an edge of the art
//! cuts the art at that edge, so the outer cell on its side holds no art; with both guides of an
//! axis past opposite edges the art scales as a whole along it; with both past the same edge the
//! art lies in the outer cell at the other edge and keeps its size, from that edge of the instance,
//! or shrinks to the instance's width or height when the instance is smaller than the art.
//!
//! The guides are stored as fractions of the symbol's natural size, measured from the left and top
//! edges and from the right and bottom edges, so they survive resizing the art. A fraction below 0
//! puts a guide past its own edge, and one above 1 past the opposite edge; each lies within
//! ±[`MAX_GUIDE_FRACTION`], and the two guides of an axis keep their order. Stored under
//! [`SYMBOL_NINE_SLICE`] keyed by symbol name; symbols without 9-slice have no entry.
//!
//! [`NineSliceMap`] places such an instance's art for the canvas, bounds, Break Link, Expand and
//! the exporters ([`Document::place_symbol_art`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use craft_geom::{Affine, Anchor, CubicBez, FillRule, ParamCurve, PathData, Point, Rect, SubPath, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::Paint;

use crate::pattern::MaskScope;
use crate::{Appearance, Document, MAX_SYMBOL_NODES, Node, NodeId, NodeKind, SymbolBoxes};

mod instances;
pub use instances::{CornerPieces, InstancePieces, SliceCell};

/// The boxes that 9-slice guides cut in a copy of a document, by symbol name
/// ([`Document::keep_slice_boxes_of`]).
#[derive(Clone, Default)]
pub(crate) struct KeptSliceBoxes(Arc<HashMap<String, Rect>>);

impl KeptSliceBoxes {
    pub(crate) fn get(&self, name: &str) -> Option<Rect> {
        self.0.get(name).copied()
    }

    /// Whether these are the same boxes as `other`.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

/// How output places symbol art, not document content: two documents are equal whatever boxes they keep.
impl PartialEq for KeptSliceBoxes {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for KeptSliceBoxes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeptSliceBoxes")
    }
}

/// Document unknown key: `{ symbolName: [left, top, right, bottom] }`.
pub const SYMBOL_NINE_SLICE: &str = "symbolNineSlice";

/// The four 9-slice guides as fractions of the symbol's natural size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SymbolNineSlice {
    /// Left guide, from the left edge.
    pub left: f64,
    /// Top guide, from the top edge.
    pub top: f64,
    /// Right guide, from the right edge.
    pub right: f64,
    /// Bottom guide, from the bottom edge.
    pub bottom: f64,
}

impl Default for SymbolNineSlice {
    /// Each guide sits a quarter of the symbol's width or height in from its edge.
    fn default() -> Self {
        let q = 0.25;
        Self { left: q, top: q, right: q, bottom: q }
    }
}

/// The farthest a guide may lie from its edge, as a fraction of the symbol's width or height, in
/// either direction (VectorCraft's own rule).
pub const MAX_GUIDE_FRACTION: f64 = 16.0;

impl SymbolNineSlice {
    /// Guides from `[left, top, right, bottom]`; `None` unless each is finite and within
    /// ±[`MAX_GUIDE_FRACTION`], and the two on each axis leave a gap between them
    /// (`left + right < 1`, `top + bottom < 1`).
    pub fn new(left: f64, top: f64, right: f64, bottom: f64) -> Option<Self> {
        let ok = |v: f64| v.is_finite() && (-MAX_GUIDE_FRACTION..=MAX_GUIDE_FRACTION).contains(&v);
        (ok(left) && ok(top) && ok(right) && ok(bottom) && left + right < 1.0 && top + bottom < 1.0).then_some(Self { left, top, right, bottom })
    }

    /// Whether both guides of an axis lie at or past the same end of the art. All of the art is then in
    /// an outer cell, which keeps its size, so its box does not scale evenly.
    pub(crate) fn past_art(&self) -> bool {
        [self.left, self.top, self.right, self.bottom].iter().any(|guide| *guide >= 1.0)
    }

    pub fn to_value(self) -> Value {
        json!([self.left, self.top, self.right, self.bottom])
    }

    pub fn from_value(v: &Value) -> Option<Self> {
        let a = v.as_array()?;
        let n = |i: usize| a.get(i).and_then(Value::as_f64);
        if a.len() != 4 {
            return None;
        }
        Self::new(n(0)?, n(1)?, n(2)?, n(3)?)
    }
}

/// One of the four 9-slice guides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NineSliceGuide {
    Left,
    Top,
    Right,
    Bottom,
}

impl NineSliceGuide {
    pub const ALL: [Self; 4] = [Self::Left, Self::Top, Self::Right, Self::Bottom];
}

/// The narrowest center band a guide dragged toward the opposite guide leaves, as a fraction of
/// the art's width or height (VectorCraft's own rule).
pub const MIN_CENTER_BAND: f64 = 0.001;

/// The 9-slice guides of the symbol edited in symbol editing mode, over its art on the editing
/// layer ([`Document::edited_nine_slice`]).
#[derive(Clone, Debug, PartialEq)]
pub struct EditedNineSlice {
    /// The symbol's name.
    pub symbol: String,
    pub guides: SymbolNineSlice,
    /// The art's geometric box at its natural size.
    art: Rect,
    /// The art at its natural size → the document.
    to_doc: Affine,
}

impl EditedNineSlice {
    /// Guide `g` as a line across the art's box, from one edge to the other, in the document. A
    /// guide outside the art spans the art's height or width beside it.
    pub fn line(&self, g: NineSliceGuide) -> (Point, Point) {
        let (b, s) = (self.art, self.guides);
        let (a, c) = match g {
            NineSliceGuide::Left | NineSliceGuide::Right => {
                let x = if g == NineSliceGuide::Left { b.x0 + s.left * b.width() } else { b.x1 - s.right * b.width() };
                (Point::new(x, b.y0), Point::new(x, b.y1))
            }
            NineSliceGuide::Top | NineSliceGuide::Bottom => {
                let y = if g == NineSliceGuide::Top { b.y0 + s.top * b.height() } else { b.y1 - s.bottom * b.height() };
                (Point::new(b.x0, y), Point::new(b.x1, y))
            }
        };
        (self.to_doc * a, self.to_doc * c)
    }

    /// The four guides' lines: left, top, right, bottom.
    pub fn lines(&self) -> [(NineSliceGuide, Point, Point); 4] {
        NineSliceGuide::ALL.map(|g| {
            let (a, b) = self.line(g);
            (g, a, b)
        })
    }

    /// The guides with guide `g` moved across its axis to document point `p`. The guide may pass
    /// either edge of the art, up to [`MAX_GUIDE_FRACTION`] from its own edge, and stops
    /// [`MIN_CENTER_BAND`] short of the opposite guide, or where it is when the guides are already
    /// closer than that. A point that is not finite, or that gives a fraction that is not, leaves
    /// the guides as they are.
    pub fn moved(&self, g: NineSliceGuide, p: Point) -> SymbolNineSlice {
        let (b, mut out) = (self.art, self.guides);
        let q = self.to_doc.inverse() * p;
        let fit = |v: f64, other: f64, now: f64| {
            if v.is_finite() { v.clamp(-MAX_GUIDE_FRACTION, (1.0 - other - MIN_CENTER_BAND).min(MAX_GUIDE_FRACTION).max(now)) } else { now }
        };
        match g {
            NineSliceGuide::Left => out.left = fit((q.x - b.x0) / b.width(), out.right, out.left),
            NineSliceGuide::Right => out.right = fit((b.x1 - q.x) / b.width(), out.left, out.right),
            NineSliceGuide::Top => out.top = fit((q.y - b.y0) / b.height(), out.bottom, out.top),
            NineSliceGuide::Bottom => out.bottom = fit((b.y1 - q.y) / b.height(), out.top, out.bottom),
        }
        out
    }
}

/// The most objects [`NineSliceMap::place`] makes for each object of the art it places: an
/// object drawn in nine cells becomes a group of nine clip groups, each a clip path and a copy.
pub const MAX_SLICE_GROWTH: u64 = 28;

/// Places a symbol instance's art within [`MAX_SYMBOL_NODES`] objects, of which `used` are already
/// spent. `place` runs only when the budget has room for `most`, the most objects placing can make
/// (the art's object count, or [`NineSliceMap::most_placed`] when it is placed through 9-slice
/// guides), and returns the placed art and its object count, which `used` then grows by. `None`,
/// with `used` as it was, when the instance does not fit.
pub fn charge_symbol_art<T>(used: &mut u64, most: u64, place: impl FnOnce() -> (T, u64)) -> Option<T> {
    if used.saturating_add(most) > MAX_SYMBOL_NODES {
        return None;
    }
    let (art, placed) = place();
    let total = used.saturating_add(placed);
    if total > MAX_SYMBOL_NODES {
        return None;
    }
    *used = total;
    Some(art)
}

/// The effects that paint past the edges of what an object draws without reshaping it: drop
/// shadow, outer glow and Gaussian blur. [`NineSliceMap::place`] applies them once to all the
/// cells of art that crosses the guides.
pub const PAINTED_EFFECTS: [&str; 3] = ["stylize.dropShadow", "stylize.outerGlow", "blur.gaussian"];

/// How far an instance's scale on an axis may be from 1 and still leave its art unchanged.
const SCALE_EPS: f64 = 1e-9;

/// Whether the linear part of `m` is a rotation or reflection. Placing art by such an `m` before or
/// after its symbol instances are cut at their 9-slice guides draws the same.
pub fn keeps_slices(m: Affine) -> bool {
    let [a, b, c, d, _, _] = m.as_coeffs();
    (a.hypot(b) - 1.0).abs() < SCALE_EPS && (c.hypot(d) - 1.0).abs() < SCALE_EPS && (a * c + b * d).abs() < SCALE_EPS
}

/// Whether a transform with the linear part `[a, b, c, d]` keeps the length of the second axis and the
/// area, as a rotation, a reflection and a shear along the y axis do: art it places is at its natural
/// size, and 9-slice guides do not cut it ([`NineSliceMap::new`]).
pub(crate) fn keeps_size([a, b, c, d]: [f64; 4]) -> bool {
    (c.hypot(d) - 1.0).abs() < SCALE_EPS && ((a * d - b * c).abs() - 1.0).abs() < SCALE_EPS
}

/// Calls `f` with the name of each symbol that `n` shows, in its opacity masks and in the lines of
/// its type too.
pub(crate) fn shown_symbols<'a>(n: &'a Node, f: &mut dyn FnMut(&'a str)) {
    crate::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |n| match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => f(symbol),
        NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| f(&i.symbol)),
        _ => {}
    });
}

/// How deep [`NineSliceMap::place`] follows groups and opacity masks. Art deeper than this is
/// placed as one piece ([`NineSliceMap::place`] says how).
pub(crate) const MAX_SLICE_DEPTH: u32 = 64;

/// One axis of a 9-slice map: the three cells between the cuts and where each one goes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct AxisMap {
    /// The cuts in the art at its natural size: its start, the two guides, its end. A guide
    /// outside the art cuts it at the nearer end, so a cell can be empty.
    src: [f64; 4],
    /// Where the cuts go. The outer cells keep their length unless the scaled length is shorter
    /// than both together; then both shrink in proportion and the middle cell is empty. An empty
    /// cell's start is where the cell before it ends, so the map stays continuous.
    dst: [f64; 4],
}

impl AxisMap {
    /// The axis from `lo` to `hi` (`lo < hi`) with guides `near` and `far` (fractions of its
    /// length in from each end, `near + far < 1`; either may lie past an end), scaled by `k`
    /// (above 0). With both guides past the far end the art keeps its length from the scaled
    /// start, and with both past the near end it keeps its length up to the scaled end; when the
    /// scaled length is shorter than the art, the art shrinks to the scaled length.
    fn new(lo: f64, hi: f64, near: f64, far: f64, k: f64) -> Self {
        let len = hi - lo;
        let c1 = (lo + near * len).clamp(lo, hi);
        let c2 = (hi - far * len).clamp(c1, hi);
        let src = [lo, c1, c2, hi];
        let (a, b) = (c1 - lo, hi - c2);
        let (t0, t3) = (k * lo, k * hi);
        let room = t3 - t0;
        let (a, b) = if a + b <= room {
            (a, b)
        } else {
            let f = (room / (a + b)).max(0.0);
            (a * f, b * f)
        };
        let dst = if c2 > c1 {
            let t1 = t0 + a;
            [t0, t1, (t3 - b).max(t1), t3]
        } else if a > 0.0 {
            [t0, t0 + a, t0 + a, t3]
        } else {
            [t3 - b, t3 - b, t3 - b, t3]
        };
        Self { src, dst }
    }

    /// The cell `v` lies in; values outside the art belong to the outer cells.
    fn cell(&self, v: f64) -> usize {
        if v < self.src[1] {
            0
        } else if v < self.src[2] {
            1
        } else {
            2
        }
    }

    /// The first and last cells that the span `lo..hi` reaches. A span that ends on a guide does
    /// not reach the cell past it.
    fn cells(&self, lo: f64, hi: f64) -> [usize; 2] {
        let eps = 1e-9 * (self.src[3] - self.src[0]).abs().max(1.0);
        let first = if lo >= self.src[2] - eps {
            2
        } else if lo >= self.src[1] - eps {
            1
        } else {
            0
        };
        let last = if hi <= self.src[1] + eps {
            0
        } else if hi <= self.src[2] + eps {
            1
        } else {
            2
        };
        [first, last.max(first)]
    }

    /// The part of `lo..hi` in cell `i`, the outer cells reaching past the art; `None` when it is
    /// empty.
    fn part(&self, i: usize, lo: f64, hi: f64) -> Option<(f64, f64)> {
        let start = if i == 0 { lo } else { lo.max(self.src[i]) };
        let end = if i == 2 { hi } else { hi.min(self.src[i + 1]) };
        (start < end).then_some((start, end))
    }

    /// Cell `i`'s map, as (scale, offset).
    fn linear(&self, i: usize) -> (f64, f64) {
        let (s0, s1, d0, d1) = (self.src[i], self.src[i + 1], self.dst[i], self.dst[i + 1]);
        let k = if (s1 - s0).abs() > 1e-12 { (d1 - d0) / (s1 - s0) } else { 1.0 };
        (k, d0 - s0 * k)
    }

    fn map(&self, v: f64) -> f64 {
        let (k, o) = self.linear(self.cell(v));
        v * k + o
    }
}

/// How an instance of a symbol with 9-slice guides places its art: a map from symbol space to
/// document space that is affine within each of the nine cells and continuous across the guides.
/// The guides cut the art along the symbol's own axes; the instance's rotation, shear, reflection
/// and position apply after the cells are sized (VectorCraft's own rule).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NineSliceMap {
    /// Symbol space → the art at its natural size (an axis-aligned scale).
    natural: Affine,
    x: AxisMap,
    y: AxisMap,
    /// The instance's transform without its scale along the symbol's axes.
    outer: Affine,
    /// Whether [`Self::place`] draws art that crosses a guide in clip groups, one per cell.
    clips: bool,
    /// Whether transforming placed art keeps each object's existing box angle (sheared instances).
    keep_box_angle: bool,
    /// Whether the art is placed only to measure its geometric box ([`Self::for_geometric_box`]).
    geometric: bool,
}

impl NineSliceMap {
    /// The map for an instance placed by `xf` that shows art with natural-size transform
    /// `natural` and geometric bounds `art` (in symbol space). `None` when the guides are not ones
    /// [`SymbolNineSlice::new`] accepts, when the art or the transform is degenerate, or when the
    /// instance is at its natural size on both axes (then `xf` places the art as it is).
    pub fn new(guides: SymbolNineSlice, art: Rect, natural: Affine, xf: Affine) -> Option<Self> {
        let guides = SymbolNineSlice::new(guides.left, guides.top, guides.right, guides.bottom)?;
        let b = natural.transform_rect_bbox(art);
        if ![b.x0, b.y0, b.x1, b.y1].into_iter().all(f64::is_finite) || b.width() <= 1e-9 || b.height() <= 1e-9 {
            return None;
        }
        if natural.determinant().abs() < 1e-18 {
            return None;
        }
        let m = (xf * natural.inverse()).as_coeffs();
        if !m.into_iter().all(f64::is_finite) {
            return None;
        }
        // The linear part as (rotation or reflection) · (shear along the x axis) · (scale along the
        // symbol's axes): x scales by the length of the first column, y by the extent of the second
        // column across it, so a shear along x alone scales neither axis. A shear along y alone
        // keeps the second column's length and the area: it is the natural size too.
        let kx = m[0].hypot(m[1]);
        if kx <= 1e-12 {
            return None;
        }
        let (u, det) = ((m[0] / kx, m[1] / kx), m[0] * m[3] - m[1] * m[2]);
        if keeps_size([m[0], m[1], m[2], m[3]]) {
            return None;
        }
        let v = if det < 0.0 { (u.1, -u.0) } else { (-u.1, u.0) };
        let ky = m[2] * v.0 + m[3] * v.1;
        if ky <= 1e-12 || !ky.is_finite() || ((kx - 1.0).abs() < SCALE_EPS && (ky - 1.0).abs() < SCALE_EPS) {
            return None;
        }
        let h = (m[2] * u.0 + m[3] * u.1) / ky;
        let outer = Affine::new([u.0, u.1, v.0 + h * u.0, v.1 + h * u.1, m[4], m[5]]);
        let x = AxisMap::new(b.x0, b.x1, guides.left, guides.right, kx);
        let y = AxisMap::new(b.y0, b.y1, guides.top, guides.bottom, ky);
        Some(Self { natural, x, y, outer, clips: true, keep_box_angle: false, geometric: false })
    }

    /// Where a point of the symbol's art draws.
    pub fn map_point(&self, p: Point) -> Point {
        let q = self.natural * p;
        self.outer * Point::new(self.x.map(q.x), self.y.map(q.y))
    }

    /// The axes of the instance: its transform without its scale along the symbol's axes. The cells
    /// line up with these axes.
    pub(crate) fn axes(&self) -> Affine {
        self.outer
    }

    /// This map in the axes of the instance ([`Self::axes`]), without its rotation, shear, reflection
    /// and position.
    pub(crate) fn along_axes(&self) -> Self {
        Self { outer: Affine::IDENTITY, ..*self }
    }

    /// The affine map of the cell in column `i` and row `j`, from the art at its natural size to
    /// document space.
    fn cell_local(&self, i: usize, j: usize) -> Affine {
        let (kx, ox) = self.x.linear(i);
        let (ky, oy) = self.y.linear(j);
        self.outer * Affine::new([kx, 0.0, 0.0, ky, ox, oy])
    }

    /// The affine map of the cell in column `i` and row `j`: symbol space → document space.
    fn cell_xf(&self, i: usize, j: usize) -> Affine {
        self.cell_local(i, j) * self.natural
    }

    /// The affine maps of the cells that art with geometric box `art` in symbol space reaches:
    /// those of the cells that may draw part of it.
    pub fn cells_reached(&self, art: Rect) -> Vec<Affine> {
        let b = self.natural.transform_rect_bbox(art);
        let (cols, rows) = (self.x.cells(b.x0, b.x1), self.y.cells(b.y0, b.y1));
        (rows[0]..=rows[1]).flat_map(|j| (cols[0]..=cols[1]).map(move |i| (i, j))).map(|(i, j)| self.cell_xf(i, j)).collect()
    }

    /// The affine map of the cell that symbol-space point `p` lies in.
    pub fn cell_at(&self, p: Point) -> Affine {
        let q = self.natural * p;
        self.cell_xf(self.x.cell(q.x), self.y.cell(q.y))
    }

    /// A box that holds everything [`Self::place`] draws of art whose geometric box in symbol space
    /// is `art`, before strokes and effects: `art` placed by each of the nine cells' maps. An object
    /// that crosses a guide and draws symbol art is placed by the map of the cell its center is in,
    /// so it can draw outside the box the corner cells place `art` in.
    pub fn placement_bounds(&self, art: Rect) -> Rect {
        let mut b = self.cell_xf(0, 0).transform_rect_bbox(art);
        for j in 0..3 {
            for i in 0..3 {
                b = b.union(self.cell_xf(i, j).transform_rect_bbox(art));
            }
        }
        b
    }

    /// How much the map stretches the most stretched direction of the art in any of the nine cells.
    pub fn max_stretch(&self) -> f64 {
        let cells = (0..9).map(|n| crate::image_quad::max_stretch(self.cell_xf(n % 3, n / 3)));
        cells.fold(0.0, f64::max)
    }

    /// The linear maps from symbol space to document space that the nine cells use, each one once.
    /// A cell squeezed to nothing is left out, as nothing in it has an area to draw. So is one squeezed
    /// to next to nothing (at most a billionth of its size), whose art is too thin to show.
    pub fn cell_scales(&self) -> Vec<Affine> {
        // The cells of one axis with their own scale.
        let distinct = |axis: &AxisMap| {
            // A narrow middle cell can stretch without limit, so it does not decide what is nothing.
            let least = SCALE_EPS * (0..3).map(|i| axis.linear(i).0).fold(0.0, f64::max).min(1.0);
            let mut cells: Vec<(usize, f64)> = Vec::with_capacity(3);
            for i in 0..3 {
                let k = axis.linear(i).0;
                if k > least && !cells.iter().any(|(_, other)| (k - other).abs() <= SCALE_EPS * k.max(*other)) {
                    cells.push((i, k));
                }
            }
            cells
        };
        let (cols, rows) = (distinct(&self.x), distinct(&self.y));
        rows.iter().flat_map(|(j, _)| cols.iter().map(move |(i, _)| self.cell_xf(*i, *j).with_translation(Vec2::ZERO))).collect()
    }

    /// The guides in symbol space: the two x values and the two y values.
    fn cuts(&self) -> ([f64; 2], [f64; 2]) {
        let inv = self.natural.inverse();
        let a = inv * Point::new(self.x.src[1], self.y.src[1]);
        let b = inv * Point::new(self.x.src[2], self.y.src[2]);
        ([a.x, b.x], [a.y, b.y])
    }

    /// `path` (in symbol space) in document space. Each segment is cut where it crosses a guide
    /// (at most 12 cuts a segment) and each piece is placed by its cell's map, so the path's
    /// anchors and curves follow the map exactly. The result is still one path: a stroke along it
    /// is drawn once, without joins or caps at the guides.
    pub fn map_path(&self, path: &PathData) -> PathData {
        let (xs, ys) = self.cuts();
        let mut subs = Vec::with_capacity(path.subpaths.len());
        for sp in &path.subpaths {
            let n = sp.anchors.len();
            let Some(first) = sp.anchors.first() else { continue };
            let a0 = self.cell_at(first.p);
            let mut res = vec![Anchor { p: a0 * first.p, h_in: a0 * first.h_in, h_out: a0 * first.h_out, kind: first.kind }];
            for i in 0..sp.segment_count() {
                let line = sp.segment_is_line(i);
                let pieces = split(sp.segment(i), &xs, &ys);
                let count = pieces.len();
                let mut end_in = None;
                for (j, piece) in pieces.into_iter().enumerate() {
                    let a = self.cell_at(piece.eval(0.5));
                    let (p1, p2, p3) = (a * piece.p1, a * piece.p2, a * piece.p3);
                    if let Some(prev) = res.last_mut() {
                        prev.h_out = if line { prev.p } else { p1 };
                    }
                    let h_in = if line { p3 } else { p2 };
                    if j + 1 < count {
                        res.push(Anchor { p: p3, h_in, h_out: p3, kind: Default::default() });
                    } else {
                        end_in = Some(h_in);
                    }
                }
                let end = (i + 1) % n;
                let b = &sp.anchors[end];
                let ab = self.cell_at(b.p);
                let h_in = end_in.unwrap_or(ab * b.p);
                if end == 0 {
                    res[0].h_in = h_in;
                } else {
                    res.push(Anchor { p: ab * b.p, h_in, h_out: ab * b.h_out, kind: b.kind });
                }
            }
            subs.push(SubPath::new(res, sp.closed));
        }
        PathData::new(subs)
    }

    /// Symbol art `art` (in symbol space) placed in document space, its instances measured with
    /// the symbols of `doc`. VectorCraft's own rules:
    ///
    /// - An object whose geometric box lies in one cell is placed by that cell's map, so an
    ///   object in a corner keeps its size and stays as it is (live shapes, type and images
    ///   included). A stroke that reaches past a guide is drawn with its path, at its weight.
    /// - A path with solid or no paint that crosses a guide is cut at the guides
    ///   ([`Self::map_path`]); a live shape among them becomes a plain path.
    /// - Any other object that crosses a guide (type, images, live objects, paths painted with a
    ///   gradient or pattern) is drawn once in each cell it reaches, placed by that cell's map and
    ///   clipped to the cell, so its paint lines up across the guides.
    /// - The clipping path of a clip group or clipping layer keeps its shape, which the cells' clip
    ///   groups would not clip to: a path, with any paint, is cut at the guides as above, and any
    ///   other object but an image is placed by the map of the cell its center is in. An image's
    ///   cells cover its frame, so it is drawn in them as above. The same goes for what a group used
    ///   as a clipping path holds.
    /// - An object otherwise drawn in each cell that draws symbol art ([`draws_symbol_art_with`]: a
    ///   symbol instance, type with an inline graphic, a placed document, a brushed stroke, a 3D
    ///   effect that draws a symbol on a face the viewer sees, or a pattern whose tile draws any of
    ///   these, in it or in its opacity masks) is placed by the map
    ///   of the cell its center is in, and is not copied into each cell. So is art nested more than
    ///   64 levels deep that draws symbol art; other such art is clipped to the cells as above. A
    ///   path with solid or no paint is cut at the guides whatever its strokes' brushes, and stays
    ///   one path.
    ///
    /// Strokes keep their weight, as they do for any instance.
    pub fn place(&self, art: &Node, doc: &Document) -> Node {
        self.place_with(art, &doc.symbol_boxes().quick())
    }

    /// Return a copy of this map that keeps nested box angles when placing sheared art.
    pub fn keeping_box_angle(self, keep_box_angle: bool) -> Self {
        Self { keep_box_angle, ..self }
    }

    /// [`Self::place`] with the instances in `art` measured by `boxes`, quick boxes or boxes
    /// measuring symbol art.
    pub fn place_with(&self, art: &Node, boxes: &SymbolBoxes) -> Node {
        self.place_at(art, MaskScope::default(), boxes, Nesting::default(), None)
    }

    /// Place the art and record child-index paths to the groups enclosing the generated
    /// cells. Each such group and its cell groups add two levels around the copied art.
    /// Paths describe the placed artwork's children. Opacity masks hang off that tree.
    pub fn place_with_clip_groups(&self, art: &Node, boxes: &SymbolBoxes) -> (Node, Vec<Vec<usize>>) {
        let mut groups = ClipGroupPaths::default();
        let art = self.place_at(art, MaskScope::default(), boxes, Nesting::default(), Some(&mut groups));
        (art, groups.enclosing)
    }

    /// [`Self::place`] without clip groups, for writers that do not apply clipping (DXF, WMF):
    /// every path that crosses a guide is cut at the guides whatever its paint, and any other
    /// object that crosses one is placed by the map of the cell its center is in.
    pub fn place_unclipped(&self, art: &Node, doc: &Document) -> Node {
        Self { clips: false, ..*self }.place(art, doc)
    }

    /// The most objects [`Self::place`] makes of `art`, as [`Node::count_with_masks`] counts them
    /// (the art of opacity masks included), found without placing it: an object whose box lies in
    /// one cell counts its own objects, a path cut at the guides counts 1 and its mask, and an
    /// object drawn in clip groups counts one group plus a clip path and a copy for each cell its
    /// box reaches. That is never more than [`MAX_SLICE_GROWTH`] for each object of `art`.
    pub fn most_placed(&self, art: &Node, doc: &Document) -> u64 {
        self.most_placed_with(art, &doc.symbol_boxes().quick())
    }

    /// [`Self::most_placed`] with the instances in `art` measured by `boxes`, quick boxes or boxes
    /// measuring symbol art.
    pub fn most_placed_with(&self, art: &Node, boxes: &SymbolBoxes) -> u64 {
        self.most_at(art, MaskScope::default(), boxes, Nesting::default())
    }

    /// [`Self::place_with`] for `part`, one object of symbol art placed by itself: `clips` when it
    /// is, or lies in, the clipping path of a container of that art, so that it is placed as it is
    /// with that art.
    pub(crate) fn place_part(&self, part: &Node, clips: bool, boxes: &SymbolBoxes) -> Node {
        self.place_nested(part, Nesting { clips, ..Nesting::default() }, boxes)
    }

    /// [`Self::most_placed_with`] for what [`Self::place_part`] makes.
    pub(crate) fn most_part(&self, part: &Node, clips: bool, boxes: &SymbolBoxes) -> u64 {
        self.most_nested(part, Nesting { clips, ..Nesting::default() }, boxes)
    }

    /// [`Self::place_with`] for `part`, one object of symbol art that lies in that art as `at` says.
    pub(crate) fn place_nested(&self, part: &Node, at: Nesting, boxes: &SymbolBoxes) -> Node {
        self.place_at(part, MaskScope::default(), boxes, at, None)
    }

    /// [`Self::most_placed_with`] for what [`Self::place_nested`] makes.
    pub(crate) fn most_nested(&self, part: &Node, at: Nesting, boxes: &SymbolBoxes) -> u64 {
        self.most_at(part, MaskScope::default(), boxes, at)
    }

    /// The affine map that [`Self::place`] and [`Self::place_unclipped`] move object `n` by as one
    /// piece, with everything in it: the map of the cell its box lies in, or of the cell at the
    /// origin when it has no box. `None` when its box crosses a guide.
    pub fn one_cell(&self, n: &Node, doc: &Document) -> Option<Affine> {
        self.one_cell_with(n, &doc.symbol_boxes().quick())
    }

    /// [`Self::one_cell`] with the instances in `n` measured by `boxes`.
    pub(crate) fn one_cell_with(&self, n: &Node, boxes: &SymbolBoxes) -> Option<Affine> {
        let Some(b) = boxes.slicing_box(n).map(|b| self.natural.transform_rect_bbox(b)).filter(|b| finite(*b)) else {
            return Some(self.cell_at(Point::ZERO));
        };
        let (cols, rows) = (self.x.cells(b.x0, b.x1), self.y.cells(b.y0, b.y1));
        (cols[0] == cols[1] && rows[0] == rows[1]).then(|| self.cell_xf(cols[0], rows[0]))
    }

    /// [`Self::most_placed`] for [`Self::place_unclipped`]: the most objects it makes of `art`.
    pub fn most_placed_unclipped(&self, art: &Node, doc: &Document) -> u64 {
        Self { clips: false, ..*self }.most_placed(art, doc)
    }

    /// This map placing without clip groups, as [`Self::place_unclipped`] does.
    pub fn unclipped(&self) -> Self {
        Self { clips: false, ..*self }
    }

    /// This map for placing art only to measure its geometric box. A clip group is measured by its clip
    /// path, and the clip paths that [`Self::place`] draws art in hold its strokes too. The returned map
    /// trims them to the shapes in them, and cuts gradient and pattern paths at the guides where
    /// [`Self::cuts_whole`] allows it. A cell whose shapes have no finite box stays whole. Art with
    /// no geometric box makes no cells when scaling does not rebuild it.
    pub(crate) fn for_geometric_box(&self) -> Self {
        Self { geometric: true, ..*self }
    }

    /// [`Self::most_placed`] for `n` in `outer`, nested as `at` says, following [`Self::place_at`].
    fn most_at(&self, n: &Node, outer: MaskScope, boxes: &SymbolBoxes, at: Nesting) -> u64 {
        let whole = n.count_with_masks() as u64;
        let Some(b) = boxes.slicing_box(n).map(|b| self.natural.transform_rect_bbox(b)).filter(|b| finite(*b)) else {
            return whole;
        };
        let (cols, rows) = (self.x.cells(b.x0, b.x1), self.y.cells(b.y0, b.y1));
        if cols[0] == cols[1] && rows[0] == rows[1] {
            return whole;
        }
        if at.depth >= MAX_SLICE_DEPTH {
            return if at.clips { whole } else { self.most_clipped(n, boxes, b) };
        }
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => self.most_container(n, outer, boxes, at),
            NodeKind::Compound { .. } if self.cuts_whole(n, boxes, at) => self.most_container(n, outer, boxes, at),
            NodeKind::Path { .. } if self.cuts_whole(n, boxes, at) => self.most_mask(n, outer.at(n), boxes, at).saturating_add(1),
            _ if at.clips && !matches!(n.kind, NodeKind::Image(_)) => whole,
            _ => self.most_clipped(n, boxes, b),
        }
    }

    /// Whether the path or compound path `n` can be cut at the guides and kept as one object.
    /// Geometric measurement can also cut a gradient or pattern path this way if it draws no symbol
    /// art, scaling does not rebuild its outline, and every cell map is nonsingular.
    fn cuts_whole(&self, n: &Node, boxes: &SymbolBoxes, at: Nesting) -> bool {
        !self.clips
            || at.clips
            || plain_paint(n)
            || (self.geometric
                && !boxes.draws_symbol_art(n)
                && !boxes.rebuilds_when_scaled(n)
                && !(0..3).any(|j| (0..3).any(|i| singular_cell(self.cell_local(i, j)))))
    }

    /// [`Self::most_placed`] for a container placed by [`Self::container`].
    fn most_container(&self, n: &Node, outer: MaskScope, boxes: &SymbolBoxes, at: Nesting) -> u64 {
        let scope = outer.at(n);
        let own = self.most_mask(n, scope, boxes, at).saturating_add(1);
        let clip_at = n.clipping_path_index();
        // As [`Self::container`] places it: a layer's ruler guides left out.
        let children = n.children().into_iter().flatten().enumerate().filter(|(_, c)| !c.is_ruler_guide());
        children.fold(own, |sum, (k, c)| sum.saturating_add(self.most_at(c, scope, boxes, at.member(clip_at == Some(k)))))
    }

    /// [`Self::most_placed`] for the opacity mask of `n`, in `scope`, as [`Self::place_mask`]
    /// places it: one that moves with `n` through the map, another as it is.
    fn most_mask(&self, n: &Node, scope: MaskScope, boxes: &SymbolBoxes, at: Nesting) -> u64 {
        match n.extras().mask.as_ref() {
            Some(m) if scope.moves(m) => self.most_at(&m.art, scope.mask_art(), boxes, at.mask_art()),
            Some(m) => m.art.count_with_masks() as u64,
            None => 0,
        }
    }

    /// [`Self::most_placed`] for an object placed by [`Self::clipped`], whose box at the natural
    /// size is `b`.
    fn most_clipped(&self, n: &Node, boxes: &SymbolBoxes, b: Rect) -> u64 {
        let whole = n.count_with_masks() as u64;
        if !self.clips || boxes.draws_symbol_art(n) {
            return whole;
        }
        let (cols, rows) = self.clip_cells(n, boxes, b).0;
        let cells = ((cols[1] - cols[0] + 1) * (rows[1] - rows[0] + 1)) as u64;
        cells.saturating_mul(whole.saturating_add(2)).saturating_add(1)
    }

    /// The columns and rows that [`Self::clipped`] draws `n` in, and the box it clips: `n`'s visual
    /// box at the natural size joined with its geometric box `b`.
    fn clip_cells(&self, n: &Node, boxes: &SymbolBoxes, b: Rect) -> (([usize; 2], [usize; 2]), Rect) {
        let v = n.visual(Some(boxes)).map(|v| self.natural.transform_rect_bbox(v)).filter(|v| finite(*v)).map_or(b, |v| v.union(b));
        ((self.x.cells(v.x0, v.x1), self.y.cells(v.y0, v.y1)), v)
    }

    /// The box along the cell's axes of the shapes `n` shows within `area`, the cell the art is drawn
    /// in. `local` maps the cell to document space and `at_rest` is the box at the natural size.
    /// When `at_rest` is `None`, this measures a copy placed by `local` to account for rebuilt live
    /// corners and Repeat layouts and allows for rounding in that measurement. An unavailable or
    /// non-finite box leaves all of `area`. Returns `None` when the shapes lie outside the cell.
    fn shape_area(&self, n: &Node, outer: MaskScope, boxes: &SymbolBoxes, local: Affine, at_rest: Option<Rect>, area: Rect) -> Option<Rect> {
        let laid_out = || {
            boxes.charge_cell(n)?;
            transformed_in(outer, n, local * self.natural, self.keep_box_angle).bounds_in_frame(boxes, local.inverse(), false)
        };
        let Some(shape) = at_rest.or_else(laid_out).filter(|b| finite(*b)) else { return Some(area) };
        let tolerance = if at_rest.is_some() { 0.0 } else { 1e-12 };
        let (x0, x1) = shared_span(area.x0, area.x1, shape.x0, shape.x1, tolerance)?;
        let (y0, y1) = shared_span(area.y0, area.y1, shape.y0, shape.y1, tolerance)?;
        Some(Rect::new(x0, y0, x1, y1))
    }

    /// `n`, whose masks move as `outer` says, placed through the map, nested as `at` says.
    fn place_at(&self, n: &Node, outer: MaskScope, boxes: &SymbolBoxes, at: Nesting, groups: Option<&mut ClipGroupPaths>) -> Node {
        let Some(b) = boxes.slicing_box(n).map(|b| self.natural.transform_rect_bbox(b)).filter(|b| finite(*b)) else {
            return transformed_in(outer, n, self.cell_at(Point::ZERO), self.keep_box_angle);
        };
        let (cols, rows) = (self.x.cells(b.x0, b.x1), self.y.cells(b.y0, b.y1));
        if cols[0] == cols[1] && rows[0] == rows[1] {
            return transformed_in(outer, n, self.cell_xf(cols[0], rows[0]), self.keep_box_angle);
        }
        let center = self.center_xf(b);
        if at.depth >= MAX_SLICE_DEPTH {
            return if at.clips { transformed_in(outer, n, center, self.keep_box_angle) } else { self.clipped(n, outer, boxes, b, at, groups) };
        }
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => self.container(n, outer, boxes, at, center, groups),
            NodeKind::Compound { .. } if self.cuts_whole(n, boxes, at) => self.container(n, outer, boxes, at, center, groups),
            NodeKind::Path { path: src, .. } if self.cuts_whole(n, boxes, at) => {
                let mut out = n.clone();
                let sc = crate::node::Scaling { keep_box_angle: self.keep_box_angle, ..crate::node::Scaling::default() };
                out.transform(center, sc);
                if let NodeKind::Path { path, live, .. } = &mut out.kind {
                    *path = self.map_path(src);
                    *live = None;
                }
                self.place_mask(n, &mut out, outer.at(n), boxes, at);
                out
            }
            _ if at.clips && !matches!(n.kind, NodeKind::Image(_)) => transformed_in(outer, n, center, self.keep_box_angle),
            _ => self.clipped(n, outer, boxes, b, at, groups),
        }
    }

    /// The map of the cell that the center of `b`, a box at the natural size, lies in.
    fn center_xf(&self, b: Rect) -> Affine {
        self.cell_xf(self.x.cell(b.center().x), self.y.cell(b.center().y))
    }

    /// Group, layer or compound path `n`: its members placed one by one, the container itself
    /// (its gradients and frames) by `center`.
    fn container(
        &self,
        n: &Node,
        outer: MaskScope,
        boxes: &SymbolBoxes,
        at: Nesting,
        center: Affine,
        mut groups: Option<&mut ClipGroupPaths>,
    ) -> Node {
        let scope = outer.at(n);
        let clip_at = n.clipping_path_index();
        let painted = at.painted || (matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.appearance.paints_members());
        let mut out = n.clone();
        // The shape of a compound path fits its gradients, as a path's does. Without the children
        // there is none to fit them to.
        if matches!(n.kind, NodeKind::Compound { .. }) && !crate::node::keeps_gradient_fit(center) {
            out.pin_gradients();
        }
        let kids = out.children_mut().map(std::mem::take).unwrap_or_default();
        let sc = crate::node::Scaling { keep_box_angle: self.keep_box_angle, ..crate::node::Scaling::default() };
        out.transform(center, sc);
        if let Some(children) = out.children_mut() {
            // A ruler guide of a layer is not art: it is not placed.
            for (i, (k, child)) in kids.iter().enumerate().filter(|(_, c)| !c.is_ruler_guide()).enumerate() {
                if let Some(groups) = &mut groups {
                    groups.path.push(i);
                }
                let clips = clip_at == Some(k);
                let member = Nesting { painted: painted || clips, ..at.member(clips) };
                children.push(Arc::new(self.place_at(child, scope, boxes, member, groups.as_deref_mut())));
                if let Some(groups) = &mut groups {
                    groups.path.pop();
                }
            }
        }
        self.place_mask(n, &mut out, scope, boxes, at);
        out
    }

    /// The opacity mask of `src`, in `scope`, placed through the map into `out` when it moves with
    /// `src`; another stays where it is, as [`Node::transform`] leaves it.
    fn place_mask(&self, src: &Node, out: &mut Node, scope: MaskScope, boxes: &SymbolBoxes, at: Nesting) {
        if let Some(m) = src.extras().mask.as_ref().filter(|m| scope.moves(m))
            && let Some(dst) = out.extras_if_any().and_then(|e| e.mask.as_mut())
        {
            dst.art = Arc::new(self.place_at(&m.art, scope.mask_art(), boxes, at.mask_art(), None));
        }
    }

    /// `n`, whose box at the natural size is `b`, drawn in each cell it reaches: a clip group of
    /// the cell around a copy placed by the cell's map, all in a group with `n`'s id. `n` placed
    /// by the cell of its center when it draws symbol art ([`SymbolBoxes::draws_symbol_art`]), and in
    /// [`Self::place_unclipped`].
    /// The clip groups and clip paths take the angle of the cell map that places them. The group
    /// and each copy keep `n`'s box angle, turned by the map that places them.
    /// For geometric measurement, art with no box makes no cells when scaling does not rebuild it.
    /// Cells are skipped when geometric work runs out, except when measuring drawn envelopes.
    ///
    /// The drop shadows, outer glows and blurs ([`PAINTED_EFFECTS`]) at the end of `n`'s own
    /// effects, after its last other visible effect, go on that group with its opacity, blending
    /// mode and isolation, and the group applies them to the copies together: they reach past the
    /// outer cells instead of being clipped to them. Its other effects stay on each copy, in their
    /// order before the moved ones, so effects that reshape it do not reshape the cells' clip
    /// paths, and effects that follow its outline follow the copy's.
    fn clipped(&self, n: &Node, outer: MaskScope, boxes: &SymbolBoxes, b: Rect, at: Nesting, groups: Option<&mut ClipGroupPaths>) -> Node {
        let center = self.center_xf(b);
        if !self.clips || boxes.draws_symbol_art(n) {
            return transformed_in(outer, n, center, self.keep_box_angle);
        }
        let mut piece = n.clone();
        let own = &mut piece.appearance.effects;
        let keep = own.iter().rposition(|e| e.visible && !PAINTED_EFFECTS.contains(&e.id.as_str())).map_or(0, |i| i + 1);
        let effects = own.split_off(keep);
        let (opacity, blend, isolate) = (piece.opacity, piece.blend, piece.isolate);
        if !effects.is_empty() {
            (piece.opacity, piece.blend, piece.isolate) = (1.0, vectorcraft_color::BlendMode::Normal, false);
        }
        let n = &piece;
        let ((cols, rows), v) = self.clip_cells(n, boxes, b);
        let pruned = self.geometric.then(|| boxes.pruned_in(n, at.painted)).flatten();
        let shown = pruned.as_ref().unwrap_or(n);
        let settled = self.geometric && !boxes.rebuilds_when_scaled(shown);
        let at_rest = settled.then(|| shown.geometric(Some(boxes))).flatten().map(|b| self.natural.transform_rect_bbox(b));
        let rows = (!settled || at_rest.is_some()).then_some(rows[0]..=rows[1]);
        // Boxes that measure drawn envelopes take the work of a cell from another allowance.
        let uses_geometric_work = self.geometric && !boxes.measures_drawn_envelopes();
        let mut cells = Vec::with_capacity(9);
        'rows: for j in rows.into_iter().flatten() {
            for i in cols[0]..=cols[1] {
                if uses_geometric_work && boxes.geometric_work_limit_hit() {
                    break 'rows;
                }
                // Level lines without strokes have a box without a height, which counts in a geometric box.
                let part = |axis: &AxisMap, i, lo, hi| axis.part(i, lo, hi).or_else(|| (self.geometric && lo == hi).then_some((lo, hi)));
                let (Some((x0, x1)), Some((y0, y1))) = (part(&self.x, i, v.x0, v.x1), part(&self.y, j, v.y0, v.y1)) else { continue };
                let local = self.cell_local(i, j);
                if singular_cell(local) {
                    continue;
                }
                let area = Rect::new(x0, y0, x1, y1);
                let area = if self.geometric { self.shape_area(shown, outer, boxes, local, at_rest, area) } else { Some(area) };
                let Some(area) = area.filter(|_| !(uses_geometric_work && boxes.geometric_work_limit_hit())) else { continue };
                let mut copy = transformed_in(outer, n, local * self.natural, self.keep_box_angle);
                copy.set_clipping_path(false);
                let mut area = shapes::rectangle(area);
                area.transform(local);
                let mut clip = Node::new(NodeId(0), NodeKind::Path { path: area, rule: FillRule::NonZero, live: None, clipping: true, guide: false });
                clip.appearance = Appearance::default().into();
                clip.bbox_angle = if self.keep_box_angle { 0.0 } else { crate::orient::transformed_angle(0.0, local) };
                let mut cell = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(copy)], clip: true });
                cell.bbox_angle = if self.keep_box_angle { 0.0 } else { crate::orient::transformed_angle(0.0, local) };
                cells.push(Arc::new(cell));
            }
        }
        if let Some(groups) = groups
            && !cells.is_empty()
        {
            groups.enclosing.push(groups.path.clone());
        }
        let mut out = Node::group(n.id, cells);
        out.set_clipping_path(n.is_clipping_path());
        out.bbox_angle = if self.keep_box_angle { n.bbox_angle } else { crate::orient::transformed_angle(n.bbox_angle, center) };
        out.visible = n.visible;
        out.locked = n.locked;
        out.name = n.name.clone();
        out.knockout_shape = n.knockout_shape;
        if !effects.is_empty() {
            out.appearance.effects = effects;
            (out.opacity, out.blend, out.isolate) = (opacity, blend, isolate);
        }
        out
    }
}

/// Where an object lies in the art [`NineSliceMap::place_at`] goes down through.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Nesting {
    /// How many containers and opacity masks are around it.
    pub(crate) depth: u32,
    /// Whether it is the clipping path of a clip group or clipping layer, or lies in one.
    pub(crate) clips: bool,
    /// Whether a group or layer around it paints its members along their shapes, or it lies in a
    /// clipping path: its clip groups without art then count in its box
    /// ([`crate::symbols::without_undrawn_members`]).
    pub(crate) painted: bool,
}

impl Nesting {
    /// A member of an object nested so: `clips` for its clipping path.
    fn member(self, clips: bool) -> Self {
        Self { depth: self.depth + 1, clips: self.clips || clips, ..self }
    }

    /// The art of its opacity mask.
    fn mask_art(self) -> Self {
        Self { depth: self.depth + 1, clips: false, painted: false }
    }
}

#[derive(Default)]
struct ClipGroupPaths {
    path: Vec<usize>,
    enclosing: Vec<Vec<usize>>,
}

/// `n` moved by `a`, its strokes at their own weight.
pub(crate) fn transformed(n: &Node, a: Affine) -> Node {
    transformed_in(MaskScope::default(), n, a, false)
}

/// [`transformed`] for `n` in `outer`, optionally keeping nested box angles on sheared transforms.
fn transformed_in(outer: MaskScope, n: &Node, a: Affine, keep_box_angle: bool) -> Node {
    let mut out = n.clone();
    let sc = crate::node::Scaling { keep_box_angle, ..crate::node::Scaling::default() };
    outer.transform(&mut out, a, sc);
    out
}

/// Whether the cell map has too small a determinant to place a clipped copy.
fn singular_cell(local: Affine) -> bool {
    local.determinant().abs() < 1e-18
}

fn finite(b: Rect) -> bool {
    [b.x0, b.y0, b.x1, b.y1].into_iter().all(f64::is_finite)
}

/// The span the shape shares with the cell, allowing a gap within `relative_tolerance` times the
/// largest absolute cell endpoint or 1, whichever is larger.
fn shared_span(cell_lo: f64, cell_hi: f64, shape_lo: f64, shape_hi: f64, relative_tolerance: f64) -> Option<(f64, f64)> {
    let (lo, hi) = (cell_lo.max(shape_lo), cell_hi.min(shape_hi));
    let tolerance = relative_tolerance * cell_lo.abs().max(cell_hi.abs()).max(1.0);
    (lo - hi <= tolerance).then(|| (lo.clamp(cell_lo, cell_hi), hi.max(lo).clamp(cell_lo, cell_hi)))
}

/// Whether `n`'s own fills and strokes are solid or empty (no gradient or pattern).
pub(crate) fn plain_paint(n: &Node) -> bool {
    n.appearance.items.iter().all(|i| matches!(i.paint(), Paint::None | Paint::Solid { .. }))
}

/// Whether the type path of `n` draws symbol art when the type draws: `n` is type whose path has a
/// visible brushed stroke, or a visible fill or stroke with a pattern that `tile` says draws symbol
/// art. Type in perspective draws no paint of its path.
pub(crate) fn type_path_draws_symbols(n: &Node, mut tile: impl FnMut(&str) -> bool) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    if n.extras().perspective.is_some() {
        return false;
    }
    let draws = |i: &crate::AppearanceItem| {
        if !i.visible() || i.opacity() <= 0.0 {
            return false;
        }
        if let crate::AppearanceItem::Stroke(s) = i {
            if s.width <= 0.0 || s.paint.is_none() {
                return false;
            }
            if s.brush.is_some() {
                return true;
            }
        }
        if let Paint::Pattern { pattern, .. } = i.paint() { tile(pattern) } else { false }
    };
    t.type_path_appearance().is_some_and(|a| a.items.iter().any(draws))
}

/// Does a 3D effect of an object, or of its fills, strokes or type path, draw the art of a symbol of the
/// document on a face the viewer sees? Effects are evaluated above this crate, so the engine registers
/// one with [`set_draws_mapped_symbols`].
pub type DrawsMappedSymbols = fn(&Document, &Node) -> bool;

static DRAWS_MAPPED_SYMBOLS: OnceLock<DrawsMappedSymbols> = OnceLock::new();

/// Register how 9-slice guides tell whether an object's 3D effects draw symbol art (the first
/// registration stays).
pub fn set_draws_mapped_symbols(f: DrawsMappedSymbols) {
    // Already set: the same engine, registered by another session.
    let _ = DRAWS_MAPPED_SYMBOLS.set(f);
}

/// Whether the 3D effects of `n` draw symbol art ([`DrawsMappedSymbols`]). `false` for an object
/// without effects, and when nothing is registered.
pub(crate) fn draws_mapped_symbols(doc: &Document, n: &Node) -> bool {
    has_visible_effects(n) && DRAWS_MAPPED_SYMBOLS.get().is_some_and(|draws| draws(doc, n))
}

/// Whether an object, its paint layers, or its type path has any visible effect.
pub(crate) fn has_visible_effects(n: &Node) -> bool {
    let has_effects = |a: &Appearance| a.effects.iter().chain(a.items.iter().flat_map(|i| i.effects())).any(|e| e.visible);
    let on_path = || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(has_effects));
    has_effects(&n.appearance) || on_path()
}

/// Whether opacity mask `mask` draws its art. An enabled mask draws its root whatever the stored
/// visibility of the root.
pub(crate) fn mask_draws(mask: &crate::OpacityMask) -> bool {
    !(mask.disabled || mask.art.is_template() || mask.art.opacity <= 0.0)
}

/// Whether drawing `n` draws the art of a symbol: `n`, a member of it (the members and sources of
/// live objects included) or the art of an opacity mask in it is a symbol instance, type with an
/// inline graphic, a placed document (whose art may hold instances), an object with a visible
/// brushed stroke (whose brush art may hold instances), or is painted (by a visible fill or stroke,
/// characters or a type path) with a pattern that `tile` says draws symbol art
/// ([`SymbolBoxes::draws_symbol_art`]), or has a 3D effect that `mapped` says draws a symbol
/// ([`draws_mapped_symbols`]).
pub(crate) fn draws_symbol_art_with(n: &Node, mut tile: impl FnMut(&str) -> bool, mapped: impl Fn(&Node) -> bool) -> bool {
    // Only type-path paint and 3D effects use the inherited visibility in this scan.
    let mut stack = vec![(n, !n.draws_nothing())];
    while let Some((n, draws_here)) = stack.pop() {
        let draws = match &n.kind {
            NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) => true,
            NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
            _ => false,
        };
        let brushed = n.appearance.items.iter().any(|i| matches!(i, crate::AppearanceItem::Stroke(s) if s.visible && s.brush.is_some()));
        if draws || brushed || (draws_here && (type_path_draws_symbols(n, &mut tile) || mapped(n))) {
            return true;
        }
        let runs = match &n.kind {
            NodeKind::Text(t) => t.runs.as_slice(),
            _ => &[],
        };
        let items = n.appearance.items.iter().filter(|i| i.visible()).map(|i| i.paint());
        for p in items.chain(runs.iter().flat_map(|r| [&r.style.fill, &r.style.stroke])) {
            if let Paint::Pattern { pattern, .. } = p
                && tile(pattern)
            {
                return true;
            }
        }
        stack.extend(n.children().into_iter().flatten().map(|c| (&**c, draws_here && !c.draws_nothing())));
        if let Some(mask) = &n.extras().mask {
            stack.push((&mask.art, draws_here && mask_draws(mask)));
        }
    }
    false
}

/// The parameters in (0, 1) where `c` crosses one of the lines x = `xs` or y = `ys`, in order.
fn crossings(c: CubicBez, xs: &[f64; 2], ys: &[f64; 2]) -> Vec<f64> {
    // Power-basis coefficients of one coordinate of the curve.
    let coeffs = |p0: f64, p1: f64, p2: f64, p3: f64| [p0, 3.0 * (p1 - p0), 3.0 * (p2 - 2.0 * p1 + p0), p3 - 3.0 * p2 + 3.0 * p1 - p0];
    let cx = coeffs(c.p0.x, c.p1.x, c.p2.x, c.p3.x);
    let cy = coeffs(c.p0.y, c.p1.y, c.p2.y, c.p3.y);
    let mut ts = vec![];
    for (k, cuts) in [(cx, xs), (cy, ys)] {
        for v in cuts {
            for t in craft_geom::kurbo::common::solve_cubic(k[0] - v, k[1], k[2], k[3]) {
                if t.is_finite() && t > 1e-9 && t < 1.0 - 1e-9 {
                    ts.push(t);
                }
            }
        }
    }
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    ts
}

/// `c` cut at every crossing of a guide.
fn split(c: CubicBez, xs: &[f64; 2], ys: &[f64; 2]) -> Vec<CubicBez> {
    let ts = crossings(c, xs, ys);
    if ts.is_empty() {
        return vec![c];
    }
    let mut out = Vec::with_capacity(ts.len() + 1);
    let mut t0 = 0.0;
    for t in ts.into_iter().chain([1.0]) {
        out.push(c.subsegment(t0..t));
        t0 = t;
    }
    out
}

impl Document {
    /// The names of the symbols with 9-slice guides, and of those whose art shows one of them at any
    /// depth.
    pub fn symbols_with_slices(&self) -> HashSet<&str> {
        self.symbols_drawing(|s| self.symbol_nine_slice(&s.name).is_some())
    }

    /// The names of the symbols that draw live shapes with cut corners, in the art of the symbols they
    /// show too.
    pub fn symbols_with_cut_corners(&self) -> HashSet<&str> {
        self.symbols_drawing(|s| {
            let mut cuts = false;
            crate::swatches::walk_with_masks_once(&s.art, &mut HashSet::new(), &mut |n| {
                cuts |= n.live_shape().is_some_and(crate::LiveShape::cuts_corners);
            });
            cuts
        })
    }

    /// The names of the symbols that `own` holds for, and of those whose art shows one of them at any
    /// depth.
    fn symbols_drawing(&self, own: impl Fn(&crate::Symbol) -> bool) -> HashSet<&str> {
        let mut left: Vec<&str> = self.symbols.iter().filter(|s| own(s)).map(|s| s.name.as_str()).collect();
        let mut found: HashSet<&str> = left.iter().copied().collect();
        if left.is_empty() {
            return found;
        }
        let mut shown_by: HashMap<&str, Vec<&str>> = HashMap::new();
        for s in &self.symbols {
            shown_symbols(&s.art, &mut |inside| shown_by.entry(inside).or_default().push(&s.name));
        }
        while let Some(name) = left.pop() {
            left.extend(shown_by.get(name).into_iter().flatten().copied().filter(|outer| found.insert(outer)));
        }
        found
    }

    /// Cut the art of `source`'s symbols by the boxes that it has in `source`, also after this document,
    /// a copy of it for output, gets other art for those symbols (art with its live effects applied,
    /// which the canvas applies after cutting the art). The symbols of the files that `source` places
    /// count too, by the names they have in [`Document::with_placed_art`]. Nothing is kept when no symbol
    /// that this document holds has 9-slice guides. Not saved.
    pub fn keep_slice_boxes_of(&mut self, source: &Document) {
        let mut kept = HashMap::new();
        if self.symbols.iter().any(|s| self.symbol_nine_slice(&s.name).is_some()) {
            let source = source.with_placed_art();
            // The guides place an instance in the art they cut by the box of its own symbol's art, so
            // the boxes of all the symbols are kept.
            let boxes = source.symbol_boxes().quick();
            kept.extend(source.symbols.iter().filter_map(|s| Some((s.name.clone(), boxes.art_bounds(&s.name)?))));
        }
        self.kept_slice_boxes = KeptSliceBoxes(Arc::new(kept));
    }

    /// The 9-slice map for an instance of symbol `name` placed by `xf` (see [`NineSliceMap::new`]):
    /// `None` when the symbol has no guides or the instance is at its natural size. The guides cut
    /// the art's box with the instances in it measured by their own art, or the box that this document
    /// keeps ([`Self::keep_slice_boxes_of`]).
    pub fn symbol_slice_map(&self, name: &str, xf: Affine) -> Option<NineSliceMap> {
        self.symbol_boxes().quick().slice_map(name, xf)
    }

    /// [`Self::symbol_slice_map`] with the guides cutting `art`, the symbol's art box already
    /// measured.
    pub(crate) fn symbol_slice_map_of(&self, name: &str, art: Rect, xf: Affine) -> Option<NineSliceMap> {
        NineSliceMap::new(self.symbol_nine_slice(name)?, art, self.symbol_natural_xf(name), xf)
    }

    /// Art `art` of symbol `name` (stained as the caller draws it) placed by an instance's
    /// transform `xf`, with strokes at their own weight: through the symbol's 9-slice guides when
    /// it has them ([`NineSliceMap::place`]), otherwise by `xf`. `None` when placing it through
    /// the guides could make more than [`MAX_SYMBOL_NODES`] objects ([`NineSliceMap::most_placed`]).
    pub fn place_symbol_art(&self, name: &str, art: &Node, xf: Affine) -> Option<Node> {
        self.place_symbol_art_reserving(name, art, xf, |_| true)
    }

    /// Like [`Self::place_symbol_art`], checking the caller's capacity for sliced pieces before
    /// placing them.
    pub fn place_symbol_art_reserving(&self, name: &str, art: &Node, xf: Affine, reserve_slices: impl FnOnce(u64) -> bool) -> Option<Node> {
        self.place_symbol_art_with(&self.symbol_boxes().quick(), name, art, xf, reserve_slices)
    }

    /// [`Self::place_symbol_art_reserving`] with the art box the guides cut and the instances in
    /// `art` measured by `boxes`, quick boxes of this document.
    pub fn place_symbol_art_with(
        &self,
        boxes: &SymbolBoxes,
        name: &str,
        art: &Node,
        xf: Affine,
        reserve_slices: impl FnOnce(u64) -> bool,
    ) -> Option<Node> {
        if let Some(map) = boxes.slice_map(name, xf) {
            let most = map.most_placed_with(art, boxes);
            (most <= MAX_SYMBOL_NODES && reserve_slices(most)).then(|| map.place_with(art, boxes))
        } else {
            Some(transformed(art, xf))
        }
    }

    /// The 9-slice guides of the symbol being edited in symbol editing mode, over its art on the
    /// editing layer: `None` outside the mode, when the symbol has no guides, or when its art has
    /// no width or height.
    pub fn edited_nine_slice(&self) -> Option<EditedNineSlice> {
        let se = self.symbol_edit.as_ref()?;
        let guides = self.symbol_nine_slice(&se.symbol)?;
        let boxes = self.symbol_boxes().quick();
        let art = boxes.art_bounds(&se.symbol).or_else(|| boxes.symbol_art(&se.symbol)?.geometric_bounds())?;
        let natural = self.symbol_natural_xf(&se.symbol);
        let b = natural.transform_rect_bbox(art);
        if !finite(b) || b.width() <= 1e-9 || b.height() <= 1e-9 || natural.determinant().abs() < 1e-18 {
            return None;
        }
        let to_doc = se.xf * natural.inverse();
        let det = to_doc.determinant();
        let usable = to_doc.as_coeffs().into_iter().all(f64::is_finite) && det.is_finite() && det.abs() > 1e-18;
        usable.then(|| EditedNineSlice { symbol: se.symbol.clone(), guides, art: b, to_doc })
    }

    /// Like [`Self::place_symbol_art_reserving`], keeping nested box angles on sheared transforms
    /// and turning them by `bbox_angle` (matching the instance's own box, including Reset
    /// Bounding Box).
    pub fn place_symbol_art_reserving_for_angle(
        &self,
        name: &str,
        art: &Node,
        xf: Affine,
        bbox_angle: f64,
        reserve_slices: impl FnOnce(u64) -> bool,
    ) -> Option<Node> {
        let sheared = crate::orient::has_shear(xf);
        let boxes = self.symbol_boxes().quick();
        let mut placed = if let Some(map) = boxes.slice_map(name, xf) {
            let map = map.keeping_box_angle(sheared);
            let most = map.most_placed_with(art, &boxes);
            (most <= MAX_SYMBOL_NODES && reserve_slices(most)).then(|| map.place_with(art, &boxes))?
        } else {
            transformed_in(MaskScope::default(), art, xf, sheared)
        };
        let turn = if sheared { bbox_angle } else { crate::orient::placed_turn(bbox_angle, xf) };
        if turn != 0.0 {
            placed.turn_boxes(turn);
        }
        Some(placed)
    }

    /// Like [`Self::place_symbol_art`], keeping nested box angles on sheared transforms and
    /// turning them by `bbox_angle`.
    pub fn place_symbol_art_for_angle(&self, name: &str, art: &Node, xf: Affine, bbox_angle: f64) -> Option<Node> {
        self.place_symbol_art_reserving_for_angle(name, art, xf, bbox_angle, |_| true)
    }

    /// [`Self::place_symbol_art`] for writers that do not apply clipping
    /// ([`NineSliceMap::place_unclipped`]).
    pub fn place_symbol_art_unclipped(&self, name: &str, art: &Node, xf: Affine) -> Option<Node> {
        self.place_symbol_art_unclipped_reserving(name, art, xf, |_| true)
    }

    /// Like [`Self::place_symbol_art_unclipped`], checking the caller's capacity for the objects that
    /// the guides make ([`NineSliceMap::most_placed_unclipped`]) before placing them.
    pub fn place_symbol_art_unclipped_reserving(&self, name: &str, art: &Node, xf: Affine, reserve_slices: impl FnOnce(u64) -> bool) -> Option<Node> {
        let boxes = self.symbol_boxes().quick();
        let Some(map) = boxes.slice_map(name, xf).map(|m| m.unclipped()) else { return Some(transformed(art, xf)) };
        let most = map.most_placed_with(art, &boxes);
        (most <= MAX_SYMBOL_NODES && reserve_slices(most)).then(|| map.place_with(art, &boxes))
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Vec2, shapes};
    use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};

    use super::*;
    use crate::{Appearance, ImageObject, OpacityMask, PatternDef, PlacedDocument, SYMBOL_SIZES, Symbol};

    #[test]
    fn cell_contact_allows_rounding_and_stays_inside_the_cell() {
        let start = 1e12_f64;
        let end = start + 50.0;
        assert_eq!(shared_span(start, end, start - 30.0, start - 10.0, 1e-12), None);
        assert_eq!(shared_span(start, end, start - 30.0, start.next_down(), 1e-12), Some((start, start)));
        assert_eq!(shared_span(start, end, end.next_up(), end + 30.0, 1e-12), Some((end, end)));
        assert_eq!(shared_span(start, end, start - 30.0, start - 0.5, 0.0), None);
    }

    #[test]
    fn a_non_finite_shape_box_leaves_the_cell_whole() {
        let mut d = Document::new(100.0, 100.0);
        let art = Rect::new(0.0, 0.0, 100.0, 100.0);
        let map = NineSliceMap::new(SymbolNineSlice::default(), art, Affine::IDENTITY, Affine::scale_non_uniform(2.0, 1.0)).unwrap();
        let n = square(&mut d, art, 0.0);
        let area = Rect::new(0.0, 0.0, 25.0, 25.0);
        let at_rest = Some(Rect::new(5.0, 5.0, f64::INFINITY, 20.0));
        assert_eq!(map.shape_area(&n, MaskScope::default(), &d.symbol_boxes(), map.cell_local(0, 0), at_rest, area), Some(area));
    }

    fn square(d: &mut Document, r: Rect, stroke: f64) -> Node {
        let s = if stroke > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None };
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), s, stroke))
    }

    /// A 100 × 100 symbol "S": a 10 × 10 square in each corner, one in the center and one at the
    /// middle of the top edge, inside a frame with no paint that gives the art its bounds.
    fn markers(guides: Option<SymbolNineSlice>) -> Document {
        let mut d = Document::new(400.0, 400.0);
        let rects = [
            Rect::new(0.0, 0.0, 100.0, 100.0),
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Rect::new(90.0, 0.0, 100.0, 10.0),
            Rect::new(0.0, 90.0, 10.0, 100.0),
            Rect::new(90.0, 90.0, 100.0, 100.0),
            Rect::new(45.0, 45.0, 55.0, 55.0),
            Rect::new(45.0, 0.0, 55.0, 10.0),
        ];
        let art: Vec<Arc<Node>> = rects.iter().map(|r| Arc::new(square(&mut d, *r, 0.0))).collect();
        let group = Node::group(d.alloc_id(), art);
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(group) });
        d.set_symbol_nine_slice("S", guides);
        d
    }

    fn placed(d: &Document, xf: Affine) -> Node {
        d.place_symbol_art("S", &d.symbols[0].art, xf).unwrap()
    }

    /// The geometric boxes of the placed art's members.
    fn boxes(d: &Document, xf: Affine) -> Vec<Rect> {
        placed(d, xf).children().map(|c| c.iter().filter_map(|c| c.geometric_bounds()).collect()).unwrap_or_default()
    }

    fn near(a: Rect, b: Rect) -> bool {
        [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|v| v.abs() < 1e-9)
    }

    fn assert_boxes(got: &[Rect], want: &[Rect]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(near(*g, *w), "{g:?} vs {w:?} in {got:?}");
        }
    }

    /// A copy of a document whose symbol art reaches farther places it by the box that the guides cut
    /// in the document, and measures its instances as it places them.
    #[test]
    fn a_copy_that_keeps_slice_boxes_cuts_other_art_where_the_document_does() {
        let d = markers(Some(SymbolNineSlice::default()));
        let mut out = d.clone();
        let grown = square(&mut out, Rect::new(-10.0, -10.0, 110.0, 110.0), 0.0);
        Arc::make_mut(&mut out.symbols[0].art).children_mut().unwrap()[0] = Arc::new(grown);
        let xf = Affine::scale_non_uniform(2.0, 1.5);
        let marks = |d: &Document| boxes(d, xf)[1..].to_vec();
        assert!(!near(marks(&out)[0], marks(&d)[0]), "the box of the copy's own art is another one");
        out.keep_slice_boxes_of(&d);
        assert_boxes(&marks(&out), &marks(&d));
        let one = Node::new(NodeId(900), NodeKind::SymbolInstance { symbol: "S".into(), xf });
        let measured = one.geometric_bounds_with(&out.symbol_boxes()).unwrap();
        // The parts past the box keep their size, as the corners do.
        assert!(near(measured, Rect::new(-10.0, -10.0, 210.0, 160.0)), "{measured:?}");
        assert!(near(measured, boxes(&out, xf)[0]), "{measured:?}");
    }

    /// The same for a symbol of a placed file, which the document itself does not hold.
    #[test]
    fn a_copy_that_keeps_slice_boxes_keeps_those_of_placed_files() {
        let file = markers(Some(SymbolNineSlice::default()));
        let frame = file.artboards[0].rect;
        let shown = Node::new(NodeId(900), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let p = PlacedDocument {
            link: crate::LinkInfo::new("markers.vectorcraft"),
            key: "nine-slice-kept-boxes".into(),
            bounding: false,
            page_box: Default::default(),
            width: frame.width(),
            height: frame.height(),
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = crate::ImageBlob::new("application/json", b"nine slice kept boxes".to_vec());
        crate::placed_document::prime(&p, blob.bytes.clone(), (file, shown, frame));
        let mut d = Document::new(400.0, 400.0);
        d.images.insert(p.key.clone(), blob);
        let node = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
        d.insert(Some(d.layers[0].id), 0, node).unwrap();

        let name = "placed:nine-slice-kept-boxes/S";
        let xf = Affine::scale_non_uniform(2.0, 1.5);
        let marks = |d: &Document| -> Vec<Rect> {
            let symbol = d.symbols.iter().find(|s| s.name == name).unwrap();
            let art = d.place_symbol_art(name, &symbol.art, xf).unwrap();
            art.children().unwrap()[1..].iter().filter_map(|c| c.geometric_bounds()).collect()
        };
        let mounted = d.with_placed_art().into_owned();
        let mut out = mounted.clone();
        let grown = square(&mut out, Rect::new(-10.0, -10.0, 110.0, 110.0), 0.0);
        let symbol = out.symbols.iter_mut().find(|s| s.name == name).unwrap();
        Arc::make_mut(&mut symbol.art).children_mut().unwrap()[0] = Arc::new(grown);
        assert!(!near(marks(&out)[0], marks(&mounted)[0]), "the box of the copy's own art is another one");
        out.keep_slice_boxes_of(&d);
        assert_boxes(&marks(&out), &marks(&mounted));
    }

    #[test]
    fn nine_slice_gradient_replacement_keeps_only_a_sources_mask_role() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        for marked in [false, true] {
            let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            let mut bar =
                Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
            bar.set_clipping_path(marked);
            let placed = m.place(&bar, &d);
            assert!(matches!(placed.kind, NodeKind::Group { .. }), "the gradient is split into cells");
            assert_eq!(placed.is_clipping_path(), marked);
            let cells = placed.children().unwrap();
            assert!(!cells.is_empty(), "the gradient has visible cells");
            for cell in cells {
                let (mask, art) = crate::split_clipping_path(cell.children().unwrap()).unwrap();
                let art: Vec<_> = art.collect();
                assert!(mask.is_clipping_path());
                assert!(!art.is_empty(), "each cell must retain its gradient paint");
                assert!(art.iter().all(|n| !n.is_clipping_path()), "cell paint must not compete with its region mask");
            }
        }
    }

    /// The clipping path of a clip group clips a placed instance to the same region whether it is
    /// unpainted or has a gradient, wherever it lies in the group and also inside a group used as
    /// the clipping path, and keeps its fill: it is not replaced by the boxes of the cells it reaches.
    #[test]
    fn nine_slice_gradient_clipping_path_keeps_its_shape_and_fill() {
        let map = markers(Some(SymbolNineSlice::default())).symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        for (last, grouped) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut d = markers(Some(SymbolNineSlice::default()));
            let mut place = |paint: Paint| {
                let mut mask =
                    Node::path(d.alloc_id(), shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(paint, Paint::None, 0.0));
                if grouped {
                    mask = Node::group(d.alloc_id(), vec![Arc::new(mask)]);
                }
                mask.set_clipping_path(true);
                let art = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
                let members = if last { vec![art, mask] } else { vec![mask, art] };
                let mut clip = Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect());
                clip.set_clips(true);
                let placed = map.place(&clip, &d);
                assert!(map.most_placed(&clip, &d) >= placed.count_with_masks() as u64);
                placed
            };
            let case = format!("last {last}, grouped {grouped}");
            let plain = place(Paint::None);
            let gradient = place(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
            let region = |clip: &Node| clip.clipping_path().unwrap().clip_shapes(None);
            assert_eq!(region(&gradient), region(&plain), "{case}");
            // A corner of the cells' boxes that the ellipse leaves out, and its center.
            let holds = |p: Point| region(&gradient).iter().any(|(bp, _)| craft_geom::kurbo::Shape::winding(bp, p) != 0);
            assert!(!holds(Point::new(3.0, 3.0)) && holds(Point::new(100.0, 75.0)), "{case}");
            if !grouped {
                let fill = gradient.clipping_path().unwrap().clip_paint().fill.expect("the clipping path's fill");
                assert!(matches!(fill.appearance.fill().unwrap().paint, Paint::Gradient(_)), "{case}");
            }
        }
    }

    /// The gradient of a compound clipping path that a guide crosses stretches as that of a path of
    /// the same shape does.
    #[test]
    fn a_compound_clipping_path_across_the_guides_stretches_its_gradient_as_a_path_does() {
        let map = markers(Some(SymbolNineSlice::default())).symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let mut d = markers(Some(SymbolNineSlice::default()));
        let mut placed_fill = |compound: bool| {
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            let look = Appearance::basic(paint, Paint::None, 0.0);
            let mut mask = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(5.0, 0.0, 60.0, 90.0)), look.clone());
            if compound {
                mask = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(mask)], rule: FillRule::NonZero });
                mask.appearance = look.into();
            }
            mask.set_clipping_path(true);
            let art = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
            let mut clip = Node::group(d.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
            clip.set_clips(true);
            let placed = map.place(&clip, &d);
            let Paint::Gradient(g) = placed.clipping_path().unwrap().appearance.fill().unwrap().paint.clone() else { panic!("a gradient") };
            g
        };
        let (path, compound) = (placed_fill(false), placed_fill(true));
        assert!(path.is_placed());
        assert_eq!(compound, path);
    }

    /// The guides sit a quarter in by default. At 200 × 150 the corners stay 10 × 10, the center
    /// marker becomes 30 × 20 and the top marker stretches in width only.
    #[test]
    fn a_scaled_instance_keeps_its_corners_and_stretches_between_the_guides() {
        assert_eq!(SymbolNineSlice::default(), SymbolNineSlice { left: 0.25, top: 0.25, right: 0.25, bottom: 0.25 });
        let d = markers(Some(SymbolNineSlice::default()));
        let got = boxes(&d, Affine::translate((20.0, 30.0)) * Affine::scale_non_uniform(2.0, 1.5));
        let want = [
            Rect::new(0.0, 0.0, 200.0, 150.0),
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Rect::new(190.0, 0.0, 200.0, 10.0),
            Rect::new(0.0, 140.0, 10.0, 150.0),
            Rect::new(190.0, 140.0, 200.0, 150.0),
            Rect::new(85.0, 65.0, 115.0, 85.0),
            Rect::new(85.0, 0.0, 115.0, 10.0),
        ]
        .map(|r| r + Vec2::new(20.0, 30.0));
        assert_boxes(&got, &want);
        // Asymmetric guides: 10 % from the left, 40 % from the right.
        let d = markers(SymbolNineSlice::new(0.1, 0.25, 0.4, 0.25));
        let got = boxes(&d, Affine::scale_non_uniform(2.0, 1.0));
        // The middle column runs from 10 to 60 and is stretched to 10..160 (3 times).
        assert!(near(got[5], Rect::new(10.0 + 35.0 * 3.0, 45.0, 10.0 + 45.0 * 3.0, 55.0)), "{:?}", got[5]);
        assert!(near(got[2], Rect::new(190.0, 0.0, 200.0, 10.0)), "{:?}", got[2]);
    }

    /// Without guides, or at the natural size, the transform places the art as it is.
    #[test]
    fn without_guides_or_scale_the_art_is_placed_by_the_transform() {
        let xf = Affine::scale_non_uniform(2.0, 1.5);
        let d = markers(None);
        assert!(d.symbol_slice_map("S", xf).is_none());
        assert!(near(boxes(&d, xf)[1], Rect::new(0.0, 0.0, 20.0, 15.0)));
        let d = markers(Some(SymbolNineSlice::default()));
        let moved = Affine::translate((5.0, 6.0)) * Affine::rotate(0.5);
        assert!(d.symbol_slice_map("S", moved).is_none());
        assert!(d.symbol_slice_map("S", Affine::scale(0.0)).is_none());
        assert!(d.symbol_slice_map("S", Affine::new([f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0])).is_none());
        assert!(d.symbol_slice_map("S", Affine::new([f64::INFINITY, 0.0, 0.0, 1.0, 0.0, 0.0])).is_none());
        assert!(d.symbol_slice_map("Missing", xf).is_none());
    }

    /// At 30 × 30 the 25 + 25 of the outer cells do not fit: both shrink in proportion (to 15) and
    /// the center is empty, never turned inside out.
    #[test]
    fn a_target_smaller_than_the_outer_cells_shrinks_them() {
        let d = markers(Some(SymbolNineSlice::default()));
        let got = boxes(&d, Affine::scale(0.3));
        assert!(near(got[1], Rect::new(0.0, 0.0, 6.0, 6.0)), "{:?}", got[1]);
        assert!(near(got[4], Rect::new(24.0, 24.0, 30.0, 30.0)), "{:?}", got[4]);
        let c = got[5];
        assert!(c.width().abs() < 1e-9 && c.height().abs() < 1e-9 && near(c, Rect::new(15.0, 15.0, 15.0, 15.0)), "{c:?}");
        for b in boxes(&d, Affine::scale(1e-6)) {
            assert!([b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) && b.width() >= 0.0 && b.height() >= 0.0, "{b:?}");
        }
        // Zero-width guides on one side leave that side's corners out of the outer cells.
        let d = markers(SymbolNineSlice::new(0.0, 0.25, 0.25, 0.0));
        let got = boxes(&d, Affine::scale(2.0));
        assert!(near(got[0], Rect::new(0.0, 0.0, 200.0, 200.0)), "{:?}", got[0]);
        assert!(got.iter().all(|b| finite(*b)), "{got:?}");
    }

    /// Guides may lie outside the art, up to 16 times its size from their edge, as long as the
    /// two on each axis keep their order; values that are not finite are refused.
    #[test]
    fn guides_outside_the_art_are_accepted_in_order_and_within_the_limit() {
        let ok = |l, t, r, b| SymbolNineSlice::new(l, t, r, b).is_some();
        assert!(ok(-0.25, 0.25, 0.25, 0.25));
        assert!(ok(1.25, 0.25, -0.5, 0.25), "both past the right edge");
        assert!(ok(0.25, -16.0, 0.25, 16.0) && ok(-16.0, 0.25, -16.0, 0.25));
        assert!(!ok(-16.5, 0.25, 0.25, 0.25) && !ok(0.25, 0.25, 0.25, 17.0));
        assert!(!ok(f64::NAN, 0.25, 0.25, 0.25) && !ok(0.25, f64::INFINITY, 0.25, 0.25) && !ok(0.25, 0.25, f64::NEG_INFINITY, 0.25));
        assert!(!ok(1.2, 0.25, -0.2, 0.25), "the left guide on the right one");
        assert!(!ok(0.25, 0.6, 0.25, 0.6), "crossed");
        let g = SymbolNineSlice::from_value(&json!([-0.25, 1.5, 0.5, -1.0])).unwrap();
        assert_eq!(g, SymbolNineSlice { left: -0.25, top: 1.5, right: 0.5, bottom: -1.0 });
        assert_eq!(SymbolNineSlice::from_value(&g.to_value()), Some(g));
        assert!(SymbolNineSlice::from_value(&json!([-0.25, 0.1, 1.5])).is_none());
        assert!(SymbolNineSlice::from_value(&json!([-20.0, 0.1, 0.5, 0.1])).is_none());
        // Guides built without the check are not used to place art.
        let bad = SymbolNineSlice { left: f64::NAN, ..SymbolNineSlice::default() };
        assert!(NineSliceMap::new(bad, Rect::new(0.0, 0.0, 100.0, 100.0), Affine::IDENTITY, Affine::scale(2.0)).is_none());
        // Art without width or height has no map, whatever the guides.
        let out = SymbolNineSlice::new(-0.25, 1.25, 0.25, -0.5).unwrap();
        for art in [Rect::new(0.0, 0.0, 0.0, 100.0), Rect::new(0.0, 0.0, 100.0, 0.0)] {
            assert!(NineSliceMap::new(out, art, Affine::IDENTITY, Affine::scale(2.0)).is_none(), "{art:?}");
        }
    }

    /// At 200 × 150, a left guide 25 % outside the art leaves the art in the center and right
    /// columns: the left column holds no art, the center one (0..75) stretches to 0..175 and the
    /// right one keeps its 25. Both guides outside on opposite sides scale the art as a whole on
    /// that axis; both past the same side keep the art at its size in the outer cell at the other
    /// side, from that side of the instance.
    #[test]
    fn art_scales_by_the_cells_it_falls_in_when_guides_lie_outside_it() {
        let xf = Affine::scale_non_uniform(2.0, 1.5);
        let d = markers(SymbolNineSlice::new(-0.25, 0.25, 0.25, 0.25));
        let got = boxes(&d, xf);
        let k = 175.0 / 75.0;
        assert!(near(got[0], Rect::new(0.0, 0.0, 200.0, 150.0)), "{:?}", got[0]);
        assert!(near(got[1], Rect::new(0.0, 0.0, 10.0 * k, 10.0)), "the top-left square stretches: {:?}", got[1]);
        assert!(near(got[2], Rect::new(190.0, 0.0, 200.0, 10.0)), "the top-right corner keeps its size: {:?}", got[2]);
        assert!(near(got[5], Rect::new(45.0 * k, 65.0, 55.0 * k, 85.0)), "{:?}", got[5]);
        // Both vertical guides outside, on opposite sides: the art scales as a whole across.
        let d = markers(SymbolNineSlice::new(-0.25, 0.25, -1.0, 0.25));
        let got = boxes(&d, xf);
        assert!(near(got[1], Rect::new(0.0, 0.0, 20.0, 10.0)) && near(got[2], Rect::new(180.0, 0.0, 200.0, 10.0)), "{got:?}");
        assert!(near(got[5], Rect::new(90.0, 65.0, 110.0, 85.0)), "{:?}", got[5]);
        // Both past the right edge: the art keeps its width from the instance's left edge.
        let d = markers(SymbolNineSlice::new(1.2, 0.25, -0.5, 0.25));
        let got = boxes(&d, xf);
        assert!(near(got[0], Rect::new(0.0, 0.0, 100.0, 150.0)), "{:?}", got[0]);
        assert!(near(got[2], Rect::new(90.0, 0.0, 100.0, 10.0)) && near(got[5], Rect::new(45.0, 65.0, 55.0, 85.0)), "{got:?}");
        // Both past the left edge: the art keeps its width up to the instance's right edge.
        let d = markers(SymbolNineSlice::new(-0.5, 0.25, 1.2, 0.25));
        let got = boxes(&d, xf);
        assert!(near(got[0], Rect::new(100.0, 0.0, 200.0, 150.0)), "{:?}", got[0]);
        assert!(near(got[1], Rect::new(100.0, 0.0, 110.0, 10.0)), "{:?}", got[1]);
        // The same rules apply to rows: both horizontal guides above the art keep its height up to
        // the instance's bottom edge.
        let d = markers(SymbolNineSlice::new(0.25, -0.5, 0.25, 1.2));
        let got = boxes(&d, xf);
        assert!(near(got[0], Rect::new(0.0, 50.0, 200.0, 150.0)), "{:?}", got[0]);
        assert!(near(got[3], Rect::new(0.0, 140.0, 10.0, 150.0)), "{:?}", got[3]);
        // Smaller than the art, an art-covered outer cell shrinks in proportion.
        let d = markers(SymbolNineSlice::new(1.2, 0.25, -0.5, 0.25));
        let got = boxes(&d, Affine::scale_non_uniform(0.5, 1.5));
        assert!(near(got[0], Rect::new(0.0, 0.0, 50.0, 150.0)) && near(got[1], Rect::new(0.0, 0.0, 5.0, 10.0)), "{got:?}");
    }

    /// With guides outside the art, the map stays finite, never runs backward, and does not jump
    /// at the art's edges or at the guides; objects keep to the cells that hold art.
    #[test]
    fn the_map_with_guides_outside_the_art_is_continuous_and_monotone() {
        let cases = [(-0.25, 0.25), (-0.25, -1.0), (1.2, -0.5), (-0.5, 1.2), (0.0, -16.0), (-16.0, 16.0), (0.25, 0.25)];
        for (l, r) in cases {
            let d = markers(SymbolNineSlice::new(l, 0.25, r, 0.25));
            for sx in [0.3, 2.0, 1e6] {
                let m = d.symbol_slice_map("S", Affine::scale_non_uniform(sx, 1.5)).unwrap();
                let at = |x: f64| m.map_point(Point::new(x, 40.0)).x;
                let mut last = f64::NEG_INFINITY;
                for i in 0..=1200 {
                    let x = -10.0 + i as f64 * 0.1;
                    let v = at(x);
                    assert!(v.is_finite() && v >= last - 1e-12 * last.abs().max(1.0), "{l} {r} {sx}: {x} → {v} after {last}");
                    last = v;
                }
                for edge in [0.0, 75.0, 100.0] {
                    let jump = (at(edge + 1e-9) - at(edge - 1e-9)).abs();
                    assert!(jump < 1e-6 * sx.max(1.0), "{l} {r} {sx}: a jump of {jump} at {edge}");
                }
            }
        }
        // A gradient bar across the art with the left guide outside is drawn in the two columns
        // that hold art, not three.
        let mut d = markers(SymbolNineSlice::new(-0.25, 0.25, 0.25, 0.25));
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        assert_eq!(m.place(&bar, &d).children().map(Vec::len), Some(2));
        assert_eq!(m.most_placed(&bar, &d), 7);
        // With both guides outside on opposite sides, the bar lies in one cell and is moved whole.
        let d = markers(SymbolNineSlice::new(-0.25, 0.25, -0.25, 0.25));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        assert!(matches!(m.place(&bar, &d).kind, NodeKind::Path { .. }));
        assert_eq!(m.most_placed(&bar, &d), 1);
    }

    /// A negative scale reflects the sized cells; a rotation turns them, the corners keeping
    /// their size along the symbol's own axes.
    #[test]
    fn reflection_and_rotation_apply_after_the_cells_are_sized() {
        let d = markers(Some(SymbolNineSlice::default()));
        let got = boxes(&d, Affine::scale_non_uniform(-2.0, 1.0));
        // The top-left corner square is now at the right, still 10 wide; the center is 30 wide.
        assert!(near(got[1], Rect::new(-10.0, 0.0, 0.0, 10.0)), "{:?}", got[1]);
        assert!(near(got[5], Rect::new(-115.0, 45.0, -85.0, 55.0)), "{:?}", got[5]);
        // Reflected top to bottom (a negative determinant): the corner square stays 10 × 10.
        let got = boxes(&d, Affine::scale_non_uniform(2.0, -1.5));
        assert!(near(got[1], Rect::new(0.0, -10.0, 10.0, 0.0)), "{:?}", got[1]);
        assert!(near(got[5], Rect::new(85.0, -85.0, 115.0, -65.0)), "{:?}", got[5]);
        let turn = Affine::translate((50.0, 50.0)) * Affine::rotate(std::f64::consts::FRAC_PI_6);
        let m = d.symbol_slice_map("S", turn * Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let o = m.map_point(Point::ORIGIN);
        assert!((o - Point::new(50.0, 50.0)).hypot() < 1e-9);
        assert!(((m.map_point(Point::new(10.0, 0.0)) - o).hypot() - 10.0).abs() < 1e-9);
        assert!(((m.map_point(Point::new(0.0, 10.0)) - o).hypot() - 10.0).abs() < 1e-9);
        assert!(((m.map_point(Point::new(100.0, 0.0)) - o).hypot() - 200.0).abs() < 1e-9);
        assert!(((m.map_point(Point::new(0.0, 100.0)) - o).hypot() - 150.0).abs() < 1e-9);
    }

    /// A sheared instance sizes the cells along the symbol's axes before the shear: the corner is
    /// the unscaled corner sheared, the art's outer corners land where the instance's transform
    /// puts them, and the map is continuous at the guides. A shear alone scales nothing.
    #[test]
    fn a_sheared_instance_keeps_its_corners_along_the_symbols_axes() {
        let d = markers(Some(SymbolNineSlice::default()));
        let shear = Affine::new([1.0, 0.0, 0.5, 1.0, 10.0, 20.0]);
        assert!(d.symbol_slice_map("S", shear).is_none());
        assert!(d.symbol_slice_map("S", Affine::new([1.0, 1.0, 0.0, 1.0, 0.0, 0.0])).is_none(), "a shear along y");
        // A turn by -60° of the shear along y by √3: (1, 0) goes to (2, 0), (0, 1) to (√0.75, 0.5).
        let turned = Affine::rotate(-std::f64::consts::FRAC_PI_3) * Affine::new([1.0, 3f64.sqrt(), 0.0, 1.0, 0.0, 0.0]);
        assert!((turned * Point::new(1.0, 0.0) - Point::new(2.0, 0.0)).hypot() < 1e-9, "{turned:?}");
        assert!(d.symbol_slice_map("S", turned).is_none());
        let xf = shear * Affine::scale_non_uniform(2.0, 1.5);
        let m = d.symbol_slice_map("S", xf).unwrap();
        for p in [Point::new(10.0, 0.0), Point::new(0.0, 10.0), Point::new(10.0, 10.0)] {
            assert!((m.map_point(p) - shear * p).hypot() < 1e-9, "{p:?}");
        }
        for p in [Point::new(100.0, 0.0), Point::new(0.0, 100.0), Point::new(100.0, 100.0)] {
            assert!((m.map_point(p) - xf * p).hypot() < 1e-9, "{p:?}");
        }
        for g in [25.0, 75.0] {
            let before = m.map_point(Point::new(g - 1e-7, 40.0));
            let after = m.map_point(Point::new(g + 1e-7, 40.0));
            assert!((before - after).hypot() < 1e-5, "{g}");
        }
    }

    /// A path that crosses the guides is cut where it crosses them, each piece placed by its cell;
    /// its stroke keeps its weight and its live shape becomes a plain path.
    #[test]
    fn paths_across_the_guides_are_cut_at_them() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let diagonal = Node::path(
            d.alloc_id(),
            shapes::line(Point::new(0.0, 0.0), Point::new(100.0, 100.0)),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0),
        );
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let placed = m.place(&diagonal, &d);
        let pts: Vec<Point> = placed.path_data().unwrap().anchors().map(|(_, _, a)| a.p).collect();
        let want = [Point::new(0.0, 0.0), Point::new(25.0, 25.0), Point::new(175.0, 125.0), Point::new(200.0, 150.0)];
        assert_eq!(pts.len(), want.len(), "{pts:?}");
        for (p, w) in pts.iter().zip(want) {
            assert!((*p - w).hypot() < 1e-9, "{pts:?}");
        }
        assert_eq!(placed.appearance.stroke().map(|s| s.width), Some(4.0));
        // A closed curve crossing a guide keeps its shape on each side of it.
        let circle = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(10.0, 10.0, 50.0, 40.0)), Appearance::default());
        let placed = m.place(&circle, &d);
        let b = placed.geometric_bounds().unwrap();
        // The middle column is stretched 3 times and the middle row 2 times past the guides at 25.
        assert!(near(b, Rect::new(10.0, 10.0, 25.0 + 25.0 * 3.0, 25.0 + 15.0 * 2.0)), "{b:?}");
        // The two segments that cross the guide at x = 25 between their anchors are cut there.
        assert_eq!(placed.path_data().unwrap().anchor_count(), 6, "{placed:?}");
        for (_, _, a) in placed.path_data().unwrap().anchors() {
            assert!([a.p.x, a.p.y, a.h_in.x, a.h_out.y].iter().all(|v| v.is_finite()));
        }
        assert!(placed.path_data().unwrap().is_closed());
        // A path with points that are not finite gives a path, not a crash.
        let bad = Node::path(d.alloc_id(), shapes::line(Point::new(f64::NAN, 0.0), Point::new(100.0, f64::INFINITY)), Appearance::default());
        let _ = m.place(&bad, &d);
    }

    /// A linked opacity mask is placed through the guides with its object; an unlinked one stays
    /// where it is, as any transform leaves it.
    #[test]
    fn linked_masks_follow_the_guides_and_unlinked_ones_stay() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let mask_art = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        for linked in [true, false] {
            let mut mask = crate::OpacityMask::new(mask_art.clone(), true);
            mask.linked = linked;
            let bar = square(&mut d, Rect::new(0.0, 40.0, 100.0, 60.0), 0.0).with_mask(Some(Box::new(mask)));
            let p = m.place(&bar, &d);
            let got = p.extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap();
            let want = if linked { Rect::new(0.0, 0.0, 200.0, 150.0) } else { Rect::new(0.0, 0.0, 100.0, 100.0) };
            assert!(near(got, want), "linked {linked}: {got:?}");
        }
    }

    /// The unlinked mask of a graph's copy of a design is placed through the guides with the copy.
    #[test]
    fn unlinked_masks_of_graph_design_copies_follow_the_guides() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        // A mask that spans every cell, and one that lies in the bottom right cell.
        for (mask_box, want) in [
            (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(0.0, 0.0, 200.0, 150.0)),
            (Rect::new(92.0, 92.0, 98.0, 98.0), Rect::new(192.0, 142.0, 198.0, 148.0)),
        ] {
            for in_graph in [true, false] {
                let mut mask = crate::OpacityMask::new(square(&mut d, mask_box, 0.0), true);
                mask.linked = false;
                let mut bar = square(&mut d, Rect::new(0.0, 40.0, 100.0, 60.0), 0.0).with_mask(Some(Box::new(mask)));
                bar.extras_mut().graph_design_art = true;
                let mut graph = Node::group(d.alloc_id(), vec![Arc::new(bar)]);
                graph.extras_mut().graph = in_graph.then(Box::default);
                let placed = m.place(&graph, &d);
                let got = placed.children().unwrap()[0].extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap();
                assert!(near(got, if in_graph { want } else { mask_box }), "in a graph {in_graph}: {got:?}");
            }
        }
    }

    /// An object that lies in one corner keeps its size and kind: a live rectangle stays live and
    /// an image keeps its pixel scale.
    #[test]
    fn objects_in_one_cell_are_placed_by_that_cell() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let shape = crate::LiveShape::Rectangle {
            w: 6.0,
            h: 6.0,
            radii: [1.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((92.0, 92.0)),
        };
        let mut live = Node::path(d.alloc_id(), shape.to_path(), Appearance::default());
        if let NodeKind::Path { live: l, .. } = &mut live.kind {
            *l = Some(Box::new(shape));
        }
        let image = ImageObject {
            key: "k".into(),
            width: 4,
            height: 4,
            xf: Affine::translate((2.0, 2.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let p = m.place(&live, &d);
        assert!(matches!(p.kind, NodeKind::Path { live: Some(_), .. }), "{p:?}");
        assert!(near(p.geometric_bounds().unwrap(), Rect::new(192.0, 142.0, 198.0, 148.0)));
        let p = m.place(&image, &d);
        let NodeKind::Image(im) = &p.kind else { panic!("{p:?}") };
        assert_eq!(im.xf, Affine::translate((2.0, 2.0)));
    }

    /// A gradient-filled path and an image that cross the guides are drawn in each cell they
    /// reach, clipped to it: the pieces' clip areas tile the stretched box with no gap.
    #[test]
    fn other_art_across_the_guides_is_clipped_to_each_cell() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let p = m.place(&bar, &d);
        assert_eq!(p.id, bar.id);
        let cells = p.children().unwrap();
        // Three columns by one row: the bar lies between the horizontal guides.
        assert_eq!(cells.len(), 3, "{p:?}");
        let mut width = 0.0;
        for c in cells {
            assert!(matches!(c.kind, NodeKind::Group { clip: true, .. }));
            let clip = c.children().unwrap()[0].geometric_bounds().unwrap();
            width += clip.width();
            let copy = &c.children().unwrap()[1];
            assert!(matches!(copy.appearance.fill().map(|f| &f.paint), Some(Paint::Gradient(_))));
        }
        // The clip areas cover the 200-point stretched bar and no more.
        assert!((width - 200.0).abs() < 1e-9, "{width}");
        assert!(near(p.geometric_bounds().unwrap(), Rect::new(0.0, 55.0, 200.0, 95.0)), "{:?}", p.geometric_bounds());
        // An image across the vertical guides: three pieces, each its own image.
        let image = ImageObject {
            key: "k".into(),
            width: 100,
            height: 10,
            xf: Affine::translate((0.0, 45.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        let p = m.place(&image, &d);
        assert!(p.count() as u64 <= MAX_SLICE_GROWTH);
        let kids = p.children().unwrap();
        assert_eq!(kids.len(), 3);
        assert!(kids.iter().all(|c| matches!(c.children().unwrap()[1].kind, NodeKind::Image(_))));
        // For writers without clipping, the bar is one path cut at the guides and the image one
        // image placed by the center cell.
        let p = m.place_unclipped(&bar, &d);
        assert!(matches!(p.kind, NodeKind::Path { .. }), "{p:?}");
        assert!(near(p.geometric_bounds().unwrap(), Rect::new(0.0, 55.0, 200.0, 95.0)), "{:?}", p.geometric_bounds());
        assert!(matches!(m.place_unclipped(&image, &d).kind, NodeKind::Image(_)));
    }

    /// A shadowed, rounded, feathered, half-opaque, multiplied and isolated gradient bar across
    /// the guides: its pieces keep the round corners and the feathering and are drawn without the
    /// shadow at default transparency, and the group around them carries the shadow, the opacity,
    /// the blending mode and the isolation.
    #[test]
    fn effects_on_art_across_the_guides_apply_to_all_its_cells() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
        let shadow = crate::Effect { id: "stylize.dropShadow".into(), params: json!({"x": 7, "y": 7, "blur": 5}), visible: true };
        let round = crate::Effect { id: "stylize.roundCorners".into(), params: json!({"radius": 4}), visible: true };
        let feather = crate::Effect { id: "stylize.feather".into(), params: json!({"radius": 3}), visible: true };
        bar.appearance.effects = vec![round.clone(), feather.clone(), shadow.clone()];
        (bar.opacity, bar.blend, bar.isolate) = (0.5, vectorcraft_color::BlendMode::Multiply, true);
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let p = m.place(&bar, &d);
        assert_eq!(p.appearance.effects, vec![shadow.clone()]);
        assert_eq!((p.opacity, p.blend, p.isolate), (0.5, vectorcraft_color::BlendMode::Multiply, true));
        let cells = p.children().unwrap();
        assert_eq!(cells.len(), 3, "{p:?}");
        // The copies keep the effects that reshape them or follow their outline.
        for c in cells {
            let [clip, copy] = c.children().unwrap().as_slice() else { panic!("{c:?}") };
            assert!(clip.appearance.effects.is_empty(), "{clip:?}");
            assert_eq!(copy.appearance.effects, vec![round.clone(), feather.clone()]);
            assert!(copy.has_default_transparency(), "{copy:?}");
        }
        // A shadow followed by an effect that stays on the copies stays with it, in its order.
        bar.appearance.effects = vec![shadow.clone(), round.clone()];
        let p = m.place(&bar, &d);
        assert!(p.appearance.effects.is_empty() && p.opacity == 1.0, "{p:?}");
        assert!(p.children().unwrap().iter().all(|c| c.children().unwrap()[1].appearance.effects == vec![shadow.clone(), round.clone()]));
        // A hidden effect after it does not keep it on the copies.
        let hidden = crate::Effect { visible: false, ..round.clone() };
        bar.appearance.effects = vec![shadow.clone(), hidden.clone()];
        assert_eq!(m.place(&bar, &d).appearance.effects, vec![shadow.clone(), hidden]);
        // Without effects the pieces keep the opacity.
        bar.appearance.effects.clear();
        let p = m.place(&bar, &d);
        assert_eq!(p.opacity, 1.0);
        assert!(p.children().unwrap().iter().all(|c| c.children().unwrap()[1].opacity == 0.5));
    }

    /// A gradient bar across the guides with Knockout Shape set keeps it on the group that holds
    /// its cells, the object a knockout group reads it from.
    #[test]
    fn knockout_shape_on_art_across_the_guides_stays_on_its_group() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
        bar.knockout_shape = true;
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let p = m.place(&bar, &d);
        assert_eq!(p.children().map(|c| c.len()), Some(3), "{p:?}");
        assert!(p.knockout_shape, "{p:?}");
    }

    /// A locked gradient bar across the guides stays locked: the group that holds its cells is
    /// locked too, so Select All does not list it.
    #[test]
    fn locked_art_across_the_guides_stays_locked() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
        bar.locked = true;
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let p = m.place(&bar, &d);
        assert_eq!(p.children().map(|c| c.len()), Some(3), "{p:?}");
        assert!(p.locked, "{p:?}");
    }

    /// An instance that does not fit leaves the budget as it was: it needs room for the most
    /// objects placing can make, and a plain one after it still fits.
    #[test]
    fn a_skipped_instance_leaves_room_for_the_next() {
        let mut used = MAX_SYMBOL_NODES - 100;
        let mut placed = false;
        assert_eq!(
            charge_symbol_art(&mut used, 280, || {
                placed = true;
                ((), 10)
            }),
            None
        );
        assert!(!placed && used == MAX_SYMBOL_NODES - 100);
        // Placed, but it made more objects than are left.
        assert_eq!(charge_symbol_art(&mut used, 84, || ((), 101)), None);
        assert_eq!(used, MAX_SYMBOL_NODES - 100);
        assert_eq!(charge_symbol_art(&mut used, 100, || ("plain", 100)), Some("plain"));
        assert_eq!(used, MAX_SYMBOL_NODES);
        assert_eq!(charge_symbol_art(&mut used, 1, || ((), 1)), None);
        // An instance is charged the objects placing made.
        let mut used = 0;
        assert_eq!(charge_symbol_art(&mut used, 280, || ((), 37)), Some(()));
        assert_eq!(used, 37);
    }

    /// The bound on what placing makes counts each object in one cell once and each object across
    /// the guides by the cells it reaches, and is never below what placing makes.
    #[test]
    fn the_bound_on_placed_objects_follows_the_cells_they_reach() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        // Six squares in one cell each and a plain frame cut at the guides: the group and its seven.
        let art = d.symbols[0].art.clone();
        assert_eq!(m.most_placed(&art, &d), 8);
        assert_eq!(m.place(&art, &d).count(), 8);
        // Many objects in one corner count one each.
        let many: Vec<Arc<Node>> = (0..1_000).map(|_| Arc::new(square(&mut d, Rect::new(1.0, 1.0, 9.0, 9.0), 0.0))).collect();
        let corner = Node::group(d.alloc_id(), many);
        assert_eq!(m.most_placed(&corner, &d), 1_001);
        assert_eq!(m.place(&corner, &d).count(), 1_001);
        // A gradient bar across three columns: a group, then a clip path and a copy in each.
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
        assert_eq!(m.most_placed(&bar, &d), 10);
        assert_eq!(m.place(&bar, &d).count(), 10);
        // Unclipped, as DXF writes it, the bar is cut at the guides and stays one path.
        assert_eq!(m.most_placed_unclipped(&bar, &d), 1);
        assert_eq!(m.place_unclipped(&bar, &d).count(), 1);
        // Art nested past the depth limit, clipped in all nine cells.
        let mut deep = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        for _ in 0..=MAX_SLICE_DEPTH {
            deep = Node::group(d.alloc_id(), vec![Arc::new(deep)]);
        }
        let most = m.most_placed(&deep, &d);
        assert!(most >= m.place(&deep, &d).count() as u64 && most <= deep.count() as u64 * MAX_SLICE_GROWTH, "{most}");
    }

    /// The bound counts the art of opacity masks, which placing copies into each cell (unlinked)
    /// or places through the guides (linked).
    #[test]
    fn the_bound_on_placed_objects_counts_opacity_masks() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let many: Vec<Arc<Node>> = (0..1_000).map(|_| Arc::new(square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0))).collect();
        let mask = Node::group(d.alloc_id(), many);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut bar = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), Appearance::basic(gradient, Paint::None, 0.0));
        let mut frame = square(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), 0.0);
        for linked in [false, true] {
            let mut om = OpacityMask::new(mask.clone(), true);
            om.linked = linked;
            bar.extras_mut().mask = Some(Box::new(om.clone()));
            frame.extras_mut().mask = Some(Box::new(om));
            let group = Node::group(d.alloc_id(), vec![Arc::new(bar.clone()), Arc::new(frame.clone())]);
            for art in [&bar, &frame, &group] {
                let most = m.most_placed(art, &d);
                let placed = m.place(art, &d).count_with_masks() as u64;
                assert!(most >= placed && placed > 1_000, "linked {linked}: {most} < {placed}");
            }
        }
    }

    /// Art that placing through the guides could make more than [`MAX_SYMBOL_NODES`] objects of
    /// is not placed. Without clips the same path is cut at the guides once, with one copy of its
    /// mask, and is placed; at the natural size it is moved as it is.
    #[test]
    fn symbol_art_past_the_object_limit_is_not_placed() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let leaf = Arc::new(square(&mut d, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0));
        let inner = Arc::new(Node::group(d.alloc_id(), vec![leaf; 1_500]));
        let mut mask = OpacityMask::new(Node::group(d.alloc_id(), vec![inner; 1_500]), true);
        mask.linked = false;
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(gradient, Paint::None, 0.0));
        art.extras_mut().mask = Some(Box::new(mask));
        let xf = Affine::scale_non_uniform(2.0, 1.5);
        assert!(d.place_symbol_art("S", &art, xf).is_none());
        assert!(d.place_symbol_art_unclipped("S", &art, xf).is_some());
        assert!(d.place_symbol_art("S", &art, Affine::translate((5.0, 5.0))).is_some());
    }

    /// A symbol instance that crosses the guides is placed as one piece, by the cell its center is
    /// in, so copies do not multiply with nesting; one in a corner is placed by the corner.
    #[test]
    fn nested_instances_are_placed_as_one_piece() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let wide = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::new([0.8, 0.0, 0.0, 0.1, 10.0, 45.0]) });
        let corner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::new([0.05, 0.0, 0.0, 0.05, 92.0, 92.0]) });
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let NodeKind::SymbolInstance { xf, .. } = m.place(&wide, &d).kind else { panic!() };
        // Its center is in the center cell, which stretches 3 times across and 2 times down.
        assert!((xf.as_coeffs()[0] - 2.4).abs() < 1e-9 && (xf.as_coeffs()[3] - 0.2).abs() < 1e-9, "{xf:?}");
        let NodeKind::SymbolInstance { xf, .. } = m.place(&corner, &d).kind else { panic!() };
        assert_eq!(xf, Affine::new([0.05, 0.0, 0.0, 0.05, 192.0, 142.0]));
    }

    thread_local! {
        /// How many times [`counted_check`] ran.
        static CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Counts the call. An object named "Mapped" draws a mapped symbol.
    fn counted_check(_: &Document, n: &Node) -> bool {
        CHECKS.with(|c| c.set(c.get() + 1));
        n.name.as_deref() == Some("Mapped")
    }

    /// Counting the pieces of an object with a mapped symbol and placing it checks its 3D effect once. A
    /// copy that differs is checked by itself, and so is the object after that copy.
    #[test]
    fn the_effect_of_an_object_with_a_mapped_symbol_is_checked_once_for_a_placement() {
        set_draws_mapped_symbols(counted_check);
        let mut d = markers(Some(SymbolNineSlice::default()));
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let across = shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0));
        let mut mapped = Node::path(d.alloc_id(), across, Appearance::basic(gradient, Paint::None, 0.0));
        mapped.name = Some("Mapped".into());
        let params = json!({"mapArt": [{"surface": 1, "symbol": "S"}]});
        mapped.appearance.effects.push(crate::Effect { id: "threeD.classicExtrude".into(), params, visible: true });
        // The copy shares the id and the appearance.
        let mut other = mapped.clone();
        other.name = None;
        let boxes = d.symbol_boxes().quick();
        let m = boxes.slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        CHECKS.set(0);
        for (n, in_cells, checks) in [(&mapped, false, 1), (&other, true, 2), (&mapped, false, 3)] {
            let most = m.most_placed_with(n, &boxes);
            assert_eq!(most > 1, in_cells, "{:?}: {most}", n.name);
            assert_eq!(m.place_with(n, &boxes).children().is_some(), in_cells, "{:?}", n.name);
            assert_eq!(CHECKS.get(), checks, "{:?}", n.name);
        }
        // Once a work limit has refused art, the check can miss a symbol, so its answer is not kept.
        let boxes = d.symbol_boxes().quick();
        CHECKS.set(0);
        let refused = crate::live::with_placement_work(&mut 0, || {
            assert!(!crate::live::reserve_placement_work(|| 1));
            assert_eq!([boxes.draws_symbol_art(&mapped), boxes.draws_symbol_art(&mapped)], [true, true]);
            assert_eq!(CHECKS.get(), 2, "each question makes a check");
            ((), 0)
        });
        assert!(refused.is_none());
        assert_eq!([boxes.draws_symbol_art(&mapped), boxes.draws_symbol_art(&mapped)], [true, true]);
        assert_eq!(CHECKS.get(), 3, "the first answer after the limit is kept");
    }

    /// Type with an inline graphic, a placed document, a brushed stroke and a pattern whose tile
    /// holds an instance draw symbol art: across the guides each is placed by its center's cell as
    /// one piece, and counted as one, while the same art without them is drawn in each cell.
    #[test]
    fn art_that_draws_symbol_art_across_the_guides_is_placed_as_one_piece() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let m = d.symbol_slice_map("S", Affine::scale_non_uniform(2.0, 1.5)).unwrap();
        let across = Rect::new(0.0, 40.0, 100.0, 60.0);
        let one_piece = |d: &Document, n: &Node| {
            let p = m.place(n, d);
            assert_eq!(std::mem::discriminant(&p.kind), std::mem::discriminant(&n.kind), "{p:?}");
            assert_eq!(m.most_placed(n, d), n.count_with_masks() as u64);
        };
        let in_cells = |d: &Document, n: &Node| {
            let p = m.place(n, d);
            assert_eq!(p.children().map(Vec::len), Some(3), "{p:?}");
        };
        // Type.
        let mut text = crate::TextObject::point(Point::ZERO, "Label", crate::CharStyle::default());
        text.kind = crate::TextKind::Area { frame: shapes::rectangle(across) };
        text.xf = Affine::IDENTITY;
        let plain = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text.clone())));
        text.runs[0].inline = Some(crate::InlineArt::new("S"));
        let inline = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        in_cells(&d, &plain);
        one_piece(&d, &inline);
        // A placed document.
        let doc = PlacedDocument {
            link: crate::LinkInfo::new("/art/logo.vectorcraft"),
            key: "k".into(),
            bounding: false,
            page_box: crate::PageBox::Crop,
            width: 100.0,
            height: 20.0,
            xf: Affine::translate((0.0, 40.0)),
            placement: Default::default(),
        };
        let doc = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(doc)));
        one_piece(&d, &doc);
        // A brushed stroke on a gradient bar, in a group so the group's member is the one placed.
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let bar = Node::path(d.alloc_id(), shapes::rectangle(across), Appearance::basic(gradient, Paint::solid(Color::BLACK), 1.0));
        in_cells(&d, &bar);
        let mut brushed = bar.clone();
        brushed.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
        one_piece(&d, &brushed);
        let group = Node::group(d.alloc_id(), vec![Arc::new(brushed)]);
        assert!(matches!(m.place(&group, &d).children().unwrap()[0].kind, NodeKind::Path { .. }));
        // Patterns: one whose tile holds an instance (through a second pattern), one whose does not.
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::scale(0.1) });
        let mut tile = square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
        d.patterns.push(PatternDef::new("Plain", vec![Arc::new(tile.clone())]));
        d.patterns.push(PatternDef::new("Inner", vec![Arc::new(instance)]));
        tile.appearance = Appearance::basic(Paint::Pattern { pattern: "Inner".into(), xf: Default::default() }, Paint::None, 0.0).into();
        d.patterns.push(PatternDef::new("Outer", vec![Arc::new(tile)]));
        for (name, holds) in [("Plain", false), ("Outer", true)] {
            let fill = Paint::Pattern { pattern: name.into(), xf: Default::default() };
            let bar = Node::path(d.alloc_id(), shapes::rectangle(across), Appearance::basic(fill, Paint::None, 0.0));
            if holds { one_piece(&d, &bar) } else { in_cells(&d, &bar) }
        }
        // Paint on the type path belongs to the visible frame, separately from the letters.
        let NodeKind::Text(mut framed) = plain.kind.clone() else { panic!() };
        for (name, holds) in [("Plain", false), ("Outer", true)] {
            let fill = Paint::Pattern { pattern: name.into(), xf: Default::default() };
            framed.type_path_paint = Some(Box::new(Appearance::basic(fill, Paint::None, 0.0)));
            let node = Node::new(d.alloc_id(), NodeKind::Text(framed.clone()));
            if holds { one_piece(&d, &node) } else { in_cells(&d, &node) }
        }
        let outer = Paint::Pattern { pattern: "Outer".into(), xf: Default::default() };
        framed.type_path_paint = Some(Box::new(Appearance::basic(outer.clone(), Paint::None, 0.0)));
        let framed_text = Node::new(d.alloc_id(), NodeKind::Text(framed.clone()));
        let mut hidden_text = Node::new(d.alloc_id(), NodeKind::Text(framed.clone()));
        hidden_text.visible = false;
        let mut masked = plain.clone();
        for disabled in [false, true] {
            let mut mask = OpacityMask::new(hidden_text.clone(), true);
            mask.disabled = disabled;
            masked.extras_mut().mask = Some(Box::new(mask));
            assert_eq!(d.symbol_boxes().draws_symbol_art(&masked), !disabled, "hidden mask root, disabled: {disabled}");
        }
        let mut mask_group = Node::group(d.alloc_id(), vec![Arc::new(hidden_text.clone())]);
        mask_group.visible = false;
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask_group, true)));
        assert!(!d.symbol_boxes().draws_symbol_art(&masked), "hidden mask descendant");

        // The selection box follows placement of the visible symbol root.
        let name = "Hidden root";
        let art = Arc::new(hidden_text.clone());
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::clone(&art) });
        d.set_symbol_nine_slice(name, Some(SymbolNineSlice::default()));
        let xf = Affine::scale_non_uniform(2.0, 1.5);
        let shown = crate::symbol_overrides::root_shown(&art);
        let placed = d.place_symbol_art(name, &shown, xf).unwrap();
        assert!(matches!(placed.kind, NodeKind::Text(_)));
        let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf });
        let [a, _, c, _] = inst.drawn_corners(&d.symbol_boxes().quick()).unwrap();
        let bounds = Rect::from_points(a, c);
        let drawn = placed.geometric_bounds().unwrap();
        assert!(near(bounds, drawn), "selection {bounds:?}, placement {drawn:?}");

        // A tile's frame paint affects placement only when the framed text draws.
        let grouped_text = Node::new(d.alloc_id(), NodeKind::Text(framed.clone()));
        let mut hidden_group = Node::group(d.alloc_id(), vec![Arc::new(grouped_text)]);
        hidden_group.visible = false;
        let tile_background = Arc::new(square(&mut d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0));
        for (name, text_art, holds) in
            [("Framed text", framed_text, true), ("Hidden framed text", hidden_text, false), ("Framed text in a hidden group", hidden_group, false)]
        {
            d.patterns.push(PatternDef::new(name, vec![Arc::clone(&tile_background), Arc::new(text_art)]));
            let fill = Paint::Pattern { pattern: name.into(), xf: Default::default() };
            let bar = Node::path(d.alloc_id(), shapes::rectangle(across), Appearance::basic(fill, Paint::None, 0.0));
            if holds { one_piece(&d, &bar) } else { in_cells(&d, &bar) }
        }
        let mut transparent = Appearance::basic(outer.clone(), Paint::None, 0.0);
        transparent.fill_mut().unwrap().opacity = 0.0;
        framed.type_path_paint = Some(Box::new(transparent));
        let node = Node::new(d.alloc_id(), NodeKind::Text(framed.clone()));
        in_cells(&d, &node);
        let mut brush = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        brush.stroke_mut().unwrap().brush = Some("Brush".into());
        framed.type_path_paint = Some(Box::new(brush.clone()));
        let node = Node::new(d.alloc_id(), NodeKind::Text(framed.clone()));
        one_piece(&d, &node);
        let mut weightless = brush.clone();
        let stroke = weightless.stroke_mut().unwrap();
        stroke.paint = outer.clone();
        stroke.width = 0.0;
        framed.type_path_paint = Some(Box::new(weightless));
        let node = Node::new(d.alloc_id(), NodeKind::Text(framed.clone()));
        in_cells(&d, &node);
        brush.stroke_mut().unwrap().visible = false;
        framed.type_path_paint = Some(Box::new(brush));
        let hidden_frame = Node::new(d.alloc_id(), NodeKind::Text(framed));
        in_cells(&d, &hidden_frame);
        // A hidden stroke painted with that pattern draws nothing: the gradient bar is drawn in
        // each cell.
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut hidden = Node::path(d.alloc_id(), shapes::rectangle(across), Appearance::basic(gradient, outer, 1.0));
        hidden.appearance.stroke_mut().unwrap().visible = false;
        in_cells(&d, &hidden);
        // A brushed path with solid paint is cut at the guides as one path, drawn once.
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
        let mut solid = Node::path(d.alloc_id(), shapes::rectangle(across), black);
        solid.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
        assert!(matches!(m.place(&solid, &d).kind, NodeKind::Path { .. }));
    }

    /// Art nested deeper than [`MAX_SLICE_DEPTH`] is clipped to the cells it reaches, so it still
    /// draws with its corners unstretched; paths are not cut at the guides there.
    #[test]
    fn art_nested_past_the_limit_is_clipped_to_the_cells() {
        let mut d = Document::new(400.0, 400.0);
        let mut deep = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
        for _ in 0..=MAX_SLICE_DEPTH {
            deep = Node::group(d.alloc_id(), vec![Arc::new(deep)]);
        }
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(deep) });
        d.set_symbol_nine_slice("S", Some(SymbolNineSlice::default()));
        let mut n = placed(&d, Affine::scale_non_uniform(2.0, 1.5));
        assert!(n.count() as u64 <= d.symbols[0].art.count() as u64 * MAX_SLICE_GROWTH);
        for _ in 0..MAX_SLICE_DEPTH {
            n = (*n.children().unwrap()[0]).clone();
        }
        let cells = n.children().unwrap();
        assert_eq!(cells.len(), 9, "{n:?}");
        assert!(cells.iter().all(|c| matches!(c.kind, NodeKind::Group { clip: true, .. })));
        // The top-left cell's copy is the path moved, at its natural size.
        let copy = &cells[0].children().unwrap()[1];
        assert!(near(copy.geometric_bounds().unwrap(), Rect::new(0.0, 0.0, 100.0, 100.0)), "{copy:?}");
    }

    /// Symbols made in the app keep their art in a 20 × 20 square and their size apart: the
    /// guides cut the art at its natural size.
    #[test]
    fn the_guides_cut_the_art_at_its_natural_size() {
        let mut d = Document::new(400.0, 400.0);
        let corner = square(&mut d, Rect::new(-10.0, -10.0, -8.0, -8.0), 0.0);
        let frame = square(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), 0.0);
        let group = Node::group(d.alloc_id(), vec![Arc::new(frame), Arc::new(corner)]);
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(group) });
        d.unknown.insert(SYMBOL_SIZES.into(), json!({ "S": [100.0, 100.0] }));
        d.set_symbol_nine_slice("S", Some(SymbolNineSlice::default()));
        // 200 × 150 is 10 × 7.5 times the 20 × 20 art.
        let got = boxes(&d, Affine::scale_non_uniform(10.0, 7.5));
        assert!(near(got[0], Rect::new(-100.0, -75.0, 100.0, 75.0)), "{:?}", got[0]);
        assert!(near(got[1], Rect::new(-100.0, -75.0, -90.0, -65.0)), "{:?}", got[1]);
        // At its natural size the guides change nothing.
        assert!(d.symbol_slice_map("S", Affine::scale(5.0)).is_none());
    }

    /// A scaled instance with strokes in its art is measured by placing the art through the
    /// guides only while placing it stays within the limit; past it, the art is not placed and
    /// the instance is measured by its art box and the strokes' reach.
    #[test]
    fn a_stroked_instance_past_the_limit_is_measured_without_placing_its_art() {
        let mut d = markers(Some(SymbolNineSlice::default()));
        let ring = square(&mut d, Rect::new(40.0, 40.0, 60.0, 60.0), 4.0);
        let mut art = (*d.symbols[0].art).clone();
        art.children_mut().unwrap().push(Arc::new(ring));
        d.symbols[0].art = Arc::new(art);
        let xf = Affine::scale_non_uniform(2.0, 1.5);
        let most = d.symbol_slice_map("S", xf).unwrap().most_placed(&d.symbols[0].art, &d);
        let whole = Rect::new(0.0, 0.0, 200.0, 150.0);
        let boxes = d.symbol_boxes();
        let placed = boxes.placed_visual_within("S", xf, most);
        assert!(placed.is_some_and(|b| near(b, whole)), "{placed:?}");
        assert_eq!(boxes.placed_visual_within("S", xf, most - 1), None);
        // Within the real limit the instance's visual box is the placed art's.
        let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
        let v = inst.visual_bounds_with(&d.symbol_boxes());
        assert!(v.is_some_and(|b| near(b, whole)), "{v:?}");
    }

    /// Symbol "S" of [`markers`] edited in symbol editing mode, its art placed by `xf`.
    fn editing(guides: Option<SymbolNineSlice>, xf: Affine) -> Document {
        let mut d = markers(guides);
        let layer = d.layers[0].id;
        d.symbol_edit = Some(crate::SymbolEdit {
            symbol: "S".into(),
            layer,
            instance: None,
            xf,
            group: true,
            changed: false,
            back_isolation: None,
            back_layer: None,
        });
        d
    }

    fn near_point(a: Point, b: Point) -> bool {
        (a - b).hypot() < 1e-9
    }

    /// While a symbol with guides is edited, its four guides cross its art's box from edge to edge
    /// where the art shows on the editing layer: here at 25 % in, the art doubled and moved.
    #[test]
    fn the_edited_symbols_guides_cross_its_art_where_the_editing_layer_shows_it() {
        let xf = Affine::translate((10.0, 20.0)) * Affine::scale(2.0);
        let e = editing(Some(SymbolNineSlice::default()), xf).edited_nine_slice().unwrap();
        assert_eq!(e.symbol, "S");
        let want = [
            (NineSliceGuide::Left, Point::new(60.0, 20.0), Point::new(60.0, 220.0)),
            (NineSliceGuide::Top, Point::new(10.0, 70.0), Point::new(210.0, 70.0)),
            (NineSliceGuide::Right, Point::new(160.0, 20.0), Point::new(160.0, 220.0)),
            (NineSliceGuide::Bottom, Point::new(10.0, 170.0), Point::new(210.0, 170.0)),
        ];
        for ((g, a, b), (wg, wa, wb)) in e.lines().into_iter().zip(want) {
            assert!(g == wg && near_point(a, wa) && near_point(b, wb), "{g:?} {a:?} {b:?}");
        }
        // Outside the mode, without guides, or for a symbol that is gone: no guides.
        assert!(markers(Some(SymbolNineSlice::default())).edited_nine_slice().is_none());
        assert!(editing(None, xf).edited_nine_slice().is_none());
        let mut d = editing(Some(SymbolNineSlice::default()), xf);
        d.symbols.clear();
        assert!(d.edited_nine_slice().is_none());
    }

    /// Moving a guide changes that guide alone, follows the pointer across its axis only, may pass
    /// either edge of the art up to [`MAX_GUIDE_FRACTION`], and stops short of the opposite guide.
    #[test]
    fn a_moved_guide_passes_the_arts_edges_and_stops_short_of_the_opposite_guide() {
        let xf = Affine::translate((10.0, 20.0)) * Affine::scale(2.0);
        let e = editing(Some(SymbolNineSlice::default()), xf).edited_nine_slice().unwrap();
        let q = SymbolNineSlice { left: 0.25, top: 0.25, right: 0.25, bottom: 0.25 };
        assert_eq!(e.moved(NineSliceGuide::Left, Point::new(30.0, 999.0)), SymbolNineSlice { left: 0.1, ..q });
        assert_eq!(e.moved(NineSliceGuide::Bottom, Point::new(-50.0, 180.0)), SymbolNineSlice { bottom: 0.2, ..q });
        // Past the art's near edges: the art spans 10..210 across and 20..220 down.
        assert_eq!(e.moved(NineSliceGuide::Left, Point::new(-40.0, 50.0)), SymbolNineSlice { left: -0.25, ..q });
        assert_eq!(e.moved(NineSliceGuide::Top, Point::new(0.0, -500.0)), SymbolNineSlice { top: -2.6, ..q });
        assert_eq!(e.moved(NineSliceGuide::Right, Point::new(1e6, 0.0)), SymbolNineSlice { right: -MAX_GUIDE_FRACTION, ..q });
        assert_eq!(e.moved(NineSliceGuide::Left, Point::new(-1e300, 0.0)), SymbolNineSlice { left: -MAX_GUIDE_FRACTION, ..q });
        let crossed = e.moved(NineSliceGuide::Left, Point::new(200.0, 50.0));
        assert!((crossed.left - (0.75 - MIN_CENTER_BAND)).abs() < 1e-12, "{crossed:?}");
        assert!(SymbolNineSlice::new(crossed.left, crossed.top, crossed.right, crossed.bottom).is_some());
        assert_eq!(e.moved(NineSliceGuide::Top, Point::new(f64::NAN, f64::NAN)), q);
        assert_eq!(e.moved(NineSliceGuide::Top, Point::new(0.0, f64::INFINITY)), q);
        // With the right guide past the art's right edge, the left one may pass that edge too.
        let wide = SymbolNineSlice { right: -0.5, ..q };
        let e = editing(Some(wide), xf).edited_nine_slice().unwrap();
        assert_eq!(e.moved(NineSliceGuide::Left, Point::new(260.0, 50.0)), SymbolNineSlice { left: 1.25, ..wide });
        assert!(near_point(e.line(NineSliceGuide::Right).0, Point::new(310.0, 20.0)));
        assert!(near_point(e.line(NineSliceGuide::Right).1, Point::new(310.0, 220.0)));
        // Saved guides closer than the minimum center band keep their place when a drag does not
        // move them closer.
        let narrow = SymbolNineSlice::new(0.00005, 0.25, 0.9999, 0.25).unwrap();
        let e = editing(Some(narrow), xf).edited_nine_slice().unwrap();
        assert_eq!(e.moved(NineSliceGuide::Left, Point::new(200.0, 50.0)), narrow);
        assert_eq!(e.moved(NineSliceGuide::Left, Point::new(0.0, 50.0)), SymbolNineSlice { left: -0.05, ..narrow });
        // A mirrored placement measures along the symbol's own axes.
        let e = editing(Some(SymbolNineSlice::default()), Affine::scale_non_uniform(-1.0, 1.0)).edited_nine_slice().unwrap();
        assert!(near_point(e.line(NineSliceGuide::Left).0, Point::new(-25.0, 0.0)));
        assert_eq!(e.moved(NineSliceGuide::Left, Point::new(-10.0, 0.0)), SymbolNineSlice { left: 0.1, ..q });
    }
}
