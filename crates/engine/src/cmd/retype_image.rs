//! Retype on a placed image (`type.retype` with an image selected). The image is traced in black
//! and white by Image Trace's own steps ([`vectorcraft_trace`]: a threshold, regions with small
//! specks merged away, and outlines fitted as curves). The ink is the dark pixels, or the light ones
//! on a dark background ([`light_ink`]); an area of an image is read by the tones in it
//! ([`ink_apart`]). Letters in the pixels left over are read too ([`inks`]).
//! The ink's parts are grouped into letters, and
//! each letter becomes a shape for Retype's matcher, with a tolerance, as an outlined glyph does. A
//! letter matches only a glyph of a font the app has; no model is used and nothing is learned.
//! Setting an image's text as new type above it, the trace settings, the choice of ink, the grouping
//! rules and the default tolerance are VectorCraft's own.

use std::sync::Arc;

use kurbo::{Affine, BezPath, Rect, Shape};
use serde_json::Value;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, ImageObject, Node, NodeId};
use vectorcraft_trace as tr;

use super::super::colormgmt::ImageSampleSpace;
use super::super::{EngineError, Result, bad};
use super::{Piece, inks};

/// The tolerance letters traced from an image are matched with when `tolerance` is left out: a
/// traced outline is rarely exactly a glyph's.
pub(super) const DEFAULT_TOLERANCE: f64 = 0.03;

/// Pixels darker than this are dark when `threshold` is left out (Image Trace's default).
pub(super) const DEFAULT_THRESHOLD: u8 = 128;

/// Specks of ink smaller than this many pixels are merged into the paper: noise, not letters.
const NOISE: u32 = 2;

/// At most this many anchors are traced from one image; a busier image is an error.
pub(super) const MAX_ANCHORS: usize = 500_000;

/// At most this many ink parts of one image are grouped into letters (grouping compares each with
/// each); the rows past them are left out ([`kept_parts`]).
pub(super) const MAX_PARTS: usize = 4096;

/// The margins traced around an area of an image, each four times as wide as the one before, at most.
const MAX_MARGINS: usize = 3;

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

/// Does image `img` (object `n` of `d`) reach into `area` (document space)?
pub(super) fn lies_in(d: &Document, n: &Node, img: &ImageObject, area: Rect) -> bool {
    let img = d.shown_image(n, img);
    img.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(img.width), f64::from(img.height))).overlaps(area)
}

/// Pixel `p`'s gray, as Black and White compares it with the threshold.
fn luma([r, g, b, _]: [u8; 4]) -> u32 {
    (u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 + 500) / 1000
}

/// Which opaque pixels of an image are its lettering's ink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ink {
    pub(super) threshold: u8,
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

    /// The opaque pixels that are not this ink.
    pub(super) fn other(self) -> Self {
        Self { light: !self.light, ..self }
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

/// Turns `raster` into its gray negative, with its alpha. The gray of each pixel ([`luma`]) is the
/// exact complement, so the pixels a threshold splits stay split the same way at
/// [`negative_threshold`].
fn negate(raster: &mut tr::Raster) {
    for p in raster.rgba.as_chunks_mut::<4>().0 {
        let gray = u8::MAX - u8::try_from(luma(*p)).unwrap_or(u8::MAX);
        *p = [gray, gray, gray, p[3]];
    }
}

/// The threshold that splits the pixels of a negative as `threshold` splits those of the image: a
/// tone below `threshold` is at or above it.
fn negative_threshold(threshold: u8) -> u8 {
    (u8::MAX - threshold).saturating_add(1)
}

/// The parts of `raster` darker than `threshold`, traced in black and white.
fn dark_parts(raster: &tr::Raster, threshold: u8) -> Result<Vec<tr::TracedPath>> {
    dark_parts_within(raster, threshold, MAX_ANCHORS)?.ok_or_else(|| EngineError::Other(tr::TraceError::TooComplex { max: MAX_ANCHORS }.to_string()))
}

/// The parts of `raster` in the ink that `ink` is not, `None` when they have more than `anchors`
/// anchors.
pub(super) fn other_parts(raster: &tr::Raster, ink: Ink, anchors: usize) -> Result<Option<Vec<tr::TracedPath>>> {
    if ink.light {
        return dark_parts_within(raster, ink.threshold, anchors);
    }
    let mut negative = raster.clone();
    negate(&mut negative);
    dark_parts_within(&negative, negative_threshold(ink.threshold), anchors)
}

/// [`dark_parts`], `None` when they have more than `anchors` anchors.
fn dark_parts_within(raster: &tr::Raster, threshold: u8, anchors: usize) -> Result<Option<Vec<tr::TracedPath>>> {
    let params = tr::TraceParams {
        mode: tr::Mode::BlackAndWhite,
        threshold,
        paths: 90.0,
        corners: 75.0,
        noise: NOISE,
        ignore_white: true,
        ..tr::TraceParams::default()
    };
    let traced = tr::trace_watched(raster, &params, anchors, &|done, total| {
        vectorcraft_doc::cancel::progress(done, total, "Tracing image");
        !vectorcraft_doc::cancel::is_cancelled()
    });
    let res = match traced {
        Ok(res) => res,
        Err(tr::TraceError::TooComplex { .. }) => return Ok(None),
        Err(tr::TraceError::Cancelled) => return Err(EngineError::Cancelled),
        Err(other) => return Err(EngineError::Other(other.to_string())),
    };
    vectorcraft_doc::cancel::check()?;
    Ok(Some(res.paths.into_iter().filter(|tp| tp.stroke.is_none()).collect()))
}

/// The ink parts of `raster` at `threshold`, and which pixels they were traced from. Light ink is
/// traced as the dark ink of the negative, at the threshold that splits the pixels the same way.
/// Light ink on a dark backdrop that is mostly panels is left, and the dark ink is traced, as it is
/// when the image does not paint its light pixels (`paints_light`) and when they are only specks
/// that the tracer drops, as around a dark stroke cropped to its edges. A clear backdrop has no dark ink
/// that could be text on a panel.
pub(super) fn ink_parts(raster: &tr::Raster, threshold: u8, paints_light: bool) -> Result<(Vec<tr::TracedPath>, Ink)> {
    if paints_light && let Some(backdrop) = light_ink(raster, threshold)? {
        let mut negative = raster.clone();
        negate(&mut negative);
        let traced = dark_parts(&negative, negative_threshold(threshold))?;
        drop(negative);
        if !traced.is_empty() && (backdrop == Backdrop::Clear || !mostly_panels(&traced)) {
            return Ok((traced, Ink::light(threshold)));
        }
    }
    Ok((dark_parts(raster, threshold)?, Ink::dark(threshold)))
}

/// The letters of image `img` (object `n` of `d`) in reading order, as shapes in document space:
/// rows from the top, each from the left. At most `room` letters; `truncated` is set when more
/// were left out. Each letter takes the next id from `next`, and the first one ends any line
/// before it. Also the letters in the image's other ink ([`inks::letters`]), which have no ids yet.
/// Those take the room left after the first ink and `earlier_others` from previous images.
pub(super) fn letters(
    d: &Document,
    n: &Node,
    img: &ImageObject,
    threshold: u8,
    (room, earlier_others): (usize, usize),
    next: &mut u64,
    truncated: &mut bool,
) -> Result<(Vec<Piece>, Vec<Piece>)> {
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
    let parts = outlines(traced);
    // Light pixels the image does not paint show no lettering.
    let mut others = if ink.light || paints_light { inks::letters(&raster, ink, &parts, |_| inks::InCrop::WHOLE)? } else { inks::Groups::default() };
    let mut letters = letters_of(parts, |_| true, truncated)?;
    // Pixel space of the decoded raster → the image's pixel space → the document.
    let sx = f64::from(img.width.max(1)) / f64::from(raster.width.max(1));
    let sy = f64::from(img.height.max(1)) / f64::from(raster.height.max(1));
    let xf = img.xf * Affine::scale_non_uniform(sx, sy);
    if letters.len() > room {
        *truncated = true;
        letters.truncate(room);
    }
    others.truncate(room.saturating_sub(letters.len()).saturating_sub(earlier_others));
    *truncated |= others.limited;
    let others = others.groups;
    // Dark ink of a colorized image has the colorize color itself.
    let sampled = |ink: Ink| colorize.is_none() || ink.light;
    let profile = vectorcraft_doc::source_icc::SampleProfile::resolve(profile.as_deref(), !layout.is_gray());
    let mut source = None;
    if oversized && profile.needs_conversion() && ((sampled(ink) && !letters.is_empty()) || (sampled(ink.other()) && !others.is_empty())) {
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
    let mut buffers = InkSampleBuffers::default();
    let mut samples = |ink: Ink, letters: &[BezPath]| -> Result<InkSum> {
        if sampled(ink) { ink_samples(&raster, ink, letters, &profile, source.as_ref(), &mut buffers) } else { Ok(InkSum::default()) }
    };
    let space = ImageSampleSpace::from_working(profile.uses_working_rgb());
    let paint = |ink: Ink| InkPaint { ink, colorize: colorize.cloned(), space };
    // Keep the pooled paint for matching, and retain each letter's sampled color for the editable line.
    let primary = Arc::new(paint(ink));
    let (appearance, primary_samples) = if colorize.is_none() {
        let samples = letters
            .iter()
            .map(|letter| Ok(Sampled { sum: samples(ink, std::slice::from_ref(letter))?, paint: primary.clone() }))
            .collect::<Result<Vec<_>>>()?;
        (Sampled::appearance(&samples).unwrap_or_default(), Some(samples.into_iter()))
    } else {
        (primary.appearance(&samples(ink, &letters)?), None)
    };
    let mut primary_samples = primary_samples.into_iter().flatten();
    let parent = d.parent_of(n.id);
    let mut other = vec![];
    // The letters of a group share its color. Each keeps its own samples, since the shapes after the image
    // can leave some of them out.
    let other_paint = Arc::new(paint(ink.other()));
    for (k, group) in others.into_iter().enumerate() {
        let of_letter = |letter: &BezPath| -> Result<Sampled> {
            Ok(Sampled { sum: samples(ink.other(), std::slice::from_ref(letter))?, paint: other_paint.clone() })
        };
        let sampled = group.iter().map(of_letter).collect::<Result<Vec<_>>>()?;
        let appearance = Sampled::appearance(&sampled).unwrap_or_default();
        let pieces = inks::pieces_of(n, parent, k, group.into_iter().map(|path| xf * path), &appearance);
        other.extend(pieces.into_iter().zip(sampled).map(|(pc, sampled)| Piece { sampled: Some(sampled), ..pc }));
    }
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
            other: None,
            sampled: primary_samples.next(),
        });
        *next = next.saturating_add(1);
    }
    Ok((out, other))
}

