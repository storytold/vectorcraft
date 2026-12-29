//! The size of live type in a Type 3 font. A Type 3 font's glyph space is any scale its FontMatrix
//! gives (ISO 32000-1 §9.6.5), and nothing in the file says how tall its em is: a bitmap font shown
//! at `58 Tf` can draw letters 7 pt high. So the letters the font draws are measured, in text
//! space, against the same letters of the face the type is set in, and the type takes the size at
//! which that face draws them as large (#14326).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft::pdf::interpret::font::{Glyph, Type3Glyph};
use craft::pdf::interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, LumaData, Paint, PathDrawMode,
    SoftMask, StrokeProps,
};
use craft::pdf::syntax::content::TypedIter;
use craft::pdf::syntax::xref::XRef;
use kurbo::{Affine, BezPath, Point, Rect, Shape, Stroke, StrokeOpts};
use vectorcraft_text::{FontDb, FontFace};

use super::cid::{FontInfo, comparable};
use super::state::Builder;
use crate::TextAs;
use crate::import_scan::{FontNames, Scan};

/// The most letters and digits measured per font.
const MAX_LETTERS: usize = 64;
/// The most glyphs read per document. Fonts past it keep the text's size.
const MAX_READ_IN_ALL: usize = 50_000;
/// The most times glyphs are read per document to tell whether they are over a stroke. The reader counts a
/// glyph in a form as one of the 50,000 things it draws at most in a page's forms, so these leave most of
/// them to the page. Glyphs past it join their line.
const MAX_INKS_READ: usize = 1024;
/// How far a level or upright hairline reaches from its centerline, in points: it is a device's pixel wide.
const HALF_HAIRLINE: f64 = 0.1;
/// The most elements of the outlines of glyphs kept per document. The boxes tell for the others.
const MAX_KEPT_IN_ALL: usize = 1 << 20;
/// The most pixels of a bitmap glyph read to find its ink; a larger one counts whole.
const MAX_GLYPH_PIXELS: u64 = 1 << 20;
/// The most elements, and the largest coordinate, of a path whose stroke is outlined. The stroke of
/// any other reaches half its width around the path.
const MAX_STROKED: (usize, f64) = (4096, 1e9);
/// Letters this much smaller or larger than the face's are another design (a small x-height, small
/// capitals for lowercase), not another scale: the font's em is the text space's unit, as in
/// other fonts.
const SAME_EM: std::ops::RangeInclusive<f64> = 0.6..=1.7;
/// Letters whose advances are within this of the face's are set at the text's own size, however
/// large they draw: a blurred shadow reaches far past its letters.
const SAME_ADVANCE: std::ops::RangeInclusive<f64> = 0.5..=2.0;

/// The Type 3 fonts measured so far, by their cache key.
#[derive(Default)]
pub(super) struct Type3Sizes {
    /// Its letters and digits. Not its other characters: a mathematical font draws brackets and
    /// radicals of many heights at one size.
    drawn: HashMap<u128, Vec<Letter>>,
    /// Ems of the face per text space unit ([`scale`]).
    scales: HashMap<u128, f64>,
    /// What the glyphs read one by one draw ([`Self::ink`]), by their cache key.
    inks: HashMap<u128, Ink>,
    /// How many times glyphs were read for `inks`, and how many elements their outlines have.
    inks_read: usize,
    kept: usize,
    /// How many glyphs were read.
    read: usize,
}

impl Builder<'_> {
    /// Measure the Type 3 fonts of `scan`'s page, unless text opens as outlines.
    pub(super) fn measure_type3<'p>(&mut self, scan: &mut Scan<'p>, xref: &'p XRef, settings: &InterpreterSettings) {
        if self.text_as == TextAs::Text {
            self.type3_sizes.measure(scan, &self.fonts, xref, settings);
        }
    }
}

