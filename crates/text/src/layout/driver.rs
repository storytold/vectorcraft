use super::flow::flow;
use super::on_path::on_path;
use super::region::Region;
use super::ruby::{ruby_layout, work_limit_for_base_glyphs};
use super::vertical::{EM_CENTER, QUARTER_TURN, align_vertically, finish_bounds, lower_lines};
use super::{
    Affine, BezPath, CharStyle, Ctx, FirstBaselineMeasure, FontDb, HashMap, LayoutOptions, OtFeatures, PathData, Point, Rect, Shape, TextKind,
    TextLayout, TextObject, Vec2, VerticalAlign, keep_lone_ligature_carets,
};

/// Lay out a text object into text-space glyph outlines (default [`LayoutOptions`]).
pub fn layout(db: &FontDb, t: &TextObject) -> TextLayout {
    layout_with(db, t, &object_options(t, false))
}

/// Lay out preview glyphs with their foreground ink identity. Ordinary output uses [`layout`].
pub fn layout_for_proof(db: &FontDb, t: &TextObject) -> TextLayout {
    layout_with(db, t, &object_options(t, true))
}

/// Lay out a text object and return its ink bounds, including underline and strikethrough bars,
/// in text space. Returns no ink bounds if nothing draws.
pub fn layout_and_ink(db: &FontDb, t: &TextObject) -> (TextLayout, Option<Rect>) {
    let MeasuredLayout { layout, ink } = layout_with_measurement(db, t, &object_options(t, false));
    let ink = decorations(&layout, db, t).into_iter().fold(ink, |ink, (_, bar)| craft_geom::union_opt(ink, Some(bar.bounding_box())));
    (layout, ink)
}

fn object_options(t: &TextObject, color_glyph_ink_links: bool) -> LayoutOptions {
    let a = &t.area;
    LayoutOptions {
        rows: a.rows,
        columns: a.columns,
        gutter: a.gutter,
        row_gutter: a.row_gutter,
        inset: a.inset,
        first_baseline: a.first_baseline,
        // Vertical type always has the font's measure.
        first_baseline_measure: if t.vertical { FirstBaselineMeasure::Font } else { a.measure() },
        first_baseline_min: a.first_baseline_min,
        vertical_align: a.vertical_align,
        lines_lower: t.lines_lower(),
        flow: a.flow,
        fit: a.fit,
        color_glyph_ink_links,
        ..LayoutOptions::default()
    }
}

/// Where a frame that runs from `top` to `bottom` down its lines keeps its place when it is made taller
/// for lines aligned by `align`, so that the lines it holds keep theirs: at its bottom with Bottom,
/// halfway with Center, and at its top with the others.
fn kept_edge(align: VerticalAlign, top: f64, bottom: f64) -> f64 {
    match align {
        VerticalAlign::Top | VerticalAlign::Justify => top,
        VerticalAlign::Center => (top + bottom) / 2.0,
        VerticalAlign::Bottom => bottom,
    }
}

/// `frame`, whose bounds are `b`, made `by` times as tall from the edge its type `t` keeps
/// ([`kept_edge`]), or, for vertical type, whose top is its right edge, as wide.
fn frame_across(frame: &PathData, b: Rect, t: &TextObject, by: f64) -> PathData {
    let align = t.area.vertical_align;
    let (edge, scale) = if t.vertical {
        (Affine::translate((kept_edge(align, b.x1, b.x0), 0.0)), Affine::scale_non_uniform(by, 1.0))
    } else {
        (Affine::translate((0.0, kept_edge(align, b.y0, b.y1))), Affine::scale_non_uniform(1.0, by))
    };
    frame.transformed(edge * scale * edge.inverse())
}

/// The first line's distance from the top of its frame to its baseline, inside the inset, that Area
/// Type Options › First Baseline gives area type `t` ([`LineInfo::first_baseline`](crate::LineInfo),
/// without what a shaped frame or a wrap object moves the line down by), laid out in `roomy`, its
/// frame with room for any of its lines. The type keeps the lines its file laid it out in. 0 when
/// no line fits in that frame.
fn roomy_first_baseline(db: &FontDb, t: &TextObject, roomy: PathData) -> f64 {
    let mut t = t.clone();
    t.reframe(roomy);
    layout(db, &t).lines.first().map_or(0.0, |l| l.first_baseline)
}

/// Area type in a frame too short for its first line draws nothing (type that doesn't fit its frame
/// isn't drawn). For importers whose source shows that line: the frame is made taller by what the
/// first line needs (vertical type's frame wider). Its top stays in place (vertical type's right edge,
/// where its first column is), or its bottom with type aligned to the bottom, or its middle with
/// centered type. Whether it was.
pub fn fit_first_line(db: &FontDb, t: &mut TextObject) -> bool {
    let TextKind::Area { frame } = &t.kind else { return false };
    let Some(b) = frame.bounds() else { return false };
    let (across, along) = if t.vertical { (b.width(), b.height()) } else { (b.height(), b.width()) };
    let length = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
    let insets = 2.0 * length(t.area.inset);
    // A frame whose columns the inset leaves no room in along their lines holds none, however tall.
    let max = vectorcraft_doc::AreaOptions::MAX_ROWS_COLUMNS;
    let columns = t.area.columns.clamp(1, max) as f64;
    let room = (along - (columns - 1.0) * length(t.area.gutter)) / columns - insets;
    if !(across > 1e-6 && across.is_finite() && room > 0.0) || !layout(db, t).lines.is_empty() {
        return false;
    }
    // The height of its first line (a column's width): the line's as point type, its baseline at
    // least as far from the frame's top as Area Type Options › First Baseline puts it, with the
    // inset on both sides of it.
    let point = layout(db, &TextObject { kind: TextKind::Point, ..t.clone() });
    let Some(line) = point.lines.first() else { return false };
    // Vertical type's rows are side by side, each as wide as that. Horizontal type's rows are left
    // to `fit_lines`, which counts the source's lines.
    let rows = if t.vertical { t.area.rows.clamp(1, max) as f64 } else { 1.0 };
    let gutters = (rows - 1.0) * length(t.area.row_gutter.unwrap_or(t.area.gutter));
    let share = |cell: f64| (cell * rows + gutters) / across;
    let min = length(t.area.first_baseline_min);
    // Twice its tallest line or largest leading: room for a line and what is above it.
    let roomy = share(2.0 * line_pitch(t, &point) + min + insets).max(1.0);
    if !roomy.is_finite() {
        return false;
    }
    let first = min.max(roomy_first_baseline(db, t, frame_across(frame, b, t, roomy)));
    // (A little more than it, for the rounding of the layout.)
    let by = share(line.ascent.max(first) + line.descent + insets + 0.05);
    if !(by.is_finite() && by > 1.0) {
        return false;
    }
    let taller = frame_across(frame, b, t, by);
    let Some(short) = t.reframe(taller) else { return false };
    // Something else keeps the line out (a frame narrower than a letter): as the source has it.
    if layout(db, t).lines.is_empty() {
        t.reframe(short);
        return false;
    }
    true
}

