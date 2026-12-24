//! Retype on a placed image (`type.retype` with an image selected). The image is traced in black
//! and white by Image Trace's own steps ([`vectorcraft_trace`]: a threshold, regions with small
//! specks merged away, and outlines fitted as curves). The ink is the dark pixels, or the light ones
//! on a dark background ([`light_ink`]). Its parts are grouped into letters, and
//! each letter becomes a shape for Retype's matcher, with a tolerance, as an outlined glyph does. A
//! letter matches only a glyph of a font the app has; no model is used and nothing is learned.
//! Setting an image's text as new type above it, the trace settings, the choice of ink, the grouping
//! rules and the default tolerance are VectorCraft's own.

use kurbo::{Affine, BezPath, Rect, Shape};
use serde_json::Value;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, ImageObject, Node, NodeId};
use vectorcraft_trace as tr;

use super::super::colormgmt::ImageSampleSpace;
use super::super::{EngineError, Result, bad};
use super::Piece;

/// The tolerance letters traced from an image are matched with when `tolerance` is left out: a
/// traced outline is rarely exactly a glyph's.
pub(super) const DEFAULT_TOLERANCE: f64 = 0.03;

/// Pixels darker than this are dark when `threshold` is left out (Image Trace's default).
pub(super) const DEFAULT_THRESHOLD: u8 = 128;

/// Specks of ink smaller than this many pixels are merged into the paper: noise, not letters.
const NOISE: u32 = 2;

/// At most this many anchors are traced from one image; a busier image is an error.
const MAX_ANCHORS: usize = 500_000;

/// At most this many ink parts of one image are grouped into letters (grouping compares each with
/// each); the rows past them are left out ([`kept_parts`]).
const MAX_PARTS: usize = 4096;

/// A lookup visits at most this many tree nodes, each holding at most eight boxes.
const MAX_NEIGHBOR_NODES: usize = 256;

/// Command `c`'s `threshold` param: a whole number from 0 to 255 (`128.0` is one too).
pub(super) fn threshold_param(c: &str, p: &Value) -> Result<u8> {
    match p.get("threshold") {
        None => Ok(DEFAULT_THRESHOLD),
        Some(v) => v
            .as_u64()
            .or_else(|| v.as_f64().filter(|t| t.fract() == 0.0 && (0.0..=255.0).contains(t)).map(|t| t as u64))
            .and_then(|t| u8::try_from(t).ok())
            .ok_or_else(|| bad(c, "threshold must be a whole number from 0 to 255")),
    }
}

/// Validate the displayed pixels even when the command has no room for more letters.
pub(super) fn validate(d: &Document, n: &Node, img: &ImageObject) -> Result<()> {
    vectorcraft_doc::cancel::check()?;
    let img = d.shown_image(n, img);
    let blob = d.image_blob(&img).ok_or_else(|| EngineError::Other(format!("image data `{}` is missing", img.key)))?;
    tr::Raster::decode_to_fit(&blob.bytes).map_err(|e| EngineError::Other(e.to_string()))?;
    Ok(())
}

/// Pixel `p`'s gray, as Black and White compares it with the threshold.
fn luma([r, g, b, _]: [u8; 4]) -> u32 {
    (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 + 500) / 1000
}

/// Which opaque pixels of an image are its lettering's ink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ink {
    threshold: u8,
    /// The ink is the pixels that are not darker than `threshold`, not the darker ones.
    light: bool,
}

impl Ink {
    /// The pixels darker than `threshold`.
    pub(super) fn dark(threshold: u8) -> Self {
        Self { threshold, light: false }
    }

    /// The pixels as light as `threshold` or lighter.
    pub(super) fn light(threshold: u8) -> Self {
        Self { threshold, light: true }
    }

    /// Whether an opaque pixel of gray `luma` is ink.
    fn holds(self, luma: u32) -> bool {
        (luma < u32::from(self.threshold)) != self.light
    }

    /// Whether ink of gray `luma` is far enough from the threshold to be no edge pixel: past half
    /// way from it to black, or to white for light ink.
    fn is_solid(self, luma: u32) -> bool {
        let t = u32::from(self.threshold);
        if self.light { 255u32.saturating_sub(luma) < (256 - t) / 2 } else { luma < t / 2 }
    }
}

/// What light lettering stands on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Backdrop {
    /// Dark pixels.
    Dark,
    /// Transparent pixels, in an image with no dark ones.
    Clear,
}

/// The backdrop of the lettering of `raster` when that is light at `threshold`: dark when most of the
/// image, most of its border and nine tenths of the border's opaque pixels are dark (heavy dark
/// letters cropped to their edges leave more of the border light), and clear when no opaque pixel is
/// dark and at least a tenth of the image is transparent (the rounded corners of a light card are
/// less). `None` for any other image: one with no light pixel has no light lettering, and at
/// threshold 0 no pixel is ink.
pub(super) fn light_ink(raster: &tr::Raster, threshold: u8) -> Result<Option<Backdrop>> {
    const DARK: usize = 0;
    const LIGHT: usize = 1;
    const CLEAR: usize = 2;
    let (w, h) = (raster.width as usize, raster.height as usize);
    if threshold == 0 || w == 0 {
        return Ok(None);
    }
    // How many pixels are dark, light and transparent, in all and along the border.
    let (mut all, mut border) = ([0u64; 3], [0u64; 3]);
    for (y, row) in raster.rgba.chunks_exact(w * 4).enumerate() {
        vectorcraft_doc::cancel::check()?;
        for (x, &p) in row.as_chunks::<4>().0.iter().enumerate() {
            let tone = if p[3] < 128 {
                CLEAR
            } else if luma(p) < u32::from(threshold) {
                DARK
            } else {
                LIGHT
            };
            all[tone] += 1;
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                border[tone] += 1;
            }
        }
    }
    let mostly = |counts: &[u64; 3], tone: usize| 2 * counts[tone] > counts.iter().sum::<u64>();
    Ok(if all[LIGHT] == 0 {
        None
    } else if mostly(&all, DARK) && mostly(&border, DARK) && border[DARK] >= 9 * border[LIGHT] {
        Some(Backdrop::Dark)
    } else if all[DARK] == 0 && 10 * all[CLEAR] >= all.iter().sum::<u64>() {
        Some(Backdrop::Clear)
    } else {
        None
    })
}

