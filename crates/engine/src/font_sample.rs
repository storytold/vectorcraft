//! The sample text of a Create Font project set in its font, as outlines that fit any size: the preview draws them again
//! at the size, density and ink of the place it shows them in.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Vec2};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node};

use crate::font_export::{Features, Letters, ShapeData, proof_instance, proof_lines, shape_glyphs};
use crate::font_specimen::glyph_outline;

/// The most characters of a sample line that are set.
const LINE_CHARACTERS: usize = 80;

/// A glyph of a sample line, in font units with the pen's origin of the line at zero.
struct Glyph {
    outline: Arc<BezPath>,
    at: Vec2,
    /// The color of a color layer; `None` for a glyph that takes the ink of the place it is drawn in.
    paint: Option<Paint>,
}

/// A line of the sample with the horizontal extent of its glyphs and their advances, in font units.
struct Line {
    text: String,
    glyphs: Vec<Glyph>,
    left: f64,
    right: f64,
}

/// A sample set in a font.
pub struct SampleArt {
    lines: Vec<Line>,
    units_per_em: f64,
    /// The highest and the lowest point of the font's lines, in font units above the baseline.
    top: f64,
    bottom: f64,
}

impl std::fmt::Debug for SampleArt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SampleArt").field("lines", &self.texts().collect::<Vec<_>>()).finish_non_exhaustive()
    }
}

impl SampleArt {
    /// `sample` set in the TTF font `bytes` that `letters` build, with the variations, alternates and palette `features`
    /// previews. It takes the samples the PNG proof takes: 1 to 20 lines of up to 80 characters, or the first 80
    /// characters of a single line.
    pub fn new(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<Self, String> {
        let samples = proof_lines(sample, true)?;
        let mut face = ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?;
        let hb = harfrust::FontRef::from_index(bytes, 0).map_err(|e| e.to_string())?;
        let instance = proof_instance(&mut face, &hb, letters, features)?;
        let data = ShapeData::new(&face, &hb, letters);
        let shaper = data.shaper(&hb, &instance);
        let mut outlines = HashMap::new();
        let mut lines = Vec::with_capacity(samples.len());
        let (mut top, mut bottom) = (f64::from(face.ascender()), f64::from(face.descender()));
        for sample in samples {
            let text: String = sample.chars().take(LINE_CHARACTERS).collect();
            let bidi = unicode_bidi::BidiInfo::new(&text, None);
            let (placed, advance) = shape_glyphs(&face, &shaper, &data, &bidi, 0..text.len(), letters, features)?;
            let mut glyphs = Vec::with_capacity(placed.len());
            let (mut left, mut right) = (0_f64, f64::from(advance).max(0.));
            for (glyph, x, y, paint) in placed {
                let found = outlines.entry(glyph.0).or_insert_with(|| glyph_outline(&face, glyph).map(|(path, bounds)| (Arc::new(path), bounds)));
                let Some((outline, bounds)) = found else { continue };
                let at = Vec2::new(f64::from(x), f64::from(y));
                left = left.min(at.x + bounds.x0);
                right = right.max(at.x + bounds.x1);
                top = top.max(at.y + bounds.y1);
                bottom = bottom.min(at.y + bounds.y0);
                glyphs.push(Glyph { outline: outline.clone(), at, paint });
            }
            lines.push(Line { text, glyphs, left, right });
        }
        Ok(Self { lines, units_per_em: f64::from(face.units_per_em()), top, bottom })
    }

    /// The text of each line.
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(|line| line.text.as_str())
    }

    /// Whether a glyph of the sample has colors of its own.
    pub fn colored(&self) -> bool {
        self.lines.iter().flat_map(|line| &line.glyphs).any(|glyph| glyph.paint.is_some())
    }

