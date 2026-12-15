use crate::cmd::{
    bad, fileio,
    newdoc::{side_error, side_in_range},
};
use crate::font_design::GLYPH_LIMIT_ERROR;
pub use crate::font_design::{Letters, MAX_MAPPED_GLYPHS};
pub use crate::font_opentype::{Features, Style};
use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape};
use serde_json::{Value, json};
use std::ops::{Range, RangeInclusive};
use vectorcraft_doc::{ARTBOARD_GAP, Appearance, ArtboardSide, Document, MAX_COORD, Node, NodeKind, SymbolBoxes};

pub const KEY: &str = "vectorcraftFontDesign";
pub const MAX_KERNING_PAIRS: usize = crate::font_design::MAX_PAIRS;
const GLYPH_ADVANCE_RANGE: RangeInclusive<f64> = 1.0..=16000.;
pub const ARTBOARD_NAME_MAPPING_GUIDANCE: &str = "Rename each glyph artboard to match its character in the sequence, then clear the character sequence and save font settings before adding a glyph artboard.";

pub fn validate(letters: &Letters, family: &str, pairs: &str) -> Result<(), String> {
    crate::font_design::validate_settings(letters, family, pairs)
}

pub fn kerning_pairs(input: &str) -> Result<Vec<(char, char, i16)>, String> {
    crate::font_design::parse_pairs(input)
}

pub fn group_kerning(mapped: &[(char, usize)], input: &str, left: &str, right: &str, adjustment: i16) -> Result<String, String> {
    let is_mapped = |ch: char| mapped.binary_search_by_key(&ch, |(key, _)| *key).is_ok();
    let groups = |text: &str| -> Result<Vec<char>, String> {
        let mut members = std::collections::BTreeSet::new();
        for ch in text.chars() {
            if ch.is_whitespace()
                || ch.is_control()
                || matches!(ch, '\u{fffe}' | '\u{ffff}')
                || !is_mapped(ch)
                || !members.insert(ch)
                || members.len() > 64
            {
                return Err("Enter up to 64 distinct mapped characters per kerning group.".into());
            }
        }
        if members.is_empty() {
            return Err("Enter characters in both kerning groups.".into());
        }
        Ok(members.into_iter().collect())
    };
    let (left, right) = (groups(left)?, groups(right)?);
    let mut pairs = std::collections::BTreeMap::new();
    for (a, b, delta) in kerning_pairs(input)? {
        if !is_mapped(a) || !is_mapped(b) {
            return Err("Correct unmapped kerning characters before editing groups.".into());
        }
        if pairs.insert((a, b), delta).is_some() {
            return Err("Correct duplicate kerning rules before editing groups.".into());
        }
    }
    let mut changed = false;
    for a in left {
        for &b in &right {
            changed |= pairs.insert((a, b), adjustment) != Some(adjustment);
            if pairs.len() > MAX_KERNING_PAIRS {
                return Err("Use at most 10,920 kerning pairs.".into());
            }
        }
    }
    if !changed {
        return Ok(input.to_owned());
    }
    Ok(pairs.into_iter().map(|((a, b), delta)| format!("{a}{b} {delta}")).collect::<Vec<_>>().join(", "))
}

pub fn glyph_artboards(doc: &Document, sequence: &str) -> Result<Vec<(char, usize)>, String> {
    if !sequence.is_empty() && sequence.chars().count() != doc.artboards.len() {
        return Err("Enter one character for each artboard, in artboard order.".into());
    }
    let mut chars = sequence.chars();
    let mut glyphs = std::collections::BTreeMap::new();
    for (index, board) in doc.artboards.iter().enumerate() {
        let name = board.name.trim();
        let character = if let Some(ch) = chars.next() {
            ch
        } else if let Some(code) = name.strip_prefix("U+") {
            u32::from_str_radix(code, 16).ok().and_then(char::from_u32).ok_or("Invalid Unicode artboard name.")?
        } else if name.chars().count() == 1 {
            name.chars().next().ok_or("Missing character.")?
        } else {
            continue;
        };
        if !supported_glyph(character) {
            return Err(format!("Use a supported character for each glyph artboard.\nU+{:04X}", u32::from(character)));
        }
        if glyphs.insert(character, index).is_some() {
            return Err(format!("Multiple artboards map to this character.\n{character}"));
        }
    }
    Ok(glyphs.into_iter().collect())
}

#[derive(Default, serde::Serialize)]
pub struct Coverage {
    pub missing: Vec<char>,
    pub unsupported: Vec<char>,
}

fn supported_glyph(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_control() && !matches!(ch, '\u{fffe}' | '\u{ffff}')
}

pub fn glyph_coverage(mapped: &[(char, usize)], sample: &str) -> Coverage {
    let mut seen = std::collections::BTreeSet::new();
    let mut coverage = Coverage::default();
    for ch in sample.chars().filter(|ch| seen.insert(*ch)) {
        if matches!(ch, ' ' | '\r' | '\n') {
            continue;
        }
        if !supported_glyph(ch) {
            coverage.unsupported.push(ch);
        } else if mapped.binary_search_by_key(&ch, |(key, _)| *key).is_err() {
            coverage.missing.push(ch);
        }
    }
    coverage
}

pub(crate) fn coverage(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.fontCoverage";
    let options = p.as_object().ok_or_else(|| bad(CMD, "Specify font coverage options."))?;
    if options.keys().any(|key| !matches!(key.as_str(), "characters" | "sequence")) {
        return Err(bad(CMD, "Unknown font coverage option."));
    }
    let doc = &session.doc()?.doc;
    let sequence = p
        .get("sequence")
        .or_else(|| doc.unknown.get(KEY).and_then(|settings| settings.get("sequence")))
        .map(|value| value.as_str().ok_or_else(|| bad(CMD, "The character sequence must be text.")))
        .transpose()?
        .unwrap_or("");
    let characters = p.get("characters").and_then(Value::as_str).ok_or_else(|| bad(CMD, "Enter characters to check."))?;
    let mapped = glyph_artboards(doc, sequence).map_err(|error| bad(CMD, error))?;
    let summary = glyph_coverage(&mapped, characters);
    let glyphs: Vec<_> = mapped.iter().map(|(ch, index)| json!({"character": ch, "index": index})).collect();
    Ok(json!({"glyphs": glyphs, "missing": summary.missing, "unsupported": summary.unsupported}))
}

/// Adding an artboard would leave a saved positional mapping one character short.
pub fn require_saved_artboard_name_mapping(doc: &Document) -> Result<(), &'static str> {
    let sequence = doc.unknown.get(KEY).and_then(|settings| settings.get("sequence"));
    sequence.is_none_or(|value| value.as_str() == Some("")).then_some(()).ok_or(ARTBOARD_NAME_MAPPING_GUIDANCE)
}

pub(crate) fn add_glyph_artboard(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.addGlyphArtboard";
    let mut chars = p.get("character").and_then(Value::as_str).unwrap_or_default().chars();
    let ch =
        chars.next().filter(|&ch| supported_glyph(ch) && chars.next().is_none()).ok_or_else(|| bad(CMD, "Enter one supported glyph character."))?;
    let params = plan_glyph_artboard(&session.doc()?.doc, ch)?;
    crate::cmd::layer::artboard_new(session, &params)
}

fn plan_glyph_artboard(doc: &Document, ch: char) -> crate::Result<Value> {
    const CMD: &str = "document.addGlyphArtboard";
    let doc = &*doc.without_edit_modes();
    require_saved_artboard_name_mapping(doc).map_err(|error| bad(CMD, error))?;
    let mapped = glyph_artboards(doc, "").map_err(|error| bad(CMD, error))?;
    if mapped.binary_search_by_key(&ch, |&(glyph, _)| glyph).is_ok() {
        return Err(bad(CMD, "An artboard already maps to this character."));
    }
    if mapped.len() >= MAX_MAPPED_GLYPHS {
        return Err(bad(CMD, GLYPH_LIMIT_ERROR));
    }
    let index = mapped.first().map_or(0, |&(_, index)| index);
    let source = doc.artboards.get(index).map_or(Rect::new(0., 0., 612., 792.), |board| board.rect);
    let artwork_bounds = glyph_artwork_bounds(doc);
    let rect = glyph_artboard_room(doc, source, &artwork_bounds)?;
    let width = glyph_copy_width(doc, source, rect, &artwork_bounds);
    let name = format!("U+{:04X}", u32::from(ch));
    Ok(json!({"name": name, "x": rect.x0, "y": rect.y0, "width": width, "height": source.height()}))
}

fn glyph_copy_width(doc: &Document, source: Rect, rect: Rect, artwork_bounds: &[Rect]) -> f64 {
    let source_width = source.width();
    let target = rounded_advance(source_width, source.height());
    let stored = rounded_advance(rect.width(), rect.height());
    if !GLYPH_ADVANCE_RANGE.contains(&target) || stored == target {
        return source_width;
    }
    let edge = if stored < target { rect.x1.next_up() } else { rect.x1.next_down() };
    let width = edge - rect.x0;
    // Check the rectangle reconstructed by artboard.new from the supplied width.
    let adjusted = Rect::new(rect.x0, rect.y0, rect.x0 + width, rect.y1);
    let adjusted_advance = rounded_advance(adjusted.width(), adjusted.height());
    if !side_in_range(width) || !side_in_range(adjusted.width()) || adjusted.x1 > MAX_COORD || adjusted_advance != target {
        return source_width;
    }
    if adjusted.x1 > rect.x1
        && (doc.artboards.iter().any(|board| adjusted.intersect(board.rect).size().min_side() > 0.)
            || artwork_bounds.iter().any(|&bounds| adjusted.intersect(bounds).size().min_side() > 0.))
    {
        return source_width;
    }
    width
}

fn glyph_artwork_bounds(doc: &Document) -> Vec<Rect> {
    let mut obstacles = Vec::new();
    let canvas = Rect::new(-MAX_COORD, -MAX_COORD, MAX_COORD, MAX_COORD);
    let symbols = doc.symbol_boxes();
    let sources = outline_sources(doc, &symbols, |source, strokes| {
        let mut paint = source.node.visual_bounds_with(&symbols);
        for appearance in strokes {
            paint = craft_geom::union_opt(paint, source.node.painted_by_container(appearance, Some(&symbols)));
        }
        (source.bounds, paint)
    });
    for (bounds, paint) in sources {
        if !bounds.is_finite() {
            continue;
        }
        let center = bounds.center();
        // A line can have a zero-area geometric box and still supply artwork to the glyph.
        let bounds = if bounds.is_zero_area() { bounds.inflate(0.01, 0.01) } else { bounds };
        obstacles.push(paint.filter(Rect::is_finite).map_or(bounds, |paint| bounds.union(paint)));
        // Export uses half-open bounds and a center can round to the right or bottom edge.
        if !bounds.contains(center) && canvas.contains(center) {
            obstacles.push(Rect::new(center.x, center.y, center.x.next_up(), center.y.next_up()));
        }
    }
    obstacles
}

fn glyph_artboard_room(doc: &Document, source: Rect, artwork_bounds: &[Rect]) -> crate::Result<Rect> {
    let (width, height) = (source.width(), source.height());
    if !side_in_range(width) || !side_in_range(height) {
        return Err(side_error("artboard.new", doc.units));
    }
    let at = |x, y| Rect::new(x, y, x + width, y + height);
    let mut obstacles: Vec<_> = doc.artboards.iter().map(|board| board.rect).collect();
    let canvas = Rect::new(-MAX_COORD, -MAX_COORD, MAX_COORD, MAX_COORD);
    obstacles.extend_from_slice(artwork_bounds);
    let usable = |r: Rect| {
        r.x0 >= canvas.x0 && r.y0 >= canvas.y0 && r.x1 <= canvas.x1 && r.y1 <= canvas.y1 && side_in_range(r.width()) && side_in_range(r.height())
    };
    let right = doc.artboards.iter().map(|board| board.rect.x1).reduce(f64::max).unwrap_or(source.x1);
    let preferred = at(right + ARTBOARD_GAP, source.y0);
    if usable(preferred) && obstacles.iter().all(|r| !(preferred.x0 < r.x1 && preferred.x1 > r.x0 && preferred.y0 < r.y1 && preferred.y1 > r.y0)) {
        return Ok(preferred);
    }
    let pasteboard = if doc.artboards.is_empty() { artwork_bounds.iter().copied().reduce(|a, b| a.union(b)) } else { None };
    let neighbors = doc.artboards.iter().map(|board| board.rect).chain(pasteboard).flat_map(|r| {
        ArtboardSide::ALL.into_iter().map(move |side| match side {
            ArtboardSide::Bottom => at(r.x0, r.y1 + ARTBOARD_GAP),
            ArtboardSide::Left => at(r.x0 - width - ARTBOARD_GAP, r.y0),
            ArtboardSide::Top => at(r.x0, r.y0 - height - ARTBOARD_GAP),
            ArtboardSide::Right => at(r.x1 + ARTBOARD_GAP, r.y0),
        })
    });
    first_free_neighbor(&obstacles, neighbors.filter(|&r| usable(r)), width, height)
        .or_else(|| {
            // Look within one glyph size and the usual gap of the source before sweeping the canvas.
            let nearby = source.inflate(width + ARTBOARD_GAP, height + ARTBOARD_GAP).intersect(canvas);
            first_free_artboard_rect(&obstacles, nearby, width, height).or_else(|| first_free_artboard_rect(&obstacles, canvas, width, height))
        })
        .ok_or_else(|| crate::EngineError::Other("There is no room on the canvas for the glyph artboard.".into()))
}

