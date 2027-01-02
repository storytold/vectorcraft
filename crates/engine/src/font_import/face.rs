//! The outlines and metrics of one TrueType or OpenType face for `document.importFontOutlines`.

use super::vertical::{self, Vertical};
use super::{
    GlyphSheet, MAX_FONT_IMPORT_BYTES, MAX_IMPORT_ELEMENTS, MAX_OUTLINE_ELEMENTS, check_character, common_baseline, family_name, visible_contours,
    woff2,
};
use crate::font_export::GlyphMetrics;
use craft_geom::{Affine, BezPath, Rect, Shape};
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{Location, LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
    raw::{
        TableProvider,
        tables::{
            glyf::{CompositeGlyphFlags, Glyph},
            loca::LocaGlyph,
        },
    },
    string::{LocalizedString, StringId},
};
use std::collections::{BTreeMap, BTreeSet};
use vectorcraft_text::FaceOutlines;

pub(super) const STANDALONE: &str = "Choose a standalone TTF, OTF, WOFF, or WOFF2 font.";
pub(super) const NO_FACE: &str = "The font file has no face at that index.";

/// The TrueType or OpenType font in the WOFF or WOFF2 file `bytes`, or `None` when the file is neither.
pub(super) fn decoded(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if bytes.starts_with(b"wOF2") {
        return woff2::decode(bytes, MAX_FONT_IMPORT_BYTES).map(Some);
    }
    let font = bytes.starts_with(b"wOFF").then(|| craft_font_store::decode_woff(bytes, MAX_FONT_IMPORT_BYTES)).transpose();
    font.map_err(|error| {
        if error == craft_font_store::WoffDecodeError::TooLarge {
            "Choose a WOFF font that expands to at most 32 MiB.".into()
        } else {
            error.to_string()
        }
    })
}

#[derive(Default)]
pub(super) struct Outline {
    pub(super) path: BezPath,
    truncated: bool,
}

impl Outline {
    fn accept(&mut self) -> bool {
        self.truncated |= self.path.elements().len() >= MAX_OUTLINE_ELEMENTS;
        !self.truncated
    }
}

impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.accept() {
            self.path.move_to((f64::from(x), f64::from(y)));
        }
    }

    fn line_to(&mut self, x: f32, y: f32) {
        if self.accept() {
            self.path.line_to((f64::from(x), f64::from(y)));
        }
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        if self.accept() {
            self.path.quad_to((f64::from(x1), f64::from(y1)), (f64::from(x), f64::from(y)));
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        if self.accept() {
            self.path.curve_to((f64::from(x1), f64::from(y1)), (f64::from(x2), f64::from(y2)), (f64::from(x), f64::from(y)));
        }
    }

    fn close(&mut self) {
        if self.accept() {
            self.path.close_path();
        }
    }
}

/// The glyph that `table` maps `ch` to, other than the one for missing characters.
fn mapped_glyph(table: &ttf_parser::cmap::Subtable<'_>, ch: char) -> Option<ttf_parser::GlyphId> {
    table.glyph_index(u32::from(ch)).filter(|id| id.0 != 0)
}

/// The bounds of `path`, or `None` when it fills no area.
pub(super) fn visible_bounds(path: &BezPath) -> Result<Option<Rect>, String> {
    let bounds = path.bounding_box();
    Ok((bounds.is_finite() && !bounds.is_zero_area() && crate::font_design::has_fill(path)?).then_some(bounds))
}

/// A readable face of a decoded font file.
pub(super) struct Face<'a> {
    face: ttf_parser::Face<'a>,
    font: FontRef<'a>,
    /// The glyphs as the font draws them, with the instructions that place their strokes.
    outlines: FaceOutlines<'a>,
    /// Whether the face has TrueType outlines, not CFF outlines.
    true_type: bool,
    /// The scale from its units to 1,000 units per em.
    scale: f64,
}

/// A glyph in the units of its font, with the metrics that its drawing saves.
struct FaceGlyph {
    character: char,
    path: BezPath,
    bounds: Rect,
    advance: f64,
    left: f64,
    /// The metrics for vertical lines, in a font that has them.
    vertical: Option<Vertical>,
}

/// The chosen glyphs of one face.
pub(super) struct FacePart {
    pub family: String,
    /// The ascender at 1,000 units per em.
    pub ascender: f64,
    pub true_type: bool,
    /// The embedding that the font allows. A font without the table for it sets no restriction.
    pub fs_type: u16,
    scale: f64,
    /// The gap between two vertical lines and the advance of the space in them, at 1,000 units per em.
    pub vertical_lines: Option<(f64, Option<f64>)>,
    glyphs: std::vec::IntoIter<FaceGlyph>,
}