/// Area type whose source lays out `lines` lines in its frame, more than fit here: a font that isn't
/// available shows in the fallback font, whose lines may reach lower, and the source may set a last
/// line whose descent passes the frame's bottom, which isn't drawn here. For importers: the frame is
/// made taller by its lines' deepest descent plus 0.05 pt, when that lays out more of the source's
/// lines and no more than it has. It grows at its bottom, at its top with type aligned to the
/// bottom, or at both with centered type. Horizontal type only. Whether it was.
pub fn fit_source_lines(db: &FontDb, t: &mut TextObject, lines: usize) -> bool {
    lines_missing(db, t, lines).is_some_and(|laid| grow_by_descent(db, t, lines, &laid).is_some())
}

/// Is `laid` without lines its source sets: fewer than `lines`, with text left over for them?
fn misses_lines(laid: &TextLayout, lines: usize) -> bool {
    laid.overflow && laid.lines.len() < lines
}

/// The layout of horizontal area type that shows fewer than its source's `lines` lines while text is
/// left over. `None` for any other type.
fn lines_missing(db: &FontDb, t: &TextObject, lines: usize) -> Option<TextLayout> {
    let TextKind::Area { frame } = &t.kind else { return None };
    if t.vertical {
        return None;
    }
    frame.bounds().filter(|b| b.height() > 1e-6 && b.height().is_finite())?;
    let laid = layout(db, t);
    misses_lines(&laid, lines).then_some(laid)
}

/// `frame`, whose bounds are `b`, made `height` tall from the edge it keeps for lines aligned by
/// `align` ([`kept_edge`]).
fn frame_of_height(frame: &PathData, b: Rect, align: VerticalAlign, height: f64) -> PathData {
    let by = height / b.height();
    let edge = kept_edge(align, b.y0, b.y1);
    frame.transformed(Affine::translate((0.0, edge)) * Affine::scale_non_uniform(1.0, by) * Affine::translate((0.0, -edge)))
}

/// [`fit_source_lines`] for type laid out as `laid`: its layout in the taller frame, when it got one.
/// Type that shows no line has no descent to grow by.
fn grow_by_descent(db: &FontDb, t: &mut TextObject, lines: usize, laid: &TextLayout) -> Option<TextLayout> {
    let TextKind::Area { frame } = &t.kind else { return None };
    let b = frame.bounds()?;
    // The deepest descent of its lines (a little more, for the rounding of the layout).
    let descent = laid.lines.iter().map(|l| l.descent).reduce(f64::max).filter(|d| d.is_finite() && *d > 0.0)?;
    let taller = frame_of_height(frame, b, t.area.vertical_align, b.height() + descent + 0.05);
    let short = t.reframe(taller)?;
    let now = layout(db, t);
    if now.lines.len() > laid.lines.len() && now.lines.len() <= lines {
        return Some(now);
    }
    t.reframe(short);
    None
}

/// Area type whose source lays out `lines` lines in its frame, more than fit here. For importers:
/// the frame is made taller as [`fit_source_lines`] makes it, and when lines are still missing, by
/// the least that lays the source's lines out (or all of the text, when it has fewer). Each line
/// here can be a little taller than the source's (a font shown in a fallback, CJK line heights), so
/// the last line of a paragraph can end more than a descent past the frame's bottom (#2769). The
/// least height gets 0.05 pt more, for the rounding of the layout, unless that shows more lines than
/// the source; when even the least height does, only the growth by the descent stays. Type that shows
/// no line, which [`fit_first_line`] can leave so in a frame of rows, is fitted too. The search adds
/// at most twice the room for the missing lines and one more, in each row. Horizontal type only.
/// Whether the frame was made taller.
pub fn fit_lines(db: &FontDb, t: &mut TextObject, lines: usize) -> bool {
    let Some(mut laid) = lines_missing(db, t, lines) else { return false };
    let mut deeper = false;
    if let Some(now) = grow_by_descent(db, t, lines, &laid) {
        deeper = true;
        if !misses_lines(&now, lines) {
            return true;
        }
        laid = now;
    }
    grow_to_lines(db, t, lines, &laid) || deeper
}

/// The most that one line of `t`, laid out as `laid`, takes down its frame: the tallest line or the
/// largest leading of its characters (Auto is their own paragraph's Auto Leading share), with the
/// largest space around a paragraph. Leading under 120% of a character's size, or of its height at a
/// larger Vertical Scale, counts as that much: the first line of a frame or row takes its height
/// whatever its leading. At least 1 pt. The distance between two lines doesn't count: it can hold the
/// gap between rows, or a part of a shaped frame too narrow for a line.
pub(crate) fn line_pitch(t: &TextObject, laid: &TextLayout) -> f64 {
    let height = |style: &CharStyle| style.size * 1.2 * (style.v_scale / 100.0).max(1.0);
    let room = |para: usize, style: &CharStyle| t.para_at(para).effective_leading(style).max(height(style));
    let mut tallest = laid.lines.iter().map(|l| l.ascent + l.descent).fold(0.0, f64::max);
    let mut para = 0;
    for run in &t.runs {
        for part in run.text.split_inclusive('\n') {
            tallest = tallest.max(room(para, &run.style));
            para += usize::from(part.ends_with('\n'));
        }
    }
    // An empty last paragraph has a line of the last run's style.
    if let Some(run) = t.runs.last() {
        tallest = tallest.max(room(para, &run.style));
    }
    let space = t.paras.iter().chain([&t.para]).map(|p| p.space_before + p.space_after).fold(0.0, f64::max);
    (tallest + space).max(1.0)
}

