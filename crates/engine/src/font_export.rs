use crate::cmd::{bad, fileio};
pub use crate::font_design::Letters;
pub use crate::font_import::MAX_FONT_IMPORT_BYTES;
pub use crate::font_opentype::{Features, GlyphMetrics};
use craft_geom::{Affine, BezPath, FillRule, PathData, Shape};
use serde_json::{Value, json};
use vectorcraft_doc::Document;

pub const KEY: &str = "vectorcraftFontDesign";

pub fn validate(letters: &Letters, family: &str, pairs: &str) -> Result<(), String> {
    crate::font_design::validate_settings(letters, family, pairs)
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

pub fn proof(bytes: &[u8], sample: &str, letters: &Letters, features: &Features) -> Result<tiny_skia::Pixmap, String> {
    let mut face = ttf_parser::Face::parse(bytes, 0).map_err(|e| e.to_string())?;
    if !letters.plan.masters.is_empty() {
        face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), f32::from(features.preview_weight)).ok_or("The weight axis is missing.")?;
    }
    let mut image = tiny_skia::Pixmap::new(840, 180).ok_or("Cannot allocate the preview.")?;
    image.fill(tiny_skia::Color::WHITE);
    let mut x = 0.;
    let mut left = 0.0_f32;
    let mut positions = Vec::new();
    let bounds = face.global_bounding_box();
    let mut top = f32::from(bounds.y_max.max(face.ascender()));
    let mut bottom = f32::from(bounds.y_min.min(face.descender()));
    let hb = harfrust::FontRef::from_index(bytes, 0).map_err(|e| e.to_string())?;
    let data = harfrust::ShaperData::new(&hb);
    let weight = harfrust::ShaperInstance::from_variations(&hb, [(harfrust::Tag::new(b"wght"), f32::from(features.preview_weight))]);
    let shaper = data.shaper(&hb).instance(Some(&weight)).build();
    let text: String = sample.chars().take(80).collect();
    let layers: std::collections::BTreeMap<_, _> =
        letters.plan.layers.iter().filter_map(|(ch, colors)| Some((face.glyph_index(*ch)?.0, colors))).collect();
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
            let shaped = shaper.shape(buffer, harfrust::ShapeOptions::new().features(&options));
            if let (Some(left_id), Some(first)) = (previous, shaped.glyph_infos().first())
                && let Some(kern) = face.tables().kern.and_then(|k| k.subtables.into_iter().next())
                && let Some(amount) = kern.glyphs_kerning(left_id, ttf_parser::GlyphId(first.glyph_id as u16))
            {
                x += f32::from(amount);
            }
            previous = shaped.glyph_infos().last().map(|g| ttf_parser::GlyphId(g.glyph_id as u16));
            for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                let id = ttf_parser::GlyphId(info.glyph_id as u16);
                if id.0 == 0 {
                    let end = shaped.glyph_infos().iter().map(|g| g.cluster).filter(|&offset| offset > info.cluster).min();
                    let cluster = run.get(info.cluster as usize..end.map_or(run.len(), |n| n as usize)).unwrap_or(run);
                    return Err(format!("The font cannot display this part of the sample.\n{cluster}"));
                }
                let origin = x + pos.x_offset as f32;
                let offset = pos.y_offset as f32;
                let mut place = |glyph, color| {
                    if let Some(b) = face.glyph_bounding_box(glyph) {
                        left = left.min(origin + f32::from(b.x_min));
                        top = top.max(offset + f32::from(b.y_max));
                        bottom = bottom.min(offset + f32::from(b.y_min));
                    }
                    positions.push((glyph, origin, offset, color));
                };
                if let Some(colors) = layers.get(&id.0) {
                    for (layer, color) in colors.iter() {
                        let color = letters.plan.palette_color(features.preview_palette, *color);
                        place(face.glyph_index(*layer).ok_or("A color layer is missing.")?, color);
                    }
                } else {
                    place(id, [0, 0, 0]);
                }
                x += pos.x_advance as f32;
            }
        }
    }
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
    let ArtboardMapping { mut letters, .. } = map_artboards(
        &st.doc.without_edit_modes(),
        &settings.sequence,
        settings.baseline,
        settings.auto_space,
        OutlineUse::Output,
        &settings.features,
    )
    .map_err(|e| bad(CMD, e))?;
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
            "sequence" | "baseline" | "pairs" | "sample" | "autoSpace" | "margin" | "features" => true,
            "gap" => suggest,
            "family" | "format" | "path" | "acknowledgeLoss" => !suggest,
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
    let pairs = text("pairs")?.unwrap_or("");
    if option("features").is_some_and(|v| !v.is_object()) {
        return Err(bad(cmd, "Use an object for font features."));
    }
    let features: Features =
        option("features").map(|v| serde_json::from_value(v.clone()).map_err(|e| bad(cmd, e.to_string()))).transpose()?.unwrap_or_default();
    let requested = if suggest { Some(text("sample")?.unwrap_or("")) } else { None };
    let use_for = requested.map_or(OutlineUse::Output, OutlineUse::Kerning);
    let mut letters = collect_outlines(&st.doc, text("sequence")?.unwrap_or(""), baseline as u16, auto_space, margin, use_for, &features)
        .map_err(|e| bad(cmd, e))?;
    if suggest {
        let gap = p
            .get("gap")
            .map(|v| v.as_u64().filter(|n| *n <= 500).ok_or_else(|| bad(cmd, "Use an integer gap from 0 to 500.")))
            .transpose()?
            .unwrap_or(50);
        let default: String = letters.keys().take(80).collect();
        let sample: String = text("sample")?.filter(|s| !s.is_empty()).unwrap_or(&default).chars().take(80).collect();
        features.apply_kerning_metrics(&mut letters, &sample, p.get("features").is_none()).map_err(|e| bad(cmd, e))?;
        if sample.char_indices().any(|(i, _)| vectorcraft_text::char_is_rtl(&sample, None, i)) {
            return Err(bad(cmd, "Kerning suggestions require a left-to-right sample."));
        }
        validate(&letters, "Proof", pairs).map_err(|e| bad(cmd, e))?;
        let pairs = crate::font_spacing::suggest_pairs(&letters, &sample, pairs, gap as u16).map_err(|e| bad(cmd, e))?;
        validate(&letters, "Proof", &pairs).map_err(|e| bad(cmd, e))?;
        let unmapped: String = sample.chars().take(80).filter(|ch| *ch != ' ' && !letters.contains_key(ch)).collect();
        let count = crate::font_design::parse_pairs(&pairs).map_err(|e| bad(cmd, e))?.len();
        return Ok(json!({"pairs":pairs, "unmapped":unmapped, "atCapacity":count == crate::font_design::MAX_PAIRS}));
    }
    let family = text("family")?.ok_or_else(|| bad(cmd, "Specify a font family."))?;
    features.apply(&mut letters).map_err(|e| bad(cmd, e))?;
    let bytes = if format == "png" {
        let ttf = export(&letters, family, pairs, "ttf").map_err(|e| bad(cmd, e))?;
        let default: String = letters.keys().take(80).collect();
        let sample = text("sample")?.filter(|s| !s.is_empty()).unwrap_or(&default);
        proof(&ttf, sample, &letters, &features).map_err(|e| bad(cmd, e))?.encode_png().map_err(|e| bad(cmd, e.to_string()))?
    } else {
        if p.get("sample").is_some() {
            return Err(bad(cmd, "Only PNG proofs accept sample text."));
        }
        export(&letters, family, pairs, format).map_err(|e| bad(cmd, e))?
    };
    fileio::write_or_return(path, &bytes, json!({"format":format,"glyphs":letters.len()}))
}

