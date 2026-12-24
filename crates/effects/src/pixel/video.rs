//! Effect › Video: De-Interlace and NTSC Colors.

use craft_geom::Point;

use super::PixelSpace;

/// The tallest field line De-Interlace reads across (document units): one pixel at the lowest
/// document raster resolution, 1 ppi.
pub(super) const MAX_LINE: f64 = 72.0;

/// De-Interlace: the odd (or, with `even`, the even) fields of the image are made again from the
/// others. The fields are the lines of the document's raster grid (each [`PixelSpace::line`]
/// tall, numbered from 1 at the top of the page): a line taken out becomes a copy of the line
/// above it (the one below at the top), or with `interpolate` the average of the two.
pub(super) fn deinterlace(px: &mut [[u8; 4]], w: usize, h: usize, space: &PixelSpace, even: bool, interpolate: bool) {
    let line = space.line;
    let to_px = space.to_doc.inverse();
    if !(line.is_finite() && line > 0.0 && to_px.is_finite() && space.to_doc.is_finite()) {
        return;
    }
    let src = px.to_vec();
    // The line a pixel centre at `y` lies in. One on the edge of two lines lies in the lower one,
    // whatever its rounding error.
    let line_at = |y: f64| (y / line + 1e-6).floor();
    // The pixel holding document point `q`, and the line its centre lies in.
    let at = |q: Point| {
        let p = to_px * q;
        if !(p.x >= 0.0 && p.y >= 0.0 && p.x < w as f64 && p.y < h as f64) {
            return None;
        }
        let centre = space.to_doc * Point::new(p.x.floor() + 0.5, p.y.floor() + 0.5);
        Some((*src.get(p.y as usize * w + p.x as usize)?, line_at(centre.y)))
    };
    // What line `k` holds at `q`. On turned lines the pixel at `q` can have its centre in the next
    // line, or `q` can lie outside the picture, so the pixels at the middle of line `k` are tried
    // after it. Pixels taller than a line skip lines, so the pixel at `q` stands for a line with no
    // pixel centre in it.
    let skips = space.px > line * (1.0 + 1e-9);
    let sample = |q: Point, k: f64| {
        let middle = (k + 0.5) * line;
        let beside = 0.5 * space.px;
        let first = at(q);
        let others = [0.0, -beside, beside].into_iter().filter_map(|dx| at(Point::new(q.x + dx, middle)));
        first.into_iter().chain(others).find(|(_, held)| *held == k).or(first.filter(|_| skips)).map(|(v, _)| v)
    };
    // The parts of the picture `nearest` looks in, by the first and last pixel centres and where
    // those at the corners lie across the lines: inside the empty pixels that can surround the art
    // and the soft pixels at its edge, then the whole picture.
    let parts = [3.5, 0.5].map(|first| {
        let (last_x, last_y) = (w as f64 - first, h as f64 - first);
        let corners = [(first, first), (last_x, first), (first, last_y), (last_x, last_y)].map(|(x, y)| (space.to_doc * Point::new(x, y)).y);
        let (top, bottom) = corners.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| (lo.min(*y), hi.max(*y)));
        (first, last_x, last_y, top, bottom)
    });
    let [along_x, along_y, ..] = to_px.as_coeffs();
    // The pixel of line `k` nearest to `q` along the line, covered at least as much as `alpha` and at
    // most two lines from `q` ([`PixelFx::reach`](super::PixelFx::reach)): near a corner of the
    // picture, a line can lie in the picture only to the side of `q`. It is looked for at the middle
    // of the line, or as near to it as the picture reaches.
    let nearest = |q: Point, k: f64, alpha: u8| {
        parts.iter().find_map(|&(first, last_x, last_y, top, bottom)| {
            let y = ((k + 0.5) * line).min(bottom).max(top);
            let p = to_px * Point::new(q.x, y);
            let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
            for (p, along, last) in [(p.x, along_x, last_x), (p.y, along_y, last_y)] {
                if along.abs() * space.px < 1e-9 {
                    // The line runs along this side of the picture.
                    if !(p >= first - 0.5 && p < last + 0.5) {
                        return None;
                    }
                    continue;
                }
                let (a, b) = ((first - p) / along, (last - p) / along);
                (lo, hi) = (lo.max(a.min(b)), hi.min(a.max(b)));
            }
            // At a corner the two ends meet, up to rounding errors.
            if last_x < first || last_y < first || lo > hi + 1e-6 * space.px {
                return None;
            }
            let dx = 0.0f64.min(hi).max(lo);
            [0.0, -0.5, 0.5, -1.0, 1.0].into_iter().find_map(|step| {
                let dx = dx + step * space.px;
                let near = dx.hypot(y - q.y) <= 2.0 * line;
                at(Point::new(q.x + dx, y)).filter(|(v, held)| near && *held == k && v[3] >= alpha).map(|(v, _)| v)
            })
        })
    };
    // `v` covering no more of its pixel than `alpha`, so the soft pixels at the edge of the art stay.
    let covering = |v: [u8; 4], alpha: u8| {
        let (from, to) = (u16::from(v[3]), u16::from(alpha));
        if from > to { v.map(|c| ((u16::from(c) * to + from / 2) / from) as u8) } else { v }
    };
    for (i, out) in px.iter_mut().enumerate().take(w.saturating_mul(h)) {
        let q = space.to_doc * Point::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5);
        let k = line_at(q.y);
        // Line k + 1: odd lines have an even k.
        if !k.is_finite() || ((k as i64).rem_euclid(2) == 1) != even {
            continue;
        }
        let (mut above, mut below) = (sample(Point::new(q.x, q.y - line), k - 1.0), sample(Point::new(q.x, q.y + line), k + 1.0));
        // Nothing is painted where the picture is empty.
        let corner = above.is_none() && below.is_none() && out[3] > 0;
        if corner {
            (above, below) = (nearest(q, k - 1.0, out[3]), nearest(q, k + 1.0, out[3]));
        }
        let made = match (interpolate, above, below) {
            (true, Some(a), Some(b)) => Some([0, 1, 2, 3].map(|c| (u16::from(a[c]) + u16::from(b[c])).div_ceil(2) as u8)),
            (_, a, b) => a.or(b),
        };
        if let Some(v) = made {
            *out = if corner { covering(v, out[3]) } else { v };
        }
    }
}

