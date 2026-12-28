//! The vector mask of a PSD or PSB layer: the path in its `vmsk` or `vsms` block, for
//! [`super::psdlayers`]. The path records are those of the "Path resource format" of the public file
//! format specification (<https://www.adobe.com/devnet-apps/photoshop/fileformatashtml/>). How the
//! subpaths combine, and which fill rule each group of them has, are read as the MIT-licensed
//! psd-tools (<https://github.com/psd-tools/psd-tools>, `psd/vector.py`) and ag-psd
//! (<https://github.com/Agamnentzar/ag-psd>, `src/additionalInfo.ts`) read them.
//!
//! The file is untrusted: the knots are counted before a path is made of them, the ones of paths
//! that need combining against an allowance that is renewed while there is memory, and a point past the
//! document's coordinate limit makes the mask unreadable.

use craft_geom::{BezPath, FillRule, PathData, PathEl, Point};
use craft_psd::path::{PathRecord, PsdKnot, RECORD_LEN, VectorMaskBlock, selector};
use image::GrayImage;
use vectorcraft_doc::source::need_memory;

/// The version of a vector mask block.
const VERSION: u32 = 3;
/// The bytes of a vector mask block before its path records: its version and flags.
const HEADER: usize = 8;
/// The most knots one vector mask has.
const MAX_KNOTS: usize = 200_000;
/// The most knots that one vector mask whose subpaths need combining has, and that such masks of one
/// file have together before the free memory is looked at ([`take`]).
pub(super) const MAX_COMBINED: usize = 100_000;
/// The memory that combining the subpaths of [`MAX_COMBINED`] knots is taken to need.
const COMBINED_MEMORY: u64 = 256 << 20;

/// A mask's gray values at their place (left and top), with the value outside them.
pub(super) type Gray = (i64, i64, GrayImage, u8);

/// A layer's vector mask, as one path.
#[derive(Clone, Debug)]
pub(super) struct VectorMask {
    /// The outline, in the canvas's pixels.
    pub(super) path: PathData,
    pub(super) rule: FillRule,
    /// The layer shows outside the path instead of inside it.
    pub(super) outside: bool,
    pub(super) disabled: bool,
    /// The mask moves with its layer.
    pub(super) linked: bool,
    /// How much the mask hides where it hides: all at 255, nothing at 0.
    pub(super) density: u8,
}

/// Where a vector mask's fractions of the canvas lie.
#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    /// The canvas's width and height, in pixels.
    pub(super) size: (f64, f64),
    /// How far the mask is moved from where the file stores it, in pixels.
    pub(super) shift: (f64, f64),
    /// The farthest a point may be from the canvas's corner, in pixels.
    pub(super) limit: (f64, f64),
}

/// How a component combines with the ones before it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Operation {
    Unite,
    Subtract,
    Intersect,
    Exclude,
}

/// Subpaths filled together, and how they combine with the components before them.
struct Component {
    operation: Operation,
    rule: FillRule,
    outline: BezPath,
}

/// The version, flags and path records of block data `data`.
fn block(data: &[u8]) -> Result<VectorMaskBlock, ()> {
    let block = VectorMaskBlock::from_bytes(data).map_err(|_| ())?;
    // Padding may follow the last whole record, but not the start of another one.
    let left_over = data.len().saturating_sub(HEADER) % RECORD_LEN;
    if block.version == VERSION && left_over < 4 { Ok(block) } else { Err(()) }
}

/// Can the subpaths of block data `data` be read, with every point within the limit of `frame`?
pub(super) fn readable(data: &[u8], frame: Frame) -> bool {
    block(data).and_then(|b| components(&b.path.records, frame)).is_ok()
}

impl VectorMask {
    /// The vector mask of block data `data`: `None` when it hides nothing, an error when it can't be
    /// read. `density` is its density (255 when the file gives none). The knots of subpaths that need
    /// combining are taken from `allowance`.
    pub(super) fn read(data: &[u8], frame: Frame, density: u8, allowance: &mut usize) -> Result<Option<Self>, ()> {
        let block = block(data)?;
        let has = |flag: u32| block.flags & flag != 0;
        let (path, rule, mut outside) = combined(components(&block.path.records, frame)?, block.path.initial_fill(), allowance)?;
        if has(VectorMaskBlock::FLAG_INVERT) {
            outside = !outside;
        }
        if path.is_empty() && outside {
            return Ok(None);
        }
        let (disabled, linked) = (has(VectorMaskBlock::FLAG_DISABLED), !has(VectorMaskBlock::FLAG_NOT_LINKED));
        Ok(Some(Self { path, rule, outside, disabled, linked, density }))
    }

