//! The metrics for vertical lines that an import takes from its fonts.

use crate::font_export::{Letters, VerticalGlyphMetrics, VerticalWriting};
use craft_geom::BezPath;
use std::collections::BTreeMap;

/// The bearings, and the origins of a whole font, that a drawing can save.
const UNITS: std::ops::RangeInclusive<f64> = -16000. ..=16000.;

/// The advance down the line and the height of the origin above the baseline, in the units of the caller.
#[derive(Clone, Copy)]
pub(super) struct Vertical {
    pub advance: f64,
    pub origin: f64,
}

/// The vertical metrics of the characters of an import, at 1,000 units per em.
#[derive(Default)]
pub(super) struct Import {
    glyphs: Vec<Glyph>,
    /// The line gap and the advance of the space in the first font with vertical metrics.
    lines: Option<(i16, Option<u16>)>,
}

struct Glyph {
    character: char,
    /// The horizontal advance.
    width: u16,
    advance: u16,
    origin: i16,
    /// The top of the outline above the baseline, or None until its recipe is assembled.
    top: Option<i16>,
}

impl Import {
    /// Adds the metrics of `character` with horizontal advance `width`. A recipe supplies its outline later.
    pub(super) fn add(&mut self, character: char, width: u16, metrics: Vertical, path: Option<&BezPath>) -> Result<(), String> {
        // An export measures the bearing from the same top.
        let top = path.map(crate::font_formats::cubic_bounds).transpose()?.map(|bounds| bounds.y_max);
        let (advance, origin) = (metrics.advance.round(), metrics.origin.round());
        let origins = f64::from(i16::MIN)..=f64::from(i16::MAX);
        if !(0. ..=16000.).contains(&advance) || !origins.contains(&origin) {
            return Err("The imported glyph exceeds the editor's coordinate limit.".into());
        }
        self.glyphs.push(Glyph { character, width, advance: advance as u16, origin: origin as i16, top });
        Ok(())
    }

    /// Sets the line gap and the advance of the space.
    pub(super) fn set_lines(&mut self, line_gap: f64, space: Option<f64>) -> Result<(), String> {
        let (line_gap, space) = (line_gap.round(), space.map(f64::round));
        if !(f64::from(VerticalWriting::MIN_LINE_GAP)..=16000.).contains(&line_gap) || space.is_some_and(|space| !(0. ..=16000.).contains(&space)) {
            return Err("The vertical line gap or space advance of the font exceeds the editor's limit.".into());
        }
        self.lines = Some((line_gap as i16, space.map(|space| space as u16)));
        Ok(())
    }

    /// Whether any vertical metrics need an outline built from a recipe.
    pub(super) fn has_composed_glyphs(&self) -> bool {
        self.glyphs.iter().any(|glyph| glyph.top.is_none())
    }

    /// The settings of a drawing with this `baseline`. The most common advance and origin are those of the font, and every
    /// other character has its own. Without vertical metrics they are the default.
    pub(super) fn settings(self, baseline: u16, composed: Option<&Letters>) -> Result<VerticalWriting, (char, String)> {
        if self.glyphs.is_empty() {
            return Ok(VerticalWriting::default());
        }
        let default = VerticalWriting::default().advance;
        let advance = most_common(self.glyphs.iter().filter(|glyph| glyph.width > 0 && glyph.advance > 0).map(|glyph| glyph.advance));
        let advance = advance.unwrap_or(default);
        let origins = self.glyphs.iter().map(|glyph| glyph.origin).filter(|&origin| UNITS.contains(&f64::from(origin)));
        let origin = most_common(origins).unwrap_or(baseline as i16);
        let own = |glyph: &Glyph| (glyph.advance, glyph.origin) != (if glyph.width == 0 { 0 } else { advance }, origin);
        let mut glyph_metrics = BTreeMap::new();
        for glyph in self.glyphs.iter().filter(|glyph| own(glyph)) {
            let ch = glyph.character;
            let error = |reason: &str| (ch, format!("{reason}\n{ch}"));
            let top = match glyph.top {
                Some(top) => top,
                None => {
                    let (path, _) =
                        composed.and_then(|letters| letters.get(&ch)).ok_or_else(|| error("Draw the glyph before setting vertical metrics."))?;
                    crate::font_formats::cubic_bounds(path).map_err(|reason| error(&reason))?.y_max
                }
            };
            let top_bearing = i32::from(glyph.origin) - i32::from(top);
            if !UNITS.contains(&f64::from(top_bearing)) {
                return Err(error("The imported glyph exceeds the editor's coordinate limit."));
            }
            glyph_metrics.insert(ch, VerticalGlyphMetrics { advance: glyph.advance, top_bearing: top_bearing as i16 });
        }
        let (line_gap, space) = self.lines.unwrap_or_default();
        Ok(VerticalWriting {
            enabled: true,
            advance,
            origin: (origin != baseline as i16).then_some(origin),
            line_gap,
            space_advance: space.filter(|&space| space != advance),
            glyph_metrics,
            ..VerticalWriting::default()
        })
    }
}

