//! The PICT writer: the art WMF gets, as a QuickDraw version 2 picture written through
//! [`craft_metafile::write::PictWriter`], which writes the records.
//!
//! The picture frame is the region in whole points; the drawing is in device units of up to 16 to
//! a point (the header's resolution, at most 1,152 dpi), as many as keep the frame within 16-bit
//! coordinates. QuickDraw has no curves, Bézier paths or pens with joins, so:
//!
//! - fills are polygons (`PaintPoly`) in the fill's color, filled even-odd as QuickDraw fills
//!   polygons: a path of several figures is one polygon that runs back along the line between its
//!   figures, and a non-zero fill is first resolved into figures that do not overlap. Art is cut
//!   to the frame first, which keeps every coordinate within 16 bits.
//! - strokes are their outlines (dashes cut first), filled the same way.
//! - inversions of what is below a path are polygons (`InvertPoly`) made as fills are. The figures of one
//!   with too many points for a polygon are split between several without a loss: polygons that invert in
//!   turn leave what two of them share as it was, as one even-odd fill of them all does.
//! - images are `DirectBitsRect` records of 24-bit pixels in tiles of at most 1,024 pixels on a
//!   side, packed by rows with PackBits; transparency is composited over white, and images that
//!   are turned or skewed by other than a quarter turn are written upright, filling their bounds.

use std::sync::Arc;

use craft_geom::{FillRule, PathData};
use craft_metafile::write::{Image, PICT_MAX_POLY_POINTS as MAX_POLY_POINTS, PictWriter};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};

use crate::scene::{LEAST_WIDTH, Op, Pen};

/// The largest 16-bit coordinate.
const MAX_I16: f64 = 32767.0;
/// Most device units a point (16, 1,152 dpi).
const MAX_SCALE: f64 = 16.0;
/// Curves are flattened to within this many device units.
const FLATNESS: f64 = 0.25;
/// A distance in device units that is too short to see and longer than the errors of the arithmetic.
const NUDGE: f64 = 1e-6;
/// The errors of the arithmetic are shorter than this distance in device units.
const ROUNDING: f64 = 1e-9;
/// Times the flatness is raised (four-fold each time) for a fill with too many points before it
/// is split into several polygons.
const COARSER: u32 = 3;
/// Most pixels along a side of one image record.
const TILE: usize = 1024;
/// Opacity at or above this is written as opaque.
const OPAQUE: f32 = 0.998;

/// A written picture and what it could not hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pict {
    pub bytes: Vec<u8>,
    /// Images with transparency were written over white.
    pub translucent_images: bool,
    /// Turned or skewed images were written upright, filling their bounds.
    pub turned_images: bool,
    /// A fill with more points than one polygon holds was written with its curves flattened more coarsely.
    pub coarsened_fills: bool,
    /// A fill with more points than one polygon holds was written as several polygons, so its
    /// holes may be filled.
    pub split_fills: bool,
    /// A figure with more points than one polygon holds was written with fewer.
    pub thinned_fills: bool,
    /// A non-zero fill too complex to resolve into figures that don't overlap was written even-odd.
    pub unresolved_fills: bool,
    /// A fill too complex to cut to the frame was written with its points past 16 bits moved in.
    pub uncut_fills: bool,
}

/// What a polygon does to the area it covers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    /// Paints it in a color.
    Color([u8; 3]),
    /// Inverts what is below it.
    Invert,
}

/// The device units a point for a picture `w` × `h` points: the most, up to [`MAX_SCALE`], that
/// keep its size within 16 bits.
pub(crate) fn units_per_point(w: f64, h: f64) -> f64 {
    let side = w.max(h);
    if side > 0.0 { (MAX_I16 / side).floor().clamp(1.0, MAX_SCALE) } else { MAX_SCALE }
}

/// The error for a region the picture frame can't hold: a side over 32,767 points.
pub(crate) fn check_region(region: Rect) -> Result<(), String> {
    if region.width().round() > MAX_I16 || region.height().round() > MAX_I16 {
        return Err("PICT pictures are at most 32,767 points on a side".into());
    }
    Ok(())
}