impl Type3Sizes {
    /// Measure the glyphs of the Type 3 fonts `scan`'s page selects that can be live type
    /// (`fonts`: those that set no colors of their own).
    fn measure<'p>(&mut self, scan: &mut Scan<'p>, fonts: &FontNames, xref: &'p XRef, settings: &InterpreterSettings) {
        let mut selected: Vec<_> = std::mem::take(&mut scan.type3_selections)
            .into_iter()
            .filter(|(key, (select, ..))| {
                !select.is_empty() && !self.drawn.contains_key(key) && fonts.get(key).is_none_or(|f| f.is_type3 && !f.is_colour)
            })
            .collect();
        if selected.is_empty() {
            return;
        }
        // The fonts share the interpreter's budgets, so they are always read in the same order.
        selected.sort_unstable_by_key(|(key, _)| *key);
        let settings = InterpreterSettings { warning_sink: Arc::new(|_| {}), extended_warning_sink: Arc::new(|_| {}), ..settings.clone() };
        let cache = InterpreterCache::new();
        let mut ctx = Context::new(Affine::IDENTITY, Rect::new(0.0, 0.0, 1.0, 1.0), &cache, xref, settings);
        let codes: String = (0..=u8::MAX).map(|code| format!("{code:02X}")).collect();
        for (key, (mut content, resources, count)) in selected {
            if self.read >= MAX_READ_IN_ALL {
                return;
            }
            content.extend_from_slice(format!(" <{codes}> Tj ET").as_bytes());
            let mut glyphs = Glyphs::default();
            craft::pdf::interpret::interpret(TypedIter::new(&content), &resources, &mut ctx, &mut glyphs);
            // Codes without a glyph procedure cost nothing.
            self.read += glyphs.read.min(count);
            self.drawn.insert(key, glyphs.drawn);
        }
    }

    /// The size of font `key`'s type, shown at `size`, in the face of `info`.
    pub(super) fn size(&mut self, key: u128, info: &FontInfo, size: f64) -> f64 {
        let drawn = &self.drawn;
        let scale = self.scales.entry(key).or_insert_with(|| {
            let face = info.face.clone().or_else(|| FontDb::global().face(&info.family, &info.style));
            drawn.get(&key).zip(face).map_or(1.0, |(drawn, face)| scale(drawn, &face))
        });
        size * *scale
    }

    /// Read what glyph `t3` draws in `paint` for [`Self::ink`], at most [`MAX_INKS_READ`] times in all. A
    /// glyph is read once, but one that strokes is each time: its strokes may be as wide as the page's line
    /// width where it is shown. Its box then holds all of them.
    pub(super) fn read_ink<'a>(&mut self, t3: &Type3Glyph<'a>, paint: &Paint<'a>) {
        let key = t3.cache_key();
        let known = self.inks.get(&key);
        if known.is_some_and(|ink| !ink.stroked) || self.inks_read >= MAX_INKS_READ {
            return;
        }
        let before = known.and_then(|ink| ink.bounds);
        self.inks_read += 1;
        let mut ink = Ink::default();
        t3.interpret(&mut ink, Affine::IDENTITY, Affine::IDENTITY, paint);
        let room = MAX_KEPT_IN_ALL.saturating_sub(self.kept);
        ink.outline = ink.outline.filter(|path| !ink.stroked && path.elements().len() <= room);
        self.kept += ink.outline.as_ref().map_or(0, |path| path.elements().len());
        if let Some(before) = before {
            ink.bounds = Some(ink.bounds.map_or(before, |bounds| bounds.union(before)));
        }
        self.inks.insert(key, ink);
    }

    /// What the glyph with cache key `key` draws, which `on_page` maps to the page: the box round it there,
    /// and its outline in glyph space if that is one path. `None` for a glyph that draws nothing or wasn't
    /// [read](Self::read_ink).
    pub(super) fn ink(&self, key: u128, on_page: Affine) -> Option<(Rect, Option<&BezPath>)> {
        let ink = self.inks.get(&key)?;
        let mut bounds = on_page.transform_rect_bbox(ink.bounds?);
        if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
            bounds = bounds.inflate(HALF_HAIRLINE, HALF_HAIRLINE);
        }
        bounds.is_finite().then_some((bounds, ink.outline.as_ref()))
    }

    /// Whether the glyph with cache key `key` may draw something: it does, or it wasn't
    /// [read](Self::read_ink).
    pub(super) fn may_draw(&self, key: u128) -> bool {
        self.inks.get(&key).is_none_or(|ink| ink.bounds.is_some())
    }
}

