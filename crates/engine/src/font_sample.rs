//! The sample text of a Create Font project set in its font, as outlines that fit any size: the preview draws them again
//! at the size, density and ink of the place it shows them in.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Rect, Shape as _, Vec2};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Dash, Document, Node, NodeId};

use crate::font_export::{Features, Letters, ShapeData, proof_instance, proof_lines, shape_glyphs, shape_vertical_glyphs};
use crate::font_specimen::glyph_outline;

/// The most characters of a sample line that are set.
const LINE_CHARACTERS: usize = 80;

/// How much of the ink the box of a missing letter has.
const MISSING_OPACITY: f32 = 0.6;

/// A glyph of a sample line, in font units with the pen's origin of the line at zero.
struct Glyph {
    outline: Arc<BezPath>,
    at: Vec2,
    /// The color of a color layer; `None` for a glyph that takes the ink of the place it is drawn in.
    paint: Option<Paint>,
    /// Whether a dashed box shows in place of the outline, because the glyph is not drawn yet.
    missing: bool,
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
    /// The characters behind the dashed boxes.
    missing: BTreeSet<char>,
    units_per_em: f64,
    /// The highest and the lowest point of the font's lines, in font units above the baseline. Vertical lines measure from
    /// their start.
    top: f64,
    bottom: f64,
    /// The distance between two vertical lines, in font units. `None` for horizontal lines.
    column: Option<f64>,
}

impl std::fmt::Debug for SampleArt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SampleArt").field("lines", &self.texts().collect::<Vec<_>>()).finish_non_exhaustive()
    }
}