/// The search of [`fit_lines`]: the least height that lays out `lines` lines of type laid out as
/// `laid`, which shows fewer with text left over.
fn grow_to_lines(db: &FontDb, t: &mut TextObject, lines: usize, laid: &TextLayout) -> bool {
    let TextKind::Area { frame } = &t.kind else { return false };
    let frame = frame.clone();
    let Some(b) = frame.bounds() else { return false };
    let align = t.area.vertical_align;
    let at = |height: f64| frame_of_height(&frame, b, align, height);
    let mut probe = t.clone();
    let mut fits_at = |height: f64| {
        probe.reframe(at(height));
        !misses_lines(&layout(db, &probe), lines)
    };
    // Room for the missing lines and one more, in each row, then twice that. No further: a frame that
    // isn't a rectangle can go on stretching until its sides are steep enough for a line, many times
    // as tall as the file has it.
    let rows = t.area.rows.clamp(1, vectorcraft_doc::AreaOptions::MAX_ROWS_COLUMNS);
    let room = line_pitch(t, laid) * (lines.saturating_sub(laid.lines.len()) + 1) as f64 * rows as f64;
    let (mut lo, mut hi) = (b.height(), b.height() + room);
    if !(b.height() + 2.0 * room).is_finite() {
        return false;
    }
    if !fits_at(hi) {
        (lo, hi) = (hi, b.height() + 2.0 * room);
        if !fits_at(hi) {
            return false;
        }
    }
    // The least height that fits, to a hundredth of a point.
    for _ in 0..32 {
        if hi - lo < 0.01 {
            break;
        }
        let mid = (lo + hi) / 2.0;
        if fits_at(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    // A frame of columns can gain a line in each at one height, so the least height that shows the
    // source's lines can show more of them: lines the file keeps overset. Such a height isn't kept
    // (with the rounding margin or without), and the frame stays as it was.
    for height in [hi + 0.05, hi] {
        t.reframe(at(height));
        let laid = layout(db, t);
        if !misses_lines(&laid, lines) && laid.lines.len() <= lines {
            return true;
        }
    }
    t.reframe(frame);
    false
}

/// Makes the outlines of `out` run one way, when `t` laid out as `out` has bars ([`decorations`])
/// and the outlines run both ways (`glyf` and `CFF` fonts together): the fewer glyphs, or those
/// that run against a [`Rect`]'s path when there are as many of each, are turned round, strokes
/// too. The canvas and the exporters fill outlines and bars as one nonzero path, where contours
/// that run opposite ways cancel, and the type object's own fills paint every run in one such path.
/// Type whose outlines run one way keeps them: its bars run the way they do. So does type whose
/// underlined and struck runs draw no bar, such as one that holds only a line break.
fn align_outline_directions(out: &mut TextLayout, db: &FontDb, t: &TextObject) {
    if !t.runs.iter().any(|r| r.style.underline || r.style.strikethrough) {
        return;
    }
    let (mut forward, mut backward) = (0_usize, 0_usize);
    for area in out.glyphs.iter().chain(&out.ruby).map(|g| g.outline.area()) {
        forward += usize::from(area > 0.0);
        backward += usize::from(area < 0.0);
    }
    if forward == 0 || backward == 0 || bar_rects(out, db, t).is_empty() {
        return;
    }
    let turned = if backward > forward { 1.0 } else { -1.0 };
    for g in out.glyphs.iter_mut().chain(&mut out.ruby).filter(|g| g.outline.area() * turned > 0.0) {
        g.outline = g.outline.reverse_subpaths();
    }
}

/// Do the outlines of `layout` run against a [`Rect`]'s path, as those of `CFF` fonts do? The first
/// glyph with an outline tells: type with bars has them all run one way
/// ([`align_outline_directions`]).
fn outlines_run_backward(layout: &TextLayout) -> bool {
    layout.glyphs.iter().chain(&layout.ruby).map(|g| g.outline.area()).find(|a| *a != 0.0).is_some_and(|a| a < 0.0)
}

/// Where the lines of `text` that end before the bytes `ends` end without the spaces they wrap at,
/// read in one pass over the text. None when the ends are out of order or not in the text.
fn ink_ends(text: &str, ends: impl Iterator<Item = usize>) -> Option<Vec<usize>> {
    let (mut from, mut ink) = (0, 0);
    ends.map(|end| {
        let line = text.get(from..end)?.trim_end();
        if !line.is_empty() {
            ink = from + line.len();
        }
        from = end;
        Some(ink)
    })
    .collect()
}

/// Area type that keeps the lines its file laid it out in ([`vectorcraft_doc::SourceLines`]), whose
/// file gives it no composer, so that it is set in the Every-line one: takes the Single-line
/// Composer when that finds more of those breaks, at least half of them, so that the lines an edit
/// doesn't reach stay where they are. Whether it did. Its wrap objects and fonts must be settled.
/// Type with right-to-left text or a Mojikumi set of its own is left as it is, as vertical type is:
/// it doesn't keep its file's lines.
pub fn take_source_composer(db: &FontDb, t: &mut TextObject) -> bool {
    use vectorcraft_doc::{Composer, ParaDirection::RightToLeft};
    let Some(lines) = t.source_lines_in_use().filter(|lines| lines.composer_unset) else { return false };
    if t.para_styles().any(|p| p.composer != Composer::EveryLine || p.direction == Some(RightToLeft) || p.mojikumi_set.is_some())
        || t.runs.iter().any(|r| r.style.char_direction == Some(RightToLeft) || r.text.contains(super::starts_bidi))
    {
        return false;
    }
    let text = t.plain_text();
    // The lines that wrap: not those that end at a forced break or with the text, seen before their
    // spaces are left out.
    let is_break = |c: char| matches!(c, '\n' | '\u{2028}');
    let forced = |end: usize| {
        let Some((line, rest)) = text.split_at_checked(end) else { return true };
        line.ends_with(is_break) || rest.is_empty() || rest.starts_with(is_break)
    };
    let wraps_of = |ends: &[usize]| {
        let ink = ink_ends(&text, ends.iter().copied())?;
        let mut wraps: Vec<usize> = ends.iter().zip(ink).filter(|(end, _)| !forced(**end)).map(|(_, ink)| ink).collect();
        wraps.dedup();
        Some(wraps)
    };
    let Some(wraps) = wraps_of(&lines.ends) else { return false };
    if wraps.is_empty() {
        return false;
    }
    // The room a kept line may run past, since the fonts are as much wider here ([`super::flow`]).
    let mut probe = t.clone();
    let TextKind::Area { frame } = &probe.kind else { return false };
    let slack = frame.bounds().map_or(0.0, |b| b.width()) / probe.area.columns.max(1) as f64 * super::flow::SOURCE_LINE_OVERRUN / 2.0;
    probe.edit_paras(None, |p| p.right_indent -= slack);
    let found = |composer| {
        let laid = layout_with(db, &probe, &LayoutOptions { composer: Some(composer), ..object_options(&probe, false) });
        let ends: Vec<usize> = laid.lines.iter().map(|l| l.end).collect();
        wraps_of(&ends).unwrap_or_default().iter().filter(|end| wraps.binary_search(end).is_ok()).count()
    };
    let single = found(Composer::SingleLine);
    if single * 2 < wraps.len() || single <= found(Composer::EveryLine) {
        return false;
    }
    let (ends, hyphens) = (lines.ends.clone(), lines.hyphens.clone());
    t.edit_paras(None, |p| p.composer = Composer::SingleLine);
    t.keep_source_lines(ends, hyphens);
    true
}

/// The underline and strikethrough bars of `t` laid out as `layout` (#847): per run and line, a
/// bar from the stretch's first glyph to its last one's advance, placed and sized by the font's
/// own underline and strikeout metrics through the glyph's transform (so the size, baseline shift
/// and scaling follow), from the glyph's pen: where the font moves a mark does not count
/// → (run, bar in text space). The bars run the way the glyph outlines do, so
/// that a nonzero fill of both as one path has no hole where they cross. Type on a path and
/// vertical type have none yet.
pub fn decorations(layout: &TextLayout, db: &FontDb, t: &TextObject) -> Vec<(usize, BezPath)> {
    #[cfg(any(test, feature = "test-fonts"))]
    crate::test_fonts::count_decorations();
    let bars = bar_rects(layout, db, t);
    let backward = !bars.is_empty() && outlines_run_backward(layout);
    let path = |bar: Rect| if backward { bar.to_path(0.1).reverse_subpaths() } else { bar.to_path(0.1) };
    bars.into_iter().map(|(run, bar)| (run, path(bar))).collect()
}

/// The boxes of the bars [`decorations`] gives, with their runs.
fn bar_rects(layout: &TextLayout, db: &FontDb, t: &TextObject) -> Vec<(usize, Rect)> {
    let mut out = vec![];
    if layout.on_path || layout.vertical {
        return out;
    }
    let glyphs = &layout.glyphs;
    let mut i = 0;
    while let Some(g) = glyphs.get(i) {
        // The stretch: the glyphs of this run on this line, in a row. A list marker has no
        // underline or strikethrough.
        let marker = layout.marker_of(i).is_some();
        let end = glyphs
            .iter()
            .enumerate()
            .skip(i)
            .position(|(k, h)| h.run != g.run || h.line != g.line || layout.marker_of(k).is_some() != marker)
            .map_or(glyphs.len(), |n| i + n);
        let stretch = glyphs.get(i..end).unwrap_or_default();
        i = end.max(i + 1);
        if marker {
            continue;
        }
        let Some(run) = t.runs.get(g.run) else { continue };
        let style = &run.style;
        if !(style.underline || style.strikethrough) {
            continue;
        }
        // An inline graphic's transform places its art, not font units: its bar takes the size the run is
        // set at.
        let graphic = run.inline.is_some() && crate::edit::is_inline_text(&run.text);
        let size = super::warichu::set_size(style, layout.vertical);
        let inline_em = graphic.then_some(size * layout.fit_scale * style.v_scale / 100.0);
        let Some(face) = db.face_by_id(g.font_id) else { continue };
        let (x0, x1) = stretch.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), h| {
            let (s, e) = (h.origin.x, h.origin.x + h.advance);
            (a.min(s).min(e), b.max(s).max(e))
        });
        for (on, (offset, thickness)) in [(style.underline, face.underline), (style.strikethrough, face.strikeout)] {
            if !on {
                continue;
            }
            // Font units run y down in the glyph's transform: the bar's top is `offset` above the pen.
            // The pen stands where the glyph does without the font's own offsets, so a bar that a
            // raised mark starts stays with the letters. A turned glyph's bar stays along the line,
            // and its pen without the lift of the font's pair.
            let xf = g.xf * g.unturned;
            let pen = g.pivot + Vec2::new(0.0, g.pair_rise);
            let at = |units: f64| match inline_em {
                Some(em) => (xf * pen).y + units * em / face.units_per_em(),
                None => (xf * (pen + Vec2::new(0.0, units))).y,
            };
            let (top, bottom) = (at(-offset), at(-offset + thickness));
            let bar = Rect::new(x0, top.min(bottom), x1, top.max(bottom));
            if bar.width() > 0.0 && bar.height() > 0.0 && bar.width().is_finite() && bar.height().is_finite() {
                out.push((g.run, bar));
            }
        }
    }
    out
}