    /// Is the mask its path alone, hiding everything on the path's other side?
    pub(super) fn is_plain(&self) -> bool {
        self.density == 255 && !self.path.is_empty()
    }

    /// The mask's value far from its path.
    pub(super) fn beyond(&self) -> u8 {
        if self.outside { 255 } else { soften(0, self.density) }
    }

    /// The part of `area` (left, top, right, bottom) the path's box touches, of no size when it
    /// touches none of it.
    pub(super) fn region(&self, area: [i64; 4]) -> [i64; 4] {
        let [left, top, right, bottom] = area;
        let none = [left, top, left, top];
        let Some(b) = self.path.bounds() else { return none };
        // The points are within the coordinate limit, so the edges fit.
        let part = [left.max(b.x0.floor() as i64), top.max(b.y0.floor() as i64), right.min(b.x1.ceil() as i64), bottom.min(b.y1.ceil() as i64)];
        if part[0] < part[2] && part[1] < part[3] { part } else { none }
    }

    /// The mask's gray values over [`Self::region`] of `area`, with its value outside the path. The
    /// caller has checked that the region's pixels fit the memory allowed.
    pub(super) fn gray(&self, area: [i64; 4]) -> Result<Gray, String> {
        let too_large = || "a vector mask of the PSD file is too large to draw".to_string();
        let [left, top, right, bottom] = self.region(area);
        let (w, h) = (u32::try_from(right - left).map_err(|_| too_large())?, u32::try_from(bottom - top).map_err(|_| too_large())?);
        let value = |covered: u8| {
            let shown = if self.outside { 255 - covered } else { covered };
            soften(shown, self.density)
        };
        if w == 0 || h == 0 {
            return Ok((left, top, GrayImage::new(0, 0), self.beyond()));
        }
        let mut mask = tiny_skia::Mask::new(w, h).ok_or_else(too_large)?;
        let mut pen = tiny_skia::PathBuilder::new();
        let at = |p: Point| ((p.x - left as f64) as f32, (p.y - top as f64) as f32);
        for el in self.path.to_bezpath().elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    let (x, y) = at(p);
                    pen.move_to(x, y);
                }
                PathEl::LineTo(p) => {
                    let (x, y) = at(p);
                    pen.line_to(x, y);
                }
                PathEl::QuadTo(a, p) => {
                    let ((ax, ay), (x, y)) = (at(a), at(p));
                    pen.quad_to(ax, ay, x, y);
                }
                PathEl::CurveTo(a, b, p) => {
                    let ((ax, ay), (bx, by), (x, y)) = (at(a), at(b), at(p));
                    pen.cubic_to(ax, ay, bx, by, x, y);
                }
                PathEl::ClosePath => pen.close(),
            }
        }
        if let Some(path) = pen.finish() {
            let rule = match self.rule {
                FillRule::NonZero => tiny_skia::FillRule::Winding,
                FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
            };
            mask.fill_path(&path, rule, true, tiny_skia::Transform::identity());
        }
        let mut values = mask.take();
        values.iter_mut().for_each(|v| *v = value(*v));
        let gray = GrayImage::from_raw(w, h, values).ok_or_else(too_large)?;
        Ok((left, top, gray, self.beyond()))
    }
}

/// Mask value `v` at `density`: what it hides scaled by it.
pub(super) fn soften(v: u8, density: u8) -> u8 {
    let hides = (u16::from(255 - v) * u16::from(density) + 127) / 255;
    255 - hides as u8
}

/// The components of path records `records`, their subpaths in the canvas's pixels. An error for a
/// subpath whose knots aren't as many as it says, an unknown operation, a point past the coordinate
/// limit, or more than [`MAX_KNOTS`] knots.
fn components(records: &[PathRecord], frame: Frame) -> Result<Vec<Component>, ()> {
    let (mut out, mut knots, mut left): (Vec<Component>, Vec<PsdKnot>, usize) = (vec![], vec![], 0);
    let mut closed = true;
    if records.iter().filter(|r| r.is_knot()).count() > MAX_KNOTS {
        return Err(());
    }
    for r in records {
        if r.is_length() {
            if left != 0 {
                return Err(());
            }
            let [a, b, c, d, e, f, ..] = r.data;
            left = usize::from(u16::from_be_bytes([a, b]));
            closed = r.selector == selector::CLOSED_LENGTH;
            let operation = match i16::from_be_bytes([c, d]) {
                // Another subpath of the component before it.
                -1 if !out.is_empty() => continue,
                -1 | 1 => Operation::Unite,
                2 => Operation::Subtract,
                3 => Operation::Intersect,
                0 => Operation::Exclude,
                _ => return Err(()),
            };
            let rule = if u16::from_be_bytes([e, f]) == 2 { FillRule::NonZero } else { FillRule::EvenOdd };
            out.push(Component { operation, rule, outline: BezPath::new() });
        } else if let Some(knot) = r.knot() {
            left = left.checked_sub(1).ok_or(())?;
            knots.push(knot);
            if left == 0
                && let Some(c) = out.last_mut()
            {
                subpath(&mut c.outline, &knots, closed, frame)?;
                knots.clear();
            }
        }
    }
    if left == 0 { Ok(out) } else { Err(()) }
}

