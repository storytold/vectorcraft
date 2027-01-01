use super::driver::layout_with;
use super::{Affine, CharStyle, Ctx, EPS, FirstBaselineMeasure, Point, PositionedGlyph, RubyAlign, RubyPosition, Shape, TextKind, TextObject};

/// Fixed work floor for one text object's ruby annotations. The budget charges the
/// candidate glyph indices that would be copied per span and the persisted reading bytes that
/// would be trimmed, split and shaped. This keeps malformed overlapping annotations from
/// multiplying layout work while leaving the base text intact.
const MAX_RUBY_LAYOUT_WORK: usize = 200_000;
const RUBY_LAYOUT_WORK_PER_BASE_GLYPH: usize = 1_024;

/// Each nonempty piece starts a separate reading layout. Allow ordinary readings over
/// the base glyphs plus a small amount of overlap without multiplying that layout work.
const EXTRA_RUBY_LAYOUT_PIECES: usize = 64;

pub(super) fn work_limit_for_base_glyphs(glyphs: usize) -> usize {
    MAX_RUBY_LAYOUT_WORK.saturating_add(glyphs.saturating_mul(RUBY_LAYOUT_WORK_PER_BASE_GLYPH))
}

/// Ruby (furigana): lays each reading out over its base text in line space, grows the line's
/// ascent/descent so the ruby fits, and moves the lines after it on in the block direction.
///
/// Positions are measured from the line's baseline. Vertical type uses the same geometry — ruby
/// "above" the baseline is right of the column once the lines are turned — with each reading
/// character set upright along the column (a quarter turn that the final vertical turn undoes).
/// A reading over a line break is split between the lines, by the base characters' share of it.
/// A reading wider than its base hangs over the neighbours (`overhang`), or is squeezed to the
/// base's width. Type on a path is left out (it has no above/below).
pub(super) fn ruby_layout(cx: &mut Ctx<'_>, t: &TextObject, work_limit: usize) {
    let line_count = cx.out.lines.len();
    if line_count == 0 || cx.out.glyphs.is_empty() {
        return;
    }
    let base_baselines = cx.out.lines.iter().map(|line| line.baseline).collect::<Vec<_>>();
    let old_ascent = cx.out.lines.iter().map(|line| line.ascent).collect::<Vec<_>>();
    let old_descent = cx.out.lines.iter().map(|line| line.descent).collect::<Vec<_>>();
    let Some(pieces) = ruby_pieces(cx, t, work_limit) else {
        cx.out.ruby_omitted = true;
        return;
    };
    // Phase A: shape each reading, place it relative to the (unshifted) baseline, and note how
    // far above/below the baseline its ink reaches.
    let placed = place_ruby_pieces(cx, &pieces, &base_baselines, &old_descent);
    cx.out.ruby_readings =
        pieces.into_iter().map(|piece| crate::RubyReading { base: piece.base, run: piece.run, byte: piece.byte, text: piece.reading }).collect();
    if !placed.is_empty() {
        grow_ruby_lines(cx, t, placed, &old_ascent, &old_descent);
    }
}

// One piece of base text on one line, with the part of the reading that belongs to it.
struct RubyPiece {
    line: usize,
    x0: f64,
    x1: f64,
    run: usize,
    byte: usize,
    base: std::ops::Range<usize>,
    reading: String,
    style: CharStyle,
    position: RubyPosition,
    align: RubyAlign,
    base_size: f64,
    overhang: bool,
}

struct PlacedRuby {
    line: usize,
    glyphs: Vec<PositionedGlyph>,
    ascent: f64,
    descent: f64,
}

struct RubyLayoutRange {
    text_len: usize,
    longest: usize,
}