/// The share of the inside of part `t`'s outer contour that is inked: 1 for a part with no hole.
/// A page of text keeps most of its inside, and a frame has little.
fn inked_share(t: &tr::TracedPath) -> f64 {
    let outer = t.path.subpaths.iter().map(|s| s.area().abs()).fold(0.0, f64::max);
    if outer > 0.0 { t.pixels as f64 / outer } else { 1.0 }
}

/// Whether the light ink `traced` is mostly panels with dark text on them. More than half of it
/// lies in parts with three or more holes, which few letters have, that are at least half inked.
/// Or one part with a hole, at least three quarters inked, has all the other light ink within its
/// box, specks of a hundredth of its pixels in all aside: a label with a letter or two. One heavy
/// light letter alone looks the same.
fn mostly_panels(traced: &[tr::TracedPath]) -> bool {
    let pixels = |t: &tr::TracedPath| t.pixels as u64;
    let pages: u64 = traced.iter().filter(|t| t.path.subpaths.len() > 3 && inked_share(t) >= 0.5).map(pixels).sum();
    if 2 * pages > traced.iter().map(pixels).sum::<u64>() {
        return true;
    }
    let Some(largest) = traced.iter().max_by_key(|t| t.pixels) else { return false };
    let bounds = |t: &tr::TracedPath| t.path.to_bezpath().bounding_box();
    let label = bounds(largest);
    let outside: u64 = traced.iter().filter(|t| !label.contains_rect(bounds(t))).map(pixels).sum();
    largest.path.subpaths.len() > 1 && inked_share(largest) >= 0.75 && 100 * outside <= pixels(largest)
}

/// The gray negative of `raster`, with its alpha. The gray of each pixel ([`luma`]) is the exact
/// complement, so the pixels a threshold splits stay split the same way.
fn negative(raster: &tr::Raster) -> tr::Raster {
    let mut out = raster.clone();
    for p in out.rgba.as_chunks_mut::<4>().0 {
        let gray = u8::MAX - u8::try_from(luma(*p)).unwrap_or(u8::MAX);
        *p = [gray, gray, gray, p[3]];
    }
    out
}

/// The parts of `raster` darker than `threshold`, traced in black and white.
fn dark_parts(raster: &tr::Raster, threshold: u8) -> Result<Vec<tr::TracedPath>> {
    let params = tr::TraceParams {
        mode: tr::Mode::BlackAndWhite,
        threshold,
        paths: 90.0,
        corners: 75.0,
        noise: NOISE,
        ignore_white: true,
        ..tr::TraceParams::default()
    };
    let res = tr::trace_watched(raster, &params, MAX_ANCHORS, &|done, total| {
        vectorcraft_doc::cancel::progress(done, total, "Tracing image");
        !vectorcraft_doc::cancel::is_cancelled()
    })
    .map_err(|e| match e {
        tr::TraceError::Cancelled => EngineError::Cancelled,
        other => EngineError::Other(other.to_string()),
    })?;
    vectorcraft_doc::cancel::check()?;
    Ok(res.paths.into_iter().filter(|tp| tp.stroke.is_none()).collect())
}

/// The ink parts of `raster` at `threshold`, and which pixels they were traced from. Light ink is
/// traced as the dark ink of the negative, at the threshold that splits the pixels the same way.
/// Light ink on a dark backdrop that is mostly panels is left, and the dark ink is traced, as it is
/// when the image does not paint its light pixels (`paints_light`) and when they are only specks
/// that the tracer drops, as around a dark stroke cropped to its edges. A clear backdrop has no dark ink
/// that could be text on a panel.
pub(super) fn ink_parts(raster: &tr::Raster, threshold: u8, paints_light: bool) -> Result<(Vec<tr::TracedPath>, Ink)> {
    if paints_light && let Some(backdrop) = light_ink(raster, threshold)? {
        let traced = dark_parts(&negative(raster), (u8::MAX - threshold).saturating_add(1))?;
        if !traced.is_empty() && (backdrop == Backdrop::Clear || !mostly_panels(&traced)) {
            return Ok((traced, Ink::light(threshold)));
        }
    }
    Ok((dark_parts(raster, threshold)?, Ink::dark(threshold)))
}