/// The box of what `t` draws with text space mapped by `m`: its glyph outlines
/// ([`TextLayout::ink_bounds_in`]) and its underline and strikethrough bars ([`decorations`]). With
/// `projection` `(h, after)`, each point `m` maps is then drawn through `h` (a point `h` can't map
/// stays where it is, as the renderer draws it) and mapped by `after`; the outlines and bars are
/// flattened to within 1/1000 of their size, and images, color glyphs and inline graphics count by
/// their boxes' corners. What an envelope maps type from ([`register_envelope_ink`]). `None` when
/// nothing draws.
pub fn envelope_ink(t: &TextObject, m: Affine, projection: Option<(craft_geom::Homography, Affine)>) -> Option<Rect> {
    let db = FontDb::global();
    let laid = layout(db, t);
    let bars = decorations(&laid, db, t).into_iter().map(|(_, bar)| bar);
    let union = |acc: Option<Rect>, b: Rect| Some(acc.map_or(b, |a| a.union(b)));
    let Some((h, after)) = projection else {
        return bars.map(|bar| (m * bar).bounding_box()).fold(laid.ink_bounds_in(m), union);
    };
    let draw = |p: Point| {
        let q = m * p;
        after * h.apply(q).unwrap_or(q)
    };
    let add = |acc: Option<Rect>, p: Point| union(acc, Rect::from_points(p, p));
    let projected = |path: &BezPath| {
        let size = path.bounding_box();
        let tolerance = (size.width().max(size.height()) / 1000.0).max(1e-6);
        let mut points = vec![];
        kurbo::flatten(path, tolerance, |el| {
            if let kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) = el {
                points.push(draw(p));
            }
        });
        points.into_iter().fold(None, add)
    };
    let corners = |r: Rect| {
        [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)].map(draw).into_iter().fold(None, add)
    };
    let glyphs = laid.glyphs.iter().chain(&laid.ruby).filter_map(|g| projected(&g.outline));
    let boxes = laid.glyphs.iter().flat_map(|g| {
        let image = g.placed_image().map(|(image, xf)| xf.transform_rect_bbox(image.rect()));
        let colour = g.colour.as_ref().and_then(|c| c.geometric_bounds()).map(|b| g.xf.transform_rect_bbox(b));
        [image, colour]
    });
    let boxes = boxes.chain(laid.inlines.iter().map(|i| Some(i.bounds))).flatten().filter_map(corners);
    glyphs.chain(bars.filter_map(|bar| projected(&bar))).chain(boxes).fold(None, union)
}

