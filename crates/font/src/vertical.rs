//! Vertical writing: the advance and the origin of each glyph in lines that run from top to bottom, and the `vhea`,
//! `vmtx` and `VORG` tables that hold them.

use std::collections::BTreeMap;
use write_fonts::{
    FontBuilder,
    tables::{glyf::Bbox, hmtx::LongMetric, vhea::Vhea, vmtx::Vmtx},
    types::{Tag, Version16Dot16},
};

/// The largest advance, bearing and gap, in font units.
const MAX_UNITS: i16 = 16000;
/// The distance from the middle of a vertical line to its right edge: half the em square. The left edge is as far away.
pub(crate) const ASCENDER: i16 = 500;

/// The metrics of a font for vertical writing, in font units. A font has vertical metrics only while `enabled` is set, and
/// the other settings stay saved while it is not.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct VerticalWriting {
    pub enabled: bool,
    /// The advance down the line of a glyph without metrics of its own. A glyph with a horizontal advance of 0 keeps 0.
    pub advance: u16,
    /// The height above the baseline of the point where a glyph starts. `None` is the top of the em square.
    pub origin: Option<i16>,
    /// The gap between two vertical lines.
    pub line_gap: i16,
    /// The advance of the space down the line. `None` is `advance`.
    pub space_advance: Option<u16>,
    /// The metrics of single characters in place of `advance` and `origin`.
    pub glyph_metrics: BTreeMap<char, VerticalGlyphMetrics>,
    /// The vertical forms, as in `A=B`: the glyph of the second character replaces the first one in vertical lines.
    pub substitutes: String,
    /// Whether the previews set the sample from top to bottom while `enabled` is set.
    pub preview: bool,
}

/// The vertical metrics of one glyph, in font units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VerticalGlyphMetrics {
    pub advance: u16,
    /// The distance from the origin down to the top of the outline. It is negative when the outline starts above the origin.
    pub top_bearing: i16,
}

/// A glyph as the vertical tables measure it.
#[derive(Clone, Copy)]
pub(crate) struct Measured {
    /// The character of a mapped glyph.
    pub character: Option<char>,
    /// The horizontal advance.
    pub width: u16,
    /// The bounds that the font stores for the outline. An outline without points has none.
    pub bounds: Option<Bbox>,
    /// The top of the outline, when the character has metrics of its own ([`VerticalWriting::own_top`]).
    pub top: Option<i16>,
}

impl Default for VerticalWriting {
    fn default() -> Self {
        Self {
            enabled: false,
            advance: 1000,
            origin: None,
            line_gap: 0,
            space_advance: None,
            glyph_metrics: BTreeMap::new(),
            substitutes: String::new(),
            preview: false,
        }
    }
}

impl VerticalWriting {
    /// The smallest line gap. Each vertical line still starts to the left of the one before it.
    pub const MIN_LINE_GAP: i16 = 1 - 2 * ASCENDER;