fn first_free_neighbor(obstacles: &[Rect], candidates: impl Iterator<Item = Rect>, width: f64, height: f64) -> Option<Rect> {
    let mut candidates: Vec<_> = candidates.enumerate().collect();
    if candidates.is_empty() {
        return None;
    }
    // Sweep in x order, then choose the free slot with the earliest original position.
    candidates.sort_unstable_by(|(_, a), (_, b)| a.x0.total_cmp(&b.x0));
    let xs: Vec<_> = candidates.iter().map(|(_, r)| r.x0).collect();
    let mut ys: Vec<_> = candidates.iter().map(|(_, r)| r.y0).collect();
    ys.sort_unstable_by(f64::total_cmp);
    ys.dedup();
    let mut sweep = GlyphColumnSweep::new(obstacles, &xs, &ys, width, height);
    candidates
        .into_iter()
        .enumerate()
        .filter_map(|(column, (order, rect))| {
            let top = ys.partition_point(|&y| y < rect.y0);
            let coverage = sweep.advance(column);
            GlyphTopCoverage::is_clear(coverage, 0..ys.len(), top).then_some((order, rect))
        })
        .min_by_key(|&(order, _)| order)
        .map(|(_, rect)| rect)
}

#[derive(Clone, Copy, Default)]
struct GlyphTopCoverage {
    // Obstacles that cover this entire span and were counted at this node.
    count: usize,
    covered: bool,
}

impl GlyphTopCoverage {
    fn update(tree: &mut [Self], node: usize, span: Range<usize>, blocked: &Range<usize>, entering: bool) {
        let leaf = span.len() == 1;
        if blocked.start <= span.start && span.end <= blocked.end {
            if entering {
                tree[node].count += 1;
            } else {
                tree[node].count -= 1;
            }
        } else {
            let mid = span.start + span.len() / 2;
            if blocked.start < mid {
                Self::update(tree, node * 2, span.start..mid, blocked, entering);
            }
            if blocked.end > mid {
                Self::update(tree, node * 2 + 1, mid..span.end, blocked, entering);
            }
        }
        tree[node].covered = tree[node].count > 0 || (!leaf && tree[node * 2].covered && tree[node * 2 + 1].covered);
    }

    fn first_clear(tree: &[Self], mut span: Range<usize>) -> Option<usize> {
        if tree[1].covered {
            return None;
        }
        let mut node = 1;
        while span.len() > 1 {
            let mid = span.start + span.len() / 2;
            node *= 2;
            if tree[node].covered {
                node += 1;
                span.start = mid;
            } else {
                span.end = mid;
            }
        }
        Some(span.start)
    }

    fn is_clear(tree: &[Self], mut span: Range<usize>, top: usize) -> bool {
        let mut node = 1;
        while !tree[node].covered && span.len() > 1 {
            let mid = span.start + span.len() / 2;
            node *= 2;
            if top < mid {
                span.end = mid;
            } else {
                node += 1;
                span.start = mid;
            }
        }
        !tree[node].covered
    }
}

struct GlyphColumnSweep {
    events: std::iter::Peekable<std::vec::IntoIter<(usize, bool, Range<usize>)>>,
    tree: Vec<GlyphTopCoverage>,
    tops: usize,
}

impl GlyphColumnSweep {
    fn new(obstacles: &[Rect], xs: &[f64], ys: &[f64], width: f64, height: f64) -> Self {
        // Each obstacle blocks a contiguous range of tops for a contiguous range of columns.
        // The strict comparisons allow edge contact and exclude artwork centers on the far edge.
        let mut events = Vec::new();
        for r in obstacles {
            let enter = xs.partition_point(|x| x + width <= r.x0);
            let leave = xs.partition_point(|&x| x < r.x1);
            let top = ys.partition_point(|y| y + height <= r.y0);
            let bottom = ys.partition_point(|&y| y < r.y1);
            if enter < leave && top < bottom {
                events.push((enter, true, top..bottom));
                events.push((leave, false, top..bottom));
            }
        }
        events.sort_unstable_by_key(|&(column, _, _)| column);
        Self { events: events.into_iter().peekable(), tree: vec![GlyphTopCoverage::default(); 2 * ys.len().next_power_of_two()], tops: ys.len() }
    }

    fn advance(&mut self, column: usize) -> &[GlyphTopCoverage] {
        while let Some((_, entering, blocked)) = self.events.next_if(|&(at, _, _)| at == column) {
            GlyphTopCoverage::update(&mut self.tree, 1, 0..self.tops, &blocked, entering);
        }
        &self.tree
    }
}

fn glyph_span_lower_bound(min: f64, size: f64) -> f64 {
    if min >= 0. || min + size > min {
        return min;
    }
    // A side can round up when it reaches at least half the gap to the next float.
    // That gap never grows as negative starts approach zero, so binary search
    // the ordered bit patterns of their magnitudes.
    let (mut low, mut high) = (0, (-min).to_bits());
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let x = -f64::from_bits(mid);
        if x.next_up() - x <= 2. * size {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    -f64::from_bits(low)
}

fn first_free_artboard_rect(obstacles: &[Rect], area: Rect, width: f64, height: f64) -> Option<Rect> {
    // Sweep the area and obstacle ends, advancing each start past any rounding collapse.
    let candidates = |min, max, edge: fn(&Rect) -> f64, size| {
        let lower = glyph_span_lower_bound(min, size);
        let mut starts: Vec<_> = std::iter::once(lower)
            .chain(obstacles.iter().map(edge).filter(|&x| x > lower))
            // At a midpoint, rounding to even can collapse one start and advance the next.
            .map(|x| if x + size == x { x.next_up() } else { x })
            .filter(|&x| x + size <= max && side_in_range((x + size) - x))
            .collect();
        starts.sort_unstable_by(f64::total_cmp);
        starts.dedup();
        starts
    };
    let xs = candidates(area.x0, area.x1, |r| r.x1, width);
    let ys = candidates(area.y0, area.y1, |r| r.y1, height);
    if xs.is_empty() || ys.is_empty() {
        return None;
    }

    let mut sweep = GlyphColumnSweep::new(obstacles, &xs, &ys, width, height);
    xs.into_iter().enumerate().find_map(|(column, x)| {
        GlyphTopCoverage::first_clear(sweep.advance(column), 0..ys.len()).map(|i| Rect::new(x, ys[i], x + width, ys[i] + height))
    })
}

pub(crate) fn kerning_group(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.groupKerning";
    let options = p.as_object().ok_or_else(|| bad(CMD, "Specify kerning group options."))?;
    if options.keys().any(|key| !matches!(key.as_str(), "left" | "right" | "adjustment" | "pairs" | "sequence")) {
        return Err(bad(CMD, "Unknown kerning group option."));
    }
    let doc = &session.doc()?.doc;
    let text = |key| -> crate::Result<Option<&str>> {
        p.get(key)
            .or_else(|| doc.unknown.get(KEY).and_then(|settings| settings.get(key)))
            .map(|value| value.as_str().ok_or_else(|| bad(CMD, format!("{key} must be text."))))
            .transpose()
    };
    let mapped = glyph_artboards(doc, text("sequence")?.unwrap_or("")).map_err(|error| bad(CMD, error))?;
    let delta = p
        .get("adjustment")
        .and_then(Value::as_i64)
        .and_then(|n| i16::try_from(n).ok())
        .ok_or_else(|| bad(CMD, "Enter an integer adjustment from -32,768 to 32,767."))?;
    let result = group_kerning(&mapped, text("pairs")?.unwrap_or(""), text("left")?.unwrap_or(""), text("right")?.unwrap_or(""), delta)
        .map_err(|error| bad(CMD, error))?;
    Ok(json!({"pairs": result}))
}

struct Pen(tiny_skia::PathBuilder);
impl ttf_parser::OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.0.quad_to(a, b, x, y);
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.0.cubic_to(a, b, c, d, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

fn proof_instance(
    face: &mut ttf_parser::Face<'_>,
    hb: &harfrust::FontRef<'_>,
    letters: &Letters,
    features: &Features,
) -> Result<harfrust::ShaperInstance, String> {
    let mut set_variation = |tag: &[u8; 4], value| face.set_variation(ttf_parser::Tag::from_bytes(tag), value).ok_or("A variation axis is missing.");
    if !letters.plan.masters.is_empty() {
        let weight = f32::from(features.preview_weight);
        let coordinate = ((weight - 400.) * 16384. / 500.).round();
        let weight = if (400. ..900.).contains(&weight) && weight > 400. { 400. + (coordinate + 0.25) * 500. / 16384. } else { weight };
        set_variation(b"wght", weight)?;
    }
    if features.width_axis {
        set_variation(b"wdth", f32::from(features.preview_width))?;
    }
    if features.slant_axis {
        set_variation(b"slnt", f32::from(features.preview_slant))?;
    }
    // Use the outline parser's normalized coordinates in axis order for shaping, too.
    let coords = face.variation_coordinates().iter().map(|coord| harfrust::NormalizedCoord::from_bits(coord.get()));
    Ok(harfrust::ShaperInstance::from_coords(hb, coords))
}

struct Placement<'a> {
    glyph: ttf_parser::GlyphId,
    cluster: &'a str,
    x: i32,
    y: i32,
    advance: i32,
    nominal_advance: u16,
    gap_before: i16,
}

#[derive(Default)]
struct ProofMetrics(std::collections::BTreeMap<u32, i32>);

impl harfrust::font::FontFuncs for ProofMetrics {
    fn advance_width(&mut self, builtin: &harfrust::font::BuiltinFontFuncs<'_>, glyph: harfrust::GlyphId) -> i32 {
        let advance = builtin.advance_width(glyph);
        self.0.insert(glyph.to_u32(), advance);
        advance
    }
}

fn proof_layers<'a>(letters: &'a Letters, face: &ttf_parser::Face<'_>) -> std::collections::BTreeMap<u16, &'a [(char, [u8; 3])]> {
    letters.plan.layers.iter().filter_map(|(ch, colors)| Some((face.glyph_index(*ch)?.0, colors.as_slice()))).collect()
}

fn shape_proof(
    hb: &harfrust::FontRef<'_>,
    instance: &harfrust::ShaperInstance,
    sample: &str,
    face: &ttf_parser::Face<'_>,
    features: &Features,
    mut visit: impl FnMut(Placement<'_>) -> Result<(), String>,
) -> Result<(), String> {
    let mut x = 0;
    let data = harfrust::ShaperData::new(hb);
    let shaper = data.shaper(hb).instance(Some(instance)).build();
    let text: String = sample.chars().take(80).collect();
    let bidi = unicode_bidi::BidiInfo::new(&text, None);
    for paragraph in &bidi.paragraphs {
        let mut previous = None;
        let (levels, ranges) = bidi.visual_runs(paragraph, paragraph.range.clone());
        let runs = ranges.into_iter().flat_map(|r| {
            let rtl = levels[r.start].is_rtl();
            crate::font_opentype::script_runs(&text, r, rtl).into_iter().enumerate()
        });
        for (index, range) in runs {
            if index == 0 {
                previous = None;
            }
            let run = &text[range.clone()];
            let mut buffer = harfrust::UnicodeBuffer::new();
            buffer.push_str(run);
            buffer.set_direction(if levels[range.start].is_rtl() { harfrust::Direction::RightToLeft } else { harfrust::Direction::LeftToRight });
            buffer.guess_segment_properties();
            let mut options = vec![harfrust::Feature::new(harfrust::Tag::new(b"salt"), u32::from(features.preview_alternate), ..)];
            options.extend(features.preview_features.iter().filter_map(|tag| {
                let bytes: &[u8; 4] = tag.as_bytes().try_into().ok()?;
                Some(harfrust::Feature::new(harfrust::Tag::new(bytes), 1, ..))
            }));
            let mut metrics = ProofMetrics::default();
            let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new().features(&options).font_funcs(Some(&mut metrics)));
            let gap_before = if let (Some(left_id), Some(first)) = (previous, shaped.glyph_infos().first())
                && let Some(kern) = face.tables().kern.and_then(|k| k.subtables.into_iter().next())
                && let Some(amount) = kern.glyphs_kerning(left_id, ttf_parser::GlyphId(first.glyph_id as u16))
            {
                amount
            } else {
                0
            };
            x += i32::from(gap_before);
            previous = shaped.glyph_infos().last().map(|g| ttf_parser::GlyphId(g.glyph_id as u16));
            for (index, (info, pos)) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()).enumerate() {
                let id = ttf_parser::GlyphId(info.glyph_id as u16);
                let end = shaped.glyph_infos().iter().map(|g| g.cluster).filter(|&offset| offset > info.cluster).min();
                let cluster = run.get(info.cluster as usize..end.map_or(run.len(), |n| n as usize)).unwrap_or(run);
                if id.0 == 0 {
                    return Err(format!("The font cannot display this part of the sample.\n{cluster}"));
                }
                let nominal_advance = metrics
                    .0
                    .get(&info.glyph_id)
                    .and_then(|&width| u16::try_from(width).ok())
                    .or_else(|| face.glyph_hor_advance(id))
                    .ok_or("The glyph has no horizontal advance.")?;
                visit(Placement {
                    glyph: id,
                    cluster,
                    x: x + pos.x_offset,
                    y: pos.y_offset,
                    advance: pos.x_advance,
                    nominal_advance,
                    gap_before: if index == 0 { gap_before } else { 0 },
                })?;
                x += pos.x_advance;
            }
        }
    }
    Ok(())
}