/// Make envelopes map type from [`envelope_ink`], measured again when the [`layout_inputs`] change
/// (the first registration stays, see `vectorcraft_doc::live::set_type_ink`).
pub fn register_envelope_ink() {
    vectorcraft_doc::live::set_type_ink(envelope_ink, layout_inputs);
}

/// A number that changes when the fonts ([`FontDb::generation`]), the hyphenation exceptions
/// (Preferences › Hyphenation › Exceptions) or the Language packs
/// ([`crate::hyphen::change_language_packs`]) change. Caches of layouts made with the global font
/// database, and of art made from them, key on it.
pub fn layout_inputs() -> u64 {
    FontDb::global().generation().rotate_left(32) ^ crate::hyphen::generation()
}

/// [`layout_inputs`] without the composite fonts that guards on this thread lend
/// ([`FontDb::lend_composite_fonts`]): the same on every thread. Caches shared between threads
/// whose entries are drawn with their own documents' composite fonts key on it.
pub fn shared_layout_inputs() -> u64 {
    FontDb::global().own_generation().rotate_left(32) ^ crate::hyphen::generation()
}

/// Most layout passes Shrink Text to Fit runs past the first (bisection plus the final pass).
const SHRINK_PASSES: usize = 11;

/// Lay out a text object with explicit options (area type rows/columns, inset, first baseline,
/// fit, composer, OpenType features). Each run is set at the em size its font height reference
/// gives it ([`FontDb::font_heights_resolved`]).
pub fn layout_with(db: &FontDb, t: &TextObject, opts: &LayoutOptions) -> TextLayout {
    layout_with_measurement(db, t, opts).layout
}

struct MeasuredLayout {
    layout: TextLayout,
    ink: Option<Rect>,
}

fn layout_with_measurement(db: &FontDb, t: &TextObject, opts: &LayoutOptions) -> MeasuredLayout {
    let _fonts = t.placed_composite_fonts.as_deref().map(|fonts| db.lend_document_composite_fonts(fonts));
    #[cfg(any(test, feature = "test-fonts"))]
    crate::test_fonts::count_layout();
    // The sizes the fits step and limit are the ones the Character panel shows (`shown`), whatever
    // em size a font height reference sets them at.
    let shown = t;
    // The lines the type's file laid it out in are its lines at its own size and composer, while
    // nothing that decides them was edited (`flow` checks that they fit).
    let current;
    let t = if t.source_lines.is_some() && (opts.composer.is_some() || opts.fit.min_scale().is_some() || t.source_lines_in_use().is_none()) {
        current = TextObject { source_lines: None, ..t.clone() };
        &current
    } else {
        t
    };
    // Nor is type spaced as its file set it once its text or what shapes it was edited.
    let spaced;
    let t = if t.source_spacing.is_some() && t.source_spacing_in_use().is_none() {
        spaced = TextObject { source_spacing: None, ..t.clone() };
        &spaced
    } else {
        t
    };
    // Keep the verified faces alive throughout fitting and resolve their height references too.
    let file = in_file_fonts(db, t);
    let t = file.as_ref().map_or(t, |(text, _)| text);
    let resolved = db.font_heights_resolved(t);
    let t = &*resolved;
    let first = layout_once(db, t, opts);
    match (opts.fit.min_scale(), &t.kind) {
        (Some(min), TextKind::Area { .. }) if first.layout.overflow => shrink_to_fit(db, t, shown, opts, min).unwrap_or(first),
        (_, TextKind::OnPath { .. }) if t.dynamic_text => fill_path(db, t, shown, opts, &first.layout).unwrap_or(first),
        _ => first,
    }
}