/// `v` rounded into 16 bits.
fn i16_of(v: f64) -> i16 {
    v.round().clamp(-MAX_I16, MAX_I16) as i16
}

/// Whether every point of `fig` lies on one line, so that it encloses no area.
fn collinear(fig: &[[i16; 2]]) -> bool {
    let Some(&[x0, y0]) = fig.first() else { return true };
    let (x0, y0) = (i64::from(x0), i64::from(y0));
    let Some(&[x1, y1]) = fig.iter().find(|p| **p != fig[0]) else { return true };
    let (dx, dy) = (i64::from(x1) - x0, i64::from(y1) - y0);
    fig.iter().all(|&[x, y]| dx * (i64::from(y) - y0) == dy * (i64::from(x) - x0))
}

struct Writer {
    pic: PictWriter,
    /// Document space to device units.
    to_dev: Affine,
    /// Device units a point.
    k: f64,
    /// The frame in document space, a little larger where 16 bits have room: art is cut to it.
    cut: Rect,
    /// The frame in device units.
    frame: Rect,
    lost: Pict,
}

/// Write `ops` as a PICT file of `region` (corners in order, finite, with an area). The clips in them are
/// left out: [`crate::scene::Scene`] finds what lies under an inversion by them, and has given a warning
/// for the art that they cut. The picture frame is the region's size in whole points, and the device frame
/// is that times the device units a point, so a reader maps one onto the other without scaling the drawing.
/// A region [`check_region`] refuses is refused.
pub(crate) fn write(ops: &[Op], region: Rect) -> Result<Pict, String> {
    check_region(region)?;
    let size = |v: f64| (v.round()).clamp(1.0, MAX_I16) as i16;
    let (w, h) = (size(region.width()), size(region.height()));
    let k = units_per_point(f64::from(w), f64::from(h));
    let units = k as i16;
    let pic = PictWriter::new(w, h, units).ok_or("PICT pictures are at most 32,767 points on a side")?;
    // Where the cut ends, in points: one past the frame, or the last that 16 bits reach.
    let end = |side: i16| (f64::from(side) + 1.0).min(MAX_I16 / k);
    let mut wr = Writer {
        pic,
        to_dev: Affine::scale(k) * Affine::translate(-region.origin().to_vec2()),
        k,
        cut: Rect::new(-1.0, -1.0, end(w), end(h)) + region.origin().to_vec2(),
        frame: Rect::new(0.0, 0.0, f64::from(w) * k, f64::from(h) * k),
        lost: Pict::default(),
    };
    for op in ops {
        match op {
            Op::Fill { path, rule, rgb, .. } => wr.fill(path, *rule, Ink::Color(*rgb)),
            Op::Invert { path, rule } => wr.fill(path, *rule, Ink::Invert),
            Op::Stroke { path, pen } => wr.stroke(path, pen),
            Op::Image { image, xf, opacity } => wr.image(image, *xf, *opacity),
            Op::Clip { .. } | Op::Unclip | Op::Unpainted { .. } => {}
        }
    }
    Ok(Pict { bytes: wr.pic.finish(), ..wr.lost })
}