pub fn proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<tiny_skia::Pixmap, String> {
    let mut face = ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?;
    let hb = harfrust::FontRef::from_index(bytes, 0).map_err(|e| e.to_string())?;
    let instance = proof_instance(&mut face, &hb, letters, features)?;
    let mut image = tiny_skia::Pixmap::new(840, 180).ok_or("Cannot allocate the preview.")?;
    image.fill(tiny_skia::Color::WHITE);
    let mut left = 0.0_f32;
    let mut positions = Vec::new();
    let bounds = face.global_bounding_box();
    let mut top = f32::from(bounds.y_max.max(face.ascender()));
    let mut bottom = f32::from(bounds.y_min.min(face.descender()));
    let layers = proof_layers(letters, &face);
    shape_proof(&hb, &instance, sample, &face, features, |placement| {
        let origin = placement.x as f32;
        let offset = placement.y as f32;
        let mut place = |glyph, color| {
            if let Some(b) = face.glyph_bounding_box(glyph) {
                left = left.min(origin + f32::from(b.x_min));
                top = top.max(offset + f32::from(b.y_max));
                bottom = bottom.min(offset + f32::from(b.y_min));
            }
            positions.push((glyph, origin, offset, color));
        };
        if let Some(colors) = layers.get(&placement.glyph.0) {
            for (layer, color) in colors.iter() {
                let color = letters.plan.palette_color(features.preview_palette, *color);
                place(face.glyph_index(*layer).ok_or("A color layer is missing.")?, color);
            }
        } else {
            place(placement.glyph, [0, 0, 0]);
        }
        Ok(())
    })?;
    let scale = 140. / (top - bottom);
    for (id, position, offset, [r, g, b]) in positions {
        let x = 12. + (position - left) * scale;
        let baseline = 20. + (top - offset) * scale;
        let mut pen = Pen(tiny_skia::PathBuilder::new());
        face.outline_glyph(id, &mut pen);
        if let Some(path) = pen.0.finish() {
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(r, g, b, 255);
            image.fill_path(&path, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::from_row(scale, 0., 0., -scale, x, baseline), None);
        }
    }
    Ok(image)
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpacingGlyph {
    pub line: usize,
    pub text: String,
    pub glyph_id: u16,
    pub origin: i32,
    pub advance: u16,
    pub shaped_advance: i32,
    pub gap_before: i16,
    pub left_bearing: i32,
    pub right_bearing: i32,
    pub estimated_bearings: bool,
}

fn filled_layer_bounds(face: &ttf_parser::Face<'_>, layer: ttf_parser::GlyphId) -> (Option<(i32, i32)>, bool) {
    let mut pen = Pen(tiny_skia::PathBuilder::new());
    face.outline_glyph(layer, &mut pen);
    let Some(path) = pen.0.finish() else { return (None, false) };
    let mut outline = BezPath::new();
    let point = |p: tiny_skia::Point| (f64::from(p.x), f64::from(p.y));
    for segment in path.segments() {
        match segment {
            tiny_skia::PathSegment::MoveTo(p) => outline.move_to(point(p)),
            tiny_skia::PathSegment::LineTo(p) => outline.line_to(point(p)),
            tiny_skia::PathSegment::QuadTo(a, p) => outline.quad_to(point(a), point(p)),
            tiny_skia::PathSegment::CubicTo(a, b, p) => outline.curve_to(point(a), point(b), point(p)),
            tiny_skia::PathSegment::Close => outline.close_path(),
        }
    }
    let outline = PathData::from_bezpath(&outline);
    let filled = craft_pathops::try_boolean_checked(
        &outline,
        FillRule::NonZero,
        &PathData::default(),
        FillRule::NonZero,
        craft_pathops::BoolOp::Union,
        0.00001,
    );
    let estimated = filled.is_err();
    let bounds = filled
        .as_ref()
        .unwrap_or(&outline)
        .bounds()
        .filter(|bounds| bounds.width() > 0. && bounds.height() > 0.)
        .map(|bounds| (bounds.x0.round() as i32, bounds.x1.round() as i32));
    (bounds, estimated)
}

pub fn spacing_proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<Vec<SpacingGlyph>, String> {
    let mut face = ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?;
    let hb = harfrust::FontRef::from_index(bytes, 0).map_err(|e| e.to_string())?;
    let instance = proof_instance(&mut face, &hb, letters, features)?;
    let layers = proof_layers(letters, &face);
    let default_face =
        if face.is_variable() && face.tables().hvar.is_none() { Some(ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?) } else { None };
    let lines = proof_lines(sample, false)?;
    let mut rows = Vec::new();
    let mut layer_bounds = std::collections::BTreeMap::new();
    for (index, line) in lines.into_iter().enumerate() {
        shape_proof(&hb, &instance, line, &face, features, |placement| {
            let glyph = placement.glyph;
            let advance = placement.nominal_advance;
            let mut left = i32::from(face.glyph_hor_side_bearing(glyph).ok_or("The glyph has no left side bearing.")?);
            let bounds = face.glyph_bounding_box(glyph);
            if let (Some(bounds), Some(default)) = (bounds, default_face.as_ref().and_then(|face| face.glyph_bounding_box(glyph))) {
                left += i32::from(bounds.x_min) - i32::from(default.x_min);
            }
            let mut width = bounds.map_or(0, |b| i32::from(b.x_max) - i32::from(b.x_min));
            let mut estimated_bearings = false;
            if let Some(colors) = layers.get(&glyph.0) {
                let mut visible = None::<(i32, i32)>;
                for (ch, _) in colors.iter() {
                    let layer = face.glyph_index(*ch).ok_or("A color layer is missing.")?;
                    let (bounds, estimated) = *layer_bounds.entry(layer.0).or_insert_with(|| filled_layer_bounds(&face, layer));
                    estimated_bearings |= estimated;
                    if let Some((left, right)) = bounds {
                        let (min, max) = visible.unwrap_or((left, right));
                        visible = Some((min.min(left), max.max(right)));
                    }
                }
                let (min, max) = visible.unwrap_or_default();
                left = min;
                width = max - left;
            }
            rows.push(SpacingGlyph {
                line: index + 1,
                text: placement.cluster.to_owned(),
                glyph_id: glyph.0,
                origin: placement.x,
                advance,
                shaped_advance: placement.advance,
                gap_before: placement.gap_before,
                left_bearing: left,
                right_bearing: i32::from(advance) - left - width,
                estimated_bearings,
            });
            Ok(())
        })?;
    }
    Ok(rows)
}

pub fn spacing_csv(rows: &[SpacingGlyph]) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut output = String::from(
        "\u{feff}Line,Text,Glyph ID,Origin,Advance,Shaped advance,Gap before,Left bearing,Right bearing,Code points,Estimated bearings\r\n",
    );
    for row in rows {
        let protected;
        let text = if row.text.trim_start().starts_with(['=', '+', '-', '@']) || row.text.starts_with(['\t', '\r', '\n']) {
            protected = format!("'{}", row.text);
            &protected
        } else {
            &row.text
        };
        let text = crate::cmd::csv_escape(text);
        let codes = row.text.chars().map(|ch| format!("U+{:04X}", u32::from(ch))).collect::<Vec<_>>().join(" ");
        let _ = write!(
            output,
            "{},{text},{},{},{},{},{},{},{},{codes},{}\r\n",
            row.line,
            row.glyph_id,
            row.origin,
            row.advance,
            row.shaped_advance,
            row.gap_before,
            row.left_bearing,
            row.right_bearing,
            row.estimated_bearings,
        );
    }
    output.into_bytes()
}

fn proof_lines(sample: &str, truncate_single_line: bool) -> Result<Vec<&str>, String> {
    let lines: Vec<_> = sample.split('\n').take(21).map(|line| line.trim_end_matches('\r')).collect();
    if truncate_single_line && lines.len() == 1 {
        return Ok(lines);
    }
    if lines.len() > 20 || lines.iter().any(|line| line.chars().take(81).count() > 80) {
        return Err("Use 1 to 20 proof lines of up to 80 characters each.".into());
    }
    Ok(lines)
}

/// Checks the PNG proof's sample limits before a save destination is chosen.
pub fn validate_png_sample(sample: &str) -> Result<(), String> {
    proof_lines(sample, true).map(|_| ())
}

pub fn proof_sample(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<tiny_skia::Pixmap, String> {
    let lines = proof_lines(sample, true)?;
    if lines.len() == 1 {
        return proof(bytes, lines[0], letters, features);
    }
    let mut sheet = tiny_skia::Pixmap::new(840, 180 * lines.len() as u32).ok_or("Cannot allocate the proof sheet.")?;
    for (index, line) in lines.iter().enumerate() {
        let row = proof(bytes, line, letters, features)?;
        let start = index * row.data().len();
        sheet.data_mut()[start..start + row.data().len()].copy_from_slice(row.data());
    }
    Ok(sheet)
}

#[derive(serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Settings {
    family: String,
    #[serde(default)]
    features: Features,
    #[serde(default, rename = "autoSpace")]
    auto_space: bool,
    #[serde(default = "default_margin")]
    margin: u16,
    #[serde(default)]
    sequence: String,
    #[serde(default = "default_baseline")]
    baseline: u16,
    #[serde(default)]
    pairs: String,
    #[serde(default)]
    sample: String,
}

fn default_margin() -> u16 {
    50
}

fn default_baseline() -> u16 {
    800
}

pub(crate) fn save_settings(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    const CMD: &str = "document.setFontSettings";
    if !p.is_object() || p.get("features").is_some_and(|v| !v.is_object()) {
        return Err(bad(CMD, "Use objects for font settings and features."));
    }
    let settings: Settings = serde_json::from_value(p.clone()).map_err(|e| bad(CMD, e.to_string()))?;
    if settings.baseline > 1000 {
        return Err(bad(CMD, "Use an integer baseline from 0 to 1,000."));
    }
    if settings.margin > 500 {
        return Err(bad(CMD, "Use an integer margin from 0 to 500."));
    }
    let st = session.doc()?;
    let (mut letters, _) =
        map_artboards(&st.doc.without_edit_modes(), &settings.sequence, settings.baseline, settings.auto_space, None).map_err(|e| bad(CMD, e))?;
    settings.features.apply(&mut letters).map_err(|e| bad(CMD, e))?;
    crate::font_design::validate_settings(&letters, &settings.family, &settings.pairs).map_err(|e| bad(CMD, e))?;
    if st.doc.unknown.get(KEY).and_then(|saved| serde_json::from_value::<Settings>(saved.clone()).ok()).as_ref() == Some(&settings) {
        return Ok(json!({"changed":false}));
    }
    let value = serde_json::to_value(&settings).map_err(|e| bad(CMD, e.to_string()))?;
    session.edit("Save Font Settings", move |doc, _| {
        doc.unknown.insert(KEY.into(), value);
        Ok(())
    })?;
    Ok(json!({"changed":true}))
}