/// The letters of image `img` (object `n` of `d`) in reading order, as shapes in document space:
/// rows from the top, each from the left. At most `room` letters; `truncated` is set when more
/// were left out. Each letter takes the next id from `next`, and the first one ends any line
/// before it.
pub(super) fn letters(
    d: &Document,
    n: &Node,
    img: &ImageObject,
    threshold: u8,
    room: usize,
    next: &mut u64,
    truncated: &mut bool,
) -> Result<Vec<Piece>> {
    vectorcraft_doc::cancel::check()?;
    // The pixels the image shows: with its color mask applied, when it has one.
    let img = d.shown_image(n, img);
    let blob = d.image_blob(&img).ok_or_else(|| EngineError::Other(format!("image data `{}` is missing", img.key)))?;
    // An image over the tracer's size is traced scaled down; the shapes are scaled back.
    let (source, profile, layout) = tr::Raster::decode_source_with_profile(&blob.bytes).map_err(|e| EngineError::Other(e.to_string()))?;
    let oversized = u64::from(source.width) * u64::from(source.height) > tr::MAX_PIXELS;
    let raster = if oversized {
        let fitted = tr::Raster::fitted(&source, tr::MAX_PIXELS);
        drop(source);
        fitted
    } else {
        source
    };
    // A colorized image shows its ink in the colorize color, unless its pixels do not take it (a
    // linked image showing a preview that is not grayscale), as the renderer draws it. Its white
    // pixels are clear unless it is opaque on the canvas with Overprint Preview off (whether or not
    // that view is on), so light letters have no color of their own then.
    let colorize = n.extras().colorize.as_deref().filter(|paint| paint.color().is_some() && blob.takes_colorize());
    let paints_light = colorize.is_none() || (n.colorize_opaque() && !n.colorize_clear_on_screen());
    let (traced, ink) = ink_parts(&raster, threshold, paints_light)?;
    let (parts, cut) = kept_parts(traced.iter().map(|tp| tp.path.to_bezpath()).collect(), MAX_PARTS)?;
    drop(traced);
    *truncated |= cut;
    // Pixel space of the decoded raster → the image's pixel space → the document.
    let sx = f64::from(img.width.max(1)) / f64::from(raster.width.max(1));
    let sy = f64::from(img.height.max(1)) / f64::from(raster.height.max(1));
    let xf = img.xf * Affine::scale_non_uniform(sx, sy);
    let mut letters = reading_order(without_specks(grouped(parts)));
    if letters.len() > room {
        *truncated = true;
        letters.truncate(room);
    }
    let mut appearance = Appearance::default();
    // Light ink of a colorized image takes the tint of the colorize color its darkness gives, which
    // for white is white. The tint keeps the color's swatch.
    appearance.set_fill(match colorize {
        Some(paint) if !ink.light => paint.clone(),
        _ => {
            let profile = vectorcraft_doc::source_icc::SampleProfile::resolve(profile.as_deref(), !layout.is_gray());
            let mut source = None;
            if oversized && profile.needs_conversion() && !letters.is_empty() {
                // Re-decode after tracing, then convert the original allocation in bounded runs.
                // The raw fitted image still determines which pixels are ink. No second fitted
                // color image or full-size converted copy is allocated.
                let (mut decoded, _, _) = tr::Raster::decode_source_with_profile(&blob.bytes).map_err(|e| EngineError::Other(e.to_string()))?;
                let mut scratch = vectorcraft_doc::source_icc::Scratch::default();
                for run in decoded.rgba.as_chunks_mut::<4>().0.chunks_mut(4096) {
                    vectorcraft_doc::cancel::check()?;
                    profile.convert_rgba(run, &mut scratch);
                }
                source = Some(decoded);
            }
            let shown = profiled_ink_color(&raster, ink, &letters, &profile, source.as_ref())?;
            match colorize {
                Some(Paint::Solid { color, swatch, tint }) => {
                    let [r, g, b] = shown.to_rgb();
                    let dark = (1.0 - (0.2126 * r + 0.7152 * g + 0.0722 * b)).clamp(0.0, 1.0);
                    let tint = if swatch.is_some() { tint * dark } else { 1.0 };
                    Paint::Solid { color: color.tinted(dark), swatch: swatch.clone(), tint }
                }
                _ => Paint::solid(shown),
            }
        }
    });
    let parent = d.parent_of(n.id);
    let mut out = vec![];
    for (k, path) in letters.into_iter().enumerate() {
        out.push(Piece {
            id: NodeId(*next),
            parent,
            after_barrier: k == 0,
            path: xf * path,
            // Traced ink: outer contours with their holes, filled by the even-odd rule.
            nonzero: false,
            filled: true,
            appearance: appearance.clone(),
            // The image's own transparency, which its letters' type takes.
            opacity: n.opacity,
            blend: n.blend,
            keeps_outline: false,
            image: Some(n.id),
        });
        *next = next.saturating_add(1);
    }
    Ok(out)
}

/// [`profiled_ink_color`] of dark ink in an image with no profile.
#[cfg(test)]
pub(super) fn ink_color(raster: &tr::Raster, threshold: u8, letters: &[BezPath]) -> Result<Color> {
    profiled_ink_color(raster, Ink::dark(threshold), letters, &vectorcraft_doc::source_icc::SampleProfile::resolve(None, true), None)
}

