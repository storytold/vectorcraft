//! Operators the legacy `.ai` writer and the editing data writer (`legacy_ai` and `ai_editing` of
//! `vectorcraft-eps`) both write: path points, guides and line style (Adobe Illustrator File
//! Format Specification, version 7.0, §5.3, §5.4 and §6), the colors they write in place of
//! the paint they can't hold, and the word spacing they write type with.

use std::borrow::Cow;
use std::collections::HashMap;

use craft_geom::{Affine, Anchor, AnchorKind, PathData, Point, Shape, SubPath};
use vectorcraft_color::swatch::Swatch;
use vectorcraft_color::{Color, Gradient, GradientStop, Paint};
use vectorcraft_doc::inks::shown_gradient;
use vectorcraft_doc::{ColorMode, Document, LAYER_COLORS, LayerColor, LineCap, LineJoin, StrokeLayer, TextKind, TextObject};

use crate::gradient_key::gradient_key;
use crate::ps;

/// Type `t` with the word spacing its layout sets it in as its paragraphs' own, which is Dynamic
/// Text's word gap for area type with Block on ([`TextObject::layout_justification`]); `t` itself
/// otherwise. Neither writer's format has the setting.
pub fn block_spaced(t: &TextObject) -> Cow<'_, TextObject> {
    if !t.dynamic_text || !matches!(t.kind, TextKind::Area { .. }) {
        return Cow::Borrowed(t);
    }
    let mut spaced = t.clone();
    for p in spaced.para_styles_mut() {
        p.justification = t.layout_justification(p);
    }
    Cow::Owned(spaced)
}

/// One subpath's points, taken into art space by `xf`: `m`, then a line or curve to each point
/// (lower case: the point is smooth, upper case: a corner, §5.3.2), and for a closed one the
/// segment back to the start, which says whether the start is smooth or a corner (as the
/// specification's examples close paths: the start point again, then the painting operator).
pub fn subpath(s: &mut String, xf: Affine, sp: &SubPath) {
    let Some(first) = sp.anchors.first() else { return };
    let pt = |s: &mut String, p: Point| {
        let p = xf * p;
        ps::push_nums(s, &[p.x, p.y]);
    };
    pt(s, first.p);
    s.push_str("m\n");
    let segment = |s: &mut String, a: &Anchor, b: &Anchor| {
        let straight = a.h_out == a.p && b.h_in == b.p;
        let smooth = b.kind == AnchorKind::Smooth;
        if straight {
            pt(s, b.p);
            s.push_str(if smooth { "l\n" } else { "L\n" });
        } else {
            pt(s, a.h_out);
            pt(s, b.h_in);
            pt(s, b.p);
            s.push_str(if smooth { "c\n" } else { "C\n" });
        }
    };
    for (a, b) in sp.anchors.iter().zip(sp.anchors.iter().skip(1)) {
        segment(s, a, b);
    }
    if sp.closed
        && sp.anchors.len() > 1
        && let Some(last) = sp.anchors.last()
    {
        segment(s, last, first);
    }
}

/// A guide (§6): for each subpath, `(N) *`, its points, `(N) *`. In `editing` data (see
/// `ai_editing` of `vectorcraft-eps`) a subpath is its points and `(N) *` alone, `(n) *` when closed (the
/// painting operator that closes it first).
pub fn guide(s: &mut String, xf: Affine, path: &PathData, editing: bool) {
    for sp in path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()) {
        if !editing {
            s.push_str("(N) *\n");
        }
        subpath(s, xf, sp);
        s.push_str(if editing && sp.closed { "(n) *\n" } else { "(N) *\n" });
    }
}

/// The colour index an `.ai` layer's `Lb` gives preset `preset` (its position in
/// [`LAYER_COLORS`]). The file numbers Magenta, Cyan and Yellow 4, 5 and 6, where
/// [`LAYER_COLORS`] has Yellow, Magenta and Cyan; every other preset has its own position (#6502,
/// from the index and RGB pairs of the `Lb` records in files users sent). A reader takes the index
/// and ignores the RGB beside it, so the index decides the colour.
pub(crate) fn ai_layer_index(preset: u8) -> u8 {
    match preset {
        4 => 6,
        5 => 4,
        6 => 5,
        i => i,
    }
}