/// The outlines of the ink parts `traced`, in the pixels they were traced from.
pub(super) fn outlines(traced: Vec<tr::TracedPath>) -> Vec<BezPath> {
    traced.into_iter().map(|tp| tp.path.to_bezpath()).collect()
}

/// The letters the ink `parts` make, in the pixels they were traced from: rows from the top,
/// each from the left. Only the parts whose box `keep` takes count, and `truncated` is set when
/// those past [`MAX_PARTS`] were left out.
pub(super) fn letters_of(parts: Vec<BezPath>, keep: impl Fn(Rect) -> bool, truncated: &mut bool) -> Result<Vec<BezPath>> {
    let mut left_out = LeftOut::default();
    let letters = letters_near(parts, keep, None, &mut left_out)?;
    *truncated |= left_out.any;
    Ok(letters)
}

/// [`letters_of`], the rows that reach into `near` kept before the others ([`kept_parts_near`]).
fn letters_near(parts: Vec<BezPath>, keep: impl Fn(Rect) -> bool, near: Option<Rect>, left_out: &mut LeftOut) -> Result<Vec<BezPath>> {
    let mut parts: Vec<_> = parts.into_iter().filter(|p| keep(p.bounding_box())).collect();
    if let Some(frame) = around_rows(&parts)? {
        parts.remove(frame);
    }
    let (parts, cut) = kept_parts_near(parts, MAX_PARTS, near)?;
    left_out.any |= cut.any;
    left_out.near |= cut.near;
    Ok(reading_order(without_specks(grouped(parts))))
}

/// The largest ink part is a frame when its single rectangular opening contains two separated
/// rows of smaller parts, each with side-by-side parts. A counter with isolated marks stays in the matcher.
fn around_rows(parts: &[BezPath]) -> Result<Option<usize>> {
    let mut frame = None;
    let mut area = 0.0;
    for (index, part) in parts.iter().enumerate() {
        if index % 256 == 0 {
            vectorcraft_doc::cancel::check()?;
        }
        let bounds = part.bounding_box();
        if bounds.area() > area {
            frame = Some((index, bounds));
            area = bounds.area();
        }
    }
    let Some((frame, outer)) = frame else { return Ok(None) };
    let mut contours = parts[frame].subpaths();
    let (Some(a), Some(b)) = (contours.next(), contours.next()) else { return Ok(None) };
    if contours.next().is_some() {
        return Ok(None);
    }
    let (outer_area, hole) = if a.area().abs() >= b.area().abs() { (a.area().abs(), b) } else { (b.area().abs(), a) };
    let opening = hole.bounding_box();
    if !usable_box(opening) || outer_area < 0.9 * outer.area() || hole.area().abs() < 0.9 * opening.area() {
        return Ok(None);
    }
    let inside = |b: Rect| b.x0 > opening.x0 && b.y0 > opening.y0 && b.x1 < opening.x1 && b.y1 < opening.y1;
    let min_height = (opening.height() * 0.06).clamp(1.0, 6.0);
    let mut inside_parts = Vec::new();
    // Check at most a trace's worth of outline elements. Without enough evidence the frame remains available for matching.
    let mut left = MAX_ANCHORS;
    let work = hole.len().saturating_mul(4);
    for (index, part) in parts.iter().enumerate().filter(|(index, _)| *index != frame) {
        if index % 256 == 0 {
            vectorcraft_doc::cancel::check()?;
        }
        let b = part.bounding_box();
        if b.height() < min_height || b.height() * 2.0 >= opening.height() || !inside(b) {
            continue;
        }
        let Some(remaining) = left.checked_sub(work) else { break };
        left = remaining;
        let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)];
        if corners.into_iter().all(|(x, y)| hole.winding(kurbo::Point::new(x, y)) != 0) {
            inside_parts.push((b, ()));
            // As many as are read of an image are evidence enough: their rows tell.
            if inside_parts.len() == MAX_PARTS {
                break;
            }
        }
    }
    let mut top_row_bottom = f64::INFINITY;
    for (bounds, row) in reading_rows(inside_parts) {
        let left_edge = row.iter().map(|(b, ())| b.x1).fold(f64::INFINITY, f64::min);
        let right_edge = row.iter().map(|(b, ())| b.x0).fold(f64::NEG_INFINITY, f64::max);
        if left_edge < right_edge {
            if top_row_bottom < bounds.y0 {
                return Ok(Some(frame));
            }
            top_row_bottom = top_row_bottom.min(bounds.y1);
        }
    }
    Ok(None)
}

/// What [`letters_in_area`] reads.
#[derive(Default)]
pub(super) struct AreaLetters {
    /// The letters in the first ink whose middle lies in the area.
    pub(super) first: Vec<Piece>,
    /// The parts in the first ink that lie across the edge of the area ([`super::lies_across`]).
    pub(super) across: Vec<Piece>,
    /// The letters in the other ink, those that tell about them included ([`inks::in_area`]).
    pub(super) other: Vec<Piece>,
}