/// The mean color of the retained letters' opaque ink, preferring solid samples
/// ([`Ink::is_solid`]) to exclude the blended edges. Discarded noise and omitted rows supply no samples.
/// Black, or white for light ink, when the retained paths contain no ink sample.
pub(super) fn profiled_ink_color(
    raster: &tr::Raster,
    ink: Ink,
    letters: &[BezPath],
    profile: &vectorcraft_doc::source_icc::SampleProfile,
    fitted_source: Option<&tr::Raster>,
) -> Result<Color> {
    let mut solid = [0u64; 4];
    let mut all = [0u64; 4];
    let profiled = profile.needs_conversion() && fitted_source.is_none();
    const RUN: usize = 4096;
    let mut pending = if profiled { Vec::with_capacity(RUN) } else { Vec::new() };
    let mut scratch = vectorcraft_doc::source_icc::Scratch::default();
    for path in letters {
        vectorcraft_doc::cancel::check()?;
        let b = path.bounding_box();
        let mut edges = InkEdges::new(path);
        // Only edges crossing this row participate, including edges of holes.
        for y in b.y0.max(0.0) as u32..(b.y1.ceil().max(0.0) as u32).min(raster.height) {
            vectorcraft_doc::cancel::check()?;
            let cy = f64::from(y) + 0.5;
            let mut xs: Vec<f64> = edges.crossings(cy).collect();
            xs.sort_by(f64::total_cmp);
            for span in xs.as_chunks::<2>().0 {
                let from = (span[0] - 0.5).ceil().max(0.0) as u32;
                let to = ((span[1] - 0.5).ceil().max(0.0) as u32).min(raster.width);
                for x in from..to {
                    let at = (y as usize * raster.width as usize + x as usize) * 4;
                    let Some(&[r, g, b, a]) = raster.rgba.get(at..at + 4).and_then(|p| <&[u8; 4]>::try_from(p).ok()) else { continue };
                    let luma = luma([r, g, b, a]);
                    if a < 128 || !ink.holds(luma) {
                        continue;
                    }
                    // The raw threshold still decides which pixels are ink and which are solid.
                    // The fourth slot now records that solid flag, which ICC conversion preserves.
                    let [r, g, b] = fitted_source.map_or([r, g, b], |source| fitted_display_sample(source, raster, x, y));
                    let sample = [r, g, b, u8::from(ink.is_solid(luma))];
                    if profiled {
                        pending.push(sample);
                        if pending.len() == RUN {
                            flush_profiled_ink(profile, &mut scratch, &mut pending, &mut all, &mut solid);
                        }
                    } else {
                        add_ink(sample, &mut all, &mut solid);
                    }
                }
            }
        }
    }
    if !pending.is_empty() {
        flush_profiled_ink(profile, &mut scratch, &mut pending, &mut all, &mut solid);
    }
    let [r, g, b, count] = if solid[3] > 0 { solid } else { all };
    if count == 0 {
        return Ok(if ink.light { Color::rgb8(255, 255, 255) } else { Color::rgb8(0, 0, 0) });
    }
    let mean = |s: u64| u8::try_from((s + count / 2) / count).unwrap_or(u8::MAX);
    let space = ImageSampleSpace::from_working(profile.uses_working_rgb());
    Ok(space.color([mean(r), mean(g), mean(b)].map(|v| f32::from(v) / 255.0)))
}

/// The alpha-weighted box average of already converted source pixels, with exactly the same
/// source block as the tracer's fitted raster. Called only for retained, nontransparent ink.
fn fitted_display_sample(source: &tr::Raster, fitted: &tr::Raster, x: u32, y: u32) -> [u8; 3] {
    let at = |i: u32, n: u32, size: u32| (u64::from(i) * u64::from(size) / u64::from(n)) as u32;
    let (x0, x1) = (at(x, fitted.width, source.width), at(x + 1, fitted.width, source.width));
    let (y0, y1) = (at(y, fitted.height, source.height), at(y + 1, fitted.height, source.height));
    let mut total = [0u64; 4];
    for sy in y0..y1 {
        for sx in x0..x1 {
            let [r, g, b, a] = source.pixel(sx, sy);
            let a = u64::from(a);
            total[0] += u64::from(r) * a;
            total[1] += u64::from(g) * a;
            total[2] += u64::from(b) * a;
            total[3] += a;
        }
    }
    let alpha = total[3];
    if alpha == 0 { [0; 3] } else { [total[0], total[1], total[2]].map(|v| ((v + alpha / 2) / alpha) as u8) }
}

fn add_ink([r, g, b, is_solid]: [u8; 4], all: &mut [u64; 4], solid: &mut [u64; 4]) {
    let add = |s: &mut [u64; 4]| {
        s[0] += u64::from(r);
        s[1] += u64::from(g);
        s[2] += u64::from(b);
        s[3] += 1;
    };
    add(all);
    if is_solid != 0 {
        add(solid);
    }
}

fn flush_profiled_ink(
    profile: &vectorcraft_doc::source_icc::SampleProfile,
    scratch: &mut vectorcraft_doc::source_icc::Scratch,
    pending: &mut Vec<[u8; 4]>,
    all: &mut [u64; 4],
    solid: &mut [u64; 4],
) {
    profile.convert_rgba(pending, scratch);
    for ink in pending.drain(..) {
        add_ink(ink, all, solid);
    }
}

/// Edges ordered by their first scan row, with only crossing edges kept active.
/// Call `crossings` in increasing y order.
pub(super) struct InkEdges {
    pending: std::vec::IntoIter<(kurbo::Point, kurbo::Point)>,
    active: Vec<(kurbo::Point, kurbo::Point)>,
}

impl InkEdges {
    pub(super) fn new(path: &BezPath) -> Self {
        let mut edges = Vec::new();
        let (mut start, mut at) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
        let mut edge = |a: kurbo::Point, b: kurbo::Point| {
            if a.y < b.y {
                edges.push((a, b));
            } else if b.y < a.y {
                edges.push((b, a));
            }
        };
        kurbo::flatten(path.iter(), 0.1, |el| match el {
            kurbo::PathEl::MoveTo(p) => (start, at) = (p, p),
            kurbo::PathEl::LineTo(p) => {
                edge(at, p);
                at = p;
            }
            kurbo::PathEl::ClosePath => {
                edge(at, start);
                at = start;
            }
            _ => {}
        });
        edges.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        Self { pending: edges.into_iter(), active: vec![] }
    }