fn ruby_pieces(cx: &Ctx<'_>, t: &TextObject, work_limit: usize) -> Option<Vec<RubyPiece>> {
    use std::collections::BTreeMap;

    if t.ruby.is_empty() {
        return Some(Vec::new());
    }

    let text_len = cx.text.len();
    // The glyphs by their byte, to find a span's without a scan of them all for each span.
    let byte_of = |i: usize| cx.out.glyphs.get(i).map_or(0, |g| g.byte);
    let mut by_byte: Vec<usize> = (0..cx.out.glyphs.len()).collect();
    by_byte.sort_by_key(|&i| byte_of(i));
    let longest = cx.out.glyphs.iter().map(|g| g.len.max(1)).max().unwrap_or(1);
    let mut style_work = std::collections::HashMap::new();
    let owned_style_bytes = |i: usize, reading: &str| {
        cx.out.glyphs.get(i).map_or(0, |glyph| {
            let style = cx.set_style_at(glyph.byte);
            let key = style as *const _ as usize;
            let (bytes, composite) = style_work.entry(key).or_insert_with(|| {
                (char_style_heap_bytes(style), style.file_font_id.is_none().then(|| cx.db.composite_font(&style.font_family)).flatten())
            });
            let runs = composite.as_ref().and_then(|font| cx.db.composite_run_count_for_font(font, reading));
            let runs = runs.or_else(|| composite.as_ref().map(|_| reading.chars().count()));
            ruby_style_work(*bytes, runs)
        })
    };
    let glyph_info = |i: usize| {
        cx.out.glyphs.get(i).map(|glyph| (glyph.byte, glyph.byte.saturating_add(glyph.len.max(1)), glyph.line, cx.out.marker_of(i).is_some()))
    };
    if !ruby_layout_within_budget(&t.ruby, &by_byte, byte_of, glyph_info, owned_style_bytes, RubyLayoutRange { text_len, longest }, work_limit) {
        // Keep all persisted annotations unchanged and leave the ordinary base layout visible.
        // Returning no pieces also avoids exposing a partially laid-out subset of the readings.
        return None;
    }
    let mut pieces = Vec::new();
    for span in &t.ruby {
        let (start, end) = (span.start.min(text_len), span.end.min(text_len));
        if start >= end {
            continue;
        }
        // The base glyphs of the span, by line; a glyph's cluster is its byte range (`len`, or
        // one byte for generated glyphs). A list marker is not part of the base.
        let mut by_line: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let hi = by_byte.partition_point(|&i| byte_of(i) < end);
        let lo = by_byte.partition_point(|&i| byte_of(i).saturating_add(longest) <= start).min(hi);
        let mut hits: Vec<usize> = by_byte.get(lo..hi).unwrap_or_default().to_vec();
        // In glyph order, as the scan found them.
        hits.sort_unstable();
        for i in hits {
            let Some(glyph) = cx.out.glyphs.get(i) else { continue };
            let glyph_end = glyph.byte.saturating_add(glyph.len.max(1));
            if glyph.byte < end && glyph_end > start && cx.out.marker_of(i).is_none() {
                by_line.entry(glyph.line).or_default().push(i);
            }
        }
        let total: usize = by_line.values().map(Vec::len).sum();
        if total == 0 {
            continue;
        }
        let reading = span.text.trim();
        if reading.is_empty() {
            continue;
        }
        collect_ruby_pieces_for_span(cx, span, start, reading, total, &by_line, &mut pieces);
    }
    Some(pieces)
}

fn char_style_heap_bytes(style: &vectorcraft_doc::text::CharStyle) -> usize {
    use std::mem::size_of;

    style.font_family.len()
        + style.font_style.len()
        + style.font_version.as_deref().map_or(0, str::len)
        + style.font_postscript.as_deref().map_or(0, str::len)
        + style.font_axes.keys().map(|key| size_of::<(String, f64)>() + key.len()).sum::<usize>()
        + style.features.len() * size_of::<String>()
        + style.features.iter().map(String::len).sum::<usize>()
        + style.style_name.as_deref().map_or(0, str::len)
        + style.language.as_deref().map_or(0, str::len)
        + style.glyph_alternate.as_ref().map_or(0, |glyph| glyph.font.len() + glyph.version.len())
        + vectorcraft_doc::paint_heap_bytes(&style.fill)
        + vectorcraft_doc::paint_heap_bytes(&style.stroke)
        + style.stroke_dash.as_ref().map_or(0, |dash| dash.pattern.len() * size_of::<f64>())
}

