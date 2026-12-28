//! Font specimen PDF (`document.exportFontSpecimen`): the font a Create Font project builds from
//! the document's character artboards, set as vector outlines on US Letter pages. The pages hold
//! the sample text at a ladder of point sizes, the sample at the ends and default of each
//! variation axis, and a grid of every mapped glyph labeled with its code point.

use std::{borrow::Cow, cell::RefCell, collections::HashMap, ops::Range, sync::Arc};

use craft_geom::{Affine, BezPath, PathData, Point, Rect, Shape};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Node, NodeId, NodeKind, TextObject, cancel};
use vectorcraft_text::{
    FontDb,
    edit::{next_cluster, prev_cluster},
    line_breaks,
};

use crate::cmd::{bad, fileio};
use crate::font_export::{Features, KEY, Letters, Placed, ShapeData, proof_font, proof_instance, shape_line};

/// The command.
pub const COMMAND: &str = "document.exportFontSpecimen";
/// The point sizes the sample is set at when none are given.
pub const DEFAULT_SIZES: [f64; 6] = [72., 48., 36., 24., 18., 12.];
/// Most point sizes in a specimen.
const MAX_SIZES: usize = 12;
/// Most glyph outline elements retained across the specimen's pages.
const MAX_OUTLINE_ELEMENTS: usize = 2_000_000;
/// Page width and height (US Letter), in points.
const PAGE: (f64, f64) = (612., 792.);
/// The margin inside each page.
const MARGIN: f64 = 36.;
/// The space between the artboards the pages are laid out on.
const PAGE_GAP: f64 = 20.;
/// The preferred upper limit for the variation axis comparison size.
const COMPARISON_SIZE: f64 = 24.;
/// Columns of the glyph grid.
const GRID_COLUMNS: usize = 8;
/// The size each glyph of the grid is set at.
const GRID_SIZE: f64 = 36.;
/// The size of the labels.
const LABEL_SIZE: f64 = 7.;
/// The size of the section headings.
const HEADING_SIZE: f64 = 11.;
/// The size of the family name at the top of the first page.
const TITLE_SIZE: f64 = 24.;

/// A specimen: its PDF, page count, and point sizes for the sample and axis comparisons.
pub struct Specimen {
    pub bytes: Vec<u8>,
    pub pages: usize,
    pub sizes: Vec<f64>,
    pub comparison_size: Option<f64>,
}

/// An error laying out or exporting the specimen.
#[derive(Debug, thiserror::Error)]
pub enum SpecimenError {
    #[error("{0}")]
    Layout(String),
    #[error(transparent)]
    Cancelled(#[from] cancel::Cancelled),
    #[error(transparent)]
    Pdf(#[from] vectorcraft_pdf::PdfError),
}

impl From<String> for SpecimenError {
    fn from(message: String) -> Self {
        Self::Layout(message)
    }
}

impl From<SpecimenError> for String {
    fn from(error: SpecimenError) -> Self {
        error.to_string()
    }
}

/// Whether `ch` starts a new sample line.
fn is_sample_line_break(ch: char) -> bool {
    matches!(ch, '\n' | '\u{2028}' | '\u{2029}')
}

/// Check that `sample` has 1 to 20 lines of up to 80 characters each.
pub fn check_sample_limits(sample: &str) -> Result<(), String> {
    let mut lines = 1;
    let mut chars = 0;
    for ch in sample.chars() {
        if is_sample_line_break(ch) {
            lines += 1;
            chars = 0;
        } else {
            chars += 1;
        }
        // Carriage returns at the end of a line do not count toward its 80 characters.
        if lines > 20 || (chars > 80 && ch != '\r') {
            return Err("Use 1 to 20 proof lines of up to 80 characters each.".into());
        }
    }
    Ok(())
}

/// The sample lines of `sample`, or of the first 80 mapped characters when it is empty. A sample with more
/// than 20 lines or with a line over 80 characters is an error, also when that line is the only one.
fn sample_lines<'a>(sample: &'a str, letters: &Letters) -> Result<Vec<Cow<'a, str>>, String> {
    let fallback = sample.is_empty().then(|| letters.keys().take(80).collect::<String>());
    check_sample_limits(fallback.as_deref().unwrap_or(sample))?;
    match fallback {
        Some(text) => Ok(text.split(is_sample_line_break).map(|line| Cow::Owned(line.trim_end_matches('\r').to_owned())).collect()),
        None => Ok(sample.split(is_sample_line_break).map(|line| Cow::Borrowed(line.trim_end_matches('\r'))).collect()),
    }
}

fn size_limit_error() -> String {
    format!("Use 1 to {MAX_SIZES} distinct point sizes from 4 to 288.")
}