impl Writer {
    /// `path` filled by `rule`, as polygons QuickDraw fills even-odd: cut to the frame (which also
    /// resolves a non-zero fill into figures that don't overlap) unless it is an even-odd fill
    /// inside the frame already.
    fn fill(&mut self, path: &BezPath, rule: FillRule, ink: Ink) {
        let b = path.bounding_box();
        let c = self.cut;
        if ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) || b.x0 >= c.x1 || c.x0 >= b.x1 || b.y0 >= c.y1 || c.y0 >= b.y1 {
            return;
        }
        let inside = self.cut.contains(b.origin()) && self.cut.contains(Point::new(b.x1, b.y1));
        let clean = if rule == FillRule::EvenOdd && inside {
            path.clone()
        } else {
            match self.cut_to_frame(&PathData::from_bezpath(path), rule) {
                Some(p) => p.to_bezpath(),
                // Too complex to resolve: written as it is, filled even-odd, its coordinates kept
                // within 16 bits.
                None => {
                    self.lost.unresolved_fills |= rule == FillRule::NonZero;
                    let d = self.to_dev.transform_rect_bbox(b);
                    self.lost.uncut_fills |= [d.x0, d.y0, d.x1, d.y1].iter().any(|v| v.round().abs() > MAX_I16);
                    path.clone()
                }
            }
        };
        self.polygons(&clean, ink);
    }

    /// The part of `path`, filled by `rule`, inside the frame, as figures that don't overlap. A
    /// non-zero fill with too many overlaps to cut at once is united in parts first. `None` when it
    /// is too complex for that too.
    fn cut_to_frame(&self, path: &PathData, rule: FillRule) -> Option<PathData> {
        let frame = PathData::from_bezpath(&self.cut.to_path(0.1));
        let cut = |path: &PathData| {
            let (op, precision) = (craft_pathops::BoolOp::Intersect, craft_pathops::DEFAULT_PRECISION);
            craft_pathops::try_boolean(path, rule, &frame, FillRule::NonZero, op, precision).ok()
        };
        cut(path).or_else(|| {
            let united = (rule == FillRule::NonZero).then(|| craft_pathops::try_normalize_in_parts(path, rule).ok()).flatten()?;
            cut(&united)
        })
    }

    /// A stroke's outline ([`Pen::outline`], with its dashes, caps, joins and miter limit), filled
    /// non-zero in its color as [`Writer::fill`] fills. It is at least [`LEAST_WIDTH`] device units
    /// wide, or one unit along a path of level and upright lines, so that the two sides of a line
    /// never round to the same units.
    fn stroke(&mut self, path: &BezPath, pen: &Pen) {
        if !(pen.width.is_finite() && pen.width > 0.0) {
            return;
        }
        let unit = 1.0 / self.k;
        let outline = if !self.is_level_or_upright(path) {
            pen.outline(path, LEAST_WIDTH, unit)
        } else if pen.width * self.k > 1.0 + ROUNDING {
            pen.outline(path, 1.0, unit)
        } else {
            // Both sides of a line one unit wide can lie halfway between two units. The move makes them
            // round the same way.
            Affine::translate((NUDGE * unit, NUDGE * unit)) * pen.outline(path, 1.0, unit)
        };
        self.fill(&outline, FillRule::NonZero, Ink::Color(pen.rgb));
    }

    /// Does each segment of `path` run straight across or straight down?
    fn is_level_or_upright(&self, path: &BezPath) -> bool {
        path.segments().all(|s| {
            let b = s.bounding_box();
            b.width().min(b.height()) * self.k < NUDGE
        })
    }

    /// The figures of `path` (document space) in device units, flattened to within `flatness`
    /// device units, each without repeated points and with three or more.
    fn figures(&self, path: &BezPath, flatness: f64) -> Vec<Vec<[i16; 2]>> {
        let mut figs: Vec<Vec<[i16; 2]>> = vec![];
        let mut cur: Vec<[i16; 2]> = vec![];
        let mut done = |cur: &mut Vec<[i16; 2]>| {
            if cur.len() > 1 && cur.first() == cur.last() {
                cur.pop();
            }
            if cur.len() > 2 {
                figs.push(std::mem::take(cur));
            }
            cur.clear();
        };
        let dev = self.to_dev * path.clone();
        craft_geom::flatten(dev.iter(), flatness, |el| match el {
            PathEl::MoveTo(p) => {
                done(&mut cur);
                cur.push([i16_of(p.x), i16_of(p.y)]);
            }
            PathEl::LineTo(p) => {
                let q = [i16_of(p.x), i16_of(p.y)];
                if cur.last() != Some(&q) {
                    cur.push(q);
                }
            }
            PathEl::ClosePath => done(&mut cur),
            _ => {}
        });
        done(&mut cur);
        figs
    }

    /// `path` drawn as polygons. All its figures go into one polygon, which returns along the
    /// lines between them: each such line is crossed twice and changes nothing in an even-odd
    /// fill. A path with more points than a polygon holds is flattened more coarsely, and past
    /// that split into several polygons. An inverted one is split as it is.
    fn polygons(&mut self, path: &BezPath, ink: Ink) {
        let count = |figs: &[Vec<[i16; 2]>]| figs.iter().map(|f| f.len() + 2).sum::<usize>();
        let coarser = if ink == Ink::Invert { 0 } else { COARSER };
        let mut flatness = FLATNESS;
        let mut figs = self.figures(path, flatness);
        let mut coarsened = false;
        for _ in 0..coarser {
            if count(&figs) <= MAX_POLY_POINTS {
                break;
            }
            flatness *= 4.0;
            coarsened = false;
            figs = craft_geom::bez::subpaths(path)
                .into_iter()
                .flat_map(|(range, _)| {
                    let subpath = BezPath::from_vec(path.elements()[range].to_vec());
                    let coarse = self.figures(&subpath, flatness);
                    // A small curved figure can collapse to two points, or to points on one line.
                    // Keep its finer outline rather than lose its area; splitting and thinning
                    // still bound polygon size.
                    if coarse.is_empty() || coarse.iter().any(|fig| collinear(fig)) {
                        self.figures(&subpath, FLATNESS)
                    } else {
                        coarsened |= subpath.elements().iter().any(|el| matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..)));
                        coarse
                    }
                })
                .collect();
        }
        if figs.is_empty() {
            return;
        }
        self.lost.coarsened_fills |= coarsened;
        let mut group: Vec<&[[i16; 2]]> = vec![];
        let mut points = 0;
        let thinned: Vec<Vec<[i16; 2]>> = figs
            .iter()
            .map(|fig| {
                // A figure no polygon holds keeps evenly spaced points, as many as one holds.
                let n = fig.len();
                if n + 2 <= MAX_POLY_POINTS {
                    return fig.clone();
                }
                self.lost.thinned_fills = true;
                let keep = MAX_POLY_POINTS - 2;
                (0..keep).map(|i| fig[i * n / keep]).collect()
            })
            .collect();
        for fig in &thinned {
            if !group.is_empty() && points + fig.len() + 2 > MAX_POLY_POINTS {
                self.lost.split_fills |= ink != Ink::Invert;
                self.poly(ink, &group);
                group.clear();
                points = 0;
            }
            points += fig.len() + 2;
            group.push(fig);
        }
        self.poly(ink, &group);
    }

    /// One polygon of `figs` in `ink`. Each figure is counted above at two points more than
    /// [`PictWriter::paint_poly`] adds for it, so every group fits one polygon and is written.
    fn poly(&mut self, ink: Ink, figs: &[&[[i16; 2]]]) {
        let _written = match ink {
            Ink::Color(rgb) => self.pic.paint_poly(rgb, figs),
            Ink::Invert => self.pic.invert_poly(figs),
        };
    }

    /// An image placed by `xf`, over white. Mirrored and quarter-turned images keep their
    /// placement; other turns and skews are written upright, filling their bounds.
    fn image(&mut self, img: &Arc<Image>, xf: Affine, opacity: f32) {
        let (w, h) = (img.width as usize, img.height as usize);
        if w == 0 || h == 0 || opacity <= 0.0 || img.rgba.len() < w * h * 4 {
            return;
        }
        let m = self.to_dev * xf;
        let [a, b, c, d, e, f] = m.as_coeffs();
        if ![a, b, c, d, e, f].iter().all(|v| v.is_finite()) {
            return;
        }
        let tiny = |v: f64| v.abs() < 1e-9;
        // Output pixel (x, y) shows source pixel `src(x, y)`, in an output `ow` × `oh`.
        let swapped = tiny(a) && tiny(d) && !tiny(b) && !tiny(c);
        let upright = tiny(b) && tiny(c) && !tiny(a) && !tiny(d);
        if !(upright || swapped) {
            self.lost.turned_images = true;
        }
        let (ow, oh) = if swapped { (h, w) } else { (w, h) };
        let (flip_x, flip_y) = if swapped { (c < 0.0, b < 0.0) } else { (upright && a < 0.0, upright && d < 0.0) };
        let src = |x: usize, y: usize| {
            let (x, y) = (if flip_x { ow - 1 - x } else { x }, if flip_y { oh - 1 - y } else { y });
            if swapped { (y, x) } else { (x, y) }
        };
        let dst = m.transform_rect_bbox(Rect::new(0.0, 0.0, w as f64, h as f64));
        // The device edges of output columns and rows, and the ones that reach into the frame.
        let edge = |from: f64, to: f64, n: usize, i: usize| from + (to - from) * i as f64 / n as f64;
        let span = |from: f64, to: f64, n: usize, lo: f64, hi: f64| {
            let first = (0..n).find(|&i| edge(from, to, n, i + 1) > lo);
            let last = (0..n).rev().find(|&i| edge(from, to, n, i) < hi);
            match (first, last) {
                (Some(f), Some(l)) if f <= l => Some((f, l + 1)),
                _ => None,
            }
        };
        let (Some((x0, x1)), Some((y0, y1))) =
            (span(dst.x0, dst.x1, ow, self.frame.x0, self.frame.x1), span(dst.y0, dst.y1, oh, self.frame.y0, self.frame.y1))
        else {
            return;
        };
        let alpha = opacity.clamp(0.0, 1.0);
        let mut translucent = false;
        let mut pixel = |x: usize, y: usize| {
            let (sx, sy) = src(x, y);
            let i = (sy * w + sx) * 4;
            let p = &img.rgba[i..i + 4];
            let a = f32::from(p[3]) / 255.0 * alpha;
            if a < OPAQUE {
                translucent = true;
            }
            [0, 1, 2].map(|c| (f32::from(p[c]) * a + 255.0 * (1.0 - a)).round() as u8)
        };
        // Tiles of up to `TILE` columns (rows). The edges between the visible columns lie in the
        // frame; an outer edge past 16 bits is moved in, so its column (row) is a tile of its own,
        // one color however far it is stretched.
        let tiles = |from: f64, to: f64, n: usize, first: usize, end: usize| {
            let far = |i: usize| edge(from, to, n, i).abs() > MAX_I16;
            let mut cuts = vec![];
            let (mut i, mut stop) = (first, end);
            if far(i) && i + 1 < stop {
                cuts.push((i, i + 1));
                i += 1;
            }
            let last = (far(stop) && i + 1 < stop).then(|| {
                stop -= 1;
                (stop, stop + 1)
            });
            while i < stop {
                let next = (i + TILE).min(stop);
                cuts.push((i, next));
                i = next;
            }
            cuts.extend(last);
            cuts
        };
        for (ty, ty1) in tiles(dst.y0, dst.y1, oh, y0, y1) {
            for (tx, tx1) in tiles(dst.x0, dst.x1, ow, x0, x1) {
                let rect = [
                    i16_of(edge(dst.x0, dst.x1, ow, tx)),
                    i16_of(edge(dst.y0, dst.y1, oh, ty)),
                    i16_of(edge(dst.x0, dst.x1, ow, tx1)),
                    i16_of(edge(dst.y0, dst.y1, oh, ty1)),
                ];
                if rect[2] > rect[0] && rect[3] > rect[1] {
                    let pixels: Vec<[u8; 3]> = (ty..ty1).flat_map(|y| (tx..tx1).map(move |x| (x, y))).map(|(x, y)| pixel(x, y)).collect();
                    // Tiles are at most `TILE` pixels a side and `rect` has an area, so the
                    // pixel map is written.
                    let _written = self.pic.direct_bits(tx1 - tx, ty1 - ty, &pixels, rect);
                }
            }
        }
        self.lost.translucent_images |= translucent;
    }
}
