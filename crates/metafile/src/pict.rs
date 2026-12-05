//! The PICT writer: a QuickDraw version 2 picture with the extended header, behind a PICT file's
//! 512 bytes of application data, by the opcodes and data layouts of Apple's *Imaging With
//! QuickDraw*, appendix A.
//!
//! The picture frame is the region in points; the drawing is in device units of up to 16 to a
//! point (the header's resolution, at most 1,152 dpi), as many as keep the frame within 16-bit
//! coordinates. QuickDraw has no curves, Bézier paths or pens with joins, so:
//!
//! - fills are polygons (`PaintPoly`) in the fill's color, filled even-odd as QuickDraw fills
//!   polygons: a path of several figures is one polygon that runs back along the line between its
//!   figures, and a non-zero fill is first resolved into figures that do not overlap. Art is cut
//!   to the frame first, which keeps every coordinate within 16 bits.
//! - strokes are their outlines (dashes cut first), filled the same way.
//! - images are `DirectBitsRect` records of 24-bit pixels in tiles of at most 1,024 pixels on a
//!   side, packed by rows with PackBits; transparency is composited over white, and images that
//!   are turned or skewed by other than a quarter turn are written upright, filling their bounds.

use std::sync::Arc;

use craft_metafile::write::Image;
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};
use vectorcraft_color::Paint;
use vectorcraft_doc::StrokeLayer;
use vectorcraft_geom::{FillRule, PathData};

use crate::scene::{Op, Pen};

/// The application data before the picture in a PICT file.
const FILE_HEADER: usize = 512;
/// The largest 16-bit coordinate.
const MAX_I16: f64 = 32767.0;
/// Most device units a point (16, 1,152 dpi).
const MAX_SCALE: f64 = 16.0;
/// Most points a polygon holds: its size, in bytes with its 10-byte head, is a signed 16-bit count.
const MAX_POLY_POINTS: usize = (i16::MAX as usize - 10) / 4;
/// Curves are flattened to within this many device units.
const FLATNESS: f64 = 0.25;
/// Times the flatness is raised (four-fold each time) for a fill with too many points before it
/// is split into several polygons.
const COARSER: u32 = 3;
/// Most pixels along a side of one image record.
const TILE: usize = 1024;
/// Opacity at or above this is written as opaque.
const OPAQUE: f32 = 0.998;

// Opcodes (*Imaging With QuickDraw*, table A-2).
const CLIP: u16 = 0x0001;
const PN_MODE: u16 = 0x0008;
const PN_PAT: u16 = 0x0009;
const VERSION: u16 = 0x0011;
const RGB_FG_COL: u16 = 0x001A;
const PAINT_POLY: u16 = 0x0071;
const DIRECT_BITS_RECT: u16 = 0x009A;
const OP_END_PIC: u16 = 0x00FF;
const HEADER_OP: u16 = 0x0C00;
/// The `patCopy` transfer mode.
const PAT_COPY: u16 = 8;

/// A written picture and what it could not hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pict {
    pub bytes: Vec<u8>,
    /// Images with transparency were written over white.
    pub translucent_images: bool,
    /// Turned or skewed images were written upright, filling their bounds.
    pub turned_images: bool,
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

/// The device units a point for a picture `w` × `h` points: the most, up to [`MAX_SCALE`], that
/// keep its size within 16 bits.
fn units_per_point(w: f64, h: f64) -> f64 {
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

/// Big-endian bytes being written.
struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    /// A rectangle as QuickDraw stores one: top, left, bottom, right.
    fn rect(&mut self, [left, top, right, bottom]: [i16; 4]) {
        self.i16(top);
        self.i16(left);
        self.i16(bottom);
        self.i16(right);
    }
    /// A zero up to the next even length: every version 2 opcode starts on a word.
    fn align(&mut self) {
        if self.0.len() % 2 == 1 {
            self.0.push(0);
        }
    }
}