impl<'a> Face<'a> {
    /// The face at `index` of `bytes`, a font that is not compressed. A collection needs an index.
    pub(super) fn new(bytes: &'a [u8], index: Option<u32>) -> Result<Self, String> {
        let index = match bytes.get(..4) {
            Some(b"ttcf") => {
                let index = index.ok_or("Choose a face from the font collection.")?;
                // Direct imports and the face chooser accept the same bounded collection directories.
                let faces = craft_font_store::list_collection_faces(bytes).map_err(|error| error.to_string())?;
                let face = faces.get(index as usize).ok_or(NO_FACE)?;
                if face.sfnt_format.is_none() {
                    return Err("The selected face has no supported TrueType or OpenType outlines.".into());
                }
                index
            }
            Some(b"OTTO" | b"\0\x01\0\0" | b"true") if index.unwrap_or(0) == 0 => 0,
            Some(b"OTTO" | b"\0\x01\0\0" | b"true") => return Err(NO_FACE.into()),
            _ => return Err(STANDALONE.into()),
        };
        Self::parse(bytes, index)
    }

    /// Parses one face whose location and outline format have already been checked.
    pub(super) fn parse(bytes: &'a [u8], index: u32) -> Result<Self, String> {
        let face = ttf_parser::Face::parse(bytes, index).map_err(|e| e.to_string())?;
        let font = FontRef::from_index(bytes, index).map_err(|_| "Choose a readable font face.")?;
        let true_type = font.table_directory().sfnt_version() != 0x4f54_544f;
        let scale = 1000. / f64::from(face.units_per_em());
        Ok(Self { outlines: FaceOutlines::new(font.clone(), Location::default()), face, font, true_type, scale })
    }

    pub(super) fn is_true_type(&self) -> bool {
        self.true_type
    }

    /// The US English name with this id, or the first readable one. Only Unicode names count.
    pub(super) fn name(&self, id: u16) -> Option<String> {
        let table = self.font.name().ok()?;
        let names = || {
            let records = table.name_record().iter().filter(|record| record.name_id() == StringId::new(id) && record.is_unicode());
            records.map(|record| LocalizedString::new(&table, record))
        };
        // A damaged name comes out empty or with replacement characters. This reads the whole name, so it is checked last.
        let readable = |name: &LocalizedString<'_>| name.chars().next().is_some() && !name.chars().any(|ch| ch == char::REPLACEMENT_CHARACTER);
        names()
            .find(|name| name.language().is_some_and(|language| language.eq_ignore_ascii_case("en-US")) && readable(name))
            .or_else(|| names().find(readable))
            .map(|name| name.to_string())
    }

    /// The Unicode mappings of the font.
    fn mappings(&self) -> impl Iterator<Item = ttf_parser::cmap::Subtable<'a>> + use<'a> {
        self.face.tables().cmap.into_iter().flat_map(|cmap| cmap.subtables).filter(|table| table.is_unicode())
    }

    /// The glyph of `ch`. Glyph 0 stands for a missing character, also where a mapping lists it.
    fn glyph(&self, ch: char) -> Option<ttf_parser::GlyphId> {
        self.mappings().find_map(|table| mapped_glyph(&table, ch))
    }

    /// Whether the font places the strokes of `ch` with instructions that cannot run, so that they may be misplaced.
    pub(super) fn misplaces_strokes(&self, ch: char) -> bool {
        self.outlines.programs_failed() || self.glyph(ch).is_some_and(|id| self.outlines.is_over_limit(GlyphId::new(u32::from(id.0))))
    }

    fn outline(&self, ch: char) -> Result<(ttf_parser::GlyphId, Outline), String> {
        let id = self.glyph(ch).ok_or_else(|| format!("The font does not map this character.\n{ch}"))?;
        let mut outline = Outline::default();
        self.outlines
            .draw(GlyphId::new(u32::from(id.0)), &mut outline)
            .ok_or_else(|| format!("The font has no outline for this character.\n{ch}"))?
            .map_err(|_| format!("The font outline could not be read.\n{ch}"))?;
        Ok((id, outline))
    }