/// The document size of the first character of `t` (its run's size; an empty run before it draws
/// nothing), in tenths of a point. None when it is not a usable size.
fn first_size_tenths(t: &TextObject) -> Option<f64> {
    let points = t.style_scale()?.points;
    let run = t.runs.iter().find(|r| !r.text.is_empty()).or(t.runs.first());
    run.map(|r| r.style.size * points * 10.0).filter(|s| s.is_finite() && *s > 0.0)
}

/// Most layout passes Dynamic Text runs past the first (a guess, a search out from it, bisection).
const DYNAMIC_PASSES: usize = 11;

/// The sizes, in tenths of a document point, Dynamic Text keeps the first run's size within: 0.1
/// to 1,296 pt, the Character panel's range.
const DYNAMIC_TENTHS: (f64, f64) = (1.0, 12_960.0);

/// Dynamic Text for type on a path: the largest scale at which the text does not run past its end
/// bracket, so that it fills the span between its brackets. The first run's document size moves in
/// steps of 0.1 pt within 0.1 to 1,296 pt; at either limit the text keeps that size, and at the
/// smallest it may still overflow. Each guess is the size tried last times the span's length over
/// the length the text took there, which is exact for a straight span with no Spacing; a guess
/// outside the sizes still open gives way to a step out from the last one (doubling) or to
/// bisection. At most [`DYNAMIC_PASSES`] passes. `t` is laid out; the sizes are those of `shown`,
/// `t` before its font height references were resolved. None (keep `first`) when the text takes no
/// length, the span has none, or the text has no usable size.
fn fill_path(db: &FontDb, t: &TextObject, shown: &TextObject, opts: &LayoutOptions, first: &TextLayout) -> Option<MeasuredLayout> {
    let tenths = first_size_tenths(shown)?;
    let (min, max) = DYNAMIC_TENTHS;
    // The size in tenths that would fill the span, from a layout at `k` tenths.
    let guess = |k: f64, l: &TextLayout| -> Option<f64> {
        let (used, room) = l.path_fill?;
        let g = (k * room / used).floor();
        (used.is_finite() && used > 1e-9 && room.is_finite() && room > 1e-9 && g.is_finite()).then(|| g.clamp(min, max))
    };
    let mut next = guess(tenths, first)?;
    let at = |k: f64| -> MeasuredLayout {
        #[cfg(test)]
        FIT_PASSES.set(FIT_PASSES.get() + 1);
        let f = k / tenths;
        let mut l = layout_once(db, &scaled(t, f), opts);
        l.layout.fit_scale = f;
        l
    };
    // The largest size tried that fits, and the smallest that overflows, each with its layout.
    let mut fits: Option<(f64, MeasuredLayout)> = None;
    let mut over: Option<(f64, MeasuredLayout)> = None;
    let mut step = 1.0;
    for _ in 0..DYNAMIC_PASSES {
        let l = at(next);
        let guessed = guess(next, &l.layout);
        if l.layout.overflow {
            if over.as_ref().is_none_or(|(o, _)| next < *o) {
                over = Some((next, l));
            }
        } else if fits.as_ref().is_none_or(|(f, _)| next > *f) {
            fits = Some((next, l));
        }
        // The sizes still open lie strictly between the largest that fits and the smallest that
        // overflows, within the limits.
        let lo = fits.as_ref().map_or(min - 1.0, |f| f.0);
        let hi = over.as_ref().map_or(max + 1.0, |o| o.0);
        if hi - lo <= 1.0 {
            break;
        }
        next = match guessed.filter(|g| *g > lo && *g < hi) {
            Some(g) => g,
            None if fits.is_some() && over.is_some() => (lo + (hi - lo) * 0.5).floor(),
            // Everything tried fits: try larger. Everything tried overflows: try smaller.
            None if fits.is_some() => (lo + step).min(hi - 1.0),
            None => (hi - step).max(lo + 1.0),
        };
        step *= 2.0;
    }
    // The largest that fits, or at the smallest size (or at the pass limit) the smallest tried.
    fits.or(over).map(|(_, l)| l)
}

/// Shrink Text to Fit for text that overflows at full size: the largest scale in `min..1` at which
/// it fits, searched by bisection over the first run's document size in steps of 0.1 pt (so its scaled size
/// is a whole number of tenths of a point, the same every time). Down at `min` it lays out there,
/// still overflowing. `t` is laid out; the sizes are those of `shown`, `t` before its font height
/// references were resolved. None (keep the full-size layout) when the text has no usable size.
fn shrink_to_fit(db: &FontDb, t: &TextObject, shown: &TextObject, opts: &LayoutOptions, min: f64) -> Option<MeasuredLayout> {
    // Exact size edits after object scaling may store a local size below 0.1. Fit in the
    // same document points as the Character controls, independent of that representation.
    let points = shown.style_scale()?.points;
    let size = shown.runs.first().map(|r| r.style.size * points).filter(|s| s.is_finite() && *s >= 0.1)?;
    if !(min.is_finite() && min < 1.0) {
        return None;
    }
    let tenths = size * 10.0;
    if !tenths.is_finite() {
        return None;
    }
    // Candidate sizes k/10 pt for k in lo..hi: `hi` (full size, rounded down) is known to overflow
    // unless it is below the full size; `lo` is the smallest allowed.
    let mut lo = (tenths * min).ceil().max(1.0);
    let mut hi = tenths.floor();
    if hi < lo {
        hi = lo;
    }
    let at = |k: f64| -> MeasuredLayout {
        let f = (k / tenths).clamp(min, 1.0);
        let mut l = layout_once(db, &scaled(t, f), opts);
        l.layout.fit_scale = f;
        l
    };
    let mut passes = 0;
    let mut best = None;
    // `hi` itself may fit when the size isn't a whole number of tenths.
    if hi < tenths && hi > lo {
        let l = at(hi);
        passes += 1;
        if !l.layout.overflow {
            return Some(l);
        }
    }
    // Invariant: everything at `hi` or above overflows; `lo` fits or is the floor.
    while hi - lo > 1.0 && passes + 1 < SHRINK_PASSES {
        let mid = (lo + (hi - lo) * 0.5).floor();
        let l = at(mid);
        passes += 1;
        if l.layout.overflow {
            hi = mid;
        } else {
            lo = mid;
            best = Some(l);
        }
    }
    // `best` is the layout at `lo` once `lo` has moved; at the floor it still needs laying out.
    Some(best.unwrap_or_else(|| at(lo)))
}