pub fn export(letters: &Letters, family: &str, pairs: &str, format: &str) -> Result<Vec<u8>, String> {
    crate::font_formats::export(letters, family, pairs, format)
}

pub(crate) fn command(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    output(session, p, "document.exportFont", false)
}

pub(crate) fn suggest(session: &mut crate::Session, p: &Value) -> crate::Result<Value> {
    if session.tool_editing() {
        return Err(bad("document.suggestKerning", "Wait for the current edit to finish before suggesting kerning."));
    }
    output(session, p, "document.suggestKerning", true)
}

fn output(session: &crate::Session, p: &Value, cmd: &'static str, suggest: bool) -> crate::Result<Value> {
    let params = p.as_object().ok_or_else(|| bad(cmd, "Specify font export options."))?;
    for key in params.keys() {
        let allowed = match key.as_str() {
            "sequence" | "baseline" | "pairs" | "sample" | "autoSpace" | "margin" => true,
            "gap" => suggest,
            "family" | "format" | "path" | "acknowledgeLoss" | "features" => !suggest,
            _ => false,
        };
        if !allowed {
            return Err(bad(cmd, format!("Unknown font export option {key}.")));
        }
    }
    let st = session.doc()?;
    let saved = st.doc.unknown.get(KEY);
    if p.get("acknowledgeLoss").is_some_and(|v| !v.is_boolean()) {
        return Err(bad(cmd, "acknowledgeLoss must be a boolean."));
    }
    let text = |key: &str| -> crate::Result<Option<&str>> {
        p.get(key).or_else(|| saved.and_then(|s| s.get(key))).map(|v| v.as_str().ok_or_else(|| bad(cmd, format!("{key} must be text.")))).transpose()
    };
    let format = if suggest {
        ""
    } else {
        p.get("format").and_then(Value::as_str).filter(|v| !v.is_empty()).ok_or_else(|| bad(cmd, "Specify a font format."))?
    };
    let path = p.get("path").map(|v| v.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(cmd, "Specify a nonempty path."))).transpose()?;
    if let Some(dest) = path {
        crate::file_access::check_write_unrecorded(dest).map_err(crate::EngineError::Other)?;
        if session.documents().iter().filter_map(|doc| doc.path.as_deref().or(doc.links_from.as_deref())).any(|path| fileio::same_file(path, dest)) {
            return Err(bad(cmd, "Choose a font destination other than an open drawing."));
        }
        for doc in session.documents() {
            fileio::check_not_lossy_overwrite(doc, dest, p, cmd)?;
        }
    }
    let baseline = p
        .get("baseline")
        .or_else(|| saved.and_then(|s| s.get("baseline")).filter(|v| !v.is_null()))
        .map(|v| v.as_u64().filter(|n| *n <= 1000).ok_or_else(|| bad(cmd, "Use an integer baseline from 0 to 1,000.")))
        .transpose()?
        .unwrap_or(800);
    let option = |key: &str| p.get(key).or_else(|| saved.and_then(|s| s.get(key)));
    let auto_space = option("autoSpace").map(|v| v.as_bool().ok_or_else(|| bad(cmd, "autoSpace must be a boolean."))).transpose()?.unwrap_or(false);
    let margin = option("margin")
        .map(|v| v.as_u64().and_then(|n| u16::try_from(n).ok()).ok_or_else(|| bad(cmd, "Use an integer margin from 0 to 500.")))
        .transpose()?
        .unwrap_or_else(default_margin);
    let requested = if suggest { Some(text("sample")?.unwrap_or("")) } else { None };
    let letters =
        collect_outlines(&st.doc, text("sequence")?.unwrap_or(""), baseline as u16, auto_space, margin, requested).map_err(|e| bad(cmd, e))?;
    let pairs = text("pairs")?.unwrap_or("");
    if suggest {
        let gap = p
            .get("gap")
            .map(|v| v.as_u64().filter(|n| *n <= 500).ok_or_else(|| bad(cmd, "Use an integer gap from 0 to 500.")))
            .transpose()?
            .unwrap_or(50);
        let default: String = letters.keys().take(80).collect();
        let sample: String = text("sample")?.filter(|s| !s.is_empty()).unwrap_or(&default).chars().take(80).collect();
        if sample.char_indices().any(|(i, _)| vectorcraft_text::char_is_rtl(&sample, None, i)) {
            return Err(bad(cmd, "Kerning suggestions require a left-to-right sample."));
        }
        validate(&letters, "Proof", pairs).map_err(|e| bad(cmd, e))?;
        let pairs = crate::font_spacing::suggest_pairs(&letters, &sample, pairs, gap as u16).map_err(|e| bad(cmd, e))?;
        validate(&letters, "Proof", &pairs).map_err(|e| bad(cmd, e))?;
        let unmapped: String = sample.chars().take(80).filter(|ch| !matches!(ch, ' ' | '\n' | '\r') && !letters.contains_key(ch)).collect();
        let count = crate::font_design::parse_pairs(&pairs).map_err(|e| bad(cmd, e))?.len();
        return Ok(json!({"pairs":pairs, "unmapped":unmapped, "atCapacity":count == crate::font_design::MAX_PAIRS}));
    }
    let family = text("family")?.ok_or_else(|| bad(cmd, "Specify a font family."))?;
    if option("features").is_some_and(|v| !v.is_object()) {
        return Err(bad(cmd, "Use an object for font features."));
    }
    let features: Features =
        option("features").map(|v| serde_json::from_value(v.clone()).map_err(|e| bad(cmd, e.to_string()))).transpose()?.unwrap_or_default();
    let mut letters = letters;
    features.apply(&mut letters).map_err(|e| bad(cmd, e))?;
    let bytes = if matches!(format, "png" | "csv") {
        let ttf = export(&letters, family, pairs, "ttf").map_err(|e| bad(cmd, e))?;
        let default: String = letters.keys().take(80).collect();
        let requested_sample = text("sample")?;
        let sample = if format == "csv" && p.get("sample").is_some() {
            requested_sample.unwrap_or(&default)
        } else {
            requested_sample.filter(|s| !s.is_empty()).unwrap_or(&default)
        };
        if format == "csv" {
            spacing_csv(&spacing_proof(&ttf, sample, &letters, &features).map_err(|e| bad(cmd, e))?)
        } else {
            proof_sample(&ttf, sample, &letters, &features).map_err(|e| bad(cmd, e))?.encode_png().map_err(|e| bad(cmd, e.to_string()))?
        }
    } else {
        if p.get("sample").is_some() {
            return Err(bad(cmd, "Only PNG and CSV proofs accept sample text."));
        }
        export(&letters, family, pairs, format).map_err(|e| bad(cmd, e))?
    };
    fileio::write_or_return(path, &bytes, json!({"format":format,"glyphs":letters.len()}))
}

pub fn collect(doc: &Document, sequence: &str, baseline: u16) -> Result<Letters, String> {
    collect_spaced(doc, sequence, baseline, false, default_margin())
}

pub fn collect_spaced(doc: &Document, sequence: &str, baseline: u16, auto_space: bool, margin: u16) -> Result<Letters, String> {
    collect_outlines(doc, sequence, baseline, auto_space, margin, None)
}

type GlyphBoard = (char, craft_geom::Rect, Affine);

fn rounded_advance(width: f64, height: f64) -> f64 {
    (width * (1000. / height)).round()
}

fn map_artboards(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    sample: Option<&str>,
) -> Result<(Letters, Vec<GlyphBoard>), String> {
    if baseline > 1000 {
        return Err("Use an integer baseline from 0 to 1,000.".into());
    }
    let mut letters = Letters { baseline: baseline as i16, glyphs: Default::default(), plan: Default::default() };
    let mut boards = Vec::new();
    let mut mapped = glyph_artboards(doc, sequence)?;
    mapped.sort_unstable_by_key(|(_, index)| *index);
    for (ch, index) in mapped {
        let r = doc.artboards[index].rect;
        let scale = 1000. / r.height();
        if !r.is_finite() || r.height() <= 0. || r.width() <= 0. || !scale.is_finite() {
            return Err(format!("The glyph artboard has an invalid size.\n{ch}"));
        }
        let advance = rounded_advance(r.width(), r.height());
        letters.glyphs.insert(ch, (BezPath::new(), if auto_space { 1 } else { advance as u16 }));
        boards.push((ch, r, Affine::new([scale, 0., 0., -scale, -r.x0 * scale, r.y0 * scale + f64::from(baseline)])));
    }
    if boards.is_empty() {
        return Err("Name each glyph artboard with a character or a code such as U+0041.".into());
    }
    if let Some(text) = sample {
        let used: String = if text.is_empty() { letters.keys().take(80).collect() } else { text.chars().take(80).collect() };
        boards.retain(|(ch, _, _)| used.contains(*ch));
        for (ch, (_, advance)) in &mut letters.glyphs {
            if !used.contains(*ch) {
                *advance = 1;
            }
        }
    }
    if !auto_space {
        for (ch, r, _) in &boards {
            if !GLYPH_ADVANCE_RANGE.contains(&rounded_advance(r.width(), r.height())) {
                return Err(format!("The glyph artboard has an invalid size.\n{ch}"));
            }
        }
    }
    Ok((letters, boards))
}

struct OutlineSource<'a> {
    bounds: Rect,
    rule: Option<FillRule>,
    node: &'a Node,
    clipped: bool,
    filled: bool,
}

#[cfg(test)]
thread_local! {
    static OUTLINE_PATH_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn outline_path(node: &Node) -> Option<BezPath> {
    #[cfg(test)]
    OUTLINE_PATH_BUILDS.set(OUTLINE_PATH_BUILDS.get() + 1);
    node.stroke_path()
}

fn has_outline_fill(node: &Node) -> bool {
    node.appearance.items.iter().any(|item| {
        let vectorcraft_doc::AppearanceItem::Fill(fill) = item else { return false };
        if !fill.visible || fill.opacity <= 0. || fill.paint.is_none() {
            return false;
        }
        let vectorcraft_color::Paint::Gradient(gradient) = &fill.paint else { return true };
        if gradient.gradient.kind == vectorcraft_color::GradientKind::Freeform
            && let Some(mesh) = &gradient.freeform
            && !mesh.points.is_empty()
        {
            return mesh.points.iter().any(|point| point.opacity > 0.);
        }
        gradient.gradient.stops.is_empty() || gradient.gradient.stops.iter().any(|stop| stop.opacity > 0.)
    })
}

fn has_unsupported_outline_appearance(node: &Node) -> bool {
    node.clips()
        || node.is_compound_shape()
        || node.extras().trace.is_some()
        || node.extras().mask.as_ref().is_some_and(|mask| !mask.disabled)
        || node.appearance.effects.iter().any(|effect| effect.visible)
        || node.appearance.items.iter().any(|item| item.visible() && item.effects().iter().any(|effect| effect.visible))
}

/// Artwork export can assign to a glyph, including objects that would produce an export error.
fn outline_sources<'a, T>(
    doc: &'a Document,
    symbols: &'a SymbolBoxes<'_>,
    mut map: impl FnMut(OutlineSource<'a>, &[&Appearance]) -> T + 'a,
) -> impl Iterator<Item = T> + 'a {
    let mut stack: Vec<_> = doc.layers.iter().map(|node| (node, false, 0)).collect();
    let mut strokes: Vec<&Appearance> = Vec::new();
    std::iter::from_fn(move || {
        while let Some((node, clipped, stroke_depth)) = stack.pop() {
            // Restore the enclosing strokes when the traversal moves to a sibling.
            strokes.truncate(stroke_depth);
            if !node.visible || node.opacity <= 0. || node.is_guide() || node.is_template() {
                continue;
            }
            let clipped = clipped || has_unsupported_outline_appearance(node);
            let filled = has_outline_fill(node);
            if matches!(&node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
                let stroked = node.appearance.has_drawn_stroke();
                if stroked {
                    strokes.push(&node.appearance);
                }
                let unsupported = clipped || filled || stroked;
                stack.extend(node.drawn_children().map(|child| (child, unsupported, strokes.len())));
                continue;
            }
            let Some(bounds) = node.geometric_bounds_with(symbols) else { continue };
            let rule = match &node.kind {
                NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => Some(*rule),
                _ => None,
            };
            if !clipped && rule.is_some() && !filled && !node.appearance.has_drawn_stroke() {
                continue;
            }
            return Some(map(OutlineSource { bounds, rule, node, clipped, filled }, &strokes));
        }
        None
    })
}