/// NTSC Colors: colours a television's composite signal can't carry are made less saturated,
/// keeping their brightness. In YIQ, the luma plus the chroma's amplitude must stay within 110 %
/// of white and the luma minus it above −20 %; a colour past either has its chroma cut to fit.
pub(super) fn ntsc(px: &mut [[u8; 4]]) {
    for p in px.iter_mut() {
        let a = f32::from(p[3]) / 255.0;
        if a <= 0.0 {
            continue;
        }
        // Straight colour (the pixels are premultiplied).
        let [r, g, b] = [p[0], p[1], p[2]].map(|v| (f32::from(v) / 255.0 / a).min(1.0));
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let (i, q) = (0.596 * r - 0.274 * g - 0.322 * b, 0.211 * r - 0.523 * g + 0.312 * b);
        let c = i.hypot(q);
        let mut keep = 1.0f32;
        if y + c > 1.1 {
            keep = keep.min((1.1 - y) / c);
        }
        if y - c < -0.2 {
            keep = keep.min((y + 0.2) / c);
        }
        if keep >= 1.0 || !keep.is_finite() {
            continue;
        }
        let (i, q) = (i * keep.max(0.0), q * keep.max(0.0));
        let rgb = [y + 0.956 * i + 0.621 * q, y - 0.272 * i - 0.647 * q, y - 1.106 * i + 1.703 * q];
        let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * a * 255.0).round() as u8);
        *p = [r, g, b, p[3]];
    }
}