    /// The advance of a composite glyph that takes the metrics of one of its parts. Only a drawing of the stored points
    /// reports it.
    fn inherited_advance(&self, id: ttf_parser::GlyphId) -> Option<f32> {
        let glyph = self.font.outline_glyphs().get(GlyphId::new(u32::from(id.0)))?;
        glyph.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut Outline::default()).ok()?.advance_width
    }

    /// Whether a drawing can have the glyph of `ch` alone.
    pub(super) fn draws(&self, ch: char) -> bool {
        let drawn = || -> Result<(), String> {
            let mut part = self.read(ch.encode_utf8(&mut [0; 4]), &mut 0)?;
            let baseline = common_baseline(part.heights().map(|(low, high)| f64::midpoint(low, high)), part.ascender)?;
            let mut vertical = vertical::Import::default();
            part.place(&mut GlyphSheet::new(baseline, 0.)?, self.true_type, &mut BTreeMap::new(), &mut vertical)?;
            if let Some((gap, space)) = part.vertical_lines {
                vertical.set_lines(gap, space)?;
            }
            vertical.settings(baseline, None).map_err(|(_, error)| error)?;
            Ok(())
        };
        drawn().is_ok()
    }

    /// The visible outline of `ch` at 1,000 units per em, or `None` when the glyph is blank.
    pub(super) fn picture(&self, ch: char) -> Result<Option<BezPath>, String> {
        let (_, outline) = self.outline(ch)?;
        if outline.truncated {
            return Err("Import fewer or simpler glyphs.".into());
        }
        let (path, _) = visible_contours(&outline.path);
        Ok(visible_bounds(&path)?.map(|_| Affine::scale(self.scale) * path))
    }

    /// The characters of the basic plane that any Unicode mapping of the font has, and those beyond it that a trimmed
    /// array lists. The coverage of a font reads one mapping only, and an import looks a character up in all of them.
    pub(super) fn mapped(&self) -> BTreeSet<char> {
        // A font has a few mappings. A damaged one can list the same mapping thousands of times.
        const MAX_TABLES: usize = 16;
        let mut mapped = BTreeSet::new();
        for table in self.mappings().take(MAX_TABLES) {
            let maps = |ch: &char| mapped_glyph(&table, *ch).is_some();
            mapped.extend(('\0'..='\u{ffff}').filter(maps));
            if matches!(table.format, ttf_parser::cmap::Format::TrimmedArray(_)) {
                table.codepoints(|code| mapped.extend(char::from_u32(code).filter(maps)));
            }
        }
        mapped
    }

    /// Reads the glyphs of `characters`. `elements` counts the path elements of the whole import.
    pub(super) fn read(&self, characters: &str, elements: &mut usize) -> Result<FacePart, String> {
        let glyf_tables = self.font.loca(None).ok().zip(self.font.glyf().ok());
        let mut glyphs = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for ch in characters.chars() {
            vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
            check_character(ch, !seen.insert(ch))?;
            let (id, outline) = self.outline(ch)?;
            *elements += outline.path.elements().len();
            if outline.truncated || *elements > MAX_IMPORT_ELEMENTS {
                return Err("Import fewer or simpler glyphs.".into());
            }
            let (path, removed_contour) = visible_contours(&outline.path);
            let bounds = visible_bounds(&path)?.ok_or_else(|| format!("The font has no outline for this character.\n{ch}"))?;
            let table = self.face.tables().hmtx.ok_or("The font has no horizontal metrics.")?;
            let raw_advance = table.advance(id).ok_or("The font has no horizontal advance.")?;
            let raw_bearing = table.side_bearing(id).ok_or("The font has no horizontal side bearing.")?;
            let inherits_metrics = glyf_tables
                .as_ref()
                .and_then(|(loca, glyf)| loca.get(GlyphId::new(u32::from(id.0)), glyf))
                .is_some_and(|entry| {
                    matches!(entry, LocaGlyph::Glyph(Glyph::Composite(composite)) if composite.components().any(|component| component.flags.contains(CompositeGlyphFlags::USE_MY_METRICS)))
                });
            let (advance, left) = if inherits_metrics {
                (self.inherited_advance(id).map_or_else(|| f64::from(raw_advance), f64::from), path.control_box().x0)
            } else if self.outlines.is_instructed() {
                // The table has the bearing of the stored points, and the instructions can move the leftmost one.
                (f64::from(raw_advance), path.control_box().x0)
            } else {
                // Keep the retained ink at its original position if a removed contour set the left edge.
                // A TrueType bearing is to the leftmost point, a CFF bearing to the edge of the curve.
                let left_edge = |path: &BezPath| if self.true_type { path.control_box().x0 } else { path.bounding_box().x0 };
                let bearing_shift = if removed_contour { left_edge(&path) - left_edge(&outline.path) } else { 0. };
                (f64::from(raw_advance), f64::from(raw_bearing) + bearing_shift)
            };
            let vertical = self.vertical(id, &outline.path);
            glyphs.push(FaceGlyph { character: ch, path, bounds, advance, left, vertical });
        }
        let vertical_lines =
            self.face.tables().vmtx.zip(self.face.tables().vhea).filter(|_| glyphs.iter().any(|glyph| glyph.vertical.is_some())).map(
                |(table, vhea)| {
                    let space = self.mappings().find_map(|table| mapped_glyph(&table, ' ')).and_then(|id| table.advance(id));
                    let gap = f64::from(vhea.line_gap);
                    let gap = if (vhea.ascender, vhea.descender) == (0, 0) {
                        gap * self.scale
                    } else {
                        (f64::from(vhea.ascender) - f64::from(vhea.descender) + gap) * self.scale - 1000.
                    };
                    (gap, space.map(|advance| f64::from(advance) * self.scale))
                },
            );
        Ok(FacePart {
            family: family_name(&self.name(ttf_parser::name_id::FAMILY).unwrap_or_default()),
            ascender: f64::from(self.face.ascender()) * self.scale,
            true_type: self.true_type,
            fs_type: vectorcraft_text::embed::fs_type_of(&self.font).unwrap_or(0),
            scale: self.scale,
            vertical_lines,
            glyphs: glyphs.into_iter(),
        })
    }

    /// The vertical metrics of a glyph with this `outline`, when the font has them.
    fn vertical(&self, id: ttf_parser::GlyphId, outline: &BezPath) -> Option<Vertical> {
        let tables = self.face.tables();
        let metrics = tables.vmtx?;
        let origin = match tables.vorg {
            Some(origins) => f64::from(origins.glyph_y_origin(id)),
            None => {
                let measured_top = || if self.true_type { outline.control_box().y1 } else { outline.bounding_box().y1 };
                let top = tables.glyf.and_then(|glyf| glyf.bbox(id)).map_or_else(measured_top, |bounds| f64::from(bounds.y_max));
                top + f64::from(metrics.side_bearing(id)?)
            }
        };
        Some(Vertical { advance: f64::from(metrics.advance(id)?), origin })
    }
}