/// The preset (position in [`LAYER_COLORS`]) of the colour index `index` in an `.ai` layer's
/// `Lb`: the inverse of [`ai_layer_index`].
pub(crate) fn preset_of_ai_layer_index(index: u8) -> u8 {
    match index {
        6 => 4,
        4 => 5,
        5 => 6,
        i => i,
    }
}

/// The colour index and RGB an `.ai` layer's `Lb` writes for `color`: a preset's index
/// ([`ai_layer_index`]) with its RGB, or `-1` with a custom colour's RGB.
pub fn layer_color(color: LayerColor) -> (i64, [u8; 3]) {
    match color {
        LayerColor::Preset(i) => match LAYER_COLORS.get(usize::from(i)) {
            Some((_, rgb)) => (i64::from(ai_layer_index(i)), *rgb),
            None => (-1, [79, 128, 255]),
        },
        LayerColor::Custom(rgb) => (-1, rgb),
    }
}

/// `v` held to 0 to 1, and 0 for a number that isn't finite.
pub fn unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

/// `color` as a reader reads it back from the values written for it ([`ps::written`]): RGB values
/// clamped to 0..1, L to 0..100 and a and b to -128..127, each to four decimals; other colors
/// unchanged.
pub fn as_written(color: Color) -> Color {
    let w = |v: f32| ps::written(f64::from(v)) as f32;
    match color {
        Color::Rgb { r, g, b } => Color::rgb(w(unit(r)), w(unit(g)), w(unit(b))),
        Color::Lab { l, a, b } => Color::lab(w(l.clamp(0.0, 100.0)), w(a.clamp(-128.0, 127.0)), w(b.clamp(-128.0, 127.0))),
        c => c,
    }
}

/// The RGB values written for `color`, clamped to 0..1, in the working RGB space, as a reader
/// reads them back: an RGB color's own values, any other color's display RGB converted into the
/// working RGB space.
pub fn rgb_values(color: Color) -> [f32; 3] {
    match color {
        Color::Rgb { r, g, b } => [r, g, b].map(unit),
        c => vectorcraft_color::cms::active().srgb_to_rgb(c.to_rgb()).map(unit),
    }
}

/// `color` in the color model of a document in color mode `mode`, as the editing data writes a color
/// that names no swatch: in a CMYK document an RGB or Lab color is its CMYK equivalent through the
/// color settings, as a reader reads it back (an RGB color's from its values as written, a Lab
/// color's from its Lab values). Gray and CMYK colors, and every color of an RGB document, are
/// unchanged.
pub fn in_mode(color: Color, mode: ColorMode) -> Color {
    let source = match color {
        Color::Rgb { .. } if mode == ColorMode::Cmyk => as_written(color),
        Color::Lab { .. } if mode == ColorMode::Cmyk => color,
        c => return c,
    };
    let cms = vectorcraft_color::cms::active();
    let [c, m, y, k] = cms.to_cmyk(&source, cms.settings().intent).map(|v| ps::written(f64::from(unit(v))) as f32);
    Color::cmyk(c, m, y, k)
}

/// The full color of the spot or global swatch `name`, which a color linked to it is written by, and
/// whether it is a spot color; `None` for another swatch, whose colors are written as plain colors.
pub fn full_color(doc: &Document, name: &str) -> Option<(Color, bool)> {
    swatch_full_color(doc.swatch(name)?)
}

/// The full color and spot flag of a global or spot swatch with a solid color of its own.
pub fn swatch_full_color(sw: &Swatch) -> Option<(Color, bool)> {
    if !(sw.global || sw.spot) {
        return None;
    }
    let Paint::Solid { color, swatch: None, .. } = sw.paint else { return None };
    Some((color, sw.spot))
}

/// The RGB color as written ([`as_written`]) that the tints of the CMYK spot swatch `name` are mixed
/// from ([`Document::own_ink`]); `None` for any other swatch.
pub fn rgb_ink(doc: &Document, name: &str) -> Option<Color> {
    if doc.tint_sources.is_empty() || !matches!(full_color(doc, name)?, (Color::Cmyk { .. }, true)) {
        return None;
    }
    doc.ink_color(name)?.tints.filter(|ink| matches!(ink, Color::Rgb { .. })).map(as_written)
}