fn ruby_layout_within_budget(
    spans: &[vectorcraft_doc::text::RubySpan],
    by_byte: &[usize],
    byte_of: impl Fn(usize) -> usize,
    glyph_info: impl Fn(usize) -> Option<(usize, usize, usize, bool)>,
    mut style_name_bytes: impl FnMut(usize, &str) -> usize,
    range: RubyLayoutRange,
    limit: usize,
) -> bool {
    let mut work = 0usize;
    let mut pieces_left = by_byte.len().saturating_add(EXTRA_RUBY_LAYOUT_PIECES);
    for span in spans {
        work = work.saturating_add(1);
        if work > limit {
            return false;
        }
        let (start, end) = (span.start.min(range.text_len), span.end.min(range.text_len));
        if start >= end {
            continue;
        }

        // This is the same conservative candidate range copied below. Charge it before the
        // rendering allocation and its ordering/filtering work.
        let hi = by_byte.partition_point(|&i| byte_of(i) < end);
        let lo = by_byte.partition_point(|&i| byte_of(i).saturating_add(range.longest) <= start).min(hi);
        work = work.saturating_add(hi.saturating_sub(lo));
        if work > limit {
            return false;
        }
        // The later grouping uses glyph order and makes at most one piece per nonempty line.
        // Reproduce its reading split so style data is charged only for lines that receive a piece.
        let mut by_line = std::collections::BTreeMap::<usize, (usize, usize)>::new();
        for &i in by_byte.get(lo..hi).unwrap_or_default() {
            let Some((glyph_start, glyph_end, line, is_marker)) = glyph_info(i) else { continue };
            if glyph_start >= end || glyph_end <= start || is_marker {
                continue;
            }
            let entry = by_line.entry(line).or_insert((0, i));
            entry.0 += 1;
            entry.1 = entry.1.min(i);
        }
        let total: usize = by_line.values().map(|(count, _)| count).sum();
        // An annotation with no laid-out base glyph has no reading to process or style to clone.
        // In particular, an ordinary overset-only span cannot cause a misleading omission.
        if total == 0 {
            continue;
        }

        // Reading processing is linear in its input bytes. Charge it before trimming, splitting,
        // classifying, or shaping. The byte offsets let per-piece composite counting scan each
        // part once without allocating or cloning any styles.
        work = work.saturating_add(span.text.len());
        if work > limit {
            return false;
        }
        let reading = span.text.trim();
        if reading.is_empty() {
            continue;
        }
        let reading_len = reading.chars().count();
        let mut remaining = reading.chars();
        let mut taken = 0;
        let mut done = 0;
        for (_, (count, first_glyph)) in by_line {
            done += count;
            let upto = ruby_reading_split(reading_len, done, total);
            if upto > taken {
                if pieces_left == 0 {
                    return false;
                }
                pieces_left -= 1;
                let before = remaining.as_str();
                let Some(_) = remaining.nth(upto - taken - 1) else { return false };
                let consumed_bytes = before.len().saturating_sub(remaining.as_str().len());
                let Some(part) = before.get(..consumed_bytes) else { return false };
                work = work.saturating_add(style_name_bytes(first_glyph, part));
                if work > limit {
                    return false;
                }
            }
            taken = upto;
        }
    }
    true
}

fn ruby_reading_split(reading_len: usize, done: usize, total: usize) -> usize {
    if reading_len == 0 || total == 0 { 0 } else { ((reading_len as u128 * done as u128) / total as u128).min(reading_len as u128) as usize }
}

fn ruby_style_work(style_bytes: usize, composite_runs: Option<usize>) -> usize {
    // Each piece retains its base style, and composite splitting clones one style per run.
    let copies = 1usize.saturating_add(composite_runs.unwrap_or(0));
    style_bytes.saturating_mul(copies)
}