    pub(crate) fn deserialize_object<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::{Deserialize as _, de::Error as _};
        let value = serde_json::Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(D::Error::custom("Specify a vertical writing object."));
        }
        serde_json::from_value(value).map_err(D::Error::custom)
    }

    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the previews set the sample from top to bottom.
    pub fn previews(&self) -> bool {
        self.enabled && self.preview
    }

    /// Checks the ranges of the values, which need no glyphs.
    pub fn validate(&self) -> Result<(), String> {
        let most = MAX_UNITS.unsigned_abs();
        if !(1..=most).contains(&self.advance) || self.space_advance.is_some_and(|advance| advance > most) {
            return Err("Use a vertical advance from 1 to 16,000 and a vertical space advance from 0 to 16,000 font units.".into());
        }
        if self.origin.is_some_and(|origin| !(-MAX_UNITS..=MAX_UNITS).contains(&origin)) || !(Self::MIN_LINE_GAP..=MAX_UNITS).contains(&self.line_gap)
        {
            return Err("Use a vertical origin from -16,000 to 16,000 and a vertical line gap from -999 to 16,000 font units.".into());
        }
        let out_of_range = |metric: &VerticalGlyphMetrics| metric.advance > most || !(-MAX_UNITS..=MAX_UNITS).contains(&metric.top_bearing);
        match self.glyph_metrics.iter().find(|(_, metric)| out_of_range(metric)) {
            Some((ch, _)) => Err(format!("Use a vertical advance from 0 to 16,000 and a top bearing from -16,000 to 16,000 font units.\n{ch}")),
            None => Ok(()),
        }
    }

    /// The top of the outline `path` of `character`, when the character has metrics of its own. It is the top of the curve
    /// in every format, also in one that stores the bounds of the curve's points.
    pub(crate) fn own_top(&self, character: char, path: &craft_geom::BezPath) -> Result<Option<i16>, String> {
        if path.is_empty() || !self.glyph_metrics.contains_key(&character) {
            return Ok(None);
        }
        crate::formats::cubic_bounds(path).map(|bounds| Some(bounds.y_max)).map_err(|error| format!("{error}\n{character}"))
    }

    /// The advance of `glyph` and the height of its origin above the baseline. `baseline` is the height of the em square
    /// above the baseline.
    pub(crate) fn place(&self, baseline: i16, glyph: Measured) -> Result<(u16, i16), String> {
        let origin = self.origin.unwrap_or(baseline);
        if glyph.character == Some(' ') {
            return Ok((self.space_advance.unwrap_or(self.advance), origin));
        }
        let own = glyph.character.and_then(|ch| self.glyph_metrics.get(&ch));
        let advance = own.map_or(if glyph.width == 0 { 0 } else { self.advance }, |metric| metric.advance);
        let origin = match (own, glyph.top) {
            (Some(metric), Some(top)) => top.checked_add(metric.top_bearing).ok_or_else(|| too_far(glyph.character))?,
            _ => origin,
        };
        Ok((advance, origin))
    }

    /// Adds the vertical tables of `glyphs`, which are in the order of their numbers. `VORG` belongs to CFF outlines only.
    pub(crate) fn add_tables(&self, font: &mut FontBuilder<'_>, baseline: i16, glyphs: &[Measured], cff: bool) -> Result<(), String> {
        let default_origin = self.origin.unwrap_or(baseline);
        let mut metrics = Vec::with_capacity(glyphs.len());
        let mut origins = Vec::new();
        // The smallest top and bottom bearings and the lowest edge of the glyphs that have an outline.
        let mut extremes: Option<(i32, i32, i32)> = None;
        for (id, &glyph) in (0_u16..).zip(glyphs) {
            let (advance, origin) = self.place(baseline, glyph)?;
            let mut top_bearing = 0;
            if let Some(bounds) = glyph.bounds {
                top_bearing = origin.checked_sub(bounds.y_max).ok_or_else(|| too_far(glyph.character))?;
                let bottom_edge = i32::from(origin) - i32::from(bounds.y_min);
                let (top, bottom) = (i32::from(top_bearing), i32::from(advance) - bottom_edge);
                extremes = Some(extremes.map_or((top, bottom, bottom_edge), |(a, b, c)| (a.min(top), b.min(bottom), c.max(bottom_edge))));
            }
            if origin != default_origin {
                origins.push((id, origin));
            }
            metrics.push(LongMetric::new(advance, top_bearing));
        }
        let (top, bottom, extent) = extremes.unwrap_or_default();
        let units = |value: i32| i16::try_from(value).map_err(|_| too_far(None));
        let vhea = Vhea {
            version: Version16Dot16::VERSION_1_1,
            ascender: ASCENDER.into(),
            descender: (-ASCENDER).into(),
            line_gap: self.line_gap.into(),
            advance_height_max: metrics.iter().map(|metric| metric.advance).max().unwrap_or(0).into(),
            min_top_side_bearing: units(top)?.into(),
            min_bottom_side_bearing: units(bottom)?.into(),
            y_max_extent: units(extent)?.into(),
            // The caret of a vertical line is horizontal.
            caret_slope_rise: 0,
            caret_slope_run: 1,
            caret_offset: 0,
            number_of_long_ver_metrics: u16::try_from(metrics.len()).map_err(|error| error.to_string())?,
        };
        font.add_table(&vhea).and_then(|font| font.add_table(&Vmtx::new(metrics, Vec::new()))).map_err(|error| error.to_string())?;
        if cff {
            font.add_raw(Tag::new(b"VORG"), vorg(default_origin, &origins)?);
        }
        Ok(())
    }
}