/// Is `color`, a spot ink with an RGB color ([`rgb_ink`]) at `tint`, written with that RGB color: the
/// full ink, or a tint of it that isn't in CMYK? The reader mixes a tint without the RGB color in CMYK.
pub fn given_in_rgb(color: Color, tint: f32) -> bool {
    tint >= 1.0 || !matches!(color, Color::Cmyk { .. })
}

/// `color` of an object of `doc`, linked to the swatch and tint `link`, in the document's color model
/// ([`in_mode`]), as the reader reads it back from the editing data. In a CMYK document it reads a
/// color linked to a global or spot swatch of an RGB color as a tint of that color's CMYK equivalent,
/// or a tint of a spot color, below 100%, as one of the RGB color. It reads an RGB tint of a CMYK spot
/// swatch as a tint of the swatch's RGB color ([`rgb_ink`]), or of its CMYK color where it has none. A
/// link to another such swatch keeps its color.
pub fn linked_in_mode(doc: &Document, color: Color, link: Option<(&str, f32)>) -> Color {
    if doc.color_mode != ColorMode::Cmyk {
        return color;
    }
    match link.and_then(|(name, tint)| Some((full_color(doc, name)?, tint))) {
        Some(((full @ Color::Rgb { .. }, true), tint)) if tint < 1.0 => as_written(full).tinted(tint),
        Some(((full @ Color::Rgb { .. }, _), tint)) => in_mode(full, doc.color_mode).tinted(tint),
        Some(((full @ Color::Cmyk { .. }, true), tint)) if tint < 1.0 && matches!(color, Color::Rgb { .. }) => {
            link.and_then(|(name, _)| rgb_ink(doc, name)).unwrap_or(full).tinted(tint)
        }
        Some(_) => color,
        None => in_mode(color, doc.color_mode),
    }
}

/// [`linked_in_mode`] for the color of a solid `paint`; other paints are unchanged.
pub fn paint_in_mode(doc: &Document, mut paint: Paint) -> Paint {
    if let Paint::Solid { color, swatch, tint } = &mut paint {
        *color = linked_in_mode(doc, *color, swatch.as_deref().map(|name| (name, *tint)));
    }
    paint
}

/// The average color of a gradient's stops: the average of their display RGB, as an RGB color in
/// the working RGB space.
pub fn average(g: &Gradient) -> Color {
    let n = g.stops.len().max(1) as f32;
    let sum = g.stops.iter().map(|s| s.color.to_rgb()).fold([0.0f32; 3], |a, c| [a[0] + c[0], a[1] + c[1], a[2] + c[2]]);
    let [r, green, b] = vectorcraft_color::cms::active().srgb_to_rgb(sum.map(|v| v / n)).map(unit);
    Color::rgb(r, green, b)
}

/// Does `stop` print process inks with a tint of a spot swatch of `doc` ([`GradientStop::plates`])?
fn mixes_inks(doc: &Document, stop: &GradientStop) -> bool {
    stop.plates.is_some_and(|p| p.iter().any(|v| *v > 0.0)) && stop.swatch.as_deref().and_then(|name| doc.swatch(name)).is_some_and(|sw| sw.spot)
}

/// A gradient, what [`without_mixed_inks`] makes of it and its flag.
struct MixedInkRamp {
    source: Gradient,
    converted: Gradient,
    left_out: bool,
}

/// Maximum combined stop count of the source and converted ramps in the cache.
const MAX_CACHED_MIXED_INK_STOPS: usize = 65_536;

/// Gradients converted by [`without_mixed_inks`], cached by their key ([`gradient_key`])
/// and the document whose swatches their stops name.
#[derive(Default)]
pub struct MixedInkRamps {
    ramps: HashMap<(u64, *const Document), Vec<MixedInkRamp>>,
    stop_count: usize,
}