fn collect_ruby_pieces_for_span(
    cx: &Ctx<'_>,
    span: &vectorcraft_doc::text::RubySpan,
    start: usize,
    reading_text: &str,
    total: usize,
    by_line: &std::collections::BTreeMap<usize, Vec<usize>>,
    pieces: &mut Vec<RubyPiece>,
) {
    let reading: Vec<char> = reading_text.chars().collect();
    let ratio = span.safe_size_percent() / 100.0;
    // Split the reading by each line's share of the base glyphs: cumulative fractions keep
    // every character once and in order.
    let mut taken = 0;
    let mut done = 0;
    for (&line, glyph_indices) in by_line {
        done += glyph_indices.len();
        let upto = ruby_reading_split(reading.len(), done, total);
        let part: String = reading.get(taken.min(reading.len())..upto.min(reading.len())).unwrap_or_default().iter().collect();
        taken = upto;
        if part.is_empty() {
            continue;
        }
        if let Some(piece) = ruby_piece_for_line(cx, line, start, &part, ratio, glyph_indices, span) {
            pieces.push(piece);
        }
    }
}

fn ruby_piece_for_line(
    cx: &Ctx<'_>,
    line: usize,
    start: usize,
    reading: &str,
    ratio: f64,
    glyph_indices: &[usize],
    span: &vectorcraft_doc::text::RubySpan,
) -> Option<RubyPiece> {
    let mut x0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    // The size the base is drawn at (where the reading goes), and the size the text sets it in (what
    // the reading is scaled from: a composite font's part scales the reading itself).
    let mut base_size: f64 = 0.0;
    let mut set_size: f64 = 0.0;
    let mut run = 0;
    let mut byte = start;
    for (index, &glyph_index) in glyph_indices.iter().enumerate() {
        let Some(glyph) = cx.out.glyphs.get(glyph_index) else { continue };
        x0 = x0.min(glyph.origin.x);
        x1 = x1.max(glyph.origin.x + glyph.advance);
        base_size = base_size.max(cx.style_at(glyph.byte).size);
        set_size = set_size.max(cx.set_style_at(glyph.byte).size);
        if index == 0 {
            run = glyph.run;
            byte = glyph.byte;
        }
    }
    if !(x0.is_finite() && x1.is_finite()) || base_size <= 0.0 {
        return None;
    }
    // The base's style as the text sets it: a reading in a composite font is set in its parts.
    let mut style = cx.set_style_at(byte).clone();
    style.size = set_size * ratio;
    style.leading = None;
    style.baseline_shift = 0.0;
    style.tracking = 0.0;
    style.kerning = None;
    Some(RubyPiece {
        line,
        x0,
        x1,
        run,
        byte,
        base: span.start..span.end,
        reading: reading.to_string(),
        style,
        position: span.position,
        align: span.align,
        base_size,
        overhang: span.overhang,
    })
}

fn place_ruby_pieces(cx: &Ctx<'_>, pieces: &[RubyPiece], baselines: &[f64], old_descent: &[f64]) -> Vec<PlacedRuby> {
    pieces.iter().filter_map(|piece| place_ruby_piece(cx, piece, baselines, old_descent)).collect()
}

fn place_ruby_piece(cx: &Ctx<'_>, piece: &RubyPiece, baselines: &[f64], old_descent: &[f64]) -> Option<PlacedRuby> {
    let baseline = baselines.get(piece.line).copied()?;
    let mini = TextObject::point(Point::ZERO, &piece.reading, piece.style.clone());
    let options = crate::LayoutOptions { features: crate::OtFeatures { pen_rotation: true, ..Default::default() }, ..Default::default() };
    let layout = layout_with(cx.db, &mini, &options);
    let first_line = layout.lines.first()?;
    let base_width = (piece.x1 - piece.x0).max(0.0);
    let ruby_y = ruby_baseline(piece, baseline, first_line.ascent, first_line.descent, old_descent);
    let glyphs = if cx.vertical {
        place_vertical_ruby(piece, &layout.glyphs, first_line.ascent, first_line.descent, base_width, ruby_y)
    } else {
        place_horizontal_ruby(piece, &layout.glyphs, first_line, base_width, ruby_y)
    };
    let (ascent, descent) = ruby_ink_extents(&glyphs, baseline);
    (!glyphs.is_empty()).then_some(PlacedRuby { line: piece.line, glyphs, ascent, descent })
}