impl crate::opentype::Features {
    /// The vertical metrics that `ch` has without metrics of its own. `letters` holds the drawn outlines, and `baseline` is
    /// the height of the em square above the baseline.
    pub fn default_vertical_metrics(&self, letters: &crate::design::Letters, ch: char, baseline: i16) -> Result<VerticalGlyphMetrics, String> {
        let (path, width) = letters.get(&ch).ok_or("Enter one mapped character.")?;
        let vertical = &self.vertical_writing;
        let top = crate::formats::cubic_bounds(path)?.y_max;
        let top_bearing = vertical.origin.unwrap_or(baseline).checked_sub(top).filter(|bearing| (-MAX_UNITS..=MAX_UNITS).contains(bearing));
        let top_bearing = top_bearing.ok_or("Use a top bearing between -16,000 and 16,000 font units.")?;
        let width = if crate::components::attached_marks(&self.base_anchors, &self.mark_anchors).contains(&ch) {
            0
        } else {
            self.glyph_metrics.get(&ch).map_or(*width, |metric| metric.advance)
        };
        Ok(VerticalGlyphMetrics { advance: if width == 0 { 0 } else { vertical.advance }, top_bearing })
    }
}

fn too_far(character: Option<char>) -> String {
    let error = "Move the vertical origin closer to the outline of this glyph.";
    character.map_or_else(|| error.to_owned(), |ch| format!("{error}\n{ch}"))
}