/// `v` rounded into 16 bits.
fn i16_of(v: f64) -> i16 {
    v.round().clamp(-MAX_I16, MAX_I16) as i16
}

struct Writer {
    out: Out,
    /// Document space to device units.
    to_dev: Affine,
    /// Device units a point.
    k: f64,
    /// The frame in document space, a little larger: art is cut to it.
    cut: Rect,
    /// The frame in device units.
    frame: Rect,
    fg: Option<[u8; 3]>,
    lost: Pict,
}

/// Write `ops` (no clips: [`crate::scene::Scene`] gives none for this format) as a PICT file of
/// `region` (corners in order, finite, with an area, within [`check_region`]).
pub(crate) fn write(ops: &[Op], region: Rect) -> Pict {
    let k = units_per_point(region.width(), region.height());
    let size = |v: f64| (v.round()).clamp(1.0, MAX_I16) as i16;
    let (w, h) = (size(region.width()), size(region.height()));
    let dev = |v: f64| (v * k).round().clamp(1.0, MAX_I16) as i16;
    let (dw, dh) = (dev(region.width()), dev(region.height()));
    let mut wr = Writer {
        out: Out(vec![0; FILE_HEADER]),
        to_dev: Affine::scale(k) * Affine::translate(-region.origin().to_vec2()),
        k,
        cut: region.inflate(1.0, 1.0),
        frame: Rect::new(0.0, 0.0, f64::from(dw), f64::from(dh)),
        fg: None,
        lost: Pict::default(),
    };
    let o = &mut wr.out;
    // picSize (its low 16 bits, set at the end) and the frame at 72 dpi.
    o.u16(0);
    o.rect([0, 0, w, h]);
    o.u16(VERSION);
    o.u16(0x02FF);
    // The extended version 2 header: the device resolution and the frame in device units.
    let dpi = ((72.0 * k) as u32) << 16;
    o.u16(HEADER_OP);
    o.i16(-2);
    o.u16(0);
    o.u32(dpi);
    o.u32(dpi);
    o.rect([0, 0, dw, dh]);
    o.u32(0);
    o.u16(CLIP);
    o.u16(10);
    o.rect([0, 0, dw, dh]);
    // Shapes are painted with a solid pen in the foreground color.
    o.u16(PN_MODE);
    o.u16(PAT_COPY);
    o.u16(PN_PAT);
    o.bytes(&[0xFF; 8]);
    for op in ops {
        match op {
            Op::Fill { path, rule, rgb, .. } => wr.fill(path, *rule, *rgb),
            Op::Stroke { path, pen } => wr.stroke(path, pen),
            Op::Image { image, xf, opacity } => wr.image(image, *xf, *opacity),
            Op::Clip { .. } | Op::Unclip => {}
        }
    }
    wr.out.align();
    wr.out.u16(OP_END_PIC);
    let mut bytes = wr.out.0;
    let len = (bytes.len() - FILE_HEADER) as u16;
    bytes[FILE_HEADER..FILE_HEADER + 2].copy_from_slice(&len.to_be_bytes());
    Pict { bytes, ..wr.lost }
}

impl Writer {
    fn color(&mut self, rgb: [u8; 3]) {
        if self.fg != Some(rgb) {
            self.out.u16(RGB_FG_COL);
            for c in rgb {
                self.out.u16(u16::from(c) * 257);
            }
            self.fg = Some(rgb);
        }
    }