fn ruby_baseline(piece: &RubyPiece, baseline: f64, reading_ascent: f64, reading_descent: f64, old_descent: &[f64]) -> f64 {
    // Above: the reading's bottom sits on the base's em box top. Below: its top sits on the
    // base's em box bottom (the line's descent below the baseline).
    if piece.position == RubyPosition::Above {
        baseline - piece.base_size - reading_descent
    } else {
        baseline + old_descent.get(piece.line).copied().unwrap_or(0.0) + reading_ascent
    }
}

fn ruby_destination(piece: &RubyPiece, base_width: f64, reading_width: f64) -> f64 {
    match piece.align {
        RubyAlign::Center => piece.x0 + (base_width - reading_width) * 0.5,
        RubyAlign::Start => piece.x0,
        RubyAlign::End => piece.x1 - reading_width,
    }
}

fn place_vertical_ruby(piece: &RubyPiece, reading: &[PositionedGlyph], asc: f64, desc: f64, base_width: f64, ruby_y: f64) -> Vec<PositionedGlyph> {
    // Each reading character in its own cell along the column, upright once the lines turn.
    let cell = (asc + desc).max(piece.style.size * 0.5);
    let clusters = ruby_clusters(reading);
    let (ruby_width, squeeze) = ruby_width(clusters.len() as f64 * cell, base_width, piece.overhang);
    let x = ruby_destination(piece, base_width, ruby_width);
    let mut glyphs = Vec::new();
    for (index, cluster) in clusters.iter().enumerate() {
        let anchor = Point::new(x + (index as f64 + 0.5) * cell, ruby_y);
        let centre = ruby_cluster_center(cluster, anchor);
        let transform = squeeze_transform(
            Affine::rotate_about(-std::f64::consts::FRAC_PI_2, anchor) * Affine::translate((anchor.x - centre.x, anchor.y - centre.y)),
            x,
            squeeze,
        );
        for glyph in cluster {
            glyphs.push(ruby_glyph(glyph, transform, piece.run, piece.byte, piece.line));
        }
    }
    glyphs
}

fn ruby_clusters(glyphs: &[PositionedGlyph]) -> Vec<Vec<&PositionedGlyph>> {
    let mut clusters: Vec<Vec<&PositionedGlyph>> = Vec::new();
    for glyph in glyphs {
        match clusters.last_mut() {
            Some(cluster) if cluster.last().is_some_and(|previous| previous.byte == glyph.byte && previous.len == glyph.len) => cluster.push(glyph),
            _ => clusters.push(vec![glyph]),
        }
    }
    clusters
}

fn ruby_cluster_center(cluster: &[&PositionedGlyph], anchor: Point) -> Point {
    let bounds = cluster
        .iter()
        .filter(|glyph| !glyph.outline.elements().is_empty())
        .map(|glyph| glyph.outline.bounding_box())
        .reduce(|left, right| left.union(right));
    bounds.map_or(anchor, |bounds| Point::new((bounds.x0 + bounds.x1) * 0.5, (bounds.y0 + bounds.y1) * 0.5))
}

fn place_horizontal_ruby(
    piece: &RubyPiece,
    reading: &[PositionedGlyph],
    line: &super::LineInfo,
    base_width: f64,
    ruby_y: f64,
) -> Vec<PositionedGlyph> {
    // The reading set along the line: the line's extent, centred or aligned to the base.
    let reading_width = (line.x1 - line.x0).max(0.0);
    let (ruby_width, squeeze) = ruby_width(reading_width, base_width, piece.overhang);
    let x = ruby_destination(piece, base_width, ruby_width);
    let transform = squeeze_transform(Affine::translate((x - line.x0, ruby_y - line.baseline)), x, squeeze);
    reading.iter().map(|glyph| ruby_glyph(glyph, transform, piece.run, piece.byte, piece.line)).collect()
}

fn ruby_width(reading_width: f64, base_width: f64, overhang: bool) -> (f64, f64) {
    if !overhang && reading_width > base_width + EPS && reading_width > EPS { (base_width, base_width / reading_width) } else { (reading_width, 1.0) }
}