impl FacePart {
    /// The lowest and the highest edge of each glyph at 1,000 units per em.
    pub(super) fn heights(&self) -> impl Iterator<Item = (f64, f64)> {
        self.glyphs.as_slice().iter().map(|glyph| (glyph.bounds.y0 * self.scale, glyph.bounds.y1 * self.scale))
    }

    /// Draws the next glyph and saves its metrics. `true_type` tells how the drawing exports its bearings.
    pub(super) fn place(
        &mut self,
        sheet: &mut GlyphSheet,
        true_type: bool,
        metrics: &mut BTreeMap<char, GlyphMetrics>,
        vertical_metrics: &mut vertical::Import,
    ) -> Result<(), String> {
        let Some(FaceGlyph { character: ch, mut path, bounds, advance, left, vertical }) = self.glyphs.next() else { return Ok(()) };
        let scale = self.scale;
        let advance = (advance * scale).round();
        // A TrueType bearing is to the leftmost point, which can be a control point outside the curve. The bearings of
        // the other drawings are to the edge of the curve.
        let to_edge = if self.true_type && !true_type { bounds.x0 - path.control_box().x0 } else { 0. };
        let left = ((left + to_edge) * scale).round();
        let width = (bounds.width() * scale + 40.).max(80.);
        if !(0. ..=16000.).contains(&advance) || !(-16000. ..=16000.).contains(&left) || width > 16000. {
            return Err(format!("The imported glyph exceeds the editor's coordinate limit.\n{ch}"));
        }
        let rect = sheet.board(format!("U+{:04X}", u32::from(ch)), width, 0., 0.);
        path.apply_affine(sheet.font_to_artboard(rect, 20. - bounds.x0 * scale) * Affine::scale(scale));
        let normalized = sheet.draw(rect, path)?;
        if let Some(Vertical { advance: height, origin }) = vertical {
            let scaled = Vertical { advance: height * scale, origin: origin * scale };
            vertical_metrics.add(ch, advance as u16, scaled, Some(&normalized)).map_err(|error| format!("{error}\n{ch}"))?;
        }
        let bearing = left as i16;
        let positioned = if true_type {
            crate::font_design::outline(&normalized).and_then(|glyph| {
                let offset = crate::font_design::bearing_translation(&glyph, bearing);
                crate::font_design::translate_glyph(glyph, offset).map(|_| ())
            })
        } else {
            crate::font_formats::cubic_bounds(&normalized).and_then(|bounds| {
                let offset = i32::from(bearing) - i32::from(bounds.x_min);
                crate::font_formats::cff_glyph(&normalized, advance as u16, offset).map(|_| ())
            })
        };
        positioned.map_err(|error| format!("The imported glyph cannot be exported with its original metrics.\n{ch} {error}"))?;
        metrics.insert(ch, GlyphMetrics { advance: advance as u16, left_bearing: bearing });
        Ok(())
    }
}