    pub(super) fn crossings(&mut self, cy: f64) -> impl ExactSizeIterator<Item = f64> + '_ {
        self.active.retain(|(_, b)| cy < b.y);
        while self.pending.as_slice().first().is_some_and(|(a, _)| a.y <= cy) {
            if let Some((a, b)) = self.pending.next()
                && cy < b.y
            {
                self.active.push((a, b));
            }
        }
        self.active.iter().map(move |(a, b)| a.x + (cy - a.y) / (b.y - a.y) * (b.x - a.x))
    }
}

/// Whether part `small`'s box lies just above or below part `large`'s, over it: the dot of an i or
/// a j, an accent, the dots of an umlaut. `Some(gap)` between them when it does.
fn stacked(small: Rect, large: Rect) -> Option<f64> {
    let (hs, hl) = (small.height(), large.height());
    let overlap = small.x1.min(large.x1) - small.x0.max(large.x0);
    let gap = small.y0.max(large.y0) - small.y1.min(large.y1);
    (hs <= 0.4 * hl && overlap >= 0.5 * small.width().min(large.width()) && gap >= 0.0 && gap <= 0.35 * hl).then_some(gap)
}

/// Whether part `small` sits on a line of text: a part beside it, more than twice as tall and at
/// most two of its own heights away, ends level with it (a period or a comma after a letter, not
/// the dot of an i).
fn on_baseline(small: Rect, boxes: &[Rect]) -> bool {
    let h = small.height();
    boxes.iter().any(|o| {
        let apart = (o.x0 - small.x1).max(small.x0 - o.x1);
        o.height() > 2.0 * h && (o.y1 - small.y1).abs() <= 0.5 * h && apart <= 2.0 * o.height()
    })
}

/// The tallest part beside part `small` (clear of it across, at most two of its own heights away,
/// level with it in part) when it is more than twice as tall: `small` is then a mark among
/// letters, not a letter.
pub(super) fn letter_beside(small: Rect, boxes: &[Rect]) -> Option<Rect> {
    boxes
        .iter()
        .filter(|o| {
            let apart = (o.x0 - small.x1).max(small.x0 - o.x1);
            (0.0..=2.0 * o.height()).contains(&apart) && o.y0 < small.y1 && small.y0 < o.y1 && o.height() > 2.0 * small.height()
        })
        .max_by(|a, b| a.height().total_cmp(&b.height()))
        .copied()
}

/// Whether part `upper` lies over part `lower`, a mark beside a letter of `letter_height` with a
/// part of about its size under it, the two at most 1.2 of the letter's height from top to bottom: the dots of a
/// colon, the dot and comma of a semicolon, the bars of an equals sign. `Some(gap)` between them
/// when it does.
fn paired(upper: Rect, lower: Rect, letter_height: f64) -> Option<f64> {
    let (hu, hl) = (upper.height(), lower.height());
    let overlap = upper.x1.min(lower.x1) - upper.x0.max(lower.x0);
    let gap = lower.y0 - upper.y1;
    (hu <= 3.0 * hl
        && hl <= 3.0 * hu
        && overlap >= 0.5 * upper.width().min(lower.width())
        && gap >= 0.0
        && lower.y1 - upper.y0 <= 1.2 * letter_height)
        .then_some(gap)
}

/// Whether part `right` lies just right of part `left`, a mark of about its size and level with
/// it, both above the middle of `letter` beside them: the strokes of a double quotation mark.
/// `Some(gap)` between them when it does.
fn side_by_side(left: Rect, right: Rect, letter: Rect) -> Option<f64> {
    let (hl, hr) = (left.height(), right.height());
    let gap = right.x0 - left.x1;
    let level = left.y1.min(right.y1) - left.y0.max(right.y0);
    (hl <= 1.5 * hr
        && hr <= 1.5 * hl
        && level >= 0.8 * hl.min(hr)
        && gap >= 0.0
        && gap <= 1.5 * left.width().max(right.width())
        && left.y1.max(right.y1) < letter.center().y)
        .then_some(gap)
}

/// Local lowercase-letter context for a mark raised above its reading row.
fn raised_context(mark: Rect, letter: Rect) -> bool {
    letter.height() > mark.height()
        && mark.center().y < letter.y0
        && letter.y0 - mark.y1 <= 0.5 * letter.height()
        && mark.x0 >= letter.x0 - letter.height()
        && mark.x1 <= letter.x1 + letter.height()
}

/// The part part `i` of `boxes` joins, if any: the nearest part it is [`stacked`] on, or else, for
/// a mark beside or raised over a letter, the nearest part it is [`paired`] with or [`side_by_side`] with. A part
/// [`on_baseline`] (a period, a comma, the dot of a ! or a ?) joins only a part above it, never a
/// letter of the row below.
fn join_of(i: usize, boxes: &[Rect], letters: &[Option<Rect>]) -> Option<usize> {
    let b = *boxes.get(i)?;
    let low = on_baseline(b, boxes);
    let nearest = |f: &dyn Fn(Rect) -> Option<f64>| {
        boxes.iter().enumerate().filter(|&(j, _)| j != i).filter_map(|(j, &o)| Some((j, f(o)?))).min_by(|a, c| a.1.total_cmp(&c.1)).map(|(j, _)| j)
    };
    let stack = nearest(&|o| if low && o.y1 > b.y0 { None } else { stacked(b, o) });
    let letter = letters.get(i).copied().flatten();
    // Raised quotation strokes can have only lowercase letters below them as context.
    // Use that context only for the horizontal pair, never for stacked punctuation.
    let raised = || boxes.iter().copied().find(|o| raised_context(b, *o));
    let quote_letter = letter.or_else(raised);
    stack
        .or_else(|| nearest(&|o| if low { None } else { paired(b, o, letter?.height()) }))
        .or_else(|| nearest(&|o| side_by_side(b, o, quote_letter?)))
}