pub fn collect(doc: &Document, sequence: &str, baseline: u16) -> Result<Letters, String> {
    collect_spaced(doc, sequence, baseline, false, default_margin())
}

pub fn collect_spaced(doc: &Document, sequence: &str, baseline: u16, auto_space: bool, margin: u16) -> Result<Letters, String> {
    collect_outlines(doc, sequence, baseline, auto_space, margin, OutlineUse::Output, &Default::default())
}

pub fn collect_with_metrics(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    features: &Features,
) -> Result<Letters, String> {
    collect_outlines(doc, sequence, baseline, auto_space, margin, OutlineUse::Output, features)
}

/// Collects the initial values offered when a glyph first gets custom metrics.
pub fn collect_for_metric_defaults(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    features: &Features,
    character: char,
) -> Result<Letters, String> {
    collect_outlines(doc, sequence, baseline, auto_space, margin, OutlineUse::MetricDefaults(character), features)
}

#[derive(Clone, Copy)]
enum OutlineUse<'a> {
    Output,
    Kerning(&'a str),
    MetricDefaults(char),
}

type GlyphBoard = (char, craft_geom::Rect, Affine);

struct ArtboardMapping {
    letters: Letters,
    boards: Vec<GlyphBoard>,
    sampled: Option<String>,
}

struct CollectedGlyph {
    outline: BezPath,
    visible: Option<BezPath>,
    retains_contours: bool,
}

fn map_artboards(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    use_for: OutlineUse<'_>,
    features: &Features,
) -> Result<ArtboardMapping, String> {
    let sample = match use_for {
        OutlineUse::Kerning(sample) => Some(sample),
        _ => None,
    };
    let metric_defaults = matches!(use_for, OutlineUse::MetricDefaults(_));
    if !sequence.is_empty() && sequence.chars().count() != doc.artboards.len() {
        return Err("Enter one character for each artboard, in artboard order.".into());
    }
    if baseline > 1000 {
        return Err("Use an integer baseline from 0 to 1,000.".into());
    }
    let mut letters = Letters { baseline: baseline as i16, glyphs: Default::default(), plan: Default::default() };
    let mut chars = sequence.chars();
    let mut boards = Vec::new();
    for board in &doc.artboards {
        let name = board.name.trim();
        let ch = if let Some(c) = chars.next() {
            c
        } else if let Some(code) = name.strip_prefix("U+") {
            u32::from_str_radix(code, 16).ok().and_then(char::from_u32).ok_or("Invalid Unicode artboard name.")?
        } else if name.chars().count() == 1 {
            name.chars().next().ok_or("Missing character.")?
        } else {
            continue;
        };
        let r = board.rect;
        let scale = 1000. / r.height();
        let width = (r.width() * scale).round();
        if !r.is_finite() || r.height() <= 0. || r.width() <= 0. || !scale.is_finite() {
            return Err(format!("The glyph artboard has an invalid size.\n{ch}"));
        }
        let advance = if auto_space {
            1
        } else if metric_defaults {
            width.clamp(1., 16000.) as u16
        } else {
            width as u16
        };
        if letters.glyphs.insert(ch, (BezPath::new(), advance)).is_some() {
            return Err(format!("Multiple artboards map to this character.\n{ch}"));
        }
        boards.push((ch, r, Affine::new([scale, 0., 0., -scale, -r.x0 * scale, r.y0 * scale + f64::from(baseline)])));
    }
    if boards.is_empty() {
        return Err("Name each glyph artboard with a character or a code such as U+0041.".into());
    }
    let sampled = sample.map(|text| if text.is_empty() { letters.keys().take(80).collect::<String>() } else { text.chars().take(80).collect() });
    if let Some(sampled) = &sampled {
        let mut used = sampled.clone();
        if features.true_type_bearings != Some(false) && !features.glyph_metrics.is_empty() {
            let masters = features.metric_masters()?;
            let helpers: String = used.chars().filter(|ch| features.glyph_metrics.contains_key(ch)).filter_map(|ch| masters.get(&ch)).collect();
            used.push_str(&helpers);
        }
        boards.retain(|(ch, _, _)| used.contains(*ch));
        for (ch, (_, advance)) in &mut letters.glyphs {
            if !sampled.contains(*ch) {
                *advance = 1;
            }
        }
    }
    if let OutlineUse::MetricDefaults(character) = use_for {
        let master = if features.true_type_bearings == Some(false) { None } else { features.metric_masters()?.get(&character).copied() };
        boards.retain(|(ch, _, _)| *ch == character || Some(*ch) == master);
    }
    if !auto_space && !metric_defaults {
        for (ch, r, _) in &boards {
            if sampled.as_ref().is_none_or(|sample| sample.contains(*ch))
                && !features.glyph_metrics.contains_key(ch)
                && !(1.0..=16000.).contains(&(r.width() * (1000. / r.height())).round())
            {
                return Err(format!("The glyph artboard has an invalid size.\n{ch}"));
            }
        }
    }
    Ok(ArtboardMapping { letters, boards, sampled })
}