/// The letters `paths` of image `n`, held by `parent`, to compare with fonts, their ids from `next` on.
fn compared(n: &Node, parent: Option<NodeId>, paths: Vec<BezPath>, next: &mut u64) -> Vec<Piece> {
    let mut out = Vec::with_capacity(paths.len());
    for (k, path) in paths.into_iter().enumerate() {
        out.push(Piece {
            id: NodeId(*next),
            parent,
            after_barrier: k == 0,
            path,
            nonzero: false,
            filled: true,
            appearance: Appearance::default(),
            opacity: n.opacity,
            blend: n.blend,
            keeps_outline: false,
            image: Some(n.id),
            other: None,
            sampled: None,
        });
        *next = next.saturating_add(1);
    }
    out
}

/// What [`letters_around`] gives.
type Traced = (Vec<BezPath>, inks::Groups, bool);

/// The first round of [`letters_in_area`]: the letters in and around `seen`, traced from the pixels in `around`.
/// When those are more than are analyzed, fail to trace or hold more parts than are read, `seen` is traced alone,
/// and the letters of the first ink that it cuts off come from the trace of `around` ([`completed`]).
fn first_margin(source: &tr::Raster, seen: Rect, around: Rect, paints_light: bool, left_out: &mut LeftOut) -> Result<Traced> {
    let mut margin = None;
    if around.area() <= tr::MAX_PIXELS as f64 {
        let found = letters_around(source, seen, around, tr::MAX_PIXELS, paints_light, left_out);
        let settled = match &found {
            Err(e) => matches!(e, EngineError::Cancelled),
            Ok(_) => !left_out.any,
        };
        if around == seen || settled {
            return found;
        }
        margin = found.ok();
    }
    *left_out = LeftOut::default();
    let mut alone = letters_around(source, seen, seen, tr::MAX_PIXELS, paints_light, left_out)?;
    if around != seen {
        let image = Rect::new(0.0, 0.0, f64::from(source.width), f64::from(source.height));
        left_out.near |= !completed(&mut alone, margin, seen, image)?;
    }
    Ok(alone)
}

/// Puts the letters of the first ink that reach into `seen`, as the trace `margin` of a wider part of the image has
/// them, in the place of what `alone`, the trace of `seen` alone, has of them. A trace that takes the other tone
/// as the first ink gives none. First ink that goes on past `margin` goes on past `alone` too, which asks for a wider
/// round. `false` when `alone` keeps a shape that touches a side of `seen` inside the `image`, where it may be cut off,
/// and when a letter in the other ink may lie across such a side. `margin` tells that ([`inks::Groups::take_across`]), or
/// `alone` without it. `alone` has no such letter: cut off there, it is no part inside the first ink but a notch in it.
fn completed(alone: &mut Traced, margin: Option<Traced>, seen: Rect, image: Rect) -> Result<bool> {
    let (letters, others, goes_on) = alone;
    others.alone = true;
    let whole: Vec<BezPath> = match margin {
        Some((read, other, past)) if other.light == others.light => {
            *goes_on |= past;
            others.take_across(&other);
            read.into_iter().filter(|path| path.bounding_box().overlaps(seen)).collect()
        }
        _ => vec![],
    };
    let mut points: Vec<(usize, kurbo::Point)> = letters.iter().enumerate().filter_map(|(i, path)| Some((i, inks::ink_point(path)?))).collect();
    // The crossings are asked for from the top.
    points.sort_by(|(_, a), (_, b)| a.y.total_cmp(&b.y));
    let mut held = vec![false; letters.len()];
    for path in &whole {
        vectorcraft_doc::cancel::check()?;
        let bounds = path.bounding_box();
        let mut edges = InkEdges::new(path);
        for (i, at) in points.iter().filter(|(_, at)| bounds.contains(*at)) {
            if edges.crossings(at.y).filter(|x| *x < at.x).count() % 2 == 1 {
                held[*i] = true;
            }
        }
    }
    let mut held = held.into_iter();
    letters.retain(|_| held.next() != Some(true));
    let cut_off = |path: &BezPath| {
        let b = path.bounding_box();
        (seen.x0 > image.x0 && b.x0 < seen.x0 + 1.0)
            || (seen.y0 > image.y0 && b.y0 < seen.y0 + 1.0)
            || (seen.x1 < image.x1 && b.x1 > seen.x1 - 1.0)
            || (seen.y1 < image.y1 && b.y1 > seen.y1 - 1.0)
    };
    let complete = !others.across && !letters.iter().any(cut_off);
    letters.extend(whole);
    *letters = reading_order(std::mem::take(letters));
    Ok(complete)
}

/// The letters of image `img` (object `n` of `d`) whose middle lies in `area` (document space), as
/// [`letters`] gives them, to compare with fonts and not to set as type: their paint is the
/// default one. Only the pixels under the area and a margin around it are traced, at the image's own
/// resolution and at the threshold that best parts those under it in two tones ([`ink_apart`]), so
/// faint lettering and light lettering on a dark ground are read too. The margin holds the whole
/// of a letter that reaches out of the area: it is as wide as the area's shorter side, and wider ones
/// are tried, up to [`MAX_MARGINS`], while either ink goes on past it, unless they hold more than is
/// traced. Once the first ink stops, wider rounds update only the other ink's groups and stop if
/// the crop swaps the tones assigned to the two inks or switches between silhouettes and two tones.
/// When the first margin holds too much, the area is traced alone and completed from the margin
/// ([`first_margin`]). `truncated` is set when a limit leaves out a shape that reaches into the area.
/// Ink that still goes on past it, or that lies all around the area, is no letter.
pub(super) fn letters_in_area(
    d: &Document,
    n: &Node,
    img: &ImageObject,
    area: Rect,
    room: usize,
    next: &mut u64,
    truncated: &mut bool,
) -> Result<AreaLetters> {
    vectorcraft_doc::cancel::check()?;
    // An image elsewhere is not read at all.
    if !lies_in(d, n, img, area) {
        return Ok(AreaLetters::default());
    }
    let img = d.shown_image(n, img);
    let blob = d.image_blob(&img).ok_or_else(|| EngineError::Other(format!("image data `{}` is missing", img.key)))?;
    let colorized = n.extras().colorize.as_deref().is_some_and(|paint| paint.color().is_some() && blob.takes_colorize());
    let paints_light = !colorized || (n.colorize_opaque() && !n.colorize_clear_on_screen());
    let (source, ..) = tr::Raster::decode_source_with_profile(&blob.bytes).map_err(|e| EngineError::Other(e.to_string()))?;
    let sx = f64::from(img.width.max(1)) / f64::from(source.width.max(1));
    let sy = f64::from(img.height.max(1)) / f64::from(source.height.max(1));
    let xf = img.xf * Affine::scale_non_uniform(sx, sy);
    if xf.determinant().abs() < 1e-12 {
        return Ok(AreaLetters::default());
    }
    // The pixels under the area, with one more on each side.
    let under = xf.inverse().transform_rect_bbox(area).inflate(1.0, 1.0);
    let image = Rect::new(0.0, 0.0, f64::from(source.width), f64::from(source.height));
    let seen = under.expand().intersect(image);
    if seen.width() < 1.0 || seen.height() < 1.0 {
        return Ok(AreaLetters::default());
    }
    let mut margin = seen.width().min(seen.height());
    let (mut letters, mut others, mut limited) = (vec![], inks::Groups::default(), false);
    let mut first_continues = true;
    // The other ink's tone in the crop that supplies the first ink's letters, if it separates two tones.
    let mut paired_light = None;
    for round in 0..MAX_MARGINS {
        let around = seen.inflate(margin, margin).intersect(image);
        let fits = around.area() <= tr::MAX_PIXELS as f64;
        if round > 0 && !fits {
            limited |= first_continues;
            break;
        }
        let mut left_out = LeftOut::default();
        let found = if round == 0 {
            first_margin(&source, seen, around, paints_light, &mut left_out)
        } else {
            letters_around(&source, seen, around, tr::MAX_PIXELS, paints_light, &mut left_out)
        };
        let (read, other, cut) = match found {
            Err(e) if round == 0 || matches!(e, EngineError::Cancelled) => return Err(e),
            // More is around the area than is traced: the letters of the margin before stay.
            Err(_) => {
                limited |= first_continues;
                break;
            }
            // A limit keeps the two tones from being told apart. Keep the earlier letters and report the limit.
            Ok((_, other, _)) if paired_light.is_some() && other.light.is_none() && other.limited => {
                others.limited = true;
                break;
            }
            Ok(_) if round > 0 && first_continues && left_out.near => {
                limited = true;
                break;
            }
            Ok(found) => found,
        };
        let changes_ink_count = other.light.is_some() != paired_light.is_some();
        if first_continues {
            (letters, limited) = (read, left_out.near);
            paired_light = other.light;
            first_continues = cut;
        } else if changes_ink_count || other.swaps_tone(paired_light) {
            break;
        }
        let other_continues = other.goes_on;
        // A crop of silhouettes has no letters in the other ink, only whether a limit left the two tones open.
        others.keep_round(other, round == 0 || changes_ink_count || paired_light.is_none());
        if !(fits && (first_continues || other_continues)) {
            break;
        }
        margin *= 4.0;
    }
    drop(source);
    *truncated |= limited || others.truncated();
    letters.iter_mut().for_each(|p| p.apply_affine(xf));
    let (mut letters, mut across): (Vec<_>, Vec<_>) = letters.into_iter().partition(|p| area.contains(p.bounding_box().center()));
    across.retain(|p| super::lies_across(p.bounding_box(), area));
    if letters.len() > room {
        *truncated = true;
        letters.truncate(room);
    }
    let parent = d.parent_of(n.id);
    let first = compared(n, parent, letters, next);
    let across = compared(n, parent, across, next);
    let mut other = vec![];
    for (k, group) in others.groups.into_iter().enumerate() {
        let group = inks::in_area(group.into_iter().map(|path| xf * path).collect(), area);
        other.extend(inks::pieces_of(n, parent, k, group.into_iter(), &Appearance::default()));
    }
    Ok(AreaLetters { first, across, other })
}