/// The point sizes `sizes` names: 1 to 12 distinct sizes from 4 to 288 points.
pub fn check_sizes(sizes: &[f64]) -> Result<(), String> {
    if !(1..=MAX_SIZES).contains(&sizes.len()) || sizes.iter().enumerate().any(|(i, pt)| !(4.0..=288.0).contains(pt) || sizes[..i].contains(pt)) {
        return Err(size_limit_error());
    }
    Ok(())
}

/// A pen that collects a glyph outline as a path in font units.
struct Outline(BezPath);
impl Outline {
    /// Keep the drawn segments and measure their tight curve bounds.
    fn finish(self) -> Option<(BezPath, Rect)> {
        self.0.segments().next()?;
        let bounds = self.0.bounding_box();
        Some((self.0, bounds))
    }
}

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to((f64::from(a), f64::from(b)), (f64::from(x), f64::from(y)));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.curve_to((f64::from(a), f64::from(b)), (f64::from(c), f64::from(d)), (f64::from(x), f64::from(y)));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

/// The outline of `glyph` in font units and its bounds; None for a glyph that draws nothing.
pub(crate) fn glyph_outline(face: &ttf_parser::Face<'_>, glyph: ttf_parser::GlyphId) -> Option<(BezPath, Rect)> {
    let mut pen = Outline(BezPath::new());
    let _ = face.outline_glyph(glyph, &mut pen);
    pen.finish()
}

/// The bounds of `glyph`'s outline in font units ([`glyph_outline`]).
fn glyph_bounds(face: &ttf_parser::Face<'_>, glyph: ttf_parser::GlyphId) -> Option<Rect> {
    glyph_outline(face, glyph).map(|(_, bounds)| bounds)
}

/// Trim trailing space and zero-width space clusters from a span.
fn trim_separators(text: &str, start: usize, mut end: usize) -> usize {
    while start < end {
        let prev = prev_cluster(text, end);
        if !matches!(&text[prev..end], " " | "\u{200b}") {
            break;
        }
        end = prev;
    }
    end
}

/// The soft hyphen, drawn as a visible hyphen only where a line breaks after it.
const SOFT_HYPHEN: char = '\u{ad}';

/// One line of a wrapped sample.
struct WrappedLine {
    /// The line's byte offsets in the sample.
    range: Range<usize>,
    /// Whether the line breaks after a soft hyphen, which is then drawn as a visible hyphen.
    hyphenated: bool,
}

/// `text` broken into lines that `fits` accepts: at Unicode line breaks that fall on cluster
/// boundaries, and between the clusters of a span too wide for a line on its own. A line is only
/// measured whole, with each cluster complete. A single cluster too wide for a line is a line of its
/// own, which the caller checks. Spaces and zero-width spaces at the end of a span or of `text` are
/// left out, and a span of nothing but separators that holds a zero-width space adds no line.
/// The ranges are byte offsets in `text`. A break after a soft hyphen marks the line for hyphenation.
fn wrap(text: &str, mut fits: impl FnMut(&WrappedLine) -> Result<bool, String>) -> Result<Vec<WrappedLine>, String> {
    let text = &text[..trim_separators(text, 0, text.len())];
    if text.is_empty() {
        return Ok(vec![WrappedLine { range: 0..0, hyphenated: false }]);
    }
    let mut cluster_end = 0;
    let breaks: Vec<_> = line_breaks(text)
        .filter(|&end| {
            while cluster_end < end {
                cluster_end = next_cluster(text, cluster_end);
            }
            end != 0 && cluster_end == end
        })
        .collect();

    let mut lines = Vec::new();
    let mut line: Option<WrappedLine> = None;
    let mut span_start = 0;
    let mut pending_start = None;
    let mut standalone_break = None;
    let mut break_index = 0;
    'breaks: while let Some(&end) = breaks.get(break_index) {
        break_index += 1;
        let mut span = WrappedLine {
            range: span_start..trim_separators(text, span_start, end),
            hyphenated: end < text.len() && text[..end].ends_with(SOFT_HYPHEN),
        };
        span_start = end;
        if span.range.is_empty() && text[span.range.end..end].contains('\u{200b}') {
            continue;
        }
        span.range.start = pending_start.unwrap_or(span.range.start);
        if let Some(current) = &line {
            let candidate = WrappedLine { range: current.range.start..span.range.end, hyphenated: span.hyphenated };
            if fits(&candidate)? {
                line = Some(candidate);
                pending_start = None;
                standalone_break = None;
                continue;
            }
        }
        let span_fits = fits(&span)?;
        if span.hyphenated && (!span_fits || line.is_some()) {
            // Measure the joined span at the next break with this soft hyphen hidden.
            pending_start = Some(span.range.start);
            if span_fits {
                standalone_break = Some((span, break_index));
            }
            continue;
        }
        pending_start = None;
        lines.extend(line.take().filter(|line| !line.range.is_empty()));
        let fallback = standalone_break.take();
        if span_fits {
            line = Some(span);
            continue;
        }
        if let Some((fallback, next_break)) = fallback {
            span_start = fallback.range.end;
            break_index = next_break;
            lines.push(fallback);
            continue;
        }
        let mut piece = WrappedLine { range: span.range.start..span.range.start, hyphenated: false };
        while piece.range.end < span.range.end {
            let end = next_cluster(text, piece.range.end);
            let mut candidate = WrappedLine { range: piece.range.start..end, hyphenated: false };
            if !piece.range.is_empty() && !fits(&candidate)? {
                let start = piece.range.end;
                lines.push(piece);
                // A soft break later in the span can fit from the new line start, so break selection
                // starts again there.
                let next = breaks.partition_point(|&end| end <= start);
                if next + 1 < break_index {
                    span_start = start;
                    break_index = next;
                    continue 'breaks;
                }
                candidate.range.start = start;
            }
            piece = candidate;
        }
        line = Some(piece);
    }
    lines.extend(line);
    Ok(lines)
}