/// How large the letters in `drawn` are beside `face`'s: the median. 1 when there are none to compare
/// or when they fit the face at the size the file shows them, by the boxes they draw ([`SAME_EM`])
/// or by their advances ([`SAME_ADVANCE`]; the file can leave those out and place each glyph).
fn scale(drawn: &[Letter], face: &Arc<FontFace>) -> f64 {
    // Letters the face lacks show in a font that has them.
    let other = || FontDb::global().face_covering(drawn.first()?.c);
    let own = if drawn.iter().any(|l| face.covers(l.c)) { None } else { other() };
    let face = own.as_ref().unwrap_or(face);
    let beside = |read: fn(&Letter, &FontFace) -> f64| {
        median(drawn.iter().filter(|l| face.covers(l.c)).map(|l| read(l, face)).filter(|r| r.is_finite() && *r > 0.0).collect())
    };
    let Some(ink) = beside(ink_beside).filter(|ink| !SAME_EM.contains(ink)) else { return 1.0 };
    let agrees = |advance: f64| !SAME_ADVANCE.contains(&advance) && (ink > 1.0) == (advance > 1.0);
    if beside(advance_beside).is_none_or(agrees) { ink } else { 1.0 }
}

fn median(mut found: Vec<f64>) -> Option<f64> {
    found.sort_by(f64::total_cmp);
    let middle = found.len() / 2;
    let high = *found.get(middle)?;
    Some(if found.len().is_multiple_of(2) { (high + *found.get(middle.checked_sub(1)?)?) / 2.0 } else { high })
}

/// The size of the box `letter` draws beside that of `face`'s glyph in an em, along that glyph's
/// longer side.
fn ink_beside(letter: &Letter, face: &FontFace) -> f64 {
    let own = FontDb::global().outline(face, face.glyph_for(letter.c)).bounding_box();
    let (drawn, own) = if own.height() >= own.width() { (letter.ink.height(), own.height()) } else { (letter.ink.width(), own.width()) };
    drawn / 1000.0 / (own / face.units_per_em())
}

/// The advance of `letter` beside that of `face`'s glyph in an em.
fn advance_beside(letter: &Letter, face: &FontFace) -> f64 {
    letter.advance / 1000.0 / (face.advance(face.glyph_for(letter.c)) / face.units_per_em())
}

/// A letter or digit a Type 3 font draws, in thousandths of a text space unit.
struct Letter {
    c: char,
    ink: Rect,
    advance: f64,
}

/// Reads the letters and digits a Type 3 font draws.
#[derive(Default)]
struct Glyphs {
    drawn: Vec<Letter>,
    /// The glyphs read: one that several codes show is read once.
    seen: HashSet<u128>,
    /// How many were read, blank ones and codes without a glyph procedure included.
    read: usize,
}

impl<'p> Device<'p> for Glyphs {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'p>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'p>, _: &PathDrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'p>>, _: BlendMode) {}
    fn draw_glyph(&mut self, glyph: &Glyph<'p>, _: Affine, _: Affine, paint: &Paint<'p>, _: &GlyphDrawMode) {
        let Glyph::Type3(t3) = glyph else { return };
        let text = match t3.as_unicode() {
            Some(craft::pdf::interpret::hayro_cmap::BfString::Char(c)) => c.to_string(),
            Some(craft::pdf::interpret::hayro_cmap::BfString::String(s)) => s,
            None => return,
        };
        let Some(c) = comparable(&text, false).filter(|c| c.is_alphanumeric()) else { return };
        if self.drawn.len() >= MAX_LETTERS || !self.seen.insert(t3.cache_key()) {
            return;
        }
        self.read += 1;
        let mut ink = Ink::default();
        t3.interpret(&mut ink, Affine::IDENTITY, Affine::IDENTITY, paint);
        // One that hangs from the baseline is no letter, whatever its map says: TeX's extension font
        // draws its radicals and sums so, at the codes of letters.
        if let Some(ink) = ink.bounds.filter(|ink| ink.y1 > ink.height() * 0.1) {
            self.drawn.push(Letter { c, ink, advance: t3.advance_width().map_or(0.0, |w| f64::from(w).abs()) });
        }
    }
    fn draw_image(&mut self, _: Image<'p, '_>, _: Affine) {}
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// The box of what a glyph procedure draws, within its clips.
#[derive(Default)]
struct Ink {
    bounds: Option<Rect>,
    clips: Vec<Rect>,
    /// What it draws, if that is one path in no clip.
    outline: Option<BezPath>,
    /// It strokes something.
    stroked: bool,
}

impl Ink {
    fn add(&mut self, mut r: Rect) {
        self.outline = None;
        if let Some(clip) = self.clips.last() {
            if r.x0 > clip.x1 || r.x1 < clip.x0 || r.y0 > clip.y1 || r.y1 < clip.y0 {
                return;
            }
            r = r.intersect(*clip);
        }
        if r.is_finite() {
            self.bounds = Some(self.bounds.map_or(r, |b| b.union(r)));
        }
    }