    /// The sample as a drawing of `width` by `height` points. All lines have one size, the largest up to `largest` points
    /// that shows every line whole, and are centered in the drawing. Glyphs without colors of their own are filled with
    /// `ink`. A drawing without room is empty.
    pub fn fit(&self, width: f64, height: f64, largest: f64, ink: Color) -> Result<Document, String> {
        let mut doc = Document::new(width.max(1.), height.max(1.));
        if !(width > 0. && height > 0.) {
            return Ok(doc);
        }
        let pitch = self.top - self.bottom;
        let widest = self.lines.iter().map(|line| line.right - line.left).fold(0., f64::max);
        let mut scale = (largest / self.units_per_em).min(height / (pitch * self.lines.len() as f64));
        if widest > 0. {
            scale = scale.min(width / widest);
        }
        if !scale.is_finite() || scale <= 0. {
            return Ok(doc);
        }
        let mut baseline = (height - pitch * scale * self.lines.len() as f64) / 2. + self.top * scale;
        let mut nodes = Vec::new();
        for line in &self.lines {
            let start = (width - (line.left + line.right) * scale) / 2.;
            let place = Affine::new([scale, 0., 0., -scale, start, baseline]);
            for glyph in &line.glyphs {
                let at = place * Affine::translate(glyph.at);
                let mut paint = glyph.paint.clone().unwrap_or_else(|| Paint::solid(ink));
                if let Paint::Gradient(gradient) = &mut paint {
                    gradient.transform(at);
                    for stop in &mut gradient.gradient.stops {
                        stop.color = palette_color(stop.color);
                    }
                } else if let Some(color) = glyph.paint.as_ref().and_then(Paint::color) {
                    paint = Paint::solid(palette_color(color));
                }
                let outline = at * &*glyph.outline;
                let fill = Appearance::basic(paint, Paint::None, 0.);
                nodes.push(Arc::new(Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), fill)));
            }
            baseline += pitch * scale;
        }
        if !nodes.is_empty() {
            let group = Node::group(doc.alloc_id(), nodes);
            let layer = doc.layers.first().map(|layer| layer.id);
            doc.insert(layer, 0, group).map_err(|error| error.to_string())?;
        }
        Ok(doc)
    }
}