/// The letters in and around `seen`, a part of `source` in whole pixels, traced from the pixels in
/// `around`, which holds it, as [`letters_in_area`] has them: in the pixels of `source`, those in the
/// other ink ([`inks::letters`]; none when that is the light one and the image does not paint its light
/// pixels, `paints_light`), and whether first ink in `seen` goes on past `around`. At most `max` pixels are
/// analyzed and traced ([`part_of`]), and `left_out` tells which parts of the first ink are not read.
pub(super) fn letters_around(source: &tr::Raster, seen: Rect, around: Rect, max: u64, paints_light: bool, left_out: &mut LeftOut) -> Result<Traced> {
    let image = Rect::new(0.0, 0.0, f64::from(source.width), f64::from(source.height));
    let mut raster = part_of(source, around, max)?;
    let (width, height) = (around.width(), around.height());
    let shrunk = Affine::scale_non_uniform(width / f64::from(raster.width.max(1)), height / f64::from(raster.height.max(1)));
    let seen_in = seen - around.origin().to_vec2();
    let seen_pixels = shrunk.inverse().transform_rect_bbox(seen_in).round();
    let mut plates_limited = false;
    let Some(AreaInk { ink, silhouettes, plates }) = ink_apart(&mut raster, seen_pixels, &mut plates_limited)? else {
        return Ok((vec![], inks::Groups::default(), false));
    };
    // `seen` without its outermost pixels, which lie outside the scanned area.
    let reached = seen_in.inflate(-1.0, -1.0);
    let lies = |part: Rect| {
        let part = shrunk.transform_rect_bbox(part);
        // Cut off at a side of the crop inside the image.
        let cut = (part.x0 < 1.0 && around.x0 > 0.0 && around.x0 < seen.x0)
            || (part.y0 < 1.0 && around.y0 > 0.0 && around.y0 < seen.y0)
            || (part.x1 > width - 1.0 && around.x1 < image.x1 && around.x1 > seen.x1)
            || (part.y1 > height - 1.0 && around.y1 < image.y1 && around.y1 > seen.y1);
        // Traced alone, what lies around `seen` ends at its sides.
        let past = if around == seen && seen != image { 1.0 } else { 0.0 };
        let all_around = part.x0 < seen_in.x0 + past && part.y0 < seen_in.y0 + past && part.x1 > seen_in.x1 - past && part.y1 > seen_in.y1 - past;
        let across = part.overlaps(reached)
            && ((seen.x0 > image.x0 && part.x0 < reached.x0)
                || (seen.y0 > image.y0 && part.y0 < reached.y0)
                || (seen.x1 < image.x1 && part.x1 > reached.x1)
                || (seen.y1 < image.y1 && part.y1 > reached.y1));
        inks::InCrop { whole: !cut && !all_around, goes_on: cut && !all_around && part.overlaps(seen_in), across, all_around }
    };
    // The ink is the dark one of the raster as it is now.
    let dark = Ink::dark(ink.threshold);
    let (parts, light) = match plates {
        Some(PlateOutlines { dark, light }) => (dark, Some(light)),
        None => (outlines(dark_parts(&raster, dark.threshold)?), None),
    };
    let mut others = if !silhouettes && (ink.light || paints_light) {
        let mut read = match light {
            Some(light) => inks::letters_from_outlines(&raster, dark, &parts, light, lies)?,
            None => inks::letters(&raster, dark, &parts, lies)?,
        };
        // A part all around `seen` is not read, so it does not show by itself that the crop cuts a letter on it.
        read.across |= (around == seen || read.cut_letter) && parts.iter().any(|p| lies(p.bounding_box()).all_around);
        read
    } else {
        inks::Groups::default()
    };
    others.light = (!silhouettes).then_some(!ink.light);
    others.limited |= plates_limited;
    let goes_on = parts.iter().any(|p| lies(p.bounding_box()).goes_on);
    let mut letters = letters_near(parts, |part| lies(part).whole, Some(seen_pixels), left_out)?;
    let placed = Affine::translate(around.origin().to_vec2()) * shrunk;
    letters.iter_mut().chain(others.groups.iter_mut().flatten()).for_each(|p| p.apply_affine(placed));
    Ok((letters, others, goes_on))
}

/// The pixels of `source` in `around`, a box in it in whole pixels, scaled down to at most `max`:
/// each pixel is then the mean of the ones it covers, weighted by their opacity.
pub(super) fn part_of(source: &tr::Raster, around: Rect, max: u64) -> Result<tr::Raster> {
    let (x0, y0, w, h) = (around.x0 as u32, around.y0 as u32, around.width() as u32, around.height() as u32);
    let (width, height) = tr::fit_size(w, h, max);
    // The pixels of a side `full` long that pixel `i` of the side `small` long covers.
    let covered = |i: u32, small: u32, full: u32| {
        let at = |i: u32| u64::from(i) * u64::from(full);
        let small = u64::from(small.max(1));
        (at(i) / small) as u32..at(i + 1).div_ceil(small) as u32
    };
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        vectorcraft_doc::cancel::check()?;
        for x in 0..width {
            let (mut sum, mut alpha, mut n) = ([0u64; 3], 0u64, 0u64);
            for sy in covered(y, height, h) {
                for sx in covered(x, width, w) {
                    let [r, g, b, a] = source.pixel(x0 + sx, y0 + sy);
                    for (s, v) in sum.iter_mut().zip([r, g, b]) {
                        *s += u64::from(v) * u64::from(a);
                    }
                    alpha += u64::from(a);
                    n += 1;
                }
            }
            let mean = |s: u64, n: u64| (s + n / 2).checked_div(n).unwrap_or(0).min(255) as u8;
            let [r, g, b] = sum.map(|s| mean(s, alpha));
            rgba.extend_from_slice(&[r, g, b, mean(alpha, n)]);
        }
    }
    Ok(tr::Raster { width, height, rgba })
}