/// Cache bounds, including glyphs without outlines, for one face at fixed axis values.
fn cache_bounds(lookup: impl Fn(ttf_parser::GlyphId) -> Option<Rect>) -> impl Fn(ttf_parser::GlyphId) -> Option<Rect> {
    let cache = RefCell::new(HashMap::new());
    move |glyph| *cache.borrow_mut().entry(glyph).or_insert_with(|| lookup(glyph))
}

/// The horizontal reach in font units, from the pen's start or the leftmost ink to the rightmost
/// ink or origin of a glyph with an outline.
fn reach(placed: &[Placed], bounds: &impl Fn(ttf_parser::GlyphId) -> Option<Rect>) -> (f64, f64) {
    placed
        .iter()
        .filter_map(|&(glyph, x, _, _)| Some((f64::from(x), bounds(glyph)?)))
        .fold((0., 0.), |(left, right), (x, b)| (left.min(x + b.x0), right.max(x).max(x + b.x1)))
}

/// The label above a sample line, and the heading of the section it starts.
struct Caption<'a> {
    label: &'a str,
    heading: Option<&'a str>,
}

/// The vertical extents and line pitch in points, including positioned glyphs.
fn line_metrics(face: &ttf_parser::Face<'_>, placed: &[Placed], size: f64, bounds: &impl Fn(ttf_parser::GlyphId) -> Option<Rect>) -> (f64, f64, f64) {
    let scale = size / f64::from(face.units_per_em());
    let mut above = f64::from(face.ascender()) * scale;
    let mut below = -f64::from(face.descender()) * scale;
    for &(glyph, _, y, _) in placed {
        if let Some(bounds) = bounds(glyph) {
            above = above.max((bounds.y1 + f64::from(y)) * scale);
            below = below.max(-(bounds.y0 + f64::from(y)) * scale);
        }
    }
    (above, below, (size * 1.2).max(above + below))
}

fn sample_height(pitch: f64, labeled: bool, size: f64) -> Result<f64, String> {
    let height = pitch + if labeled { LABEL_SIZE * 1.6 } else { 0. };
    if height > PAGE.1 - 2. * MARGIN {
        return Err(format!("The sample does not fit on a page at {size} pt."));
    }
    Ok(height)
}

/// The pages being laid out: one artboard and clipping group per page.
struct Pages {
    doc: Document,
    layer: NodeId,
    count: usize,
    art: Vec<Arc<Node>>,
    remaining_outline_elements: usize,
    /// How far down the current page the next block starts.
    y: f64,
}

impl Pages {
    fn new(title: &str) -> Self {
        let mut doc = Document::new(PAGE.0, PAGE.1);
        doc.title = title.to_owned();
        doc.artboards[0].name = "Page 1".into();
        let layer = match doc.default_layer() {
            Some(layer) => layer,
            None => doc.add_layer(Some("Specimen")),
        };
        Self { doc, layer, count: 1, art: Vec::new(), remaining_outline_elements: MAX_OUTLINE_ELEMENTS, y: MARGIN }
    }

    /// The left edge of the current page's content.
    fn left(&self) -> f64 {
        (self.count - 1) as f64 * (PAGE.0 + PAGE_GAP) + MARGIN
    }

    fn width() -> f64 {
        PAGE.0 - 2. * MARGIN
    }

    /// Room for a block `height` tall: a new page when the current page holds art and lacks it.
    fn room(&mut self, height: f64) -> Result<(), String> {
        if self.y > MARGIN && self.y + height > PAGE.1 - MARGIN {
            self.finish_page()?;
            let x = self.count as f64 * (PAGE.0 + PAGE_GAP);
            let mut board = self.doc.artboards[0].clone();
            board.id = self.doc.next_artboard_id();
            self.count += 1;
            board.name = format!("Page {}", self.count);
            board.rect = Rect::new(x, 0., x + PAGE.0, PAGE.1);
            self.doc.artboards.push(board);
            self.y = MARGIN;
        }
        Ok(())
    }