fn squeeze_transform(transform: Affine, x: f64, squeeze: f64) -> Affine {
    if squeeze == 1.0 {
        transform
    } else {
        Affine::translate((x, 0.0)) * Affine::scale_non_uniform(squeeze, 1.0) * Affine::translate((-x, 0.0)) * transform
    }
}

fn ruby_ink_extents(glyphs: &[PositionedGlyph], baseline: f64) -> (f64, f64) {
    // How far the reading reaches above and below the base line's baseline (its ink).
    let mut ascent: f64 = 0.0;
    let mut descent: f64 = 0.0;
    for glyph in glyphs.iter().filter(|glyph| !glyph.outline.elements().is_empty()) {
        let bounds = glyph.outline.bounding_box();
        ascent = ascent.max(baseline - bounds.y0);
        descent = descent.max(bounds.y1 - baseline);
    }
    (ascent, descent)
}

/// For each line of type whose first baseline is measured by its letters, the first line on the same
/// baseline right before it in its cell, or itself, and whether that is the cell's first baseline. Text
/// that wraps around an object has a line on each side of it, on one baseline. A negative space between
/// paragraphs can bring a later line back to the cell's first baseline.
fn baseline_rows(out: &super::TextLayout) -> Vec<(usize, bool)> {
    let mut rows: Vec<(usize, bool)> = Vec::with_capacity(out.lines.len());
    let mut top = 0.0;
    for (index, line) in out.lines.iter().enumerate() {
        let on = |baseline: f64| (baseline - line.baseline).abs() < 1e-6;
        let before = index.checked_sub(1).and_then(|at| out.lines.get(at)).filter(|before| before.region == line.region);
        if before.is_none() {
            top = line.baseline;
        }
        let row = rows.last().copied().filter(|_| before.is_some_and(|before| on(before.baseline)));
        rows.push(row.unwrap_or((index, on(top))));
    }
    rows
}

/// The room that a line of ascent `asc` has above its baseline for ruby, with its entry `row` of
/// [`baseline_rows`]. A line on the first baseline of a cell has the room from the cell's top, inside
/// the inset, down, which can be less than its ascent.
fn room_above(cx: &Ctx<'_>, row: Option<&(usize, bool)>, asc: f64) -> f64 {
    let first = row.filter(|row| row.1).and_then(|row| cx.out.lines.get(row.0));
    let room = first.and_then(|line| Some(line.baseline - cx.out.frames.get(line.region)?.y0 - cx.opts.inset.max(0.0)));
    room.map_or(asc, |room| room.min(asc))
}

fn grow_ruby_lines(cx: &mut Ctx<'_>, t: &TextObject, placed: Vec<PlacedRuby>, old_ascent: &[f64], old_descent: &[f64]) {
    let line_count = cx.out.lines.len();
    // Phase B: grow each line's box to fit its ruby, then move the lines on after it by what they
    // need in the block direction (the first line too for area type, so the ruby stays inside the
    // frame; point type's first baseline is its anchor and stays).
    let by_letters = cx.opts.first_baseline_measure == FirstBaselineMeasure::Letters;
    let rows = if by_letters { baseline_rows(&cx.out) } else { vec![] };
    let mut growth = vec![0.0_f64; line_count];
    for ruby in &placed {
        // Lines on one baseline grow together, by what the one with the highest ruby needs.
        let row = rows.get(ruby.line);
        let slot = growth.get_mut(row.map_or(ruby.line, |row| row.0));
        if let (Some(asc), Some(desc), Some(slot)) = (old_ascent.get(ruby.line), old_descent.get(ruby.line), slot) {
            let asc = room_above(cx, row, *asc);
            let grown = (asc.max(ruby.ascent) + desc.max(ruby.descent)) - (asc + desc);
            *slot = slot.max(grown.max(0.0));
        }
    }
    // A line's ruby grows above it: the line moves on in the block direction by its own growth,
    // so the line before it keeps its room (for area type the first line moves too, keeping the
    // ruby inside the frame; point type's first baseline is its anchor and stays).
    // Each cell of type whose first baseline is measured by its letters starts at its own top, so
    // only the lines of the same cell move on.
    let area = matches!(t.kind, TextKind::Area { .. });
    let mut shift = vec![0.0_f64; line_count];
    let mut cumulative = 0.0;
    let mut cell = None;
    for (index, amount) in growth.iter().copied().enumerate() {
        let region = cx.out.lines.get(index).map(|line| line.region);
        if by_letters && region != cell {
            cumulative = 0.0;
        }
        cell = region;
        if area || index > 0 {
            cumulative += amount;
            shift[index] = cumulative;
        }
    }
    // Grow the lines' boxes to fit their ruby, then move them on in the block direction.
    for ruby in &placed {
        if let Some(line) = cx.out.lines.get_mut(ruby.line) {
            line.ascent = line.ascent.max(ruby.ascent);
            line.descent = line.descent.max(ruby.descent);
        }
    }
    for (index, line) in cx.out.lines.iter_mut().enumerate() {
        line.baseline += shift.get(index).copied().unwrap_or(0.0);
        line.first_baseline += growth.get(rows.get(index).map_or(index, |row| row.0)).copied().unwrap_or(0.0);
    }
    shift_base_glyphs(cx, &shift);
    append_ruby_glyphs(cx, placed, &shift);
}

