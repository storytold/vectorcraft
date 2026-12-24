//! The size of live type in a Type 3 font. A Type 3 font's glyph space is any scale its FontMatrix
//! gives (ISO 32000-1 §9.6.5), and nothing in the file says how tall its em is: a bitmap font shown
//! at `58 Tf` can draw letters 7 pt high. So the letters the font draws are measured, in text
//! space, against the same letters of the face the type is set in, and the type takes the size at
//! which that face draws them as large (#14326).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft::pdf::interpret::font::Glyph;
use craft::pdf::interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, LumaData, Paint, PathDrawMode,
    SoftMask,
};
use craft::pdf::syntax::content::TypedIter;
use craft::pdf::syntax::xref::XRef;
use kurbo::{Affine, BezPath, Point, Rect, Shape};
use vectorcraft_text::{FontDb, FontFace};

use super::cid::{FontInfo, comparable};
use crate::import_scan::{FontNames, Scan, hash128};

/// The most letters and digits, and the most other characters, read per font.
const MAX_READ: [usize; 2] = [64, 16];
/// The most glyphs read per document. Fonts past it keep the text's size.
const MAX_READ_IN_ALL: usize = 20_000;
/// The most pixels of a bitmap glyph read to find its ink; a larger one counts whole.
const MAX_GLYPH_PIXELS: u64 = 1 << 20;
/// Letters this much smaller or larger than the face's are another design (a small x-height, small
/// capitals for lowercase), not another scale: the font's em is the text space's unit, as in
/// other fonts.
const SAME_EM: std::ops::RangeInclusive<f64> = 0.6..=1.7;

/// The Type 3 fonts measured so far, by their cache key.
#[derive(Default)]
pub(super) struct Type3Sizes {
    /// The box each character's glyph draws, in thousandths of a text space unit.
    drawn: HashMap<u128, Vec<(char, Rect)>>,
    /// Ems of the face per text space unit ([`scale`]).
    scales: HashMap<u128, f64>,
    /// How many glyphs were read.
    read: usize,
}

impl Type3Sizes {
    /// Measure the glyphs of the Type 3 fonts `scan`'s page selects that can be live type
    /// (`fonts`: those that set no colors of their own).
    pub(super) fn measure<'p>(&mut self, scan: &mut Scan<'p>, fonts: &FontNames, xref: &'p XRef, settings: &InterpreterSettings) {
        let mut selected: Vec<_> = std::mem::take(&mut scan.type3_selections)
            .into_iter()
            .filter(|(key, (select, _))| {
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
        for (key, (mut content, resources)) in selected {
            if self.read >= MAX_READ_IN_ALL {
                return;
            }
            content.extend_from_slice(format!(" <{codes}> Tj ET").as_bytes());
            let mut glyphs = Glyphs::default();
            craft::pdf::interpret::interpret(TypedIter::new(&content), &resources, &mut ctx, &mut glyphs);
            self.read += glyphs.read.iter().sum::<usize>();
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
}

/// How large the glyphs in `drawn` are beside `face`'s: the median over the letters and digits, or
/// over the other characters of a font without any. 1 when nothing can be compared, or when they
/// fit the face at the size the file shows them ([`SAME_EM`]).
fn scale(drawn: &[(char, Rect)], face: &Arc<FontFace>) -> f64 {
    let db = FontDb::global();
    let ratios = |alphanumeric: bool| {
        let chars = || drawn.iter().filter(move |(c, _)| c.is_alphanumeric() == alphanumeric);
        let beside = |face: &FontFace| chars().filter_map(|(c, ink)| beside(*c, *ink, face)).collect::<Vec<f64>>();
        let own = beside(face);
        if !own.is_empty() {
            return own;
        }
        // Letters the face lacks show in a font that has them.
        chars().next().and_then(|(c, _)| db.face_covering(*c)).map(|other| beside(&other)).unwrap_or_default()
    };
    let mut found = ratios(true);
    if found.is_empty() {
        found = ratios(false);
    }
    found.sort_by(f64::total_cmp);
    let middle = found.len() / 2;
    let median = match (found.get(middle), middle.checked_sub(1).and_then(|i| found.get(i))) {
        (Some(high), Some(low)) if found.len().is_multiple_of(2) => (low + high) / 2.0,
        (Some(m), _) => *m,
        (None, _) => 1.0,
    };
    if SAME_EM.contains(&median) { 1.0 } else { median }
}

/// The size of `ink`, `c` drawn in thousandths of a text space unit, beside `face`'s glyph for `c`
/// in an em, along that glyph's longer side.
fn beside(c: char, ink: Rect, face: &FontFace) -> Option<f64> {
    if !face.covers(c) {
        return None;
    }
    let own = FontDb::global().outline(face, face.glyph_for(c)).bounding_box();
    let (drawn, own) = if own.height() >= own.width() { (ink.height(), own.height()) } else { (ink.width(), own.width()) };
    let ratio = drawn / 1000.0 / (own / face.units_per_em());
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

/// Reads the box each glyph of a Type 3 font draws, for the characters they show.
#[derive(Default)]
struct Glyphs {
    drawn: Vec<(char, Rect)>,
    seen: HashSet<u128>,
    /// How many letters and digits, and how many other characters, were read, blank ones included.
    read: [usize; 2],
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
        let Some(c) = comparable(&text, false).filter(|c| !c.is_whitespace() && !c.is_control()) else { return };
        let kind = usize::from(!c.is_alphanumeric());
        if self.read[kind] >= MAX_READ[kind] || !self.seen.insert(hash128(&(t3.cache_key(), c))) {
            return;
        }
        self.read[kind] += 1;
        let mut ink = Ink::default();
        t3.interpret(&mut ink, Affine::IDENTITY, Affine::IDENTITY, paint);
        if let Some(ink) = ink.bounds {
            self.drawn.push((c, ink));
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
}

impl Ink {
    fn add(&mut self, mut r: Rect) {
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

    fn add_path(&mut self, mut path: BezPath, transform: Affine) {
        if !path.elements().is_empty() {
            path.apply_affine(transform);
            self.add(path.bounding_box());
        }
    }
}

impl<'p> Device<'p> for Ink {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'p>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, path: &BezPath, transform: Affine, _: &Paint<'p>, _: &PathDrawMode) {
        self.add_path(path.clone(), transform);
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
        match glyph {
            Glyph::Outline(o) => self.add_path(o.outline(), transform * glyph_transform),
            Glyph::Type3(t3) => t3.interpret(self, transform, glyph_transform, paint),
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