    fn finish_page(&mut self) -> Result<(), String> {
        // The PDF writer can cull each clipping group by its rectangle without measuring its art.
        let rect = self.doc.artboards[self.count - 1].rect;
        let clip = Node::path(self.doc.alloc_id(), PathData::from_bezpath(&rect.to_path(0.1)), Appearance::basic(Paint::None, Paint::None, 0.));
        let children = std::iter::once(Arc::new(clip)).chain(self.art.drain(..)).collect();
        let group = Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: true });
        self.doc.insert(Some(self.layer), usize::MAX, group).map(|_| ()).map_err(|e| e.to_string())
    }

    /// Point type `text` with its baseline at `baseline`, at `size` or smaller to fit `max_width`.
    fn label(&mut self, x: f64, baseline: f64, text: &str, size: f64, max_width: f64) -> Result<(), String> {
        let style = CharStyle { size, leading: Some(size * 1.2), ..Default::default() };
        check_label_coverage(FontDb::global(), text)?;
        let mut t = TextObject::point(Point::new(x, baseline), text, style);
        crate::cmd::typecmd::refresh_bounds(&mut t);
        if let Some(width) = t.cached_bounds.map(|b| b.width()).filter(|&w| w > max_width) {
            let size = size * max_width / width;
            for run in &mut t.runs {
                run.style.size = size;
                run.style.leading = Some(size * 1.2);
            }
            crate::cmd::typecmd::refresh_bounds(&mut t);
        }
        let node = Node::new(self.doc.alloc_id(), NodeKind::Text(Box::new(t)));
        self.art.push(Arc::new(node));
        Ok(())
    }

    /// A heading and the space below it, kept with the `next` points when both fit on one page.
    fn heading(&mut self, text: &str, next: f64) -> Result<(), String> {
        let height = HEADING_SIZE * 2.;
        let together = height + next;
        self.room(if together <= PAGE.1 - 2. * MARGIN { together } else { height })?;
        self.y += HEADING_SIZE * 0.5;
        let (x, baseline) = (self.left(), self.y + HEADING_SIZE);
        self.label(x, baseline, text, HEADING_SIZE, Self::width())?;
        self.y += HEADING_SIZE * 1.5;
        Ok(())
    }

    /// The glyphs `placed` as filled outlines in one group, at `size` with their pen origin at `origin`.
    fn glyphs(&mut self, face: &ttf_parser::Face<'_>, placed: &[Placed], size: f64, origin: Point) -> Result<(), String> {
        let scale = size / f64::from(face.units_per_em());
        let mut children = Vec::with_capacity(placed.len());
        for (glyph, x, y, paint) in placed {
            let Some((path, _)) = glyph_outline(face, *glyph) else { continue };
            self.remaining_outline_elements = self
                .remaining_outline_elements
                .checked_sub(path.elements().len())
                .ok_or("The specimen is too large to export. Use fewer sizes or a shorter sample.")?;
            let at = Affine::new([scale, 0., 0., -scale, origin.x + f64::from(*x) * scale, origin.y - f64::from(*y) * scale]);
            let mut paint = paint.clone();
            if let Paint::Gradient(gradient) = &mut paint {
                gradient.transform(at);
            }
            let paint = Appearance::basic(paint, Paint::None, 0.);
            children.push(Arc::new(Node::path(self.doc.alloc_id(), PathData::from_bezpath(&(at * path)), paint)));
        }
        if !children.is_empty() {
            let group = Node::group(self.doc.alloc_id(), children);
            self.art.push(Arc::new(group));
        }
        Ok(())
    }

    /// A positioned sample line and its optional label, with its heading on the same page when it fits.
    fn sample_line(
        &mut self,
        face: &ttf_parser::Face<'_>,
        placed: &[Placed],
        size: f64,
        left: f64,
        caption: Option<&Caption<'_>>,
        bounds: &impl Fn(ttf_parser::GlyphId) -> Option<Rect>,
    ) -> Result<(), String> {
        let scale = size / f64::from(face.units_per_em());
        let (above, below, pitch) = line_metrics(face, placed, size, bounds);
        let height = sample_height(pitch, caption.is_some(), size)?;
        if let Some(heading) = caption.and_then(|caption| caption.heading) {
            self.heading(heading, height)?;
        }
        self.room(height)?;
        if let Some(caption) = caption {
            self.label(self.left(), self.y + LABEL_SIZE, caption.label, LABEL_SIZE, Self::width())?;
            self.y += LABEL_SIZE * 1.6;
        }
        let origin = Point::new(self.left() - left * scale, self.y + above + (pitch - above - below) / 2.);
        self.glyphs(face, placed, size, origin)?;
        self.y += pitch;
        Ok(())
    }
}