/// `t` with every run's size, explicit leading, baseline shift, tate-chu-yoko offsets and warichu Line Gap scaled by `f`,
/// inline art's own shift included (auto leading and the art's size follow the size; paragraph spacing stays).
/// Shrink Text to Fit lays `t` out as `scaled(t, f)`, where `f` is the layout's
/// [`TextLayout::fit_scale`], so the result holds the styles the text is drawn in.
pub fn scaled(t: &TextObject, f: f64) -> TextObject {
    let mut s = t.clone();
    for r in &mut s.runs {
        r.style.size *= f;
        r.style.leading = r.style.leading.map(|l| l * f);
        r.style.baseline_shift *= f;
        r.style.tcy_up_down *= f;
        r.style.tcy_left_right *= f;
        r.style.warichu_gap *= f;
        if let Some(a) = &mut r.inline {
            a.baseline_shift *= f;
        }
    }
    s
}

/// Applies embedded font faces to the runs that use them and keeps those faces alive.
pub fn in_file_fonts(db: &FontDb, t: &TextObject) -> Option<(TextObject, Vec<Option<std::sync::Arc<crate::FontFace>>>)> {
    let faces = db.file_faces(t);
    if faces.is_empty() {
        return None;
    }
    let mut out = t.clone();
    for (r, face) in out.runs.iter_mut().zip(&faces) {
        let Some(face) = face else { continue };
        r.style.file_font_id = Some(face.id());
        r.style.font_style = face.style.clone();
        r.style.font_version = None;
        r.style.font_axes.clear();
    }
    Some((out, faces))
}

/// `t` in the styles its layout draws it in: [`scaled`] by the layout's
/// [`TextLayout::fit_scale`] when Shrink Text to Fit (area type) or Dynamic Text (type on a path)
/// scales it, `t` itself otherwise. Text with neither setting is not laid out.
pub fn drawn(t: &TextObject) -> std::borrow::Cow<'_, TextObject> {
    let fits = match &t.kind {
        TextKind::Area { .. } => t.area.fit.min_scale().is_some(),
        TextKind::OnPath { .. } => t.dynamic_text,
        TextKind::Point => false,
    };
    let f = if fits { layout(FontDb::global(), t).fit_scale } else { 1.0 };
    if f != 1.0 { std::borrow::Cow::Owned(scaled(t, f)) } else { std::borrow::Cow::Borrowed(t) }
}