/// A `VORG` table with the origin of most glyphs, and the glyphs with another one in the order of their numbers.
fn vorg(default_origin: i16, origins: &[(u16, i16)]) -> Result<Vec<u8>, String> {
    let count = u16::try_from(origins.len()).map_err(|error| error.to_string())?;
    let mut table = Vec::with_capacity(8 + 4 * origins.len());
    for field in [1, 0, default_origin.cast_unsigned(), count] {
        table.extend_from_slice(&field.to_be_bytes());
    }
    for (glyph, origin) in origins {
        table.extend_from_slice(&glyph.to_be_bytes());
        table.extend_from_slice(&origin.to_be_bytes());
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::Letters;
    use crate::formats::export;
    use crate::opentype::{Features, GlyphMetrics};
    use craft_geom::{BezPath, Rect, Shape as _};

    fn block(bottom: f64, top: f64) -> (BezPath, u16) {
        (Rect::new(50., bottom, 450., top).to_path(0.1), 500)
    }

    /// `A` stands on the baseline, `B` hangs below it, and `C` is the vertical form of `A`.
    fn letters() -> Letters {
        Letters::from([('A', block(0., 700.)), ('B', block(-200., 900.)), ('C', block(100., 300.))])
    }

    fn settings() -> VerticalWriting {
        VerticalWriting {
            enabled: true,
            advance: 1100,
            origin: Some(850),
            line_gap: 120,
            space_advance: Some(400),
            glyph_metrics: [('B', VerticalGlyphMetrics { advance: 1300, top_bearing: 40 })].into(),
            substitutes: "A=C".into(),
            preview: false,
        }
    }

    fn built(vertical_writing: VerticalWriting, format: &str) -> Result<Vec<u8>, String> {
        let mut letters = letters();
        Features { vertical_writing, ..Default::default() }.apply(&mut letters)?;
        export(&letters, "Vertical", "", format)
    }

    fn table(face: &ttf_parser::Face<'_>, tag: &[u8; 4]) -> Option<Vec<i16>> {
        let bytes = face.raw_face().table(ttf_parser::Tag::from_bytes(tag))?;
        Some(bytes.as_chunks::<2>().0.iter().map(|pair| i16::from_be_bytes(*pair)).collect())
    }

    #[test]
    fn a_vertical_extent_out_of_range_is_an_error() -> Result<(), String> {
        let vertical = VerticalWriting { origin: Some(16000), ..Default::default() };
        let mut bounds = Bbox { x_min: 0, y_min: -16767, x_max: 500, y_max: 10000 };
        let measured = |bounds| Measured { character: Some('A'), width: 500, bounds: Some(bounds), top: None };
        // The top bearing is 6,000. The bottom edge is 32,767 below the origin and fits.
        vertical.add_tables(&mut FontBuilder::new(), 800, &[measured(bounds)], false)?;
        // One more unit puts the extent at 32,768, while the bottom bearing of -31,768 still fits.
        bounds.y_min = -16768;
        let error = vertical.add_tables(&mut FontBuilder::new(), 800, &[measured(bounds)], false).err();
        assert_eq!(error.as_deref(), Some("Move the vertical origin closer to the outline of this glyph."));
        Ok(())
    }

    #[test]
    fn a_derived_origin_out_of_range_is_an_error() {
        let glyph_metrics = [('A', VerticalGlyphMetrics { advance: 1000, top_bearing: 16000 })].into();
        let vertical = VerticalWriting { enabled: true, glyph_metrics, ..Default::default() };
        let glyph = Measured { character: Some('A'), width: 500, bounds: None, top: Some(16768) };
        assert_eq!(vertical.place(800, glyph).err().as_deref(), Some("Move the vertical origin closer to the outline of this glyph.\nA"));
    }

    #[test]
    fn a_table_bearing_out_of_range_is_an_error() {
        let vertical = VerticalWriting { origin: Some(16000), ..Default::default() };
        let bounds = Bbox { x_min: 0, y_min: -17000, x_max: 500, y_max: -16768 };
        let glyph = Measured { character: Some('A'), width: 500, bounds: Some(bounds), top: None };
        let error = vertical.add_tables(&mut FontBuilder::new(), 800, &[glyph], false).err();
        assert_eq!(error.as_deref(), Some("Move the vertical origin closer to the outline of this glyph.\nA"));
    }

    #[test]
    fn the_tables_hold_every_glyph_in_order_with_measured_extremes() -> Result<(), String> {
        for format in ["ttf", "otf"] {
            let bytes = built(settings(), format)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            // The box of a missing character, the space, A, B and C: an advance and a signed top bearing each.
            assert_eq!(table(&face, b"vmtx").ok_or("Missing vmtx")?, [1100, 150, 400, 0, 1100, 150, 1300, 40, 1100, 550], "{format}");
            assert_eq!(face.glyph_index('\u{a0}'), face.glyph_index(' '), "{format}: both spaces have one entry");
            // Version 1.1, line metrics, the largest advance, the smallest top and bottom bearings, the lowest edge and
            // a horizontal caret. B ends 1,140 units below its origin and A ends 850 below.
            let vhea = table(&face, b"vhea").ok_or("Missing vhea")?;
            assert_eq!(vhea, [1, 0x1000, 500, -500, 120, 1300, 40, 160, 1140, 0, 1, 0, 0, 0, 0, 0, 0, 5], "{format}");
            let origins = table(&face, b"VORG");
            // B is glyph 3, and its origin is 40 above its top.
            assert_eq!(origins, (format == "otf").then(|| vec![1, 0, 850, 1, 3, 940]), "{format}");
        }
        Ok(())
    }

    #[test]
    fn an_outline_above_the_origin_has_a_negative_bearing() -> Result<(), String> {
        let low = VerticalWriting { enabled: true, origin: Some(600), ..Default::default() };
        let bytes = built(low, "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        assert_eq!(table(&face, b"vmtx").ok_or("Missing vmtx")?, [1000, -100, 1000, 0, 1000, -100, 1000, -300, 1000, 300]);
        assert_eq!(table(&face, b"vhea").ok_or("Missing vhea")?[6], -300, "the smallest top bearing");
        Ok(())
    }

    /// The control points of this outline are far above its curve, whose top is at 600.
    #[test]
    fn a_curved_glyph_has_one_origin_in_every_format() -> Result<(), String> {
        let mut path = BezPath::new();
        path.move_to((50., 0.));
        path.curve_to((50., 800.), (450., 800.), (450., 0.));
        path.close_path();
        let glyph_metrics = [('A', VerticalGlyphMetrics { advance: 900, top_bearing: 40 })].into();
        let vertical_writing = VerticalWriting { enabled: true, glyph_metrics, ..Default::default() };
        let mut letters = Letters::from([('A', (path, 500))]);
        Features { vertical_writing, ..Default::default() }.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Vertical", "", format)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let glyph = face.glyph_index('A').ok_or("Missing A")?;
            let origin = if format == "otf" {
                face.glyph_y_origin(glyph)
            } else {
                let top = face.tables().glyf.and_then(|glyf| glyf.bbox(glyph)).ok_or("Missing glyf record")?.y_max;
                face.tables().vmtx.and_then(|vmtx| vmtx.side_bearing(glyph)).and_then(|bearing| top.checked_add(bearing))
            };
            assert_eq!(origin, Some(640), "{format}");
        }
        let svg = String::from_utf8(export(&letters, "Vertical", "", "svg")?).map_err(|error| error.to_string())?;
        assert!(svg.contains(r#"vert-origin-y="640""#), "{svg}");
        Ok(())
    }

    /// Giving a character the metrics it already has leaves the font as it was.
    #[test]
    fn the_default_metrics_of_a_character_are_those_it_has() -> Result<(), String> {
        let drawn = letters();
        // B has a saved horizontal advance of zero, so it does not move a vertical line.
        let glyph_metrics = [('B', GlyphMetrics { advance: 0, left_bearing: 50 })].into();
        let plain = VerticalWriting { glyph_metrics: BTreeMap::new(), substitutes: String::new(), ..settings() };
        let mut features = Features { vertical_writing: plain, glyph_metrics, ..Default::default() };
        let vmtx = |features: &Features| -> Result<_, String> {
            let mut letters = letters();
            features.apply(&mut letters)?;
            let bytes = export(&letters, "Vertical", "", "ttf")?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            table(&face, b"vmtx").ok_or_else(|| "Missing vmtx".into())
        };
        let before = vmtx(&features)?;
        for ch in ['A', 'B'] {
            let metric = features.default_vertical_metrics(&drawn, ch, 800)?;
            features.vertical_writing.glyph_metrics.insert(ch, metric);
        }
        assert_eq!(features.vertical_writing.glyph_metrics[&'B'].advance, 0);
        assert_eq!(vmtx(&features)?, before);
        assert!(features.default_vertical_metrics(&drawn, 'Z', 800).is_err());
        Ok(())
    }

    #[test]
    fn a_glyph_without_a_horizontal_advance_does_not_move_a_vertical_line() -> Result<(), String> {
        let mut letters = Letters::from([('A', block(0., 700.)), ('\u{301}', (block(750., 900.).0, 0))]);
        let vertical_writing = VerticalWriting { enabled: true, ..Default::default() };
        Features { vertical_writing, ..Default::default() }.apply(&mut letters)?;
        let bytes = export(&letters, "Vertical", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let advance = |ch| face.glyph_index(ch).and_then(|id| face.glyph_ver_advance(id));
        assert_eq!((advance('A'), advance('\u{301}')), (Some(1000), Some(0)));
        Ok(())
    }

    #[test]
    fn horizontal_metrics_stay_and_a_font_without_vertical_writing_has_no_tables() -> Result<(), String> {
        let off = VerticalWriting { enabled: false, ..settings() };
        for format in ["ttf", "otf"] {
            let (vertical, plain) = (built(settings(), format)?, built(off.clone(), format)?);
            let vertical = ttf_parser::Face::parse(&vertical, 0).map_err(|error| error.to_string())?;
            let plain = ttf_parser::Face::parse(&plain, 0).map_err(|error| error.to_string())?;
            for tag in [b"hhea", b"hmtx", b"OS/2"] {
                assert_eq!(table(&vertical, tag), table(&plain, tag), "{format} {}", String::from_utf8_lossy(tag));
            }
            for tag in [b"vhea", b"vmtx", b"VORG", b"GSUB"] {
                assert!(table(&plain, tag).is_none(), "{format} {}", String::from_utf8_lossy(tag));
            }
        }
        Ok(())
    }

    #[test]
    fn a_vertical_line_takes_the_metrics_and_the_vertical_forms() -> Result<(), String> {
        for format in ["ttf", "otf"] {
            let bytes = built(settings(), format)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let font = harfrust::Font::new(bytes.clone(), 0).ok_or("The font cannot be read.")?;
            let shape = |direction| -> Result<Vec<_>, String> {
                let mut buffer = harfrust::Buffer::new();
                buffer.push_str("AB");
                buffer.set_direction(direction);
                buffer.guess_segment_properties();
                harfrust::shape(&harfrust::ShaperFont::new(&font), &mut buffer, harfrust::ShapeOptions::new()).map_err(|error| error.to_string())?;
                let places = buffer.glyph_infos().iter().zip(buffer.glyph_positions());
                Ok(places.map(|(info, at)| (info.glyph_id, at.x_advance, at.y_advance, at.x_offset, at.y_offset)).collect())
            };
            let id = |ch| face.glyph_index(ch).map_or(0, |id| u32::from(id.0));
            assert_eq!(shape(harfrust::Direction::LeftToRight)?, [(id('A'), 500, 0, 0, 0), (id('B'), 500, 0, 0, 0)], "{format}");
            // Each glyph moves from its baseline to its origin and is centered on the line.
            let vertical = [(id('C'), 0, -1100, -250, -850), (id('B'), 0, -1300, -250, -940)];
            assert_eq!(shape(harfrust::Direction::TopToBottom)?, vertical, "{format}");
        }
        Ok(())
    }

    #[test]
    fn a_variable_font_has_one_vertical_origin_for_all_its_weights() -> Result<(), String> {
        use skrifa::{MetadataProvider, raw::TableProvider};

        for format in ["ttf", "otf"] {
            let mut letters = Letters::from([('A', block(0., 700.)), ('B', block(0., 800.))]);
            let vertical_writing = VerticalWriting { enabled: true, ..Default::default() };
            Features { vertical_writing, weight_masters: "A=B".into(), ..Default::default() }.apply(&mut letters)?;
            let bytes = export(&letters, "Vertical", "", format)?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let glyph = face.glyph_index('A').ok_or("Missing A")?;
            assert_eq!(table(&face, b"VORG").is_some(), format == "otf", "{format}");
            assert_eq!((face.glyph_ver_advance(glyph), face.glyph_ver_side_bearing(glyph)), (Some(1000), Some(100)), "{format}");
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 900.).ok_or("Missing weight axis")?;
            assert_eq!(face.glyph_ver_advance(glyph), Some(1000), "{format}");
            if format == "ttf" {
                // The origin of a TrueType glyph is the top phantom point, which stays while the top of the outline moves.
                let bounds = face.glyph_bounding_box(glyph).ok_or("Missing outline")?;
                assert_eq!(bounds.y_max, 800);
                let error = |error: skrifa::raw::ReadError| error.to_string();
                let font = skrifa::FontRef::new(&bytes).map_err(error)?;
                let (glyf, loca) = (font.glyf().map_err(error)?, font.loca(None).map_err(error)?);
                let black = font.axes().location([("wght", 900.)]);
                let points = font.gvar().map_err(error)?.phantom_point_deltas(&glyf, &loca, black.coords(), skrifa::GlyphId::new(glyph.0.into()));
                let points = points.map_err(error)?.ok_or("Missing variations")?;
                assert_eq!(points[2..].iter().map(|point| (point.x.to_f64(), point.y.to_f64())).collect::<Vec<_>>(), [(0., 0.); 2]);
            }
        }
        Ok(())
    }

    #[test]
    fn the_web_formats_carry_the_same_tables() -> Result<(), String> {
        let bytes = built(settings(), "woff")?;
        let expected = built(settings(), "ttf")?;
        let tables = |bytes: &[u8], first: usize, row: usize| -> Vec<Vec<u8>> {
            bytes.get(first..).into_iter().flat_map(|rows| rows.chunks_exact(row)).take(20).map(|row| row[..4].to_vec()).collect()
        };
        for tag in [b"vhea", b"vmtx"] {
            assert!(tables(&expected, 12, 16).iter().any(|name| name == tag));
            assert!(tables(&bytes, 44, 20).iter().any(|name| name == tag), "WOFF {}", String::from_utf8_lossy(tag));
        }
        // A WOFF2 directory names its known tables by number: 23 is `vhea`, 24 is `vmtx`, and 63 stands before a tag.
        // The length of the table follows, in bytes whose high bit is set on all but the last one.
        let woff2 = built(settings(), "woff2")?;
        let mut at = 48;
        let mut numbers = Vec::new();
        for _ in 0..u16::from_be_bytes([woff2[12], woff2[13]]) {
            let number = woff2[at] & 63;
            numbers.push(number);
            at += if number == 63 { 5 } else { 1 };
            at += woff2[at..].iter().take_while(|&&byte| byte >= 128).count() + 1;
        }
        assert!([23, 24].iter().all(|number| numbers.contains(number)), "WOFF2 {numbers:?}");
        Ok(())
    }

    #[test]
    fn values_that_a_font_cannot_hold_are_errors() {
        let refused = |edit: fn(&mut VerticalWriting)| {
            let mut settings = settings();
            edit(&mut settings);
            built(settings, "ttf").err().unwrap_or_default()
        };
        assert!(refused(|v| v.advance = 0).starts_with("Use a vertical advance from 1"));
        assert!(refused(|v| v.space_advance = Some(16001)).starts_with("Use a vertical advance from 1"));
        assert!(refused(|v| v.origin = Some(-16001)).starts_with("Use a vertical origin"));
        assert!(refused(|v| v.line_gap = -1000).starts_with("Use a vertical origin"));
        assert!(refused(|v| v.glyph_metrics = [('A', VerticalGlyphMetrics { advance: 0, top_bearing: 16001 })].into()).ends_with("\nA"));
        assert!(refused(|v| v.glyph_metrics = [('Z', VerticalGlyphMetrics { advance: 0, top_bearing: 0 })].into()).ends_with("\nZ"));
        assert!(refused(|v| v.substitutes = "A=Z".into()).ends_with("\nZ"));
        assert!(refused(|v| v.substitutes = "A=A".into()).starts_with("Map each source"));
    }

    #[test]
    fn settings_are_kept_while_vertical_writing_is_off() -> Result<(), String> {
        // Rules and metrics for a character without a glyph wait until vertical writing is on.
        let off = VerticalWriting { enabled: false, substitutes: "A=Z".into(), preview: true, ..settings() };
        assert!(!off.previews());
        built(off.clone(), "ttf")?;
        let features = Features { vertical_writing: off, ..Default::default() };
        let saved = serde_json::to_value(&features).map_err(|error| error.to_string())?;
        assert_eq!(saved["verticalWriting"]["glyphMetrics"]["B"], serde_json::json!({"advance": 1300, "topBearing": 40}));
        assert_eq!(serde_json::from_value::<Features>(saved).map_err(|error| error.to_string())?, features);
        let plain = serde_json::to_value(Features::default()).map_err(|error| error.to_string())?;
        assert!(plain.get("verticalWriting").is_none());
        for invalid in [serde_json::json!([]), serde_json::json!({"height": 1}), serde_json::json!({"advance": "1000"})] {
            assert!(serde_json::from_value::<Features>(serde_json::json!({"verticalWriting": invalid})).is_err());
        }
        Ok(())
    }

    #[test]
    fn a_custom_left_bearing_does_not_move_the_vertical_origin() -> Result<(), String> {
        let mut letters = letters();
        let glyph_metrics = [('B', GlyphMetrics { advance: 800, left_bearing: 200 })].into();
        Features { vertical_writing: settings(), glyph_metrics, ..Default::default() }.apply(&mut letters)?;
        let bytes = export(&letters, "Vertical", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let glyph = face.glyph_index('B').ok_or("Missing B")?;
        assert_eq!((face.glyph_hor_advance(glyph), face.glyph_hor_side_bearing(glyph)), (Some(800), Some(200)));
        assert_eq!((face.glyph_ver_advance(glyph), face.glyph_ver_side_bearing(glyph)), (Some(1300), Some(40)));
        Ok(())
    }

    #[test]
    fn the_source_formats_write_vertical_metrics_or_refuse_them() -> Result<(), String> {
        let refused = |settings, format| built(settings, format).err().unwrap_or_default();
        assert_eq!(refused(settings(), "ufoz"), "Use a binary font format to preserve OpenType features.");
        let plain = VerticalWriting { substitutes: String::new(), ..settings() };
        assert_eq!(refused(plain.clone(), "svg"), "Set vertical line gap to zero or choose a font format that stores it.");
        let svg = built(VerticalWriting { line_gap: 0, ..plain.clone() }, "svg")?;
        let svg = String::from_utf8(svg).map_err(|error| error.to_string())?;
        assert!(svg.contains(r#"glyph-name="space" horiz-adv-x="300" vert-origin-x="150" vert-origin-y="850" vert-adv-y="400""#), "{svg}");
        assert!(svg.contains(r#"horiz-adv-x="500" vert-origin-x="250" vert-origin-y="940" vert-adv-y="1300""#), "{svg}");

        let ufo = built(plain, "ufoz")?;
        let files = vectorcraft_zip::Archive::open(&ufo, 20).map_err(|error| format!("{error:?}"))?;
        let read = |name: &str| -> Result<String, String> {
            let bytes = files.read(&format!("Vertical.ufo/{name}"), 8192).map_err(|error| format!("{error:?}"))?.ok_or("Missing file")?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        };
        assert!(read("fontinfo.plist")?.contains("<key>openTypeVheaVertTypoLineGap</key><integer>120</integer>"));
        let glyph = read(&format!("glyphs/{}.glif", crate::formats::glyph_name('B')))?;
        assert!(glyph.contains(r#"<advance width="500" height="1300"/>"#), "{glyph}");
        assert!(glyph.contains("<key>public.verticalOrigin</key><integer>940</integer>"), "{glyph}");
        assert!(read("glyphs/space.glif")?.contains(r#"<advance width="300" height="400"/>"#));
        Ok(())
    }
}