    /// The outline of stroke `p` along `path`, which are in the space that `transform` maps from. A
    /// hairline (width 0) is as wide as a device's pixel, whatever the scale, so it counts as its
    /// centerline, and dashes as the whole line.
    fn add_stroke(&mut self, path: BezPath, transform: Affine, p: &StrokeProps) {
        self.stroked = true;
        let width = f64::from(p.line_width);
        if width <= 0.0 {
            return self.add_path(path, transform);
        }
        let style = Stroke::new(width).with_join(p.line_join).with_caps(p.line_cap).with_miter_limit(f64::from(p.miter_limit));
        let area = path.bounding_box();
        let reach = area.inflate(width / 2.0, width / 2.0);
        let (elements, largest) = MAX_STROKED;
        let fits = [reach.x0, reach.y0, reach.x1, reach.y1].iter().all(|v| v.abs() <= largest);
        if path.elements().len() > elements || !fits {
            return self.add(transform.transform_rect_bbox(reach));
        }
        let tolerance = (area.size().max_side() + width) * 1e-4;
        self.add_path(kurbo::stroke(path, &style, &StrokeOpts::default(), tolerance), transform);
    }

    fn add_path(&mut self, mut path: BezPath, transform: Affine) {
        if !path.elements().is_empty() {
            path.apply_affine(transform);
            let alone = self.bounds.is_none() && self.clips.is_empty();
            self.add(path.bounding_box());
            self.outline = Some(path).filter(|_| alone);
        }
    }
}

impl<'p> Device<'p> for Ink {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'p>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, path: &BezPath, transform: Affine, _: &Paint<'p>, mode: &PathDrawMode) {
        match mode {
            PathDrawMode::Fill(_) => self.add_path(path.clone(), transform),
            PathDrawMode::Stroke(p) => self.add_stroke(path.clone(), transform, p),
        }
    }
    fn push_clip_path(&mut self, clip: &ClipPath) {
        let area = clip.path.bounding_box();
        self.clips.push(self.clips.last().map_or(area, |outer| outer.intersect(area)));
    }
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'p>>, _: BlendMode) {}
    fn draw_glyph(&mut self, glyph: &Glyph<'p>, transform: Affine, glyph_transform: Affine, paint: &Paint<'p>, mode: &GlyphDrawMode) {
        if matches!(mode, GlyphDrawMode::Clip | GlyphDrawMode::Invisible) {
            return;
        }
        match (glyph, mode) {
            // The width of a stroke is in the space the text is shown in, not the glyph's.
            (Glyph::Outline(o), GlyphDrawMode::Stroke(p)) => self.add_stroke(glyph_transform * o.outline(), transform, p),
            (Glyph::Outline(o), _) => self.add_path(o.outline(), transform * glyph_transform),
            (Glyph::Type3(t3), _) => t3.interpret(self, transform, glyph_transform, paint),
        }
    }
    fn draw_image(&mut self, image: Image<'p, '_>, transform: Affine) {
        // A glyph that takes the text's color draws its images as stencil masks.
        let Image::Stencil(s) = image else { return };
        let (w, h) = (s.width(), s.height());
        if u64::from(w) * u64::from(h) > MAX_GLYPH_PIXELS {
            self.add(transform.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(w), f64::from(h))));
            return;
        }
        s.with_stencil(
            |luma, _| {
                if let Some(ink) = painted(&luma) {
                    let (sx, sy) = luma.scale_factors;
                    self.add((transform * Affine::scale_non_uniform(f64::from(sx), f64::from(sy))).transform_rect_bbox(ink));
                }
            },
            None,
        );
    }
    fn pop_clip_path(&mut self) {
        self.clips.pop();
    }
    fn pop_transparency_group(&mut self) {}
}

/// The box of the pixels `luma` paints: a bitmap glyph can have blank rows and columns around it.
fn painted(luma: &LumaData) -> Option<Rect> {
    let width = usize::try_from(luma.width).ok().filter(|w| *w > 0)?;
    let mut ink: Option<Rect> = None;
    for (y, row) in luma.data.chunks_exact(width).enumerate() {
        let on = |a: &u8| *a > u8::MAX / 2;
        if let (Some(x0), Some(x1)) = (row.iter().position(on), row.iter().rposition(on)) {
            let r = Rect::from_points(Point::new(x0 as f64, y as f64), Point::new(x1 as f64 + 1.0, y as f64 + 1.0));
            ink = Some(ink.map_or(r, |b| b.union(r)));
        }
    }
    ink
}