fn shift_base_glyphs(cx: &mut Ctx<'_>, shift: &[f64]) {
    for glyph in &mut cx.out.glyphs {
        let amount = shift.get(glyph.line).copied().unwrap_or(0.0);
        if amount != 0.0 {
            glyph.origin.y += amount;
            glyph.outline.apply_affine(Affine::translate((0.0, amount)));
            glyph.xf = Affine::translate((0.0, amount)) * glyph.xf;
        }
    }
}

fn append_ruby_glyphs(cx: &mut Ctx<'_>, placed: Vec<PlacedRuby>, shift: &[f64]) {
    for ruby in placed {
        let amount = shift.get(ruby.line).copied().unwrap_or(0.0);
        for mut glyph in ruby.glyphs {
            if amount != 0.0 {
                glyph.origin.y += amount;
                glyph.outline.apply_affine(Affine::translate((0.0, amount)));
            }
            glyph.line = ruby.line;
            cx.out.ruby.push(glyph);
        }
    }
}

/// A ruby glyph from one of a reading's laid-out glyphs, moved by `m` into the base text's line
/// space. It is not a character of the text: `len` 0, the base text's `run` for fill and stroke.
fn ruby_glyph(g: &PositionedGlyph, m: Affine, run: usize, byte: usize, line: usize) -> PositionedGlyph {
    PositionedGlyph {
        outline: m * g.outline.clone(),
        run,
        byte,
        origin: m * g.origin,
        advance: 0.0,
        len: 0,
        angle: 0.0,
        line,
        font_id: g.font_id,
        gid: g.gid,
        xf: Affine::IDENTITY,
        rtl: false,
        upright: false,
        scale: 1.0,
        // Ruby draws outlines only.
        image: None,
        colour: None,
        bend: None,
        unturned: Affine::IDENTITY,
        pivot: m * g.origin,
        pair_rise: 0.0,
        turn_center: m * g.origin,
        carets: Vec::new(),
        width: 0.0,
        width_start: 0.0,
        warichu: None,
        warichu_line: 0.0,
        off_path: false,
    }
}

#[cfg(test)]
mod resource_budget_tests {
    use super::{RubyLayoutRange, ruby_layout_within_budget, ruby_style_work};
    use vectorcraft_doc::text::RubySpan;

    fn no_style_name(_: usize, _: &str) -> usize {
        0
    }