/// How far apart two tones are, of 255, for the darker or the lighter one on a transparent ground
/// to be lettering on a plate of the other: letters of one color vary less.
const PLATE_APART: f64 = 32.0;

/// How far apart two tones are, of 255, for one to be lettering on an opaque ground of the other:
/// the noise of a scan or of image compression on blank paper varies less.
const LEAST_APART: f64 = 10.0;

/// Is the pixel opaque, as the tracer sees it?
fn is_opaque(px: [u8; 4]) -> bool {
    px[3] >= 128
}

/// The first ink of a crop and any outlines traced while choosing it.
pub(super) struct AreaInk {
    pub(super) ink: Ink,
    /// Every opaque pixel was turned into black ink.
    pub(super) silhouettes: bool,
    /// Given when lettered plates overlapping the seen area told the ink ([`lettered_plates`]).
    pub(super) plates: Option<PlateOutlines>,
}

/// The outlines of both tones of the raster as it is now, in the whole crop and in its pixels.
pub(super) struct PlateOutlines {
    dark: Vec<BezPath>,
    light: Vec<BezPath>,
}

/// The threshold that parts the opaque pixels of `raster` in `seen` into two tones ([`two_tones`]),
/// the ink made the darker one: when the ground along the edge of `seen` is of the darker tone
/// ([`ground_is_dark`]), `raster` turns into its gray negative ([`negate`]). When most of the edge
/// is transparent and the opaque pixels beside transparent ones are nearly all of one tone, that tone is the
/// ground, of a plate with lettering on it or of letters with an outline; but when the plate has a
/// rim around another ground ([`clear_rim`]), that one is. Else the lettered plates that overlap `seen`
/// tell the ink ([`lettered_plates`]). Without them, or when the two tones are
/// nearly one, every opaque pixel is ink and turns black. The result marks this silhouette
/// case. `None` when an opaque `seen` shows one tone only, or two less than [`LEAST_APART`] apart.
/// The ink given back is light when `raster` is the negative now, with the threshold of the negative.
/// `limited` is set when a limit leaves the check for lettered plates open.
pub(super) fn ink_apart(raster: &mut tr::Raster, seen: Rect, limited: &mut bool) -> Result<Option<AreaInk>> {
    let (x0, y0, x1, y1) = (seen.x0 as u32, seen.y0 as u32, (seen.x1 as u32).min(raster.width), (seen.y1 as u32).min(raster.height));
    let (right, bottom) = (x1.saturating_sub(1), y1.saturating_sub(1));
    let edge: Vec<(u32, u32)> = (x0..x1).flat_map(|x| [(x, y0), (x, bottom)]).chain((y0..y1).flat_map(|y| [(x0, y), (right, y)])).collect();
    let mut counts = [0u64; 256];
    // The same for the opaque pixels beside a transparent one.
    let mut beside = [0u64; 256];
    let clear = |x: u32, y: u32| !is_opaque(raster.pixel(x, y));
    for y in y0..y1 {
        vectorcraft_doc::cancel::check()?;
        for x in x0..x1 {
            let px = raster.pixel(x, y);
            if !is_opaque(px) {
                continue;
            }
            let tone = luma(px) as usize;
            counts[tone] += 1;
            if (x > x0 && clear(x - 1, y)) || (x < right && clear(x + 1, y)) || (y > y0 && clear(x, y - 1)) || (y < bottom && clear(x, y + 1)) {
                beside[tone] += 1;
            }
        }
    }
    let tones = two_tones(&counts);
    let on_clear = edge.iter().filter(|(x, y)| clear(*x, *y)).count() * 2 > edge.len();
    let seen = [x0, y0, x1, y1];
    let (threshold, dark_ground) = if on_clear {
        let parted = tones.filter(|(_, apart)| *apart >= PLATE_APART).map(|(threshold, _)| threshold);
        let plate = match parted {
            Some(threshold) => plate_is_dark(raster, seen, threshold, &counts, &beside)?.map(|dark| (threshold, dark)),
            None => None,
        };
        let Some(plate) = plate else { return Ok(Some(ink_without_plate(raster, seen, parted, limited)?)) };
        plate
    } else {
        let Some((threshold, _)) = tones.filter(|(_, apart)| *apart >= LEAST_APART) else { return Ok(None) };
        (threshold, ground_is_dark(raster, seen, &edge, threshold)?)
    };
    if !dark_ground {
        return Ok(Some(AreaInk { ink: Ink::dark(threshold), silhouettes: false, plates: None }));
    }
    negate(raster);
    Ok(Some(AreaInk { ink: Ink::light(negative_threshold(threshold)), silhouettes: false, plates: None }))
}

/// The ink of `raster` when no one tone is the ground of what lies in its box `seen`, whose tones the
/// threshold `parted` parts when they are far enough apart. The ink is the one that lettered plates tell
/// ([`lettered_plates`]), and light ink turns `raster` into its negative. Without such plates every opaque
/// pixel turns black and is ink. `limited` is set when a limit leaves the check for the plates open.
fn ink_without_plate(raster: &mut tr::Raster, seen: [u32; 4], parted: Option<u8>, limited: &mut bool) -> Result<AreaInk> {
    if let Some(threshold) = parted
        && let Some((ink, PlateOutlines { dark, light })) = lettered_plates(raster, seen, threshold, limited)?
    {
        if !ink.light {
            return Ok(AreaInk { ink, silhouettes: false, plates: Some(PlateOutlines { dark, light }) });
        }
        negate(raster);
        let plates = Some(PlateOutlines { dark: light, light: dark });
        return Ok(AreaInk { ink: Ink::light(negative_threshold(threshold)), silhouettes: false, plates });
    }
    for px in raster.rgba.as_chunks_mut::<4>().0 {
        *px = [0, 0, 0, px[3]];
    }
    Ok(AreaInk { ink: Ink::dark(DEFAULT_THRESHOLD), silhouettes: true, plates: None })
}

/// Which tones can be the ground of every part of `raster` that has pixels in its box `seen`: the lighter one,
/// and the darker one. A part is opaque pixels joined side by side. A tone can be the ground of a part when
/// it holds nearly all of the part's pixels beside transparent ones, as on a plate, and also when the
/// part is nearly all of the other tone, as a free-standing letter is. A letter of two tones
/// that both lie beside the transparent pixels leaves neither. A speck, a part less than
/// [`inks::LEAST_HEIGHT`] both wide and high, does not count.
fn grounds_of_parts(raster: &tr::Raster, seen: [u32; 4], threshold: u8) -> Result<[bool; 2]> {
    let [x0, y0, x1, y1] = seen;
    let clear = |x: u32, y: u32| x < raster.width && y < raster.height && !is_opaque(raster.pixel(x, y));
    let few = |count: u64, other: u64| count * 10 <= count + other;
    let mut grounds = [true; 2];
    let mut reached = Reached::new([0, 0, raster.width, raster.height]);
    for y in y0..y1 {
        vectorcraft_doc::cancel::check()?;
        for x in x0..x1 {
            let opaque = |x: u32, y: u32| is_opaque(raster.pixel(x, y));
            if reached.done[reached.at(x, y)] || !opaque(x, y) {
                continue;
            }
            // How many pixels of the lighter and of the darker tone the part has, and has beside transparent ones.
            let (mut all, mut beside) = ([0u64; 2], [0u64; 2]);
            let (mut left, mut top, mut right, mut bottom) = (x, y, x, y);
            reached.spread((x, y), opaque, |first, last, y| {
                (left, top, right, bottom) = (left.min(first), top.min(y), right.max(last), bottom.max(y));
                for x in first..=last {
                    let tone = usize::from(luma(raster.pixel(x, y)) < u32::from(threshold));
                    all[tone] += 1;
                    if clear(x.wrapping_sub(1), y) || clear(x + 1, y) || clear(x, y.wrapping_sub(1)) || clear(x, y + 1) {
                        beside[tone] += 1;
                    }
                }
            })?;
            if f64::from((right - left).max(bottom - top) + 1) < inks::LEAST_HEIGHT {
                continue;
            }
            for (tone, ground) in grounds.iter_mut().enumerate() {
                let other = 1 - tone;
                *ground &= few(beside[other], beside[tone]) || few(all[tone], all[other]);
            }
        }
    }
    Ok(grounds)
}