/// Check that text layout can find a face for each character of the label.
fn check_label_coverage(fonts: &FontDb, text: &str) -> Result<(), String> {
    if text.chars().all(|ch| fonts.face_covering(ch).is_some()) {
        Ok(())
    } else {
        Err(format!("The specimen needs a font to draw this label.\n{text}"))
    }
}

/// How far above and below the baseline the font metrics and the font-wide bounds reach at `size`.
fn extent(face: &ttf_parser::Face<'_>, size: f64) -> (f64, f64) {
    let scale = size / f64::from(face.units_per_em());
    let bounds = face.global_bounding_box();
    (f64::from(bounds.y_max.max(face.ascender())) * scale, -f64::from(bounds.y_min.min(face.descender())) * scale)
}

/// Sets text in the font being specimened.
struct Setter<'a> {
    hb: &'a harfrust::FontRef<'a>,
    letters: &'a Letters,
    data: ShapeData<'a>,
}

enum SampleError {
    DoesNotFit(String),
    Other(String),
    Cancelled(cancel::Cancelled),
}

impl From<SampleError> for SpecimenError {
    fn from(error: SampleError) -> Self {
        match error {
            SampleError::DoesNotFit(message) | SampleError::Other(message) => Self::Layout(message),
            SampleError::Cancelled(error) => Self::Cancelled(error),
        }
    }
}

impl Setter<'_> {
    /// `text` set at `size` in `face` at the axis values and with the features of `features`,
    /// wrapped, each line kept whole on a page, below an optional `caption`. With no `pages`,
    /// check that the lines fit without drawing them.
    fn set(
        &self,
        face: &mut ttf_parser::Face<'_>,
        mut pages: Option<&mut Pages>,
        features: &Features,
        text: &str,
        size: f64,
        caption: Option<Caption<'_>>,
    ) -> Result<(), SampleError> {
        cancel::check().map_err(SampleError::Cancelled)?;
        // The outlines are drawn at the same axis values the shaping uses.
        let instance = proof_instance(face, self.hb, self.letters, features).map_err(SampleError::Other)?;
        let face = &*face;
        let shaper = self.data.shaper(self.hb, &instance);
        let bounds = cache_bounds(|glyph| glyph_bounds(face, glyph));
        let scale = size / f64::from(face.units_per_em());
        let limit = Pages::width() / scale;
        let bidi = unicode_bidi::BidiInfo::new(text, None);
        let hyphen = ['\u{2010}', '-'].into_iter().find(|&ch| face.glyph_index(ch).is_some());
        let shape = |line: &WrappedLine| -> Result<(Vec<Placed>, (f64, f64)), String> {
            let mut range = line.range.clone();
            let (mut replaced, adjusted_bidi);
            let bidi = if let Some(hyphen) = hyphen.filter(|_| line.hyphenated) {
                // Keep the full paragraph and its bidi context when shaping the visible hyphen.
                replaced = text.to_owned();
                let start = range.end - SOFT_HYPHEN.len_utf8();
                replaced.replace_range(start..range.end, hyphen.encode_utf8(&mut [0; 4]));
                range.end = start + hyphen.len_utf8();
                adjusted_bidi = unicode_bidi::BidiInfo::new(&replaced, None);
                &adjusted_bidi
            } else {
                &bidi
            };
            let (placed, _) = shape_line(face, &shaper, &self.data, bidi, range, self.letters, features)?;
            let reach = reach(&placed, &bounds);
            Ok((placed, reach))
        };
        let lines = wrap(text, |line| shape(line).map(|(_, (left, right))| right - left <= limit)).map_err(SampleError::Other)?;
        for (index, line) in lines.into_iter().enumerate() {
            cancel::check().map_err(SampleError::Cancelled)?;
            let (placed, (left, right)) = shape(&line).map_err(SampleError::Other)?;
            if right - left > limit {
                return Err(SampleError::DoesNotFit(format!("The sample does not fit across the page at {size} pt.\n{}", &text[line.range])));
            }
            let caption = caption.as_ref().filter(|_| index == 0);
            if let Some(pages) = pages.as_deref_mut() {
                pages.sample_line(face, &placed, size, left, caption, &bounds).map_err(SampleError::Other)?;
            } else {
                let (_, _, pitch) = line_metrics(face, &placed, size, &bounds);
                sample_height(pitch, caption.is_some(), size).map_err(SampleError::DoesNotFit)?;
            }
        }
        if let Some(pages) = pages {
            pages.y += size * 0.4;
        }
        Ok(())
    }
}