    #[test]
    fn ruby_work_budget_bounds_repeated_glyph_candidates_without_rejecting_disjoint_spans() {
        let glyph_bytes = [0, 1, 2, 3, 4, 5];
        let by_byte = [0, 1, 2, 3, 4, 5];
        let byte_of = |i: usize| glyph_bytes.get(i).copied().unwrap_or(0);

        let disjoint = [RubySpan::new(0, 1, "a"), RubySpan::new(2, 3, "b"), RubySpan::new(4, 5, "c")];
        assert!(ruby_layout_within_budget(
            &disjoint,
            &by_byte,
            byte_of,
            |i| Some((i, i + 1, 0, false)),
            no_style_name,
            RubyLayoutRange { text_len: 6, longest: 1 },
            9,
        ));

        let overlapping = [RubySpan::new(0, 3, "a"), RubySpan::new(0, 3, "b")];
        let byte_of = |i: usize| glyph_bytes.get(i).copied().unwrap_or(0);
        assert!(!ruby_layout_within_budget(
            &overlapping,
            &by_byte,
            byte_of,
            |i| Some((i, i + 1, 0, false)),
            no_style_name,
            RubyLayoutRange { text_len: 6, longest: 1 },
            9,
        ));
    }

    #[test]
    fn ruby_work_budget_charges_owned_style_data_before_piece_cloning() {
        let glyph_bytes = [0, 1, 2];
        let by_byte = [0, 1, 2];
        let byte_of = |i: usize| glyph_bytes.get(i).copied().unwrap_or(0);
        let span = [RubySpan::new(0, 3, "r")];

        assert!(ruby_layout_within_budget(
            &span,
            &by_byte,
            byte_of,
            |i| Some((i, i + 1, 0, false)),
            |_, _| 2,
            RubyLayoutRange { text_len: 3, longest: 1 },
            7,
        ));
        let byte_of = |i: usize| glyph_bytes.get(i).copied().unwrap_or(0);
        assert!(!ruby_layout_within_budget(
            &span,
            &by_byte,
            byte_of,
            |i| Some((i, i + 1, 0, false)),
            |_, _| 3,
            RubyLayoutRange { text_len: 3, longest: 1 },
            7,
        ));
    }

    #[test]
    fn ruby_work_budget_charges_one_owned_style_copy_per_line_piece() {
        let glyph_bytes = [0, 1];
        let by_byte = [0, 1];
        let byte_of = |i: usize| glyph_bytes.get(i).copied().unwrap_or(0);
        let span = [RubySpan::new(0, 2, "rr")];
        assert!(ruby_layout_within_budget(
            &span,
            &by_byte,
            byte_of,
            |i| Some((i, i + 1, 0, false)),
            |_, _| 4,
            RubyLayoutRange { text_len: 2, longest: 1 },
            9,
        ));
        let byte_of = |i: usize| glyph_bytes.get(i).copied().unwrap_or(0);
        assert!(!ruby_layout_within_budget(
            &span,
            &by_byte,
            byte_of,
            |i| Some((i, i + 1, i, false)),
            |_, _| 4,
            RubyLayoutRange { text_len: 2, longest: 1 },
            12,
        ));
    }

    #[test]
    fn ruby_style_budget_allows_for_bounded_composite_run_copies() {
        assert_eq!(ruby_style_work(5, None), 5, "ordinary style is one owned copy per piece");
        assert_eq!(ruby_style_work(5, Some(2)), 15, "the piece retains its base style plus two composite run styles");
        assert_eq!(ruby_style_work(usize::MAX, Some(2)), usize::MAX, "style accounting saturates");
    }

    #[test]
    fn overset_only_ruby_does_not_charge_or_omit_its_reading() {
        let glyph_bytes = [0, 1];
        let by_byte = [0, 1];
        let byte_of = |i: usize| glyph_bytes.get(i).copied().unwrap_or(0);
        let span = [RubySpan::new(8, 10, "ordinary overset reading")];
        let mut style_called = false;
        let allowed = ruby_layout_within_budget(
            &span,
            &by_byte,
            byte_of,
            |i| Some((i, i + 1, 0, false)),
            |_, _| {
                style_called = true;
                usize::MAX
            },
            RubyLayoutRange { text_len: 10, longest: 1 },
            3,
        );
        assert!(allowed, "no laid-out base glyph means there is no Ruby layout work");
        assert!(!style_called);
        assert_eq!(span[0].text, "ordinary overset reading", "the stored annotation remains unchanged");
    }
}