/// The value that occurs most often, and the smallest of those that occur as often.
fn most_common<T: Ord + Copy>(values: impl Iterator<Item = T>) -> Option<T> {
    let mut counts = BTreeMap::new();
    for value in values {
        *counts.entry(value).or_insert(0_usize) += 1;
    }
    counts.into_iter().rev().max_by_key(|&(_, count)| count).map(|(value, _)| value)
}

#[cfg(test)]
mod tests {
    use super::super::{Font, draw_one, face, source};
    use super::*;
    use crate::font_export::{Features, KEY, Letters, export_saved};
    use crate::font_formats::export;
    use craft_geom::{Rect, Shape as _};
    use vectorcraft_doc::Document;

    fn settings() -> VerticalWriting {
        let own = |advance, top_bearing| VerticalGlyphMetrics { advance, top_bearing };
        VerticalWriting {
            enabled: true,
            advance: 1100,
            origin: Some(850),
            line_gap: 120,
            space_advance: Some(400),
            glyph_metrics: [('C', own(1300, -40))].into(),
            ..Default::default()
        }
    }

    /// A block from the baseline to `top`, or from 100 below `top` when it is under the baseline.
    fn block(top: f64) -> BezPath {
        Rect::new(50., if top > 0. { 0. } else { top - 100. }, 450., top).to_path(0.1)
    }

    /// A font whose letters `A`, `B` and `C` have different tops.
    fn font(vertical_writing: VerticalWriting, format: &str) -> Result<Vec<u8>, String> {
        let mut letters = Letters::from([('A', (block(700.), 500)), ('B', (block(500.), 500)), ('C', (block(900.), 500))]);
        Features { vertical_writing, ..Default::default() }.apply(&mut letters)?;
        export(&letters, "Vertical", "", format)
    }

    fn import(bytes: &[u8], characters: &str) -> Result<Document, String> {
        if let Some(read) = source::from_archive(bytes) {
            return draw_one(&Font::Source(&read?.font), characters, &[]);
        }
        let decoded = face::decoded(bytes)?;
        let face = face::Face::new(decoded.as_deref().unwrap_or(bytes), None)?;
        draw_one(&Font::Face(Box::new(face)), characters, &[])
    }