/// Add the subpath of `knots` to `outline`. One of a single knot is a loop when it is closed and
/// both its handles are drawn out; any other one has no area, and isn't added.
fn subpath(outline: &mut BezPath, knots: &[PsdKnot], closed: bool, frame: Frame) -> Result<(), ()> {
    let at = |(x, y): (f64, f64)| {
        let p = Point::new(x * frame.size.0 + frame.shift.0, y * frame.size.1 + frame.shift.1);
        if p.x.abs() <= frame.limit.0 && p.y.abs() <= frame.limit.1 { Ok(p) } else { Err(()) }
    };
    let (Some(first), Some(last)) = (knots.first(), knots.last()) else { return Ok(()) };
    if knots.len() == 1 && !(closed && first.pre != first.anchor && first.post != first.anchor) {
        return Ok(());
    }
    outline.move_to(at(first.anchor)?);
    let mut segment = |from: &PsdKnot, to: &PsdKnot| {
        let (a, b, p) = (at(from.post)?, at(to.pre)?, at(to.anchor)?);
        if from.post == from.anchor && to.pre == to.anchor {
            outline.line_to(p);
        } else {
            outline.curve_to(a, b, p);
        }
        Ok(())
    };
    for pair in knots.windows(2) {
        if let [from, to] = pair {
            segment(from, to)?;
        }
    }
    if closed {
        segment(last, first)?;
        outline.close_path();
    }
    Ok(())
}

/// Takes the `knots` of one mask from `allowance`. When too little is left, it starts again at
/// [`MAX_COMBINED`] if that much memory is known to be free, which it never is in the web app. An error
/// when it can't, and for a mask of more knots.
fn take(knots: usize, allowance: &mut usize) -> Result<(), ()> {
    if knots > *allowance {
        need_memory(COMBINED_MEMORY).map_err(|_| ())?;
        *allowance = MAX_COMBINED;
    }
    *allowance = allowance.checked_sub(knots).ok_or(())?;
    Ok(())
}

/// `parts` as one path, its fill rule, and whether the mask shows outside it. Without components the
/// path is empty, and the mask shows everything when `full`. A first component that subtracts or
/// intersects changes a mask that shows everything; any other one a mask that shows nothing.
fn combined(parts: Vec<Component>, full: bool, allowance: &mut usize) -> Result<(PathData, FillRule, bool), ()> {
    let Some(first) = parts.first() else { return Ok((PathData::default(), FillRule::NonZero, full)) };
    let start = matches!(first.operation, Operation::Subtract | Operation::Intersect);
    if let [only] = parts.as_slice() {
        return Ok((PathData::from_bezpath(&only.outline), only.rule, only.operation == Operation::Subtract));
    }
    let paths: Vec<PathData> = parts.iter().map(|p| PathData::from_bezpath(&p.outline)).collect();
    let knots = paths.iter().flat_map(|p| &p.subpaths).map(|s| s.anchors.len()).sum::<usize>().saturating_add(parts.len());
    take(knots, allowance)?;
    // How many components before each one intersect: a point outside such a component is hidden.
    let mut cuts = Vec::with_capacity(parts.len() + 1);
    cuts.push(0usize);
    for p in &parts {
        cuts.push(cuts.last().copied().unwrap_or(0) + usize::from(p.operation == Operation::Intersect));
    }
    let cut = |from: usize, to: usize| cuts.get(from) != cuts.get(to);
    // Is a point that lies in the components `inside`, in ascending order, and in no other one shown?
    let shown = |inside: &[usize]| {
        let (mut on, mut next) = (start, 0);
        for &k in inside {
            on &= !cut(next, k);
            on = match parts.get(k).map(|p| p.operation) {
                Some(Operation::Unite) => true,
                Some(Operation::Subtract) => false,
                Some(Operation::Exclude) => !on,
                Some(Operation::Intersect) | None => on,
            };
            next = k + 1;
        }
        on && !cut(next, parts.len())
    };
    let outside = shown(&[]);
    let filled: Vec<(&PathData, FillRule)> = paths.iter().zip(&parts).map(|(p, c)| (p, c.rule)).collect();
    let path = craft_pathops::try_boolean_n(&filled, |inside| shown(inside) != outside).map_err(|_| ())?;
    Ok((path, FillRule::NonZero, outside))
}