/// The caption for a variation axis value, including the exported name of a named weight instance.
fn axis_caption(tag: ttf_parser::Tag, value: f32, letters: &Letters) -> String {
    match &tag.to_bytes() {
        b"wght" => match letters.plan.weight_instances.get(&(value.round() as u16)) {
            Some(name) => format!("Weight {value} · {}", letters.plan.style.instance_name(name)),
            None => format!("Weight {value}"),
        },
        b"wdth" => format!("Width {value}"),
        b"slnt" => format!("Slant {value}"),
        b"opsz" => format!("Optical size {value}"),
        bytes => format!("{} {value}", String::from_utf8_lossy(bytes)),
    }
}

/// `features` with the preview set to `value` on axis `tag` and to its default on the others.
fn at_axis(features: &Features, axes: &[ttf_parser::VariationAxis], tag: ttf_parser::Tag, value: f32) -> Features {
    let mut variant = features.clone();
    for axis in axes {
        let v = if axis.tag == tag { value } else { axis.def_value };
        match &axis.tag.to_bytes() {
            b"wght" => variant.preview_weight = v.round() as u16,
            b"wdth" => variant.preview_width = v.round() as u8,
            b"slnt" => variant.preview_slant = v.round() as i8,
            b"opsz" => variant.preview_optical_size = Some(v.round() as u16),
            _ => {}
        }
    }
    variant
}

/// The caption and the preview settings of each named instance at an optical size of its own.
fn located_instances(letters: &Letters, features: &Features) -> Vec<(String, Features)> {
    let instances = letters.plan.location_instances.iter();
    instances
        .map(|instance| {
            let name = letters.plan.style.instance_name(&instance.name);
            let label = format!("Weight {} · Optical size {} · {name}", instance.weight, instance.optical_size);
            let variant = Features {
                preview_weight: instance.weight,
                preview_width: 100,
                preview_slant: 0,
                preview_optical_size: Some(instance.optical_size),
                ..features.clone()
            };
            (label, variant)
        })
        .collect()
}

/// The glyph `ch` maps to in `face`, or its color layers in the preview palette, at the pen origin.
fn cell_glyphs(face: &ttf_parser::Face<'_>, letters: &Letters, features: &Features, ch: char) -> Result<Vec<Placed>, String> {
    let glyph = |c: char| face.glyph_index(c).ok_or_else(|| format!("The font has no glyph for this character.\n{c}"));
    match letters.plan.layers.get(&ch) {
        Some(layers) => layers
            .iter()
            .enumerate()
            .map(|(index, &(layer, color))| {
                Ok((glyph(layer)?, 0., 0., crate::font_gradients::proof_paint(letters, features.preview_palette, ch, index, layer, color)))
            })
            .collect(),
        None => Ok(vec![(glyph(ch)?, 0., 0., Paint::solid(Color::BLACK))]),
    }
}