/// `color` of a font's palette, which holds sRGB numbers, in the working RGB space a drawing is shown in.
fn palette_color(color: Color) -> Color {
    Color::from_display_rgb(color.to_rgb_uncalibrated())
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, Shape};

    use super::*;
    use crate::font_export::export;

    const INK: Color = Color::WHITE;

    fn block(width: f64) -> (BezPath, u16) {
        (Rect::new(20., 0., width, 700.).to_path(0.1), 500)
    }

    fn art(letters: &Letters, sample: &str, features: &Features) -> Result<SampleArt, String> {
        SampleArt::new(&export(letters, "Proof", "", "ttf")?, sample, letters, features)
    }

    /// The bounds and the paint of each glyph of the drawing.
    fn glyphs(doc: &Document) -> Vec<(Rect, Paint)> {
        let mut found = Vec::new();
        doc.walk(|node| {
            if node.path_data().is_some()
                && let Some(bounds) = node.geometric_bounds()
            {
                found.push((bounds, node.appearance.fill().map_or(Paint::None, |fill| fill.paint.clone())));
            }
        });
        found
    }

    fn whole(glyphs: &[(Rect, Paint)]) -> Rect {
        glyphs.iter().map(|(bounds, _)| *bounds).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO)
    }

    /// A short line takes the largest size, a long one the size at which it spans the room, and both are whole and
    /// centered.
    #[test]
    fn a_line_is_as_large_as_fits() -> Result<(), String> {
        let letters = Letters::from([('A', block(480.))]);
        let (width, height, largest) = (400., 200., 80.);
        let mut sizes = Vec::new();
        for count in [1, 40] {
            let art = art(&letters, &"A".repeat(count), &Features::default())?;
            let glyphs = glyphs(&art.fit(width, height, largest, INK)?);
            assert_eq!(glyphs.len(), count);
            let all = whole(&glyphs);
            assert!(all.x0 >= 0. && all.x1 <= width && all.y0 >= 0. && all.y1 <= height, "{count}: {all:?}");
            assert!((all.center().x - width / 2.).abs() < 1., "{count}: {all:?} is centered");
            sizes.push((glyphs[0].0.height(), all.width()));
        }
        let (short, long) = (sizes[0], sizes[1]);
        assert!((short.0 - largest * 0.7).abs() < 0.5, "a letter of 700 units at the largest size: {short:?}");
        assert!(long.0 < short.0 && long.1 > width * 0.95, "the long line spans the room: {long:?}");
        Ok(())
    }

    /// A room less high than the largest size holds the whole height of the letters.
    #[test]
    fn a_low_room_shows_whole_letters() -> Result<(), String> {
        let letters = Letters::from([('A', block(480.))]);
        let glyphs = glyphs(&art(&letters, "A", &Features::default())?.fit(400., 30., 80., INK)?);
        let all = whole(&glyphs);
        assert!(all.y0 >= 0. && all.y1 <= 30. && all.height() > 15., "{all:?}");
        Ok(())
    }

    /// Lines have one size, stand below each other and are centered one by one.
    #[test]
    fn lines_share_a_size() -> Result<(), String> {
        let letters = Letters::from([('A', block(480.))]);
        let art = art(&letters, "A\r\nAAA", &Features::default())?;
        assert_eq!(art.texts().collect::<Vec<_>>(), ["A", "AAA"]);
        let glyphs = glyphs(&art.fit(400., 120., 80., INK)?);
        let (first, second) = (whole(&glyphs[..1]), whole(&glyphs[1..]));
        assert!((first.height() - second.height()).abs() < 0.01 && first.y1 < second.y0, "{first:?}, {second:?}");
        assert!((first.center().x - second.center().x).abs() < 1., "{first:?}, {second:?}");
        assert!(first.y0 >= 0. && second.y1 <= 120.);
        Ok(())
    }

    /// Plain glyphs take the ink, and color layers keep their colors, also a black one.
    #[test]
    fn only_plain_glyphs_take_the_ink() -> Result<(), String> {
        let mut letters = Letters::from([('A', block(400.)), ('B', block(300.))]);
        let features = Features { layers: "A=A#000000".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let glyphs = glyphs(&art(&letters, "AB", &features)?.fit(400., 120., 80., INK)?);
        let paints: Vec<_> = glyphs.iter().filter_map(|(_, paint)| paint.color()).map(|color| color.to_rgb_uncalibrated()).collect();
        assert_eq!(paints, [[0.; 3], [1.; 3]]);
        Ok(())
    }

    /// Only a font with color layers in the sample has colors of its own.
    #[test]
    fn a_sample_with_a_color_layer_is_colored() -> Result<(), String> {
        let mut letters = Letters::from([('A', block(400.)), ('B', block(300.))]);
        let features = Features { layers: "A=A#000000".into(), ..Default::default() };
        features.apply(&mut letters)?;
        assert!(art(&letters, "BA", &features)?.colored());
        assert!(!art(&letters, "B", &features)?.colored());
        Ok(())
    }

    /// Solid and gradient color layers show the palette's color with a wide working RGB space too.
    #[test]
    fn a_color_layer_keeps_its_color_in_a_wide_working_space() -> Result<(), String> {
        use vectorcraft_color::{Gradient, GradientPaint, cms};

        let mut letters = Letters::from([('A', block(400.))]);
        let features = Features { layers: "A=A#C83232".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let mut art = art(&letters, "AA", &features)?;
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.color = Color::rgb8(200, 50, 50);
        }
        art.lines[0].glyphs[1].paint = Some(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
        let settings = cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() };
        let wide = Arc::new(cms::Cms::new(&settings).map_err(|error| error.to_string())?);
        cms::with_active(wide, || {
            let glyphs = glyphs(&art.fit(400., 120., 80., INK)?);
            let Paint::Gradient(gradient) = &glyphs[1].1 else { return Err("no gradient".into()) };
            let mut colors: Vec<_> = gradient.gradient.stops.iter().map(|stop| stop.color).collect();
            assert!(!colors.is_empty());
            colors.push(glyphs[0].1.color().ok_or("no color")?);
            for color in colors {
                let shown = color.to_rgb();
                let same = shown.iter().zip([200., 50., 50.]).all(|(shown, wanted)| (shown * 255. - wanted).abs() <= 1.);
                assert!(same, "{shown:?}");
            }
            Ok(())
        })
    }

    /// The first 80 characters of a single line show, and a sheet of lines has the limits of the PNG proof.
    #[test]
    fn the_sample_has_the_limits_of_the_proof() -> Result<(), String> {
        let letters = Letters::from([('A', block(480.))]);
        let settings = Features::default();
        let long = art(&letters, &"A".repeat(90), &settings)?;
        assert_eq!(long.texts().map(str::len).collect::<Vec<_>>(), [80]);
        for sample in ["A\n".repeat(21), format!("A\n{}", "A".repeat(81))] {
            assert_eq!(art(&letters, &sample, &settings).err().as_deref(), Some("Use 1 to 20 proof lines of up to 80 characters each."));
        }
        Ok(())
    }

    /// A line without ink and a drawing without room draw nothing.
    #[test]
    fn nothing_to_draw_gives_an_empty_drawing() -> Result<(), String> {
        let letters = Letters::from([('A', block(480.))]);
        let settings = Features::default();
        assert!(glyphs(&art(&letters, " ", &settings)?.fit(400., 120., 80., INK)?).is_empty());
        for (width, height) in [(0., 120.), (400., 0.), (-10., 120.), (f64::NAN, 120.)] {
            let drawn = art(&letters, "A", &settings)?.fit(width, height, 80., INK)?;
            assert!(glyphs(&drawn).is_empty(), "{width} by {height}");
        }
        Ok(())
    }
}