/// The ink that the lettered plates overlapping `seen` tell, and the outlines of both tones. A plate is a part
/// of one tone with lettering of the other tone on it, which can extend outside `seen` into the rest of
/// `raster`: two or more shapes as high as letters, apart from the transparent pixels and inside
/// one part of the other tone ([`inks::has_lettered_ground`]). With plates of both tones the darker pixels are the
/// ink. With plates of one tone the other tone is, when the first can be the ground of all there is
/// in `seen` ([`grounds_of_parts`]): free-standing letters beside the plate are then read with those on
/// it. `limited` is set when a limit leaves that open.
fn lettered_plates(raster: &tr::Raster, seen: [u32; 4], threshold: u8, limited: &mut bool) -> Result<Option<(Ink, PlateOutlines)>> {
    let crop = [0, 0, raster.width, raster.height];
    let (mut reached, light_all, light_clear) = beside_clear(raster, crop, threshold, false)?;
    let (dark_reached, dark_all, dark_clear) = beside_clear(raster, crop, threshold, true)?;
    // Lettering on a plate lies apart from the transparent pixels.
    let (light_apart, dark_apart) = (light_clear < light_all, dark_clear < dark_all);
    if !light_apart && !dark_apart {
        return Ok(None);
    }
    let grounds = if light_apart && dark_apart {
        None
    } else {
        let [light_ground, dark_ground] = grounds_of_parts(raster, seen, threshold)?;
        if !(light_apart && dark_ground || dark_apart && light_ground) {
            return Ok(None);
        }
        Some([light_ground, dark_ground])
    };
    reached.join(dark_reached);
    let Some(dark) = other_parts(raster, Ink::light(threshold), MAX_ANCHORS)? else {
        *limited = true;
        return Ok(None);
    };
    let Some(light) = other_parts(raster, Ink::dark(threshold), MAX_ANCHORS)? else {
        *limited = true;
        return Ok(None);
    };
    let (dark, light) = (outlines(dark), outlines(light));
    let [x0, y0, x1, y1] = seen.map(f64::from);
    let seen_rect = Rect::new(x0, y0, x1, y1);
    let lettered = |letters: &[BezPath], grounds: &[BezPath]| {
        let letters = letters.iter().filter(|p| inks::ink_point(p).is_some_and(|at| !reached.contains(at))).cloned().collect();
        let grounds = grounds.iter().filter(|p| p.bounding_box().overlaps(seen_rect)).cloned().collect();
        inks::has_lettered_ground(letters, grounds)
    };
    let (Some(on_dark), Some(on_light)) = (lettered(&light, &dark)?, lettered(&dark, &light)?) else {
        *limited = true;
        return Ok(None);
    };
    let plates = PlateOutlines { dark, light };
    match (on_dark, on_light) {
        (true, true) => return Ok(Some((Ink::dark(threshold), plates))),
        (false, false) => return Ok(None),
        _ => {}
    }

    drop(reached);
    let [light_ground, dark_ground] = match grounds {
        Some(grounds) => grounds,
        None => grounds_of_parts(raster, seen, threshold)?,
    };
    let ink = if on_dark && light_apart && dark_ground {
        Ink::light(threshold)
    } else if on_light && dark_apart && light_ground {
        Ink::dark(threshold)
    } else {
        return Ok(None);
    };
    Ok(Some((ink, plates)))
}

/// Is the ground of what lies in the box `seen` of `raster`, most of whose edge is transparent, below
/// `threshold`, as [`ink_apart`] has it? `counts` holds how many opaque pixels there are of each tone
/// and `beside` how many of those beside a transparent one. `None` when both tones are beside them.
fn plate_is_dark(raster: &mut tr::Raster, seen: [u32; 4], threshold: u8, counts: &[u64; 256], beside: &[u64; 256]) -> Result<Option<bool>> {
    let parted = |counts: &[u64; 256]| (counts.iter().take(usize::from(threshold)).sum::<u64>(), counts.iter().sum::<u64>());
    let (dark, all) = parted(beside);
    // A few pixels of the other tone may touch the outside too.
    let outside = dark * 10 >= all * 9;
    if !outside && dark * 10 > all {
        return Ok(None);
    }
    let (dark, all) = parted(counts);
    let most = dark * 2 > all;
    let lettered = outside != most && clear_rim(raster, seen, threshold, outside)?;
    Ok(Some(if lettered { most } else { outside }))
}

/// The pixels of a box reached so far from the ones [`Reached::spread`] started at.
struct Reached {
    /// The box: x0, y0, x1, y1.
    of: [u32; 4],
    /// One entry a pixel of the box, by rows.
    done: Vec<bool>,
}

impl Reached {
    fn new(of: [u32; 4]) -> Self {
        let [x0, y0, x1, y1] = of;
        Self { of, done: vec![false; x1.saturating_sub(x0) as usize * y1.saturating_sub(y0) as usize] }
    }

    fn at(&self, x: u32, y: u32) -> usize {
        let [x0, y0, x1, _] = self.of;
        (y - y0) as usize * (x1 - x0) as usize + (x - x0) as usize
    }

    /// Adds the pixels `other` reached in the same box.
    fn join(&mut self, other: Self) {
        for (done, also) in self.done.iter_mut().zip(other.done) {
            *done |= also;
        }
    }

    /// Whether the pixel at `point` has been reached.
    fn contains(&self, point: kurbo::Point) -> bool {
        let [x0, y0, x1, y1] = self.of;
        let (x, y) = (point.x.floor(), point.y.floor());
        (f64::from(x0)..f64::from(x1)).contains(&x) && (f64::from(y0)..f64::from(y1)).contains(&y) && self.done[self.at(x as u32, y as u32)]
    }

    /// Reaches the pixels joined side by side to `start` that `same` takes, a stretch of a row at a
    /// time, and gives each stretch to `found`: its first and last x, and its y.
    fn spread(&mut self, start: (u32, u32), same: impl Fn(u32, u32) -> bool, mut found: impl FnMut(u32, u32, u32)) -> Result<()> {
        let [x0, y0, x1, y1] = self.of;
        let mut open = vec![start];
        while let Some((x, y)) = open.pop() {
            if self.done[self.at(x, y)] || !same(x, y) {
                continue;
            }
            vectorcraft_doc::cancel::check()?;
            let (mut first, mut last) = (x, x);
            while first > x0 && same(first - 1, y) {
                first -= 1;
            }
            while last + 1 < x1 && same(last + 1, y) {
                last += 1;
            }
            let from = self.at(first, y);
            self.done[from..=from + (last - first) as usize].fill(true);
            found(first, last, y);
            for y in [y.wrapping_sub(1), y + 1] {
                if !(y0..y1).contains(&y) {
                    continue;
                }
                // One pixel of each stretch beside this one.
                let mut inside = false;
                for x in first..=last {
                    let joined = !self.done[self.at(x, y)] && same(x, y);
                    if joined && !inside {
                        open.push((x, y));
                    }
                    inside = joined;
                }
            }
        }
        Ok(())
    }