impl MixedInkRamps {
    /// [`without_mixed_inks`] of `g`, with no more stops than the `.ai` reader reads.
    pub fn get(&mut self, doc: &Document, g: &Gradient) -> Option<(Gradient, bool)> {
        if !g.stops.iter().any(|s| mixes_inks(doc, s)) {
            return None;
        }
        let key = (gradient_key(g), std::ptr::from_ref(doc));
        if let Some(ramp) = self.ramps.get(&key).and_then(|ramps| ramps.iter().find(|ramp| ramp.source == *g)) {
            return Some((ramp.converted.clone(), ramp.left_out));
        }
        let (converted, left_out) = mixed_ink_ramp(doc, g, crate::import::MAX_GRADIENT_STOPS);
        let stops = g.stops.len() + converted.stops.len();
        if self.stop_count + stops > MAX_CACHED_MIXED_INK_STOPS {
            self.ramps.clear();
            self.stop_count = 0;
        }
        if stops <= MAX_CACHED_MIXED_INK_STOPS {
            self.ramps.entry(key).or_default().push(MixedInkRamp { source: g.clone(), converted: converted.clone(), left_out });
            self.stop_count += stops;
        }
        Some((converted, left_out))
    }
}

/// `g` as the `.ai` forms hold it when it has stops that mix a spot ink with process inks
/// ([`mixes_inks`]), as a stop there is a tint of a spot ink or a process color: each such stop is
/// the color it shows, without a link. Where it lies beside a stop of another spot ink, the colors
/// the canvas shows between the two ([`shown_gradient`]) become stops of their own if every added
/// stop fits within `most`. Otherwise, none are added, the original midpoints are kept, and the
/// flag is true. The other stops keep their links. `None` when `g` has no stop that mixes inks.
pub fn without_mixed_inks(doc: &Document, g: &Gradient, most: usize) -> Option<(Gradient, bool)> {
    if !g.stops.iter().any(|s| mixes_inks(doc, s)) {
        return None;
    }
    Some(mixed_ink_ramp(doc, g, most))
}

/// Converts mixed stops to their displayed colors. If the overlap stops exceed the budget,
/// keeps only the original stops and their midpoints, and sets the flag.
fn mixed_ink_ramp(doc: &Document, g: &Gradient, most: usize) -> (Gradient, bool) {
    let mut whole = g.clone();
    whole.sort();
    let added = stops_with_ink_overlap(doc, &whole, most.saturating_sub(whole.stops.len()));
    let left_out = added.is_none();
    if let Some(stops) = added {
        whole.stops = stops;
    }
    for stop in &mut whole.stops {
        if mixes_inks(doc, stop) {
            stop.set_color(stop.color, None);
        }
    }
    (whole, left_out)
}

/// Adds the overlap stops to a sorted gradient, stopping at the first segment that exceeds the remaining room.
fn stops_with_ink_overlap(doc: &Document, g: &Gradient, mut room: usize) -> Option<Vec<GradientStop>> {
    let mut stops = Vec::with_capacity(g.stops.len());
    let midpoints = g.painted_midpoints();
    for (i, s) in g.stops.iter().enumerate() {
        let mut stop = s.clone();
        let next = g.stops.get(i + 1).filter(|next| mixes_inks(doc, s) || mixes_inks(doc, next));
        let pair = next.map(|next| vec![s.clone(), next.clone()]);
        let shown = pair.and_then(|pair| shown_gradient(doc, &Gradient { method: g.method, midpoints, ..Gradient::new(g.kind, pair) }));
        let between = match shown.as_ref().map(|shown| shown.stops.as_slice()) {
            Some([first, between @ .., _]) => {
                if between.len() > room {
                    return None;
                }
                stop.midpoint = first.midpoint;
                between
            }
            _ => &[],
        };
        room -= between.len();
        stops.push(stop);
        stops.extend_from_slice(between);
    }
    Some(stops)
}

/// The pixels an image's part keeps past the edge of the region that shows it, on each side: as
/// many as smoothing reads from beside a pixel, and one more.
const WINDOW_MARGIN: f64 = 2.0;