/// A balanced spatial tree avoids enumerating empty cells or inserting very wide boxes into
/// many cells. Each subtree records its bounds and tallest box for conservative pruning.
pub(super) struct PartNeighbors {
    bounds: Rect,
    tallest: f64,
    children: Option<Box<[PartNeighbors; 2]>>,
    boxes: Vec<(usize, Rect)>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Neighbor {
    Exact(Option<Rect>),
    Conservative(f64),
}

fn usable_box(b: Rect) -> bool {
    [b.x0, b.y0, b.x1, b.y1, b.width(), b.height()].iter().all(|v| v.is_finite()) && b.width() > 0.0 && b.height() > 0.0
}

impl PartNeighbors {
    pub(super) fn new(boxes: &[Rect]) -> Result<Self> {
        let mut valid = Vec::new();
        for (i, &b) in boxes.iter().enumerate() {
            if i % 256 == 0 {
                vectorcraft_doc::cancel::check()?;
            }
            if usable_box(b) {
                valid.push((i, b));
            }
        }
        Self::build(&mut valid)
    }

    fn build(boxes: &mut [(usize, Rect)]) -> Result<Self> {
        if boxes.len() >= 256 {
            vectorcraft_doc::cancel::check()?;
        }
        let mut bounds = boxes.first().map_or(Rect::ZERO, |(_, b)| *b);
        let mut tallest: f64 = 0.0;
        for (i, (_, b)) in boxes.iter().enumerate() {
            if i % 256 == 0 {
                vectorcraft_doc::cancel::check()?;
            }
            bounds = bounds.union(*b);
            tallest = tallest.max(b.height());
        }
        if boxes.len() <= 8 {
            return Ok(Self { bounds, tallest, children: None, boxes: boxes.to_vec() });
        }
        let across = bounds.width() > bounds.height();
        let center = |b: Rect| if across { b.x0 * 0.5 + b.x1 * 0.5 } else { b.y0 * 0.5 + b.y1 * 0.5 };
        let mid = boxes.len() / 2;
        boxes.select_nth_unstable_by(mid, |a, b| center(a.1).total_cmp(&center(b.1)));
        let (left, right) = boxes.split_at_mut(mid);
        Ok(Self { bounds, tallest, children: Some(Box::new([Self::build(left)?, Self::build(right)?])), boxes: vec![] })
    }

    fn could_neighbor(&self, small: Rect) -> bool {
        self.tallest > 2.0 * small.height()
            && self.bounds.y0 < small.y1
            && small.y0 < self.bounds.y1
            && (self.bounds.x0 - small.x1).max(small.x0 - self.bounds.x1) <= 2.0 * self.tallest
    }

    /// Follow actual joining parts and raised-mark context, rather than padding every row.
    /// For exact matches, baseline marks reach only upward, and parts sharing a taller
    /// letter's reading row do not borrow raised-mark context from the row below.
    fn row_reach(&self, small: Rect, reading_box: Rect) -> (f64, f64) {
        let height = match self.neighbor(small) {
            Neighbor::Exact(o) => o.map_or(0.0, |o| o.height()),
            Neighbor::Conservative(height) => height,
        };
        let mut reach = (small.y0, small.y1);
        let mut pair_bottom = small.y1;
        let mut context_bottom = small.y1;
        let mut baseline = false;
        let mut pending = vec![self];
        let mut visited = 0;
        while let Some(node) = pending.pop() {
            if visited == MAX_NEIGHBOR_NODES {
                // Unvisited candidate regions conservatively bound every possible join.
                for n in pending.into_iter().chain([node]) {
                    reach.0 = reach.0.min(n.bounds.y0);
                    reach.1 = reach.1.max(n.bounds.y1);
                }
                break;
            }
            visited += 1;
            let stack = node.tallest >= 2.5 * small.height()
                && node.bounds.x0 < small.x1
                && node.bounds.x1 > small.x0
                && node.bounds.y0 <= small.y1 + 0.35 * node.tallest
                && node.bounds.y1 >= small.y0 - 0.35 * node.tallest;
            let raised = node.tallest > reading_box.height()
                && node.bounds.y0 <= reading_box.y1 + 0.5 * node.tallest
                && node.bounds.y1 > reading_box.center().y
                && node.bounds.x0 - node.tallest <= reading_box.x0
                && node.bounds.x1 + node.tallest >= reading_box.x1;
            let pair = height > 0.0
                && node.bounds.x0 < small.x1
                && node.bounds.x1 > small.x0
                && node.bounds.y1 >= small.y1
                && node.bounds.y0 <= small.y0 + 1.2 * height;
            let base = node.tallest > 2.0 * small.height()
                && node.bounds.y0 <= small.y1 + 0.5 * small.height()
                && node.bounds.y1 >= small.y1 - 0.5 * small.height()
                && (node.bounds.x0 - small.x1).max(small.x0 - node.bounds.x1) <= 2.0 * node.tallest;
            if !stack && !raised && !pair && !base {
                continue;
            }
            if let Some(children) = &node.children {
                pending.extend(children.iter());
            } else {
                for &(_, large) in &node.boxes {
                    baseline |= on_baseline(small, &[large]);
                    if height > 0.0 && paired(small, large, height).is_some() {
                        pair_bottom = pair_bottom.max(large.y1);
                    }
                    if stacked(small, large).is_some() || raised_context(reading_box, large) {
                        reach.0 = reach.0.min(large.y0);
                        context_bottom = context_bottom.max(large.y1);
                    }
                }
            }
        }
        if !baseline {
            reach.1 = reach.1.max(pair_bottom).max(context_bottom);
        }
        reach
    }