    /// Turns the pixels of `raster` reached transparent.
    fn clear(&self, raster: &mut tr::Raster) {
        let [x0, y0, x1, y1] = self.of;
        let row = raster.width as usize;
        let pixels = raster.rgba.as_chunks_mut::<4>().0;
        for y in y0..y1 {
            for x in x0..x1 {
                if self.done[self.at(x, y)]
                    && let Some(px) = pixels.get_mut(y as usize * row + x as usize)
                {
                    px[3] = 0;
                }
            }
        }
    }
}

/// Is the ground at the pixels `edge` of `raster`, those along the edge of the box `seen`, below
/// `threshold`? The ground is the part of one tone, joined side by side anywhere in `raster`, that
/// holds the most of `edge`: heavy letters can cover most of it, but each is a part of its own, while
/// the ground around them is one.
fn ground_is_dark(raster: &tr::Raster, seen: [u32; 4], edge: &[(u32, u32)], threshold: u8) -> Result<bool> {
    let [x0, y0, x1, y1] = seen;
    let dark = |x: u32, y: u32| luma(raster.pixel(x, y)) < u32::from(threshold);
    let mut reached = Reached::new([0, 0, raster.width, raster.height]);
    let (mut most, mut ground) = (0u32, false);
    for &(x, y) in edge {
        let tone = dark(x, y);
        let mut held = 0u32;
        let same = |x: u32, y: u32| is_opaque(raster.pixel(x, y)) && dark(x, y) == tone;
        reached.spread((x, y), same, |first, last, y| {
            held += if y == y0 || y + 1 == y1 {
                (last + 1).min(x1).saturating_sub(first.max(x0))
            } else if y > y0 && y < y1 {
                [x0, x1 - 1].into_iter().filter(|x| (first..=last).contains(x)).count() as u32
            } else {
                0
            };
        })?;
        if held > most {
            (most, ground) = (held, tone);
        }
    }
    Ok(ground)
}

/// In the box `seen` of `raster`: does the tone beside its transparent pixels, the one
/// below `threshold` when `dark`, also lie apart from them, inside the other tone? It is then the
/// lettering on a plate with a rim of its color, and the rim turns transparent. The outlines of
/// letters lie beside the transparent pixels only, and nothing changes.
pub(super) fn clear_rim(raster: &mut tr::Raster, seen: [u32; 4], threshold: u8, dark: bool) -> Result<bool> {
    let (rim, all, reached) = beside_clear(raster, seen, threshold, dark)?;
    // Blended pixels between two letters' outlines can lie apart from them.
    if (all - reached) * 20 <= all {
        return Ok(false);
    }
    rim.clear(raster);
    Ok(true)
}

/// In the box `seen` of `raster`: the pixels of one tone, the one below `threshold` when `dark`, that are
/// joined to one beside a transparent pixel; how many pixels of that tone there are, and how many of
/// them are reached so.
fn beside_clear(raster: &tr::Raster, seen: [u32; 4], threshold: u8, dark: bool) -> Result<(Reached, u64, u64)> {
    let [x0, y0, x1, y1] = seen;
    let of_tone = |x: u32, y: u32| {
        let px = raster.pixel(x, y);
        is_opaque(px) && (luma(px) < u32::from(threshold)) == dark
    };
    let clear = |x: u32, y: u32| (x0..x1).contains(&x) && (y0..y1).contains(&y) && !is_opaque(raster.pixel(x, y));
    let mut rim = Reached::new(seen);
    let (mut all, mut reached) = (0u64, 0u64);
    for y in y0..y1 {
        vectorcraft_doc::cancel::check()?;
        for x in x0..x1 {
            if !of_tone(x, y) {
                continue;
            }
            all += 1;
            if clear(x.wrapping_sub(1), y) || clear(x + 1, y) || clear(x, y.wrapping_sub(1)) || clear(x, y + 1) {
                rim.spread((x, y), of_tone, |first, last, _| reached += u64::from(last - first) + 1)?;
            }
        }
    }
    Ok((rim, all, reached))
}

/// The threshold that parts the pixels of `counts`, how many there are of each tone, in two with the
/// least spread in each (Otsu's method): the darker part lies below it, and how far apart the means
/// of the parts are. `None` for one tone only.
fn two_tones(counts: &[u64; 256]) -> Option<(u8, f64)> {
    let total: u64 = counts.iter().sum();
    let sum: f64 = counts.iter().enumerate().map(|(v, c)| v as f64 * *c as f64).sum();
    // Every threshold between two tones parts the pixels alike: the middle of the best ones is
    // taken, so antialiased edges are cut halfway.
    let (mut below, mut below_sum) = (0u64, 0.0);
    let (mut best, mut first, mut last, mut means_apart) = (0.0f64, 0usize, 0usize, 0.0f64);
    for (v, c) in counts.iter().enumerate() {
        below += c;
        below_sum += v as f64 * *c as f64;
        let above = total - below;
        if below == 0 || above == 0 {
            continue;
        }
        let apart = below_sum / below as f64 - (sum - below_sum) / above as f64;
        let between = below as f64 * above as f64 * apart * apart;
        if between > best * (1.0 + 1e-9) {
            (best, first, last, means_apart) = (between, v, v, apart.abs());
        } else if between >= best * (1.0 - 1e-9) {
            last = v;
        }
    }
    // The tracer's ink is darker than the threshold.
    (best > 0.0).then(|| (u8::try_from((first + last) / 2 + 1).unwrap_or(u8::MAX), means_apart))
}

/// The opaque ink pixels sampled in some letters: the sums of their red, green and blue, and how many
/// they are.
#[derive(Clone, Copy, Default)]
pub(super) struct InkSum {
    all: [u64; 4],
    /// Of the solid ones alone ([`Ink::is_solid`]).
    solid: [u64; 4],
}

impl InkSum {
    /// Adds a pixel's red, green and blue, and whether it is solid.
    fn add(&mut self, [r, g, b, is_solid]: [u8; 4]) {
        let add = |s: &mut [u64; 4]| {
            s[0] += u64::from(r);
            s[1] += u64::from(g);
            s[2] += u64::from(b);
            s[3] += 1;
        };
        add(&mut self.all);
        if is_solid != 0 {
            add(&mut self.solid);
        }
    }

    /// Adds the samples of other letters.
    fn join(&mut self, other: &Self) {
        for (sum, more) in self.all.iter_mut().zip(other.all).chain(self.solid.iter_mut().zip(other.solid)) {
            *sum += more;
        }
    }

    /// The mean color of the samples of `ink`. Use solid samples alone when they make up at least
    /// half of the ink. A few isolated highlights or dark pixels should not set the whole color.
    /// Black, or white for light ink, when there are no samples.
    fn color(&self, ink: Ink, space: ImageSampleSpace) -> Color {
        let [r, g, b, count] = if self.solid[3] >= self.all[3].div_ceil(2) { self.solid } else { self.all };
        if count == 0 {
            return if ink.light { Color::rgb8(255, 255, 255) } else { Color::rgb8(0, 0, 0) };
        }
        let mean = |s: u64| u8::try_from((s + count / 2) / count).unwrap_or(u8::MAX);
        space.color([mean(r), mean(g), mean(b)].map(|v| f32::from(v) / 255.0))
    }
}

/// How the letters in one ink of an image take their paint from their samples.
struct InkPaint {
    ink: Ink,
    colorize: Option<Paint>,
    space: ImageSampleSpace,
}