/// The part of an image of `w` × `h` pixels, which `to_doc` places in the document, that regions
/// `clips` (each in the document, the image cut to all of them) show, with [`WINDOW_MARGIN`] pixels
/// more on each side: `[x0, y0, x1, y1]`, in pixels from the top left. One pixel of the image, the
/// nearest to where the regions are, when they show none of it. `None` when that part has half the
/// image's pixels or more, or when `to_doc` can't be undone; the whole image is written then.
pub fn image_window(clips: &[kurbo::BezPath], to_doc: Affine, (w, h): (u32, u32)) -> Option<[u32; 4]> {
    if clips.is_empty() || w == 0 || h == 0 || !to_doc.is_finite() || to_doc.determinant().abs() < 1e-12 {
        return None;
    }
    let to_pixels = to_doc.inverse();
    let (mut x0, mut y0, mut x1, mut y1) = (0.0, 0.0, f64::from(w), f64::from(h));
    for clip in clips {
        let b = (to_pixels * clip.clone()).bounding_box();
        if !b.is_finite() {
            return None;
        }
        x0 = f64::max(x0, b.x0.floor() - WINDOW_MARGIN);
        y0 = f64::max(y0, b.y0.floor() - WINDOW_MARGIN);
        x1 = f64::min(x1, b.x1.ceil() + WINDOW_MARGIN);
        y1 = f64::min(y1, b.y1.ceil() + WINDOW_MARGIN);
    }
    if x0 >= x1 || y0 >= y1 {
        let (x, y) = ((x0 as u32).min(w - 1), (y0 as u32).min(h - 1));
        return Some([x, y, x + 1, y + 1]);
    }
    if 2.0 * (x1 - x0) * (y1 - y0) >= f64::from(w) * f64::from(h) {
        return None;
    }
    Some([x0 as u32, y0 as u32, x1 as u32, y1 as u32])
}

/// The rows `y0..y1` and columns `x0..x1` (`window`) of `samples`, `w` pixels a row of `channels`
/// bytes each, rows from the top.
pub fn window_samples(samples: &[u8], w: u32, channels: usize, [x0, y0, x1, y1]: [u32; 4]) -> Vec<u8> {
    let row = w as usize * channels;
    let (from, to) = (x0 as usize * channels, x1 as usize * channels);
    let mut out = Vec::with_capacity((y1 - y0) as usize * (to - from));
    for y in y0 as usize..y1 as usize {
        if let Some(part) = samples.get(y * row + from..y * row + to) {
            out.extend_from_slice(part);
        }
    }
    out
}

/// The most lengths in a dash list the AI reader can hold: longer lists can make it reject the entire
/// file (#10476).
pub const DASH_LIST: usize = 6;

/// The shortest equivalent dash list the AI reader can hold ([`DASH_LIST`]).
pub fn dash_pattern(pattern: &[f64]) -> Option<&[f64]> {
    vectorcraft_effects::DashPen::shortest_list(pattern, DASH_LIST)
}

/// The dash list `dash` is written as. Dashes aligned to corners fit a whole number of the list
/// between them, so a shorter list that repeats alike would draw otherwise: theirs is held as it is
/// or not at all.
pub fn written_dashes(dash: &vectorcraft_doc::Dash) -> Option<&[f64]> {
    let count = dash.pattern.len();
    if dash.align_corners { matches!(count, 1..=4 | 6).then_some(&dash.pattern[..]) } else { dash_pattern(&dash.pattern) }
}

/// Invalid or empty dashes already draw solid; valid dashes need an exact short representation.
pub fn dash_fits(st: &StrokeLayer) -> bool {
    st.dash.as_ref().filter(|d| d.is_dashed()).is_none_or(|d| dash_pattern(&d.pattern).is_some())
}

/// `[a b c d tx ty]`, each number to ten decimals ([`ps::num`] writes four).
pub fn matrix(m: Affine) -> String {
    let n: Vec<String> = m.as_coeffs().iter().map(|v| precise(*v)).collect();
    format!("[{}]", n.join(" "))
}

/// `v` rounded to ten decimals, without trailing zeros (0 when not finite).
pub fn precise(v: f64) -> String {
    let r = (v * 1e10).round() / 1e10;
    if !r.is_finite() {
        return if v.is_finite() { format!("{}", v + 0.0) } else { "0".into() };
    }
    format!("{}", r + 0.0)
}