#[cfg(test)]
thread_local! {
    /// How many layouts Dynamic Text ran past the first on this thread ([`fit_passes`]).
    static FIT_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many layouts Dynamic Text ran past the first on this thread.
#[cfg(test)]
pub(crate) fn fit_passes() -> usize {
    FIT_PASSES.get()
}

#[cfg(test)]
thread_local! {
    /// Set while [`layout_faces_per_call`] lays text out: layout keeps no run faces.
    static FACES_PER_CALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static RUBY_WORK_LIMIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// [`layout`] keeping no run faces, so that every lookup of a face asks [`FontDb::style_face`]
/// again: the reference the faces kept per run are compared with.
#[cfg(test)]
pub(crate) fn layout_faces_per_call(db: &FontDb, t: &TextObject) -> TextLayout {
    FACES_PER_CALL.set(true);
    let l = layout(db, t);
    FACES_PER_CALL.set(false);
    l
}

#[cfg(test)]
pub(crate) fn layout_with_ruby_work_limit(db: &FontDb, t: &TextObject, opts: &LayoutOptions, limit: usize) -> TextLayout {
    with_ruby_work_limit(limit, || layout_with(db, t, opts))
}

#[cfg(test)]
pub(crate) fn with_ruby_work_limit<T>(limit: usize, f: impl FnOnce() -> T) -> T {
    let prior = RUBY_WORK_LIMIT.with(|cell| cell.replace(Some(limit)));
    let result = f();
    RUBY_WORK_LIMIT.with(|cell| cell.set(prior));
    result
}

/// One layout pass, without fitting. Warichu runs are set at their Warichu Settings Scale of
/// their size ([`super::warichu::warichu_sizes`]). Runs set in a composite font are laid out as
/// the runs of one class each that [`FontDb::composite_split`] makes of them; the glyphs, ruby and
/// inline graphics still name the runs of `t`.
fn layout_once(db: &FontDb, t: &TextObject, opts: &LayoutOptions) -> MeasuredLayout {
    let sized = super::warichu::warichu_sizes(t);
    let t = &*sized;
    let Some((split, from)) = db.composite_split(t) else { return layout_runs(db, t, opts, None) };
    let MeasuredLayout { layout: mut l, ink } = layout_runs(db, &split, opts, Some(t));
    let original = |run: &mut usize| *run = from.get(*run).copied().unwrap_or(*run);
    l.glyphs.iter_mut().chain(l.ruby.iter_mut()).for_each(|g| original(&mut g.run));
    l.inlines.iter_mut().for_each(|i| original(&mut i.run));
    l.ruby_readings.iter_mut().for_each(|r| original(&mut r.run));
    let mut run_ink: Vec<Option<Rect>> = vec![None; t.runs.len()];
    for (mut run, bounds) in std::mem::take(&mut l.run_ink_bounds).into_iter().enumerate() {
        original(&mut run);
        if let (Some(ink), Some(bounds)) = (run_ink.get_mut(run), bounds) {
            *ink = Some(ink.map_or(bounds, |ink| ink.union(bounds)));
        }
    }
    l.run_ink_bounds = run_ink;
    MeasuredLayout { layout: l, ink }
}

/// [`layout_once`] for text set in no composite font: `t` itself, or with `set`, the pieces a
/// composite font splits `set` into (ruby readings take their style from `set`'s runs).
fn layout_runs(db: &FontDb, t: &TextObject, opts: &LayoutOptions, set: Option<&TextObject>) -> MeasuredLayout {
    let mut set_runs = Vec::new();
    let mut off = 0;
    for r in set.map(|s| s.runs.as_slice()).unwrap_or_default() {
        set_runs.push((off..off + r.text.len(), &r.style));
        off += r.text.len();
    }
    let text = t.plain_text();
    let mut runs = Vec::with_capacity(t.runs.len());
    let mut inlines = Vec::with_capacity(t.runs.len());
    let mut off = 0;
    for r in &t.runs {
        runs.push((off..off + r.text.len(), &r.style));
        // Only a well-formed inline run (one object replacement character) is a graphic.
        inlines.push(r.inline.as_ref().filter(|_| crate::edit::is_inline_text(&r.text)));
        off += r.text.len();
    }
    let mut paras = Vec::new();
    let mut s = 0;
    for (i, c) in text.char_indices() {
        if c == '\n' {
            paras.push(s..i);
            s = i + 1;
        }
    }
    paras.push(s..text.len());
    let vertical = t.vertical;
    let is_on_path = matches!(&t.kind, TextKind::OnPath { .. });
    let vopts;
    let opts = if vertical {
        vopts = LayoutOptions { features: OtFeatures { vertical: true, ..opts.features }, ..opts.clone() };
        &vopts
    } else {
        opts
    };
    let faces = runs.iter().map(|_| std::cell::OnceCell::new()).collect();
    #[cfg(test)]
    let faces = if FACES_PER_CALL.get() { Vec::new() } else { faces };
    let mut cx = Ctx {
        on_path: is_on_path,
        db,
        text: &text,
        faces,
        hyphens: HashMap::new(),
        runs,
        set_runs,
        inlines,
        default: CharStyle::default(),
        opts,
        vertical,
        whole_widths: t.whole_widths(),
        source_spacing: t.source_spacing.as_deref(),
        upright_cluster: None,
        tcy_block: None,
        out: TextLayout::default(),
    };
    // Vertical type: line space turned a quarter turn clockwise (lines become columns, each next
    // one to the left). Point type's anchor is on the first column's centre line. Vertical path
    // type stays on its path (each glyph turned across it in `emit`).
    let line_xf = match &t.kind {
        _ if !vertical => Affine::IDENTITY,
        TextKind::OnPath { .. } => Affine::IDENTITY,
        TextKind::Point => {
            let first = cx.style_at(0);
            let centre = cx.face_at(0).map_or(EM_CENTER, |f| f.ideographic_centre());
            // A warichu first character keeps the size of its line ([`super::warichu::warichu_sizes`]).
            let size = if super::warichu::stacked(first, true) { super::warichu::WariStyle::of(first).parent_size() } else { first.size };
            Affine::translate((-centre * size, 0.0)) * QUARTER_TURN
        }
        _ => QUARTER_TURN,
    };
    match &t.kind {
        TextKind::Point => flow(&mut cx, &paras, t, None),
        TextKind::Area { frame } => {
            let to_lines = line_xf.inverse();
            let wrap: Vec<vectorcraft_doc::WrapShape> = if vertical {
                t.wrap.iter().map(|w| vectorcraft_doc::WrapShape { path: w.path.transformed(to_lines), ..w.clone() }).collect()
            } else {
                t.wrap.clone()
            };
            let mut regions = Region::cells(&(to_lines * frame.to_bezpath()), opts, &wrap);
            cx.out.frames = regions.iter().map(|r| line_xf.transform_rect_bbox(r.cell)).collect();
            flow(&mut cx, &paras, t, Some(&regions));
            if opts.vertical_align != VerticalAlign::Top {
                align_vertically(&mut cx, &paras, t, &mut regions);
                lower_lines(&mut cx, &paras, t, &mut regions);
            }
        }
        TextKind::OnPath { path, .. } => on_path(&mut cx, &paras, t, path),
    }
    // Ruby (furigana): placed over its base text in line space, before vertical type turns the
    // lines into columns, so the same pass puts it above (right in vertical type) and widens the
    // lines it sits on. Type on a path has no above/below; its ruby is left out for now.
    if !is_on_path && !t.ruby.is_empty() {
        #[cfg(test)]
        let work_limit = RUBY_WORK_LIMIT.with(|cell| cell.get()).unwrap_or_else(|| work_limit_for_base_glyphs(cx.out.glyphs.len()));
        #[cfg(not(test))]
        let work_limit = work_limit_for_base_glyphs(cx.out.glyphs.len());
        ruby_layout(&mut cx, t, work_limit);
    }
    if vertical && !is_on_path {
        // Glyph origins, outlines and transforms to text space (lines stay in line space).
        for g in &mut cx.out.glyphs {
            g.outline.apply_affine(line_xf);
            g.xf = line_xf * g.xf;
            g.origin = line_xf * g.origin;
            g.angle += std::f64::consts::FRAC_PI_2;
        }
        // Ruby glyphs are placed in line space too (upright, along the column, in the vertical
        // pass); the same turn takes them to text space.
        for g in &mut cx.out.ruby {
            g.outline.apply_affine(line_xf);
            g.xf = line_xf * g.xf;
            g.origin = line_xf * g.origin;
            g.angle += std::f64::consts::FRAC_PI_2;
        }
        for i in &mut cx.out.inlines {
            i.xf = line_xf * i.xf;
            i.bounds = line_xf.transform_rect_bbox(i.bounds);
        }
        cx.out.vertical = true;
        cx.out.line_xf = line_xf;
    }
    keep_lone_ligature_carets(&mut cx.out.glyphs);
    align_outline_directions(&mut cx.out, db, t);
    let ink = finish_bounds(&mut cx.out, t.runs.len());
    MeasuredLayout { layout: cx.out, ink }
}