impl SampleArt {
    /// `sample` set in the TTF font `bytes` that `letters` build, with the variations, alternates and palette `features`
    /// previews. It takes the samples the PNG proof takes: 1 to 20 lines of up to 80 characters, or the first 80
    /// characters of a single line. With letters collected for a preview
    /// ([`collect_for_preview`](crate::font_export::collect_for_preview)) a character that is not drawn yet, or not
    /// mapped, is a dashed box; otherwise an unmapped one is an error. While `features` preview vertical writing, the lines
    /// run from top to bottom and follow each other from right to left.
    pub fn new(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<Self, String> {
        let samples = proof_lines(sample, true)?;
        let mut face = ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?;
        let hb = harfrust::FontRef::from_index(bytes, 0).map_err(|e| e.to_string())?;
        let instance = proof_instance(&mut face, &hb, letters, features)?;
        let data = ShapeData::new(&face, &hb, letters);
        let shaper = data.shaper(&hb, &instance);
        let stand_ins = letters.stand_in_glyphs();
        // The glyphs of the characters follow the box and the space.
        let characters: HashMap<u16, char> = (2..=u16::MAX).zip(letters.keys().copied()).collect();
        let mut missing_characters = BTreeSet::new();
        let mut outlines = HashMap::new();
        let mut lines = Vec::with_capacity(samples.len());
        let vertical = features.vertical_writing.previews();
        // The right and the left edge of a vertical line, from its middle.
        let edges = [face.vertical_ascender(), face.vertical_descender()].map(|edge| f64::from(edge.unwrap_or(0)));
        let gap = f64::from(face.vertical_line_gap().unwrap_or(0));
        let (mut top, mut bottom) = if vertical { (0., 0.) } else { (f64::from(face.ascender()), f64::from(face.descender())) };
        for sample in samples {
            let text: String = sample.chars().take(LINE_CHARACTERS).collect();
            let (placed, advance, unmapped) = if vertical {
                shape_vertical_glyphs(&face, &shaper, &data, &text, letters, features)?
            } else {
                let bidi = unicode_bidi::BidiInfo::new(&text, None);
                shape_glyphs(&face, &shaper, &data, &bidi, 0..text.len(), letters, features)?
            };
            missing_characters.extend(unmapped.chars().filter(|ch| !letters.contains_key(ch)));
            let mut glyphs = Vec::with_capacity(placed.len());
            let (mut left, mut right) = if vertical { (edges[1], edges[0]) } else { (0., f64::from(advance).max(0.)) };
            if vertical {
                bottom = bottom.min(-f64::from(advance));
            }
            for (glyph, x, y, paint) in placed {
                let missing = stand_ins.contains(&glyph.0);
                missing_characters.extend(characters.get(&glyph.0).filter(|_| missing));
                // The box of a missing color layer takes the ink too.
                let paint = paint.filter(|_| !missing);
                let found = outlines.entry(glyph.0).or_insert_with(|| glyph_outline(&face, glyph).map(|(path, bounds)| (Arc::new(path), bounds)));
                let Some((outline, bounds)) = found else { continue };
                let at = Vec2::new(f64::from(x), f64::from(y));
                left = left.min(at.x + bounds.x0);
                right = right.max(at.x + bounds.x1);
                top = top.max(at.y + bounds.y1);
                bottom = bottom.min(at.y + bounds.y0);
                glyphs.push(Glyph { outline: outline.clone(), at, paint, missing });
            }
            lines.push(Line { text, glyphs, left, right });
        }
        let column = vertical.then(|| edges[0] - edges[1] + gap);
        Ok(Self { lines, missing: missing_characters, units_per_em: f64::from(face.units_per_em()), top, bottom, column })
    }

    /// The characters the sample shows a dashed box for. A letter typed as a base and an accent counts as the glyph it is
    /// set with.
    pub fn missing(&self) -> &BTreeSet<char> {
        &self.missing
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
    /// that shows every line whole, and are centered in the drawing. Vertical lines start at one height. Glyphs without
    /// colors of their own are filled with `ink`. A drawing without room is empty.
    pub fn fit(&self, width: f64, height: f64, largest: f64, ink: Color) -> Result<Document, String> {
        let mut doc = Document::new(width.max(1.), height.max(1.));
        if !(width > 0. && height > 0.) {
            return Ok(doc);
        }
        let pitch = self.top - self.bottom;
        // The vertical lines have one block, whose edges are from the middle of the first line.
        let (mut block_left, mut block_right) = (0_f64, 0_f64);
        for (index, line) in self.lines.iter().enumerate() {
            let middle = -(index as f64) * self.column.unwrap_or(0.);
            block_left = block_left.min(middle + line.left);
            block_right = block_right.max(middle + line.right);
        }
        let (rows, widest) = match self.column {
            Some(_) => (1., block_right - block_left),
            None => (self.lines.len() as f64, self.lines.iter().map(|line| line.right - line.left).fold(0., f64::max)),
        };
        let mut scale = (largest / self.units_per_em).min(height / (pitch * rows));
        if widest > 0. {
            scale = scale.min(width / widest);
        }
        if !scale.is_finite() || scale <= 0. {
            return Ok(doc);
        }
        let mut baseline = (height - pitch * scale * rows) / 2. + self.top * scale;
        let mut nodes = Vec::new();
        for (index, line) in self.lines.iter().enumerate() {
            let start = match self.column {
                Some(column) => (width - (block_left + block_right) * scale) / 2. - index as f64 * column * scale,
                None => (width - (line.left + line.right) * scale) / 2.,
            };
            let place = Affine::new([scale, 0., 0., -scale, start, baseline]);
            for glyph in &line.glyphs {
                let at = place * Affine::translate(glyph.at);
                if glyph.missing {
                    let node = missing_box(doc.alloc_id(), at.transform_rect_bbox(glyph.outline.bounding_box()), ink);
                    nodes.push(Arc::new(node));
                    continue;
                }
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
            if self.column.is_none() {
                baseline += pitch * scale;
            }
        }
        if !nodes.is_empty() {
            let group = Node::group(doc.alloc_id(), nodes);
            let layer = doc.layers.first().map(|layer| layer.id);
            doc.insert(layer, 0, group).map_err(|error| error.to_string())?;
        }
        Ok(doc)
    }
}

/// The PNG proof of `sample` in vertical lines on a white square of 840 pixels. Color layers keep their colors.
pub(crate) fn vertical_proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<tiny_skia::Pixmap, String> {
    const SIDE: u32 = 840;
    const MARGIN: f64 = 20.;
    /// The largest size of the letters, in pixels.
    const LARGEST: f64 = 140.;
    let room = f64::from(SIDE) - 2. * MARGIN;
    let doc = SampleArt::new(bytes, sample, letters, features)?.fit(room, room, LARGEST, Color::BLACK)?;
    let options = vectorcraft_render::RenderOptions { background: Some([255; 4]), artboards: false, ..Default::default() };
    let rendered = vectorcraft_render::Renderer::new().render(&doc, SIDE, SIDE, Affine::translate((MARGIN, MARGIN)), &options);
    let size = tiny_skia::IntSize::from_wh(SIDE, SIDE).ok_or("Cannot allocate the preview.")?;
    tiny_skia::Pixmap::from_vec(rendered.pixels, size).ok_or_else(|| "Cannot allocate the preview.".into())
}

/// A thin dashed box in a dimmed `ink` inside `bounds`: the place of a letter that is not drawn yet.
fn missing_box(id: NodeId, bounds: Rect, ink: Color) -> Node {
    let width = (bounds.width().min(bounds.height()) / 8.).min(1.);
    let outline = PathData::from_bezpath(&bounds.inset(-width / 2.).to_path(0.1));
    let mut look = Appearance::basic(Paint::None, Paint::solid(ink), width);
    if let Some(stroke) = look.stroke_mut() {
        stroke.dash = Some(Dash { pattern: vec![3. * width, 2. * width], align_corners: true, ..Dash::default() });
    }
    let mut node = Node::path(id, outline, look);
    node.opacity = MISSING_OPACITY;
    node
}

/// `color` of a font's palette, which holds sRGB numbers, in the working RGB space a drawing is shown in.
fn palette_color(color: Color) -> Color {
    Color::from_display_rgb(color.to_rgb_uncalibrated())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_export::{collect_for_preview, collect_with_metrics, export};

    const INK: Color = Color::WHITE;

    /// A drawing with an artboard for each of `names`. A rectangle is drawn on those that are `true`.
    fn drawing(names: &[(&str, bool)]) -> Result<Document, String> {
        let mut doc = Document::new(500., 1000.);
        let layer = doc.layers[0].id;
        for (index, (name, drawn)) in names.iter().enumerate() {
            let x = 600. * index as f64;
            if index > 0 {
                let id = doc.next_artboard_id();
                let board = vectorcraft_doc::Artboard { id, rect: Rect::new(x, 0., x + 500., 1000.), ..doc.artboards[0].clone() };
                doc.artboards.push(board);
            }
            doc.artboards[index].name = (*name).into();
            if *drawn {
                let outline = PathData::from_bezpath(&Rect::new(x + 20., 100., x + 480., 800.).to_path(0.1));
                let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
                doc.insert(Some(layer), 0, node).map_err(|error| error.to_string())?;
            }
        }
        Ok(doc)
    }

    /// The letters of `doc` for a preview, and `sample` set in them.
    fn preview(doc: &Document, sample: &str, features: &Features) -> Result<(Letters, SampleArt), String> {
        let mut letters = collect_for_preview(doc, "", 800, false, 50, features)?;
        features.apply(&mut letters)?;
        let art = art(&letters, sample, features)?;
        Ok((letters, art))
    }

    /// Whether each path of the drawing is a dashed outline instead of a filled one.
    fn dashed(doc: &Document) -> Vec<bool> {
        let mut found = Vec::new();
        doc.walk(|node| {
            if node.path_data().is_some() {
                let dashes = node.appearance.stroke().is_some_and(|stroke| stroke.dash.as_ref().is_some_and(Dash::is_dashed));
                assert_ne!(dashes, node.appearance.fill().is_some_and(|fill| fill.paint.color().is_some()));
                found.push(dashes);
            }
        });
        found
    }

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

    fn vertical(preview: bool) -> crate::font_export::VerticalWriting {
        crate::font_export::VerticalWriting { enabled: true, preview, substitutes: "B=C".into(), ..Default::default() }
    }

    /// A vertical sample runs down one column for each line, from right to left, and takes the vertical forms.
    #[test]
    fn a_vertical_sample_runs_down_and_takes_vertical_forms() -> Result<(), String> {
        let mut letters = Letters::from([('A', block(480.)), ('B', block(480.)), ('C', block(100.))]);
        let features = Features { vertical_writing: vertical(true), ..Default::default() };
        features.apply(&mut letters)?;
        let found = glyphs(&art(&letters, "AB\nA", &features)?.fit(400., 400., 80., INK)?);
        let bounds: Vec<_> = found.iter().map(|(bounds, _)| *bounds).collect();
        assert_eq!(bounds.len(), 3);
        let [first, second, next] = [bounds[0], bounds[1], bounds[2]];
        assert!(second.y0 > first.y1, "the second letter is below the first: {bounds:?}");
        assert!(second.width() < first.width() / 2., "the vertical form of B is the narrow C: {bounds:?}");
        assert!(next.x1 < first.x0 && (next.y0 - first.y0).abs() < 0.01, "the next line starts left of the first: {bounds:?}");
        // Letters of one em down the line are as far apart as their size.
        assert!((second.y0 - first.y0 - 80.).abs() < 0.5, "{bounds:?}");
        let all = whole(&found);
        assert!(all.x0 >= 0. && all.x1 <= 400. && all.y0 >= 0. && all.y1 <= 400., "{all:?}");

        let horizontal = Features { vertical_writing: vertical(false), ..Default::default() };
        let row = glyphs(&art(&letters, "AB", &horizontal)?.fit(400., 400., 80., INK)?);
        assert!(row[1].0.x0 > row[0].0.x1 && (row[1].0.width() - row[0].0.width()).abs() < 0.01, "a horizontal line keeps B: {row:?}");
        Ok(())
    }

    /// The origin of a letter stays in place when a heavier drawing is taller, so the letter grows up from its baseline.
    #[test]
    fn a_taller_weight_keeps_its_vertical_baseline() -> Result<(), String> {
        let tall = (Rect::new(20., 0., 480., 900.).to_path(0.1), 500);
        let mut letters = Letters::from([('A', block(480.)), ('B', tall)]);
        let writing = crate::font_export::VerticalWriting { enabled: true, preview: true, ..Default::default() };
        let regular = Features { vertical_writing: writing, weight_masters: "A=B".into(), ..Default::default() };
        regular.apply(&mut letters)?;
        let bold = Features { preview_weight: 900, ..regular.clone() };
        let measure = |features: &Features| -> Result<(f64, f64), String> {
            let found = glyphs(&art(&letters, "AB", features)?.fit(400., 400., 80., INK)?);
            Ok((found[0].0.height(), found[1].0.y1 - found[0].0.y1))
        };
        let (regular_height, regular_step) = measure(&regular)?;
        let (bold_height, bold_step) = measure(&bold)?;
        assert!(bold_height > regular_height);
        // B has no masters, so the distance to the bottom of A shows whether A moved.
        assert!((regular_step - bold_step).abs() < 0.1);
        Ok(())
    }

    #[test]
    fn the_png_proof_of_a_vertical_sample_is_a_square() -> Result<(), String> {
        let mut letters = Letters::from([('A', block(480.)), ('B', block(480.)), ('C', block(100.))]);
        let features = Features { vertical_writing: vertical(true), ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let proof = |features: &Features| crate::font_export::proof_sample(&bytes, "AA", &letters, features);
        let image = proof(&features)?;
        assert_eq!((image.width(), image.height()), (840, 840));
        let inked: Vec<u32> = (0_u32..).zip(image.pixels()).filter(|(_, pixel)| pixel.red() < 128).map(|(index, _)| index).collect();
        let span = |place: fn(u32) -> u32| {
            let places = inked.iter().map(|&index| place(index));
            places.fold((u32::MAX, 0), |(low, high), at| (low.min(at), high.max(at)))
        };
        let ((left, right), (top, bottom)) = (span(|index| index % 840), span(|index| index / 840));
        assert!(bottom - top > 2 * (right - left), "two letters below each other: {left}..{right}, {top}..{bottom}");
        assert_eq!(proof(&Features::default())?.height(), 180);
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

    /// A preview shows the drawn letters. A letter with an empty artboard and one without an artboard are dashed boxes that
    /// stay inside the drawing.
    #[test]
    fn a_letter_that_is_not_drawn_is_a_dashed_box() -> Result<(), String> {
        let doc = drawing(&[("A", true), ("B", false), ("glyph:A.alt", false)])?;
        let (letters, art) = preview(&doc, "ABZ", &Features::default())?;
        assert_eq!(letters.drawn().collect::<String>(), "A");
        assert_eq!(letters.undrawn_names().collect::<Vec<_>>(), ["A.alt"]);
        let drawn = art.fit(400., 120., 80., INK)?;
        assert_eq!(dashed(&drawn), [false, true, true]);
        let all = whole(&glyphs(&drawn));
        assert!(all.x0 >= 0. && all.x1 <= 400. && all.y0 >= 0. && all.y1 <= 120., "{all:?}");
        Ok(())
    }

    /// An export needs every mapped artboard drawn, and its error names the empty one. A letter without an artboard stays an
    /// error in the letters of an export.
    #[test]
    fn an_export_still_needs_every_letter() -> Result<(), String> {
        let features = Features::default();
        for (name, named) in [("B", "B"), ("glyph:A.alt", "A.alt")] {
            let doc = drawing(&[("A", true), (name, false)])?;
            let built = collect_with_metrics(&doc, "", 800, false, 50, &features, "ttf").and_then(|letters| export(&letters, "Proof", "", "ttf"));
            let error = built.err().ok_or("the font was built")?;
            assert_eq!(error, format!("The artboard for {named} has no filled shape. Draw a closed path with a fill on it."));
            assert_eq!(crate::font_export::error_subject(&error), Some(named));
        }
        assert_eq!(crate::font_export::error_subject("Close the path.\nQ"), Some("Q"));
        let letters = collect_with_metrics(&drawing(&[("A", true)])?, "", 800, false, 50, &features, "ttf")?;
        let error = art(&letters, "Z", &features).err();
        assert_eq!(error.as_deref(), Some("The font cannot display this part of the sample.\nZ"));
        Ok(())
    }

    /// Color layers, gradients, weight masters and recipes that use a letter that is not drawn yet do not stop the preview. A
    /// letter built only from drawn ones counts as drawn.
    #[test]
    fn settings_that_use_a_missing_letter_do_not_stop_the_preview() -> Result<(), String> {
        let doc = drawing(&[("A", true), ("B", false), ("C", false), ("D", false)])?;
        let settings = [
            Features { layers: "A=A#FF0000+B#00FF00".into(), ..Default::default() },
            Features { layers: "A=A#FF0000+B@gradient".into(), ..Default::default() },
            Features { layers: "A=A#FF0000+B@gradient".into(), palettes: vec![[("123456".to_owned(), [1, 2, 3])].into()], ..Default::default() },
            Features { weight_masters: "A=B".into(), weight_instances: [(650, "Medium".to_owned())].into(), ..Default::default() },
            // The undrawn glyph of a weight family is built from another one, or is drawn while its weight is not.
            Features { weight_masters: "A=B".into(), components: "B=C".into(), ..Default::default() },
            Features { weight_masters: "B=D".into(), components: "B=A".into(), ..Default::default() },
        ];
        for features in &settings {
            let (letters, art) = preview(&doc, "A", features)?;
            assert!(letters.drawn().any(|ch| ch == 'A') && !letters.drawn().any(|ch| ch == 'D'));
            assert!(dashed(&art.fit(400., 120., 80., INK)?).contains(&false), "{} {}", features.layers, features.weight_masters);
        }
        let recipes = Features { components: "C=A,D=B".into(), ..Default::default() };
        let (letters, art) = preview(&doc, "CD", &recipes)?;
        assert_eq!(letters.drawn().collect::<String>(), "AC");
        assert_eq!(dashed(&art.fit(400., 120., 80., INK)?), [false, true]);
        Ok(())
    }

    /// With fitted margins the box for a heavy letter or a ligature is as wide as neither the anchors nor the carets need,
    /// which does not stop the preview. The weights of a family that is drawn stay.
    #[test]
    fn fitted_boxes_need_no_matching_anchors_or_carets() -> Result<(), String> {
        let doc = drawing(&[("A", true), ("B", false), ("C", true), ("D", true), ("\u{301}", true)])?;
        let features = Features {
            weight_masters: "A=B,C=D".into(),
            base_anchors: "A=top:200:700,B=top:200:700".into(),
            mark_anchors: "\u{301}=top:100:0".into(),
            ligatures: "CC=B".into(),
            ligature_carets: "B=600".into(),
            ..Default::default()
        };
        let mut letters = collect_for_preview(&doc, "", 800, true, 50, &features)?;
        features.apply(&mut letters)?;
        assert_eq!(letters.plan.masters.keys().collect::<String>(), "C");
        art(&letters, "A", &features)?;
        Ok(())
    }

    /// The box of a letter with a custom bearing starts at the bearing. Where the box would pass the coordinate limit there, it
    /// keeps its place on the artboard, 50 units from the left, and does not stop the preview. A recipe that uses the letter
    /// follows it.
    #[test]
    fn a_box_that_does_not_fit_at_its_bearing_keeps_its_place() -> Result<(), String> {
        let doc = drawing(&[("A", true), ("B", false), ("C", false)])?;
        for true_type_bearings in [None, Some(false)] {
            for auto_space in [false, true] {
                for (left_bearing, left) in [(90, 90), (15_500, 15_500), (15_990, 50)] {
                    let features = Features {
                        glyph_metrics: [('B', crate::font_export::GlyphMetrics { advance: 500, left_bearing })].into(),
                        components: "C=B".into(),
                        true_type_bearings,
                        ..Default::default()
                    };
                    let case = format!("{true_type_bearings:?}, {auto_space}, {left_bearing}");
                    let mut letters = collect_for_preview(&doc, "", 800, auto_space, 50, &features)?;
                    features.apply(&mut letters).map_err(|error| format!("{case}: {error}"))?;
                    let art = art(&letters, "ABC", &features).map_err(|error| format!("{case}: {error}"))?;
                    let placed = |ch: char| letters[&ch].0.bounding_box().x0 + f64::from(letters.plan.bearing_offset(ch));
                    assert_eq!((placed('B').round(), placed('C').round()), (f64::from(left), f64::from(left)), "{case}");
                    assert_eq!(dashed(&art.fit(400., 120., 80., INK)?), [false, true, true], "{case}");
                }
            }
        }
        Ok(())
    }

    /// The missing characters are those of the glyphs the sample is set with: a base and an accent count as the letter they
    /// make.
    #[test]
    fn the_missing_characters_are_those_of_the_boxes() -> Result<(), String> {
        for (drawn, missing) in [(true, "Z"), (false, "Z\u{C9}")] {
            let doc = drawing(&[("E", true), ("\u{C9}", drawn)])?;
            let (_, art) = preview(&doc, "E\u{301}ZE", &Features::default())?;
            assert_eq!(art.missing().iter().collect::<String>(), missing);
        }
        Ok(())
    }

    /// Artwork that no export can use stops the preview too.
    #[test]
    fn an_open_path_stops_the_preview() -> Result<(), String> {
        let mut doc = drawing(&[("A", true), ("B", false)])?;
        let mut open = BezPath::new();
        open.move_to((620., 100.));
        open.line_to((1000., 100.));
        open.line_to((1000., 700.));
        let (layer, id) = (doc.layers[0].id, doc.alloc_id());
        doc.insert(Some(layer), 0, Node::path(id, PathData::from_bezpath(&open), Appearance::default_art())).map_err(|error| error.to_string())?;
        assert!(collect_for_preview(&doc, "", 800, false, 50, &Features::default()).is_err());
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