/// The operator that paints fills (with `stroke`, strokes) with the pattern defined as `name`, placed by `m` (the
/// pattern's space, y up from the lower left corner of its tile → art space): `(name) 0 0 1 1 0 0 0 0 0 [matrix] p`,
/// `P` for strokes (§5.4).
pub fn pattern_paint(name: &str, m: Affine, stroke: bool) -> String {
    format!("{} 0 0 1 1 0 0 0 0 0 {} {}\n", ps::bytes(name.as_bytes()), matrix(m), if stroke { 'P' } else { 'p' })
}

/// A pattern's space with y up from the lower left corner of its tile, `height` high, → the same
/// space with y down from the tile's upper left corner, and back: it is its own inverse.
pub fn tile_flip(height: f64) -> Affine {
    Affine::translate((0.0, height)) * Affine::FLIP_Y
}

/// Can the pattern placement `xf` be inverted: are its numbers and its determinant finite, and is the
/// determinant not too small?
pub(crate) fn pattern_inverts(xf: Affine) -> bool {
    let det = xf.determinant();
    xf.is_finite() && det.is_finite() && det.abs() >= 1e-12
}

/// Does the pattern placement `xf` flatten the tile to a line or a point, so that the pattern paints
/// nothing? Files have such a matrix (`[0 0 0 0 x y]`) for a pattern whose scale was never set, and
/// the canvas draws nothing for it.
pub(crate) fn pattern_paints_nothing(xf: Affine) -> bool {
    xf.is_finite() && xf.determinant() == 0.0
}

/// `placed`, the pattern placement `xf` carried into another space, still flat when `xf` is. Rounding
/// can turn a flat placement into a thin sliver that paints, as it is carried or as it is written:
/// it then becomes a point at its origin. The `placed` of an `xf` that is not flat is unchanged,
/// however thin: its pattern paints.
pub fn keep_flat(xf: Affine, placed: Affine) -> Affine {
    let stays = pattern_paints_nothing(placed) && pattern_paints_nothing(matrix_as_written(placed));
    if !pattern_paints_nothing(xf) || !placed.is_finite() || stays {
        return placed;
    }
    let [.., x, y] = placed.as_coeffs();
    Affine::new([0.0, 0.0, 0.0, 0.0, x, y])
}

/// [`keep_flat`] for a placement read from a file, whose decimal numbers can be flat where the numbers
/// read from them are not. A `placed` that can't be inverted, and whose determinant is only what
/// rounding leaves of its two products, is flat too.
pub(crate) fn keep_read_flat(xf: Affine, placed: Affine) -> Affine {
    let [a, b, c, d, x, y] = placed.as_coeffs();
    let products = (a * d).abs() + (b * c).abs();
    let rounded = products.is_finite() && placed.determinant().abs() <= 8.0 * f64::EPSILON * products;
    let flat = placed.is_finite() && !pattern_inverts(placed) && rounded;
    keep_flat(if flat { Affine::new([0.0, 0.0, 0.0, 0.0, x, y]) } else { xf }, placed)
}

/// The matrix that writes a pattern placed by `xf`, in art drawn through `to_art`, from a tile
/// `height` high with y up ([`tile_flip`]). A flat `xf` is written flat. `None` for a matrix that is
/// not finite, and for an `xf` that paints and whose matrix can't be inverted once it is written.
pub fn written_placement(xf: Affine, to_art: Affine, height: f64) -> Option<Affine> {
    // Flattened before the flip, which would move a point's origin to the tile's other corner.
    let m = keep_flat(xf, to_art * xf) * tile_flip(height);
    let reads_back = if pattern_paints_nothing(xf) { written_places(m) } else { written_inverts(m) };
    reads_back.then_some(m)
}

/// `m` with its numbers as they are written ([`matrix`]).
fn matrix_as_written(m: Affine) -> Affine {
    Affine::new(m.as_coeffs().map(|v| (v * 1e10).round() / 1e10))
}

/// Can `m`, which places a pattern swatch, still be inverted once it is written ([`matrix`])? Not
/// where rounding widens or mirrors a nearly flat matrix: the written one has to cover from half to
/// twice the area.
pub fn written_inverts(m: Affine) -> bool {
    let written = matrix_as_written(m);
    pattern_inverts(written) && (0.5..=2.0).contains(&(written.determinant() / m.determinant()))
}