    pub(super) fn neighbor(&self, small: Rect) -> Neighbor {
        if !usable_box(small) || !self.could_neighbor(small) {
            return Neighbor::Exact(None);
        }
        let mut pending = vec![self];
        let mut best: Option<(usize, Rect)> = None;
        let mut visited = 0;
        while let Some(node) = pending.pop() {
            if visited == MAX_NEIGHBOR_NODES {
                // Every possible unexamined neighbor is in this frontier. Its tallest box
                // bounds the reach even if that box itself is not an accepted neighbor.
                let height = pending.iter().map(|n| n.tallest).chain([node.tallest, best.map_or(0.0, |(_, b)| b.height())]).fold(0.0, f64::max);
                return Neighbor::Conservative(height);
            }
            visited += 1;
            if best.is_some_and(|(_, b)| b.height() > node.tallest) {
                continue;
            }
            if let Some(children) = &node.children {
                let [a, b] = children.as_ref();
                // Visit taller subtrees first, but keep ties for the exhaustive rule's
                // last-in-input tie break.
                let (first, second) = if a.tallest > b.tallest { (a, b) } else { (b, a) };
                for child in [second, first] {
                    if child.could_neighbor(small) {
                        pending.push(child);
                    }
                }
            } else {
                for &(i, b) in &node.boxes {
                    if letter_beside(small, &[b]).is_some() && best.is_none_or(|(j, o)| b.height().total_cmp(&o.height()).then(i.cmp(&j)).is_gt()) {
                        best = Some((i, b));
                    }
                }
            }
        }
        Neighbor::Exact(best.map(|(_, b)| b))
    }
}

/// `parts`, or when there are more than `max`, the parts of the rows from the top that fit in
/// `max`: rows of parts that reach each other (with the room a part's dot or accent takes above
/// or below it) are kept or left out whole, so no letter is read in part. `true` when parts were
/// left out.
pub(super) fn kept_parts(parts: Vec<BezPath>, max: usize) -> Result<(Vec<BezPath>, bool)> {
    vectorcraft_doc::cancel::check()?;
    if parts.len() <= max {
        return Ok((parts, false));
    }
    let mut boxes = Vec::with_capacity(parts.len());
    for (i, p) in parts.iter().enumerate() {
        if i % 256 == 0 {
            vectorcraft_doc::cancel::check()?;
        }
        boxes.push(p.bounding_box());
    }
    // A lowercase letter sharing a row with capitals is not a raised mark of the
    // row below, even when the nearest capital in its own row is far away.
    let mut reading_boxes = boxes.clone();
    for (span, row) in reading_rows(boxes.iter().copied().enumerate().map(|(i, b)| (b, i)).collect()) {
        vectorcraft_doc::cancel::check()?;
        for (b, i) in row {
            reading_boxes[i] = Rect::new(b.x0, span.y0, b.x1, span.y1);
        }
    }
    let neighbors = PartNeighbors::new(&boxes)?;
    let mut boxed = Vec::with_capacity(parts.len());
    for (i, (p, b)) in parts.into_iter().zip(boxes).enumerate() {
        if i % 64 == 0 {
            vectorcraft_doc::cancel::progress(i as u64, boxed.capacity() as u64, "Limiting image parts");
            vectorcraft_doc::cancel::check()?;
        }
        let reach = if usable_box(b) {
            neighbors.row_reach(b, reading_boxes[i])
        } else {
            // Invalid geometry cannot supply context or safely define a row boundary.
            (f64::NEG_INFINITY, f64::INFINITY)
        };
        boxed.push((reach, p));
    }
    boxed.sort_by(|a, b| a.0.0.total_cmp(&b.0.0));
    // How many parts the whole rows so far hold, and the bottom of the row being read.
    let (mut keep, mut bottom) = (0, f64::NEG_INFINITY);
    for (i, &((top, end), _)) in boxed.iter().enumerate() {
        if i % 256 == 0 {
            vectorcraft_doc::cancel::check()?;
        }
        if top > bottom {
            // A new row starts: the rows before it are whole.
            if i > max {
                break;
            }
            keep = i;
        }
        bottom = bottom.max(end);
    }
    boxed.truncate(keep);
    Ok((boxed.into_iter().map(|(_, p)| p).collect(), true))
}

/// `letters` without the specks: letters whose box is less than 0.3 of the median height both
/// ways, unless a larger letter, or two other small ones (a row of small print), lie within two
/// median heights of them. The median is taken over the letters at least 0.3 as tall as the
/// tallest, so many specks do not pull it down.
pub(super) fn without_specks(letters: Vec<BezPath>) -> Vec<BezPath> {
    let boxes: Vec<Rect> = letters.iter().map(Shape::bounding_box).collect();
    let tallest = boxes.iter().map(Rect::height).fold(0.0, f64::max);
    let mut heights: Vec<f64> = boxes.iter().map(Rect::height).filter(|h| *h >= 0.3 * tallest).collect();
    heights.sort_by(f64::total_cmp);
    let Some(&median) = heights.get(heights.len() / 2) else { return letters };
    let small = |b: &Rect| b.width().max(b.height()) < 0.3 * median;
    let near = |a: &Rect, b: &Rect| (b.x0 - a.x1).max(a.x0 - b.x1) <= 2.0 * median && (b.y0 - a.y1).max(a.y0 - b.y1) <= 2.0 * median;
    letters
        .into_iter()
        .zip(&boxes)
        .enumerate()
        .filter(|(i, (_, b))| {
            if !small(b) {
                return true;
            }
            let others = boxes.iter().enumerate().filter(|(j, o)| j != i && near(b, o));
            let (mut large, mut tiny) = (false, 0);
            for (_, o) in others {
                if small(o) {
                    tiny += 1;
                } else {
                    large = true;
                }
            }
            large || tiny >= 2
        })
        .map(|(_, (l, _))| l)
        .collect()
}

/// The root of part `i`'s set in `set` (each entry the part it is joined to, a root itself),
/// shortening the path on the way.
fn root_of(set: &mut [usize], mut i: usize) -> usize {
    while let Some(&p) = set.get(i) {
        if p == i {
            break;
        }
        let up = set.get(p).copied().unwrap_or(p);
        if let Some(s) = set.get_mut(i) {
            *s = up;
        }
        i = p;
    }
    i
}

/// `parts` (ink parts, each an outer contour with its holes) grouped into letters ([`join_of`]).
pub(super) fn grouped(parts: Vec<BezPath>) -> Vec<BezPath> {
    let boxes: Vec<Rect> = parts.iter().map(Shape::bounding_box).collect();
    let letters: Vec<Option<Rect>> = boxes.iter().map(|&b| letter_beside(b, &boxes)).collect();
    // The part each part joins, if any.
    let joins: Vec<Option<usize>> = (0..boxes.len()).map(|i| join_of(i, &boxes, &letters)).collect();
    // A part and the part it joins are one letter, whichever way the joins run (two parts may
    // each join the other): sets of parts, each known by its root.
    let mut set: Vec<usize> = (0..parts.len()).collect();
    for (i, j) in joins.iter().enumerate() {
        let Some(j) = *j else { continue };
        let (a, b) = (root_of(&mut set, i), root_of(&mut set, j));
        if a != b
            && let Some(s) = set.get_mut(a)
        {
            *s = b;
        }
    }
    let mut letters: Vec<(usize, BezPath)> = vec![];
    for (i, p) in parts.into_iter().enumerate() {
        let r = root_of(&mut set, i);
        match letters.iter_mut().find(|(k, _)| *k == r) {
            Some((_, l)) => l.extend(p.iter()),
            None => letters.push((r, p)),
        }
    }
    letters.into_iter().map(|(_, l)| l).collect()
}

fn reading_rows<T>(mut boxed: Vec<(Rect, T)>) -> Vec<(Rect, Vec<(Rect, T)>)> {
    boxed.sort_by(|a, b| a.0.center().y.total_cmp(&b.0.center().y));
    let mut found: Vec<(Rect, Vec<(Rect, T)>)> = vec![];
    for (b, l) in boxed {
        match found.last_mut() {
            Some((span, row)) if b.y1.min(span.y1) - b.y0.max(span.y0) >= 0.5 * b.height().min(span.height()) => {
                *span = span.union(b);
                row.push((b, l));
            }
            _ => found.push((b, vec![(b, l)])),
        }
    }
    found
}

/// `letters` in reading order: rows from the top (a letter that shares at least half the height of
/// the lower of it and the row so far is on it, so a mark hanging from the top of a row, such as an
/// apostrophe, is on the row), each row from the left. A row of marks raised over the next row
/// ([`raised_over`]), such as an apostrophe over lowercase letters, is on that row.
pub(super) fn reading_order(letters: Vec<BezPath>) -> Vec<BezPath> {
    let found = reading_rows(letters.into_iter().map(|l| (l.bounding_box(), l)).collect());
    let mut rows: Vec<(Rect, Vec<(Rect, BezPath)>)> = vec![];
    let mut found = found.into_iter().peekable();
    while let Some((span, row)) = found.next() {
        if let Some((next, next_row)) = found.peek_mut()
            && raised_over(span, &row, *next, next_row.len())
        {
            *next = next.union(span);
            next_row.extend(row);
            continue;
        }
        rows.push((span, row));
    }
    rows.into_iter()
        .flat_map(|(_, mut row)| {
            row.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
            row.into_iter().map(|(_, l)| l)
        })
        .collect()
}

/// Is `row` (spanning `span`) a row of marks raised over the row below it (spanning `next`, with
/// `next_len` letters): at most half as many letters as that row, each shorter than it, centered
/// above its top and within its width (widened by its height on each side), with a gap above it of
/// at most half its height?
fn raised_over(span: Rect, row: &[(Rect, BezPath)], next: Rect, next_len: usize) -> bool {
    let h = next.height();
    row.len() * 2 <= next_len
        && next.y0 - span.y1 <= 0.5 * h
        && row.iter().all(|(b, _)| b.height() < h && b.center().y < next.y0 && b.x0 >= next.x0 - h && b.x1 <= next.x1 + h)
}