fn collect_outlines(doc: &Document, sequence: &str, baseline: u16, auto_space: bool, margin: u16, sample: Option<&str>) -> Result<Letters, String> {
    if margin > 500 {
        return Err("Use an integer margin from 0 to 500.".into());
    }
    let doc = &*doc.without_edit_modes();
    let (mut letters, boards) = map_artboards(doc, sequence, baseline, auto_space, sample)?;
    let mut shapes = std::collections::BTreeMap::<char, Vec<(PathData, FillRule)>>::new();
    for OutlineSource { bounds, rule, node, clipped, filled } in outline_sources(doc, &doc.symbol_boxes(), |source, _| source) {
        let center = bounds.center();
        let Some(&(ch, _, matrix)) = boards.iter().find(|(_, r, _)| r.contains(center)) else { continue };
        if doc.artboards.iter().filter(|board| board.rect.contains(center)).nth(1).is_some() {
            return Err(format!("Overlapping artboards make the mapping ambiguous.\n{ch}"));
        }
        if clipped {
            return Err(format!("Expand group and layer appearances, traces, compound shapes and effects and flatten masks before exporting.\n{ch}"));
        }
        let rule = rule.ok_or_else(|| format!("Convert the artwork to paths.\n{ch}"))?;
        if !filled {
            if node.appearance.has_drawn_stroke() {
                return Err(format!("Apply a fill or expand strokes before exporting.\n{ch}"));
            }
            continue;
        }
        let p = outline_path(node).ok_or_else(|| format!("Convert the artwork to paths.\n{ch}"))?;
        let transformed = matrix * p;
        if !transformed.is_finite() {
            return Err(format!("The glyph outline is invalid.\n{ch}"));
        }
        let pd = PathData::from_bezpath(&transformed);
        if pd.subpaths.iter().any(|s| !s.closed) {
            return Err(format!("Close all paths on this artboard.\n{ch}"));
        }
        shapes.entry(ch).or_default().push((pd, rule));
    }
    for (ch, paths) in shapes {
        let outline = match paths.as_slice() {
            [(p, FillRule::NonZero)] if !auto_space && sample.is_none() && p.to_bezpath().area() != 0. => p.to_bezpath(),
            _ => {
                let refs: Vec<_> = paths.iter().map(|(p, r)| (p, *r)).collect();
                craft_pathops::try_boolean_n(&refs, |inside| !inside.is_empty())
                    .map_err(|e| format!("The glyph paths could not be combined.\n{ch} {e:?}"))?
                    .to_bezpath()
            }
        };
        if let Some(entry) = letters.glyphs.get_mut(&ch) {
            entry.0 = outline;
        }
    }
    if auto_space {
        for (ch, _, _) in boards {
            if let Some(glyph) = letters.glyphs.get_mut(&ch).filter(|glyph| !glyph.0.is_empty()) {
                *glyph = crate::font_spacing::spacing(&glyph.0, margin).map_err(|e| format!("{e}\n{ch}"))?;
            }
        }
    }
    Ok(letters)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_shaping_and_outlines_share_width_and_slant_coordinates() -> Result<(), String> {
        let rect = Rect::new(20., 0., 420., 700.).to_path(0.1);
        let mut letters = Letters::from([('A', (rect, 500))]);
        let mut features = Features { width_axis: true, slant_axis: true, ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof Axes", "", "ttf")?;
        let hb = harfrust::FontRef::from_index(&bytes, 0).map_err(|e| e.to_string())?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;

        for (width, slant) in [(78, -11), (100, 0), (75, -12), (99, -1)] {
            features.preview_width = width;
            features.preview_slant = slant;
            let instance = proof_instance(&mut face, &hb, &letters, &features)?;
            let outlines: Vec<_> = face.variation_coordinates().iter().map(|coord| coord.get()).collect();
            assert_eq!(outlines.len(), 2);
            // HarfRust represents an all-default instance with no coordinate entries.
            let coords = instance.coords();
            let shaping = if coords.is_empty() { vec![0; outlines.len()] } else { coords.iter().map(|coord| coord.to_bits()).collect() };
            assert_eq!(outlines, shaping, "proof width {width}, slant {slant}");
        }
        Ok(())
    }

    #[test]
    fn glyph_artboard_uses_a_gap_narrower_than_regular_spacing() {
        use vectorcraft_doc::{Artboard, MAX_COORD};

        let mut doc = Document::new(275., 275.);
        let template = doc.artboards[0].clone();
        let edges = [
            Rect::new(-MAX_COORD, -MAX_COORD, -144., -144.),
            Rect::new(144., -MAX_COORD, MAX_COORD, -144.),
            Rect::new(-MAX_COORD, 144., -144., MAX_COORD),
            Rect::new(144., 144., MAX_COORD, MAX_COORD),
            Rect::new(-MAX_COORD, -MAX_COORD, -MAX_COORD + 275., -MAX_COORD + 275.),
        ];
        doc.artboards = edges.into_iter().enumerate().map(|(index, rect)| Artboard { id: index as u32 + 1, rect, ..template.clone() }).collect();
        let placed = glyph_artboard_room(&doc, doc.artboards[4].rect, &[]).expect("the 288 point strip fits this glyph artboard");
        assert_eq!((placed.width(), placed.height()), (275., 275.));
        assert!([placed.x0, placed.y0, placed.x1, placed.y1].into_iter().all(|edge| edge.abs() <= MAX_COORD));
        assert!(doc.artboards.iter().all(|board| board.rect.intersect(placed).area() <= 0.));
        let too_wide = Rect::new(-MAX_COORD, -MAX_COORD, -MAX_COORD + 300., -MAX_COORD + 300.);
        assert!(glyph_artboard_room(&doc, too_wide, &[]).is_err());
        doc.artboards[4].name = "A".into();
        let expected = serde_json::json!({"name": "U+0042", "x": placed.x0, "y": placed.y0, "width": 275., "height": 275.});
        assert_eq!(plan_glyph_artboard(&doc, 'B').unwrap(), expected);
        doc.artboards[4].rect = Rect::new(-MAX_COORD, -MAX_COORD, -MAX_COORD + 300., -MAX_COORD + 300.);
        assert_eq!(plan_glyph_artboard(&doc, 'B').unwrap_err().to_string(), "There is no room on the canvas for the glyph artboard.");
    }

    #[test]
    fn glyph_artboard_neighbors_keep_priority_and_allow_edge_contact() {
        let blocked = Rect::new(20., 10., 30., 20.);
        let first_free = Rect::new(20., 20., 30., 30.);
        let later_free = Rect::new(0., 10., 10., 20.);
        let obstacle = Rect::new(19., 9., 29., 20.);
        let candidates = [blocked, first_free, later_free];
        assert_eq!(first_free_neighbor(&[obstacle], candidates.into_iter(), 10., 10.), Some(first_free));
        assert_eq!(first_free_neighbor(&[obstacle], [blocked].into_iter(), 10., 10.), None);
        assert_eq!(first_free_neighbor(&[obstacle], std::iter::empty(), 10., 10.), None);
    }

    #[test]
    fn glyph_artboard_neighbor_search_handles_a_crowded_sheet() {
        use craft_geom::shapes;
        use std::sync::Arc;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(20., 20.);
        let source = doc.artboards[0].clone();
        let size = source.rect.width();
        let gap = ARTBOARD_GAP;
        const COUNT: u32 = 50_000;
        for i in 1..COUNT {
            let mut board = source.clone();
            board.id += i;
            let x = f64::from(i) * size;
            board.rect = Rect::new(x, 0., x + size, size);
            doc.artboards.push(board);
        }
        let right = doc.artboards.last().unwrap().rect.x1;
        // Block every standard candidate except the bottom of the last artboard.
        let centers = (0..COUNT)
            .map(|i| Point::new(f64::from(i) * size, -size - gap))
            .chain((0..COUNT - 1).map(|i| Point::new(f64::from(i) * size, size + gap)))
            .chain([Point::new(-size - gap, 0.), Point::new(-gap, 0.), Point::new(right, 0.), Point::new(right + gap, 0.)]);
        let artwork = centers
            .map(|center| {
                let bounds = Rect::from_center_size(center, (2., 2.));
                Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(bounds), Appearance::default_art()))
            })
            .collect();
        *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = artwork;

        let rect = glyph_artboard_room(&doc, source.rect, &glyph_artwork_bounds(&doc)).unwrap();
        assert_eq!(rect.x1, right);
        assert_eq!(rect.y0, size + gap);
    }

    #[test]
    fn glyph_outlines_are_built_only_for_assigned_artwork() {
        use craft_geom::shapes;
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, NodeKind};

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let glyph = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 10., 30., 30.)), Appearance::default_art());
        doc.insert(Some(layer), 0, glyph).unwrap();

        let member = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(125., 10., 145., 30.)), Appearance::default_art());
        let mut pasteboard = Node::new(doc.alloc_id(), NodeKind::Compound { children: vec![Arc::new(member)], rule: FillRule::NonZero });
        pasteboard.appearance = Appearance::default_art().into();
        doc.insert(Some(layer), 1, pasteboard).unwrap();

        OUTLINE_PATH_BUILDS.set(0);
        let board = doc.artboards[0].rect;
        let rect = glyph_artboard_room(&doc, board, &glyph_artwork_bounds(&doc)).unwrap();
        assert!(!rect.contains(Point::new(135., 20.)));
        assert_eq!(OUTLINE_PATH_BUILDS.get(), 0, "placement only needs bounds");
        let letters = collect(&doc, "", 800).unwrap();
        assert!(!letters.glyphs[&'A'].0.is_empty());
        assert_eq!(OUTLINE_PATH_BUILDS.get(), 1, "export only needs the assigned outline");
    }

    #[test]
    fn add_glyph_artboard_preserves_saved_sequence_mapping() {
        let mut session = crate::Session::new();
        session.add_document(Document::new(275., 275.), None);
        session.execute("document.setFontSettings", &json!({"family": "Draft", "sequence": "β"})).unwrap();
        let add = json!({"character": "B"});
        let coverage = json!({"characters": "βB"});
        let before = session.execute("document.fontCoverage", &coverage).unwrap();
        let undo_steps = session.journal.len();

        let error = session.execute("document.addGlyphArtboard", &add).unwrap_err().to_string();
        assert!(error.contains("Rename each glyph artboard"), "{error}");
        assert_eq!(session.journal.len(), undo_steps);
        assert_eq!(session.execute("document.fontCoverage", &coverage).unwrap(), before);

        let by_name = json!({"family": "Draft", "sequence": ""});
        assert!(session.execute("document.setFontSettings", &by_name).is_err());
        session.execute("artboard.rename", &json!({"index": 0, "name": "U+03B2"})).unwrap();
        session.execute("document.setFontSettings", &by_name).unwrap();
        assert_eq!(session.execute("document.fontCoverage", &coverage).unwrap(), before);
        assert!(session.execute("document.addGlyphArtboard", &add).is_ok());
    }

    #[test]
    fn glyph_artboard_skips_slots_that_round_to_zero() {
        let mut doc = Document::new(1e-12, 1e-12);
        doc.artboards[0].name = "A".into();
        let mut reference = doc.artboards[0].clone();
        reference.id = doc.next_artboard_id();
        reference.name = "Reference".into();
        reference.rect = Rect::new(1_000_000., 0., 1_000_100., 100.);
        doc.artboards.push(reference);
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let doc = &session.doc().unwrap().doc;
        let added = doc.artboards[2].rect;
        assert!(added.width() > 0. && added.height() > 0.);
        assert!(added.intersect(doc.artboards[0].rect).area() <= 0.);
        assert!(added.x0 < doc.artboards[1].rect.x0);

        let width = 1e-12;
        let height = 1e-12;
        let area = Rect::new(-1_000_000., -1_000_000., 100., 100.);
        let obstacle = Rect::new(area.x0, area.y0, 0., 0.);
        let fallback = first_free_artboard_rect(&[obstacle], area, width, height).unwrap();
        assert!(fallback.width() > 0. && fallback.height() > 0.);
        assert!(fallback.intersect(obstacle).area() <= 0.);
        assert!(first_free_artboard_rect(&[], area, width, height).is_some());
        assert!(first_free_artboard_rect(&[], Rect::new(-1_000_000., -1_000_000., -900_000., -900_000.), width, height).is_none());
        assert!(glyph_artboard_room(doc, Rect::new(0., 0., 0., height), &[]).is_err());
    }

    #[test]
    fn glyph_artboard_fallback_finds_tiny_space_beyond_the_origin() {
        for transpose in [false, true] {
            let mut doc = Document::new(1e-12, 1e-12);
            doc.artboards[0].name = "A".into();
            for (start, end) in [(-30., 0.), (0., 1_000_000.)] {
                let mut reference = doc.artboards[0].clone();
                reference.id = doc.next_artboard_id();
                reference.name = "Reference".into();
                reference.rect =
                    if transpose { Rect::new(-1_000_000., start, 1_000_000., end) } else { Rect::new(start, -1_000_000., end, 1_000_000.) };
                doc.artboards.push(reference);
            }
            let mut session = crate::Session::new();
            session.add_document(doc, None);

            session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
            let doc = &session.doc().unwrap().doc;
            let added = doc.artboards.last().unwrap().rect;
            assert!(side_in_range(added.width()) && side_in_range(added.height()));
            assert!(doc.artboards[..3].iter().all(|board| added.intersect(board.rect).area() <= 0.));
            assert!(if transpose { added.y1 <= -30. } else { added.x1 <= -30. });
        }
    }

    #[test]
    fn glyph_artboard_fallback_advances_past_a_rounded_obstacle_edge() {
        let edge = 1024_f64;
        let end = edge.next_up().next_up();
        let width = (edge.next_up() - edge) / 2.;
        let area = Rect::new(edge - 1., 0., end + 1., 1.);
        let obstacles = [Rect::new(area.x0, area.y0, edge, area.y1), Rect::new(end, area.y0, area.x1, area.y1)];
        let added = first_free_artboard_rect(&obstacles, area, width, 1.).unwrap();
        assert!(added.x0 >= edge && added.x1 <= end && added.width() > 0.);
    }

    #[test]
    fn glyph_artboard_limit_counts_only_mapped_characters() {
        let mut doc = Document::new(10., 10.);
        let template = doc.artboards[0].clone();
        let limit = 65_000;
        for (i, ch) in ('A'..).filter(|&ch| supported_glyph(ch)).take(limit - 1).enumerate() {
            let mut board = template.clone();
            board.id = (i + 2) as u32;
            board.name = format!("U+{:04X}", u32::from(ch));
            doc.artboards.push(board);
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let add = |ch| json!({"character": ch});
        session.execute("document.addGlyphArtboard", &add('!')).unwrap();
        let undo_steps = session.journal.len();
        let error = session.execute("document.addGlyphArtboard", &add('?')).unwrap_err().to_string();
        assert!(error.contains("65,000"), "{error}");
        assert_eq!(session.journal.len(), undo_steps);
        assert_eq!(session.doc().unwrap().doc.artboards.len(), limit + 1);
    }

    #[test]
    fn glyph_artboard_reports_invalid_source_dimensions() {
        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        // There is room under the source, but its width exceeds the artboard creation limit.
        let width = 3_999_900.;
        session.execute("artboard.setProps", &json!({"index": 0, "width": width})).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards[0].rect.width(), width);
        let undo_steps = session.journal.len();
        let error = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap_err().to_string();
        assert!(error.contains("width and height must be more than 0 and at most"), "{error}");
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
        assert_eq!(session.journal.len(), undo_steps);
    }

    #[test]
    fn glyph_artboard_fallback_stays_near_the_source() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(275., 275.);
        let source = doc.artboards[0].rect;
        let offset = source.width() + ARTBOARD_GAP + 10.;
        let centers = [Point::new(offset, 10.), Point::new(-offset + 20., 10.), Point::new(10., offset), Point::new(10., -offset + 20.)];
        let layer = doc.layers[0].id;
        for center in centers {
            let bounds = Rect::from_center_size(center, (10., 10.));
            let node = Node::path(doc.alloc_id(), shapes::rectangle(bounds), Appearance::default_art());
            doc.insert(Some(layer), 0, node).unwrap();
        }

        let rect = glyph_artboard_room(&doc, source, &glyph_artwork_bounds(&doc)).unwrap();
        assert!((rect.center() - source.center()).hypot() < offset * 2., "{rect:?}");
        assert!(rect.intersect(source).area() <= 0.);
        assert!(centers.iter().all(|&center| !rect.contains(center)));
    }

    #[test]
    fn glyph_artboard_preferred_slot_handles_many_pasteboard_outlines() {
        use craft_geom::shapes;
        use std::sync::Arc;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(20., 20.);
        let source = doc.artboards[0].clone();
        const COUNT: u32 = 50_000;
        for i in 1..COUNT {
            let mut board = source.clone();
            board.id += i;
            let x = f64::from(i) * 40.;
            board.rect = Rect::new(x, 0., x + 20., 20.);
            doc.artboards.push(board);
        }
        let artwork = (0..COUNT)
            .map(|i| {
                let x = f64::from(i) * 40.;
                let bounds = Rect::new(x, 40., x + 10., 50.);
                Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(bounds), Appearance::default_art()))
            })
            .collect();
        *Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap() = artwork;

        let rect = glyph_artboard_room(&doc, source.rect, &glyph_artwork_bounds(&doc)).unwrap();
        assert_eq!(rect.x0 - doc.artboards.last().unwrap().rect.x1, ARTBOARD_GAP);
        assert_eq!(rect.y0, source.rect.y0);
    }

    #[test]
    fn glyph_artboard_fallback_handles_a_dense_occupied_strip() {
        let mut obstacles = vec![Rect::new(-MAX_COORD, -MAX_COORD, MAX_COORD, 0.), Rect::new(-MAX_COORD, 1., MAX_COORD, MAX_COORD)];
        for step in 0..125_000 {
            let x = -MAX_COORD + f64::from(step) * 64.;
            obstacles.push(Rect::new(x, 0.5, x.next_up(), 0.5_f64.next_up()));
        }
        let canvas = Rect::new(-MAX_COORD, -MAX_COORD, MAX_COORD, MAX_COORD);
        assert!(first_free_artboard_rect(&obstacles, canvas, 128., 1.).is_none());
    }

    #[test]
    fn font_advance_keeps_the_upper_limit_after_adding_a_glyph() -> Result<(), String> {
        let right = 100_000. - ARTBOARD_GAP;
        check_added_glyph_advance(1600.0499999999997, Rect::new(right - 100., 0., right, 100.), Point::new(100_000., 0.), 16_000)
    }

    #[test]
    fn font_advance_keeps_the_lower_limit_after_adding_a_glyph() -> Result<(), String> {
        let right = 131_072. - ARTBOARD_GAP;
        check_added_glyph_advance(0.05, Rect::new(right - 100., 0., right, 100.), Point::new(131_072., 0.), 1)
    }

    #[test]
    fn font_advance_keeps_the_lower_limit_in_a_neighbor_slot() -> Result<(), String> {
        check_added_glyph_advance(0.05, Rect::new(131_072., 0., MAX_COORD, 100.), Point::new(131_072., -100. - ARTBOARD_GAP), 1)
    }

    #[test]
    fn add_glyph_artboard_avoids_artwork_reaching_into_the_preferred_slot() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let preferred_x = doc.artboards[0].rect.x1 + ARTBOARD_GAP;
        let preferred = Rect::new(preferred_x, 0., preferred_x + 100., 100.);
        let artwork = Rect::new(preferred.x1 - 10., 20., preferred.x1 + 30., 80.);
        assert!(preferred.intersect(artwork).area() > 0.);
        assert!(!preferred.contains(artwork.center()));
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let index = result["index"].as_u64().unwrap() as usize;
        let placed = session.doc().unwrap().doc.artboards[index].rect;
        assert!(placed.intersect(artwork).area() <= 0., "{placed:?} overlaps {artwork:?}");
    }

    #[test]
    fn add_glyph_artboard_avoids_strokes_on_paths_groups_and_layers() {
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::Appearance;

        for owner in ["path", "group", "layer"] {
            let mut doc = Document::new(100., 100.);
            doc.artboards[0].name = "A".into();
            let preferred_x = doc.artboards[0].rect.x1 + ARTBOARD_GAP;
            let preferred = Rect::new(preferred_x, 0., preferred_x + 100., 100.);
            let geometry = Rect::new(preferred.x1 + 1., 20., preferred.x1 + 11., 80.);
            let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.);
            let mut path = Node::path(doc.alloc_id(), shapes::rectangle(geometry), Appearance::default());
            if owner == "path" {
                path.appearance = stroke.clone().into();
            }
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(path)]);
            if owner == "group" {
                group.appearance = stroke.clone().into();
            }
            if owner == "layer" {
                Arc::make_mut(&mut doc.layers[0]).appearance = stroke.into();
            }
            doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
            OUTLINE_PATH_BUILDS.set(0);
            let placed = glyph_artboard_room(&doc, doc.artboards[0].rect, &glyph_artwork_bounds(&doc)).unwrap();
            assert!(preferred.intersect(geometry).area() <= 0.);
            assert!(placed.intersect(geometry.inflate(5., 5.)).area() <= 0., "{owner} stroke reaches into {placed:?}");
            assert_eq!(OUTLINE_PATH_BUILDS.get(), 0);
        }
    }

    #[test]
    fn add_glyph_artboard_ignores_unpainted_paths_but_keeps_export_errors() {
        use std::sync::Arc;
        use vectorcraft_color::{Gradient, GradientPaint, Paint};
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(100., 100.);
        doc.artboards[0].name = "A".into();
        let source = doc.artboards[0].rect;
        let preferred_x = source.x1 + ARTBOARD_GAP;
        let preferred = Rect::new(preferred_x, 0., preferred_x + source.width(), source.height());
        let geometry = preferred.inflate(-10., -10.);
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.opacity = 0.;
        }
        let transparent = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None, 0.);
        let node = Node::path(doc.alloc_id(), shapes::rectangle(geometry), transparent);
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        assert_eq!(glyph_artboard_room(&doc, source, &glyph_artwork_bounds(&doc)).unwrap(), preferred);

        Arc::make_mut(&mut doc.layers[0]).appearance = Appearance::default_art().into();
        let placed = glyph_artboard_room(&doc, source, &glyph_artwork_bounds(&doc)).unwrap();
        assert!(!placed.contains(geometry.center()));
        let mut board = doc.artboards[0].clone();
        board.rect = preferred;
        board.name = "B".into();
        board.id = doc.next_artboard_id();
        doc.artboards.push(board);
        let Err(error) = collect(&doc, "", 800) else { panic!("The assigned layer appearance should block export") };
        assert!(error.contains("Expand group and layer appearances"), "{error}");
    }

    #[test]
    fn glyph_artboard_copy_does_not_widen_into_artwork() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(1.05, 100.);
        doc.artboards[0].name = "A".into();
        let copy_x = 131_072.;
        let right = copy_x - ARTBOARD_GAP;
        let mut reference = doc.artboards[0].clone();
        reference.id = doc.next_artboard_id();
        reference.name = "Reference".into();
        reference.rect = Rect::new(right - 100., 0., right, 100.);
        doc.artboards.push(reference);

        // At this position the copied width rounds down across an advance boundary.
        let edge = copy_x + doc.artboards[0].rect.width();
        let artwork = Rect::new(edge, 20., edge + 2., 80.);
        // Place the outside edge of the default 1 pt stroke at the copy edge.
        let node = Node::path(doc.alloc_id(), shapes::rectangle(artwork.inflate(-0.5, -0.5)), Appearance::default_art());
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        session.execute("document.addGlyphArtboard", &json!({"character": "B"})).unwrap();
        let doc = &session.doc().unwrap().doc;
        assert_eq!(doc.artboards[2].rect.origin(), Point::new(copy_x, 0.));
        assert!(doc.artboards[2].rect.intersect(artwork).area() <= 0., "The copy widened into artwork at its right edge");
        assert!(collect(doc, "", 0).unwrap().glyphs[&'B'].0.is_empty());
    }

    fn check_added_glyph_advance(width: f64, reference_rect: Rect, copy_origin: Point, expected: u16) -> Result<(), String> {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(width, 100.);
        doc.artboards[0].name = "A".into();
        let mut reference = doc.artboards[0].clone();
        reference.id = doc.next_artboard_id();
        reference.name = "Reference".into();
        reference.rect = reference_rect;
        doc.artboards.insert(0, reference);
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let mut settings = json!({"family": "Draft", "autoSpace": false});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        session.execute("document.addGlyphArtboard", &json!({"character": "B"})).map_err(|e| e.to_string())?;
        let doc = &session.doc().map_err(|e| e.to_string())?.doc;
        assert_eq!(doc.artboards[2].rect.origin(), copy_origin);
        let centers = [doc.artboards[1].rect.center(), doc.artboards[2].rect.center()];

        settings["sample"] = json!("AB");
        let saved = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(saved["changed"], true);
        session
            .edit("Draw glyphs", |doc, _| {
                let layer = doc.layers[0].id;
                for Point { x, y } in centers {
                    // Assign by center so the outline can overhang a one-unit advance.
                    let shape = shapes::rectangle(Rect::new(x - 1., y - 30., x + 1., y + 30.));
                    let node = Node::path(doc.alloc_id(), shape, Appearance::default_art());
                    doc.insert(Some(layer), 0, node)?;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        let exported = session.execute("document.exportFont", &json!({"format": "ttf"})).map_err(|e| e.to_string())?;
        let bytes = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().ok_or("Missing font data")?).ok_or("Invalid font data")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        for ch in ['A', 'B'] {
            assert_eq!(face.glyph_index(ch).and_then(|id| face.glyph_hor_advance(id)), Some(expected), "{ch}");
        }
        Ok(())
    }

    #[test]
    fn font_advance_rejects_artboard_widths_beyond_the_limits() {
        for width in [1600.1, 1600.05, 0.049, 0.05_f64.next_down()] {
            let mut doc = Document::new(width, 100.);
            doc.artboards[0].name = "A".into();
            let mut session = crate::Session::new();
            session.add_document(doc, None);
            let error = session.execute("document.setFontSettings", &json!({"family": "Draft", "autoSpace": false})).unwrap_err();
            assert!(error.to_string().contains("The glyph artboard has an invalid size.\nA"), "{error}");
        }
    }

    #[test]
    fn add_glyph_artboard_uses_open_space_through_the_registry() {
        use craft_geom::shapes;
        use vectorcraft_doc::Appearance;

        let mut doc = Document::new(275., 275.);
        doc.artboards[0].name = "A".into();
        let source = doc.artboards[0].rect;
        let artwork = shapes::rectangle(Rect::new(source.x1 + ARTBOARD_GAP, 40., source.x1 + ARTBOARD_GAP + 80., 80.));
        let node = Node::path(doc.alloc_id(), artwork, Appearance::default_art());
        let center = node.geometric_bounds().unwrap().center();
        doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
        let mut session = crate::Session::new();
        session.add_document(doc, None);

        let result = session.execute("document.addGlyphArtboard", &json!({"character": "β"})).unwrap();
        let doc = &session.doc().unwrap().doc;
        let index = result["index"].as_u64().unwrap() as usize;
        assert_eq!(glyph_artboards(doc, "").unwrap(), [('A', 0), ('β', index)]);
        assert_eq!(doc.artboards[index].rect.size(), source.size());
        assert!(!doc.artboards[index].rect.contains(center));
        for character in ["β", " ", "AB"] {
            assert!(session.execute("document.addGlyphArtboard", &json!({"character": character})).is_err());
        }
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 2);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.doc().unwrap().doc.artboards.len(), 1);
    }

    #[test]
    fn spacing_proof_matches_the_compiled_kerning() -> Result<(), String> {
        let glyph = craft_geom::Rect::new(30., 0., 380., 600.).to_path(0.1);
        let letters = Letters::from([('A', (glyph, 500))]);
        let bytes = export(&letters, "Proof", "AA -60", "ttf")?;
        let rows = spacing_proof(&bytes, "AA\nA", &letters, &Features::default())?;
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].advance, rows[0].shaped_advance, rows[1].origin), (500, 440, 440));
        assert_eq!((rows[0].left_bearing, rows[0].right_bearing), (30, 120));
        assert_eq!((rows[2].line, rows[2].origin), (2, 0));
        let csv = String::from_utf8(spacing_csv(&rows)).map_err(|e| e.to_string())?;
        assert!(csv.starts_with('\u{feff}'));
        assert!(csv.contains(",0,500,440,0,30,120,U+0041,false\r\n"));
        Ok(())
    }

    #[test]
    fn spacing_proof_uses_variable_weight_bearings() -> Result<(), String> {
        let regular = craft_geom::Rect::new(30., 0., 380., 600.).to_path(0.1);
        let heavy = craft_geom::Rect::new(90., 0., 550., 600.).to_path(0.1);
        let mut letters = Letters::from([('A', (regular, 500)), ('B', (heavy, 650))]);
        let features = Features { weight_masters: "A=B".into(), preview_weight: 900, ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let rows = spacing_proof(&bytes, "A", &letters, &features)?;
        assert_eq!((rows[0].advance, rows[0].left_bearing, rows[0].right_bearing), (650, 90, 100));
        for preview_weight in [401, 501, 751, 899] {
            let rows = spacing_proof(&bytes, "A", &letters, &Features { preview_weight, ..features.clone() })?;
            assert_eq!(i32::from(rows[0].advance), rows[0].shaped_advance);
        }
        Ok(())
    }

    #[test]
    fn spacing_proof_measures_the_visible_color_outline() -> Result<(), String> {
        let base = craft_geom::Rect::new(20., 0., 200., 600.).to_path(0.1);
        let mut color = BezPath::new();
        color.move_to((20., 0.));
        color.quad_to((800., 300.), (20., 600.));
        color.close_path();
        let canceled = craft_geom::Rect::new(600., 50., 720., 200.).to_path(0.1);
        color.extend(canceled.reverse_subpaths());
        color.extend(canceled);
        let mut letters = Letters::from([('A', (base, 500)), ('B', (color, 500))]);
        let features = Features { layers: "A=B#FF0000".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let rows = spacing_proof(&bytes, "A", &letters, &features)?;
        assert_eq!((rows[0].left_bearing, rows[0].right_bearing), (20, 90));
        assert!(!rows[0].estimated_bearings);
        Ok(())
    }

    #[test]
    fn proof_sheet_keeps_each_sample_on_its_own_row() -> Result<(), String> {
        let block = Rect::new(20., 0., 280., 600.).to_path(0.1);
        let letters = Letters::from([('A', (block, 500))]);
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let settings = Features::default();
        let row = proof(&bytes, "A", &letters, &settings)?;
        let sheet = proof_sample(&bytes, "A\nA", &letters, &settings)?;
        assert_eq!((sheet.width(), sheet.height()), (840, 360));
        assert_eq!(&sheet.data()[row.data().len()..], row.data());
        assert!(proof_sample(&bytes, &"A\n".repeat(21), &letters, &settings).is_err());
        Ok(())
    }

    #[test]
    fn glyph_coverage_uses_character_mappings_and_preserves_missing_order() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "U+00C1".into();
        let mut board = doc.artboards[0].clone();
        board.name = "A".into();
        doc.artboards.push(board);
        let mapped = glyph_artboards(&doc, "")?;
        assert_eq!(mapped, vec![('A', 1), ('Á', 0)]);
        let coverage = glyph_coverage(&mapped, " AΩÁΩβ\u{2003}");
        assert_eq!(coverage.missing, vec!['Ω', 'β']);
        assert_eq!(coverage.unsupported, vec!['\u{2003}']);
        assert_eq!(group_kerning(&mapped, "AA -12", "AÁ", "Á", -22)?, "AA -12, AÁ -22, ÁÁ -22");
        assert!(group_kerning(&mapped, "", "AA", "Á", -22).is_err());
        assert!(group_kerning(&mapped, "", "A", "Z", -22).is_err());
        assert_eq!(glyph_artboards(&doc, "XY")?, vec![('X', 0), ('Y', 1)]);
        assert!(glyph_artboards(&doc, "XX").is_err());
        Ok(())
    }

    #[test]
    fn spacing_csv_export_uses_the_saved_sample_and_keeps_explicit_blank_samples() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let outline = shapes::rectangle(Rect::new(20., 50., 280., 600.));
        let node = Node::path(doc.alloc_id(), outline, Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family":"Proof","sample":"A\r\nAA"})).map_err(|e| e.to_string())?;
        let mut export_csv = |sample: Option<&str>| -> Result<String, String> {
            let mut params = json!({"format":"csv"});
            if let Some(sample) = sample {
                params["sample"] = sample.into();
            }
            let data = session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
            let csv = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing CSV data")?).ok_or("Invalid CSV data")?;
            String::from_utf8(csv).map_err(|e| e.to_string())
        };
        let saved = export_csv(None)?;
        assert_eq!(saved.lines().filter(|row| row.starts_with("2,A,")).count(), 2);
        assert_eq!(export_csv(Some(""))?.lines().count(), 1);
        assert_eq!(export_csv(Some(&"A".repeat(80)))?.lines().count(), 81);
        assert!(export_csv(Some(&"A".repeat(81))).is_err());
        assert!(export_csv(Some(&"A\n".repeat(20))).is_err());
        assert!(export_csv(Some("B")).is_err());
        Ok(())
    }

    #[test]
    fn coverage_and_group_kerning_queries_use_the_saved_mapping() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id = doc.next_artboard_id();
        board.name = "B".into();
        doc.artboards.push(board);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.setFontSettings", &json!({"family":"Proof","sequence":"XY","pairs":"XY -20"})).map_err(|e| e.to_string())?;
        let revision = session.active().ok_or("Missing document")?.revision;
        let result = session.execute("document.fontCoverage", &json!({"characters":"YA"})).map_err(|e| e.to_string())?;
        assert_eq!(result["glyphs"][1], json!({"character":"Y","index":1}));
        assert_eq!(result["missing"], json!(["A"]));
        let result = session.execute("document.groupKerning", &json!({"left":"Y","right":"X","adjustment":-10})).map_err(|e| e.to_string())?;
        assert_eq!(result["pairs"], "XY -20, YX -10");
        let params = json!({"left":"B","right":"A","adjustment":-10,"sequence":"","pairs":""});
        let result = session.execute("document.groupKerning", &params).map_err(|e| e.to_string())?;
        assert_eq!(result["pairs"], "BA -10");
        assert!(session.execute("document.fontCoverage", &json!({"characters":"A","sequence":false})).is_err());
        assert!(session.execute("document.groupKerning", &json!({"left":"Y","right":"X","adjustment":-32769})).is_err());
        assert_eq!(session.active().ok_or("Missing document")?.revision, revision);
        Ok(())
    }

    #[test]
    fn group_kerning_preserves_the_pair_list_when_the_adjustments_match() -> Result<(), String> {
        let mapped: Vec<_> = ('A'..='B').enumerate().map(|(index, ch)| (ch, index)).collect();
        let input = "BA -20, AA -10";
        assert_eq!(group_kerning(&mapped, input, "B", "A", -20)?, input);
        assert_eq!(group_kerning(&mapped, input, "B", "A", -19)?, "AA -10, BA -19");
        assert!(group_kerning(&mapped, "BA -20, BA -10", "B", "A", -19).is_err());
        assert!(group_kerning(&mapped, "BC -20", "B", "A", -19).is_err());
        assert!(group_kerning(&mapped, input, "", "A", -19).is_err());
        Ok(())
    }

    #[test]
    fn proof_selects_the_same_colors_as_the_exported_palette() -> Result<(), String> {
        let rect = Rect::new(20., 0., 420., 700.).to_path(0.1);
        let mut letters = Letters::from([('A', (rect, 500))]);
        let mut features = Features {
            layers: "A=A#FF0000".into(),
            palettes: vec![std::collections::BTreeMap::from([("FF0000".into(), [0, 128, 255])])],
            ..Default::default()
        };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Palette Proof", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        assert_eq!(face.color_palettes().map(std::num::NonZeroU16::get), Some(2));
        let cpal = face.raw_face().table(ttf_parser::Tag::from_bytes(b"CPAL")).ok_or("Missing palette table.")?;
        let offset = u32::from_be_bytes(cpal[8..12].try_into().map_err(|_| "Invalid palette offset.")?) as usize;
        assert_eq!(&cpal[offset..offset + 8], &[0, 0, 255, 255, 255, 128, 0, 255]);
        let original = proof(&bytes, "A", &letters, &features)?;
        assert!(original.data().as_chunks::<4>().0.contains(&[255, 0, 0, 255]));
        features.preview_palette = 1;
        let alternate = proof(&bytes, "A", &letters, &features)?;
        assert!(alternate.data().as_chunks::<4>().0.contains(&[0, 128, 255, 255]));
        Ok(())
    }

    #[test]
    fn authored_small_caps_fractions_and_context_shape_in_the_proof() -> Result<(), String> {
        let mut letters = Letters::from(['a', 'A', 'B', 'C', '1', '/', '2', '3', '½', '⅔', 'Z'].map(|ch| {
            let x = 100. + f64::from(u32::from(ch));
            (ch, (Rect::new(20., 0., x, 600.).to_path(0.1), 500))
        }));
        let mut settings = Features {
            small_caps: "a=A".into(),
            stylistic_sets: std::collections::BTreeMap::from([(1, "B=C,3=C".into())]),
            fractions: "1/2=½,1/22=Z,2/3=⅔".into(),
            contextual: "ABA=C".into(),
            ..Default::default()
        };
        settings.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        settings.preview_features = vec!["smcp".into(), "frac".into(), "ss01".into()];
        let draw = |sample| proof(&bytes, sample, &letters, &settings);
        assert!(draw("a")? == draw("A")?);
        assert!(draw("1/2")? == draw("½")?);
        assert!(draw("11/2")? != draw("1½")?);
        assert!(draw("1/22")? == draw("Z")?);
        assert!(draw("1/222")? != draw("Z2")?);
        let mut only_style = settings.clone();
        only_style.preview_features.retain(|tag| tag != "frac");
        assert!(draw("1/23")? == proof(&bytes, "1/2C", &letters, &only_style)?);
        assert!(draw("11/2/3")? == draw("11/⅔")?);
        assert!(draw("B")? == draw("C")?);
        assert!(draw("ABA")? == draw("ACA")?);
        settings.preview_features.clear();
        assert!(proof(&bytes, "ABA", &letters, &settings)? == proof(&bytes, "ACA", &letters, &settings)?);
        Ok(())
    }
    use craft_geom::{Point, Rect, Shape, shapes};
    use vectorcraft_doc::{Appearance, Node};
    #[test]
    fn sample_ignores_unused_advances_and_invisible_gradients() -> Result<(), String> {
        use vectorcraft_color::{Gradient, GradientPaint, Paint};
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.opacity = 0.;
        }
        let invisible = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(gradient))), Paint::None, 0.);
        for (i, art) in [Appearance::default_art(), invisible].into_iter().enumerate() {
            let x = 20. + i as f64 * 300.;
            let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 100., x + 150., 500.)), art);
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut b = doc.artboards[0].clone();
        b.id += 1;
        b.name = "B".into();
        b.rect = Rect::new(650., 0., 20650., 1000.);
        doc.artboards.push(b);
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for fit in [false, true] {
            let params = json!({"sample":"AA","autoSpace":fit,"gap":50});
            let result = session.execute("document.suggestKerning", &params).map_err(|e| e.to_string())?;
            assert_eq!(result["pairs"], if fit { "AA -50" } else { "AA -400" });
        }
        Ok(())
    }

    #[test]
    fn fitted_width_can_replace_an_oversized_advance() -> Result<(), String> {
        let mut doc = Document::new(1000., 50.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(900., 5., 920., 40.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut params = json!({"family":"Proof", "format":"ttf"});
        assert!(session.execute("document.exportFont", &params).is_err());
        params["autoSpace"] = json!(true);
        session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
        Ok(())
    }
    #[test]
    fn draft_settings_accept_an_open_path() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let mut path = BezPath::new();
        path.move_to((10., 10.));
        path.line_to((240., 60.));
        path.line_to((150., 420.));
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let settings = json!({"family":"Draft"});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        let before = session.journal.len();
        let result = session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(result["changed"], false);
        assert_eq!(session.journal.len(), before);
        assert!(session.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        Ok(())
    }

    #[test]
    fn unchanged_settings_recheck_the_current_character_map() {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let settings = json!({"family":"Proof","features":{"alternates":"A=B"}});
        doc.unknown.insert(KEY.into(), settings.clone());
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let before = session.journal.len();
        assert!(session.execute("document.setFontSettings", &settings).is_err());
        assert_eq!(session.journal.len(), before);
    }

    #[test]
    fn proof_applies_indic_ligatures_and_isolates_direction_runs() -> Result<(), String> {
        let block = |w| (Rect::new(20., 0., w, 600.).to_path(0.1), 500);
        let mut letters = Letters::from([('A', block(100.)), ('א', block(170.)), ('ב', block(230.)), ('क', block(280.)), ('Z', block(400.))]);
        let features = Features { ligatures: "कक=Z".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let draw = |s: &str, pairs: &str| proof(&export(&letters, "Proof", pairs, "ttf")?, s, &letters, &features);
        assert!(draw("Aאב", "")? == draw("Aאב", "Aב -60")?);
        assert!(draw("कक", "")? == draw("Z", "")?);
        Ok(())
    }

    #[test]
    fn proof_kerns_across_script_boundaries() -> Result<(), String> {
        let block = (Rect::new(20., 0., 320., 600.).to_path(0.1), 500);
        let letters = Letters::from([('A', block.clone()), ('Ω', block)]);
        let draw = |pairs: &str| proof(&export(&letters, "Proof", pairs, "ttf")?, "AΩ", &letters, &Features::default());
        assert!(draw("")? != draw("AΩ -60")?);
        Ok(())
    }

    #[test]
    fn proof_shapes_each_script_and_fits_positioned_marks() -> Result<(), String> {
        let block = |w| (Rect::new(20., 0., w, 800.).to_path(0.1), 500);
        let mut letters = Letters::from([('A', block(120.)), ('가', block(280.)), ('क', block(350.)), ('ि', block(190.)), ('\u{301}', block(95.))]);
        let features = Features { ligatures: "AA=A".into(), ..Default::default() };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let draw = |text| proof(&bytes, text, &letters, &features);
        assert!(draw("A가")? == draw("A가")?);
        let marked = draw("A\u{301}")?;
        assert_eq!(marked.data().len(), 840 * 180 * 4);
        assert!(marked.data()[..840 * 15 * 4].iter().all(|b| *b == 255));
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let table = face.tables().gsub.ok_or("Missing GSUB")?;
        assert!(table.scripts.find(ttf_parser::Tag::from_bytes(b"dev2")).is_some());
        Ok(())
    }

    #[test]
    fn proof_preserves_latin_order_in_a_right_to_left_sample() -> Result<(), String> {
        let block = |w| (Rect::new(20., 0., w, 600.).to_path(0.1), 500);
        let letters = Letters::from([('א', block(270.)), ('A', block(120.)), ('B', block(420.))]);
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let draw = |text| proof(&bytes, text, &letters, &Features::default());
        assert!(draw("אAB")? == draw("ABא")?);
        assert!(draw("A\u{301}").is_err_and(|e| e.contains("A\u{301}")));
        Ok(())
    }

    #[test]
    fn weight_drafts_and_composed_proofs() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        for i in 1..4 {
            let mut b = doc.artboards[0].clone();
            b.id += i;
            let x = f64::from(i) * 650.;
            b.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(b);
        }
        let mut draft = crate::Session::new();
        draft.add_document(doc.clone(), None);
        let settings = json!({"family":"Draft","sequence":"ABCD","features":{"weightMasters":"A=B"}});
        draft.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert!(draft.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        for i in 0..4 {
            let x = i as f64 * 650.;
            let path = shapes::rectangle(Rect::new(x + 20., 100., x + 100. + 80. * i as f64, 600.));
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut request = json!({"format":"png","family":"Demo","sequence":"e\u{301}éZ","features":{"ligatures":"ee=Z"}});
        request["sample"] = json!("e\u{301}");
        let composed = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
        request["sample"] = json!("é");
        let expected = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
        assert!(composed["dataBase64"] == expected["dataBase64"]);
        Ok(())
    }

    #[test]
    fn draft_spacing_does_not_require_finished_glyphs() -> Result<(), String> {
        let mut session = crate::Session::new();
        session.add_document(Document::new(300., 500.), None);
        let draft = json!({"family":"Proof", "sequence":"A", "autoSpace":true});
        session.execute("document.setFontSettings", &draft).map_err(|e| e.to_string())?;
        assert!(session.execute("document.exportFont", &json!({"format":"ttf"})).is_err());
        Ok(())
    }
    #[test]
    fn suggestions_report_missing_artwork() {
        let mut session = crate::Session::new();
        session.add_document(Document::new(300., 500.), None);
        assert!(session.execute("document.suggestKerning", &json!({"sequence":"A","sample":"AA"})).is_err());
    }
    #[test]
    fn font_command_unites_opposite_windings_and_rejects_clips() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        for (i, x) in [20., 120.].into_iter().enumerate() {
            let mut path = shapes::rectangle(Rect::new(x, 100., x + 200., 400.));
            if i == 1 {
                path = PathData::from_bezpath(&path.to_bezpath().reverse_subpaths());
            }
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|e| e.to_string())?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc.clone(), None);
        let settings = json!({"family":"Example"});
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        let steps = session.journal.len();
        session.execute("document.setFontSettings", &settings).map_err(|e| e.to_string())?;
        assert_eq!(session.journal.len(), steps);
        assert!(session.execute("document.setFontSettings", &json!({"family":"Example","features":[]})).is_err());
        assert!(session.execute("document.exportFont", &json!({"format":"ttf","features":[]})).is_err());
        let color = json!({"family":"Example","features":{"layers":"A=A#ff0000"}});
        session.execute("document.setFontSettings", &color).map_err(|e| e.to_string())?;
        session.execute("document.setFontSettings", &color).map_err(|e| e.to_string())?;
        assert_eq!(session.journal.len(), steps + 1);
        for (extra, red) in [(json!({}), true), (json!({"features":{}}), false)] {
            let mut request = extra;
            request["format"] = json!("png");
            request["sample"] = json!("A");
            let data = session.execute("document.exportFont", &request).map_err(|e| e.to_string())?;
            let bytes = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing proof")?).ok_or("Invalid proof data")?;
            let proof = tiny_skia::Pixmap::decode_png(&bytes).map_err(|e| e.to_string())?;
            assert_eq!(proof.data().as_chunks::<4>().0.contains(&[255, 0, 0, 255]), red);
        }
        let result = session.execute("document.exportFont", &json!({"format":"otf","family":"Example"})).map_err(|e| e.to_string())?;
        assert!(result["dataBase64"].as_str().is_some_and(|s| s.starts_with("T1RU")));
        let opts = json!({"family":"Example","autoSpace":true,"margin":45});
        session.execute("document.setFontSettings", &opts).map_err(|e| e.to_string())?;
        let before = session.journal.len();
        let suggested = session.execute("document.suggestKerning", &json!({"sample":"AA","gap":60})).map_err(|e| e.to_string())?;
        assert_eq!(suggested["pairs"], "AA -30");
        assert_eq!(session.journal.len(), before);
        for invalid in [json!({"gap":501}), json!({"gap":null}), json!({"gap":-1}), json!({"path":"file.ttf"})] {
            assert!(session.execute("document.suggestKerning", &invalid).is_err());
        }
        for invalid in [json!({"margin":501}), json!({"margin":-1}), json!({"autoSpace":null}), json!({"autoSpace":"true"})] {
            let mut params = invalid;
            params["format"] = json!("otf");
            assert!(session.execute("document.exportFont", &params).is_err());
        }
        for (params, expected) in [(json!({"format":"otf"}), 390), (json!({"format":"ttf","autoSpace":false}), 600)] {
            let data = session.execute("document.exportFont", &params).map_err(|e| e.to_string())?;
            let bytes = vectorcraft_format::base64_decode(data["dataBase64"].as_str().ok_or("Missing bytes")?).ok_or("Invalid font data")?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            assert_eq!(face.glyph_index('A').and_then(|id| face.glyph_hor_advance(id)), Some(expected));
        }
        assert!(session.execute("document.exportFont", &json!({"format":"ttf","family":"Example","baseline":1001})).is_err());
        let letters = collect(&doc, "", 800)?;
        assert!(letters[&'A'].0.contains(craft_geom::Point::new(150., 550.)));
        let mut overlap = doc.clone();
        let mut reference = overlap.artboards[0].clone();
        reference.name = "Reference artwork".into();
        overlap.artboards.push(reference);
        assert!(collect(&overlap, "", 800).is_err());
        let mut painted = doc.clone();
        std::sync::Arc::make_mut(&mut painted.layers[0]).appearance = Appearance::default_art().into();
        assert!(collect(&painted, "", 800).is_err());
        std::sync::Arc::make_mut(&mut doc.layers[0]).set_clips(true);
        assert!(collect(&doc, "", 800).is_err());
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn font_export_preserves_the_open_drawing() -> Result<(), String> {
        let mut doc = Document::new(600., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10., 20., 100., 200.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
        let path = std::env::temp_dir().join(format!("vc-font-source-{}.vectorcraft", std::process::id()));
        std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
        let mut session = crate::Session::new();
        session.add_document(doc, Some(path.to_string_lossy().into_owned()));
        let result = session.execute("document.exportFont", &json!({"format":"otf","family":"Example","path":path,"acknowledgeLoss":true}));
        let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
        assert!(result.is_err());
        assert_eq!(size, 0);
        Ok(())
    }
}