/// The specimen as a document of one artboard per page, with the sample and axis comparison sizes.
pub fn specimen_document(
    letters: &Letters,
    family: &str,
    pairs: &str,
    sample: &str,
    features: &Features,
    sizes: Option<&[f64]>,
) -> Result<(Document, Vec<f64>, Option<f64>), SpecimenError> {
    cancel::check()?;
    let defaults = sizes.is_none();
    let sizes = sizes.unwrap_or(&DEFAULT_SIZES);
    check_sizes(sizes)?;
    let lines = sample_lines(sample, letters)?;
    let bytes = proof_font(letters, family, pairs)?;
    let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
    let hb = harfrust::FontRef::from_index(&bytes, 0).map_err(|e| e.to_string())?;
    let axes: Vec<_> = face.variation_axes().into_iter().collect();
    let mut comparisons = Vec::new();
    for axis in &axes {
        let mut values = vec![axis.min_value, axis.def_value, axis.max_value];
        if &axis.tag.to_bytes() == b"wght" {
            values.extend(letters.plan.weight_instances.keys().map(|&weight| f32::from(weight)));
        }
        values.sort_by(f32::total_cmp);
        values.dedup();
        for value in values {
            let label = axis_caption(axis.tag, value, letters);
            comparisons.push((label, at_axis(features, &axes, axis.tag, value)));
        }
    }
    comparisons.extend(located_instances(letters, features));
    cancel::check()?;
    let setter = Setter { hb: &hb, letters, data: ShapeData::new(&face, &hb, letters) };
    let family = family.trim();
    let mut pages = Pages::new(&format!("{family} Specimen"));
    pages.y += TITLE_SIZE;
    let left = pages.left();
    pages.label(left, pages.y, family, TITLE_SIZE, Pages::width())?;
    pages.y += TITLE_SIZE * 0.6;
    let summary = format!("{} · {} glyphs · {} units per em", features.style.label(), letters.len(), face.units_per_em());
    pages.label(left, pages.y + LABEL_SIZE * 1.4, &summary, LABEL_SIZE * 1.4, Pages::width())?;
    pages.y += LABEL_SIZE * 3.;

    let first = lines.iter().find(|line| !line.trim().is_empty()).map_or("", |line| line.as_ref());
    let mut used_sizes = Vec::new();
    for (size_index, &size) in sizes.iter().enumerate() {
        let label = format!("{size} pt");
        let heading = used_sizes.is_empty().then_some("Sizes");
        let set_sample = |face: &mut ttf_parser::Face<'_>, mut pages: Option<&mut Pages>| {
            for (index, line) in lines.iter().enumerate() {
                let caption = (index == 0).then_some(Caption { label: &label, heading });
                setter.set(face, pages.as_deref_mut(), features, line, size, caption)?;
            }
            Ok(())
        };
        if defaults {
            match set_sample(&mut face, None) {
                Ok(()) => {}
                Err(SampleError::DoesNotFit(_)) if !used_sizes.is_empty() || size_index + 1 < sizes.len() => continue,
                Err(error) => return Err(error.into()),
            }
        }
        set_sample(&mut face, Some(&mut pages))?;
        used_sizes.push(size);
    }

    let mut comparison_size = None;
    if !comparisons.is_empty() {
        let mut candidates = used_sizes.clone();
        candidates.sort_by(f64::total_cmp);
        let preferred = candidates.partition_point(|&size| size <= COMPARISON_SIZE);
        let mut smallest_error = None;
        for &size in candidates[..preferred].iter().rev().chain(&candidates[preferred..]) {
            let fit = comparisons
                .iter()
                .try_for_each(|(label, variant)| setter.set(&mut face, None, variant, first, size, Some(Caption { label, heading: None })));
            match fit {
                Ok(()) => {
                    for (index, (label, variant)) in comparisons.iter().enumerate() {
                        let caption = Caption { label, heading: (index == 0).then_some("Variation axes") };
                        setter.set(&mut face, Some(&mut pages), variant, first, size, Some(caption))?;
                    }
                    smallest_error = None;
                    comparison_size = Some(size);
                    break;
                }
                Err(SampleError::DoesNotFit(error)) => {
                    if candidates.first() == Some(&size) {
                        smallest_error = Some(error);
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        if let Some(error) = smallest_error {
            return Err(SpecimenError::Layout(error));
        }
    }

    proof_instance(&mut face, &hb, letters, features)?;
    glyph_grid(&mut pages, &face, letters, features)?;
    pages.finish_page()?;
    Ok((pages.doc, used_sizes, comparison_size))
}

/// Draw each mapped glyph with its color layers at the current axis values, without shaping.
fn glyph_grid(pages: &mut Pages, face: &ttf_parser::Face<'_>, letters: &Letters, features: &Features) -> Result<(), SpecimenError> {
    let cell_w = Pages::width() / GRID_COLUMNS as f64;
    // A font taller than one and a half em is drawn smaller, so a row stays that tall at most.
    let (above, below) = extent(face, GRID_SIZE);
    let grid_size = GRID_SIZE * (GRID_SIZE * 1.5 / (above + below)).min(1.);
    let (above, below) = extent(face, grid_size);
    let em = f64::from(face.units_per_em());
    let cell_h = above + below + LABEL_SIZE * 2.4;
    pages.heading("Glyphs", cell_h)?;
    let mut column = 0;
    for &ch in letters.keys() {
        cancel::check()?;
        if column == 0 {
            pages.room(cell_h)?;
        }
        let x = pages.left() + column as f64 * cell_w;
        let cell = Rect::new(x, pages.y, x + cell_w, pages.y + cell_h);
        let frame = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(200, 200, 200)), 0.5);
        let node = Node::path(pages.doc.alloc_id(), PathData::from_bezpath(&cell.to_path(0.1)), frame);
        pages.art.push(Arc::new(node));
        let placed = cell_glyphs(face, letters, features, ch)?;
        let ink = placed.iter().filter_map(|&(glyph, ..)| glyph_bounds(face, glyph)).reduce(|a, b| a.union(b)).unwrap_or(Rect::ZERO);
        // A glyph wider than its cell, or taller than the row above or below its baseline, is drawn
        // smaller to fit it.
        let mut scale = (grid_size / em).min((cell_w - 6.) / ink.width().max(1.));
        if ink.y1 > 0. {
            scale = scale.min(above / ink.y1);
        }
        if ink.y0 < 0. {
            scale = scale.min(below / -ink.y0);
        }
        let origin = Point::new(cell.center().x - ink.center().x * scale, pages.y + above);
        let size = scale * em;
        pages.glyphs(face, &placed, size, origin)?;
        let code = format!("U+{:04X}", u32::from(ch));
        pages.label(x + 3., cell.y1 - LABEL_SIZE * 0.6, &code, LABEL_SIZE, cell_w - 6.)?;
        column += 1;
        if column == GRID_COLUMNS {
            column = 0;
            pages.y += cell_h;
        }
    }
    Ok(())
}

/// The specimen PDF.
pub fn specimen(
    letters: &Letters,
    family: &str,
    pairs: &str,
    sample: &str,
    features: &Features,
    sizes: Option<&[f64]>,
) -> Result<Specimen, SpecimenError> {
    let (doc, sizes, comparison_size) = specimen_document(letters, family, pairs, sample, features, sizes)?;
    let mut options = vectorcraft_pdf::PdfOptions { title: Some(doc.title.clone()), ..Default::default() };
    options.settings.advanced.outline_text = true;
    let bytes = crate::export_pdf(&doc, &options)?;
    Ok(Specimen { bytes, pages: doc.artboards.len(), sizes, comparison_size })
}

/// Read the requested sizes and check their count, range, and uniqueness.
fn parse_sizes(p: &Value) -> crate::Result<Option<Vec<f64>>> {
    let Some(value) = p.get("sizes") else { return Ok(None) };
    let invalid_list = || bad(COMMAND, "sizes must be a list of point sizes.");
    let array = value.as_array().ok_or_else(invalid_list)?;
    if array.len() > MAX_SIZES {
        return Err(bad(COMMAND, size_limit_error()));
    }
    let sizes = array.iter().map(Value::as_f64).collect::<Option<Vec<_>>>().ok_or_else(invalid_list)?;
    check_sizes(&sizes).map_err(|e| bad(COMMAND, e))?;
    Ok(Some(sizes))
}

/// Check the specimen's option names and `acknowledgeLoss`, and read its sizes.
fn parse_options(p: &Value) -> crate::Result<Option<Vec<f64>>> {
    const C: &str = COMMAND;
    let params = p.as_object().ok_or_else(|| bad(C, "Specify font specimen options."))?;
    let allowed = ["family", "sequence", "baseline", "pairs", "sample", "autoSpace", "margin", "features", "sizes", "path", "acknowledgeLoss"];
    if let Some(key) = params.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(bad(C, format!("Unknown font specimen option {key}.")));
    }
    crate::font_export::check_acknowledge_loss(p, C)?;
    parse_sizes(p)
}