fn collect_outlines(
    doc: &Document,
    sequence: &str,
    baseline: u16,
    auto_space: bool,
    margin: u16,
    use_for: OutlineUse<'_>,
    features: &Features,
) -> Result<Letters, String> {
    if margin > 500 {
        return Err("Use an integer margin from 0 to 500.".into());
    }
    let doc = &*doc.without_edit_modes();
    let ArtboardMapping { mut letters, boards, sampled } = map_artboards(doc, sequence, baseline, auto_space, use_for, features)?;
    let mut shapes = std::collections::BTreeMap::<char, Vec<(PathData, FillRule)>>::new();
    let mut stack: Vec<_> = doc.layers.iter().map(|node| (node, false)).collect();
    let symbols = doc.symbol_boxes();
    while let Some((node, clipped)) = stack.pop() {
        if !node.visible || node.opacity <= 0. || node.is_guide() || node.is_template() {
            continue;
        }
        let path = node.stroke_path();
        let clipped = clipped
            || node.clips()
            || node.is_compound_shape()
            || node.extras().trace.is_some()
            || node.extras().mask.as_ref().is_some_and(|m| !m.disabled)
            || node.appearance.effects.iter().any(|effect| effect.visible)
            || node.appearance.items.iter().any(|item| item.visible() && item.effects().iter().any(|effect| effect.visible));
        let filled = node.appearance.items.iter().any(|item| {
            let vectorcraft_doc::AppearanceItem::Fill(f) = item else { return false };
            if !f.visible || f.opacity <= 0. || f.paint.is_none() {
                return false;
            }
            let vectorcraft_color::Paint::Gradient(g) = &f.paint else { return true };
            if g.gradient.kind == vectorcraft_color::GradientKind::Freeform
                && let Some(mesh) = &g.freeform
                && !mesh.points.is_empty()
            {
                return mesh.points.iter().any(|point| point.opacity > 0.);
            }
            g.gradient.stops.is_empty() || g.gradient.stops.iter().any(|stop| stop.opacity > 0.)
        });
        if matches!(&node.kind, vectorcraft_doc::NodeKind::Group { .. } | vectorcraft_doc::NodeKind::Layer { .. }) {
            let unsupported = clipped || filled || node.appearance.has_drawn_stroke();
            stack.extend(node.drawn_children().map(|child| (child, unsupported)));
            continue;
        }
        let Some(b) = node.geometric_bounds_with(&symbols) else { continue };
        if !clipped && path.is_some() && !filled && !node.appearance.has_drawn_stroke() {
            continue;
        }
        let Some(&(ch, _, matrix)) = boards.iter().find(|(_, r, _)| r.contains(b.center())) else { continue };
        if doc.artboards.iter().filter(|board| board.rect.contains(b.center())).nth(1).is_some() {
            return Err(format!("Overlapping artboards make the mapping ambiguous.\n{ch}"));
        }
        if clipped {
            return Err(format!("Expand group and layer appearances, traces, compound shapes and effects and flatten masks before exporting.\n{ch}"));
        }
        let p = path.ok_or_else(|| format!("Convert the artwork to paths.\n{ch}"))?;
        if !filled {
            if node.appearance.has_drawn_stroke() {
                return Err(format!("Apply a fill or expand strokes before exporting.\n{ch}"));
            }
            continue;
        }
        let rule = match &node.kind {
            vectorcraft_doc::NodeKind::Path { rule, .. } | vectorcraft_doc::NodeKind::Compound { rule, .. } => *rule,
            _ => return Err(format!("Convert the artwork to paths.\n{ch}")),
        };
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
    let preserve_metric_contours = if features.glyph_metrics.is_empty() { Default::default() } else { features.metric_contour_glyphs()? };
    let metric_defaults = matches!(use_for, OutlineUse::MetricDefaults(_));
    let cubic = features.true_type_bearings == Some(false);
    let mut collected = Vec::with_capacity(shapes.len());
    let mut use_visible = std::collections::BTreeSet::new();
    for (ch, paths) in shapes {
        let in_sample = sampled.as_deref().is_none_or(|sample| sample.contains(ch));
        let fit = auto_space && in_sample && !features.glyph_metrics.contains_key(&ch);
        let resolve_fill = || {
            let refs: Vec<_> = paths.iter().map(|(p, r)| (p, *r)).collect();
            craft_pathops::try_boolean_n(&refs, |inside| !inside.is_empty())
                .map(|fill| fill.to_bezpath())
                .map_err(|e| format!("The glyph paths could not be combined.\n{ch} {e:?}"))
        };
        let (outline, visible, retains_contours) = match paths.as_slice() {
            // The reference used to initialize a bearing must match the source contour
            // reference used once the glyph has explicit metrics. Fit the visible fill
            // and move the source contours by the same amount, including for weight masters.
            [(p, FillRule::NonZero)] if metric_defaults || preserve_metric_contours.contains(&ch) => {
                let outline = p.to_bezpath();
                let bounds = outline.control_box();
                let needs_limit_check = auto_space && (bounds.width() + f64::from(margin) > 16000. || bounds.y0 < -16000. || bounds.y1 > 16000.);
                let needs_fitted_reference =
                    auto_space && features.glyph_metrics.contains_key(&ch) && (cubic || bounds.x0 < -16000. || bounds.x1 > 16000.);
                let visible = (fit || needs_limit_check || needs_fitted_reference).then(resolve_fill).transpose()?;
                if needs_limit_check
                    && let Some(visible) = &visible
                    && crate::font_spacing::spacing_from_visible(&outline, visible, margin).is_err()
                    && crate::font_spacing::spacing_from_visible(visible, visible, margin).is_ok()
                {
                    use_visible.insert(ch);
                }
                (outline, visible, true)
            }
            [(p, FillRule::NonZero)] if !auto_space && !matches!(use_for, OutlineUse::Kerning(_)) && p.to_bezpath().area() != 0. => {
                (p.to_bezpath(), None, false)
            }
            _ => (resolve_fill()?, None, false),
        };
        collected.push((ch, CollectedGlyph { outline, visible, retains_contours }));
    }
    if !use_visible.is_empty() && !cubic {
        // Resolve both sides of an affected weight-master pair. Keeping source contours on one
        // side alone can break point correspondence. The font builder still checks compatibility.
        let mut related = std::collections::BTreeMap::<char, Vec<char>>::new();
        for (base, master) in features.metric_masters()? {
            related.entry(base).or_default().push(master);
            related.entry(master).or_default().push(base);
        }
        let mut pending: Vec<_> = use_visible.iter().copied().collect();
        while let Some(ch) = pending.pop() {
            if let Some(neighbors) = related.get(&ch) {
                pending.extend(neighbors.iter().copied().filter(|neighbor| use_visible.insert(*neighbor)));
            }
        }
    }
    for (ch, CollectedGlyph { mut outline, mut visible, retains_contours }) in collected {
        let Some(glyph) = letters.glyphs.get_mut(&ch) else { continue };
        if use_visible.contains(&ch) && retains_contours {
            outline = if let Some(fill) = visible.take() {
                fill
            } else {
                let path = PathData::from_bezpath(&outline);
                craft_pathops::try_boolean_n(&[(&path, FillRule::NonZero)], |inside| !inside.is_empty())
                    .map(|fill| fill.to_bezpath())
                    .map_err(|e| format!("The glyph paths could not be combined.\n{ch} {e:?}"))?
            };
        }
        let in_sample = sampled.as_deref().is_none_or(|sample| sample.contains(ch));
        let fit = auto_space && in_sample && !features.glyph_metrics.contains_key(&ch);
        if fit && visible.as_ref().is_some_and(BezPath::is_empty) {
            continue;
        }
        if auto_space && !outline.is_empty() {
            if fit {
                let fitted = match visible {
                    Some(visible) => crate::font_spacing::spacing_from_visible(&outline, &visible, margin),
                    None => crate::font_spacing::spacing(&outline, margin),
                };
                *glyph = fitted.map_err(|e| format!("{e}\n{ch}"))?;
                continue;
            }
            let mut outside_limit = crate::font_design::validate_coordinates(&outline).is_err();
            // Use the same fractional origin as the automatic preview before quantizing a CFF
            // outline or moving an out-of-range glyph to measure its explicit bearing.
            if (cubic || outside_limit)
                && features.glyph_metrics.contains_key(&ch)
                && let Ok((fitted, _)) = crate::font_spacing::spacing_from_visible(&outline, visible.as_ref().unwrap_or(&outline), margin)
            {
                outline = fitted;
                outside_limit = false;
            }
            // A manual advance can fit even when the requested automatic margins do not.
            // Center the remaining out-of-range outlines horizontally before measuring them.
            if outside_limit {
                let center = outline.control_box().center().x.round();
                outline.apply_affine(Affine::translate((-center, 0.)));
            }
        }
        glyph.0 = outline;
    }
    Ok(letters)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metric_artboards(outlines: impl IntoIterator<Item = (char, BezPath)>) -> crate::Result<Document> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, (ch, outline)) in outlines.into_iter().enumerate() {
            let x = index as f64 * 640.;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = ch.to_string();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let drawing = Affine::new([1., 0., 0., -1., x + 120., 800.]) * outline;
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&drawing), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad("document.exportFont", error.to_string()))?;
        }
        Ok(doc)
    }

    #[test]
    fn standalone_metrics_export_visible_glyphs_with_zero_signed_area() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut glyph = Rect::new(0., 0., 160., 200.).to_path(0.1);
        glyph.extend(Rect::new(260., 0., 420., 200.).to_path(0.1).reverse_subpaths());
        assert_eq!(glyph.area(), 0.);
        let doc = metric_artboards([('A', glyph)])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for auto_space in [false, true] {
            let result = session.execute(
                command,
                &json!({"format":"ttf","family":"Visible Fill","autoSpace":auto_space,"features":{"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}}),
            )?;
            let bytes =
                result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            let glyph = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
            let bounds = face.glyph_bounding_box(glyph).ok_or_else(|| bad(command, "Missing A outline."))?;
            assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(glyph)), (30, 450, Some(600)), "auto spacing {auto_space}");
        }
        Ok(())
    }

    #[test]
    fn font_metric_defaults_keep_fractional_cff_ink() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = Rect::new(0.2, 0., 200.6, 200.).to_path(0.1);
        let doc = metric_artboards([('A', glyph)])?;
        let mut features = Features { true_type_bearings: Some(false), ..Default::default() };
        let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
        let advance = letters[&'A'].1;
        let left_bearing = features.default_bearing(&letters, 'A').map_err(|error| bad(command, error))?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut ink = |features: &Features| {
            let result = session.execute(command, &json!({"format":"otf","family":"Fractional","autoSpace":true,"margin":50,"features":features}))?;
            let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            visible_ink_metrics(&face, 'A')
        };
        let fitted = ink(&features)?;
        assert_eq!((fitted.0, fitted.2), (50, Some(301)));
        features.glyph_metrics.insert('A', GlyphMetrics { advance, left_bearing });
        assert_eq!(ink(&features)?, fitted, "setting the initial CFF metric preserves ink and advance");
        features.glyph_metrics.get_mut(&'A').unwrap().left_bearing = -25;
        assert_eq!(ink(&features)?.1 + 25, fitted.1 - fitted.0, "a bearing over the origin preserves width");
        Ok(())
    }

    #[test]
    fn font_metric_suggestions_ignore_inherited_metrics_for_remapped_unsampled_glyphs() -> crate::Result<()> {
        let block = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let mut session = crate::Session::new();
        session.add_document(metric_artboards([('A', block.clone()), ('V', block.clone()), ('B', block)])?, None);
        let features = json!({"glyphMetrics":{"B":{"advance":600,"leftBearing":30}}});
        session.execute("document.setFontSettings", &json!({"family":"Remapped","sequence":"AVB","features":features}))?;
        let command = "document.suggestKerning";
        let original = session.execute(command, &json!({"sample":"AV"}))?;
        let remapped = session.execute(command, &json!({"sample":"AV","sequence":"AVC"}))?;
        assert_eq!(remapped["pairs"], original["pairs"]);
        assert!(session.execute(command, &json!({"sample":"AB","sequence":"AVC"})).is_err(), "a sampled inherited metric is still validated");
        assert!(
            session.execute(command, &json!({"sample":"AV","sequence":"AVC","features":features})).is_err(),
            "explicit invalid input is still rejected"
        );
        assert!(session.execute("document.exportFont", &json!({"format":"ttf","sequence":"AVC"})).is_err(), "a full export validates every metric");
        Ok(())
    }

    #[test]
    fn font_metric_overrides_keep_a_fitted_wide_glyph_exportable_and_measurable() -> crate::Result<()> {
        let command = "document.exportFont";
        for (left, right, expected_advance, true_type_pair) in [(900., 920., 500, "AA -50"), (900.01, 920.03, 501, "AA -51")] {
            let mut doc = Document::new(1000., 50.);
            doc.artboards[0].name = "A".into();
            let layer = doc.layers[0].id;
            let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(left, 5., right, 40.)), Appearance::default_art());
            doc.insert(Some(layer), 0, node).map_err(|error| bad(command, error.to_string()))?;
            let mut session = crate::Session::new();
            session.add_document(doc.clone(), None);
            for (format, bearing_model) in [("ttf", true), ("otf", false)] {
                let mut features = Features { true_type_bearings: Some(bearing_model), ..Default::default() };
                let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
                let (_, advance) = letters.get(&'A').ok_or_else(|| bad(command, "Missing default A metrics."))?;
                let left_bearing = features.default_bearing(&letters, 'A').map_err(|error| bad(command, error))?;
                let fitted = session.execute("document.suggestKerning", &json!({"sample":"AA","autoSpace":true,"features":features}))?;
                features.glyph_metrics.insert('A', GlyphMetrics { advance: *advance, left_bearing });
                let result = session.execute(command, &json!({"format":format,"family":"Wide","autoSpace":true,"features":features}))?;
                let bytes =
                    result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
                let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
                let id = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
                let bbox = face.glyph_bounding_box(id).ok_or_else(|| bad(command, "Missing ink."))?;
                assert_eq!((bbox.x_min, bbox.x_max, face.glyph_hor_advance(id)), (50, 450, Some(expected_advance)));
                let measured = session.execute("document.suggestKerning", &json!({"sample":"AA","autoSpace":true,"features":features}))?;
                assert_eq!(fitted["pairs"], "AA -50");
                assert_eq!(measured["pairs"], if bearing_model { true_type_pair } else { "AA -50" });
                features.glyph_metrics.get_mut(&'A').ok_or_else(|| bad(command, "Missing custom A metrics."))?.left_bearing = 15900;
                assert!(session.execute(command, &json!({"format":format,"family":"Wide","autoSpace":true,"features":features})).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn font_metric_defaults_ignore_canceled_contours_outside_the_fit() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut doc = Document::new(16020., 1000.);
        doc.artboards[0].name = "A".into();
        let layer = doc.layers[0].id;
        let mut glyph = Rect::new(10., 100., 210., 300.).to_path(0.1);
        let canceled = Rect::new(15950., 100., 16000., 300.).to_path(0.1);
        glyph.extend(canceled.iter());
        glyph.extend(canceled.reverse_subpaths());
        let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&glyph), Appearance::default_art());
        doc.insert(Some(layer), 0, node).map_err(|error| bad(command, error.to_string()))?;
        let mut features = Features::default();
        let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
        let advance = letters[&'A'].1;
        let left_bearing = features.default_bearing(&letters, 'A').map_err(|error| bad(command, error))?;
        features.glyph_metrics.insert('A', GlyphMetrics { advance, left_bearing });
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let result = session.execute(command, &json!({"format":"ttf","family":"Canceled","autoSpace":true,"features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let id = face.glyph_index('A').ok_or_else(|| bad(command, "Missing A."))?;
        let bbox = face.glyph_bounding_box(id).ok_or_else(|| bad(command, "Missing ink."))?;
        assert_eq!((bbox.x_min, bbox.x_max, face.glyph_hor_advance(id)), (50, 250, Some(300)));
        Ok(())
    }

    #[test]
    fn font_metric_master_pairs_resolve_compatible_visible_contours_when_needed() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut doc = Document::new(16020., 1000.);
        doc.artboards[0].name = "A".into();
        let mut board = doc.artboards[0].clone();
        board.id += 1;
        board.name = "B".into();
        board.rect = Rect::new(16100., 0., 32120., 1000.);
        doc.artboards.push(board);
        let layer = doc.layers[0].id;
        for (index, shift) in [0., 16100.].into_iter().enumerate() {
            let mut outline = Rect::new(shift + 10., 500., shift + 210., 700.).to_path(0.1);
            let canceled = Rect::new(shift + 15950., 500., shift + 16000., 700.).to_path(0.1);
            outline.extend(canceled.iter());
            outline.extend(canceled.reverse_subpaths());
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&outline), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad(command, error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B","glyphMetrics":{"B":{"advance":600,"leftBearing":60}}});
        let result = session.execute(command, &json!({"format":"ttf","family":"Master Limits","autoSpace":true,"features":features}))?;
        let bytes = result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing export."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        assert!(face.is_variable());
        for (character, expected) in [('A', (50, 250, Some(300))), ('B', (60, 260, Some(600)))] {
            let id = face.glyph_index(character).ok_or_else(|| bad(command, format!("Missing glyph {character}.")))?;
            let bounds = face.glyph_bounding_box(id).ok_or_else(|| bad(command, format!("Missing outline for {character}.")))?;
            assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(id)), expected, "glyph {character}");
        }
        let suggestions = session.execute("document.suggestKerning", &json!({"sample":"AA","autoSpace":true,"margin":50,"features":features}))?;
        assert_eq!(suggestions["pairs"], "AA -50");
        Ok(())
    }

    fn visible_ink_metrics(face: &ttf_parser::Face<'_>, character: char) -> crate::Result<(u32, u32, Option<u16>)> {
        let command = "document.exportFont";
        let glyph = face.glyph_index(character).ok_or_else(|| bad(command, format!("Missing {character}.")))?;
        let mut pen = Pen(tiny_skia::PathBuilder::new());
        face.outline_glyph(glyph, &mut pen).ok_or_else(|| bad(command, "Missing exported outline."))?;
        let outline = pen.0.finish().ok_or_else(|| bad(command, "Missing exported ink."))?;
        let mut image = tiny_skia::Pixmap::new(600, 400).ok_or_else(|| bad(command, "Cannot allocate the test image."))?;
        image.fill_path(
            &outline,
            &tiny_skia::Paint { anti_alias: false, ..Default::default() },
            tiny_skia::FillRule::Winding,
            tiny_skia::Transform::from_translate(0., 300.),
            None,
        );
        let mut columns = (0..image.width()).filter(|&x| (0..image.height()).any(|y| image.pixel(x, y).is_some_and(|p| p.alpha() != 0)));
        let left = columns.next().ok_or_else(|| bad(command, "Missing visible ink."))?;
        Ok((left, columns.next_back().unwrap_or(left) + 1, face.glyph_hor_advance(glyph)))
    }

    #[test]
    fn initializing_custom_metrics_keeps_fitted_ink_and_advance() -> crate::Result<()> {
        let command = "document.exportFont";
        let mut glyph = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let canceled = Rect::new(-100., 0., -50., 200.).to_path(0.1);
        glyph.extend(canceled.iter());
        glyph.extend(canceled.reverse_subpaths());
        let doc = metric_artboards([('A', glyph)])?;
        let mut features = Features::default();
        let letters = collect_for_metric_defaults(&doc, "", 800, true, 50, &features, 'A').map_err(|error| bad(command, error))?;
        let advance = letters[&'A'].1;
        let left_bearing = features.default_bearing(&letters, 'A').map_err(|error| bad(command, error))?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let mut ink = |features: &Features| {
            let result =
                session.execute(command, &json!({"format":"ttf","family":"Initial metrics","autoSpace":true,"margin":50,"features":features}))?;
            let bytes =
                result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            visible_ink_metrics(&face, 'A')
        };
        let fitted = ink(&features)?;
        assert_eq!(fitted, (50, 250, Some(300)));
        features.glyph_metrics.insert('A', GlyphMetrics { advance, left_bearing });
        assert_eq!(ink(&features)?, fitted, "initializing metrics must preserve fitted ink");
        features.glyph_metrics.get_mut(&'A').unwrap().left_bearing += 20;
        assert_eq!(ink(&features)?, (70, 270, Some(300)), "changing the bearing still moves the ink");
        features.glyph_metrics.clear();
        assert_eq!(ink(&features)?, fitted, "resetting custom metrics restores the original fit");
        Ok(())
    }

    #[test]
    fn weight_base_auto_space_matches_export_when_only_its_master_has_metrics() -> crate::Result<()> {
        let command = "document.exportFont";
        let visible = Rect::new(0., 0., 200., 200.).to_path(0.1);
        let canceled = Rect::new(-100., 0., -50., 200.).to_path(0.1);
        let mut master = visible.clone();
        master.extend(canceled.iter());
        master.extend(canceled.reverse_subpaths());
        let doc = metric_artboards([('A', master.clone()), ('B', master), ('V', visible)])?;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B","glyphMetrics":{"B":{"advance":600,"leftBearing":30}}});
        let result = session.execute(command, &json!({"format":"ttf","family":"Master Spacing","autoSpace":true,"margin":50,"features":features}))?;
        let bytes =
            result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        assert_eq!(visible_ink_metrics(&face, 'A')?, (50, 250, Some(300)), "Auto Space fits only visible ink");
        let suggestions =
            session.execute("document.suggestKerning", &json!({"sample":"VA","autoSpace":true,"margin":50,"gap":50,"features":features}))?;
        assert_eq!(suggestions["pairs"].as_str(), Some("VA -50"));
        Ok(())
    }

    #[test]
    fn standalone_font_metrics_align_kerning_and_exported_ink() -> crate::Result<()> {
        let command = "document.exportFont";
        let glyph = BezPath::from_svg("M0,0 L200,0 L200,400 L0,400 Q-100,200 0,0 Z M-60,0 L0,0 L0,400 L-60,400 Z")
            .map_err(|error| bad(command, error.to_string()))?;
        let doc = metric_artboards([('A', glyph), ('V', Rect::new(0., 0., 220., 400.).to_path(0.1))])?;
        let settings = json!({"glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let features: Features = serde_json::from_value(settings.clone()).map_err(|error| bad(command, error.to_string()))?;
        let mut positioned = collect_outlines(&doc, "", 800, true, 40, OutlineUse::Kerning("AV"), &features).map_err(|error| bad(command, error))?;
        features.apply_kerning_metrics(&mut positioned, "AV", false).map_err(|error| bad(command, error))?;
        let suggested_left = positioned[&'A'].0.bounding_box().x0;

        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let response = session.execute(command, &json!({"format":"ttf","family":"Metrics","autoSpace":true,"margin":40,"features":settings}))?;
        let bytes =
            response["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
        let id = face.glyph_index('A').ok_or_else(|| bad(command, "Missing exported A."))?;
        let mut pen = Pen(tiny_skia::PathBuilder::new());
        face.outline_glyph(id, &mut pen).ok_or_else(|| bad(command, "Missing exported outline."))?;
        let bounds = pen.0.finish().and_then(|path| path.compute_tight_bounds()).ok_or_else(|| bad(command, "Missing exported ink."))?;
        assert!((suggested_left - f64::from(bounds.left())).abs() < 0.1, "suggestions x={suggested_left}, export x={}", bounds.left());
        Ok(())
    }

    #[test]
    fn kerning_measures_unmoved_weight_masters_at_the_coordinate_limit() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let outline = BezPath::from_svg("M0,0 L200,0 L200,400 L0,400 C-20,380 -20,20 0,0 Z").map_err(|error| bad(command, error.to_string()))?;
        let doc = metric_artboards([('A', outline.clone()), ('B', outline)])?;
        let features = json!({"weightMasters":"B=A","glyphMetrics":{
            "A":{"advance":600,"leftBearing":-16000},"B":{"advance":600,"leftBearing":0}
        }});
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        session.execute("document.exportFont", &json!({"format":"ttf","family":"Master Limits","autoSpace":true,"features":features}))?;
        let result = session.execute(command, &json!({"sample":"AB","autoSpace":true,"features":features}))?;
        assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AB -")), "{result}");
        Ok(())
    }

    #[test]
    fn custom_metric_masters_keep_contours_for_suggestions_and_full_export() -> crate::Result<()> {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::{Appearance, Node};
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (i, (name, second)) in [("A", Some(120.)), ("B", Some(230.)), ("V", None)].into_iter().enumerate() {
            let x = 640. * i as f64;
            let mut board = template.clone();
            board.id = (i + 1) as u32;
            board.name = name.into();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let mut path = shapes::rectangle(Rect::new(x + 30., 150., x + 190., 700.));
            if let Some(second) = second {
                path.subpaths.extend(shapes::rectangle(Rect::new(x + second, 200., x + second + 140., 620.)).subpaths);
            }
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), i, node).map_err(|error| bad("document.suggestKerning", error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for auto_space in [false, true] {
            let result = session.execute(
                "document.suggestKerning",
                &json!({"sample":"AV", "autoSpace":auto_space, "features":{"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}}),
            )?;
            assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "auto spacing {auto_space}: {result}");
        }
        let command = "document.exportFont";
        for auto_space in [false, true] {
            let result = session.execute(
                command,
                &json!({
                    "format":"ttf", "family":"Master outlines", "autoSpace":auto_space, "margin":100,
                    "features":{"weightMasters":"A=B", "glyphMetrics":{
                        "A":{"advance":600,"leftBearing":30}, "B":{"advance":600,"leftBearing":30}
                    }}
                }),
            )?;
            let bytes =
                result["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or_else(|| bad(command, "Missing exported font."))?;
            let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| bad(command, error.to_string()))?;
            assert!(face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), 900.).is_some());
            for ch in ['A', 'B', 'V'] {
                let glyph = face.glyph_index(ch).ok_or_else(|| bad(command, format!("Missing {ch}.")))?;
                let expected = if auto_space && ch == 'V' { 360 } else { 600 };
                assert_eq!(face.glyph_hor_advance(glyph), Some(expected), "auto spacing {auto_space}, {ch}");
            }
        }
        Ok(())
    }

    #[test]
    fn kern_suggestions_preserve_visible_weight_masters_with_zero_signed_area() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, (name, second_x)) in [("A", Some(140.)), ("B", Some(390.)), ("V", None)].into_iter().enumerate() {
            let x = 640. * index as f64;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = name.into();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let mut path = Rect::new(x + 40., 300., x + 340., 400.).to_path(0.1);
            if let Some(second_x) = second_x {
                // Opposite-winding rectangles have equal signed areas. A still has four
                // visible islands where they cross, while B has two disjoint filled rectangles.
                path.extend(Rect::new(x + second_x, 200., x + second_x + 100., 500.).to_path(0.1).reverse_subpaths());
                assert_eq!(path.area(), 0.);
            }
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad("document.suggestKerning", error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        for auto_space in [true, false] {
            let result = session.execute(
                "document.suggestKerning",
                &json!({"sample":"AV", "autoSpace":auto_space, "features":{"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}}}),
            )?;
            assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "auto spacing {auto_space}: {result}");
        }
        Ok(())
    }

    #[test]
    fn kern_suggestions_do_not_fit_the_advance_of_an_unsampled_weight_master() -> crate::Result<()> {
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, (name, x, artboard_width, glyph_width)) in
            [("A", 0., 600., 320.), ("B", 640., 16000., 15900.), ("V", 16680., 600., 240.)].into_iter().enumerate()
        {
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = name.into();
            board.rect = Rect::new(x, 0., x + artboard_width, 1000.);
            doc.artboards.push(board);
            let path = shapes::rectangle(Rect::new(x + 20., 150., x + 20. + glyph_width, 700.));
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad("document.suggestKerning", error.to_string()))?;
        }
        let heavy = doc.layers[0].children().unwrap()[1].id;
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let features = json!({"weightMasters":"A=B", "glyphMetrics":{"A":{"advance":600,"leftBearing":30}}});
        let options = json!({"sample":"AV","autoSpace":true,"margin":100,"features":features});
        let result = session.execute("document.suggestKerning", &options)?;
        assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "{result}");
        // The same helper now extends past +16,000 in font units, while its center remains on B.
        session.execute("object.move", &json!({"ids":[heavy.0], "dx":160, "dy":0}))?;
        let shifted = session.execute("document.suggestKerning", &options).expect("an unsampled heavy master can be repositioned");
        assert_eq!(shifted, result);

        for (command, params) in [
            ("document.suggestKerning", json!({"sample":"BV","autoSpace":true,"margin":100,"features":features})),
            ("document.exportFont", json!({"format":"ttf","family":"Proof bearings","autoSpace":true,"margin":100,"features":features})),
        ] {
            let error = session.execute(command, &params).expect_err("B needs a fitted advance in this output");
            assert!(error.to_string().contains("margins"), "{command}: {error}");
        }
        Ok(())
    }

    #[test]
    fn cff_kerning_sample_skips_an_unneeded_open_weight_master() -> crate::Result<()> {
        let command = "document.suggestKerning";
        let mut doc = Document::new(600., 1000.);
        let layer = doc.layers[0].id;
        let template = doc.artboards.pop().unwrap();
        for (index, ch) in ['A', 'B', 'V'].into_iter().enumerate() {
            let x = index as f64 * 640.;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = ch.to_string();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let path = if ch == 'B' {
                let mut open = BezPath::new();
                open.move_to((x + 20., 150.));
                open.line_to((x + 210., 650.));
                open.line_to((x + 320., 150.));
                PathData::from_bezpath(&open)
            } else {
                shapes::rectangle(Rect::new(x + 20., 150., x + 340., 700.))
            };
            let node = Node::path(doc.alloc_id(), path, Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| bad(command, error.to_string()))?;
        }
        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let params = |sample, true_type| {
            json!({"sample":sample,"autoSpace":true,"features":{
                "trueTypeBearings":true_type,"weightMasters":"A=B","glyphMetrics":{"A":{"advance":600,"leftBearing":30}}
            }})
        };
        let result = session.execute(command, &params("AV", false))?;
        assert!(result["pairs"].as_str().is_some_and(|pairs| pairs.starts_with("AV -")), "{result}");
        for options in [params("AV", true), params("BV", false)] {
            let error = session.execute(command, &options).expect_err("This output needs the open glyph B");
            assert!(error.to_string().contains("Close all paths"), "{error}");
        }
        Ok(())
    }

    #[test]
    fn variable_heavy_outline_uses_its_requested_left_bearing() -> Result<(), String> {
        use crate::font_opentype::GlyphMetrics;

        let curve = |x, upper, lower| {
            let mut path = BezPath::new();
            path.move_to((0., 0.));
            path.line_to((200., 0.));
            path.line_to((200., 400.));
            path.line_to((0., 400.));
            path.curve_to((x, upper), (x, lower), (0., 0.));
            path.close_path();
            (path, 600)
        };
        let mut letters = Letters::from([('A', curve(-5., 300., 100.)), ('B', curve(-20., 380., 20.))]);
        let features = Features {
            weight_masters: "A=B".into(),
            glyph_metrics: std::collections::BTreeMap::from([('B', GlyphMetrics { advance: 600, left_bearing: 30 })]),
            ..Default::default()
        };
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof bearings", "", "ttf")?;
        let mut face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        for (character, weight) in [('B', 400.), ('A', 900.)] {
            face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), weight).ok_or("Missing weight axis")?;
            let glyph = face.glyph_index(character).ok_or("Missing glyph")?;
            let mut pen = Pen(tiny_skia::PathBuilder::new());
            face.outline_glyph(glyph, &mut pen).ok_or("Missing outline")?;
            let left = pen.0.finish().ok_or("Empty outline")?.bounds().left();
            assert_eq!(left, 30., "the outline of {character} at weight {weight}");
        }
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
            glyph_metrics: std::collections::BTreeMap::from([('A', GlyphMetrics { advance: 510, left_bearing: 30 })]),
            small_caps: "a=A".into(),
            stylistic_sets: std::collections::BTreeMap::from([(1, "B=C,3=C".into())]),
            fractions: "1/2=½,1/22=Z,2/3=⅔".into(),
            contextual: "ABA=C".into(),
            ..Default::default()
        };
        settings.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let glyph = face.glyph_index('A').ok_or("Missing substituted glyph A.")?;
        assert_eq!((face.glyph_hor_advance(glyph), face.glyph_hor_side_bearing(glyph)), (Some(510), Some(30)));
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
    use craft_geom::{Rect, Shape, shapes};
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
