//! Operators the legacy `.ai` writer and the editing data writer (`legacy_ai` and `ai_editing` of
//! `vectorcraft-eps`) both write: path points, guides and line style (Adobe Illustrator File
//! Format Specification, version 7.0, §5.3, §5.4 and §6), and the colors they write in place of
//! the paint they can't hold.

use craft_geom::{Affine, Anchor, AnchorKind, PathData, Point, Shape, SubPath};
use vectorcraft_color::{Color, Gradient, Paint};
use vectorcraft_doc::{ColorMode, Document, LAYER_COLORS, LayerColor, LineCap, LineJoin, StrokeLayer};

use crate::ps;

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
    let sw = doc.swatch(name).filter(|s| s.global || s.spot)?;
    let Paint::Solid { color, swatch: None, .. } = sw.paint else { return None };
    Some((color, sw.spot))
}

/// `color` of an object of `doc`, linked to the swatch and tint `link`, in the document's color model
/// ([`in_mode`]), as the reader reads it back from the editing data. In a CMYK document it reads a
/// color linked to a global or spot swatch of an RGB color as a tint of that color's CMYK equivalent;
/// a link to another such swatch keeps its color.
pub fn linked_in_mode(doc: &Document, color: Color, link: Option<(&str, f32)>) -> Color {
    if doc.color_mode != ColorMode::Cmyk {
        return color;
    }
    match link.and_then(|(name, tint)| Some((full_color(doc, name)?.0, tint))) {
        Some((full @ Color::Rgb { .. }, tint)) => in_mode(full, doc.color_mode).tinted(tint),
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

/// Does a pattern placed by `m` still place once `m` is written ([`matrix`]), as the
/// reader takes it: are its numbers finite and can it be inverted?
pub fn written_places(m: Affine) -> bool {
    let written = Affine::new(m.as_coeffs().map(|v| (v * 1e10).round() / 1e10));
    let det = written.determinant();
    written.as_coeffs().iter().all(|v| v.is_finite()) && det.is_finite() && det.abs() >= 1e-12
}

/// A plain AI stroke, including the reader's dash-list limit. Other strokes use filled outlines.
pub fn plain_stroke(st: &StrokeLayer) -> bool {
    vectorcraft_effects::stroke::is_plain(st) && dash_fits(st)
}

/// The stroke's width, cap, join, miter limit and dashes: `w J j M d`. Callers check
/// [`dash_fits`] first; irreducible longer patterns belong in their outline fallback.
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
    let dash = st.dash.as_ref().filter(|d| d.is_dashed()).and_then(|d| dash_pattern(&d.pattern).map(|p| (p, d.offset)));
    ps::push_line_style(s, st.width, cap, join, st.miter_limit, dash);
}