/// Check the specimen params that do not depend on the document: option names, sizes, and the
/// font settings given in `p`.
pub(crate) fn check_explicit_options(p: &Value) -> crate::Result<()> {
    parse_options(p)?;
    let options = crate::font_export::parse_font_options(p, None, COMMAND, true, true)?;
    check_sample_limits(options.sample).map_err(|e| bad(COMMAND, e))?;
    crate::font_export::check_font_option_syntax(&options, COMMAND)
}

/// `document.exportFontSpecimen`: the font settings as `document.exportFont` reads them, plus `sizes`.
pub(crate) fn command(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    use crate::font_export::{FontOptions, parse_font_options};

    const C: &str = COMMAND;
    let sizes = parse_options(p)?;
    let path = p.get("path").map(|v| v.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(C, "Specify a nonempty path."))).transpose()?;
    if let Some(dest) = path {
        crate::file_access::check_write_unrecorded(dest).map_err(crate::EngineError::Other)?;
        // A drawing saved under a new name keeps the file it was read from in `links_from`.
        if session
            .documents()
            .iter()
            .flat_map(|doc| [doc.path.as_deref(), doc.links_from.as_deref()])
            .flatten()
            .any(|path| fileio::same_file(path, dest))
        {
            return Err(bad(C, "Choose a specimen destination other than an open drawing."));
        }
        for doc in session.documents() {
            fileio::check_not_lossy_overwrite(doc, dest, p, C)?;
        }
    }
    let st = session.doc()?;
    let saved = st.doc.unknown.get(KEY);
    let FontOptions { family, sequence, pairs, sample, baseline, auto_space, margin, features } = parse_font_options(p, saved, C, true, true)?;
    let family = family.ok_or_else(|| bad(C, "Specify a font family."))?;
    let mut letters =
        crate::font_export::collect_with_metrics(&st.doc, sequence, baseline, auto_space, margin, &features, "ttf").map_err(|e| bad(C, e))?;
    features.apply(&mut letters).map_err(|e| bad(C, e))?;
    let result = specimen(&letters, family, pairs, sample, &features, sizes.as_deref()).map_err(|error| match error {
        SpecimenError::Cancelled(_) | SpecimenError::Pdf(vectorcraft_pdf::PdfError::Cancelled) => crate::EngineError::Cancelled,
        error => bad(C, error),
    })?;
    let output = fileio::write_or_return(
        path,
        &result.bytes,
        json!({"format": "pdf", "pages": result.pages, "glyphs": letters.len(), "sizes": result.sizes, "comparisonSize": result.comparison_size}),
    )?;
    if path.is_some() {
        session.journal_query();
    }
    Ok(output)
}

#[cfg(test)]
mod tests;