    fn saved(doc: &Document) -> Result<VerticalWriting, String> {
        let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|error| error.to_string())?;
        Ok(features.vertical_writing)
    }

    #[test]
    fn a_binary_font_keeps_the_distance_between_vertical_lines() -> Result<(), String> {
        let mut bytes = font(settings(), "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let vhea = face.raw_face().table_records.into_iter().find(|table| table.tag.to_bytes() == *b"vhea").ok_or("Missing vhea")?;
        let start = vhea.offset as usize + 4;
        // The original gap is 120. The first line is 1,420 units wide and the second uses the default 1,000-unit span.
        for (ascender, descender, gap) in [(700_i16, -600_i16, 420), (0, 0, 120)] {
            bytes[start..start + 2].copy_from_slice(&ascender.to_be_bytes());
            bytes[start + 2..start + 4].copy_from_slice(&descender.to_be_bytes());
            assert_eq!(saved(&import(&bytes, "A")?)?.line_gap, gap);
        }
        bytes[start..start + 2].copy_from_slice(&18000_i16.to_be_bytes());
        assert_eq!(import(&bytes, "A").err().as_deref(), Some("The vertical line gap or space advance of the font exceeds the editor's limit."));
        Ok(())
    }

    #[test]
    fn a_true_type_bearing_starts_at_the_stored_top_of_the_glyph() -> Result<(), String> {
        use skrifa::{FontRef, raw::TableProvider};

        let mut bytes = font(settings(), "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let a = face.glyph_index('A').ok_or("Missing A")?;
        let glyf = face.raw_face().table_records.into_iter().find(|table| table.tag.to_bytes() == *b"glyf").ok_or("Missing glyf")?;
        let font = FontRef::new(&bytes).map_err(|error| error.to_string())?;
        let loca = font.loca(None).map_err(|error| error.to_string())?;
        let top = glyf.offset as usize + loca.get_raw(usize::from(a.0)).ok_or("Missing A outline")? as usize + 8;
        bytes[top..top + 2].copy_from_slice(&740_i16.to_be_bytes());
        let read = saved(&import(&bytes, "AB")?)?;
        // A keeps its stored bearing of 150 from yMax 740, so its origin is 890. The drawn top is still 700.
        assert_eq!(read.glyph_metrics.get(&'A'), Some(&VerticalGlyphMetrics { advance: 1100, top_bearing: 190 }));
        Ok(())
    }

    #[test]
    fn vertical_metrics_return_from_every_format_that_stores_them() -> Result<(), String> {
        for format in ["ttf", "otf", "woff", "woff2", "ufoz"] {
            let doc = import(&font(settings(), format)?, "ABC")?;
            let mut read = saved(&doc)?;
            // The baseline of the drawing decides whether the origin is written out.
            read.origin = read.origin.or(doc.unknown[KEY]["baseline"].as_i64().map(|baseline| baseline as i16));
            assert_eq!(read, settings(), "{format}");
            // The drawing exports the metrics it read.
            assert_eq!(saved(&import(&export_saved(&doc, "ttf")?, "ABC")?)?, saved(&doc)?, "{format}");
        }
        Ok(())
    }

    #[test]
    fn a_font_without_vertical_metrics_leaves_them_off() -> Result<(), String> {
        for format in ["ttf", "ufoz"] {
            let doc = import(&font(VerticalWriting::default(), format)?, "AB")?;
            assert_eq!(saved(&doc)?, VerticalWriting::default(), "{format}");
        }
        Ok(())
    }

    #[test]
    fn a_glyph_beyond_the_coordinate_limit_is_an_error() -> Result<(), String> {
        let mut metrics = Import::default();
        let far = |advance, origin| Vertical { advance, origin };
        assert!(metrics.add('A', 500, far(16001., 800.), Some(&block(700.))).is_err());
        assert!(metrics.set_lines(-1000., None).is_err());
        assert!(metrics.set_lines(0., Some(16001.)).is_err());
        // An origin that only a glyph of its own can have stays with the glyph.
        assert!(metrics.add('A', 500, far(1000., 16200.), Some(&block(700.))).is_ok());
        let read = metrics.settings(800, None).map_err(|(_, error)| error)?;
        assert_eq!((read.origin, read.glyph_metrics.get(&'A').map(|metric| metric.top_bearing)), (None, Some(15500)));
        read.validate()?;
        Ok(())
    }

    #[test]
    fn a_character_with_its_own_metrics_needs_a_bearing_in_range() -> Result<(), String> {
        let mut metrics = Import::default();
        let default = Vertical { advance: 1000., origin: 16000. };
        metrics.add('A', 500, default, Some(&block(-500.)))?;
        metrics.add('B', 500, Vertical { advance: 1100., ..default }, Some(&block(-500.)))?;
        assert_eq!(metrics.settings(800, None).err(), Some(('B', "The imported glyph exceeds the editor's coordinate limit.\nB".into())));
        Ok(())
    }

    /// The top of this curve is at 600, and its control points are at 800.
    #[test]
    fn the_bearing_of_a_curved_glyph_is_from_the_top_of_the_curve() -> Result<(), String> {
        let mut path = BezPath::new();
        path.move_to((50., 0.));
        path.curve_to((50., 800.), (450., 800.), (450., 0.));
        path.close_path();
        let mut metrics = Import::default();
        metrics.add('A', 500, Vertical { advance: 1000., origin: 800. }, Some(&block(700.)))?;
        metrics.add('B', 500, Vertical { advance: 900., origin: 640. }, Some(&path))?;
        metrics.add('C', 500, Vertical { advance: 1000., origin: 800. }, Some(&block(700.)))?;
        let own = VerticalGlyphMetrics { advance: 900, top_bearing: 40 };
        assert_eq!(metrics.settings(800, None).map_err(|(_, error)| error)?.glyph_metrics, [('B', own)].into());
        Ok(())
    }

    #[test]
    fn a_character_without_an_advance_keeps_its_own_metrics() -> Result<(), String> {
        let mut metrics = Import::default();
        metrics.add('A', 500, Vertical { advance: 1000., origin: 800. }, Some(&block(700.)))?;
        // A combining mark has no advance in either direction, and another one moves the line.
        metrics.add('\u{300}', 0, Vertical { advance: 0., origin: 800. }, Some(&block(900.)))?;
        metrics.add('\u{301}', 0, Vertical { advance: 1000., origin: 800. }, Some(&block(900.)))?;
        metrics.set_lines(-30., None)?;
        let read = metrics.settings(800, None).map_err(|(_, error)| error)?;
        assert_eq!((read.advance, read.origin, read.line_gap, read.space_advance), (1000, None, -30, None));
        assert_eq!(read.glyph_metrics, [('\u{301}', VerticalGlyphMetrics { advance: 1000, top_bearing: -100 })].into());
        Ok(())
    }
}