impl InkPaint {
    /// The paint of letters with the samples `sum`. Dark ink of a colorized image has the colorize color.
    /// Light ink of one takes the tint of that color its darkness gives, which for white is white. The
    /// tint keeps the color's swatch.
    fn appearance(&self, sum: &InkSum) -> Appearance {
        let shown = || sum.color(self.ink, self.space);
        let mut appearance = Appearance::default();
        appearance.set_fill(match &self.colorize {
            Some(paint) if !self.ink.light => paint.clone(),
            Some(Paint::Solid { color, swatch, tint }) => {
                let [r, g, b] = shown().to_rgb();
                let dark = (1.0 - (0.2126 * r + 0.7152 * g + 0.0722 * b)).clamp(0.0, 1.0);
                let tint = if swatch.is_some() { tint * dark } else { 1.0 };
                Paint::Solid { color: color.tinted(dark), swatch: swatch.clone(), tint }
            }
            _ => Paint::solid(shown()),
        });
        appearance
    }
}

/// What a letter in an image adds to the color of its group.
#[derive(Clone)]
pub(super) struct Sampled {
    sum: InkSum,
    paint: Arc<InkPaint>,
}

impl Sampled {
    /// The fill of an uncolorized letter with opaque ink to sample.
    pub(super) fn fill(&self) -> Option<Paint> {
        (self.paint.colorize.is_none() && self.sum.all[3] > 0).then(|| Paint::solid(self.sum.color(self.paint.ink, self.paint.space)))
    }

    /// The paint `letters`, those of one group, share. `None` for no letter.
    pub(super) fn appearance<'a>(letters: impl IntoIterator<Item = &'a Self>) -> Option<Appearance> {
        let mut letters = letters.into_iter();
        let Self { mut sum, paint } = letters.next()?.clone();
        for letter in letters {
            sum.join(&letter.sum);
        }
        Some(paint.appearance(&sum))
    }
}

/// [`profiled_ink_color`] of dark ink in an image with no profile.
#[cfg(test)]
pub(super) fn ink_color(raster: &tr::Raster, threshold: u8, letters: &[BezPath]) -> Result<Color> {
    profiled_ink_color(raster, Ink::dark(threshold), letters, &vectorcraft_doc::source_icc::SampleProfile::resolve(None, true), None)
}

/// The color of the samples of `letters` ([`ink_samples`]).
#[cfg(test)]
pub(super) fn profiled_ink_color(
    raster: &tr::Raster,
    ink: Ink,
    letters: &[BezPath],
    profile: &vectorcraft_doc::source_icc::SampleProfile,
    fitted_source: Option<&tr::Raster>,
) -> Result<Color> {
    let sum = ink_samples(raster, ink, letters, profile, fitted_source, &mut InkSampleBuffers::default())?;
    Ok(sum.color(ink, ImageSampleSpace::from_working(profile.uses_working_rgb())))
}

#[derive(Default)]
struct InkSampleBuffers {
    pending: Vec<[u8; 4]>,
    scratch: vectorcraft_doc::source_icc::Scratch,
}

/// The opaque ink of the retained letters. Discarded noise and omitted rows supply no samples.
fn ink_samples(
    raster: &tr::Raster,
    ink: Ink,
    letters: &[BezPath],
    profile: &vectorcraft_doc::source_icc::SampleProfile,
    fitted_source: Option<&tr::Raster>,
    buffers: &mut InkSampleBuffers,
) -> Result<InkSum> {
    let mut sum = InkSum::default();
    let profiled = profile.needs_conversion() && fitted_source.is_none();
    const RUN: usize = 4096;
    if profiled {
        buffers.pending.reserve(RUN);
    }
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
                        buffers.pending.push(sample);
                        if buffers.pending.len() == RUN {
                            flush_profiled_ink(profile, buffers, &mut sum);
                        }
                    } else {
                        sum.add(sample);
                    }
                }
            }
        }
    }
    if !buffers.pending.is_empty() {
        flush_profiled_ink(profile, buffers, &mut sum);
    }
    Ok(sum)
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

fn flush_profiled_ink(profile: &vectorcraft_doc::source_icc::SampleProfile, buffers: &mut InkSampleBuffers, sum: &mut InkSum) {
    profile.convert_rgba(&mut buffers.pending, &mut buffers.scratch);
    for ink in buffers.pending.drain(..) {
        sum.add(ink);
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
/// a j, an accent, the dots of an umlaut. A part more than twice as wide as `large` is wide or tall is no
/// mark on it, such as a rule under a line of letters. `Some(gap)` between them when it does.
fn stacked(small: Rect, large: Rect) -> Option<f64> {
    let (hs, hl) = (small.height(), large.height());
    let overlap = small.x1.min(large.x1) - small.x0.max(large.x0);
    let gap = small.y0.max(large.y0) - small.y1.min(large.y1);
    let mark = hs <= 0.4 * hl && small.width() <= 2.0 * hl.max(large.width());
    (mark && overlap >= 0.5 * small.width().min(large.width()) && gap >= 0.0 && gap <= 0.35 * hl).then_some(gap)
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
    let (parts, left_out) = kept_parts_near(parts, max, None)?;
    Ok((parts, left_out.any))
}

/// Which parts of an image a limit left out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct LeftOut {
    /// Some of them, anywhere.
    pub(super) any: bool,
    /// Some in a row that reaches into the part of the image that is asked about.
    pub(super) near: bool,
}

/// [`kept_parts`], but the rows with a part that reaches into `near`, if given, are kept before the others.
pub(super) fn kept_parts_near(parts: Vec<BezPath>, max: usize, near: Option<Rect>) -> Result<(Vec<BezPath>, LeftOut)> {
    vectorcraft_doc::cancel::check()?;
    if parts.len() <= max {
        return Ok((parts, LeftOut::default()));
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
        let is_near = near.is_some_and(|near| Rect::new(b.x0, reach.0, b.x1, reach.1).overlaps(near));
        boxed.push((reach, is_near, p));
    }
    boxed.sort_by(|a, b| a.0.0.total_cmp(&b.0.0));
    let mut rows: Vec<Row> = vec![];
    // The bottom of the row being read.
    let mut bottom = f64::NEG_INFINITY;
    for (i, &((top, end), is_near, _)) in boxed.iter().enumerate() {
        if i % 256 == 0 {
            vectorcraft_doc::cancel::check()?;
        }
        match rows.last_mut().filter(|_| top <= bottom) {
            Some(row) => {
                row.parts += 1;
                row.near |= is_near;
            }
            None => rows.push(Row { parts: 1, near: is_near, kept: false }),
        }
        bottom = bottom.max(end);
    }
    let left_out = LeftOut { any: true, near: keep_rows(&mut rows, max) };
    let mut parts = boxed.into_iter().map(|(_, _, p)| p);
    let mut out = Vec::with_capacity(max.min(parts.len()));
    for row in rows {
        let of_row = parts.by_ref().take(row.parts);
        if row.kept {
            out.extend(of_row);
        } else {
            of_row.for_each(drop);
        }
    }
    Ok((out, left_out))
}

/// A row of parts that reach each other.
struct Row {
    /// How many parts it has.
    parts: usize,
    /// Whether one of them reaches into the part of the image that is asked about.
    near: bool,
    kept: bool,
}

/// Marks the `rows` to keep, with at most `max` parts in all: the near ones that fit, then the others from
/// the top up to the first that does not fit. `true` when a near one does not fit.
fn keep_rows(rows: &mut [Row], max: usize) -> bool {
    let (mut room, mut near_left_out) = (max, false);
    for row in rows.iter_mut().filter(|row| row.near) {
        row.kept = row.parts <= room;
        if row.kept {
            room -= row.parts;
        } else {
            near_left_out = true;
        }
    }
    for row in rows.iter_mut().filter(|row| !row.near) {
        if row.parts > room {
            break;
        }
        row.kept = true;
        room -= row.parts;
    }
    near_left_out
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