    /// `path` filled by `rule`, as polygons QuickDraw fills even-odd: cut to the frame (which also
    /// resolves a non-zero fill into figures that don't overlap) unless it is an even-odd fill
    /// inside the frame already.
    fn fill(&mut self, path: &BezPath, rule: FillRule, rgb: [u8; 3]) {
        let b = path.bounding_box();
        let c = self.cut;
        if ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()) || b.x0 >= c.x1 || c.x0 >= b.x1 || b.y0 >= c.y1 || c.y0 >= b.y1 {
            return;
        }
        let inside = self.cut.contains(b.origin()) && self.cut.contains(Point::new(b.x1, b.y1));
        let clean = if rule == FillRule::EvenOdd && inside {
            path.clone()
        } else {
            let cut = PathData::from_bezpath(&self.cut.to_path(0.1));
            match vectorcraft_pathops::try_boolean(
                &PathData::from_bezpath(path),
                rule,
                &cut,
                FillRule::NonZero,
                vectorcraft_pathops::BoolOp::Intersect,
                vectorcraft_pathops::DEFAULT_PRECISION,
            ) {
                Ok(p) => p.to_bezpath(),
                // Too complex to resolve: written as it is, filled even-odd, its coordinates kept
                // within 16 bits.
                Err(_) => {
                    self.lost.unresolved_fills |= rule == FillRule::NonZero;
                    let d = self.to_dev.transform_rect_bbox(b);
                    self.lost.uncut_fills |= [d.x0, d.y0, d.x1, d.y1].iter().any(|v| v.abs() > MAX_I16);
                    path.clone()
                }
            }
        };
        self.polygons(&clean, rgb);
    }

    /// A stroke's outline (`vectorcraft_effects::stroke::line_outline`, with its dashes, caps,
    /// joins and miter limit), filled non-zero in its color as [`Writer::fill`] fills. A stroke
    /// thinner than a device unit is written one unit wide.
    fn stroke(&mut self, path: &BezPath, pen: &Pen) {
        if !(pen.width.is_finite() && pen.width > 0.0) {
            return;
        }
        let width = pen.width.max(1.0 / self.k);
        let mut st = StrokeLayer::new(Paint::None, width);
        st.cap = pen.cap;
        st.join = pen.join;
        st.miter_limit = pen.miter;
        st.dash = pen.dash.clone();
        let outline = vectorcraft_effects::stroke::line_outline(path, &st, width, FLATNESS / self.k);
        self.fill(&outline, FillRule::NonZero, pen.rgb);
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
        vectorcraft_geom::flatten(dev.iter(), flatness, |el| match el {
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

    /// `path` painted as polygons. All its figures go into one polygon, which returns along the
    /// lines between them: each such line is crossed twice and changes nothing in an even-odd
    /// fill. A path with more points than a polygon holds is flattened more coarsely, and past
    /// that split into several polygons.
    fn polygons(&mut self, path: &BezPath, rgb: [u8; 3]) {
        let count = |figs: &[Vec<[i16; 2]>]| figs.iter().map(|f| f.len() + 2).sum::<usize>();
        let mut flatness = FLATNESS;
        let mut figs = self.figures(path, flatness);
        for _ in 0..COARSER {
            if count(&figs) <= MAX_POLY_POINTS {
                break;
            }
            flatness *= 4.0;
            figs = vectorcraft_geom::bez::subpaths(path)
                .into_iter()
                .flat_map(|(range, _)| {
                    let subpath = BezPath::from_vec(path.elements()[range].to_vec());
                    let coarse = self.figures(&subpath, flatness);
                    // A small curved figure can collapse to two points. Keep its finer outline
                    // rather than leave it out; splitting and thinning still bound polygon size.
                    if coarse.is_empty() { self.figures(&subpath, FLATNESS) } else { coarse }
                })
                .collect();
        }
        if figs.is_empty() {
            return;
        }
        self.color(rgb);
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
                self.lost.split_fills = true;
                self.poly(&group);
                group.clear();
                points = 0;
            }
            points += fig.len() + 2;
            group.push(fig);
        }
        self.poly(&group);
    }

    /// One `PaintPoly` of `figs`: each figure back to its start, then the next; after the last,
    /// back through the starts to the first.
    fn poly(&mut self, figs: &[&[[i16; 2]]]) {
        let mut pts: Vec<[i16; 2]> = Vec::with_capacity(figs.iter().map(|f| f.len() + 2).sum());
        for f in figs {
            pts.extend_from_slice(f);
            pts.push(f[0]);
        }
        pts.extend(figs.iter().rev().skip(1).map(|f| f[0]));
        let (mut l, mut t, mut r, mut b) = (i16::MAX, i16::MAX, i16::MIN, i16::MIN);
        for p in &pts {
            (l, t, r, b) = (l.min(p[0]), t.min(p[1]), r.max(p[0]), b.max(p[1]));
        }
        self.out.u16(PAINT_POLY);
        self.out.u16((10 + 4 * pts.len()) as u16);
        self.out.rect([l, t, r, b]);
        for p in &pts {
            self.out.i16(p[1]);
            self.out.i16(p[0]);
        }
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
                    let rows: Vec<Vec<[u8; 3]>> = (ty..ty1).map(|y| (tx..tx1).map(|x| pixel(x, y)).collect()).collect();
                    self.bits(&rows, tx1 - tx, ty1 - ty, rect);
                }
            }
        }
        self.lost.translucent_images |= translucent;
    }

    /// One `DirectBitsRect` of `rows` (`tw` × `th` pixels) into `dst` (left, top, right, bottom),
    /// 32-bit pixels: rows of a red, a green and a blue plane, each row packed with PackBits; a
    /// pixel map narrower than two pixels has unpacked rows of `0RGB` pixels.
    fn bits(&mut self, rows: &[Vec<[u8; 3]>], tw: usize, th: usize, dst: [i16; 4]) {
        let row_bytes = 4 * tw;
        let o = &mut self.out;
        o.align();
        o.u16(DIRECT_BITS_RECT);
        o.u32(0xFF);
        o.u16(row_bytes as u16 | 0x8000);
        o.rect([0, 0, tw as i16, th as i16]);
        // pmVersion, packType 4 (component planes), packSize, 72 dpi.
        o.u16(0);
        o.u16(4);
        o.u32(0);
        o.u32(72 << 16);
        o.u32(72 << 16);
        // RGBDirect, 32 bits a pixel, 3 components of 8 bits, no plane bytes, table or reserve.
        o.u16(16);
        o.u16(32);
        o.u16(3);
        o.u16(8);
        o.u32(0);
        o.u32(0);
        o.u32(0);
        o.rect([0, 0, tw as i16, th as i16]);
        o.rect(dst);
        // srcCopy.
        o.u16(0);
        let mut plane = Vec::with_capacity(3 * tw);
        let mut packed = Vec::with_capacity(3 * tw + 3 * tw / 128 + 2);
        for row in rows {
            if row_bytes < 8 {
                for p in row {
                    o.u8(0);
                    o.bytes(p);
                }
                continue;
            }
            plane.clear();
            for c in 0..3 {
                plane.extend(row.iter().map(|p| p[c]));
            }
            packed.clear();
            packbits(&plane, &mut packed);
            if row_bytes > 250 {
                o.u16(packed.len() as u16);
            } else {
                o.u8(packed.len() as u8);
            }
            o.bytes(&packed);
        }
        o.align();
    }
}

/// `src` packed with PackBits: runs of two to 128 equal bytes as a count byte `1 - n` and the
/// byte, other bytes in literal runs of up to 128 behind a count byte `n - 1`.
fn packbits(src: &[u8], out: &mut Vec<u8>) {
    let run_at = |i: usize| src[i..].iter().take(128).take_while(|&&b| b == src[i]).count();
    let mut i = 0;
    while i < src.len() {
        let run = run_at(i);
        if run >= 2 {
            out.push((1 - run as i16) as u8);
            out.push(src[i]);
            i += run;
            continue;
        }
        let start = i;
        while i < src.len() && i - start < 128 && (i == start || run_at(i) < 3) {
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&src[start..i]);
    }
}