/// Does a fill or stroke whose pattern is placed by `m` read back as it is once `m` is written
/// ([`matrix`]): can the written matrix be inverted, or do both paint nothing? A matrix that only
/// its rounding flattens does not: its pattern paints.
fn written_places(m: Affine) -> bool {
    written_inverts(m) || (pattern_paints_nothing(m) && pattern_paints_nothing(matrix_as_written(m)))
}

/// A plain AI stroke, including the reader's dash-list limit. Other strokes use filled outlines.
pub fn plain_stroke(st: &StrokeLayer) -> bool {
    vectorcraft_effects::stroke::is_plain(st) && dash_fits(st)
}

/// The stroke's width, cap, join, miter limit and dashes: `w J j M d`. Callers check
/// [`dash_fits`] first; irreducible longer patterns belong in their outline fallback. Where the
/// alignment to corners isn't written, a list too long for it is written shortened.
pub fn line_style(s: &mut String, st: &StrokeLayer) {
    let cap = match st.cap {
        LineCap::Butt => ps::LineCap::Butt,
        LineCap::Round => ps::LineCap::Round,
        LineCap::Square => ps::LineCap::Square,
    };
    let join = match st.join {
        LineJoin::Miter => ps::LineJoin::Miter,
        LineJoin::Round => ps::LineJoin::Round,
        LineJoin::Bevel => ps::LineJoin::Bevel,
    };
    let list = |d| written_dashes(d).or_else(|| dash_pattern(&d.pattern));
    let dash = st.dash.as_ref().filter(|d| d.is_dashed()).and_then(|d| list(d).map(|p| (p, d.offset)));
    ps::push_line_style(s, st.width, cap, join, st.miter_limit, dash);
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::Dash;

    /// A placement that flattens its pattern is written and stays flat in another space, and one that
    /// only the written digits flatten is not written. A swatch's has to be invertible.
    #[test]
    fn a_flat_pattern_placement_is_written_and_a_rounded_one_is_not() {
        let (point, line) = (Affine::new([0.0, 0.0, 0.0, 0.0, 5.0, 6.0]), Affine::new([0.3, 0.7, 0.6, 1.4, 5.0, 6.0]));
        // Turned by 0.1, the determinant of the long one is rounded past the least that inverts.
        let long = Affine::new([100.0, 200.0, 300.0, 600.0, 5.0, 6.0]);
        for flat in [point, line, long] {
            for space in [Affine::IDENTITY, Affine::rotate(0.1), Affine::rotate(0.5), Affine::scale(1.0 / 3.0)] {
                let placed = keep_flat(flat, space * flat);
                assert!(pattern_paints_nothing(placed) && written_places(placed) && !written_inverts(placed), "{flat:?} in {space:?}: {placed:?}");
            }
        }
        // One that paints isn't flattened, and one out of range stays out of range.
        let thin = Affine::scale_non_uniform(1.0, 1e-13);
        let anisotropic = Affine::scale_non_uniform(1e7, 1e-7);
        let nearly_collinear = Affine::new([1e6, 1e6, 1e6, 1000000.000000001, 0.0, 0.0]);
        for paints in [thin, anisotropic, nearly_collinear] {
            assert_eq!(keep_flat(paints, paints), paints);
            assert_eq!(keep_read_flat(paints, paints), paints);
        }
        assert!(!written_places(thin));
        // One that is flat but for its last digit is flat when a file gives it, and paints otherwise.
        let last_digit = Affine::new([1.0, 1.0, 1.0, 1.0 + f64::EPSILON, 5.0, 6.0]);
        assert_eq!(keep_read_flat(last_digit, last_digit), point);
        assert_eq!(keep_flat(last_digit, last_digit), last_digit);
        for space in [Affine::IDENTITY, Affine::rotate(0.1), Affine::rotate(0.5), Affine::scale(1.0 / 3.0)] {
            assert_eq!(written_placement(last_digit, space, 10.0), None, "{space:?}");
            assert!(written_placement(line, space, 10.0).is_some_and(pattern_paints_nothing), "{space:?}");
        }
        // GUARDS: the written digits of this one can be inverted, so it was written, mirrored.
        let widened = Affine::new([1.0, 3.0, 1.0 / 3.0, 1.0 - f64::EPSILON / 2.0, 5.0, 6.0]);
        assert!(widened.determinant() < 0.0 && matrix_as_written(widened).determinant() > 1e-12);
        assert_eq!(written_placement(widened, Affine::IDENTITY, 10.0), None);
        // A small one keeps its shape, and is written though it only inverts once it is rounded.
        let small = Affine::scale(9.9999e-7);
        assert!(!pattern_inverts(small) && written_inverts(small));
        assert!(!written_places(keep_flat(point, Affine::translate((f64::INFINITY, 0.0)) * point)));
        assert!(written_places(Affine::scale(1e-5)) && written_inverts(Affine::scale(1e-5)));
    }

    /// Objects that share a gradient whose stops mix inks take the ramp converted for the first,
    /// and the ramps kept for them have no more stops than the cache holds.
    #[test]
    fn mixed_ink_ramps_are_reused_and_cached_within_the_stop_limit() {
        let mut doc = Document::new(20.0, 20.0);
        let ink = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        doc.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: Paint::solid(ink), global: true, spot: true });
        let mut ramp = Gradient::default();
        ramp.stops[0].swatch = Some("Ink".into());
        ramp.stops[0].plates = Some([0.3, 0.0, 0.0, 0.0]);
        let second_ramp = ramp.clone();
        let mut cache = MixedInkRamps::default();
        let (converted, left_out) = cache.get(&doc, &ramp).unwrap();
        assert!(!left_out);
        assert!(converted.stops[0].swatch.is_none());

        // Mark the stored result so the second use can distinguish it from a fresh conversion.
        let stored = &mut cache.ramps.get_mut(&(gradient_key(&ramp), std::ptr::from_ref(&doc))).unwrap()[0];
        stored.left_out = true;
        assert_eq!(cache.get(&doc, &second_ramp), Some((converted.clone(), true)));

        let small_count = ramp.stops.len() + converted.stops.len();
        assert_eq!(cache.stop_count, small_count);

        let mut full_ramp = ramp.clone();
        let plain_stop = ramp.stops[1].clone();
        full_ramp.stops.resize(MAX_CACHED_MIXED_INK_STOPS / 2, plain_stop.clone());
        cache.get(&doc, &full_ramp).unwrap();
        assert_eq!(cache.stop_count, MAX_CACHED_MIXED_INK_STOPS);

        assert_eq!(cache.get(&doc, &ramp), Some((converted, false)));
        assert_eq!(cache.stop_count, small_count);
        assert_eq!(cache.ramps.len(), 1);
        assert!(cache.ramps.contains_key(&(gradient_key(&ramp), std::ptr::from_ref(&doc))));

        full_ramp.stops.push(plain_stop);
        let (converted, _) = cache.get(&doc, &full_ramp).unwrap();
        assert!(converted.stops[0].swatch.is_none());
        assert_eq!(cache.stop_count, 0);
        assert!(cache.ramps.is_empty());
    }

    /// A list aligned to corners is held at its own length of up to four or of six entries, and a longer
    /// one that repeats still fits a line style that has no alignment. Other lists are shortened.
    #[test]
    fn aligned_dash_lists_keep_their_length() {
        let twice = [3.0, 2.0, 3.0, 2.0];
        let dash = |pattern: &[f64], align_corners| Dash { pattern: pattern.to_vec(), offset: 0.0, align_corners };
        assert_eq!(written_dashes(&dash(&twice, true)), Some(&twice[..]));
        assert_eq!(written_dashes(&dash(&twice, false)), Some(&twice[..2]));
        assert_eq!(written_dashes(&dash(&twice.repeat(2), false)), Some(&twice[..2]));
        assert_eq!(written_dashes(&dash(&twice.repeat(2), true)), None);
        assert_eq!(written_dashes(&dash(&[1.0, 2.0, 3.0, 4.0, 5.0], true)), None);

        let solid = vectorcraft_color::Paint::solid(Color::BLACK);
        let stroke = |align| StrokeLayer { dash: Some(dash(&twice.repeat(2), align)), ..StrokeLayer::new(solid.clone(), 1.0) };
        assert!(dash_fits(&stroke(true)));
        let line = |align| {
            let mut s = String::new();
            line_style(&mut s, &stroke(align));
            s
        };
        assert_eq!(line(true), line(false));
    }
}
